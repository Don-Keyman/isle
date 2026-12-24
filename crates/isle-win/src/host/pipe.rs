//! The control pipe, `\\.\pipe\isle-<session id>`, plus a suffix in a profile: one JSON object
//! per line in each direction, any number of requests per connection. Server and client both live here.
//!
//! Each client gets a thread, and there are `MAX_CLIENTS` seats. When all are taken, the
//! next client waits; a seated client that has said nothing for `IDLE_GRACE_MS` is then
//! told to leave. So silent connections can neither pile up nor lock other callers out,
//! and a client in the middle of a request is never the one to go.

use super::{debug, lock, profile, Shared};
use crate::provider::Sink;
use crate::util::strings::wide;
use isle_core::ipc::{self, Request, Response};
use isle_core::sys::{IpcCall, SysEvent};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    AddAccessAllowedAce, CreateWellKnownSid, GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
    SetSecurityDescriptorDacl, TokenUser, WinLocalSystemSid, ACL, ACL_REVISION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_ALL_ACCESS, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// Longest request line the server reads. Anything longer is skipped and answered with an error.
const MAX_LINE: usize = 1024 * 1024;
/// How long the core gets to answer a request.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Clients served at the same time, each on a thread of its own. One more waits for a seat.
const MAX_CLIENTS: usize = 64;
/// With every seat taken, a client that has been silent this long gives its seat to the one waiting.
const IDLE_GRACE_MS: u64 = 1000;
/// How long a new island waits for the pipe of the last one to be gone.
const TAKEOVER: Duration = Duration::from_secs(2);
/// How long a client keeps trying to connect while every seat is taken.
const BUSY_PATIENCE: Duration = Duration::from_secs(5);

/// How long a client keeps waiting for an answer once it is connected. Longer than `REPLY_TIMEOUT`,
/// so that this is only ever about an island whose whole process stands still.
const ANSWER_PATIENCE: Duration = Duration::from_secs(10);
/// A client may write its request and leave at once. That is fine as long as the island keeps up.
const HASTE: Duration = Duration::from_millis(250);

/// A call the core has not answered yet.
pub(super) struct Pending {
    answer: mpsc::Sender<Response>,
    /// The call was `shell.quit`.
    quit: bool,
    since: Instant,
    client: Option<Arc<Client>>,
}

/// The pipe of the island in this login session, or of the one with this process's profile.
pub fn pipe_name() -> String {
    let mut session = 0;
    // If this fails the id stays 0, which is still one well-formed name for server and client alike.
    let _ = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    let suffix = profile::dir().map_or(String::new(), |dir| profile::suffix(&dir));
    format!("{}{session}{suffix}", ipc::PIPE_PREFIX)
}

// ---- server ----

/// `Client::silent_since` while one of the client's requests is being worked on.
const SERVING: u64 = u64::MAX;
/// `Client::silent_since` once the client has been told to leave.
const LEAVING: u64 = u64::MAX - 1;

/// One instance of the pipe and, once somebody has connected to it, that client.
pub(super) struct Client {
    pipe: OwnedHandle,
    /// Event: the operation in flight on `pipe` is over.
    done: OwnedHandle,
    /// Event: the client's thread has to give the connection up.
    stop: OwnedHandle,
    /// The tick since which the client has said nothing, or `SERVING`, or `LEAVING`.
    silent_since: AtomicU64,
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn tick() -> u64 {
    unsafe { GetTickCount64() }
}

/// The SID of the user this process runs as, read into `buffer`.
fn current_user(buffer: &mut [u64; 16]) -> io::Result<PSID> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = OwnedHandle::from_raw_handle(token.0);
        let (size, mut used) = (size_of_val(buffer) as u32, 0);
        GetTokenInformation(raw(&token), TokenUser, Some(buffer.as_mut_ptr().cast()), size, &mut used)?;
        Ok((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// Runs `create` with security attributes that let this user and SYSTEM use the object
/// and nobody else. The default for a pipe would also let every other account on the
/// machine connect to it for reading.
fn for_this_user_only<T>(create: impl FnOnce(&SECURITY_ATTRIBUTES) -> T) -> io::Result<T> {
    unsafe {
        let mut user = [0u64; 16];
        let user_sid = current_user(&mut user)?;
        let mut system = [0u32; 17]; // the longest a SID can be: 68 bytes
        let system_sid = PSID(system.as_mut_ptr().cast());
        let mut size = size_of_val(&system) as u32;
        CreateWellKnownSid(WinLocalSystemSid, None, Some(system_sid), &mut size)?;

        let mut entries = [0u32; 64]; // room for two entries with SIDs of any length
        let acl = entries.as_mut_ptr().cast::<ACL>();
        InitializeAcl(acl, size_of_val(&entries) as u32, ACL_REVISION)?;
        AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS.0, user_sid)?;
        AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS.0, system_sid)?;
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let descriptor_ptr = PSECURITY_DESCRIPTOR((&raw mut descriptor).cast());
        InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION)?;
        SetSecurityDescriptorDacl(descriptor_ptr, true, Some(acl), false)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor_ptr.0,
            bInheritHandle: false.into(),
        };
        // `user`, `system`, `entries` and `descriptor` are all still alive here, and the system copies what it needs.
        Ok(create(&attributes))
    }
}

impl Client {
    /// A new instance of the pipe, with nobody connected yet. With `first`, fails if the name is taken.
    fn create(name: &str, first: bool) -> io::Result<Arc<Client>> {
        let name = wide(name);
        // Only the first instance may claim the name: if another process already owns it, fail rather than share it.
        let first = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
        let open = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first;
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let event = || -> io::Result<OwnedHandle> {
            let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
            Ok(unsafe { OwnedHandle::from_raw_handle(event.0) })
        };
        let pipe = for_this_user_only(|security| unsafe {
            // "Unlimited" here: what bounds the instances is the number of seats, in `admit`.
            let instances = PIPE_UNLIMITED_INSTANCES;
            let pipe = CreateNamedPipeW(PCWSTR(name.as_ptr()), open, mode, instances, 65536, 65536, 0, Some(security));
            if pipe.is_invalid() {
                return Err(io::Error::last_os_error());
            }
            Ok(OwnedHandle::from_raw_handle(pipe.0))
        })??;
        Ok(Arc::new(Client { pipe, done: event()?, stop: event()?, silent_since: AtomicU64::new(SERVING) }))
    }

    /// Waits for somebody to connect to this instance. False if nobody usable did.
    fn accept(&self) -> bool {
        let mut overlapped = OVERLAPPED { hEvent: raw(&self.done), ..Default::default() };
        let overlapped = &raw mut overlapped;
        let started = unsafe { ConnectNamedPipe(raw(&self.pipe), Some(overlapped)) };
        // A client can connect, and even send its request and leave, before this call.
        // Both come back as errors, and in both the instance still holds what was written.
        let early = [ERROR_PIPE_CONNECTED.to_hresult(), ERROR_NO_DATA.to_hresult()];
        if started.as_ref().is_err_and(|e| early.contains(&e.code())) {
            return true;
        }
        self.finish(started, overlapped).inspect_err(|e| log::debug!("could not accept a client: {e}")).is_ok()
    }

    /// The client has closed its end, and everything it wrote has been read.
    fn gone(&self) -> bool {
        unsafe { PeekNamedPipe(raw(&self.pipe), None, 0, None, None, None) }.is_err()
    }

    /// An error once the client has been told to leave. Checked before every read and
    /// write, so that a client cannot keep its seat by keeping the pipe so full that no
    /// read ever has to wait (the wait is where `stop` is otherwise noticed).
    fn still_seated(&self) -> io::Result<()> {
        match self.silent_since.load(Ordering::SeqCst) {
            LEAVING => Err(io::ErrorKind::ConnectionAborted.into()),
            _ => Ok(()),
        }
    }

    /// Sees one operation on the pipe through and gives the bytes it moved. If the client
    /// is told to leave meanwhile, the operation is cancelled and that is an error.
    /// It never returns before the operation is over: `overlapped` and the caller's
    /// buffer belong to the caller's stack frame, and the system writes to both until then
    /// (which is also why `overlapped` is a raw pointer and never a reference).
    fn finish(&self, started: windows::core::Result<()>, overlapped: *const OVERLAPPED) -> io::Result<usize> {
        unsafe {
            if let Err(e) = started {
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    return Err(e.into());
                }
                // Still going. `stop` comes first, so it wins when both are signalled.
                let over = WAIT_EVENT(WAIT_OBJECT_0.0 + 1);
                if WaitForMultipleObjects(&[raw(&self.stop), raw(&self.done)], false, INFINITE) != over {
                    let _ = CancelIoEx(raw(&self.pipe), Some(overlapped));
                }
            }
            let mut bytes = 0;
            GetOverlappedResult(raw(&self.pipe), overlapped, &mut bytes, true)?;
            Ok(bytes as usize)
        }
    }
}

impl Read for &Client {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.still_seated()?;
        let mut overlapped = OVERLAPPED { hEvent: raw(&self.done), ..Default::default() };
        let overlapped = &raw mut overlapped;
        let started = unsafe { ReadFile(raw(&self.pipe), Some(buffer), None, Some(overlapped)) };
        match self.finish(started, overlapped) {
            // The client closed its end: that is the end of the stream, not a failure.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            read => read,
        }
    }
}

impl Write for &Client {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.still_seated()?;
        let mut overlapped = OVERLAPPED { hEvent: raw(&self.done), ..Default::default() };
        let overlapped = &raw mut overlapped;
        let started = unsafe { WriteFile(raw(&self.pipe), Some(buffer), None, Some(overlapped)) };
        self.finish(started, overlapped)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A client's place among the `MAX_CLIENTS`. Dropping it frees the place, however the
/// client's thread ends (or fails to start).
struct Seat {
    shared: Arc<Shared>,
    client: Arc<Client>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        lock(&self.shared.clients).retain(|seated| !Arc::ptr_eq(seated, &self.client));
        self.shared.left.notify_all();
    }
}

/// Seats a client, waiting for a seat if all are taken. While it waits, the seated
/// client that has been silent longest is told to leave as soon as its silence has
/// lasted `IDLE_GRACE_MS`. Clients in the middle of a request are left alone.
fn admit(shared: &Arc<Shared>, client: Arc<Client>) -> Seat {
    let mut clients = lock(&shared.clients);
    while clients.len() >= MAX_CLIENTS {
        let silent = clients.iter().map(|seated| (seated.silent_since.load(Ordering::SeqCst), seated));
        let wait = match silent.filter(|(since, _)| *since < LEAVING).min_by_key(|(since, _)| *since) {
            Some((since, stalest)) => match IDLE_GRACE_MS.saturating_sub(tick().saturating_sub(since)) {
                // Only if it is still silent: it may have started on a request this instant.
                0 if stalest
                    .silent_since
                    .compare_exchange(since, LEAVING, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok() =>
                {
                    log::debug!("every seat is taken, so the most silent client is let go");
                    let _ = unsafe { SetEvent(raw(&stalest.stop)) };
                    1000 // it leaves in a moment, which ends this wait early
                }
                remaining => remaining, // 0: it was not silent after all, so look again
            },
            // Everybody is busy or leaving. Nobody can have been silent for the grace before it has passed once.
            None => IDLE_GRACE_MS,
        };
        let waited = shared.left.wait_timeout(clients, Duration::from_millis(wait));
        clients = waited.unwrap_or_else(PoisonError::into_inner).0;
    }
    client.silent_since.store(tick(), Ordering::SeqCst);
    clients.push(client.clone());
    Seat { shared: shared.clone(), client }
}

/// Creates the pipe and starts serving it. Fails if the name stays taken.
pub(super) fn start(name: String, shared: Arc<Shared>, sink: Sink) -> io::Result<()> {
    // The island before this one may have given up its place a moment before its pipe: Windows closes
    // the handles of a process that ends one by one. Without a pipe nobody could reach this one, ever.
    let began = Instant::now();
    let first = loop {
        match Client::create(&name, true) {
            Err(_) if began.elapsed() < TAKEOVER => thread::sleep(Duration::from_millis(10)),
            created => break created?,
        }
    };
    thread::Builder::new().name("isle-pipe".into()).spawn(move || listen(name, first, shared, sink))?;
    Ok(())
}

// shortcut: a thread per client, up to MAX_CLIENTS of them; move to one thread on a
// completion port if the island ever has to serve more than that at once.
fn listen(name: String, mut instance: Arc<Client>, shared: Arc<Shared>, sink: Sink) {
    let mut warned = false;
    loop {
        let connected = instance.accept();
        if !connected {
            thread::sleep(Duration::from_millis(50)); // whatever it was, never spin on it
        }
        // The next instance exists before this one is handed over or dropped, so the pipe
        // name never disappears and a client never mistakes a busy island for a missing one.
        let next = loop {
            match Client::create(&name, false) {
                Ok(next) => break next,
                Err(e) => {
                    if !std::mem::replace(&mut warned, true) {
                        log::warn!("cannot offer another connection yet: {e}");
                    }
                    thread::sleep(Duration::from_millis(200));
                }
            }
        };
        let client = std::mem::replace(&mut instance, next);
        if connected {
            // Blocks while every seat is taken. Further clients then find the pipe busy and wait their turn.
            let seat = admit(&shared, client);
            let sink = sink.clone();
            if let Err(e) = thread::Builder::new().name("isle-pipe-client".into()).spawn(move || serve(seat, sink)) {
                log::warn!("cannot start a thread for a client: {e}");
            }
        }
    }
}

/// Counts a request as being worked on for as long as it lives.
struct Working<'a>(&'a AtomicUsize);

impl<'a> Working<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Working(count)
    }
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Serves one client until it disconnects or is told to leave.
fn serve(seat: Seat, sink: Sink) {
    let (shared, client) = (&*seat.shared, &*seat.client);
    let mut reader = BufReader::with_capacity(64 * 1024, client);
    loop {
        let line = match read_line(&mut reader, MAX_LINE) {
            Ok(Line::End) | Err(_) => return,
            Ok(Line::Data(line)) if line.iter().all(u8::is_ascii_whitespace) => continue,
            Ok(Line::Data(line)) => Some(line),
            Ok(Line::TooLong) => None,
        };
        // Not silent from here to the answer. A client told to leave a moment ago does not get its request taken.
        if client.silent_since.swap(SERVING, Ordering::SeqCst) == LEAVING {
            return;
        }
        let working = Working::new(&shared.busy);
        let response = match line.map(|line| serde_json::from_slice::<Request>(&line)) {
            Some(Ok(request)) => answer(request, &seat, &sink),
            Some(Err(e)) => Response::err(format!("malformed request: {e}")),
            None => Response::err("request is longer than 1 MB"),
        };
        // Silent again already: a client that does not collect its answer must not keep its seat for it.
        client.silent_since.store(tick(), Ordering::SeqCst);
        let written = write_line(client, &response);
        drop(working);
        if written.is_err() {
            return; // the client left without waiting for its answer
        }
    }
}

fn answer(request: Request, seat: &Seat, sink: &Sink) -> Response {
    let shared = &*seat.shared;
    let what = format!("{}.{}", request.target, request.cmd);
    let response = match request.target == "debug" {
        true if shared.testing.load(Ordering::Relaxed) => debug::handle(request, shared, sink),
        true => Response::err("debug is for test islands (set ISLE_PROFILE)"),
        false => forward(request, shared, Some(&seat.client), sink, REPLY_TIMEOUT),
    };
    log::debug!("ipc {what}: {}", response.error.as_deref().unwrap_or("ok"));
    response
}

/// Hands a request to the core and waits up to `timeout` for its `Command::IpcReply`.
fn forward(
    request: Request,
    shared: &Shared,
    client: Option<&Arc<Client>>,
    sink: &Sink,
    timeout: Duration,
) -> Response {
    let call = shared.last_call.fetch_add(1, Ordering::Relaxed) + 1; // 0 is the tray's
    let quit = request.target == "shell" && request.cmd == "quit";
    let (tx, rx) = mpsc::channel();
    let pending = Pending { answer: tx, quit, since: Instant::now(), client: client.cloned() };
    lock(&shared.pending).insert(call, pending);
    sink.send(SysEvent::Ipc(IpcCall { call, request }));
    rx.recv_timeout(timeout).unwrap_or_else(|_| {
        // Entry already gone means `reply` took it a moment ago, and the answer is in the channel.
        match lock(&shared.pending).remove(&call) {
            Some(_) => Response::err(format!("the island did not answer within {timeout:?}")),
            None => rx.try_recv().unwrap_or_else(|_| Response::err("the island dropped the request")),
        }
    })
}

/// Whether anybody still waits for the answer to `call`.
pub(super) fn awaited(shared: &Shared, call: u64) -> bool {
    lock(&shared.pending)
        .get(&call)
        .is_some_and(|p| p.since.elapsed() < HASTE || !p.client.as_ref().is_some_and(|client| client.gone()))
}

/// Delivers the core's answer to whoever is waiting for `call`. Calls nobody waits for
/// (the tray's call 0, calls that already timed out) are dropped.
pub(super) fn reply(shared: &Shared, call: u64, response: Response) {
    // Sent while holding the lock: see `forward`.
    if let Some(pending) = lock(&shared.pending).remove(&call) {
        let _ = pending.answer.send(response);
    }
}

/// The island is about to exit. Whoever asked it to quit hears "ok" even if the core's own
/// reply never gets dispatched, everyone else hears why, and the answers get a moment to
/// reach the pipe before the process is gone.
pub(super) fn finish(shared: &Shared) {
    for (_, pending) in lock(&shared.pending).drain() {
        let _ = pending.answer.send(if pending.quit { Response::ok() } else { Response::err("the island is quitting") });
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    while shared.busy.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Data(Vec<u8>),
    /// Longer than the limit. It has been read to its end and thrown away.
    TooLong,
    /// The stream ended. A last line without its newline is dropped: its sender is gone.
    End,
}

/// Reads up to the next `\n`, holding on to at most `max` bytes.
fn read_line(reader: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(Line::End);
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let chunk = &buf[..newline.unwrap_or(buf.len())];
        too_long |= line.len() + chunk.len() > max;
        if too_long {
            line = Vec::new();
        } else {
            line.extend_from_slice(chunk);
        }
        let used = chunk.len() + newline.is_some() as usize;
        reader.consume(used);
        if newline.is_some() {
            return Ok(if too_long { Line::TooLong } else { Line::Data(line) });
        }
    }
}

fn write_line(mut to: impl Write, message: &impl serde::Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)
}

// ---- client ----

/// Opens a connection to the running island. `ErrorKind::NotFound` means none is running.
/// The environment variable `ISLE_PIPE` (a full pipe path) points it at another pipe.
pub fn connect() -> io::Result<File> {
    let name = std::env::var("ISLE_PIPE").ok().filter(|name| !name.is_empty());
    connect_to(&name.unwrap_or_else(pipe_name), Duration::ZERO)
}

/// `patience` is how long to keep trying while the pipe does not exist (yet).
fn connect_to(name: &str, patience: Duration) -> io::Result<File> {
    let wide_name = wide(name);
    let start = Instant::now();
    loop {
        // Identification only: whoever serves this pipe may see who is calling, never act as them.
        let opened = OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(name);
        match opened {
            // Every seat is taken for the moment: wait for the island to offer the next one.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && start.elapsed() < BUSY_PATIENCE => {
                let _ = unsafe { WaitNamedPipeW(PCWSTR(wide_name.as_ptr()), 1000) };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && start.elapsed() < patience => {
                thread::sleep(Duration::from_millis(50));
            }
            opened => return opened,
        }
    }
}

/// One request and its answer on an open connection.
fn exchange(pipe: &File, req: &Request) -> io::Result<Response> {
    write_line(pipe, req)?;
    let mut reply = String::new();
    BufReader::new(pipe).read_line(&mut reply)?;
    if reply.is_empty() {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the island closed the connection without answering"));
    }
    Ok(serde_json::from_str(&reply)?)
}

/// The same, but for no longer than `patience`.
// shortcut: gives up by leaving a thread behind that waits on, which ends with this short-lived
// process; use overlapped I/O if a program that stays ever becomes a client.
fn exchange_within(patience: Duration, pipe: File, req: Request) -> io::Result<Response> {
    let (tx, answer) = mpsc::channel();
    thread::Builder::new().name("isle-ask".into()).spawn(move || {
        let _ = tx.send(exchange(&pipe, &req));
    })?;
    let late = || io::Error::new(io::ErrorKind::TimedOut, "the island did not answer");
    answer.recv_timeout(patience).unwrap_or_else(|_| Err(late()))
}

/// Sends one request to the running island and waits for its answer.
pub fn client_call(req: &Request) -> io::Result<Response> {
    client_call_to(req).map(|(response, _)| response)
}

/// The same, with the process id of the island that answered (0 if Windows does not say).
pub fn client_call_to(req: &Request) -> io::Result<(Response, u32)> {
    let (pipe, mut island) = (connect()?, 0);
    let _ = unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut island) };
    exchange_within(ANSWER_PATIENCE, pipe, req.clone()).map(|response| (response, island))
}

/// For a second `isle-app`: asks the island that already runs in this session to open or
/// close. That island may have started a moment ago and not have its pipe yet, so a
/// missing pipe is waited for, up to two seconds. Err says why the toggle did not happen.
pub fn toggle_running() -> Result<(), String> {
    let toggle = Request::new("shell", "toggle", serde_json::Value::Null);
    let answer = connect_to(&pipe_name(), Duration::from_secs(2))
        .and_then(|pipe| exchange_within(ANSWER_PATIENCE, pipe, toggle));
    match answer {
        Ok(response) if response.ok => Ok(()),
        Ok(response) => Err(response.error.unwrap_or_else(|| "it refused".into())),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn lines(input: &[u8], max: usize, buffer: usize) -> Vec<Line> {
        let mut reader = BufReader::with_capacity(buffer, Cursor::new(input.to_vec()));
        let mut out = Vec::new();
        loop {
            let line = read_line(&mut reader, max).unwrap();
            let end = line == Line::End;
            out.push(line);
            if end {
                return out;
            }
        }
    }

    fn request(cmd: &str) -> Request {
        Request::new("shell", cmd, serde_json::Value::Null)
    }

    #[test]
    fn a_forwarded_request_gets_the_cores_reply() {
        let (sink, events) = Sink::channel();
        let shared = Arc::new(Shared::default());
        let core = thread::spawn({
            let shared = shared.clone();
            move || {
                let Ok(SysEvent::Ipc(call)) = events.recv() else { panic!("expected an Ipc event") };
                assert_eq!(call.request, request("ping"));
                reply(&shared, call.call, Response::data(42.into()));
                call.call
            }
        });
        assert_eq!(forward(request("ping"), &shared, None, &sink, Duration::from_secs(5)), Response::data(42.into()));
        assert_ne!(core.join().unwrap(), 0, "call id 0 belongs to the tray");
        assert!(lock(&shared.pending).is_empty());
    }

    #[test]
    fn no_reply_in_time_is_an_error_and_a_late_reply_is_dropped() {
        let (sink, _events) = Sink::channel();
        let shared = Shared::default();
        let response = forward(request("ping"), &shared, None, &sink, Duration::from_millis(20));
        assert_eq!(response, Response::err("the island did not answer within 20ms"));
        assert!(lock(&shared.pending).is_empty());
        reply(&shared, 1, Response::ok()); // nobody waits for call 1 any more
    }

    #[test]
    fn quitting_answers_everyone_still_waiting() {
        let (sink, events) = Sink::channel();
        let shared = Arc::new(Shared::default());
        let ask = |cmd: &'static str| {
            let (shared, sink) = (shared.clone(), sink.clone());
            thread::spawn(move || forward(request(cmd), &shared, None, &sink, Duration::from_secs(5)))
        };
        let (quit, other) = (ask("quit"), ask("toggle"));
        // Both requests have reached the core, which answers neither.
        assert!(events.recv().is_ok() && events.recv().is_ok());
        finish(&shared);
        assert_eq!(quit.join().unwrap(), Response::ok());
        assert_eq!(other.join().unwrap(), Response::err("the island is quitting"));
    }

    /// A pipe name of the test's own, so an island that happens to be running is never involved.
    fn test_pipe(tag: &str) -> String {
        format!(r"\\.\pipe\isle-test-{}-{tag}", std::process::id())
    }

    /// Serves `name` with a stand-in for the core: it says ok to everything at once,
    /// except to `slow` requests, which it thinks about for 400 ms first.
    fn serve_test_pipe(name: &str) -> Arc<Shared> {
        let (sink, events) = Sink::channel();
        let shared = Arc::new(Shared::default());
        start(name.to_string(), shared.clone(), sink).unwrap();
        let core = shared.clone();
        thread::spawn(move || {
            for event in events {
                let SysEvent::Ipc(call) = event else { continue };
                let core = core.clone();
                thread::spawn(move || {
                    if call.request.cmd == "slow" {
                        thread::sleep(Duration::from_millis(400));
                    }
                    reply(&core, call.call, Response::ok());
                });
            }
        });
        shared
    }

    #[test]
    fn a_request_is_awaited_until_its_client_leaves_or_its_time_is_up() {
        let name = test_pipe("awaited");
        let (sink, events) = Sink::channel();
        let shared = Arc::new(Shared::default());
        start(name.clone(), shared.clone(), sink).unwrap();
        let ask = || {
            let pipe = connect_to(&name, Duration::ZERO).unwrap();
            write_line(&pipe, &request("ping")).unwrap();
            let Ok(SysEvent::Ipc(call)) = events.recv_timeout(Duration::from_secs(5)) else { panic!("no request") };
            (pipe, call.call)
        };
        let (stays, first) = ask();
        let (leaves, second) = ask();
        drop(leaves);
        assert!(awaited(&shared, second), "an island that keeps up does what was asked by whoever has left already");
        thread::sleep(HASTE + Duration::from_millis(50)); // the island's thread stands still
        assert!(awaited(&shared, first));
        assert!(!awaited(&shared, second));
        reply(&shared, first, Response::ok());
        assert!(!awaited(&shared, first), "answered");
        let mut line = String::new();
        BufReader::new(&stays).read_line(&mut line).unwrap();
        assert!(line.contains("true"), "{line}");
        write_line(&stays, &Request::new("debug", "needs", serde_json::Value::Null)).unwrap();
        line.clear();
        BufReader::new(&stays).read_line(&mut line).unwrap();
        assert!(line.contains("debug is for test islands (set ISLE_PROFILE)"), "{line}");
    }

    #[test]
    fn a_client_gives_up_on_an_island_that_stands_still() {
        let name = test_pipe("frozen");
        let _instance = Client::create(&name, true).unwrap(); // connected to, and never read from
        let pipe = connect_to(&name, Duration::ZERO).unwrap();
        let given_up = exchange_within(Duration::from_millis(100), pipe, request("ping")).unwrap_err();
        assert_eq!((given_up.kind(), given_up.to_string()), (io::ErrorKind::TimedOut, "the island did not answer".into()));
    }

    #[test]
    fn a_pipe_that_does_not_exist_yet_is_waited_for_only_when_asked() {
        let name = test_pipe("late");
        assert_eq!(connect_to(&name, Duration::ZERO).unwrap_err().kind(), io::ErrorKind::NotFound);
        let asked = Instant::now();
        assert_eq!(connect_to(&name, Duration::from_millis(200)).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(asked.elapsed() >= Duration::from_millis(200));

        let island = thread::spawn({
            let name = name.clone();
            move || {
                thread::sleep(Duration::from_millis(300));
                serve_test_pipe(&name);
            }
        });
        let pipe = connect_to(&name, Duration::from_secs(2)).unwrap();
        assert!(exchange(&pipe, &request("ping")).unwrap().ok);
        island.join().unwrap();
    }

    #[test]
    fn a_new_island_takes_over_a_pipe_name_that_is_just_being_given_up() {
        let name = test_pipe("takeover");
        let last = Client::create(&name, true).unwrap();
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(last);
        });
        start(name.clone(), Default::default(), Sink::channel().0).unwrap();
        leaving.join().unwrap();
        assert!(connect_to(&name, Duration::ZERO).is_ok());
    }

    #[test]
    fn the_pipe_admits_this_user_and_system_and_nobody_else() {
        use windows::core::BOOL;
        use windows::Win32::Security::{
            EqualSid, GetAce, GetKernelObjectSecurity, GetSecurityDescriptorDacl, IsWellKnownSid, ACCESS_ALLOWED_ACE,
            DACL_SECURITY_INFORMATION,
        };
        let instance = Client::create(&test_pipe("acl"), true).unwrap();
        unsafe {
            let mut descriptor = [0u64; 64];
            let size = size_of_val(&descriptor) as u32;
            let descriptor = PSECURITY_DESCRIPTOR(descriptor.as_mut_ptr().cast());
            let mut needed = 0;
            let read = DACL_SECURITY_INFORMATION.0;
            GetKernelObjectSecurity(raw(&instance.pipe), read, Some(descriptor), size, &mut needed).unwrap();
            let (mut present, mut defaulted, mut list) = (BOOL(0), BOOL(0), std::ptr::null_mut::<ACL>());
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut list, &mut defaulted).unwrap();
            assert!(present.as_bool() && !list.is_null(), "the pipe has an access list of its own");
            assert_eq!((*list).AceCount, 2, "with two entries and no more");
            let entry = |index| {
                let mut ace = std::ptr::null_mut();
                GetAce(list, index, &mut ace).unwrap();
                let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
                assert_eq!(((*ace).Header.AceType, (*ace).Mask), (0, FILE_ALL_ACCESS.0), "entry {index} allows");
                PSID((&raw mut (*ace).SidStart).cast())
            };
            let mut user = [0u64; 16];
            assert!(EqualSid(entry(0), current_user(&mut user).unwrap()).is_ok(), "the first entry is this user");
            assert!(IsWellKnownSid(entry(1), WinLocalSystemSid).as_bool(), "the second entry is SYSTEM");
        }
    }

    #[test]
    fn a_client_told_to_leave_gets_no_more_reads_or_writes() {
        let client = Client::create(&test_pipe("leaving"), true).unwrap();
        client.silent_since.store(LEAVING, Ordering::SeqCst);
        let mut end = &*client;
        assert_eq!(end.read(&mut [0; 8]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(end.write(b"late").unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    }

    #[test]
    fn a_full_house_seats_a_newcomer_by_letting_a_silent_client_go_and_never_a_busy_one() {
        let name = test_pipe("full");
        let shared = serve_test_pipe(&name);
        let seated = || lock(&shared.clients).len();
        let connect = || connect_to(&name, Duration::ZERO).unwrap();
        let answer = |pipe: &File| {
            let mut line = String::new();
            BufReader::new(pipe).read_line(&mut line).unwrap();
            serde_json::from_str::<Response>(&line).unwrap()
        };

        // Every seat is taken, and nobody says anything for longer than the grace.
        let clients: Vec<File> = (0..MAX_CLIENTS).map(|_| connect()).collect();
        let deadline = Instant::now() + Duration::from_secs(5);
        while seated() < MAX_CLIENTS {
            assert!(Instant::now() < deadline, "every seat is taken");
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(IDLE_GRACE_MS + 100));

        // Then all of them ask for something that takes a while, and a newcomer arrives meanwhile.
        for client in &clients {
            write_line(client, &request("slow")).unwrap();
        }
        let all_busy = || lock(&shared.clients).iter().all(|seat| seat.silent_since.load(Ordering::SeqCst) == SERVING);
        while !all_busy() {
            assert!(Instant::now() < deadline, "every request is being worked on");
            thread::sleep(Duration::from_millis(5));
        }
        let newcomer = connect();
        let asked = Instant::now();
        write_line(&newcomer, &request("ping")).unwrap();

        // Nobody was dropped in the middle of a request, however long it had been silent before.
        assert!(clients.iter().all(|client| answer(client).ok));
        // The newcomer was seated too, once the first of them had been silent again for the grace.
        assert!(answer(&newcomer).ok);
        let waited = asked.elapsed();
        assert!(waited >= Duration::from_millis(IDLE_GRACE_MS) && waited < Duration::from_secs(5), "{waited:?}");
        assert_eq!(seated(), MAX_CLIENTS, "one left and one came");
        // Exactly one of the earlier clients was let go, and it can tell.
        let gone = clients.iter().filter(|client| exchange(client, &request("ping")).is_err()).count();
        assert_eq!(gone, 1);
    }

    fn data(text: &str) -> Line {
        Line::Data(text.as_bytes().to_vec())
    }

    #[test]
    fn splits_on_newlines_whatever_the_buffer_size() {
        for buffer in [1, 3, 64] {
            assert_eq!(
                lines(b"one\ntwo\r\n\nthree\n", 10, buffer),
                [data("one"), data("two\r"), data(""), data("three"), Line::End]
            );
        }
    }

    #[test]
    fn an_unfinished_last_line_is_dropped() {
        assert_eq!(lines(b"whole\nhalf a requ", 100, 4), [data("whole"), Line::End]);
        assert_eq!(lines(b"", 100, 4), [Line::End]);
    }

    #[test]
    fn an_overlong_line_is_skipped_and_the_next_one_still_reads() {
        for buffer in [2, 5, 64] {
            assert_eq!(lines(b"12345\n123456\nok\n", 5, buffer), [data("12345"), Line::TooLong, data("ok"), Line::End]);
        }
        let mut big = vec![b'x'; 3 * MAX_LINE];
        big.extend_from_slice(b"\n{}\n");
        assert_eq!(lines(&big, MAX_LINE, 64 * 1024), [Line::TooLong, data("{}"), Line::End]);
    }
}

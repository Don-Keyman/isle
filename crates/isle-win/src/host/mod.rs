//! Everything around the window: providers, command execution, IPC, tray, hotkeys,
//! autostart, logging. The shell owns the window and calls into `Host` at these seams.

mod autostart;
mod debug;
mod dnd;
mod exec;
mod headless;
mod hotkeys;
mod icon;
mod logfile;
mod pipe;
mod profile;
mod tray;

pub use headless::run_headless;
pub use logfile::init as init_logging;
pub use pipe::{client_call, client_call_to, connect, pipe_name, toggle_running};
pub use profile::{dir as profile_dir, problem as profile_problem};

use crate::provider::{Provider, ProviderEntry, Sink};
use crate::providers::REGISTRY;
use crate::util::strings::wide;
use isle_core::app::{Env, WallClock};
use isle_core::sys::{Capability, Command, HotkeySpec, SysEvent};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FILETIME, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, WM_DESTROY, WM_HOTKEY, WM_TIMER};

/// A provider that failed to start is not tried again sooner than this.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// The timer on the island window that brings the retry around. The id spells "ISLE", to
/// stay clear of whatever timers the shell itself sets on that window.
const RETRY_TIMER: usize = 0x49534C45;

/// What the island's thread and the pipe threads both touch.
#[derive(Default)]
struct Shared {
    /// The island window, 0 until `attach`. For `debug.shot`.
    hwnd: AtomicIsize,
    /// Provider names for `debug.needs`: (running, failed to start).
    providers: Mutex<(Vec<&'static str>, Vec<&'static str>)>,
    /// Calls the core has not answered yet, by call id.
    pending: Mutex<HashMap<u64, pipe::Pending>>,
    last_call: AtomicU64,
    /// This is a test island, so it answers the `debug` target.
    testing: AtomicBool,
    /// Requests a pipe thread has read and not finished answering.
    busy: AtomicUsize,
    /// The pipe clients being served right now. There is a fixed number of seats.
    clients: Mutex<Vec<Arc<pipe::Client>>>,
    /// Signalled whenever one of them leaves.
    left: Condvar,
}

/// These locks guard plain data, so a panic elsewhere while one was held changes nothing.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Isle"))
}

/// The time now, and how far local time is from UTC at this moment. Windows keeps the current
/// offset where every process can read it, so this is a few memory reads and never out of date.
fn wall() -> WallClock {
    /// From 1601, where Windows starts counting, to 1970, in units of 100 ns.
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
    const PER_SEC: i64 = 10_000_000;
    let ticks = |t: FILETIME| (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64;
    let utc = unsafe { GetSystemTimeAsFileTime() };
    let mut local = utc; // which is what it stays if the call fails
    let _ = unsafe { FileTimeToLocalFileTime(&utc, &mut local) };
    WallClock {
        unix_secs: (ticks(utc) - UNIX_EPOCH) as f64 / PER_SEC as f64,
        utc_offset_secs: ((ticks(local) - ticks(utc)) / PER_SEC) as i32,
    }
}

/// True if no other island with this profile, or none without one, runs in this login session.
/// `isle-app` checks this before anything else; the claim lasts until the process exits.
pub fn first_instance() -> bool {
    // `Local\` names are per session, like the pipe. The handle of a claim is never closed on purpose.
    // If the mutex cannot be made at all there is no telling, and the pipe name settles it later.
    let suffix = profile::dir().map_or(String::new(), |dir| profile::suffix(&dir));
    let name = wide(&format!(r"Local\Isle.instance{suffix}"));
    unsafe {
        let Ok(claim) = CreateMutexW(None, false, PCWSTR(name.as_ptr())) else { return true };
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        if taken {
            let _ = CloseHandle(claim); // held, it would keep the name alive after the other island is gone
        }
        !taken
    }
}

struct Running {
    entry: &'static ProviderEntry,
    provider: Box<dyn Provider>,
}

pub struct Host {
    sink: Sink,
    shared: Arc<Shared>,
    /// The profile directory. With one, nothing outside this process is changed.
    profile: Option<PathBuf>,
    hwnd: Option<HWND>,
    tray: Option<tray::Tray>,
    /// Whether the core keeps the island out of recordings and streams, as it last said:
    /// the tick in the tray's menu. (The core says so only when it is on at the start, and
    /// then whenever it changes, so this starts as off.)
    excluded: Arc<AtomicBool>,
    /// As the core last said, for the shell to present with.
    opacity: f32,
    hotkeys: hotkeys::Hotkeys,
    /// None without a window to drop on, or if OLE would not start.
    drag_drop: Option<dnd::DragDrop>,
    /// Asked for before the window existed, applied when it does: the latest of each.
    /// In a profile the hotkeys stay here for good.
    early_hotkeys: Option<Vec<HotkeySpec>>,
    early_exclusion: Option<bool>,
    providers: Vec<Running>,
    /// What `sync_needs` was last asked for.
    needs: Vec<Capability>,
    /// When each provider that will not start was last tried.
    failed: HashMap<Capability, Instant>,
    retry_timer: bool,
}

impl Host {
    /// Called first thing in `main`, before any window exists.
    pub fn new(sink: Sink) -> Host {
        logfile::init();
        log::info!("Isle {} starting, pid {}", env!("CARGO_PKG_VERSION"), std::process::id());
        let mut host = Host::bare(sink);
        host.profile = profile::dir();
        host.shared.testing.store(host.profile.is_some(), Ordering::Relaxed);
        if let Some(dir) = &host.profile {
            log::info!("profile {}: no tray icon, no hotkeys, nothing outside this process is changed", dir.display());
            if let Err(e) = std::fs::create_dir_all(dir.join("data")) {
                log::warn!("cannot create the profile's data directory: {e}");
            }
        }
        match pipe::start(pipe_name(), host.shared.clone(), host.sink.clone()) {
            Ok(()) => log::info!("listening on {}", pipe_name()),
            Err(e) => log::error!("no control pipe, the isle command will not reach this island: {e}"),
        }
        host.sink.send(SysEvent::Autostart(host.profile.is_none() && autostart::enabled()));
        host
    }

    /// A host that has not touched anything outside itself yet: no log, no pipe.
    pub(crate) fn bare(sink: Sink) -> Host {
        Host {
            sink,
            shared: Default::default(),
            profile: None,
            hwnd: None,
            tray: None,
            excluded: Default::default(),
            opacity: 1.0,
            hotkeys: Default::default(),
            drag_drop: None,
            early_hotkeys: None,
            early_exclusion: None,
            providers: Vec::new(),
            needs: Vec::new(),
            failed: HashMap::new(),
            retry_timer: false,
        }
    }

    /// True for a profile island, which must not take anything from the user, the keyboard included.
    pub fn in_profile(&self) -> bool {
        self.profile.is_some()
    }

    /// How solid the island is to be shown.
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Where config and state live for this user, or for this profile.
    pub fn env(&self) -> Env {
        // When the user logged in: no other login has that time, and the scripts of one end with it.
        let session = crate::util::session::info().map(|session| session.LogonTime.to_string());
        if let Some(dir) = &self.profile {
            return Env { config_path: Some(dir.join("config.json")), data_dir: Some(dir.join("data")), session, wall };
        }
        let config = std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Isle").join("config.json"));
        Env { config_path: config, data_dir: data_dir(), session, wall }
    }

    /// The island window now exists (tray icon, hotkeys and such need it).
    pub fn attach(&mut self, hwnd: HWND) {
        self.window(hwnd);
        if self.tray.is_none() && self.profile.is_none() {
            self.tray = tray::Tray::start(self.sink.clone(), self.excluded.clone());
        }
    }

    /// Lets files be dropped on the island window and dragged out of it, until it is destroyed.
    /// The calling thread must be the window's.
    pub fn accept_drops(&mut self, hwnd: HWND, to_local: dnd::ToLocal) {
        match dnd::DragDrop::start(hwnd, self.sink.clone(), to_local) {
            Ok(drag_drop) => self.drag_drop = Some(drag_drop),
            Err(e) => log::warn!("no drag and drop: {e}"),
        }
    }

    /// Takes note of the window and does what was asked of it before it existed.
    fn window(&mut self, hwnd: HWND) {
        self.hwnd = Some(hwnd);
        self.shared.hwnd.store(hwnd.0 as isize, Ordering::Relaxed);
        if self.profile.is_none() {
            if let Some(specs) = self.early_hotkeys.take() {
                self.set_hotkeys(hwnd, &specs);
            }
        }
        if let Some(on) = self.early_exclusion.take() {
            exec::exclude_from_capture(hwnd, on);
        }
    }

    fn set_hotkeys(&mut self, hwnd: HWND, specs: &[HotkeySpec]) {
        let refused = self.hotkeys.set(hwnd, specs);
        self.sink.send(SysEvent::HotkeysRefused(refused));
    }

    /// Whether an event still has to go to the core. A request whose client has given up is not
    /// carried out late: whoever made it has gone on without it, and would never undo it.
    pub fn wanted(&self, event: &SysEvent) -> bool {
        match event {
            SysEvent::Ipc(call) => call.call == 0 || pipe::awaited(&self.shared, call.call),
            _ => true,
        }
    }

    /// The shell offers every window message here first. Some(result) means "handled".
    pub fn wndproc(&mut self, _hwnd: HWND, msg: u32, wparam: WPARAM, _lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_HOTKEY => {
                let id = self.hotkeys.fired(wparam.0)?.to_string();
                self.sink.send(SysEvent::Hotkey(id));
            }
            WM_TIMER if wparam.0 == RETRY_TIMER => self.check_providers(),
            WM_DESTROY => {
                self.drag_drop = None; // now, while there still is a window to take the registration off
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// Has a provider whose thread has ended started again, after the usual wait. Its last report
    /// would otherwise stand for good. The shell calls this every couple of seconds.
    pub fn check_providers(&mut self) {
        let needs = std::mem::take(&mut self.needs);
        self.sync_needs(&needs);
    }

    /// Start the providers for these capabilities and stop the ones no longer listed.
    /// Cheap when nothing changes, so calling it on every pass of the loop is fine. A
    /// provider that fails to start is tried again every 30 seconds, from a timer on the
    /// island window, until it starts or is no longer needed.
    pub fn sync_needs(&mut self, needs: &[Capability]) {
        if self.needs != needs {
            self.needs = needs.to_vec();
        }
        let before = self.providers.len();
        self.providers.retain(|p| {
            let keep = needs.contains(&p.entry.capability);
            if !keep {
                log::info!("provider {} stopped", p.entry.name); // dropping it is what stops it
            }
            keep
        });
        let dead: Vec<_> = self.providers.extract_if(.., |p| !p.provider.alive()).map(|p| p.entry).collect();
        for entry in &dead {
            log::warn!("provider {} has ended by itself, starting it again in {} s", entry.name, RETRY_AFTER.as_secs());
            self.failed.insert(entry.capability, Instant::now());
        }
        let mut changed = self.providers.len() != before;
        let mut failed_now = !dead.is_empty();
        for entry in REGISTRY.iter().filter(|entry| needs.contains(&entry.capability)) {
            let tried = self.failed.get(&entry.capability).copied();
            let running = self.providers.iter().any(|p| p.entry.capability == entry.capability);
            if running || tried.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
                continue;
            }
            changed = true;
            match (entry.start)(self.sink.clone()) {
                Ok(provider) => {
                    log::info!("provider {} started", entry.name);
                    self.failed.remove(&entry.capability);
                    self.providers.push(Running { entry, provider });
                    continue;
                }
                // Said once; the retries stay out of the log.
                Err(e) if tried.is_none() => {
                    log::warn!("provider {} did not start, retrying every {} s: {e}", entry.name, RETRY_AFTER.as_secs())
                }
                Err(e) => log::debug!("provider {} still does not start: {e}", entry.name),
            }
            self.failed.insert(entry.capability, Instant::now());
            failed_now = true;
        }
        if changed {
            let name = |capability: &Capability| {
                REGISTRY.iter().find(|entry| entry.capability == *capability).map(|entry| entry.name)
            };
            let running = self.providers.iter().map(|p| p.entry.name).collect();
            let failed = needs.iter().filter(|c| self.failed.contains_key(*c)).filter_map(name).collect();
            *lock(&self.shared.providers) = (running, failed);
        }
        // The retry must not depend on how often the shell calls this, so a timer brings it around.
        let Some(hwnd) = self.hwnd else { return };
        let waiting = needs.iter().any(|c| self.failed.contains_key(c));
        if waiting && (failed_now || !self.retry_timer) {
            // A little over the limit, so the attempt is due when the timer fires.
            unsafe { SetTimer(Some(hwnd), RETRY_TIMER, RETRY_AFTER.as_millis() as u32 + 200, None) };
        } else if !waiting && self.retry_timer {
            let _ = unsafe { KillTimer(Some(hwnd), RETRY_TIMER) };
        }
        self.retry_timer = waiting;
    }

    /// Executes one command from the core. Returns false when the app should exit.
    pub fn dispatch(&mut self, cmd: Command) -> bool {
        if self.profile.is_some() {
            if let Some((name, answer)) = profile::refused(&cmd) {
                log::info!("profile: not executed: {name}");
                if let Some(event) = answer {
                    self.sink.send(event);
                }
                return true;
            }
        }
        let cmd = match cmd {
            // By value, and not offered to providers: an answer on the pipe is nobody else's business.
            Command::IpcReply { call, response } => {
                pipe::reply(&self.shared, call, response);
                return true;
            }
            cmd => cmd,
        };
        if let Command::ExcludeFromCapture(on) = &cmd {
            self.excluded.store(*on, Ordering::Relaxed);
        }
        match (&cmd, self.hwnd) {
            (Command::Quit, _) => {
                pipe::finish(&self.shared);
                // Teardown that hangs (a provider that will not stop, say) must not leave a
                // zombie behind that holds the pipe and the single-instance claim. (In a test the
                // process is the test runner, and it outlives the islands it quits.)
                if !cfg!(test) {
                    let _ = thread::Builder::new().name("isle-quit".into()).spawn(|| {
                        thread::sleep(Duration::from_secs(3));
                        log::error!("quitting took more than 3 s, so something is stuck: exiting anyway");
                        std::process::exit(1);
                    });
                }
            }
            (Command::OpenUri(uri), _) => exec::open_uri(uri),
            (Command::OpenPath(path), _) => exec::open_path(path),
            (Command::RevealPath(path), _) => exec::reveal_path(path),
            (Command::FocusWindow(window), _) => exec::focus_window(*window),
            (Command::SetAutostart(on), _) => {
                if let Err(e) = autostart::set(*on) {
                    log::warn!("autostart: {e}");
                }
                self.sink.send(SysEvent::Autostart(autostart::enabled()));
            }
            (Command::PlaySound(sound), _) => exec::play_sound(*sound),
            (Command::KeepAwake(on), _) => {
                if !exec::keep_awake(*on) {
                    log::warn!("KeepAwake({on}) failed");
                }
            }
            (Command::LockWorkstation, _) => exec::lock_workstation(),
            (Command::StartDrag(paths), _) => {
                let accepted = match &self.drag_drop {
                    Some(drag_drop) => drag_drop.drag_out(paths),
                    None => {
                        log::warn!("StartDrag: there is no drag and drop");
                        false
                    }
                };
                self.sink.send(SysEvent::DragFinished(accepted)); // always, or the core is left waiting
            }
            (Command::SetHotkeys(specs), Some(hwnd)) if self.profile.is_none() => self.set_hotkeys(hwnd, specs),
            (Command::SetHotkeys(specs), _) => {
                self.early_hotkeys = Some(specs.clone());
                if self.profile.is_some() {
                    self.sink.send(SysEvent::HotkeysRefused(Vec::new())); // nothing is registered, so nothing is refused
                }
            }
            (Command::ExcludeFromCapture(on), Some(hwnd)) => exec::exclude_from_capture(hwnd, *on),
            (Command::ExcludeFromCapture(on), None) => self.early_exclusion = Some(*on),
            (Command::SetOpacity(opacity), _) => self.opacity = *opacity,
            (Command::DisplayOff, Some(hwnd)) => exec::display_off(hwnd),
            (Command::DisplayOff, None) => log::warn!("DisplayOff before the window exists: ignored"),
            _ => {} // the rest is for providers, SetDarkMode included (the theme provider does it)
        }
        for running in &mut self.providers {
            running.provider.command(&cmd);
        }
        !matches!(cmd, Command::Quit)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        log::info!("Isle stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WS_EX_TOOLWINDOW,
        WS_POPUP,
    };

    #[test]
    fn the_wall_clock_is_the_system_time_with_a_real_utc_offset() {
        let now = wall();
        let system = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        assert!((now.unix_secs - system).abs() < 2.0, "{} is not {system}", now.unix_secs);
        assert_eq!(now.utc_offset_secs % 900, 0, "{}", now.utc_offset_secs);
        assert!(now.utc_offset_secs.abs() <= 14 * 3600, "{}", now.utc_offset_secs);
        let began = Instant::now();
        (0..1000).for_each(|_| assert_eq!(wall().utc_offset_secs, now.utc_offset_secs));
        println!("utc_offset_secs {}, 1000 calls took {:?}", now.utc_offset_secs, began.elapsed());
    }

    #[test]
    fn a_drag_of_nothing_that_exists_is_finished_at_once() {
        let window = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        };
        let hwnd = window.unwrap();
        let (sink, events) = Sink::channel();
        let mut host = Host::bare(sink);
        let refused = |host: &mut Host, paths: &[&str]| {
            assert!(host.dispatch(Command::StartDrag(paths.iter().map(|path| path.to_string()).collect())));
            assert!(matches!(events.try_recv(), Ok(SysEvent::DragFinished(false))));
        };
        refused(&mut host, &[r"C:\Windows"]); // exists, but there is no drag and drop yet
        host.accept_drops(hwnd, |_| Default::default());
        assert!(host.drag_drop.is_some());
        refused(&mut host, &[]);
        refused(&mut host, &[r"C:\no such folder\a.txt", "b.txt"]);
        assert_eq!(host.wndproc(hwnd, WM_DESTROY, WPARAM(0), LPARAM(0)), None, "the shell needs this one too");
        assert!(host.drag_drop.is_none());
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn a_provider_whose_thread_has_ended_is_dropped_and_started_again() {
        struct Dead;
        impl Provider for Dead {
            fn alive(&self) -> bool {
                false
            }
        }
        let theme = REGISTRY.iter().find(|entry| entry.capability == Capability::Theme).unwrap();
        let (sink, events) = Sink::channel();
        let mut host = Host::bare(sink);
        host.providers.push(Running { entry: theme, provider: Box::new(Dead) });
        host.needs = vec![Capability::Theme];
        host.check_providers();
        assert!(host.providers.is_empty());
        assert_eq!(*lock(&host.shared.providers), (vec![], vec!["theme"]));
        host.check_providers();
        assert!(host.providers.is_empty(), "not at once: it might die at once, every time");
        host.failed.insert(Capability::Theme, Instant::now() - RETRY_AFTER);
        host.check_providers();
        assert!(matches!(events.recv_timeout(Duration::from_secs(5)), Ok(SysEvent::Theme(_))));
        assert_eq!(*lock(&host.shared.providers), (vec!["theme"], vec![]));
        host.check_providers();
        assert_eq!(host.providers.len(), 1);
    }

    /// What the island's thread does whenever a view opens or closes. Not in here: the lock keys (their
    /// raw input is registered per process, and another test needs it), and what talks to a mouse or a monitor.
    #[test]
    fn starting_and_stopping_providers_holds_nobody_up() {
        let left_out = [Capability::LockKeys, Capability::Peripherals, Capability::Brightness];
        let needs: Vec<_> = REGISTRY.iter().map(|entry| entry.capability).filter(|c| !left_out.contains(c)).collect();
        let (sink, events) = Sink::channel();
        let mut host = Host::bare(sink);
        let mut slowest = (Duration::ZERO, "");
        // A moment in between, so that they are stopped at different points of their work.
        for wait in [0, 5, 40, 300, 1200] {
            for entry in REGISTRY.iter().filter(|entry| needs.contains(&entry.capability)) {
                let began = Instant::now();
                host.sync_needs(&[entry.capability]); // stops the one before, too
                slowest = slowest.max((began.elapsed(), entry.name));
            }
            host.sync_needs(&needs);
            assert_eq!(host.providers.len(), needs.len());
            thread::sleep(Duration::from_millis(wait));
            let began = Instant::now();
            host.sync_needs(&[]);
            slowest = slowest.max((began.elapsed(), "all of them"));
            while events.try_recv().is_ok() {}
            thread::sleep(Duration::from_millis(30));
            assert!(events.try_recv().is_err(), "a stopped provider sent something");
        }
        println!("the slowest call took {slowest:?}");
        assert!(slowest.0 < Duration::from_millis(100), "{slowest:?}");
    }

    #[test]
    fn a_profile_has_no_tray_icon_or_hotkeys_and_leaves_the_pc_alone() {
        struct Recorder(Arc<Mutex<Vec<Command>>>);
        impl Provider for Recorder {
            fn command(&mut self, cmd: &Command) {
                lock(&self.0).push(cmd.clone());
            }
        }
        let window = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        };
        let hwnd = window.unwrap();
        let take = || unsafe { RegisterHotKey(Some(hwnd), 1, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x79) };
        let release = || unsafe { UnregisterHotKey(Some(hwnd), 1) };
        let free = take().is_ok();
        if free {
            release().unwrap();
        }
        let (sink, events) = Sink::channel();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut host = Host::bare(sink);
        host.profile = Some(r"C:\some\profile".into());
        host.providers.push(Running { entry: &REGISTRY[0], provider: Box::new(Recorder(seen.clone())) });

        let specs = |id: &str| vec![HotkeySpec { id: id.into(), combo: "Ctrl+Alt+Shift+F10".into() }];
        assert!(host.dispatch(Command::SetHotkeys(specs("early"))));
        host.attach(hwnd);
        assert!(host.tray.is_none(), "no tray icon");
        assert_eq!(host.early_hotkeys, Some(specs("early")), "remembered, not registered");
        assert!(host.dispatch(Command::SetHotkeys(specs("late"))));
        assert_eq!(host.early_hotkeys, Some(specs("late")));
        for _ in ["early", "late"] {
            assert!(matches!(events.try_recv(), Ok(SysEvent::HotkeysRefused(refused)) if refused.is_empty()));
        }
        assert_eq!(host.hotkeys.fired(hotkeys::FIRST_ID as usize), None);
        if free {
            take().expect("the combination is still free");
            release().unwrap();
        }

        // The recorder is the only provider, so not even a broken filter would touch the volume.
        lock(&seen).clear();
        let peek = Command::PeekWindow { window: 1, max_width: 1, max_height: 1 };
        assert!(host.dispatch(Command::SetVolume(0.5)));
        assert!(host.dispatch(peek.clone()));
        assert_eq!(*lock(&seen), [peek], "providers only hear what is executed");
        assert!(events.try_recv().is_err());
        // Only after the filter has proved itself: this one would write to the registry.
        assert!(host.dispatch(Command::SetAutostart(true)));
        assert!(matches!(events.try_recv(), Ok(SysEvent::Autostart(false))));
        assert!(host.dispatch(Command::StartDrag(vec![r"C:\Windows".into()])));
        assert!(matches!(events.try_recv(), Ok(SysEvent::DragFinished(false))));

        let env = host.env();
        assert_eq!(env.config_path, Some(r"C:\some\profile\config.json".into()));
        assert_eq!(env.data_dir, Some(r"C:\some\profile\data".into()));
        drop(host);
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn the_opacity_is_kept_for_the_shell_to_present_with() {
        for profile in [None, Some(PathBuf::from(r"C:\some\profile"))] {
            let mut host = Host::bare(Sink::channel().0);
            host.profile = profile;
            assert_eq!(host.opacity(), 1.0, "solid until the core says otherwise");
            for opacity in [0.5, 1.0] {
                assert!(host.dispatch(Command::SetOpacity(opacity)));
                assert_eq!(host.opacity(), opacity);
            }
        }
    }

    /// Registers a real global hotkey for a moment, on a window that is never shown.
    /// Nothing presses the key: `WM_HOTKEY` is handed to `wndproc` directly.
    #[test]
    fn what_is_asked_of_the_window_before_it_exists_is_done_once_it_does() {
        let window = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        };
        let hwnd = window.unwrap();
        let exclusion = || {
            let mut affinity = u32::MAX;
            unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.unwrap();
            affinity
        };
        if unsafe { RegisterHotKey(Some(hwnd), 1, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x7B) }.is_err() {
            eprintln!("skipped: another app holds Ctrl+Alt+Shift+F12");
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
        unsafe { UnregisterHotKey(Some(hwnd), 1) }.unwrap();
        let spec = |id: &str| HotkeySpec { id: id.into(), combo: "Ctrl+Alt+Shift+F12".into() };
        let pressed = WPARAM(hotkeys::FIRST_ID as usize);

        let (sink, events) = Sink::channel();
        let mut host = Host::bare(sink);
        assert!(host.dispatch(Command::SetHotkeys(vec![spec("superseded")])));
        assert!(host.dispatch(Command::SetHotkeys(vec![spec("latest")])));
        assert!(host.dispatch(Command::ExcludeFromCapture(true)));
        assert_eq!(host.wndproc(hwnd, WM_HOTKEY, pressed, LPARAM(0)), None, "no hotkey without a window");
        assert_eq!(exclusion(), WDA_NONE.0);

        assert!(events.try_recv().is_err(), "no answer about hotkeys before there are any");

        host.window(hwnd);
        assert!(matches!(events.try_recv(), Ok(SysEvent::HotkeysRefused(refused)) if refused.is_empty()));
        assert_eq!(exclusion(), WDA_EXCLUDEFROMCAPTURE.0, "the exclusion asked for earlier is on");
        assert_eq!(host.wndproc(hwnd, WM_HOTKEY, pressed, LPARAM(0)), Some(LRESULT(0)));
        assert!(
            matches!(events.try_recv(), Ok(SysEvent::Hotkey(id)) if id == "latest"),
            "the last set asked for is the one registered"
        );

        // With a window, the same commands act at once.
        assert!(host.dispatch(Command::ExcludeFromCapture(false)));
        assert_eq!(exclusion(), WDA_NONE.0);
        let broken = HotkeySpec { id: "broken".into(), combo: "Ctrl+Nope".into() };
        assert!(host.dispatch(Command::SetHotkeys(vec![spec("fine"), broken])));
        assert!(matches!(events.try_recv(), Ok(SysEvent::HotkeysRefused(refused)) if refused == ["broken"]));
        assert!(host.dispatch(Command::SetHotkeys(Vec::new())));
        assert!(matches!(events.try_recv(), Ok(SysEvent::HotkeysRefused(refused)) if refused.is_empty()));
        assert_eq!(host.wndproc(hwnd, WM_HOTKEY, pressed, LPARAM(0)), None);
        drop(host);
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

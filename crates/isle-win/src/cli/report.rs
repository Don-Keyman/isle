//! One activity for something this process does. Reporting has a thread of its own, so an
//! island that is slow, stuck or missing never holds up the work.
//!
//! It also looks after Ctrl+C and the closing of the console, so that neither leaves a dead
//! activity on the island.

use super::progress::Throttle;
use super::{send_to, with, Failure};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

/// How long the process stays around at the end to get its last messages out.
const PATIENCE: Duration = Duration::from_secs(2);
/// The same when the console closes. Windows kills the process after about five seconds.
const LAST_PATIENCE: Duration = Duration::from_secs(1);

/// Ctrl+C or Ctrl+Break was pressed, or the console closes on a command without a report.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// How the console handler reaches the activity of this process.
static CURRENT: OnceLock<Sender<Message>> = OnceLock::new();

enum Message {
    Progress(f64),
    End(Value),
    /// The process is about to be ended: cancel at once. The sender is dropped when that is done.
    Closing(Sender<()>),
}

pub struct Report {
    messages: Sender<Message>,
    /// Disconnects when the thread is through.
    finished: Receiver<()>,
}

impl Report {
    /// Starts the activity `start` describes, without progress for now. If the island is
    /// not there or refuses it, nothing more is sent. From here on Ctrl+C no longer ends
    /// this process. There is one report per process.
    pub fn start(start: Map<String, Value>) -> Report {
        let (messages, inbox) = mpsc::channel();
        let _ = CURRENT.set(messages.clone());
        catch_interrupts();
        let (alive, finished) = mpsc::channel();
        // If the thread cannot start, its closure is dropped, which reads as "no island".
        let _ = thread::Builder::new().name("isle-report".into()).spawn(move || {
            let _alive: Sender<()> = alive;
            deliver(start, &inbox);
        });
        Report { messages, finished }
    }

    /// Reports progress, 0 to 1. False once nobody is interested any more.
    pub fn progress(&self, value: f64) -> bool {
        self.messages.send(Message::Progress(value)).is_ok()
    }

    /// Ends the activity and waits for that to arrive, though not for long.
    pub fn end(self, result: &str, message: Option<String>) {
        let mut end = json!({ "result": result });
        if let Some(message) = message {
            end["message"] = message.into();
        }
        let _ = self.messages.send(Message::End(end));
        let _ = self.finished.recv_timeout(PATIENCE);
    }
}

/// From here on Ctrl+C and Ctrl+Break no longer end this process: `interrupted` says that
/// one was pressed. A report does this by itself. A command without one calls it, and
/// then ends what it has on the island when `interrupted` says so.
pub fn catch_interrupts() {
    if let Err(e) = unsafe { SetConsoleCtrlHandler(Some(on_console_event), true) } {
        log::warn!("cannot handle Ctrl+C: {e}");
    }
}

/// Whether Ctrl+C or Ctrl+Break was pressed since they are caught. A command without a
/// report hears the same way that its console is closing.
pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// The system calls this on a thread of its own. It only passes a message on, so it cannot
/// get in the way of a request in flight, and that request stays ahead of the end.
/// Unlike ignoring Ctrl+C through the system, a handler is not inherited by the command.
unsafe extern "system" fn on_console_event(event: u32) -> BOOL {
    if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
        INTERRUPTED.store(true, Ordering::SeqCst);
        return true.into(); // dealt with
    }
    // The console closes, or the user logs off.
    match CURRENT.get() {
        Some(messages) => {
            let (done, wait) = mpsc::channel();
            if messages.send(Message::Closing(done)).is_ok() {
                let _ = wait.recv_timeout(LAST_PATIENCE);
            }
        }
        // No report: the command hears of it as of Ctrl+C, and has this long to act on it.
        None => {
            INTERRUPTED.store(true, Ordering::SeqCst);
            thread::sleep(LAST_PATIENCE);
        }
    }
    false.into() // and now the process ends
}

/// The activity on the island. A connection per request: an idle one could lose its seat on the
/// island before the end.
struct Activity {
    /// The arguments of `start`.
    start: Value,
    began: Instant,
    /// The process of the island that has it.
    island: u32,
    /// It was started again, so the island counts its time from then.
    moved: bool,
}

impl Activity {
    /// None if the island is not there or refuses.
    fn new(start: Map<String, Value>) -> Option<Activity> {
        let start = with(start, json!({ "indeterminate": true }));
        let (_, island) = send_to("activities", "start", start.clone()).ok()?;
        Some(Activity { start, began: Instant::now(), island, moved: false })
    }

    fn update(&mut self, progress: f64) {
        if self.lost("update", json!({ "progress": progress })) && self.start_again() {
            self.lost("update", json!({ "progress": progress }));
        }
    }

    fn end(&mut self, end: Value) {
        let cancelled = end["result"] == "cancel";
        let sent = self.described(end.clone());
        if self.lost("end", sent) && !cancelled && self.start_again() {
            self.lost("end", self.described(end));
        }
    }

    /// The ending with the time it really took, if the island cannot know that.
    fn described(&self, mut end: Value) -> Value {
        if self.moved && end["result"] != "cancel" {
            let time = duration(self.began.elapsed());
            end["message"] = match end["message"].as_str() {
                Some(message) => format!("{message} after {time}"),
                None => format!("Done in {time}"),
            }
            .into();
        }
        end
    }

    /// Sends a change. True if it found an island without the activity that is not the one it was
    /// started on: Isle has been restarted. When it is the same one, somebody has dismissed the
    /// activity there, and it stays away.
    fn lost(&self, cmd: &str, args: Value) -> bool {
        let Value::Object(args) = args else { return false };
        match send_to("activities", cmd, with(args, json!({ "id": self.start["id"] }))) {
            Err(Failure::Refused(why, island)) => why.starts_with("no such activity") && island != self.island,
            _ => false,
        }
    }

    fn start_again(&mut self) -> bool {
        let Ok((_, island)) = send_to("activities", "start", self.start.clone()) else { return false };
        (self.island, self.moved) = (island, true);
        true
    }
}

/// `45s`, `1m 12s`, `2h 5m 0s`: as the island writes it.
fn duration(time: Duration) -> String {
    let secs = time.as_secs();
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, s) => format!("{h}h {m}m {s}s"),
    }
}

fn deliver(start: Map<String, Value>, inbox: &Receiver<Message>) {
    let Some(mut activity) = Activity::new(start) else { return };
    let mut throttle = Throttle::default();
    loop {
        let message = match throttle.wait(Instant::now()) {
            Some(wait) => inbox.recv_timeout(wait),
            None => inbox.recv().map_err(RecvTimeoutError::from),
        };
        let end = match message {
            Ok(Message::Progress(value)) => {
                throttle.offer(value);
                None
            }
            Ok(Message::End(end)) => {
                // The newest value still goes out first, in its own time.
                thread::sleep(throttle.wait(Instant::now()).unwrap_or_default());
                Some(end)
            }
            Ok(Message::Closing(_done)) => return activity.end(json!({ "result": "cancel" })),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if let Some(value) = throttle.take(Instant::now()) {
            activity.update(value);
        }
        if let Some(end) = end {
            return activity.end(end);
        }
    }
}

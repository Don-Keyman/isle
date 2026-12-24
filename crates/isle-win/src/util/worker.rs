//! A provider's thread: silent from the moment its provider is dropped, even if it is stuck in an OS call.

use crate::provider::{Provider, Sink};
use isle_core::sys::SysEvent;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

#[derive(Default)]
struct Gate {
    stopped: AtomicBool,
    /// Held while an event is sent, so that none slips out just after the worker was told to stop.
    sending: Mutex<()>,
}

/// The thread's way to report. Sends nothing once the worker is told to stop.
pub struct WorkerSink {
    sink: Sink,
    gate: Arc<Gate>,
}

impl WorkerSink {
    pub fn stopped(&self) -> bool {
        self.stop_flag().load(Ordering::SeqCst)
    }

    /// The same as a flag, for code that does not need the rest.
    pub fn stop_flag(&self) -> &AtomicBool {
        &self.gate.stopped
    }

    pub fn send(&self, ev: SysEvent) {
        let _sending = self.gate.sending.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.stopped() {
            self.sink.send(ev);
        }
    }
}

/// Dropping it signals the thread and leaves it to finish by itself. The island's thread does the
/// dropping, and an OS call on a provider's thread can take any time at all.
pub struct Worker {
    gate: Arc<Gate>,
    thread: JoinHandle<()>,
}

impl Worker {
    pub fn spawn(name: &str, sink: Sink, run: impl FnOnce(WorkerSink) + Send + 'static) -> std::io::Result<Worker> {
        let gate = Arc::new(Gate::default());
        let sink = WorkerSink { sink, gate: gate.clone() };
        let thread = std::thread::Builder::new().name(name.into()).spawn(move || run(sink))?;
        Ok(Worker { gate, thread })
    }

    /// Call before waking the thread to stop it, so that it cannot send in between.
    pub fn signal(&self) {
        let _sending = self.gate.sending.lock().unwrap_or_else(PoisonError::into_inner);
        self.gate.stopped.store(true, Ordering::SeqCst);
    }

    /// False once the thread has ended, whatever ended it.
    pub fn alive(&self) -> bool {
        !self.thread.is_finished()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.signal();
    }
}

/// A provider that takes no commands and whose thread waits on a channel between its looks.
struct Watch {
    /// Dropped first: silent before the lost sender wakes the thread.
    worker: Worker,
    _wake: Sender<()>,
}

impl Provider for Watch {
    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

/// Starts such a provider. `run` ends when its receiver is disconnected.
pub fn watch(
    name: &str,
    sink: Sink,
    run: impl FnOnce(WorkerSink, Receiver<()>) + Send + 'static,
) -> windows::core::Result<Box<dyn Provider>> {
    let (wake, stopped) = mpsc::channel();
    let worker = Worker::spawn(name, sink, move |sink| run(sink, stopped))?;
    Ok(Box::new(Watch { worker, _wake: wake }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_stuck_thread_cannot_send_after_drop_and_does_not_stall_it() {
        let (sink, events) = Sink::channel();
        let (release, stuck) = mpsc::channel::<()>();
        let worker = Worker::spawn("test", sink, move |sink| {
            sink.send(SysEvent::Autostart(true));
            let _ = stuck.recv();
            sink.send(SysEvent::Autostart(false));
        })
        .unwrap();
        assert!(matches!(events.recv(), Ok(SysEvent::Autostart(true))));
        assert!(worker.alive());
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < Duration::from_millis(5), "took {:?}", start.elapsed());
        release.send(()).unwrap();
        // An error means the thread ended and dropped its sink without sending again.
        assert!(events.recv().is_err());
    }

    #[test]
    fn a_thread_that_ended_by_itself_is_not_alive() {
        let worker = Worker::spawn("test", Sink::channel().0, |_| panic!("a test of a provider that panics")).unwrap();
        let start = Instant::now();
        while worker.alive() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

//! Provider plumbing: how OS watchers hand events to the island's thread.

use isle_core::sys::{Capability, Command, SysEvent};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_NOTIMPL, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the island window whenever an event is queued, so its loop wakes up.
pub const WM_ISLE_WAKE: u32 = WM_APP + 1;

/// Cloneable handle that providers use to report events from any thread.
#[derive(Clone)]
pub struct Sink {
    tx: mpsc::Sender<SysEvent>,
    wake: Arc<AtomicIsize>,
}

impl Sink {
    pub fn channel() -> (Sink, mpsc::Receiver<SysEvent>) {
        let (tx, rx) = mpsc::channel();
        (Sink { tx, wake: Arc::new(AtomicIsize::new(0)) }, rx)
    }

    /// The window to poke when events arrive. Call once the island window exists.
    pub fn set_wake_window(&self, hwnd: HWND) {
        self.wake.store(hwnd.0 as isize, Ordering::Relaxed);
    }

    pub fn send(&self, ev: SysEvent) {
        if self.tx.send(ev).is_err() {
            return; // receiver gone: the app is shutting down
        }
        let hwnd = self.wake.load(Ordering::Relaxed);
        if hwnd != 0 {
            // A failure here only means the window is already gone.
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_ISLE_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// A running OS watcher. Dropping it happens on the island's thread: it must silence the watcher
/// at once and tell its threads to end, and may wait for them only if they answer at once.
pub trait Provider {
    /// Every `Command` is offered to every running provider. Ignore what is not yours.
    fn command(&mut self, _cmd: &Command) {}
    /// False once the thread that does the watching has ended (a failed call, a panic). The host
    /// then drops the provider and starts it again later.
    fn alive(&self) -> bool {
        true
    }
}

pub struct ProviderEntry {
    pub capability: Capability,
    /// Name used by `isle probe <name>`.
    pub name: &'static str,
    /// Must return quickly and must not rely on the caller pumping messages:
    /// spawn your own thread (and message-only window, if you need one).
    /// Report the current state right away, then changes.
    pub start: fn(Sink) -> Result<Box<dyn Provider>>,
}

pub fn not_implemented(what: &str) -> Error {
    Error::new(E_NOTIMPL, format!("{what}: not implemented yet"))
}

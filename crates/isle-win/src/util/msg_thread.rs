//! A thread with a message-only window: what a provider needs to receive window messages
//! without the island's own loop knowing about it.

use crate::provider::Provider;
use std::sync::mpsc;
use std::thread::JoinHandle;
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A power or session message, forwarded to the handler: `wParam` is the original message
/// and `lParam` its `wParam`. (The original `lParam` may be a dead pointer by then.)
pub const WM_RELAY: u32 = WM_APP + 1;

/// Dropping it quits the thread's loop, drops the handler there and joins: raw input is registered
/// per process, so the old registration has to be gone before a new thread makes its own.
/// Only for handlers that answer at once.
pub struct MsgThread {
    id: u32,
    join: Option<JoinHandle<()>>,
}

impl Provider for MsgThread {
    fn alive(&self) -> bool {
        self.join.as_ref().is_some_and(|join| !join.is_finished())
    }
}

impl MsgThread {
    /// `init` runs on the new thread and returns the handler, which sees every posted message.
    pub fn spawn<H: FnMut(&MSG)>(name: &str, init: impl FnOnce(HWND) -> H + Send + 'static) -> Result<MsgThread> {
        let (tx, rx) = mpsc::channel();
        let body = move || {
            let hwnd = match create_window() {
                Ok(hwnd) => hwnd,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let _ = tx.send(Ok(unsafe { GetCurrentThreadId() }));
            let mut handler = init(hwnd);
            let mut msg = MSG::default();
            // > 0: GetMessageW returns -1 on failure.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                handler(&msg);
                unsafe { DispatchMessageW(&msg) };
            }
            drop(handler);
            let _ = unsafe { DestroyWindow(hwnd) };
        };
        let join = std::thread::Builder::new().name(name.into()).spawn(body).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        let id = rx.recv().map_err(|e| Error::new(E_FAIL, e.to_string()))??;
        Ok(MsgThread { id, join: Some(join) })
    }
}

impl Drop for MsgThread {
    fn drop(&mut self) {
        if !self.alive() {
            return;
        }
        if let Err(e) = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) } {
            log::warn!("cannot stop a provider thread: {e}");
            return; // joining would hang
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn create_window() -> Result<HWND> {
    let class = w!("IsleMessageOnly");
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        // Fails harmlessly when another provider registered it first.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: class, ..Default::default() });
        CreateWindowExW(Default::default(), class, w!(""), Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None)
    }
}

/// Sent messages skip the queue, so the ones providers want are posted back into it.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if matches!(msg, WM_POWERBROADCAST | WM_WTSSESSION_CHANGE) {
            let _ = PostThreadMessageW(GetCurrentThreadId(), WM_RELAY, WPARAM(msg as usize), LPARAM(wparam.0 as isize));
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Sink;
    use crate::providers::{lockkeys, power, presence, theme};
    use std::sync::Mutex;
    use std::time::Duration;
    use windows::core::Owned;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::RegisterPowerSettingNotification;
    use windows::Win32::System::SystemServices::GUID_ACDC_POWER_SOURCE;

    static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Recorder;
    impl log::Log for Recorder {
        fn enabled(&self, m: &log::Metadata) -> bool {
            ["presence", "theme", "lockkeys", "power"].iter().any(|name| m.target().ends_with(name))
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                WARNINGS.lock().unwrap().push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }

    #[test]
    fn providers_start_stop_and_restart_cleanly() {
        log::set_logger(&Recorder).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
        for start in [presence::start, theme::start, lockkeys::start, power::start] {
            for _ in 0..2 {
                let (sink, events) = Sink::channel();
                let provider = start(sink).unwrap();
                events.recv_timeout(Duration::from_secs(5)).unwrap();
                drop(provider);
                // Joined: the thread's sender is gone too.
                while events.try_recv().is_ok() {}
                assert_eq!(events.try_recv().unwrap_err(), mpsc::TryRecvError::Disconnected);
            }
        }
        assert_eq!(*WARNINGS.lock().unwrap(), Vec::<String>::new());
    }

    /// Windows sends the current value on registration, which shows that sent messages get through.
    #[test]
    fn relays_power_messages() {
        let (tx, rx) = mpsc::channel();
        let _thread = MsgThread::spawn("test", move |hwnd| {
            let sub = unsafe { Owned::new(RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_ACDC_POWER_SOURCE, DEVICE_NOTIFY_WINDOW_HANDLE).unwrap()) };
            move |msg: &MSG| {
                let _keep = &sub;
                if msg.message == WM_RELAY {
                    let _ = tx.send(msg.wParam.0 as u32);
                }
            }
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(WM_POWERBROADCAST));
    }
}

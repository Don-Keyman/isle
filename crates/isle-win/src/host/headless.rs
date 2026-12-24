//! `isle-app --headless`: the island without its window. The core, the host and the
//! providers all run; nothing is drawn. This is how the host is tested on its own.

use super::Host;
use crate::provider::Sink;
use isle_core::app::App;
use isle_core::sys::{Command, SysEvent};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::WAIT_FAILED;
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Same contract as `shell::run`.
pub fn run_headless(mut app: App, mut host: Host, sink: Sink, events: Receiver<SysEvent>) -> i32 {
    // A message-only window: something for the sink to wake and for hotkeys to belong to.
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("Isle"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    };
    let hwnd = match hwnd {
        Ok(hwnd) => hwnd,
        Err(e) => {
            log::error!("headless: cannot create the message window: {e}");
            return 1;
        }
    };
    sink.set_wake_window(hwnd);
    host.attach(hwnd);
    log::info!("running headless");

    let start = Instant::now();
    let mut running = true;
    while running {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if host.wndproc(msg.hwnd, msg.message, msg.wParam, msg.lParam).is_none() {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        for event in events.try_iter() {
            log::debug!("event {}", brief_event(&event));
            if host.wanted(&event) {
                app.handle(event);
            }
        }
        let update = app.update(start.elapsed().as_secs_f64());
        host.sync_needs(&app.needs());
        // Every command of the batch is dispatched even after Quit, so nothing queued behind it is lost.
        for command in app.take_commands() {
            log::debug!("command {}", brief_command(&command));
            running &= host.dispatch(command);
        }
        if running {
            let wait = match update.next_wake {
                _ if update.animating => 16,
                Some(seconds) => ((seconds * 1000.0).ceil() as u32).max(1),
                None => INFINITE,
            };
            if unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) } == WAIT_FAILED {
                std::thread::sleep(Duration::from_millis(50)); // never spin, whatever went wrong
            }
        }
    }
    let _ = unsafe { DestroyWindow(hwnd) };
    0
}

/// One log line's worth of an event or command.
fn brief(value: &impl std::fmt::Debug) -> String {
    format!("{value:?}").chars().take(300).collect()
}

/// What the user copied, was notified of or was sent over the pipe is named in the log, never shown.
fn brief_event(event: &SysEvent) -> String {
    match event {
        SysEvent::Clipboard(_) => "Clipboard".into(),
        SysEvent::Notification(_) => "Notification".into(),
        SysEvent::Ipc(_) => "Ipc".into(),
        other => brief(other),
    }
}

/// The same for the answer that goes back over the pipe and for the files dragged out.
fn brief_command(command: &Command) -> String {
    match command {
        Command::IpcReply { .. } => "IpcReply".into(),
        Command::StartDrag(_) => "StartDrag".into(),
        other => brief(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::ipc::{Request, Response};
    use isle_core::sys::{ClipContent, ClipItem, IpcCall, ToastInfo};

    #[test]
    fn private_content_is_named_in_the_log_and_never_shown() {
        let secret = "hunter2";
        let request = Request::new("activities", "start", serde_json::json!({ "title": secret }));
        let clip = ClipItem { seq: 1, content: ClipContent::Text { preview: secret.into(), chars: 7 }, restorable: true };
        let toast = ToastInfo { title: secret.into(), body: secret.into(), ..Default::default() };
        assert_eq!(brief_event(&SysEvent::Ipc(IpcCall { call: 1, request })), "Ipc");
        assert_eq!(brief_event(&SysEvent::Clipboard(clip)), "Clipboard");
        assert_eq!(brief_event(&SysEvent::Notification(toast)), "Notification");
        let reply = Command::IpcReply { call: 1, response: Response::data(secret.into()) };
        assert_eq!(brief_command(&reply), "IpcReply");
        assert_eq!(brief_command(&Command::StartDrag(vec![secret.into()])), "StartDrag");
        // Everything else is still shown, cut to one line's worth.
        assert_eq!(brief_event(&SysEvent::Autostart(true)), "Autostart(true)");
        assert_eq!(brief_command(&Command::Quit), "Quit");
        assert_eq!(brief_event(&SysEvent::Hotkey("x".repeat(500))).chars().count(), 300);
    }
}

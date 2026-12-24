//! Toast notifications from other apps via the notification listener. Emits SysEvent::Notification*; executes RequestNotificationAccess/DismissNotification.
//!
//! Notifications are private: nothing here may log their text.

use crate::provider::{Provider, Sink};
use crate::util::winrt_image;
use crate::util::worker::{Worker, WorkerSink};
use isle_core::image::SharedImage;
use isle_core::sys::{AccessState, Command, SysEvent, ToastInfo};
use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use windows::core::Result;
use windows::Foundation::Size;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

const POLL: Duration = Duration::from_millis(1500);
const LOGO_PX: u32 = 64;

enum Msg {
    RequestAccess,
    Dismiss(u32),
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn("notifications", sink, move |sink| {
        if let Err(e) = run(&sink, &rx) {
            log::warn!("notifications: the listener is not available: {e}");
        }
    })?;
    Ok(Box::new(Notifications { tx, worker }))
}

/// Dropping the sender ends the thread's wait.
struct Notifications {
    tx: mpsc::Sender<Msg>,
    worker: Worker,
}

impl Drop for Notifications {
    fn drop(&mut self) {
        self.worker.signal();
    }
}

impl Provider for Notifications {
    fn command(&mut self, cmd: &Command) {
        let msg = match cmd {
            Command::RequestNotificationAccess => Msg::RequestAccess,
            Command::DismissNotification(id) => Msg::Dismiss(*id),
            _ => return,
        };
        let _ = self.tx.send(msg); // fails only if the listener was unavailable, which is logged
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

fn access_state(status: UserNotificationListenerAccessStatus) -> AccessState {
    match status {
        UserNotificationListenerAccessStatus::Allowed => AccessState::Allowed,
        UserNotificationListenerAccessStatus::Denied => AccessState::Denied,
        _ => AccessState::Unknown,
    }
}

fn run(sink: &WorkerSink, rx: &mpsc::Receiver<Msg>) -> Result<()> {
    let listener = UserNotificationListener::Current()?;
    let mut access = None;
    // None until the toasts that were already there are known.
    let mut seen: Option<HashSet<u32>> = None;
    while !sink.stopped() {
        // Checked every time because access can be granted or revoked in Settings.
        match listener.GetAccessStatus().map(access_state) {
            Ok(now) => {
                if access != Some(now) {
                    access = Some(now);
                    sink.send(SysEvent::NotificationAccess(now));
                }
                if now != AccessState::Allowed {
                    seen = None;
                } else if let Err(e) = poll(&listener, &mut seen, sink) {
                    log::debug!("notifications: poll failed: {e}");
                }
            }
            Err(e) => log::debug!("notifications: cannot read the access status: {e}"),
        }
        match rx.recv_timeout(POLL) {
            // Asked for before the provider was stopped: nobody expects the prompt any more.
            Ok(_) if sink.stopped() => {}
            Ok(Msg::RequestAccess) => {
                // The only call that may show the Windows consent prompt. The new state is read above.
                if let Err(e) = listener.RequestAccessAsync().and_then(|op| op.join()) {
                    log::warn!("notifications: access request failed: {e}");
                }
            }
            Ok(Msg::Dismiss(id)) => {
                if let Err(e) = listener.RemoveNotification(id) {
                    log::warn!("notifications: dismiss failed: {e}");
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn poll(listener: &UserNotificationListener, seen: &mut Option<HashSet<u32>>, sink: &WorkerSink) -> Result<()> {
    let mut toasts: Vec<(u32, UserNotification)> = Vec::new();
    for toast in listener.GetNotificationsAsync(NotificationKinds::Toast)?.join()? {
        toasts.push((toast.Id()?, toast));
    }
    let ids: HashSet<u32> = toasts.iter().map(|(id, _)| *id).collect();
    if let Some(before) = seen.as_ref() {
        let (new, removed) = changes(before, &ids);
        for id in removed {
            sink.send(SysEvent::NotificationRemoved(id));
        }
        toasts.retain(|(id, _)| new.contains(id));
        toasts.sort_by_key(|(_, t)| t.CreationTime().map(|time| time.universal_time).unwrap_or_default());
        for (id, toast) in &toasts {
            sink.send(SysEvent::Notification(describe(*id, toast)));
        }
    }
    *seen = Some(ids);
    Ok(())
}

/// Ids that appeared and ids that went away between two polls.
fn changes(before: &HashSet<u32>, now: &HashSet<u32>) -> (HashSet<u32>, HashSet<u32>) {
    (now - before, before - now)
}

/// Any part an app leaves out stays empty.
fn describe(id: u32, toast: &UserNotification) -> ToastInfo {
    let (title, body) = split_text(texts(toast).unwrap_or_default());
    let display = toast.AppInfo().and_then(|app| app.DisplayInfo());
    let app_name = display.as_ref().ok().and_then(|d| d.DisplayName().ok()).map(|n| n.to_string_lossy()).unwrap_or_default();
    let icon = display.ok().and_then(|d| -> Option<SharedImage> {
        let logo = d.GetLogo(Size { Width: LOGO_PX as f32, Height: LOGO_PX as f32 }).ok()?;
        winrt_image::decode(&logo.into(), LOGO_PX)
    });
    ToastInfo { id, app_name, title, body, icon }
}

fn texts(toast: &UserNotification) -> Result<Vec<String>> {
    let binding = toast.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    binding.GetTextElements()?.into_iter().map(|t| Ok(t.Text()?.to_string_lossy())).collect()
}

/// The first text is the title, the rest is the body, one per line.
fn split_text(texts: Vec<String>) -> (String, String) {
    let mut texts = texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty());
    let title = texts.next().unwrap_or_default().to_string();
    (title, texts.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_text_is_the_title() {
        let split = |t: &[&str]| split_text(t.iter().map(|s| s.to_string()).collect());
        assert_eq!(split(&["Title", "one", "two"]), ("Title".into(), "one\ntwo".into()));
        assert_eq!(split(&["Title"]), ("Title".into(), String::new()));
        assert_eq!(split(&["", " Title ", "", "one"]), ("Title".into(), "one".into()));
        assert_eq!(split(&[]), (String::new(), String::new()));
    }

    #[test]
    fn changes_between_polls() {
        let set = |ids: &[u32]| ids.iter().copied().collect::<HashSet<_>>();
        assert_eq!(changes(&set(&[1, 2]), &set(&[2, 3])), (set(&[3]), set(&[1])));
        assert_eq!(changes(&set(&[1]), &set(&[1])), (set(&[]), set(&[])));
    }
}

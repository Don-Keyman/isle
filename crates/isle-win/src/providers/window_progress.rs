//! Progress scraped from other apps: percentages in window titles and Explorer file-operation dialogs. Emits SysEvent::WindowProgress.

use crate::provider::{Provider, Sink};
use crate::util::{apps, strings::from_wide, worker::watch};
use isle_core::image::SharedImage;
use isle_core::scrape::{parse_percent, TitleTracker};
use isle_core::sys::{ProgressSource, SysEvent, WindowProgress};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use windows::core::{Result, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

const ICON_SIZE: u32 = 48;

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    watch("window_progress", sink, |sink, stopped| {
        let start = Instant::now();
        let mut tracker = TitleTracker::default();
        let mut identities: HashMap<u64, Identity> = HashMap::new();
        let mut fractions = HashMap::new();
        let mut last = None;
        loop {
            // A failed enumeration is not an empty desktop: keep what we have until the next one.
            if let Some(windows) = windows() {
                let now = start.elapsed().as_secs_f64();
                let now = progress(&mut tracker, now, windows, &mut identities, &mut fractions);
                if last.as_ref() != Some(&now) {
                    sink.send(SysEvent::WindowProgress(now.clone()));
                    last = Some(now);
                }
            }
            if stopped.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    })
}

/// App name and icon of a window that is in progress, looked up once.
type Identity = (String, Option<SharedImage>);

fn progress(
    tracker: &mut TitleTracker,
    now: f64,
    windows: Vec<(u64, String)>,
    identities: &mut HashMap<u64, Identity>,
    fractions: &mut HashMap<u64, f32>,
) -> Vec<WindowProgress> {
    let (dialogs, others): (Vec<_>, Vec<_>) = windows.into_iter().partition(|(id, _)| is_file_operation(*id));
    let titles = tracker.update(now, &others).into_iter().map(|p| WindowProgress {
        window: p.id,
        source: ProgressSource::Title,
        title: p.title,
        fraction: p.fraction,
        ..Default::default()
    });
    let mut all: Vec<_> = file_operations(dialogs, fractions).into_iter().chain(titles).collect();
    identities.retain(|id, _| all.iter().any(|p| p.window == *id));
    for p in &mut all {
        let (name, icon) = identities.entry(p.window).or_insert_with(|| identify(p.window)).clone();
        (p.app_name, p.icon) = (name, icon);
    }
    all
}

/// Explorer's dialogs. Their titles have no percentage while they calculate or wait for an answer, so
/// `fractions` keeps the last one of each dialog that is open.
fn file_operations(dialogs: Vec<(u64, String)>, fractions: &mut HashMap<u64, f32>) -> Vec<WindowProgress> {
    *fractions = dialogs
        .iter()
        .map(|(window, title)| {
            let known = parse_percent(title).map(|(fraction, _)| fraction);
            (*window, known.or_else(|| fractions.get(window).copied()).unwrap_or(0.0))
        })
        .collect();
    let operation = |(window, _): (u64, String)| WindowProgress {
        window,
        source: ProgressSource::FileOperation,
        fraction: fractions[&window],
        // What is left of its title is a bare "complete", in the user's language.
        title: "File operation".into(),
        ..Default::default()
    };
    dialogs.into_iter().map(operation).collect()
}

fn identify(window: u64) -> Identity {
    let exe = apps::exe_for_pid(pid_of(HWND(window as *mut c_void)));
    (exe.map(|exe| apps::name_for_exe(&exe)).unwrap_or_default(), apps::icon_for_window(window, ICON_SIZE))
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn is_file_operation(window: u64) -> bool {
    let mut class = [0u16; 64];
    unsafe { GetClassNameW(HWND(window as *mut c_void), &mut class) };
    from_wide(&class) == "OperationStatusWindow"
}

/// Handle and title of every titled window the user can see that is not ours.
fn windows() -> Option<Vec<(u64, String)>> {
    unsafe extern "system" fn visit(hwnd: HWND, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<(u64, String)>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || pid_of(hwnd) == std::process::id() {
                return true.into();
            }
            // Cloaked: on another virtual desktop, or a suspended store app.
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            // Reads the title Windows keeps for other processes, so a hung app cannot block this.
            let mut title = [0u16; 512];
            if cloaked == 0 && GetWindowTextW(hwnd, &mut title) > 0 {
                out.push((hwnd.0 as u64, from_wide(&title)));
            }
        }
        true.into()
    }
    let mut out: Vec<(u64, String)> = Vec::new();
    unsafe { EnumWindows(Some(visit), LPARAM(&raw mut out as isize)) }.ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_ends_the_thread() {
        // At once, and in the middle of the wait between two looks.
        for wait in [0, 300] {
            let (sink, events) = Sink::channel();
            let provider = start(sink).expect("starts");
            std::thread::sleep(Duration::from_millis(wait));
            let asked = Instant::now();
            drop(provider);
            assert!(asked.elapsed() < Duration::from_millis(50), "took {:?}", asked.elapsed());
            while events.try_recv().is_ok() {}
            // The thread owned the only sender.
            assert_eq!(events.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
        }
    }

    #[test]
    fn a_title_without_a_percentage_keeps_the_last_one_of_that_window() {
        let mut fractions = HashMap::new();
        let mut look = |titles: &[(u64, &str)]| {
            let dialogs = titles.iter().map(|(window, title)| (*window, title.to_string())).collect();
            file_operations(dialogs, &mut fractions).iter().map(|p| (p.window, p.fraction)).collect::<Vec<_>>()
        };
        assert_eq!(look(&[(1, "Calculating")]), [(1, 0.0)]);
        assert_eq!(look(&[(1, "40% complete"), (2, "10% complete")]), [(1, 0.4), (2, 0.1)]);
        assert_eq!(look(&[(1, "Replace or skip files"), (2, "11% complete")]), [(1, 0.4), (2, 0.11)]);
        assert_eq!(look(&[]), []);
        assert_eq!(look(&[(1, "Calculating")]), [(1, 0.0)], "a new dialog with an old handle starts over");
    }
}

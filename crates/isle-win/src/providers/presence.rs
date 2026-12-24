//! Whether the island may show: fullscreen foreground app, exclusive D3D, presentation mode, session lock, foreground exe. Emits SysEvent::Presence.
//!
//! Whether a display is on is not asked. A stream shows the desktop on a virtual display while the
//! monitor sleeps, so the display's power says nothing about whether somebody is looking.

use crate::provider::{Provider, Sink};
use crate::util::apps::exe_for_pid;
use crate::util::msg_thread::{MsgThread, WM_RELAY};
use crate::util::strings::from_wide;
use isle_core::sys::{PresenceState, SysEvent};
use std::mem::size_of;
use windows::core::{Owned, Result, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL};
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::StationsAndDesktops::{OpenInputDesktop, DESKTOP_READOBJECTS};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let thread = MsgThread::spawn("isle-presence", move |hwnd| {
        // Real pixels: window and monitor rectangles must compare exactly.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut watch = Watch::new(hwnd, sink);
        watch.check();
        move |msg: &MSG| watch.on(msg)
    })?;
    Ok(Box::new(thread))
}

struct Watch {
    hwnd: HWND,
    sink: Sink,
    hook: HWINEVENTHOOK,
    session_locked: bool,
    /// The last foreground window and its pid and exe name, so an unchanged one is not looked up again.
    app: (HWND, u32, String),
    last: Option<PresenceState>,
}

impl Watch {
    fn new(hwnd: HWND, sink: Sink) -> Watch {
        let hook = unsafe {
            if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                log::warn!("presence: no session notifications: {e}");
            }
            // Catches a window that turns fullscreen while already in the foreground.
            if SetTimer(Some(hwnd), 1, 1000, None) == 0 {
                log::warn!("presence: no timer");
            }
            // Out of context: nothing is loaded into other processes.
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT)
        };
        if hook.is_invalid() {
            log::warn!("presence: no foreground hook");
        }
        let session_locked = session_locked_now();
        Watch { hwnd, sink, hook, session_locked, app: Default::default(), last: None }
    }

    fn on(&mut self, msg: &MSG) {
        match msg.message {
            WM_TIMER => {}
            WM_RELAY if msg.wParam.0 as u32 == WM_WTSSESSION_CHANGE => match msg.lParam.0 as u32 {
                WTS_SESSION_LOCK => self.session_locked = true,
                WTS_SESSION_UNLOCK => self.session_locked = false,
                _ => {}
            },
            WM_RELAY => {}
            _ => return,
        }
        self.check();
    }

    fn check(&mut self) {
        let window = unsafe { GetForegroundWindow() };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if (self.app.0, self.app.1) != (window, pid) {
            let path = exe_for_pid(pid).unwrap_or_default();
            self.app = (window, pid, path.rsplit('\\').next().unwrap_or_default().to_string());
        }
        let mode = unsafe { SHQueryUserNotificationState() }.unwrap_or_default();
        let state = PresenceState {
            fullscreen: pid != unsafe { GetCurrentProcessId() } && is_fullscreen(window, &self.app.2),
            exclusive: mode == QUNS_RUNNING_D3D_FULL_SCREEN,
            presentation: mode == QUNS_PRESENTATION_MODE,
            locked: self.session_locked || on_secure_desktop(),
            foreground: self.app.2.clone(),
        };
        if self.last.as_ref() != Some(&state) {
            self.last = Some(state.clone());
            self.sink.send(SysEvent::Presence(state));
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.hook);
            let _ = WTSUnRegisterSessionNotification(self.hwnd);
        }
    }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_RELAY, WPARAM(0), LPARAM(0)) };
}

fn is_fullscreen(window: HWND, exe: &str) -> bool {
    unsafe {
        let mut class = [0u16; 256];
        GetClassNameW(window, &mut class);
        if is_shell(&from_wide(&class), exe) {
            return false;
        }
        let mut cloaked = 0u32;
        let read = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, size_of::<u32>() as u32);
        if read.is_ok() && cloaked != 0 {
            return false;
        }
        let mut rect = RECT::default();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowRect(window, &mut rect).is_err() || !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONULL), &mut info).as_bool() {
            return false;
        }
        let framed = GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        info.dwFlags & MONITORINFOF_PRIMARY != 0 && covers(rect, info.rcMonitor, framed && IsZoomed(window).as_bool())
    }
}

/// Explorer draws the desktop, taskbar, Alt+Tab and Task View; only its folder windows can
/// really be fullscreen. Start and search span the whole monitor although only a panel shows.
fn is_shell(class: &str, exe: &str) -> bool {
    let is = |name: &str| exe.eq_ignore_ascii_case(name);
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd")
        || (is("explorer.exe") && class != "CabinetWClass")
        || ["SearchHost.exe", "StartMenuExperienceHost.exe", "ShellExperienceHost.exe", "TextInputHost.exe"].into_iter().any(is)
}

/// `maximized`: an ordinary maximized window with a title bar. With an auto-hiding taskbar
/// those cover the monitor too, but give themselves away by hanging over its edges.
fn covers(w: RECT, monitor: RECT, maximized: bool) -> bool {
    w.left <= monitor.left
        && w.top <= monitor.top
        && w.right >= monitor.right
        && w.bottom >= monitor.bottom
        && (!maximized || w == monitor)
}

/// The lock state when we start; later changes arrive as notifications.
fn session_locked_now() -> bool {
    let mut buffer = PWSTR::null();
    let mut size = 0;
    unsafe {
        if let Err(e) = WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut size) {
            log::warn!("presence: {e}");
            return false;
        }
        let info = buffer.0 as *const WTSINFOEXW;
        let locked = size as usize >= size_of::<WTSINFOEXW>()
            && (*info).Level == 1
            && (*info).Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32;
        WTSFreeMemory(buffer.0 as _);
        locked
    }
}

/// Sign-in and elevation prompts run on a desktop that ordinary processes may not open.
fn on_secure_desktop() -> bool {
    unsafe { OpenInputDesktop(Default::default(), false, DESKTOP_READOBJECTS).map(|d| Owned::new(d)) }.is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }
    const MONITOR: RECT = r(0, 0, 2560, 1440);

    #[test]
    fn fullscreen_means_the_whole_monitor() {
        assert!(covers(MONITOR, MONITOR, false)); // borderless game, F11 browser
        assert!(covers(MONITOR, MONITOR, true)); // a maximized window that fits exactly
        assert!(covers(r(-1, -1, 2561, 1441), MONITOR, false));
        assert!(!covers(r(-8, 40, 2568, 1448), MONITOR, true)); // maximized below a top taskbar
        assert!(!covers(r(0, 48, 2560, 1440), MONITOR, false));
        assert!(!covers(r(-8, -8, 2568, 1448), MONITOR, true)); // maximized, auto-hiding taskbar
        assert!(!covers(r(2560, 0, 5120, 1440), MONITOR, false)); // fullscreen on another monitor
        assert!(!covers(RECT::default(), MONITOR, false));
    }

    /// A stream shows the desktop on a virtual display while the monitor sleeps, so what Windows says
    /// about the display's power must never hide the island.
    #[test]
    fn a_display_that_is_off_does_not_hide_the_island() {
        use windows::Win32::System::Power::POWERBROADCAST_SETTING;
        use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
        let (sink, events) = Sink::channel();
        let (tx, window) = std::sync::mpsc::channel();
        let _thread = MsgThread::spawn("test-display-off", move |hwnd| {
            let _ = tx.send(hwnd.0 as isize);
            let mut watch = Watch::new(hwnd, sink);
            watch.check();
            move |msg: &MSG| watch.on(msg)
        });
        let hwnd = HWND(window.recv().unwrap() as _);
        // What Windows sends a window when the display has gone off.
        let off = POWERBROADCAST_SETTING { PowerSetting: GUID_CONSOLE_DISPLAY_STATE, DataLength: 1, Data: [0] };
        unsafe { SendMessageW(hwnd, WM_POWERBROADCAST, Some(WPARAM(PBT_POWERSETTINGCHANGE as usize)), Some(LPARAM(&off as *const _ as isize))) };
        let mut last = None;
        while let Ok(SysEvent::Presence(state)) = events.recv_timeout(std::time::Duration::from_millis(500)) {
            last = Some(state);
        }
        let state = last.expect("the provider says how things are when it starts");
        assert_eq!(state.locked, session_locked_now() || on_secure_desktop(), "locked means the session, not the display");
    }

    #[test]
    fn the_shell_is_never_fullscreen() {
        for class in ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow"] {
            assert!(is_shell(class, "explorer.exe"));
        }
        assert!(is_shell("Windows.UI.Core.CoreWindow", "searchhost.exe"));
        assert!(is_shell("Progman", "")); // even when the exe name is unknown
        assert!(!is_shell("CabinetWClass", "explorer.exe")); // a folder window in F11
        assert!(!is_shell("UnrealWindow", "game.exe"));
    }

    /// Real windows, never shown: only their rectangle and style matter here.
    #[test]
    fn reads_real_windows() {
        use windows::core::w;
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let (width, height) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            for (h, expected) in [(height, true), (height - 48, false)] {
                let window = CreateWindowExW(WS_EX_NOACTIVATE, w!("Static"), None, WS_POPUP, 0, 0, width, h, None, None, None, None).unwrap();
                assert_eq!(is_fullscreen(window, "game.exe"), expected);
                assert!(!is_fullscreen(window, "SearchHost.exe"));
                DestroyWindow(window).unwrap();
            }
        }
    }
}

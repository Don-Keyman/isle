//! What the island needs to know about its monitor and the taskbar on it.

use isle_core::config::MonitorChoice;
use isle_core::geom::RectI;
use isle_core::sys::{DisplayInfo, Edge, Taskbar};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, DEVMODEW, ENUM_CURRENT_SETTINGS,
    HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetCursorPos, GetWindowRect};

/// The current state of the chosen monitor. None while Windows has no monitor to report
/// (in the middle of a display switch): keep what you had and ask again later.
pub fn query(choice: MonitorChoice) -> Option<DisplayInfo> {
    unsafe {
        let mut at = POINT::default(); // the virtual-screen origin is on the primary monitor
        if choice == MonitorChoice::Pointer {
            let _ = GetCursorPos(&mut at);
        }
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
            return None;
        }

        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let known = EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool();
        // 0 and 1 stand for "the hardware's default rate", not a number.
        let refresh_hz = if known && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency as f32 } else { 60.0 };

        let (screen, work) = (rect(info.monitorInfo.rcMonitor), rect(info.monitorInfo.rcWork));
        Some(DisplayInfo {
            scale: dpi as f32 / 96.0,
            monitor: screen,
            work,
            taskbar: taskbar(monitor, screen, work),
            refresh_hz,
        })
    }
}

/// The taskbar, if it is on `monitor`. Read from its window and not asked of Explorer (as
/// SHAppBarMessage does): this is the island's thread, and Explorer can take its time to answer.
// shortcut: only the main taskbar is known, so on a secondary monitor the island sees none;
// read the Shell_SecondaryTrayWnd windows when placement there has to dodge them.
unsafe fn taskbar(monitor: HMONITOR, screen: RectI, work: RectI) -> Option<Taskbar> {
    let mut bar = RECT::default();
    GetWindowRect(FindWindowW(w!("Shell_TrayWnd"), None).ok()?, &mut bar).ok()?;
    if MonitorFromRect(&bar, MONITOR_DEFAULTTONEAREST) != monitor {
        return None;
    }
    let (edge, bar, auto_hide) = dock(rect(bar), screen, work);

    // TaskbarAl: 0 = icons on the left. A missing value leaves the 1: centered, the Windows 11 default.
    let (mut align, mut size) = (1u32, size_of::<u32>() as u32);
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced");
    let _ = RegGetValueW(
        HKEY_CURRENT_USER,
        key,
        w!("TaskbarAl"),
        RRF_RT_REG_DWORD,
        None,
        Some((&raw mut align).cast()),
        Some(&mut size),
    );

    Some(Taskbar { edge, rect: bar, centered: align != 0, auto_hide })
}

/// The edge a taskbar with this rectangle sits on, where it is when it shows, and whether it hides
/// itself: only one that does leaves its strip in the work area.
fn dock(bar: RectI, screen: RectI, work: RectI) -> (Edge, RectI, bool) {
    let (right, bottom) = (screen.x + screen.w, screen.y + screen.h);
    if bar.w >= bar.h {
        let top = 2 * (bar.y - screen.y) + bar.h < screen.h;
        match top {
            true if work.y > screen.y => (Edge::Top, bar, false),
            true => (Edge::Top, RectI { y: screen.y, ..bar }, true),
            false if work.y + work.h < bottom => (Edge::Bottom, bar, false),
            false => (Edge::Bottom, RectI { y: bottom - bar.h, ..bar }, true),
        }
    } else {
        let left = 2 * (bar.x - screen.x) + bar.w < screen.w;
        match left {
            true if work.x > screen.x => (Edge::Left, bar, false),
            true => (Edge::Left, RectI { x: screen.x, ..bar }, true),
            false if work.x + work.w < right => (Edge::Right, bar, false),
            false => (Edge::Right, RectI { x: right - bar.w, ..bar }, true),
        }
    }
}

fn rect(r: RECT) -> RectI {
    RectI { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taskbar_is_on_the_edge_it_lies_along_and_hides_if_it_leaves_its_strip_to_others() {
        let r = |x, y, w, h| RectI { x, y, w, h };
        // A monitor to the left of the primary one, so that nothing counts on an origin of 0.
        let screen = r(-2560, 100, 2560, 1440);
        for (bar, work, edge, shown) in [
            (r(-2560, 100, 2560, 48), r(-2560, 148, 2560, 1392), Edge::Top, None),
            (r(-2560, 1492, 2560, 48), r(-2560, 100, 2560, 1392), Edge::Bottom, None),
            (r(-2560, 100, 60, 1440), r(-2500, 100, 2500, 1440), Edge::Left, None),
            (r(-60, 100, 60, 1440), r(-2560, 100, 2500, 1440), Edge::Right, None),
            // Hidden, all but two pixels of it.
            (r(-2560, 54, 2560, 48), screen, Edge::Top, Some(r(-2560, 100, 2560, 48))),
            (r(-2560, 1538, 2560, 48), screen, Edge::Bottom, Some(r(-2560, 1492, 2560, 48))),
            (r(-2618, 100, 60, 1440), screen, Edge::Left, Some(r(-2560, 100, 60, 1440))),
            (r(-2, 100, 60, 1440), screen, Edge::Right, Some(r(-60, 100, 60, 1440))),
        ] {
            assert_eq!(dock(bar, screen, work), (edge, shown.unwrap_or(bar), shown.is_some()), "{bar:?}");
        }
    }

    /// On this machine, as it is set up: the same answer as Explorer gives when it is asked.
    #[test]
    fn the_taskbar_is_where_explorer_says_it_is() {
        use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        use windows::Win32::UI::Shell::{
            SHAppBarMessage, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETSTATE, ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA,
        };
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        if unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut bar) } == 0 {
            eprintln!("skipped: there is no taskbar here");
            return;
        }
        let edge = match bar.uEdge {
            ABE_TOP => Edge::Top,
            ABE_LEFT => Edge::Left,
            ABE_RIGHT => Edge::Right,
            _ => Edge::Bottom,
        };
        let hides = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut bar) } as u32 & ABS_AUTOHIDE != 0;
        let ours = query(MonitorChoice::Primary).unwrap().taskbar.expect("the main taskbar is on the primary monitor");
        println!("{ours:?}");
        assert_eq!((ours.edge, ours.rect, ours.auto_hide), (edge, rect(bar.rc), hides));
    }
}

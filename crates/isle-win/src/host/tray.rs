//! The tray icon and its menu.
//!
//! They live on a thread of their own, with a hidden window of their own. A menu is a
//! modal loop: on the island's thread it would freeze the island (and every IPC caller)
//! for as long as it stays open, and it would have to make the island window the
//! foreground window to close properly.

use super::{autostart, icon};
use crate::provider::Sink;
use crate::util::strings::wide;
use isle_core::ipc::Request;
use isle_core::shell::views::EXCLUDE_FROM_CAPTURE;
use isle_core::sys::{IpcCall, SysEvent};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("IsleTray");
/// What the shell sends our window about the icon.
const WM_TRAY: u32 = WM_APP + 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

const RETRY_TIMER: usize = 1;
const RETRY_MS: u32 = 3000;

const OPEN: usize = 1;
const SETTINGS: usize = 2;
const AUTOSTART: usize = 3;
const QUIT: usize = 4;
const CAPTURE: usize = 5;

pub(super) struct Tray {
    hwnd: isize,
}

struct State {
    sink: Sink,
    icon: HICON,
    /// The message Explorer broadcasts when its taskbar (re)appears.
    taskbar_created: u32,
    /// Whether the island is kept out of recordings and streams, as the host last heard from the core.
    excluded: Arc<AtomicBool>,
    /// The last click on the icon that counted.
    clicked: Option<Instant>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl Tray {
    /// Shows the icon. None if the tray thread or its window could not be created (logged).
    /// `excluded` is the host's note of the capture setting, which the menu shows with a tick.
    pub fn start(sink: Sink, excluded: Arc<AtomicBool>) -> Option<Tray> {
        let (ready, hwnd) = mpsc::channel();
        if let Err(e) = thread::Builder::new().name("isle-tray".into()).spawn(move || run(sink, excluded, ready)) {
            log::warn!("tray: cannot start its thread: {e}");
        }
        Some(Tray { hwnd: hwnd.recv().ok()?? })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let hwnd = HWND(self.hwnd as *mut _);
        // Removed from here, not left to the tray thread: it may be sitting in its menu,
        // and the process may exit before it gets to the close message.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn run(sink: Sink, excluded: Arc<AtomicBool>, ready: mpsc::Sender<Option<isize>>) {
    unsafe {
        let instance = GetModuleHandleW(None).map(HINSTANCE::from).unwrap_or_default();
        let class =
            WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&class); // fails harmlessly when an earlier tray in this process registered it
        STATE.set(Some(State {
            sink,
            icon: make_icon(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            excluded,
            clicked: None,
        }));
        // A hidden top-level window, not a message-only one: only top-level windows are told TaskbarCreated.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Isle"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        );
        let hwnd = match hwnd {
            Ok(hwnd) => hwnd,
            Err(e) => {
                log::warn!("tray: cannot create its window: {e}");
                let _ = ready.send(None);
                return;
            }
        };
        // Reported before the icon is added: adding waits on Explorer, and the island's start must not.
        let _ = ready.send(Some(hwnd.0 as isize));
        add_icon(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
        if let Some(state) = STATE.take() {
            let _ = DestroyIcon(state.icon);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = STATE.with_borrow(|state| state.as_ref().map(|state| state.taskbar_created));
    match msg {
        // The event is in the low word of lparam, the anchor point in wparam (NOTIFYICON_VERSION_4).
        WM_TRAY => match lparam.0 as u32 & 0xffff {
            NIN_SELECT | NIN_KEYSELECT if click(Instant::now()) => send("toggle", Value::Null),
            WM_CONTEXTMENU => menu(hwnd, wparam.0 as i16 as i32, (wparam.0 >> 16) as i16 as i32),
            _ => {}
        },
        WM_DESTROY => {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            PostQuitMessage(0);
        }
        WM_TIMER if wparam.0 == RETRY_TIMER => add_icon(hwnd),
        // Explorer restarted and has forgotten every icon.
        _ if Some(msg) == taskbar_created => add_icon(hwnd),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

/// Whether this click counts. A double click arrives as two, and would open the island and close it again.
fn click(now: Instant) -> bool {
    let double = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else { return false };
        let counts = state.clicked.is_none_or(|last| now.duration_since(last) >= double);
        if counts {
            state.clicked = Some(now);
        }
        counts
    })
}

/// A menu choice goes to the core as an IPC request with call id 0, whose reply nobody waits for.
fn send(cmd: &str, args: Value) {
    let request = Request::new("shell", cmd, args);
    let sink = STATE.with_borrow(|state| state.as_ref().map(|state| state.sink.clone()));
    if let Some(sink) = sink {
        sink.send(SysEvent::Ipc(IpcCall { call: 0, request }));
    }
}

/// Whether the island is kept out of recordings and streams, as the host last heard from the core.
fn excluded() -> bool {
    STATE.with_borrow(|state| state.as_ref().is_some_and(|state| state.excluded.load(Ordering::Relaxed)))
}

/// The menu, with a tick at each of its two switches that is on. The caller destroys it.
///
/// The second switch is the one Settings has under the same name. It is here too because
/// with it on, a stream shows neither the island nor Settings, and it does show this menu:
/// for whoever uses the PC through a stream, this is where it can be switched off again.
unsafe fn build(autostart: bool, excluded: bool) -> windows::core::Result<HMENU> {
    let menu = CreatePopupMenu()?;
    let tick = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let capture = wide(EXCLUDE_FROM_CAPTURE);
    let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open"));
    let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("Settings"));
    let _ = AppendMenuW(menu, tick(autostart), AUTOSTART, w!("Start with Windows"));
    let _ = AppendMenuW(menu, tick(excluded), CAPTURE, PCWSTR(capture.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
    Ok(menu)
}

unsafe fn menu(hwnd: HWND, x: i32, y: i32) {
    let (autostart, excluded) = (autostart::enabled(), excluded());
    let Ok(menu) = build(autostart, excluded) else { return };
    // The owner must be the foreground window, or the menu stays open when the user clicks elsewhere.
    let _ = SetForegroundWindow(hwnd);
    let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, None, hwnd, None);
    let _ = DestroyMenu(menu);
    chosen(choice.0 as usize, autostart, excluded);
}

/// Does what a menu item says. `autostart` and `excluded` are what its ticks showed.
fn chosen(item: usize, autostart: bool, excluded: bool) {
    match item {
        OPEN => send("home", Value::Null), // not "toggle", which would close an open island
        SETTINGS => send("settings", Value::Null),
        QUIT => send("quit", Value::Null),
        // The island changes its own setting, as it does for the switch in Settings: it
        // tells the window, saves the file, and Settings shows the new state. The tick
        // follows once the host has heard of it (`Host::dispatch`).
        CAPTURE => send("config.set", json!({ "path": "behavior.exclude_from_capture", "value": !excluded })),
        AUTOSTART => {
            if let Err(e) = autostart::set(!autostart) {
                log::warn!("autostart: {e}");
            }
            let sink = STATE.with_borrow(|state| state.as_ref().map(|state| state.sink.clone()));
            if let Some(sink) = sink {
                sink.send(SysEvent::Autostart(autostart::enabled()));
            }
        }
        _ => {}
    }
}

unsafe fn make_icon() -> HICON {
    let size = GetSystemMetrics(SM_CXSMICON).max(16);
    let pixels = icon::pill_bgra(size as usize);
    // The 1-bit mask is required but unused: the alpha channel decides. Its rows are padded to 16 bits.
    let mask = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
    CreateIcon(None, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr()).unwrap_or_default()
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

unsafe fn add_icon(hwnd: HWND) {
    let Some(icon) = STATE.with_borrow(|state| state.as_ref().map(|state| state.icon)) else { return };
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon;
    for (to, from) in data.szTip.iter_mut().zip("Isle".encode_utf16()) {
        *to = from;
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    // After an Explorer restart the icon is gone and the delete fails, which is fine;
    // if it is somehow still there, the delete keeps the add from failing.
    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        log::info!("tray icon added");
        let _ = KillTimer(Some(hwnd), RETRY_TIMER);
    } else if SetTimer(Some(hwnd), RETRY_TIMER, RETRY_MS, None) != 0 {
        // Explorer gives no answer while it is busy, at sign-in above all. The icon is the way back
        // from an island that is kept out of the stream it is watched through, so keep at it.
        log::debug!("the tray icon could not be added yet");
    } else {
        log::warn!("the tray icon could not be added, and there is no timer to try again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A modify that changes nothing succeeds exactly when the icon exists.
    fn icon_exists(hwnd: HWND) -> bool {
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon_data(hwnd)) }.as_bool()
    }

    fn bare(sink: Sink, excluded: Arc<AtomicBool>) -> State {
        State { sink, icon: HICON::default(), taskbar_created: 0, excluded, clicked: None }
    }

    #[test]
    fn a_double_click_counts_once_and_open_only_opens() {
        let (sink, events) = Sink::channel();
        assert!(!click(Instant::now()), "no tray, no click");
        STATE.set(Some(bare(sink, Default::default())));
        let (first, double) = (Instant::now(), Duration::from_millis(unsafe { GetDoubleClickTime() } as u64));
        assert!(click(first));
        assert!(!click(first + double / 2));
        assert!(click(first + double));
        chosen(OPEN, false, false);
        STATE.set(None);
        assert!(matches!(events.try_recv(), Ok(SysEvent::Ipc(call)) if call.request.cmd == "home"));
    }

    #[test]
    fn quit_in_the_menu_asks_the_core_to_quit() {
        let (sink, events) = Sink::channel();
        STATE.set(Some(bare(sink, Default::default())));
        chosen(QUIT, false, false);
        STATE.set(None);
        let quit = IpcCall { call: 0, request: Request::new("shell", "quit", serde_json::Value::Null) };
        assert!(matches!(events.try_recv(), Ok(SysEvent::Ipc(call)) if call == quit));
        assert!(events.try_recv().is_err(), "and nothing else");
    }

    /// The menu as it is built, read back from Windows: each item's id, whether it has a
    /// tick, and its name. The menu is never shown.
    fn items(autostart: bool, excluded: bool) -> Vec<(usize, bool, String)> {
        unsafe {
            let menu = build(autostart, excluded).expect("a menu");
            let item = |at: i32| {
                let mut name = [0u16; 64];
                let length = GetMenuStringW(menu, at as u32, Some(&mut name), MF_BYPOSITION);
                let ticked = GetMenuState(menu, at as u32, MF_BYPOSITION) & MF_CHECKED.0 != 0;
                (GetMenuItemID(menu, at) as usize, ticked, String::from_utf16_lossy(&name[..length as usize]))
            };
            let items = (0..GetMenuItemCount(Some(menu))).map(item).collect();
            let _ = DestroyMenu(menu);
            items
        }
    }

    #[test]
    fn the_menu_has_the_capture_switch_under_start_with_windows_each_with_its_own_tick() {
        let named = |id: usize, ticked: bool, name: &str| (id, ticked, name.to_string());
        let menu = |autostart: bool, excluded: bool| {
            [
                named(OPEN, false, "Open"),
                named(SETTINGS, false, "Settings"),
                named(AUTOSTART, autostart, "Start with Windows"),
                named(CAPTURE, excluded, EXCLUDE_FROM_CAPTURE), // (named as Settings names it: it is the same text)
                named(0, false, ""),
                named(QUIT, false, "Quit"),
            ]
        };
        for (autostart, excluded) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(items(autostart, excluded), menu(autostart, excluded));
        }
    }

    /// The whole way of the capture switch, without a click and with no menu on screen: the
    /// tick is what the island last said, a choice asks the island to change its setting,
    /// the island tells the window, and what the host hears of that is the next tick.
    #[test]
    fn the_capture_switch_is_ticked_as_the_island_has_it_and_a_choice_changes_it_through_the_island() {
        use super::super::Host;
        use isle_core::app::{App, Env};
        use isle_core::config::Config;
        use isle_core::ipc::Response;
        use isle_core::sys::Command;

        let (sink, events) = Sink::channel();
        let mut host = Host::bare(sink.clone());
        STATE.set(Some(bare(sink, host.excluded.clone())));
        // An island with default settings that keeps nothing in files, and one turn of the
        // loop: what the tray sent goes to the island, and what the island says to the host.
        let mut island = App::with_modules(Config::default(), Env::default(), &[]);
        let mut turn = |host: &mut Host| {
            events.try_iter().for_each(|event| island.handle(event));
            island.update(0.0);
            let said = island.take_commands();
            said.iter().for_each(|command| assert!(host.dispatch(command.clone())));
            (said, island.config().behavior.exclude_from_capture)
        };
        assert_eq!(turn(&mut host), (vec![], false), "a new island keeps nothing out, and has nothing to say about it");
        assert!(!excluded());
        for on in [true, false] {
            assert_eq!(items(false, excluded())[3].1, !on, "the tick the menu would show now");
            chosen(CAPTURE, false, excluded());
            let heard = vec![Command::ExcludeFromCapture(on), Command::IpcReply { call: 0, response: Response::ok() }];
            assert_eq!(turn(&mut host), (heard, on), "the island has it, and has told the window in the same update");
            assert_eq!(excluded(), on, "the tick the next menu shows");
            chosen(0, false, excluded());
            assert_eq!(turn(&mut host), (vec![], on), "a menu closed without a choice changes nothing");
        }
        STATE.set(None);
    }

    /// Shows a real tray icon for a moment. After Explorer restarts
    /// (every icon forgotten, then TaskbarCreated broadcast), the icon comes back.
    #[test]
    fn icon_appears_returns_after_taskbar_created_and_leaves_on_drop() {
        let (sink, events) = Sink::channel();
        let tray = Tray::start(sink, Default::default()).expect("tray starts");
        let hwnd = HWND(tray.hwnd as *mut _);
        // The tray thread adds the icon after `start` has returned.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !icon_exists(hwnd) {
            assert!(std::time::Instant::now() < deadline, "icon is there after start");
            thread::sleep(std::time::Duration::from_millis(5));
        }

        // What the shell sends for a left click on the icon.
        unsafe { SendMessageW(hwnd, WM_TRAY, None, Some(LPARAM(NIN_SELECT as isize))) };
        let toggle = IpcCall { call: 0, request: Request::new("shell", "toggle", serde_json::Value::Null) };
        assert!(
            matches!(events.try_recv(), Ok(SysEvent::Ipc(call)) if call == toggle),
            "a click asks the core to toggle"
        );

        unsafe {
            // Stand-in for the restart, sent to our window only: forget the icon, then announce the taskbar.
            assert!(Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd)).as_bool());
            assert!(!icon_exists(hwnd));
            SendMessageW(hwnd, RegisterWindowMessageW(w!("TaskbarCreated")), None, None);
        }
        assert!(icon_exists(hwnd), "icon is back after TaskbarCreated");

        drop(tray);
        assert!(!icon_exists(hwnd), "icon is gone after drop");
    }
}

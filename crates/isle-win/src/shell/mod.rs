//! The island window: creation, placement, input, presenting frames, the run loop.

mod display;
mod harness;
pub mod shot;
mod sleep;
mod surface;

use crate::host::Host;
use crate::provider::{Sink, WM_ISLE_WAKE};
use crate::util::strings::from_wide;
use harness::{Harness, Step};
use isle_core::app::{App, Update};
use isle_core::geom::{vec2, RectI, Vec2};
use isle_core::ipc::Request;
use isle_core::sys::{
    Button, Capability, Command, DisplayInfo, IpcCall, Key, KeyEvent, Modifiers, PointerEvent, PointerKind, SysEvent,
};
use sleep::Sleeper;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use surface::Surface;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, GetWindowDpiAwarenessContext, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetLastInputInfo, ReleaseCapture, SetCapture, TrackMouseEvent, LASTINPUTINFO, TME_LEAVE,
    TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F24, VK_HOME,
    VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindow, GetWindowDisplayAffinity, IsWindow, LoadCursorW, PeekMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, WindowFromPoint, EVENT_SYSTEM_FOREGROUND,
    GW_HWNDNEXT, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, MSG, PM_REMOVE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WHEEL_DELTA,
    WINDOW_DISPLAY_AFFINITY, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// How often the island checks what no notification can be trusted to report.
const CHECK_SECS: f64 = 2.0;
/// Explorer can put its taskbar back on top a moment after the foreground has changed.
const FRONT_AGAIN_SECS: f64 = 0.25;
/// How long the island waits for the app to agree to an end that did not come from the app.
/// A core call that blocks (a save to a dead disk) is not covered: it holds up the thread that counts.
const QUIT_WAIT: Duration = Duration::from_secs(1);

type WindowProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// What the window procedure and the loop share. Messages can arrive in the middle of
/// almost any call the loop makes (showing the window, moving focus, a menu the host
/// opens), so each part is borrowed only for a moment and the procedure never counts on
/// getting the app or the host.
struct Shell {
    app: RefCell<App>,
    host: RefCell<Host>,
    /// From providers, the pipe and the tray.
    events: Receiver<SysEvent>,
    /// What the app's clock counts from.
    started: Instant,
    /// A profile island never asks for the foreground or the keyboard.
    profile: bool,
    /// Input the window procedure has translated; the loop feeds it to the app.
    input: RefCell<Vec<SysEvent>>,
    /// Top-left of the island's monitor on the virtual screen, from the last `DisplayInfo` sent.
    monitor: Cell<(i32, i32)>,
    wants_focus: Cell<bool>,
    /// What the app was last told about having the keyboard.
    focused: Cell<bool>,
    /// Who had the keyboard before the island took it.
    focus_owner: Cell<HWND>,
    /// The buttons the app has seen go down and not yet come up, one bit each (`held_bit`).
    held: Cell<u8>,
    tracking_leave: Cell<bool>,
    /// First half of a character that arrives as two WM_CHARs.
    high_surrogate: Cell<u16>,
    /// The window was asked to close, or the Windows session is ending.
    ending: Cell<bool>,
    display_changed: Cell<bool>,
    /// The foreground window changed, or it is time to act as if it had.
    front_changed: Cell<bool>,
    /// When to act so once more (on the app's clock), after a change of the foreground window.
    front_again: Cell<Option<f64>>,
    foreground_changes: Cell<u32>,
    /// How often `bring_forward` has asked Windows.
    foreground_asks: Cell<u32>,
    taskbar_created: u32,
}

thread_local! {
    /// The window procedure and the foreground hook have no other way to find the shell.
    static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

/// Runs the island until it quits. Returns the process exit code.
pub fn run(app: App, host: Host, sink: Sink, events: Receiver<SysEvent>) -> i32 {
    // Before the first window. If a manifest has already chosen, this fails and that choice stands.
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        log::warn!("cannot turn on per-monitor DPI awareness: {e}");
    }
    let mut test = Harness::from_env(host.in_profile());

    let shell = Rc::new(Shell::new(app, host, events));
    SHELL.set(Some(shell.clone()));
    let before = format!("before the window exists | {}", shell.status(HWND::default(), false, &test));
    test.log(0.0, &before);
    let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
    let code = match create_window(w!("IsleIsland"), window_proc, style) {
        Ok(hwnd) => unsafe {
            sink.set_wake_window(hwnd);
            shell.host.borrow_mut().attach(hwnd);
            shell.host.borrow_mut().accept_drops(hwnd, |at| {
                local(at, SHELL.with_borrow(|shell| shell.as_ref().map_or((0, 0), |shell| shell.monitor.get())))
            });
            // The shadow gets a window of its own, one that Windows never gives a click. In the
            // island's window any pixel that is not fully clear takes the click from what is under it.
            let shadow = create_window(w!("IsleShadow"), shadow_proc, style | WS_EX_TRANSPARENT).unwrap_or_else(|e| {
                log::error!("no shadow: cannot create its window: {e}");
                HWND::default()
            });
            let per_monitor = AreDpiAwarenessContextsEqual(
                GetWindowDpiAwarenessContext(hwnd),
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
            let line = format!(
                "window {:?}, shadow window {:?}, per-monitor-v2 DPI aware: {}, TaskbarCreated is message {:#x}",
                hwnd.0,
                shadow.0,
                per_monitor.as_bool(),
                shell.taskbar_created
            );
            test.log(0.0, &line);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if hook.is_invalid() {
                log::warn!(
                    "no foreground notifications: the island notices a change of window only every {CHECK_SECS} s"
                );
            }
            shell.run(hwnd, shadow, &mut test);
            let _ = UnhookWinEvent(hook);
            let _ = DestroyWindow(shadow);
            let _ = DestroyWindow(hwnd); // fails if the window going away is why the loop ended
            0
        },
        Err(e) => {
            log::error!("cannot create the island window: {e}");
            1
        }
    };
    SHELL.set(None);
    code
}

/// A hidden, empty window: the first frame gives it a place, a size and a picture.
fn create_window(class: PCWSTR, procedure: WindowProc, style: WINDOW_EX_STYLE) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let registration = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&registration); // if this fails, so does the next call, and that one says why
        CreateWindowExW(style, class, w!("Isle"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(shell) = SHELL.with_borrow(Clone::clone) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    // The host goes first. It is busy only when this message arrived inside one of its own calls.
    if let Ok(mut host) = shell.host.try_borrow_mut() {
        if let Some(result) = host.wndproc(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    shell.message(hwnd, msg, wparam, lparam).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

/// The shadow's window has nothing to do: no input ever reaches it, and its picture is handed to it whole.
unsafe extern "system" fn shadow_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn foreground_changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if let Some(shell) = SHELL.with_borrow(Clone::clone) {
        shell.front_changed.set(true);
        shell.front_again.set(Some(shell.started.elapsed().as_secs_f64() + FRONT_AGAIN_SECS));
        shell.foreground_changes.set(shell.foreground_changes.get() + 1);
    }
}

impl Shell {
    fn new(app: App, host: Host, events: Receiver<SysEvent>) -> Shell {
        Shell {
            app: RefCell::new(app),
            profile: host.in_profile(),
            host: RefCell::new(host),
            events,
            started: Instant::now(),
            input: RefCell::default(),
            monitor: Cell::default(),
            wants_focus: Cell::default(),
            focused: Cell::default(),
            focus_owner: Cell::default(),
            held: Cell::default(),
            tracking_leave: Cell::default(),
            high_surrogate: Cell::default(),
            ending: Cell::default(),
            display_changed: Cell::default(),
            front_changed: Cell::default(),
            front_again: Cell::default(),
            foreground_changes: Cell::default(),
            foreground_asks: Cell::default(),
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        }
    }

    fn run(&self, hwnd: HWND, shadow: HWND, test: &mut Harness) {
        let sleeper = Sleeper::new();
        let front_at_start = unsafe { GetForegroundWindow() };
        let mut glass = Surface::new();
        let mut shade = Surface::new();
        let mut display = None;
        let mut needs: Option<Vec<Capability>> = None;
        let mut shown = false;
        // The shadow's window is on screen whenever the island's is and its last frame came with a shadow.
        let mut shade_shown = false;
        let mut has_shade = false;
        // The window does not show what the app would draw now.
        let mut stale = true;
        let mut alpha = 255;
        let mut next_check = 0.0;
        // When the last wait for the compositor ended, as long as one such wait follows another.
        let mut last_flush: Option<Instant> = None;

        let app_quit = 'turns: loop {
            // Window messages. Input is translated into `self.input` on the way through.
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    break 'turns false;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if self.ending.get() {
                break 'turns false;
            }
            let now = self.started.elapsed().as_secs_f64();

            // Now and then, act as if both notifications had come. Neither is reliable: Explorer
            // restarts, and the taskbar can climb back on top without the foreground changing.
            if now >= next_check {
                next_check = now + CHECK_SECS;
                self.front_changed.set(true);
                self.display_changed.set(true);
                self.host.borrow_mut().check_providers();
            }
            if self.front_again.get().is_some_and(|at| now >= at) {
                self.front_again.set(None);
                self.front_changed.set(true);
            }
            if self.front_changed.take() {
                // Not while hidden: then there is a fullscreen app whose screen must be left alone.
                if shown {
                    raise(hwnd, shadow);
                }
                self.sync_focus(hwnd);
            }
            if self.display_changed.take() {
                stale |= self.send_display(&mut display, false, now, test);
            }

            // Events: the window's input, then providers and the host, then the test script.
            for event in self.input.take() {
                if test.logging() {
                    test.log(now, &format!("input {event:?}"));
                }
                self.app.borrow_mut().handle(event);
            }
            for event in self.events.try_iter() {
                if self.host.borrow().wanted(&event) {
                    self.app.borrow_mut().handle(event);
                }
            }
            while let Some((text, step)) = test.next(now) {
                let quit = matches!(step, Step::Quit);
                let mut result = String::new();
                match step {
                    Step::Input(scripted) => scripted.into_iter().for_each(|event| self.app.borrow_mut().handle(event)),
                    Step::Shot(path) => result = save_shot(hwnd, shadow, &path),
                    Step::Display(None) => {
                        let began = Instant::now();
                        stale |= self.send_display(&mut display, true, now, test);
                        result = format!(" (took {:.2} ms)", began.elapsed().as_secs_f64() * 1000.0);
                    }
                    Step::Display(Some(pretend)) => {
                        self.tell_display(&mut display, pretend, now, test);
                        stale = true;
                    }
                    Step::Hit(at) => result = self.hit(hwnd, at),
                    Step::Post(msg, wparam, lparam) => unsafe {
                        // Windows refuses to post messages that carry pointers (WM_SETTINGCHANGE, WM_DPICHANGED).
                        if PostMessageW(Some(hwnd), msg, WPARAM(wparam), LPARAM(lparam)).is_err() {
                            SendMessageW(hwnd, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam)));
                            result = " (sent instead)".into();
                        }
                    },
                    Step::Lower => lower(hwnd, shadow),
                    Step::Away => {
                        self.bring_forward(front_at_start);
                    }
                    Step::Forget => self.focus_owner.set(HWND::default()),
                    Step::Shadow(on) => {
                        test.fake_shadow = on;
                        stale = true;
                    }
                    Step::Capture(exclude) => {
                        let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
                        if let Err(e) = unsafe { SetWindowDisplayAffinity(hwnd, affinity) } {
                            result = format!(" failed: {e}");
                        }
                    }
                    Step::InRender(event) => {
                        test.in_render = Some(event);
                        stale = true;
                    }
                    Step::Slow(render) => test.slow = render,
                    Step::NoFlush => test.no_flush = true,
                    Step::Wait(_) | Step::Log | Step::Quit => {}
                }
                let line = format!("{text}{result} | {}", self.status(hwnd, shown, test));
                test.log(now, &line);
                if quit {
                    break 'turns false;
                }
            }

            let update = self.app.borrow_mut().update(now);
            let wanted = self.app.borrow().needs();
            if needs.as_ref() != Some(&wanted) {
                self.host.borrow_mut().sync_needs(&wanted);
                needs = Some(wanted);
            }
            let (early, quit) = self.dispatch(hwnd);
            if quit {
                break 'turns true;
            }

            let wants = self.may_want_focus(&update);
            let wanted_before = self.wants_focus.replace(wants);
            if wanted_before && !wants {
                // Before the window can be hidden: when the foreground window hides, Windows picks who is next.
                let began = Instant::now();
                self.return_focus(hwnd);
                self.log_focus("no longer wanted", began, hwnd, shown, now, test);
            }
            if !update.visible && shown {
                unsafe {
                    let _ = ShowWindow(shadow, SW_HIDE);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                (shown, shade_shown) = (false, false);
                // Hidden for hours, maybe: the bitmaps go, however large the last frame was.
                (glass, shade) = (Surface::new(), Surface::new());
            }

            // A hidden island draws nothing; `stale` remembers that it owes a frame.
            stale |= update.redraw;
            // A new opacity is a new frame, also when the picture stays the same.
            let alpha_before = std::mem::replace(&mut alpha, surface::alpha(self.host.borrow().opacity()));
            stale |= alpha != alpha_before;
            let mut presented = false;
            let mut cost = (Duration::ZERO, Duration::ZERO); // of rendering, of presenting
            if update.visible && stale {
                let began = Instant::now();
                let mut app = self.app.borrow_mut();
                let frame = app.render();
                while began.elapsed() < test.slow {
                    std::hint::spin_loop(); // the `slow:` test step: a renderer that takes its time
                }
                let rendered = began.elapsed();
                let (x, y) = self.monitor.get();
                let at = (x + frame.origin.0, y + frame.origin.1);
                let halo = test.halo(frame.width, frame.height);
                // The glass first: if the compositor catches the two apart, it is the shadow that is a frame late.
                presented = glass.present(hwnd, frame.rgba, frame.width, frame.height, at, alpha);
                has_shade = match frame.shadow.or(halo) {
                    Some(pixels) => shade.present(shadow, pixels, frame.width, frame.height, at, alpha),
                    None => false,
                };
                cost = (rendered, began.elapsed() - rendered);
                stale = !presented;
            }
            // Drawing queues commands too (a pressed button acts when it is drawn); they must not wait a turn.
            if let Some(event) = test.in_render.take() {
                self.app.borrow_mut().handle(event);
            }
            let (late, quit) = self.dispatch(hwnd);
            if quit {
                break 'turns true;
            }
            let dispatched = early + late > 0;
            if dispatched {
                copy_capture_setting(hwnd, shadow);
            }

            // Shown only once it has the right picture, so coming back never flashes the old one.
            if update.visible && !shown {
                let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
                raise(hwnd, shadow);
                shown = true;
            }
            if (shown && has_shade) != shade_shown {
                shade_shown = !shade_shown;
                copy_capture_setting(hwnd, shadow);
                let _ = unsafe { ShowWindow(shadow, if shade_shown { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
            }
            if wants && !wanted_before {
                let began = Instant::now();
                self.take_focus(hwnd);
                self.log_focus("asked for", began, hwnd, shown, now, test);
            }

            let (mut quick, mut guard_slept) = (false, false);
            if update.visible && (update.animating || presented) {
                // One turn per refresh, paced by the compositor.
                let asked = Instant::now();
                let flushed = test.no_flush || unsafe { DwmFlush() }.is_ok();
                let returned = Instant::now();
                quick = returned - asked < Duration::from_millis(1);
                // DwmFlush stops blocking when there is nothing to wait for (display asleep, session
                // locked, compositor restarting), and the loop must not spin then. A quick return does
                // not show that by itself: after a long render the next refresh can be due at once.
                // A whole turn that was short does.
                let spinning = quick && last_flush.is_some_and(|last| returned - last < Duration::from_millis(2));
                if !flushed || spinning {
                    std::thread::sleep(Duration::from_millis(8));
                    guard_slept = true;
                }
                last_flush = Some(Instant::now());
            } else {
                last_flush = None;
                // Not after a command: the host may have run a message loop of its own while carrying
                // it out (a drag, say), and that loop took the wake-ups for events that are still waiting.
                if !dispatched && self.nothing_pending() {
                    let mut until = next_check.min(self.front_again.get().unwrap_or(next_check));
                    if let Some(secs) = update.next_wake {
                        until = until.min(now + secs);
                    }
                    if update.animating {
                        until = until.min(now + 0.1); // hidden but in motion: let it settle, cheaply
                    }
                    if let Some(due) = test.due() {
                        until = until.min(due);
                    }
                    sleeper.sleep(until - self.started.elapsed().as_secs_f64());
                }
            }
            test.frame(now, update.visible && update.animating, presented, cost, quick, guard_slept);
        };

        if !app_quit {
            self.finish(hwnd);
        }
        // Quitting with a view open: the keyboard goes back before the window does.
        self.return_focus(hwnd);
        let line = format!("the loop has ended | {}", self.status(hwnd, shown, test));
        test.log(self.started.elapsed().as_secs_f64(), &line);
    }

    /// Something other than the app has ended the loop. The app is asked to quit now, because
    /// only then does it write what it has not saved yet.
    fn finish(&self, hwnd: HWND) {
        // The end of the session may have asked already: then the answer is waiting.
        if self.dispatch(hwnd).1 {
            return;
        }
        self.ask_to_quit();
        let answered = within(QUIT_WAIT, || {
            let quit = self.dispatch(hwnd).1;
            if !quit {
                self.app.borrow_mut().update(self.started.elapsed().as_secs_f64());
            }
            quit
        });
        if !answered {
            log::warn!("the app did not agree to quit within {QUIT_WAIT:?}: quitting anyway");
            self.host.borrow_mut().dispatch(Command::Quit); // whoever waits on the pipe still gets an answer
        }
    }

    /// Gives the app what is still waiting for it and then the request that `isle quit` makes.
    /// Its answer is `Command::Quit`. Does nothing if the app is in the middle of something.
    fn ask_to_quit(&self) {
        let Ok(mut app) = self.app.try_borrow_mut() else { return };
        self.input.take().into_iter().chain(self.events.try_iter()).for_each(|event| app.handle(event));
        // Call 0, like the tray's: nobody waits for the reply.
        app.handle(SysEvent::Ipc(IpcCall { call: 0, request: Request::new("shell", "quit", Default::default()) }));
        app.update(self.started.elapsed().as_secs_f64());
    }

    /// Passes the commands the app has queued on to the host. Returns how many there were, and
    /// whether one of them ends the program.
    fn dispatch(&self, hwnd: HWND) -> (usize, bool) {
        let commands = self.app.borrow_mut().take_commands();
        let (count, mut quit) = (commands.len(), false);
        // Every one even after a quit: the reply to the request that asked for it comes after it.
        for command in commands {
            quit |= !self.execute(hwnd, command);
        }
        (count, quit)
    }

    /// False if the command ends the program.
    fn execute(&self, hwnd: HWND, command: Command) -> bool {
        let drag = matches!(command, Command::StartDrag(_));
        if drag && self.held.get() & held_bit(Button::Left) == 0 {
            // The press is over already: its end came in the same batch as the move that began the
            // drag. With no button down OLE would drop the files at once, wherever the pointer is.
            log::info!("no drag: the button is up again");
            self.input.borrow_mut().push(SysEvent::DragFinished(false));
            return true;
        }
        if drag {
            // The drag takes the mouse, and Windows never says that the button came up. For the app
            // the press ends with DragFinished, so the shell forgets it without a word.
            self.held.set(0);
            let _ = unsafe { ReleaseCapture() };
        }
        let go_on = self.host.borrow_mut().dispatch(command);
        if drag {
            // Asked afresh: the pointer is most likely somewhere else by now.
            self.tracking_leave.set(false);
            self.watch_for_leave(hwnd);
        }
        go_on
    }

    /// False if a message got through to the window procedure after this turn of the loop had
    /// passed the point where it would have been dealt with (Windows delivers some from inside
    /// calls like ShowWindow and SetForegroundWindow). Then the loop must not go to sleep on it.
    fn nothing_pending(&self) -> bool {
        self.input.borrow().is_empty() && !self.ending.get() && !self.display_changed.get() && !self.front_changed.get()
    }

    /// Looks at the display and tells the app if it changed, or regardless when `force`d. True if it told.
    fn send_display(&self, last: &mut Option<DisplayInfo>, force: bool, now: f64, test: &mut Harness) -> bool {
        let choice = self.app.borrow().config().placement.monitor;
        let Some(info) = display::query(choice) else { return false };
        if !force && *last == Some(info) {
            return false;
        }
        self.tell_display(last, info, now, test);
        true
    }

    fn tell_display(&self, last: &mut Option<DisplayInfo>, info: DisplayInfo, now: f64, test: &mut Harness) {
        *last = Some(info);
        self.monitor.set((info.monitor.x, info.monitor.y));
        test.log(now, &format!("display {info:?}"));
        self.app.borrow_mut().handle(SysEvent::Display(info));
    }

    /// Whether the island is to have the keyboard. Neither a hidden island nor a profile
    /// island wants it, whatever the app says.
    fn may_want_focus(&self, update: &Update) -> bool {
        update.visible && update.wants_focus && !self.profile
    }

    /// The shell's only way to the foreground, so that no path can get around the profile.
    fn bring_forward(&self, window: HWND) -> bool {
        if self.profile {
            return false;
        }
        self.foreground_asks.set(self.foreground_asks.get() + 1);
        unsafe { SetForegroundWindow(window) }.as_bool()
    }

    fn take_focus(&self, hwnd: HWND) {
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground != hwnd {
                self.focus_owner.set(foreground);
                // Windows refuses unless this process got the last input (it did not when the island
                // was opened from a script). The next click on the glass tries again.
                if !self.bring_forward(hwnd) {
                    log::warn!("Windows did not let the island take keyboard focus");
                }
            }
        }
        self.sync_focus(hwnd);
    }

    /// Gives the keyboard back, unless the user has already moved on to another window.
    fn return_focus(&self, hwnd: HWND) {
        unsafe {
            let owner = self.focus_owner.take();
            if GetForegroundWindow() == hwnd {
                // To the taskbar if the window that had it is gone: left on the pill, typing would go nowhere.
                let heir = if IsWindow(Some(owner)).as_bool() { Ok(owner) } else { taskbar_window() };
                if let Ok(heir) = heir {
                    self.bring_forward(heir);
                }
            }
        }
        self.sync_focus(hwnd);
    }

    /// Tells the app whether the island has the keyboard, when that has changed. Having it means
    /// being the foreground window, and nothing less: when Windows refuses a SetForegroundWindow
    /// it still makes the window active within its own thread, WM_SETFOCUS and all, and not a
    /// key will arrive.
    fn sync_focus(&self, hwnd: HWND) {
        let focused = unsafe { GetForegroundWindow() } == hwnd;
        if focused != self.focused.replace(focused) {
            self.input.borrow_mut().push(SysEvent::Focus(focused));
        }
    }

    /// The shell's own handling of a window message. None leaves the message to Windows.
    fn message(&self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ISLE_WAKE => {} // only there to wake the loop
            WM_NCHITTEST => {
                // Off the glass the window is not there, as far as clicks go. (Fully transparent
                // pixels never get this far: Windows passes those through by itself.)
                let at = local(point(lparam), self.monitor.get());
                let on_glass = self.app.try_borrow().is_ok_and(|app| app.hit_test(at));
                return Some(LRESULT(if on_glass { HTCLIENT as isize } else { HTTRANSPARENT as isize }));
            }
            WM_MOUSEACTIVATE if !self.wants_focus.get() => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_MOUSEMOVE => {
                // Not during a press: the pointer may be anywhere then, and when it is off the
                // window Windows answers the request with WM_MOUSELEAVE on the spot, move after move.
                if self.held.get() == 0 {
                    self.watch_for_leave(hwnd);
                }
                self.pointer(PointerKind::Move, on_screen(hwnd, lparam));
            }
            WM_MOUSELEAVE => {
                self.tracking_leave.set(false);
                // A press that wanders off the window has not left: it leaves when its last button comes up.
                if self.held.get() == 0 {
                    self.pointer(PointerKind::Leave, cursor());
                }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let button = button(msg);
                self.held.set(self.held.get() | held_bit(button));
                // Before the calls below: if one of them loses the capture, the end of this press is
                // queued from inside it, and that must not come before its beginning.
                self.pointer(PointerKind::Down(button), on_screen(hwnd, lparam));
                unsafe {
                    // So the moves and the release come here wherever the pointer goes.
                    SetCapture(hwnd);
                    if self.wants_focus.get() && GetForegroundWindow() != hwnd {
                        self.take_focus(hwnd);
                    }
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let (button, held) = (button(msg), self.held.get());
                // Only for a press the app saw begin: its end may have been reported already (capture lost).
                if held & held_bit(button) != 0 {
                    self.held.set(held & !held_bit(button));
                    self.pointer(PointerKind::Up(button), on_screen(hwnd, lparam));
                    if self.held.get() == 0 {
                        let _ = unsafe { ReleaseCapture() };
                        // Asked afresh, so that Windows says at once if the press ended off the window.
                        self.tracking_leave.set(false);
                        self.watch_for_leave(hwnd);
                    }
                }
            }
            // Something else took the mouse in the middle of a press, so the release will never come
            // here. (WM_CANCELMODE ends here as well: Windows answers it by releasing the capture.)
            WM_CAPTURECHANGED if lparam.0 != hwnd.0 as isize => {
                let held = self.held.take();
                if held != 0 {
                    let at = cursor();
                    for button in [Button::Left, Button::Right, Button::Middle] {
                        if held & held_bit(button) != 0 {
                            self.pointer(PointerKind::Up(button), at);
                        }
                    }
                    self.tracking_leave.set(false);
                    self.pointer(PointerKind::Leave, at);
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let notches = (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                let (dx, dy) = if msg == WM_MOUSEWHEEL { (0.0, notches) } else { (notches, 0.0) };
                self.pointer(PointerKind::Wheel { dx, dy }, point(lparam)); // wheel positions are already on the screen
            }
            // The SYS forms are the same keys with Alt held, and F10. Taking them here also keeps
            // Alt+F4 on an open island from being "close the window", which would end the program.
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                self.key(named_key(wparam.0 as u16), down, down && held_before(lparam));
            }
            WM_SYSCHAR => {} // left to Windows it beeps: there is no menu for Alt+letter to open
            WM_CHAR => match joined(&self.high_surrogate, wparam.0 as u16) {
                // Enter, Tab, Backspace, Escape and Space have already gone out as named keys.
                Some(c) if !c.is_control() && c != ' ' => self.key(Key::Char(c), true, held_before(lparam)),
                _ => {}
            },
            WM_SETFOCUS | WM_KILLFOCUS => self.sync_focus(hwnd),
            WM_DPICHANGED => self.display_changed.set(true), // and no resizing to the suggested rectangle
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                self.display_changed.set(true);
                return None;
            }
            WM_CLOSE => self.ending.set(true), // the loop asks the app first, and then destroys the window
            // The user signs out or the PC shuts down, and no program can call it off any more. (Until
            // then there is only WM_QUERYENDSESSION, which Windows answers with yes for us.) The
            // process may be ended as soon as this returns, so the app saves now, not in the loop.
            WM_ENDSESSION if wparam.0 != 0 => {
                self.ending.set(true);
                self.ask_to_quit();
            }
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            // Explorer started again.
            _ if msg == self.taskbar_created => {
                self.front_changed.set(true); // its new taskbar is on top of the island
                self.display_changed.set(true);
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// Asks Windows for a WM_MOUSELEAVE when the pointer goes off the window, unless that is already asked.
    fn watch_for_leave(&self, hwnd: HWND) {
        if !self.tracking_leave.replace(true) {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut track) };
        }
    }

    fn pointer(&self, kind: PointerKind, screen: POINT) {
        let event = PointerEvent { kind, pos: local(screen, self.monitor.get()), mods: mods() };
        self.input.borrow_mut().push(SysEvent::Pointer(event));
    }

    fn key(&self, key: Key, down: bool, repeat: bool) {
        self.input.borrow_mut().push(SysEvent::Key(KeyEvent { key, down, repeat, mods: mods() }));
    }

    /// Test log: the state every line ends with.
    fn status(&self, hwnd: HWND, shown: bool, test: &Harness) -> String {
        let foreground = unsafe { GetForegroundWindow() };
        let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        let idle_ms = unsafe {
            let _ = GetLastInputInfo(&mut input);
            GetTickCount().wrapping_sub(input.dwTime)
        };
        format!(
            "foreground={:?}{} focused={} user_idle={}s shown={shown} loops={} presents={} foreground_changes={} foreground_asks={}",
            foreground.0,
            if foreground == hwnd { " (island)" } else { "" },
            self.focused.get(),
            idle_ms / 1000,
            test.loops,
            test.presents,
            self.foreground_changes.get(),
            self.foreground_asks.get()
        )
    }

    /// Test log: what was asked of focus. What came of it is in the status: Windows may refuse,
    /// and the user may have moved on.
    fn log_focus(&self, what: &str, began: Instant, hwnd: HWND, shown: bool, now: f64, test: &mut Harness) {
        if test.logging() {
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            let line = format!("focus {what}, dealt with in {ms:.1} ms | {}", self.status(hwnd, shown, test));
            test.log(now, &line);
        }
    }

    /// Test step: the window Windows finds at a point, which is what decides where a click goes.
    fn hit(&self, hwnd: HWND, at: Vec2) -> String {
        let (x, y) = self.monitor.get();
        let found = unsafe { WindowFromPoint(POINT { x: x + at.x as i32, y: y + at.y as i32 }) };
        let mut class = [0u16; 64];
        unsafe { GetClassNameW(found, &mut class) };
        let island = if found == hwnd { " (island)" } else { "" };
        format!(" -> {:?} {}{island}, app.hit_test={}", found.0, from_wide(&class), self.app.borrow().hit_test(at))
    }
}

/// Takes turns until one says it is done. False if none has by the end of `limit`.
fn within(limit: Duration, mut turn: impl FnMut() -> bool) -> bool {
    let began = Instant::now();
    loop {
        if turn() {
            return true;
        }
        if began.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Test step: saves the screen around the island, its rectangle plus 40 px on each side.
fn save_shot(hwnd: HWND, shadow: HWND, path: &Path) -> String {
    let r = shot::island_rect(hwnd);
    let around = RectI { x: r.x - 40, y: r.y - 40, w: r.w + 80, h: r.h + 80 };
    let beneath = unsafe { GetWindow(hwnd, GW_HWNDNEXT) } == Ok(shadow);
    match shot::capture_screen(around).map(|image| image.save_png(path)) {
        Some(Ok(())) => {
            format!(" (island at {},{} size {}x{}, shadow window right beneath it: {beneath})", r.x, r.y, r.w, r.h)
        }
        Some(Err(e)) => format!(" not saved: {e}"),
        None => " nothing on screen to capture".into(),
    }
}

/// Back to the top of the always-on-top windows, the shadow right behind the island, without taking focus.
fn raise(island: HWND, shadow: HWND) {
    unsafe {
        let _ = SetWindowPos(island, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let _ = SetWindowPos(shadow, Some(island), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Test step: puts the island and its shadow right behind the taskbar, where a click on the taskbar leaves them.
fn lower(island: HWND, shadow: HWND) {
    unsafe {
        if let Ok(taskbar) = taskbar_window() {
            let _ = SetWindowPos(island, Some(taskbar), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            let _ = SetWindowPos(shadow, Some(island), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

fn taskbar_window() -> Result<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
}

/// The host can keep the island out of screen captures. Its shadow must not stay behind in them.
fn copy_capture_setting(island: HWND, shadow: HWND) {
    unsafe {
        let (mut wanted, mut current) = (0, 0);
        let _ = GetWindowDisplayAffinity(island, &mut wanted);
        let _ = GetWindowDisplayAffinity(shadow, &mut current);
        if wanted != current {
            let _ = SetWindowDisplayAffinity(shadow, WINDOW_DISPLAY_AFFINITY(wanted));
        }
    }
}

/// The two signed 16-bit halves of an LPARAM.
fn point(lparam: LPARAM) -> POINT {
    POINT { x: lparam.0 as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 }
}

/// The client-area position in a mouse message, as a point on the screen.
fn on_screen(hwnd: HWND, lparam: LPARAM) -> POINT {
    let mut at = point(lparam);
    let _ = unsafe { ClientToScreen(hwnd, &mut at) };
    at
}

/// Where the pointer is now, on the screen.
fn cursor() -> POINT {
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    at
}

/// A point on the screen, relative to the top-left of the island's monitor.
fn local(screen: POINT, monitor: (i32, i32)) -> Vec2 {
    vec2((screen.x - monitor.0) as f32, (screen.y - monitor.1) as f32)
}

/// Bit 30 of a key message: the key was down already, so this is auto-repeat.
fn held_before(lparam: LPARAM) -> bool {
    lparam.0 & (1 << 30) != 0
}

fn button(msg: u32) -> Button {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => Button::Left,
        WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
        _ => Button::Middle,
    }
}

fn held_bit(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
    }
}

fn mods() -> Modifiers {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
    Modifiers { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU), win: down(VK_LWIN) || down(VK_RWIN) }
}

fn named_key(vk: u16) -> Key {
    match VIRTUAL_KEY(vk) {
        VK_ESCAPE => Key::Escape,
        VK_RETURN => Key::Enter,
        VK_SPACE => Key::Space,
        VK_TAB => Key::Tab,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VIRTUAL_KEY(f) if (VK_F1.0..=VK_F24.0).contains(&f) => Key::F((f - VK_F1.0 + 1) as u8),
        _ => Key::Other(vk as u32),
    }
}

/// The character a WM_CHAR completes, if it completes one. WM_CHAR carries one UTF-16 unit, so
/// a character outside the basic plane comes as two messages: the first half waits in `high`.
fn joined(high: &Cell<u16>, unit: u16) -> Option<char> {
    if (0xD800..0xDC00).contains(&unit) {
        high.set(unit);
        return None;
    }
    let pair = [high.take(), unit];
    // A first half that is not followed by a second half is dropped, and the unit stands alone.
    let units = if pair[0] != 0 && (0xDC00..0xE000).contains(&unit) { &pair[..] } else { &pair[1..] };
    char::decode_utf16(units.iter().copied()).next()?.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::app::Env;
    use isle_core::config::Config;
    use std::path::PathBuf;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetCapture;
    use windows::Win32::UI::WindowsAndMessaging::WM_QUERYENDSESSION;

    /// A shell of this thread's own, with a window that is never shown.
    fn shell() -> (Rc<Shell>, HWND) {
        shell_with(false)
    }

    fn shell_with(profile: bool) -> (Rc<Shell>, HWND) {
        let (sink, events) = Sink::channel();
        let shell = Shell::new(App::new(Config::default(), Env::default()), Host::bare(sink), events);
        install(Shell { profile, ..shell })
    }

    fn install(shell: Shell) -> (Rc<Shell>, HWND) {
        let shell = Rc::new(shell);
        SHELL.set(Some(shell.clone()));
        let hwnd = create_window(w!("IsleTestIsland"), window_proc, WS_EX_TOOLWINDOW).unwrap();
        shell.input.take();
        (shell, hwnd)
    }

    /// Hands the window a message directly. No input is made: nothing but this window sees it.
    fn send(hwnd: HWND, msg: u32) {
        unsafe { SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(lparam(5, 5))) };
    }

    fn pointer_kinds(shell: &Shell) -> Vec<PointerKind> {
        let kind = |event| match event {
            SysEvent::Pointer(pointer) => Some(pointer.kind),
            _ => None,
        };
        shell.input.take().into_iter().filter_map(kind).collect()
    }

    /// Loses the capture to the island and at once takes it away from the island again.
    unsafe extern "system" fn thief(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_CAPTURECHANGED {
            let _ = ReleaseCapture();
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    #[test]
    fn a_press_that_loses_the_mouse_at_once_still_begins_before_it_ends() {
        let (shell, hwnd) = shell();
        let other = create_window(w!("IsleTestThief"), thief, WS_EX_TOOLWINDOW).unwrap();
        unsafe { SetCapture(other) };
        send(hwnd, WM_LBUTTONDOWN);
        let expected = [PointerKind::Down(Button::Left), PointerKind::Up(Button::Left), PointerKind::Leave];
        assert_eq!(pointer_kinds(&shell), expected);
        assert_eq!(shell.held.get(), 0);
        unsafe {
            let _ = DestroyWindow(other);
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn a_drag_out_leaves_no_press_behind() {
        let (shell, hwnd) = shell();
        send(hwnd, WM_LBUTTONDOWN);
        assert_eq!(pointer_kinds(&shell), [PointerKind::Down(Button::Left)]);
        assert_eq!(unsafe { GetCapture() }, hwnd);
        assert!(shell.execute(hwnd, Command::StartDrag(vec![r"C:\no such file".into()])));
        assert!(matches!(shell.events.try_recv(), Ok(SysEvent::DragFinished(false))));
        assert_eq!(unsafe { GetCapture() }, HWND::default());
        assert_eq!(shell.held.get(), 0);
        // A release that does come through (the drag never started) belongs to no press.
        send(hwnd, WM_LBUTTONUP);
        assert_eq!(pointer_kinds(&shell), []);
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// No drag can start here even without the check: this host has no drag and drop. That the
    /// answer comes from the shell, and none from the host, shows that the host was never asked.
    #[test]
    fn a_drag_whose_button_is_up_again_is_not_started() {
        let (shell, hwnd) = shell();
        let file = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        for end in [WM_LBUTTONUP, WM_CAPTURECHANGED] {
            send(hwnd, WM_LBUTTONDOWN);
            send(hwnd, WM_RBUTTONDOWN); // another button is no reason to go on, and its press stays
            send(hwnd, end);
            shell.input.take();
            let held = shell.held.get();
            assert!(shell.execute(hwnd, Command::StartDrag(vec![file.clone()])));
            assert!(matches!(shell.input.take()[..], [SysEvent::DragFinished(false)]));
            assert!(shell.events.try_recv().is_err());
            assert_eq!(shell.held.get(), held);
            send(hwnd, WM_RBUTTONUP);
        }
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn a_profile_island_never_asks_for_the_foreground_when_a_view_opens() {
        for profile in [false, true] {
            let (shell, hwnd) = shell_with(profile);
            // By hotkey: a view that is opened over the pipe does not ask for the keyboard.
            shell.app.borrow_mut().handle(SysEvent::Hotkey("toggle".into()));
            let update = shell.app.borrow_mut().update(0.0);
            assert!(update.visible && update.wants_focus, "the view is open");
            assert_eq!(shell.may_want_focus(&update), !profile);
            if profile {
                shell.wants_focus.set(shell.may_want_focus(&update));
                let activate = unsafe { SendMessageW(hwnd, WM_MOUSEACTIVATE, None, None) };
                assert_eq!(activate, LRESULT(MA_NOACTIVATE as isize), "a click does not activate it");
                // And if the loop ever got that wrong, every path to the foreground is still closed.
                shell.wants_focus.set(true);
                send(hwnd, WM_LBUTTONDOWN);
                shell.take_focus(hwnd);
                shell.return_focus(hwnd);
                assert!(!shell.bring_forward(hwnd));
                assert_eq!(shell.foreground_asks.get(), 0);
                assert!(!shell.input.take().iter().any(|event| matches!(event, SysEvent::Focus(true))));
            }
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    /// An island whose last change of a setting (the scale, to 1.2) is not in its file yet: the
    /// core writes at most twice a second.
    fn shell_with_unsaved_change(name: &str) -> (Rc<Shell>, HWND, PathBuf) {
        let dir = std::env::temp_dir().join(format!("isle-shell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (sink, events) = Sink::channel();
        let env = Env { config_path: Some(dir.join("config.json")), ..Env::default() };
        let (shell, hwnd) = install(Shell::new(App::new(Config::default(), env), Host::bare(sink), events));
        for scale in [1.1, 1.2] {
            shell.app.borrow_mut().handle(set_scale(scale));
            shell.app.borrow_mut().update(shell.started.elapsed().as_secs_f64());
        }
        shell.app.borrow_mut().take_commands();
        assert_eq!(saved_scale(&dir), 1.1, "the second change waits");
        (shell, hwnd, dir)
    }

    fn ask(cmd: &str, args: serde_json::Value) -> SysEvent {
        SysEvent::Ipc(IpcCall { call: 0, request: Request::new("shell", cmd, args) })
    }

    fn set_scale(scale: f64) -> SysEvent {
        ask("config.set", serde_json::json!({ "path": "appearance.scale", "value": scale }))
    }

    fn saved_scale(dir: &Path) -> f32 {
        Config::load(&dir.join("config.json")).appearance.scale
    }

    /// The real loop, with a window that never gets a picture because the app is told to stay hidden.
    fn run_hidden(shell: &Shell, hwnd: HWND) -> Duration {
        let hidden = isle_core::sys::PresenceState { fullscreen: true, ..Default::default() };
        shell.input.borrow_mut().insert(0, SysEvent::Presence(hidden));
        let began = Instant::now();
        shell.run(hwnd, HWND::default(), &mut Harness::default());
        began.elapsed()
    }

    #[test]
    fn every_way_to_end_the_island_saves_what_was_not_saved_yet() {
        type End = fn(&Shell, HWND);
        let ends: [(&str, End); 5] = [
            // What the pipe and the tray both send.
            ("request", |shell, _| shell.input.borrow_mut().push(ask("quit", Default::default()))),
            ("close", |_, hwnd| unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap()),
            ("destroyed", |_, hwnd| unsafe { DestroyWindow(hwnd) }.unwrap()),
            ("quit message", |_, _| unsafe { PostQuitMessage(0) }),
            ("session", |_, hwnd| unsafe {
                assert_eq!(SendMessageW(hwnd, WM_QUERYENDSESSION, None, None), LRESULT(1), "it does not object");
                SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), None);
            }),
        ];
        for (name, end) in ends {
            let (shell, hwnd, dir) = shell_with_unsaved_change(&name.replace(' ', "-"));
            end(&shell, hwnd);
            let took = run_hidden(&shell, hwnd);
            assert_eq!(saved_scale(&dir), 1.2, "{name}");
            assert!(took < QUIT_WAIT, "{name}: the app answered, and yet it took {took:?}");
            assert!(shell.app.borrow_mut().take_commands().is_empty(), "{name}: nothing is left undone");
            let _ = unsafe { DestroyWindow(hwnd) };
            // DestroyWindow posts a quit message, which must not end the next island.
            while unsafe { PeekMessageW(&mut MSG::default(), None, 0, 0, PM_REMOVE) }.as_bool() {}
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_end_of_the_session_saves_before_it_returns_and_a_shutdown_called_off_changes_nothing() {
        let (shell, hwnd, dir) = shell_with_unsaved_change("session-now");
        unsafe {
            SendMessageW(hwnd, WM_QUERYENDSESSION, None, None);
            SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(0)), None);
        }
        assert!(!shell.ending.get());
        assert_eq!(saved_scale(&dir), 1.1);
        // In the middle of a frame the app cannot be asked; the loop does it right after.
        let drawing = shell.app.borrow_mut();
        unsafe { SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), None) };
        drop(drawing);
        assert!(shell.ending.get() && !shell.nothing_pending());
        assert_eq!(saved_scale(&dir), 1.1);
        unsafe { SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), None) };
        assert_eq!(saved_scale(&dir), 1.2, "without a turn of the loop");
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_request_that_is_still_waiting_when_the_island_ends_is_carried_out() {
        let (shell, hwnd, dir) = shell_with_unsaved_change("waiting");
        shell.input.borrow_mut().push(set_scale(1.3));
        shell.finish(hwnd);
        assert_eq!(saved_scale(&dir), 1.3);
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_app_that_never_agrees_to_quit_is_not_waited_for_longer_than_the_limit() {
        let began = Instant::now();
        assert!(!within(Duration::from_millis(100), || false));
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(100) && took < Duration::from_millis(500), "{took:?}");
        let mut turns = 0;
        assert!(within(QUIT_WAIT, || {
            turns += 1;
            turns == 3
        }));
        assert_eq!(turns, 3);
    }

    fn lparam(x: i16, y: i16) -> LPARAM {
        LPARAM(((y as u16 as isize) << 16) | x as u16 as isize)
    }

    #[test]
    fn positions_in_messages_are_signed_16_bit_halves() {
        assert_eq!(point(lparam(92, 29)), POINT { x: 92, y: 29 });
        // on a monitor to the left of and above the primary one
        assert_eq!(point(lparam(-1920, -5)), POINT { x: -1920, y: -5 });
        assert_eq!(point(lparam(i16::MAX, i16::MIN)), POINT { x: 32767, y: -32768 });
        // whatever sits above bit 31 is not part of the position
        assert_eq!(point(LPARAM(lparam(7, -3).0 | (0x5A << 32))), POINT { x: 7, y: -3 });
    }

    #[test]
    fn screen_points_become_relative_to_the_monitor() {
        assert_eq!(local(POINT { x: 1280, y: 24 }, (0, 0)), vec2(1280.0, 24.0));
        assert_eq!(local(POINT { x: 2600, y: 30 }, (2560, 0)), vec2(40.0, 30.0));
        // a monitor to the left of and above the primary one, and a point just off its corner
        assert_eq!(local(POINT { x: -1900, y: -1070 }, (-1920, -1080)), vec2(20.0, 10.0));
        assert_eq!(local(POINT { x: -1925, y: -1090 }, (-1920, -1080)), vec2(-5.0, -10.0));
    }

    #[test]
    fn virtual_keys_become_named_keys() {
        let named = [
            (0x1B, Key::Escape),
            (0x0D, Key::Enter),
            (0x20, Key::Space),
            (0x09, Key::Tab),
            (0x08, Key::Backspace),
            (0x2E, Key::Delete),
            (0x25, Key::Left),
            (0x27, Key::Right),
            (0x26, Key::Up),
            (0x28, Key::Down),
            (0x24, Key::Home),
            (0x23, Key::End),
            (0x21, Key::PageUp),
            (0x22, Key::PageDown),
            (0x70, Key::F(1)),
            (0x73, Key::F(4)),
            (0x87, Key::F(24)),
        ];
        for (vk, key) in named {
            assert_eq!(named_key(vk), key, "virtual key {vk:#x}");
        }
        // Everything else keeps its code: a letter, Shift, and the keys either side of the F row.
        for vk in [0x41, 0x10, 0x6F, 0x88] {
            assert_eq!(named_key(vk), Key::Other(vk as u32));
        }
    }

    #[test]
    fn two_halves_of_a_character_are_joined() {
        let high = Cell::new(0);
        assert_eq!(joined(&high, 0xE9), Some('é'));
        assert_eq!(joined(&high, 0xD83D), None);
        assert_eq!(joined(&high, 0xDE00), Some('😀'));
        assert_eq!(high.get(), 0, "nothing is left waiting");
        // a second half with no first half is not a character
        assert_eq!(joined(&high, 0xDE00), None);
        // a first half that is never completed is dropped, and what follows is still read
        assert_eq!(joined(&high, 0xD83D), None);
        assert_eq!(joined(&high, 0x61), Some('a'));
        assert_eq!(joined(&high, 0xD83D), None);
        assert_eq!(joined(&high, 0xD83E), None);
        assert_eq!(joined(&high, 0xDD16), Some('🤖'));
    }
}

//! Pictures of other apps' windows, taken only on request. Executes PeekWindow; answers with SysEvent::WindowPeek.
//!
//! The pictures are private: they are never logged or written to disk.

use crate::provider::{Provider, Sink};
use crate::util::worker::{Worker, WorkerSink};
use isle_core::image::{Image, SharedImage};
use isle_core::sys::{Command, SysEvent, WindowPeek};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION};
use windows::Win32::UI::HiDpi::{
    GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW, PW_RENDERFULLCONTENT,
    SMTO_ABORTIFHUNG, WM_NULL,
};

const MAX_WAITING: usize = 8;
/// The pictures are private, so they do not stay in memory once nobody has asked for this long.
const FORGET: Duration = Duration::from_secs(3);
/// The same window is captured at most this often.
const CAPTURE_INTERVAL: Duration = Duration::from_millis(100);
/// How long a window may take to show that it handles messages.
const REPLY_LIMIT_MS: u32 = 200;

/// Width and height in physical pixels.
type Size = (u32, u32);
type Request = (u64, Size);

struct Peeker {
    tx: Sender<Request>,
    worker: Worker,
}

impl Provider for Peeker {
    fn command(&mut self, cmd: &Command) {
        if let Command::PeekWindow { window, max_width, max_height } = *cmd {
            let _ = self.tx.send((window, (max_width.max(1), max_height.max(1))));
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for Peeker {
    fn drop(&mut self) {
        // Losing the sender then wakes the thread.
        self.worker.signal();
    }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn("window_peek", sink, move |sink| run(&sink, &rx))?;
    Ok(Box::new(Peeker { tx, worker }))
}

fn run(sink: &WorkerSink, rx: &Receiver<Request>) {
    // Real pixels: window rectangles and pictures must match.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let answer = |window, image| sink.send(SysEvent::WindowPeek(WindowPeek { window, image }));
    let mut queue = Queue::default();
    let mut pictures = Pictures::default();
    while !sink.stopped() {
        let Some(next) = queue.0.pop_front() else {
            match rx.recv_timeout(FORGET) {
                Ok(request) => _ = queue.push(request),
                Err(RecvTimeoutError::Timeout) => {
                    pictures.0.clear();
                    match rx.recv() {
                        Ok(request) => _ = queue.push(request),
                        Err(_) => return,
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        };
        for image in pictures.serve(&next, Instant::now(), capture) {
            answer(next.window, image);
        }
        for request in rx.try_iter() {
            if let Some(dropped) = queue.push(request) {
                dropped.sizes.iter().for_each(|_| answer(dropped.window, None));
            }
        }
    }
}

/// The requests for one window that will share its next picture.
#[derive(Debug, PartialEq)]
struct Waiting {
    window: u64,
    /// The box of each request, newest last. Each one gets its own answer.
    sizes: Vec<Size>,
}

#[derive(Default)]
struct Queue(VecDeque<Waiting>);

impl Queue {
    /// Returns what had to make room.
    fn push(&mut self, (window, size): Request) -> Option<Waiting> {
        if let Some(waiting) = self.0.iter_mut().find(|w| w.window == window) {
            waiting.sizes.push(size);
            return None;
        }
        let dropped = if self.0.len() == MAX_WAITING { self.0.pop_front() } else { None };
        self.0.push_back(Waiting { window, sizes: vec![size] });
        dropped
    }
}

/// The latest picture of each window captured within `CAPTURE_INTERVAL`, and when that was.
#[derive(Default)]
struct Pictures(HashMap<u64, (Instant, Option<SharedImage>)>);

impl Pictures {
    /// One answer per waiting request, from a single capture at most.
    fn serve(
        &mut self,
        waiting: &Waiting,
        now: Instant,
        capture: impl FnOnce(u64, Size) -> Option<Image>,
    ) -> Vec<Option<SharedImage>> {
        self.0.retain(|_, (at, _)| now.duration_since(*at) < CAPTURE_INTERVAL);
        let (_, picture) = self.0.entry(waiting.window).or_insert_with(|| {
            let newest = waiting.sizes.last().copied().unwrap_or((1, 1));
            (now, capture(waiting.window, newest).map(Arc::new))
        });
        waiting.sizes.iter().map(|size| picture.as_ref().map(|picture| fit(picture, *size))).collect()
    }
}

/// The picture itself if it fits, else a smaller copy.
fn fit(picture: &SharedImage, max: Size) -> SharedImage {
    let size = (picture.width, picture.height);
    let (width, height) = size_to_fit(size, max);
    if (width, height) == size {
        return picture.clone();
    }
    let rgba = shrink(&picture.rgba, size.0, (0, 0), size, (width, height));
    Arc::new(Image { width, height, rgba })
}

/// The largest size with the same aspect ratio inside `max`, never larger than the original.
fn size_to_fit((w, h): Size, (max_w, max_h): Size) -> Size {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    if w as u64 * max_h as u64 >= h as u64 * max_w as u64 {
        (max_w, scaled(h, max_w, w).max(1))
    } else {
        (scaled(w, max_h, h).max(1), max_h)
    }
}

/// `side` of something `from` long, once that is `to` long.
fn scaled(side: u32, to: u32, from: u32) -> u32 {
    (side as f64 * to as f64 / from as f64).round() as u32
}

/// Scales the part of `src` at `x, y` with size `w, h` down to `to`: each pixel is the average of the ones it covers.
/// `src` has four bytes per pixel and rows of `src_width` pixels.
fn shrink(src: &[u8], src_width: u32, (x, y): Size, (w, h): Size, to: Size) -> Vec<u8> {
    let covered = |i: u32, from: u32, to: u32| {
        let (i, from, to) = (i as usize, from as usize, to as usize);
        i * from / to..((i + 1) * from).div_ceil(to)
    };
    let mut out = Vec::with_capacity(to.0 as usize * to.1 as usize * 4);
    for ty in 0..to.1 {
        let rows = covered(ty, h, to.1);
        for tx in 0..to.0 {
            let columns = covered(tx, w, to.0);
            let count = (rows.len() * columns.len()) as u64;
            let mut sum = [0u64; 4];
            for row in rows.clone() {
                let start = ((y as usize + row) * src_width as usize + x as usize + columns.start) * 4;
                for pixel in src[start..start + columns.len() * 4].chunks_exact(4) {
                    sum.iter_mut().zip(pixel).for_each(|(sum, c)| *sum += *c as u64);
                }
            }
            out.extend(sum.map(|sum| ((sum + count / 2) / count) as u8));
        }
    }
    out
}

/// What the window shows now, scaled down to fit inside `max`.
fn capture(window: u64, max: Size) -> Option<Image> {
    let hwnd = HWND(window as *mut c_void);
    if !can_be_seen(hwnd) || !is_readable(hwnd) || !answers(hwnd) {
        return None;
    }
    let mut outer = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut outer) }.ok()?;
    // Leaves out the invisible resize border that the window rectangle includes.
    let frame: RECT = dwm_attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS)?;
    // An app that ignores the screen's scale draws at a size of its own, which Windows stretches on the screen.
    let mut own = RECT::default();
    in_scale_of(hwnd, || unsafe { GetWindowRect(hwnd, &mut own) }).ok()?;
    let size = |from: i32, to: i32| u32::try_from(to - from).ok().filter(|side| *side > 0);
    let (width, height) = (size(own.left, own.right)?, size(own.top, own.bottom)?);
    let (wide, high) = (size(outer.left, outer.right)?, size(outer.top, outer.bottom)?);
    // Where an edge of the frame is in the window's own drawing.
    let x = |edge: i32| scaled((edge - outer.left).clamp(0, wide as i32) as u32, width, wide);
    let y = |edge: i32| scaled((edge - outer.top).clamp(0, high as i32) as u32, height, high);
    let (left, top) = (x(frame.left), y(frame.top));
    let crop = (x(frame.right).checked_sub(left)?, y(frame.bottom).checked_sub(top)?);
    if crop.0 == 0 || crop.1 == 0 {
        return None;
    }
    let to = size_to_fit(crop, max);
    let mut rgba = print_window(hwnd, (width, height), |bgra| shrink(bgra, width, (left, top), crop, to))?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        // GDI does not maintain alpha.
        pixel[3] = 255;
    }
    Image::new(to.0, to.1, rgba)
}

/// Does `f` with the window's own view of the screen's scale: sizes are then what the window takes them to be.
fn in_scale_of<T>(hwnd: HWND, f: impl FnOnce() -> T) -> T {
    let before = unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd)) };
    let out = f();
    unsafe { SetThreadDpiAwarenessContext(before) };
    out
}

/// Hands `read` the whole window at its own size, invisible border included, as top-down BGRA.
fn print_window(hwnd: HWND, (width, height): Size, read: impl FnOnce(&[u8]) -> Vec<u8>) -> Option<Vec<u8>> {
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: -(height as i32), // top-down
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    unsafe {
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        let previous = SelectObject(dc, bitmap.into());
        let print = || PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        let printed = !previous.is_invalid() && in_scale_of(hwnd, print);
        let _ = GdiFlush();
        let out = printed.then(|| read(std::slice::from_raw_parts(bits as *const u8, width as usize * height as usize * 4)));
        SelectObject(dc, previous);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        out
    }
}

/// Also false for a window that does not exist.
fn can_be_seen(hwnd: HWND) -> bool {
    let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    // Cloaked: on another virtual desktop, or a suspended store app.
    shown && dwm_attribute::<u32>(hwnd, DWMWA_CLOAKED) == Some(0)
}

/// Windows refuses this access to a process that runs elevated while Isle does not.
fn is_readable(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        OpenProcess(PROCESS_QUERY_INFORMATION, false, pid).map(|process| _ = CloseHandle(process)).is_ok()
    }
}

/// PrintWindow waits for the window's thread without a limit, so a hung one is not asked.
fn answers(hwnd: HWND) -> bool {
    unsafe { SendMessageTimeoutW(hwnd, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, REPLY_LIMIT_MS, None) }.0 != 0
}

fn dwm_attribute<T: Default>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    unsafe { DwmGetWindowAttribute(hwnd, attribute, (&raw mut value).cast(), size_of::<T>() as u32) }.ok()?;
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::msg_thread::MsgThread;
    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, LRESULT, POINT};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, DPI_AWARENESS_CONTEXT_UNAWARE,
        DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WAIT: Duration = Duration::from_secs(5);
    const CLIENT: (i32, i32) = (400, 200);
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// A window with a colour in each quarter, far off screen and never activated. Dropping it destroys it.
    struct TestWindow {
        hwnd: u64,
        _thread: MsgThread,
    }

    impl TestWindow {
        fn new(style: WINDOW_STYLE) -> TestWindow {
            TestWindow::with_dpi(style, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        }

        fn with_dpi(style: WINDOW_STYLE, dpi: DPI_AWARENESS_CONTEXT) -> TestWindow {
            struct Destroy(HWND);
            impl Drop for Destroy {
                fn drop(&mut self) {
                    let _ = unsafe { DestroyWindow(self.0) };
                }
            }
            let (tx, rx) = mpsc::channel();
            let dpi = dpi.0 as isize;
            let thread = MsgThread::spawn("test-window", move |_| {
                let window = Destroy(unsafe {
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT(dpi as _));
                    create(style)
                });
                tx.send(window.0 .0 as u64).unwrap();
                move |_: &MSG| _ = &window
            });
            TestWindow { _thread: thread.unwrap(), hwnd: rx.recv_timeout(WAIT).unwrap() }
        }

        fn handle(&self) -> HWND {
            HWND(self.hwnd as *mut c_void)
        }
    }

    unsafe fn create(style: WINDOW_STYLE) -> HWND {
        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let class = w!("IsleTestPeek");
            // Fails harmlessly when another test registered it first.
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(paint), hInstance: instance, lpszClassName: class, ..Default::default() });
            let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let mut r = RECT { left: 0, top: 0, right: CLIENT.0, bottom: CLIENT.1 };
            AdjustWindowRectEx(&mut r, style, false, ex).unwrap();
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let hwnd = CreateWindowExW(ex, class, w!(""), style, -20000, -20000, w, h, None, None, Some(instance), None).unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(hwnd);
            hwnd
        }
    }

    unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            if msg != WM_PAINT {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let (w, h) = (CLIENT.0 / 2, CLIENT.1 / 2);
            for (x, y, c) in [(0, 0, RED), (w, 0, GREEN), (0, h, BLUE), (w, h, WHITE)] {
                let brush = CreateSolidBrush(COLORREF(u32::from_le_bytes([c[0], c[1], c[2], 0])));
                FillRect(dc, &RECT { left: x, top: y, right: x + w, bottom: y + h }, brush);
                let _ = DeleteObject(brush.into());
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
    }

    fn peek(provider: &mut dyn Provider, window: u64, max: Size) {
        provider.command(&Command::PeekWindow { window, max_width: max.0, max_height: max.1 });
    }

    fn answer(events: &Receiver<SysEvent>) -> WindowPeek {
        match events.recv_timeout(WAIT) {
            Ok(SysEvent::WindowPeek(peek)) => peek,
            other => panic!("{other:?}"),
        }
    }

    /// Asks a fresh provider once.
    fn peek_once(window: u64, max: Size) -> Option<SharedImage> {
        let (sink, events) = Sink::channel();
        let mut provider = start(sink).unwrap();
        peek(&mut *provider, window, max);
        let peek = answer(&events);
        assert_eq!(peek.window, window);
        peek.image
    }

    /// A picture is black until DWM has composed the window's first frame.
    fn wait_for_content(window: &TestWindow) {
        let start = Instant::now();
        while peek_once(window.hwnd, (1, 1)).is_none_or(|image| pixel(&image, 0, 0) == [0, 0, 0, 255]) {
            assert!(start.elapsed() < WAIT, "the window stays black");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.rgba[at..at + 4].try_into().unwrap()
    }

    /// The colours of the four quarters, given where the client area is in the picture.
    fn assert_quarters(image: &Image, (x, y): (f32, f32), (w, h): (f32, f32)) {
        for (fx, fy, colour) in [(0.25, 0.25, RED), (0.75, 0.25, GREEN), (0.25, 0.75, BLUE), (0.75, 0.75, WHITE)] {
            assert_eq!(pixel(image, (x + w * fx) as u32, (y + h * fy) as u32), colour, "at {fx}, {fy} of {image:?}");
        }
    }

    #[test]
    fn the_picture_fits_the_box_and_has_the_colours_in_place() {
        let window = TestWindow::new(WS_POPUP);
        wait_for_content(&window);
        for (max, size) in [((100, 100), (100, 50)), ((1000, 20), (40, 20)), ((4000, 4000), (400, 200)), ((0, 0), (1, 1))] {
            let image = peek_once(window.hwnd, max).expect("a picture");
            assert_eq!((image.width, image.height), size);
            assert!(image.rgba.chunks_exact(4).all(|p| p[3] == 255), "opaque");
            if size != (1, 1) {
                assert_quarters(&image, (0.0, 0.0), (size.0 as f32, size.1 as f32));
            }
        }
    }

    #[test]
    fn the_invisible_border_is_cut_off() {
        let window = TestWindow::new(WS_OVERLAPPEDWINDOW);
        wait_for_content(&window);
        let (mut outer, mut client) = (RECT::default(), POINT::default());
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            GetWindowRect(window.handle(), &mut outer).unwrap();
            ClientToScreen(window.handle(), &mut client).unwrap();
        }
        let frame: RECT = dwm_attribute(window.handle(), DWMWA_EXTENDED_FRAME_BOUNDS).unwrap();
        assert!(frame.left > outer.left && frame.right < outer.right, "{frame:?} in {outer:?}");
        let image = peek_once(window.hwnd, (4000, 4000)).expect("a picture");
        assert_eq!((image.width as i32, image.height as i32), (frame.right - frame.left, frame.bottom - frame.top));
        // The client area must sit exactly where it does on the screen.
        let (x, y) = ((client.x - frame.left) as u32, (client.y - frame.top) as u32);
        assert_eq!(pixel(&image, x, y), RED);
        assert_ne!(pixel(&image, x, y - 1), RED);
        assert_eq!(pixel(&image, x + 199, y + 99), RED);
        assert_eq!(pixel(&image, x + 200, y + 99), GREEN);
        assert_eq!(pixel(&image, x + 199, y + 100), BLUE);
        assert_eq!(pixel(&image, x + 200, y + 100), WHITE);
    }

    /// Windows stretches such a window on a scaled display (at 100% this shows nothing new, and a system-aware window
    /// is stretched only where the scale is not the one of the sign-in); the picture must be filled.
    #[test]
    fn a_window_that_ignores_dpi_fills_its_picture() {
        for dpi in [DPI_AWARENESS_CONTEXT_UNAWARE, DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE] {
            let window = TestWindow::with_dpi(WS_POPUP, dpi);
            wait_for_content(&window);
            let image = peek_once(window.hwnd, (100, 100)).expect("a picture");
            assert_eq!((image.width, image.height), (100, 50));
            assert_quarters(&image, (0.0, 0.0), (100.0, 50.0));
        }
    }

    /// The same with a title bar and the invisible border: they are cut off where they are in the window's own drawing.
    #[test]
    fn a_window_that_ignores_dpi_loses_its_border_and_nothing_else() {
        let window = TestWindow::with_dpi(WS_OVERLAPPEDWINDOW, DPI_AWARENESS_CONTEXT_UNAWARE);
        wait_for_content(&window);
        let image = peek_once(window.hwnd, (4000, 4000)).expect("a picture");
        // The client area ends a border's width, a pixel or two, from the sides and the bottom.
        let (w, h) = (image.width, image.height);
        assert!((400..=404).contains(&w) && (201..=250).contains(&h), "{w}x{h}");
        assert_eq!(pixel(&image, 4, h - 5), BLUE);
        assert_eq!(pixel(&image, w - 5, h - 5), WHITE);
        assert_eq!(pixel(&image, 4, h - 195), RED);
        assert_eq!(pixel(&image, w - 5, h - 195), GREEN);
    }

    #[test]
    fn windows_without_a_picture_give_none() {
        let window = TestWindow::new(WS_POPUP);
        wait_for_content(&window);
        assert!(peek_once(window.hwnd, (100, 100)).is_some());
        let _ = unsafe { ShowWindow(window.handle(), SW_HIDE) };
        assert_eq!(peek_once(window.hwnd, (100, 100)), None, "hidden");
        let _ = unsafe { ShowWindow(window.handle(), SW_SHOWMINNOACTIVE) };
        assert!(unsafe { IsIconic(window.handle()) }.as_bool());
        assert_eq!(peek_once(window.hwnd, (100, 100)), None, "minimized");
        let hwnd = window.hwnd;
        drop(window);
        assert_eq!(peek_once(hwnd, (100, 100)), None, "destroyed");
        assert_eq!(peek_once(0, (100, 100)), None, "zero");
    }

    #[test]
    fn a_hung_window_gives_none_soon() {
        // Its thread, this one, handles no messages.
        let hwnd = unsafe { create(WS_POPUP) };
        let asked = Instant::now();
        let image = peek_once(hwnd.0 as u64, (100, 100));
        let took = asked.elapsed();
        unsafe { DestroyWindow(hwnd) }.unwrap();
        assert_eq!(image, None);
        assert!(took < Duration::from_secs(1), "took {took:?}");
    }

    /// The taskbar stands for a window of another process. Only whether there is an answer is looked at.
    #[test]
    fn another_process_gets_an_answer() {
        if let Ok(taskbar) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } {
            println!("taskbar: picture {}", peek_once(taskbar.0 as u64, (8, 8)).is_some());
        }
    }

    #[test]
    fn nothing_is_said_unasked_and_a_burst_shares_captures() {
        let window = TestWindow::new(WS_POPUP);
        let (sink, events) = Sink::channel();
        let mut provider = start(sink).unwrap();
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
        let asked = Instant::now();
        for _ in 0..10 {
            peek(&mut *provider, window.hwnd, (100, 100));
        }
        let images: Vec<_> = (0..10).map(|_| answer(&events).image.expect("a picture")).collect();
        let allowed = 1 + asked.elapsed().as_millis() / CAPTURE_INTERVAL.as_millis();
        // Each capture makes a new image, and an answer from the last picture shares it.
        let captures = 1 + images.windows(2).filter(|pair| !Arc::ptr_eq(&pair[0], &pair[1])).count();
        assert!(captures as u128 <= allowed, "{captures} captures, {allowed} allowed");
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err(), "an answer too many");
        std::thread::sleep(CAPTURE_INTERVAL);
        peek(&mut *provider, window.hwnd, (100, 100));
        assert!(!Arc::ptr_eq(&answer(&events).image.unwrap(), &images[9]), "a new picture after the interval");
        drop(provider);
        assert!(events.recv().is_err(), "the thread has ended");
    }

    #[test]
    fn the_queue_merges_by_window_and_drops_the_oldest() {
        let mut queue = Queue::default();
        for window in 0..MAX_WAITING as u64 {
            assert_eq!(queue.push((window, (1, 1))), None);
        }
        assert_eq!(queue.push((0, (2, 2))), None);
        assert_eq!(queue.push((99, (3, 3))), Some(Waiting { window: 0, sizes: vec![(1, 1), (2, 2)] }));
        assert_eq!(queue.0.len(), MAX_WAITING);
        assert_eq!(queue.0.back(), Some(&Waiting { window: 99, sizes: vec![(3, 3)] }));
    }

    #[test]
    fn a_window_is_captured_once_per_interval_and_every_answer_fits_its_box() {
        let (mut pictures, t0) = (Pictures::default(), Instant::now());
        let waiting = Waiting { window: 7, sizes: vec![(10, 10), (40, 40)] };
        let image = |(w, h): Size| Image::new(w, h, vec![9; (w * h * 4) as usize]);
        let sizes = |answers: Vec<Option<SharedImage>>| answers.iter().flatten().map(|i| (i.width, i.height)).collect::<Vec<_>>();
        assert_eq!(sizes(pictures.serve(&waiting, t0, |_, max| image(max))), [(10, 10), (40, 40)]);
        let soon = t0 + CAPTURE_INTERVAL - Duration::from_millis(1);
        assert_eq!(sizes(pictures.serve(&waiting, soon, |_, _| panic!("too soon"))), [(10, 10), (40, 40)]);
        let failed = pictures.serve(&waiting, t0 + CAPTURE_INTERVAL, |_, _| None);
        assert_eq!(failed, [None, None]);
    }

    #[test]
    fn sizes_keep_the_aspect_ratio() {
        assert_eq!(size_to_fit((1920, 1080), (320, 320)), (320, 180));
        assert_eq!(size_to_fit((1080, 1920), (320, 320)), (180, 320));
        assert_eq!(size_to_fit((100, 50), (320, 320)), (100, 50));
        assert_eq!(size_to_fit((5000, 2), (100, 100)), (100, 1));
        assert_eq!(size_to_fit((3, 3), (1, 1)), (1, 1));
        assert_eq!(size_to_fit((u32::MAX, u32::MAX), (u32::MAX, 1)), (1, 1));
    }

    #[test]
    fn shrinking_averages_the_cropped_part() {
        // Two rows of five; the crop leaves out the 200s.
        let src: Vec<u8> = [[200, 0, 100, 10, 30], [200, 20, 40, 50, 110]].concat().iter().flat_map(|g| [*g; 4]).collect();
        assert_eq!(shrink(&src, 5, (1, 0), (4, 2), (2, 1)), [40, 40, 40, 40, 50, 50, 50, 50]);
        // Three pixels onto two: the middle one counts for both.
        let src: Vec<u8> = [0, 100, 200].iter().flat_map(|g| [*g; 4]).collect();
        assert_eq!(shrink(&src, 3, (0, 0), (3, 1), (2, 1)), [50, 50, 50, 50, 150, 150, 150, 150]);
    }

    /// Runs `isle probe window_peek` on a test window. Build the bins first.
    /// `cargo test -p isle-win peek_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "needs isle.exe"]
    fn peek_probe() {
        let window = TestWindow::new(WS_OVERLAPPEDWINDOW);
        let isle = std::env::current_exe().unwrap().parent().unwrap().with_file_name("isle.exe");
        let command = format!(r#"{{"PeekWindow":{{"window":{},"max_width":320,"max_height":200}}}}"#, window.hwnd);
        let out = std::process::Command::new(isle).args(["probe", "window_peek", "3", &command]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        println!("{text}{}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains("Some(Image("));
    }
}

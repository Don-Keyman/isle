//! Clipboard changes with a small preview, skipping content marked private. Emits SysEvent::Clipboard; executes ClipboardRestore and
//! answers it with SysEvent::ClipboardRestored.
//!
//! The clipboard can hold a password at any moment: nothing here may log its content.

use crate::provider::{Provider, Sink};
use crate::util::worker::{Worker, WorkerSink};
use isle_core::image::{Image, SharedImage};
use isle_core::sys::{ClipContent, ClipItem, Command, SysEvent};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{GlobalFree, E_FAIL, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDIBits, GetObjectW, SelectObject, SetStretchBltMode,
    StretchBlt, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HALFTONE, HBITMAP, SRCCOPY,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_BITMAP, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, HWND_MESSAGE, MSG, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE,
};

const PREVIEW_CHARS: usize = 500;
const KEEP: usize = 20;
const MAX_TEXT_BYTES: usize = 1 << 20;
const THUMB_PX: u32 = 96;
/// A picture larger than this (64 megapixels, a quarter of a gigabyte) is reported without a preview:
/// reading it would hold the clipboard for long and could ask for more memory than there is.
const MAX_PIXELS: u64 = 64 << 20;
/// Of a longer list of files, only this many are reported, and it cannot be put back.
const MAX_FILES: usize = 1000;
/// Identical content this soon after a report is the same copy written or rendered again.
const SAME_COPY: Duration = Duration::from_secs(1);
/// Posted to our window with a `ClipItem::seq` in wparam.
const WM_RESTORE: u32 = WM_APP;

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn("clipboard", sink, move |sink| match setup() {
        Ok((formats, hwnd)) => {
            let _ = tx.send(Ok(hwnd.0 as isize));
            run(hwnd, &formats, &sink);
        }
        Err(e) => {
            let _ = tx.send(Err(e));
        }
    })?;
    let hwnd = rx.recv().unwrap_or_else(|_| Err(Error::from_thread()))?;
    Ok(Box::new(Clipboard { hwnd, worker }))
}

struct Clipboard {
    hwnd: isize,
    worker: Worker,
}

impl Clipboard {
    fn post(&self, msg: u32, wparam: usize) {
        if let Err(e) = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), msg, WPARAM(wparam), LPARAM(0)) } {
            log::warn!("clipboard: cannot reach the watcher: {e}");
        }
    }
}

impl Provider for Clipboard {
    fn command(&mut self, cmd: &Command) {
        if let Command::ClipboardRestore(seq) = cmd {
            self.post(WM_RESTORE, *seq as usize);
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.worker.signal();
        if self.worker.alive() {
            self.post(WM_CLOSE, 0);
        }
    }
}

fn setup() -> Result<(PrivacyFormats, HWND)> {
    let formats = unsafe {
        PrivacyFormats::new(
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
        )?
    };
    Ok((formats, create_window()?))
}

fn create_window() -> Result<HWND> {
    unsafe {
        // The messages we care about are posted, so the loop sees them and a stock window class will do.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Isle clipboard"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )?;
        if let Err(e) = AddClipboardFormatListener(hwnd) {
            let _ = DestroyWindow(hwnd);
            return Err(e);
        }
        Ok(hwnd)
    }
}

fn run(hwnd: HWND, formats: &PrivacyFormats, sink: &WorkerSink) {
    let mut store = Store::default();
    let mut last = unsafe { GetClipboardSequenceNumber() };
    if let Some(open) = Open::new(hwnd, sink) {
        // A different number means something was copied since; its update is waiting in the queue.
        if unsafe { GetClipboardSequenceNumber() } == last {
            store.last = read(formats).as_ref().and_then(fingerprint).map(|print| (print, Instant::now()));
            last = unsafe { GetClipboardSequenceNumber() };
        }
        drop(open);
    }
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 && !sink.stopped() {
        match msg.message {
            // While we own the clipboard, what is on it is our own restore.
            WM_CLIPBOARDUPDATE if unsafe { GetClipboardOwner() } != Ok(hwnd) => {
                // One copy can post several updates; the sequence number tells them apart from new copies.
                if unsafe { GetClipboardSequenceNumber() } == last {
                    continue;
                }
                let Some(open) = Open::new(hwnd, sink) else { continue };
                let raw = read(formats);
                // Rendering delayed formats can advance the number, so take it after reading.
                last = unsafe { GetClipboardSequenceNumber() };
                drop(open);
                if let Some(item) = raw.and_then(|raw| store.remember(last, raw, Instant::now())) {
                    sink.send(SysEvent::Clipboard(item));
                }
            }
            WM_RESTORE => {
                let seq = msg.wParam.0 as u32;
                let ok = store.restore(seq, |entry| put(hwnd, entry, sink));
                sink.send(SysEvent::ClipboardRestored { seq, ok });
            }
            WM_CLOSE => break,
            _ => {
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }
    unsafe {
        let _ = RemoveClipboardFormatListener(hwnd);
        let _ = DestroyWindow(hwnd);
    }
}

/// The open clipboard; closed on drop.
struct Open;

impl Open {
    /// Waits up to about a second for another app to let go, unless the provider is being stopped.
    fn new(hwnd: HWND, sink: &WorkerSink) -> Option<Open> {
        for wait in [5, 10, 20, 40, 80, 160, 320, 320, 0] {
            if sink.stopped() {
                return None;
            }
            if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(wait));
        }
        log::debug!("clipboard: another app is holding it open");
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct PrivacyFormats {
    exclude: u32,
    history: u32,
}

impl PrivacyFormats {
    /// Registration gives 0 on failure. Without both markers private content could not be recognized.
    fn new(exclude: u32, history: u32) -> Result<PrivacyFormats> {
        if exclude == 0 || history == 0 {
            return Err(Error::new(E_FAIL, "cannot register the clipboard privacy formats"));
        }
        Ok(PrivacyFormats { exclude, history })
    }
}

/// `history` is the value of `CanIncludeInClipboardHistory` (a DWORD) when that format is present.
/// A value that cannot be read counts as 0.
fn is_private(excluded: bool, history: Option<&[u8]>) -> bool {
    excluded || history.is_some_and(|v| v.iter().take(4).all(|&b| b == 0))
}

enum Raw {
    Text(Vec<u16>),
    Files(Vec<String>),
    /// `pixels` is a hash of the full-size image.
    Image { thumb: SharedImage, width: u32, height: u32, pixels: u64 },
    Other,
}

/// Identifies content without keeping it. None for `Other`, whose content is unknown.
fn fingerprint(raw: &Raw) -> Option<u64> {
    let mut h = DefaultHasher::new();
    match raw {
        Raw::Text(units) => (0, units).hash(&mut h),
        Raw::Files(files) => (1, files).hash(&mut h),
        Raw::Image { width, height, pixels, .. } => (2, width, height, pixels).hash(&mut h),
        Raw::Other => return None,
    }
    Some(h.finish())
}

fn has(format: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// What is on the (open) clipboard; None if it is private or was only cleared.
fn read(formats: &PrivacyFormats) -> Option<Raw> {
    let history = has(formats.history).then(|| bytes(formats.history).unwrap_or_default());
    if is_private(has(formats.exclude), history.as_deref()) {
        return None;
    }
    if unsafe { CountClipboardFormats() } == 0 {
        return None;
    }
    if has(CF_HDROP.0 as u32) {
        if let Ok(h) = unsafe { GetClipboardData(CF_HDROP.0 as u32) } {
            let files = dropped_files(HDROP(h.0), MAX_FILES + 1);
            if !files.is_empty() {
                return Some(Raw::Files(files));
            }
        }
    }
    if has(CF_UNICODETEXT.0 as u32) {
        let text = bytes(CF_UNICODETEXT.0 as u32).map(|b| text_units(&b)).unwrap_or_default();
        if !text.is_empty() {
            return Some(Raw::Text(text));
        }
    }
    if has(CF_BITMAP.0 as u32) {
        let bitmap = unsafe { GetClipboardData(CF_BITMAP.0 as u32) };
        if let Some(image) = bitmap.ok().and_then(|h| image(HBITMAP(h.0))) {
            return Some(image);
        }
    }
    Some(Raw::Other)
}

/// Copies out a clipboard format that is held in global memory.
fn bytes(format: u32) -> Option<Vec<u8>> {
    unsafe {
        let mem = HGLOBAL(GetClipboardData(format).ok()?.0);
        let ptr = GlobalLock(mem) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(ptr, GlobalSize(mem)).to_vec();
        let _ = GlobalUnlock(mem);
        Some(copy)
    }
}

/// UTF-16 up to the first NUL; the block is usually larger than its text.
fn text_units(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&u| u != 0).collect()
}

/// The first `limit` of them.
pub(crate) fn dropped_files(drop: HDROP, limit: usize) -> Vec<String> {
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        (0..count)
            .take(limit)
            .map(|i| {
                let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let len = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                String::from_utf16_lossy(&buf[..len.min(buf.len())])
            })
            .filter(|path| !path.is_empty())
            .collect()
    }
}

/// Long side at most `THUMB_PX`, never enlarged, never zero.
fn thumb_size(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= THUMB_PX {
        return (width, height);
    }
    let scale = |v: u32| ((v as u64 * THUMB_PX as u64 / long as u64) as u32).max(1);
    (scale(width), scale(height))
}

/// 32-bit top-down pixels.
fn dib_info(width: u32, height: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A small opaque copy of a bitmap, with its real size and a hash of all its pixels.
fn image(bitmap: HBITMAP) -> Option<Raw> {
    unsafe {
        let mut info = BITMAP::default();
        let size = size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap.into(), size, Some(&mut info as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth.unsigned_abs(), info.bmHeight.unsigned_abs());
        if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
            return None;
        }
        let (tw, th) = thumb_size(width, height);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let small = CreateDIBSection(None, &dib_info(tw, th), DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let (from, to) = (CreateCompatibleDC(None), CreateCompatibleDC(None));
        // Before the bitmap is selected into a DC, which GetDIBits does not allow.
        let mut all = vec![0u8; width as usize * height as usize * 4];
        let buf = Some(all.as_mut_ptr() as *mut c_void);
        let lines = GetDIBits(from, bitmap, 0, height, buf, &mut dib_info(width, height), DIB_RGB_COLORS);
        let mut hasher = DefaultHasher::new();
        all.hash(&mut hasher);
        let old_from = SelectObject(from, bitmap.into());
        let old_to = SelectObject(to, small.into());
        SetStretchBltMode(to, HALFTONE);
        let ok = lines != 0
            && !old_from.is_invalid()
            && !old_to.is_invalid()
            && StretchBlt(to, 0, 0, tw as i32, th as i32, Some(from), 0, 0, width as i32, height as i32, SRCCOPY).as_bool();
        let _ = GdiFlush();
        let mut rgba = Vec::new();
        if ok {
            // GDI does not maintain alpha, so the copy is treated as opaque.
            let bgra = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
            rgba.extend(bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]));
        }
        SelectObject(from, old_from);
        SelectObject(to, old_to);
        let _ = DeleteDC(from);
        let _ = DeleteDC(to);
        let _ = DeleteObject(small.into());
        Some(Raw::Image { thumb: Arc::new(Image::new(tw, th, rgba)?), width, height, pixels: hasher.finish() })
    }
}

#[derive(Debug, PartialEq)]
enum Entry {
    Text(String),
    Files(Vec<String>),
}

/// The newest entries that can be put back, by sequence number.
#[derive(Default)]
struct Store {
    entries: VecDeque<(u32, Entry)>,
    /// Fingerprint and time of the last report, or of what was there at start.
    last: Option<(u64, Instant)>,
}

impl Store {
    /// Turns raw content into what the core is told, keeping what a later restore needs.
    /// None if it was just reported: apps may write or render one copy several times.
    fn remember(&mut self, seq: u32, raw: Raw, now: Instant) -> Option<ClipItem> {
        let print = fingerprint(&raw);
        let same = self.last.filter(|(last, _)| Some(*last) == print);
        if same.is_some_and(|(_, at)| now.duration_since(at) < SAME_COPY) {
            return None;
        }
        self.last = print.map(|print| (print, now));
        let content = match raw {
            Raw::Text(units) => {
                let text = String::from_utf16_lossy(&units);
                let preview = text.chars().take(PREVIEW_CHARS).collect();
                let chars = text.chars().count();
                if text.len() <= MAX_TEXT_BYTES {
                    self.push(seq, Entry::Text(text), same.is_some());
                }
                ClipContent::Text { preview, chars }
            }
            Raw::Files(mut files) => {
                if files.len() <= MAX_FILES {
                    self.push(seq, Entry::Files(files.clone()), same.is_some());
                }
                files.truncate(MAX_FILES);
                ClipContent::Files(files)
            }
            Raw::Image { thumb, width, height, .. } => ClipContent::Image { thumb, width, height },
            Raw::Other => ClipContent::Other,
        };
        Some(ClipItem { seq, content, restorable: self.get(seq).is_some() })
    }

    /// `repeat`: the last report was the same content, so its entry is replaced.
    fn push(&mut self, seq: u32, entry: Entry, repeat: bool) {
        if repeat && self.entries.back().is_some_and(|(_, e)| *e == entry) {
            self.entries.pop_back();
        }
        self.entries.push_back((seq, entry));
        if self.entries.len() > KEEP {
            self.entries.pop_front();
        }
    }

    fn get(&self, seq: u32) -> Option<&Entry> {
        self.entries.iter().find(|(s, _)| *s == seq).map(|(_, e)| e)
    }

    /// Puts an entry back with `put`. True if that worked.
    fn restore(&self, seq: u32, put: impl FnOnce(&Entry) -> Result<()>) -> bool {
        match self.get(seq) {
            Some(entry) => put(entry).inspect_err(|e| log::warn!("clipboard: restore failed: {e}")).is_ok(),
            None => {
                log::info!("clipboard: entry {seq} is no longer kept");
                false
            }
        }
    }
}

impl Entry {
    /// The clipboard format and its bytes.
    fn encode(&self) -> (u32, Vec<u8>) {
        let units = |s: &str| s.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        match self {
            Entry::Text(text) => (CF_UNICODETEXT.0 as u32, units(text)),
            Entry::Files(files) => {
                // DROPFILES: offset of the list, drop point (x, y), fNC, fWide; then the paths and a final NUL.
                let mut out: Vec<u8> = [20u32, 0, 0, 0, 1].into_iter().flat_map(u32::to_le_bytes).collect();
                out.extend(files.iter().flat_map(|f| units(f)));
                out.extend([0, 0]);
                (CF_HDROP.0 as u32, out)
            }
        }
    }
}

fn global(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            let e = Error::from_thread();
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(mem)
    }
}

fn put(hwnd: HWND, entry: &Entry, sink: &WorkerSink) -> Result<()> {
    let (format, bytes) = entry.encode();
    // Everything that can fail comes before emptying, so a failure leaves the clipboard as it was.
    let mem = global(&bytes)?;
    let result = match Open::new(hwnd, sink) {
        Some(_open) => unsafe { EmptyClipboard().and_then(|()| SetClipboardData(format, Some(HANDLE(mem.0)))) }.map(|_| ()),
        None => Err(Error::from_thread()),
    };
    if result.is_err() {
        // On success the system owns the memory.
        let _ = unsafe { GlobalFree(Some(mem)) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::CreateBitmap;

    fn text(s: &str) -> Raw {
        Raw::Text(s.encode_utf16().collect())
    }

    #[test]
    fn preview_is_cut_on_character_boundaries() {
        let long = "\u{1F600}é".repeat(400);
        let item = Store::default().remember(1, text(&long), Instant::now());
        let Some(ClipItem { content: ClipContent::Text { preview, chars }, .. }) = item else { panic!() };
        assert_eq!(chars, 800);
        assert_eq!(preview, "\u{1F600}é".repeat(250));
    }

    #[test]
    fn store_keeps_the_last_twenty() {
        let mut store = Store::default();
        for seq in 1..=25 {
            store.remember(seq, text(&format!("t{seq}")), Instant::now());
        }
        assert_eq!(store.get(5), None);
        assert_eq!(store.get(6), Some(&Entry::Text("t6".into())));
        assert_eq!(store.get(25), Some(&Entry::Text("t25".into())));
    }

    #[test]
    fn oversized_text_is_reported_but_not_kept() {
        let mut store = Store::default();
        let kept = store.remember(1, text(&"a".repeat(MAX_TEXT_BYTES)), Instant::now());
        assert!(kept.is_some_and(|item| item.restorable));
        let cut = store.remember(2, text(&"a".repeat(MAX_TEXT_BYTES + 1)), Instant::now());
        assert!(store.get(1).is_some());
        assert!(store.get(2).is_none());
        assert!(matches!(cut, Some(ClipItem { content: ClipContent::Text { chars, .. }, restorable: false, .. }) if chars == MAX_TEXT_BYTES + 1));
        // The limit is in bytes: this is far fewer characters.
        let kanji = store.remember(3, text(&"日".repeat(MAX_TEXT_BYTES / 2)), Instant::now());
        assert!(kanji.is_some_and(|item| !item.restorable));
    }

    /// `put` is stood in for: the real one would replace what the user has on the clipboard.
    #[test]
    fn a_restore_tells_whether_the_entry_was_put_back() {
        let mut store = Store::default();
        store.remember(7, text("a"), Instant::now());
        store.remember(8, picture(10, 7), Instant::now());
        let put = |entry: &Entry| {
            assert_eq!(*entry, Entry::Text("a".into()));
            Ok(())
        };
        assert!(store.restore(7, put));
        let busy = |_: &Entry| Err(Error::new(E_FAIL, "the clipboard is held"));
        assert!(!store.restore(7, busy));
        for not_kept in [8, 99] {
            let never = |_: &Entry| panic!("nothing to put back");
            assert!(!store.restore(not_kept, never));
        }
    }

    fn files(paths: &[&str]) -> Raw {
        Raw::Files(paths.iter().map(|p| p.to_string()).collect())
    }

    fn picture(width: u32, pixels: u64) -> Raw {
        let thumb = Arc::new(Image::new(1, 1, vec![0; 4]).unwrap());
        Raw::Image { thumb, width, height: 10, pixels }
    }

    #[test]
    fn identical_content_is_ignored_only_within_a_second() {
        let start = Instant::now();
        for (make, stored) in [((|| text("a")) as fn() -> Raw, 1), (|| files(&["a", "b"]), 1), (|| picture(10, 7), 0)] {
            let mut store = Store::default();
            assert!(store.remember(1, make(), start).is_some());
            // An ignored update does not extend the second.
            assert!(store.remember(2, make(), start + SAME_COPY / 2).is_none());
            assert!(store.remember(3, make(), start + SAME_COPY - Duration::from_millis(1)).is_none());
            assert!(store.get(3).is_none());
            assert!(store.remember(4, make(), start + SAME_COPY).is_some());
            assert_eq!(store.entries.len(), stored);
            assert!(store.get(1).is_none());
            assert_eq!(store.get(4).is_some(), stored == 1);
        }
    }

    #[test]
    fn different_content_is_always_reported() {
        let now = Instant::now();
        let mut store = Store::default();
        // Each differs from the one before it, including the same text as a different kind.
        let different =
            [text("a"), files(&["a"]), text("a"), text("ab"), files(&["a", "b"]), files(&["ab"]), picture(10, 7), picture(11, 7), picture(11, 8)];
        for (seq, raw) in different.into_iter().enumerate() {
            assert!(store.remember(seq as u32, raw, now).is_some(), "entry {seq}");
        }
        // The two copies of "a" had another one between them, so both can be restored.
        assert!(store.get(0).is_some() && store.get(2).is_some());
        // Unknown content cannot be compared, so it is always reported.
        assert!(store.remember(20, Raw::Other, now).is_some());
        assert!(store.remember(21, Raw::Other, now).is_some());
    }

    #[test]
    fn content_present_at_start_counts_only_when_copied_later() {
        let start = Instant::now();
        let mut store = Store { last: fingerprint(&text("old")).map(|print| (print, start)), ..Default::default() };
        assert!(store.remember(1, text("old"), start + SAME_COPY / 2).is_none());
        assert!(store.get(1).is_none());
        assert!(store.remember(2, text("old"), start + SAME_COPY).is_some());
        assert!(store.get(2).is_some());
    }

    #[test]
    fn image_hash_covers_every_pixel() {
        let print = |pixels: &[u8]| unsafe {
            let bitmap = CreateBitmap(1000, 1000, 1, 32, Some(pixels.as_ptr() as *const c_void));
            let print = image(bitmap).as_ref().and_then(fingerprint);
            let _ = DeleteObject(bitmap.into());
            print.unwrap()
        };
        let mut pixels = vec![0u8; 1000 * 1000 * 4];
        let before = print(&pixels);
        assert_eq!(before, print(&pixels));
        pixels[2_000_000] = 1; // far too faint to show in the thumbnail
        assert_ne!(before, print(&pixels));
    }

    #[test]
    fn privacy_formats_must_both_register() {
        assert!(PrivacyFormats::new(0, 5).is_err());
        assert!(PrivacyFormats::new(5, 0).is_err());
        assert!(PrivacyFormats::new(5, 6).is_ok());
    }

    #[test]
    fn privacy_markers() {
        assert!(!is_private(false, None));
        assert!(is_private(true, None));
        assert!(is_private(true, Some(&[1, 0, 0, 0])));
        assert!(is_private(false, Some(&[0, 0, 0, 0])));
        assert!(!is_private(false, Some(&[1, 0, 0, 0])));
        assert!(is_private(false, Some(&[]))); // present but unreadable
    }

    #[test]
    fn text_stops_at_nul_and_tolerates_odd_sizes() {
        assert_eq!(text_units(&[b'a', 0, b'b', 0, 0, 0, b'c', 0]), vec![b'a' as u16, b'b' as u16]);
        assert_eq!(text_units(&[b'a', 0, b'b']), vec![b'a' as u16]);
    }

    #[test]
    fn a_very_long_file_list_is_cut_and_not_kept_for_putting_back() {
        let files = |count: usize| Raw::Files((0..count).map(|i| format!(r"C:\{i}")).collect());
        let mut store = Store::default();
        let reported = |item| match item {
            Some(ClipItem { content: ClipContent::Files(files), restorable, .. }) => (files.len(), restorable),
            _ => (0, false),
        };
        assert_eq!(reported(store.remember(1, files(MAX_FILES), Instant::now())), (MAX_FILES, true));
        assert!(store.get(1).is_some());
        assert_eq!(reported(store.remember(2, files(MAX_FILES + 1), Instant::now())), (MAX_FILES, false));
        assert!(store.get(2).is_none(), "putting back a part of it would look like all of it");
    }

    #[test]
    fn file_list_reads_back_through_the_shell() {
        let files = vec![r"C:\a b\one.txt".to_string(), r"D:\日本語\😀.png".to_string()];
        let (format, bytes) = Entry::Files(files.clone()).encode();
        assert_eq!(format, CF_HDROP.0 as u32);
        let mem = global(&bytes).unwrap();
        assert_eq!(dropped_files(HDROP(mem.0), 9), files);
        assert_eq!(dropped_files(HDROP(mem.0), 1), files[..1]);
        let _ = unsafe { GlobalFree(Some(mem)) };
    }

    #[test]
    fn image_scales_down_and_swaps_channels() {
        let blue_green_red = [10u8, 20, 200, 0].repeat(400 * 100);
        let bitmap = unsafe { CreateBitmap(400, 100, 1, 32, Some(blue_green_red.as_ptr() as *const c_void)) };
        let Some(Raw::Image { thumb, width, height, .. }) = image(bitmap) else { panic!() };
        let _ = unsafe { DeleteObject(bitmap.into()) };
        assert_eq!((width, height, thumb.width, thumb.height), (400, 100, 96, 24));
        assert!(thumb.rgba.chunks_exact(4).all(|p| p == [200, 20, 10, 255]));
        assert_eq!(thumb_size(50, 20), (50, 20));
        assert_eq!(thumb_size(10_000, 3), (96, 1));
    }
}

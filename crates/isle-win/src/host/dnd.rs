//! Drag and drop of files between the island and other apps, through OLE.
//!
//! The island only remembers paths. So "move" is never offered and never accepted: a source
//! deletes its files after a move, and a target takes them away.

use super::lock;
use crate::provider::Sink;
use crate::providers::clipboard::dropped_files;
use crate::util::strings::wide;
use isle_core::geom::Vec2;
use isle_core::sys::{DragEvent, DragKind, SysEvent};
use std::path::Path;
use std::sync::Mutex;
use windows::core::{implement, Error, Ref, Result, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, POINT, POINTL};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLongPathNameW};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

/// Turns a point on the screen into the coordinates that events use.
pub type ToLocal = fn(POINT) -> Vec2;

/// OLE on the island's thread, with the island window registered as a drop target. Lives and
/// is dropped on that thread, before the window goes away.
pub(super) struct DragDrop {
    hwnd: HWND,
}

impl DragDrop {
    pub fn start(hwnd: HWND, sink: Sink, to_local: ToLocal) -> Result<DragDrop> {
        let target: IDropTarget = DropTarget { sink, to_local, drag: Mutex::default() }.into();
        unsafe {
            OleInitialize(None)?;
            if let Err(e) = RegisterDragDrop(hwnd, &target) {
                OleUninitialize();
                return Err(e);
            }
        }
        log::info!("drag and drop: the island window is registered");
        Ok(DragDrop { hwnd })
    }

    /// Drags these files out of the island and returns when the drag is over: true if something
    /// accepted them.
    // shortcut: this runs a message loop of its own, so the island stands still while a drag out
    // of it is in progress (and answers no pipe request); needs a window and thread of the
    // drag's own if that ever has to look alive.
    pub fn drag_out(&self, paths: &[String]) -> bool {
        // SHDoDragDrop, not DoDragDrop: it brings the usual drop source and a drag picture along.
        // A drag that is called off is no error, it has no effect.
        let dragged = data_object(paths).and_then(|(data, count)| {
            // The release may still be waiting in the message queue. With no button down OLE would
            // drop the files at once, wherever the pointer is.
            if !primary_button_down() {
                log::info!("no drag: the button is up again");
                return Ok(DROPEFFECT_NONE);
            }
            log::info!("dragging {count} of {} files out", paths.len());
            unsafe { SHDoDragDrop(Some(self.hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_LINK) }
        });
        match dragged {
            Ok(effect) => effect != DROPEFFECT_NONE,
            Err(e) => {
                log::warn!("cannot drag {} files out: {e}", paths.len());
                false
            }
        }
    }
}

impl Drop for DragDrop {
    fn drop(&mut self) {
        unsafe {
            match RevokeDragDrop(self.hwnd) {
                Ok(()) => log::info!("drag and drop: the island window is no longer registered"),
                Err(e) => log::warn!("drag and drop: cannot take back the registration: {e}"),
            }
            OleUninitialize();
        }
    }
}

/// Whether the button that clicks and drags is down at this moment, whatever messages say.
fn primary_button_down() -> bool {
    // GetAsyncKeyState knows the buttons by their place on the mouse, not by what they do.
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let button = if swapped { VK_RBUTTON } else { VK_LBUTTON };
    (unsafe { GetAsyncKeyState(button.0 as i32) }) < 0
}

/// The drag that is over the island now.
struct Drag {
    paths: Vec<String>,
    pos: Vec2,
}

#[implement(IDropTarget)]
struct DropTarget {
    sink: Sink,
    to_local: ToLocal,
    /// None also during a drag that was refused. OLE only ever calls on the island's thread; the
    /// lock is there because `#[implement]` wants a type that could be shared.
    drag: Mutex<Option<Drag>>,
}

impl DropTarget {
    fn local(&self, at: &POINTL) -> Vec2 {
        (self.to_local)(POINT { x: at.x, y: at.y })
    }

    fn send(&self, kind: DragKind, pos: Vec2, paths: Vec<String>) {
        self.sink.send(SysEvent::Drag(DragEvent { kind, pos, paths }));
    }
}

/// OLE passes in what the source allows and reads back what the island will do.
/// None of these calls is ever made with a null `effect`.
impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let answer = accepted(unsafe { *effect });
        let paths = if answer == DROPEFFECT_NONE { Vec::new() } else { data.as_ref().map(files).unwrap_or_default() };
        let drag = (!paths.is_empty()).then(|| Drag { paths, pos: self.local(at) });
        unsafe { *effect = if drag.is_some() { answer } else { DROPEFFECT_NONE } };
        if let Some(drag) = &drag {
            self.send(DragKind::Enter, drag.pos, drag.paths.clone());
        }
        *lock(&self.drag) = drag;
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let mut drag = lock(&self.drag);
        unsafe { *effect = if drag.is_some() { accepted(*effect) } else { DROPEFFECT_NONE } };
        if let Some(drag) = drag.as_mut() {
            let pos = self.local(at);
            // OLE calls this all the time, also when the pointer rests.
            if pos != drag.pos {
                drag.pos = pos;
                self.send(DragKind::Over, pos, drag.paths.clone());
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(drag) = lock(&self.drag).take() {
            self.send(DragKind::Leave, drag.pos, drag.paths);
        }
        Ok(())
    }

    fn Drop(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let drag = lock(&self.drag).take();
        unsafe { *effect = if drag.is_some() { accepted(*effect) } else { DROPEFFECT_NONE } };
        if let Some(drag) = drag {
            self.send(DragKind::Drop, self.local(at), drag.paths);
        }
        Ok(())
    }
}

/// What the island does with files whose source allows `allowed`. Never a move.
fn accepted(allowed: DROPEFFECT) -> DROPEFFECT {
    [DROPEFFECT_COPY, DROPEFFECT_LINK].into_iter().find(|&e| allowed.contains(e)).unwrap_or(DROPEFFECT_NONE)
}

/// The files a data object carries; empty if it carries something else.
fn files(data: &IDataObject) -> Vec<String> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0 as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else { return Vec::new() };
        let mut paths = Vec::new();
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            paths = dropped_files(HDROP(medium.u.hGlobal.0), usize::MAX);
        }
        ReleaseStgMedium(&mut medium);
        paths.retain(|path| Path::new(path).is_absolute());
        paths.into_iter().map(long_path).collect()
    }
}

/// The shell writes a path over 260 characters with short names (`C:\LONGNA~1\...`). This is the
/// path under its real names, or the same one if it cannot be looked up.
fn long_path(path: String) -> String {
    // Asking goes to the disk, so only for a path that can hold a short name.
    // And only a local disk: this is the island's thread, and a share that is away takes its time to say so.
    if !path.contains('~') || !on_local_drive(&path) {
        return path;
    }
    let short = wide(&path);
    let mut long = vec![0u16; 32_768]; // the longest path there is
    match unsafe { GetLongPathNameW(PCWSTR(short.as_ptr()), Some(&mut long)) } as usize {
        len if (1..long.len()).contains(&len) => String::from_utf16_lossy(&long[..len]),
        _ => path,
    }
}

/// Answered from what Windows knows about its drives, without a word to the drive.
fn on_local_drive(path: &str) -> bool {
    const DRIVE_REMOTE: u32 = 4; // (the windows crate has it under a feature of its own)
    let letter = path.chars().next().filter(|c| c.is_ascii_alphabetic() && path[1..].starts_with(':'));
    let root = letter.map(|letter| wide(&format!("{letter}:\\")));
    root.is_some_and(|root| unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_REMOTE)
}

/// A shell data object for those of the paths that still exist, and how many those are.
// shortcut: asks the disk on the island's thread, so a file on a share that is away holds the island
// up for the network's timeout; build the object on a thread of its own if anyone meets that.
fn data_object(paths: &[String]) -> Result<(IDataObject, usize)> {
    let items: Vec<Item> =
        paths.iter().filter(|path| Path::new(path).exists()).filter_map(|path| Item::parse(path).ok()).collect();
    if items.is_empty() {
        return Err(Error::new(ERROR_FILE_NOT_FOUND.to_hresult(), "none of them exists"));
    }
    let list: Vec<*const ITEMIDLIST> = items.iter().map(|item| item.0.cast_const()).collect();
    // Through an array of items, because they need not share a folder.
    let data = unsafe { SHCreateShellItemArrayFromIDLists(&list)?.BindToHandler(None, &BHID_DataObject) }?;
    Ok((data, list.len()))
}

/// A file as the shell names it.
struct Item(*mut ITEMIDLIST);

impl Item {
    fn parse(path: &str) -> Result<Item> {
        let (path, mut item) = (wide(path), std::ptr::null_mut());
        unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None) }?;
        Ok(Item(item))
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0)) };
    }
}

/// None of these starts a drag or shows a window: the target's methods are called directly.
#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::geom::vec2;
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;
    use windows::core::w;
    use windows::Win32::Foundation::DRAGDROP_E_NOTREGISTERED;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED, STGMEDIUM};
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE, GMEM_ZEROINIT};
    use windows::Win32::System::Ole::{CF_UNICODETEXT, DROPEFFECT_MOVE};
    use windows::Win32::UI::Shell::SHCreateDataObject;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP};

    const ALL: DROPEFFECT = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);

    struct Ole;
    impl Ole {
        fn new() -> Ole {
            unsafe { OleInitialize(None) }.unwrap();
            Ole
        }
    }
    impl Drop for Ole {
        fn drop(&mut self) {
            unsafe { OleUninitialize() };
        }
    }

    /// A folder of this test's own, removed again: under `ISLE_TEST_DIR` or else the temp folder.
    struct Files(PathBuf);
    impl Files {
        fn new(name: &str) -> Files {
            let root = std::env::var_os("ISLE_TEST_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
            let dir = root.join(format!("isle-dnd-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Files(dir)
        }
        fn add(&self, name: &str) -> String {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "test").unwrap();
            path.to_str().unwrap().into()
        }
        /// One plain, one that is not ASCII, one whose path is longer than 260 characters.
        fn three(&self) -> Vec<String> {
            let long = format!(r"{}\{}\long.txt", "d".repeat(120), "e".repeat(120));
            let paths = vec![self.add("one.txt"), self.add("Übung 日本 😀.txt"), self.add(&long)];
            assert!(paths[2].len() > 260);
            paths
        }
    }
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn target() -> (IDropTarget, Receiver<SysEvent>) {
        let (sink, events) = Sink::channel();
        // As for a monitor to the left of and below the primary one.
        let to_local: ToLocal = |at| vec2((at.x + 1920) as f32, (at.y - 100) as f32);
        (DropTarget { sink, to_local, drag: Mutex::default() }.into(), events)
    }

    const KEYS: MODIFIERKEYS_FLAGS = MODIFIERKEYS_FLAGS(1);

    fn enter(target: &IDropTarget, data: &IDataObject, x: i32, mut effect: DROPEFFECT) -> DROPEFFECT {
        unsafe { target.DragEnter(data, KEYS, POINTL { x, y: 110 }, &mut effect) }.unwrap();
        effect
    }

    fn over(target: &IDropTarget, x: i32, mut effect: DROPEFFECT) -> DROPEFFECT {
        unsafe { target.DragOver(KEYS, POINTL { x, y: 110 }, &mut effect) }.unwrap();
        effect
    }

    fn drop_at(target: &IDropTarget, data: &IDataObject, x: i32, mut effect: DROPEFFECT) -> DROPEFFECT {
        unsafe { target.Drop(data, KEYS, POINTL { x, y: 110 }, &mut effect) }.unwrap();
        effect
    }

    fn drags(events: &Receiver<SysEvent>) -> Vec<DragEvent> {
        let drag = |event| match event {
            SysEvent::Drag(drag) => drag,
            other => panic!("not a drag: {other:?}"),
        };
        events.try_iter().map(drag).collect()
    }

    #[test]
    fn files_are_taken_in_and_resting_is_not_an_event() {
        let _ole = Ole::new();
        let dir = Files::new("in");
        let three = dir.three();
        for paths in [&three[..1], &three[..]] {
            let (data, _) = data_object(paths).unwrap();
            let (target, events) = target();
            let event = |kind, x| DragEvent { kind, pos: vec2(x, 10.0), paths: paths.to_vec() };

            assert_eq!(enter(&target, &data, -1900, ALL), DROPEFFECT_COPY);
            for x in [-1900, -1900, -1899, -1899, -1900] {
                assert_eq!(over(&target, x, ALL), DROPEFFECT_COPY);
            }
            assert_eq!(drop_at(&target, &data, -1890, ALL), DROPEFFECT_COPY);
            let expected = [
                event(DragKind::Enter, 20.0),
                event(DragKind::Over, 21.0),
                event(DragKind::Over, 20.0),
                event(DragKind::Drop, 30.0),
            ];
            assert_eq!(drags(&events), expected);

            // The drag is over: nothing that comes late says anything.
            assert_eq!(over(&target, 0, ALL), DROPEFFECT_NONE);
            unsafe { target.DragLeave() }.unwrap();
            assert_eq!(drags(&events), []);

            assert_eq!(enter(&target, &data, -1900, DROPEFFECT_LINK | DROPEFFECT_MOVE), DROPEFFECT_LINK);
            assert_eq!(over(&target, -1880, DROPEFFECT_LINK | DROPEFFECT_MOVE), DROPEFFECT_LINK);
            unsafe { target.DragLeave() }.unwrap();
            let expected = [event(DragKind::Enter, 20.0), event(DragKind::Over, 40.0), event(DragKind::Leave, 40.0)];
            assert_eq!(drags(&events), expected);
        }
    }

    fn refused(data: &IDataObject, allowed: DROPEFFECT) {
        let (target, events) = target();
        for leave in [true, false] {
            assert_eq!(enter(&target, data, 0, allowed), DROPEFFECT_NONE);
            assert_eq!(over(&target, 5, allowed), DROPEFFECT_NONE);
            if leave {
                unsafe { target.DragLeave() }.unwrap();
            } else {
                assert_eq!(drop_at(&target, data, 5, allowed), DROPEFFECT_NONE);
            }
        }
        assert_eq!(drags(&events), []);
    }

    #[test]
    fn a_move_and_anything_that_is_not_a_file_are_refused() {
        let _ole = Ole::new();
        let dir = Files::new("refused");
        let (file, _) = data_object(&[dir.add("a.txt")]).unwrap();
        refused(&file, DROPEFFECT_MOVE);
        refused(&file, DROPEFFECT_NONE);

        // Something of the shell's that is not a file: "This PC".
        let this_pc = Item::parse("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").unwrap();
        let list = [this_pc.0.cast_const()];
        let virtual_item: IDataObject = unsafe { SHCreateDataObject(None, Some(&list), None) }.unwrap();
        refused(&virtual_item, ALL);

        let text: IDataObject = unsafe { SHCreateDataObject(None, None, None) }.unwrap();
        let format = FORMATETC {
            cfFormat: CF_UNICODETEXT.0 as u16,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        unsafe {
            let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, ..Default::default() };
            medium.u.hGlobal = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 16).unwrap();
            text.SetData(&format, &medium, true).unwrap();
            assert!(text.QueryGetData(&format).is_ok());
        }
        refused(&text, ALL);
    }

    #[test]
    fn what_is_dragged_out_is_exactly_the_files_that_exist() {
        let _ole = Ole::new();
        let dir = Files::new("out");
        let three = dir.three();
        let mut asked = three.clone();
        asked.insert(1, dir.0.join("gone.txt").to_str().unwrap().into());
        let (data, count) = data_object(&asked).unwrap();
        assert_eq!((files(&data), count), (three, 3));
        assert_eq!(long_path(r"C:\gone~1\a.txt".into()), r"C:\gone~1\a.txt");
        assert!(data_object(&asked[1..2]).is_err());
        assert!(data_object(&[]).is_err());
    }

    #[test]
    fn the_window_is_registered_until_drag_and_drop_ends() {
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }
        .unwrap();
        let revoke = || unsafe { RevokeDragDrop(hwnd) }.map_err(|e| e.code());
        let start = || DragDrop::start(hwnd, Sink::channel().0, |_| vec2(0.0, 0.0));
        let _ole = Ole::new();
        let running = start().unwrap();
        assert!(start().is_err(), "a window takes one target, so the first must be there");
        drop(running);
        assert_eq!(revoke(), Err(DRAGDROP_E_NOTREGISTERED));
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn a_drag_out_does_not_start_with_the_button_up() {
        if primary_button_down() {
            eprintln!("skipped: someone is holding the mouse button, and a real drag must not start");
            return;
        }
        let dir = Files::new("button");
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }
        .unwrap();
        let running = DragDrop::start(hwnd, Sink::channel().0, |_| vec2(0.0, 0.0)).unwrap();
        assert!(!running.drag_out(&[dir.add("a.txt")]));
        drop(running);
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn a_thread_that_ole_cannot_use_gets_an_error() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        assert!(DragDrop::start(HWND::default(), Sink::channel().0, |_| vec2(0.0, 0.0)).is_err());
        unsafe { CoUninitialize() };
    }
}

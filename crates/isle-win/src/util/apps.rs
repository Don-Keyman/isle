//! App identity: turn a process, window or executable into a name and an icon.
//!
//! Safe to call from any thread, whatever COM apartment it has or lacks. What belongs to an executable is cached; process ids and
//! window handles get reused by Windows, so callers that poll should keep those answers.

use super::strings::{from_wide, wide};
use isle_core::image::{Image, SharedImage};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{Result, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassLongPtrW, GetIconInfo, GetWindowThreadProcessId, SendMessageTimeoutW, GCLP_HICON, HICON, ICONINFO, ICON_BIG,
    ICON_SMALL2, SMTO_ABORTIFHUNG, WM_GETICON,
};

/// "The data necessary to complete this operation is not yet available." The windows crate has it only under Urlmon.
const E_PENDING: HRESULT = HRESULT(0x8000000A_u32 as i32);

static NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
static ICONS: LazyLock<Mutex<HashMap<(String, u32), SharedImage>>> = LazyLock::new(Default::default);

/// Full path of the executable behind a process id.
pub fn exe_for_pid(pid: u32) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    Some(from_wide(&buf))
}

/// Friendly name for an executable (its file description), falling back to the file name without `.exe`.
pub fn name_for_exe(path: &str) -> String {
    if let Some(name) = NAMES.lock().unwrap_or_else(PoisonError::into_inner).get(path) {
        return name.clone();
    }
    let name = file_description(path).unwrap_or_else(|| {
        let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
        file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_string()
    });
    NAMES.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_string(), name.clone());
    name
}

fn file_description(path: &str) -> Option<String> {
    let path = wide(path);
    let path = PCWSTR(path.as_ptr());
    let size = unsafe { GetFileVersionInfoSizeW(path, None) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(path, None, size, block.as_mut_ptr().cast()) }.ok()?;

    /// A value inside the version block, as UTF-16 units of `len * unit / 2`.
    fn query(block: &[u8], key: &str, unit: usize) -> Option<Vec<u16>> {
        let key = wide(key);
        let (mut value, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
        let found = unsafe { VerQueryValueW(block.as_ptr().cast(), PCWSTR(key.as_ptr()), &mut value, &mut len) };
        if !found.as_bool() || value.is_null() || len == 0 {
            return None;
        }
        // Not trusted: a malformed resource can claim a value that runs past the end of its block.
        let offset = (value as usize).checked_sub(block.as_ptr() as usize)?;
        let units = (len as usize * unit).min(block.len().checked_sub(offset)?) / 2;
        Some((0..units).map(|i| unsafe { value.cast::<u16>().add(i).read_unaligned() }).collect())
    }

    // The string table is keyed by (language, code page); the length of this value is in bytes, not characters.
    let languages = query(&block, "\\VarFileInfo\\Translation", 1).unwrap_or_default();
    let mut keys: Vec<[u16; 2]> = languages.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
    keys.push([0x0409, 0x04B0]); // English, Unicode: what files without a translation list tend to have
    keys.iter().find_map(|[lang, page]| {
        let text = query(&block, &format!("\\StringFileInfo\\{lang:04x}{page:04x}\\FileDescription"), 2)?;
        let text = from_wide(&text).trim().to_string();
        (!text.is_empty()).then_some(text)
    })
}

/// The executable's icon, about `size` pixels square.
pub fn icon_for_exe(path: &str, size: u32) -> Option<SharedImage> {
    let key = (path.to_string(), size);
    if let Some(icon) = ICONS.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        return Some(icon.clone());
    }
    let icon = Arc::new(shell_icon(path, size)?);
    ICONS.lock().unwrap_or_else(PoisonError::into_inner).insert(key, icon.clone());
    Some(icon)
}

fn shell_icon(path: &str, size: u32) -> Option<Image> {
    let path = wide(path);
    let side = i32::try_from(size).ok()?;
    unsafe {
        // Joins or creates the MTA. Fails on a thread that is an STA, where the shell works as it is.
        let entered = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let bitmap = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)
            .and_then(|item: IShellItemImageFactory| {
                wait_while_pending(|| item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY))
            });
        if let Err(e) = &bitmap {
            log::debug!("no icon: {e}");
        }
        let image = bitmap.ok().and_then(|bitmap| {
            let pixels = read_bitmap(bitmap);
            let _ = DeleteObject(bitmap.into());
            let (width, height, rgba) = pixels?;
            Image::from_straight(width, height, rgba) // icons, unlike thumbnails, come with straight alpha
        });
        if entered {
            CoUninitialize();
        }
        image
    }
}

/// Now and then `GetImage` answers E_PENDING although nothing asked it to work in the
/// background. The same call on the same object succeeds a moment later: seen after 15 to
/// 150 ms, so a second is generous.
fn wait_while_pending<T>(mut call: impl FnMut() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    loop {
        match call() {
            Err(e) if e.code() == E_PENDING && start.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// A window's own icon (falls back to its executable's), about `size` pixels square.
pub fn icon_for_window(hwnd: u64, size: u32) -> Option<SharedImage> {
    let hwnd = HWND(hwnd as *mut c_void);
    let ask = |kind: u32| {
        let mut icon = 0usize;
        unsafe { SendMessageTimeoutW(hwnd, WM_GETICON, WPARAM(kind as usize), LPARAM(0), SMTO_ABORTIFHUNG, 100, Some(&mut icon)) };
        icon
    };
    let own = Some(ask(ICON_BIG))
        .filter(|&icon| icon != 0)
        .or_else(|| Some(unsafe { GetClassLongPtrW(hwnd, GCLP_HICON) }).filter(|&icon| icon != 0))
        .unwrap_or_else(|| ask(ICON_SMALL2));
    let own = read_icon(HICON(own as *mut c_void));
    own.map(Arc::new).or_else(|| {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        icon_for_exe(&exe_for_pid(pid)?, size)
    })
}

fn read_icon(icon: HICON) -> Option<Image> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let (color, mask) = (read_bitmap(info.hbmColor), read_bitmap(info.hbmMask));
    unsafe {
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    let (width, height, mut rgba) = color?;
    // Icons from before alpha channels: white in the mask means transparent.
    if rgba.chunks_exact(4).all(|px| px[3] == 0) {
        let (_, _, mask) = mask?;
        for (px, m) in rgba.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
            px[3] = 255 - m[0];
        }
    }
    Image::from_straight(width, height, rgba)
}

/// Any bitmap as top-down RGBA, alpha untouched.
fn read_bitmap(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut size = BITMAP::default();
    unsafe { GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut size).cast())) };
    let (width, height) = (size.bmWidth, size.bmHeight);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative: top row first
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let rows = unsafe {
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        rows
    };
    pixels.chunks_exact_mut(4).for_each(|px| px.swap(0, 2)); // BGRA to RGBA
    (rows == height).then_some((width as u32, height as u32, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on a real machine: `cargo test -p isle-win --lib apps -- --nocapture`.
    /// With ISLE_ICON_OUT set to a folder, also saves the icon there to look at.
    #[test]
    fn identifies_explorer() {
        let path = r"C:\Windows\explorer.exe";
        let icon = icon_for_exe(path, 48).expect("explorer has an icon");
        println!("{path}: name {:?}, icon {icon:?}", name_for_exe(path));
        assert_ne!(name_for_exe(path), "explorer", "should come from the file description");
        assert!(icon.rgba.chunks_exact(4).any(|px| px[3] == 255), "not blank");
        assert!(icon.rgba.chunks_exact(4).all(|px| px[..3].iter().all(|c| *c <= px[3])), "premultiplied");
        assert!(Arc::ptr_eq(&icon, &icon_for_exe(path, 48).unwrap()), "cached");
        if let Some(dir) = std::env::var_os("ISLE_ICON_OUT") {
            icon.save_png(&std::path::Path::new(&dir).join("explorer.png")).unwrap();
        }

        let own = exe_for_pid(std::process::id()).expect("own path");
        assert_eq!(own.to_lowercase(), std::env::current_exe().unwrap().to_string_lossy().to_lowercase());
        assert_eq!(name_for_exe(r"C:\nowhere\Some Tool.exe"), "Some Tool");
        assert!(icon_for_exe(r"C:\nowhere\Some Tool.exe", 48).is_none());
        assert!(exe_for_pid(0).is_none());
        assert!(icon_for_window(0, 48).is_none());
    }

    #[test]
    fn only_a_pending_answer_is_asked_again() {
        use windows::Win32::Foundation::E_FAIL;
        /// Answers with `code` for the first `times` calls, then succeeds. Gives the calls made too.
        fn ask(code: HRESULT, times: u32) -> (Option<u32>, u32) {
            let mut calls = 0;
            let result = wait_while_pending(|| {
                calls += 1;
                if calls <= times { Err(code.into()) } else { Ok(7) }
            });
            (result.ok(), calls)
        }
        assert_eq!(ask(E_PENDING, 0), (Some(7), 1));
        assert_eq!(ask(E_PENDING, 3), (Some(7), 4));
        assert_eq!(ask(E_FAIL, 3), (None, 1));
        let start = Instant::now();
        assert_eq!(ask(E_PENDING, u32::MAX).0, None, "gives up");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn works_in_every_com_apartment() {
        use windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED};
        let shell = unsafe { windows::Win32::UI::WindowsAndMessaging::GetShellWindow() }.0 as u64;
        let modes: [(&str, Option<COINIT>, u32); 3] =
            [("none", None, 40), ("MTA", Some(COINIT_MULTITHREADED), 41), ("STA", Some(COINIT_APARTMENTTHREADED), 42)];
        for (label, mode, size) in modes {
            // One thread at a time, and a size of its own so the cache cannot answer.
            std::thread::spawn(move || {
                let path = r"C:\Windows\explorer.exe";
                if let Some(mode) = mode {
                    unsafe { CoInitializeEx(None, mode) }.ok().expect("COM");
                }
                for round in 0..2 {
                    let icon = icon_for_exe(path, size + round * 10).map(|i| (i.width, i.height));
                    println!("{label}: exe icon {icon:?}, window icon {:?}, name {:?}", icon_for_window(shell, size), name_for_exe(path));
                    assert!(icon.is_some() && icon_for_window(shell, size).is_some());
                    assert!(exe_for_pid(std::process::id()).is_some());
                }
                if let Some(mode) = mode {
                    // The caller's apartment is still the one it chose.
                    let again = unsafe { CoInitializeEx(None, mode) };
                    assert_eq!(again, windows::Win32::Foundation::S_FALSE, "{label}");
                    unsafe { CoUninitialize() };
                    unsafe { CoUninitialize() };
                }
            })
            .join()
            .expect(label);
        }
    }
}

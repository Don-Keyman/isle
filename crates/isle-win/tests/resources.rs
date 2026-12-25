//! The two programs carry what `build.rs` gives them: an icon, a name and the version.
//! Reads the built files only, so it runs anywhere Windows does.
#![cfg(windows)]

use isle_win::util::apps::name_for_exe;
use isle_win::util::strings::wide;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
use windows::Win32::System::LibraryLoader::{FindResourceW, LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE};

/// The kind of resource that lists an icon's sizes, as Windows numbers it. `build.rs` gives it the id 1.
const RT_GROUP_ICON: usize = 14;

/// The version of the file in numbers: major, minor, patch.
fn file_version(path: &str) -> Option<[u32; 3]> {
    let path = wide(path);
    let path = PCWSTR(path.as_ptr());
    unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(path, None, size, block.as_mut_ptr().cast()).ok()?;
        let (mut value, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
        let root = wide("\\");
        if !VerQueryValueW(block.as_ptr().cast(), PCWSTR(root.as_ptr()), &mut value, &mut len).as_bool() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        let fixed = value.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        Some([fixed.dwFileVersionMS >> 16, fixed.dwFileVersionMS & 0xFFFF, fixed.dwFileVersionLS >> 16])
    }
}

fn has_icon(path: &str) -> bool {
    let path = wide(path);
    unsafe {
        let Ok(module) = LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_AS_DATAFILE) else { return false };
        let found = FindResourceW(Some(module), PCWSTR(1 as *const u16), PCWSTR(RT_GROUP_ICON as *const u16));
        let _ = FreeLibrary(module);
        !found.is_invalid()
    }
}

#[test]
fn both_programs_have_an_icon_a_name_and_this_version() {
    // (as build.rs reads it: of 0.4.0-rc1 the three numbers)
    let mut version = env!("CARGO_PKG_VERSION").split(['.', '-', '+']).map(|part| part.parse().unwrap_or(0));
    let version: [u32; 3] = std::array::from_fn(|_| version.next().unwrap());
    for (path, name) in [(env!("CARGO_BIN_EXE_isle-app"), "Isle"), (env!("CARGO_BIN_EXE_isle"), "Isle command line")] {
        assert_eq!(name_for_exe(path), name, "the name Task Manager shows for {path}");
        assert_eq!(file_version(path), Some(version), "{path}");
        assert!(has_icon(path), "{path} has no icon");
    }
}

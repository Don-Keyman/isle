//! The two programs carry what `build.rs` gives them: an icon, a name and the version.
//! Reads the built files and one file of the repository only, so it runs anywhere Windows does.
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

/// Claude Code offers the plugin's update when this number changes, so it goes with every release.
#[test]
fn the_plugin_for_claude_code_has_this_version_too() {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), r"\..\..\integrations\claude-code\.claude-plugin\plugin.json");
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"), "see Releases in docs/DEVELOPING.md");
}

/// Scoop installs what `bucket/isle.json` names. It is written by hand after a release, in four places.
#[test]
fn the_scoop_manifest_names_one_release_throughout() {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), r"\..\..\bucket\isle.json");
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    let (version, download) = (manifest["version"].as_str().unwrap(), &manifest["architecture"]["64bit"]);
    let folder = format!("Isle-{version}-windows-x64");
    let url = format!("https://github.com/Don-Keyman/isle/releases/download/v{version}/{folder}.zip");
    assert_eq!((download["url"].as_str(), manifest["extract_dir"].as_str()), (Some(&*url), Some(&*folder)));
    let hash = download["hash"].as_str().unwrap();
    assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "not a SHA-256: {hash}");
}

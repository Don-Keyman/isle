//! The shell-level commands that are plain Win32 calls.

use crate::util::strings::wide;
use isle_core::sys::Sound;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::thread;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The only kinds of URI that `OpenUri` hands to Windows: web pages, mail, and the two
/// Windows apps the island opens (Settings and the snipping tool). Anything else could
/// start a program: `file:`, `shell:`, a scheme some installed app registered, a drive path.
const URI_SCHEMES: [&str; 5] = ["http", "https", "mailto", "ms-settings", "ms-screenclip"];

/// The allowed scheme that `uri` starts with, if it does.
fn uri_scheme(uri: &str) -> Option<&'static str> {
    let (scheme, _) = uri.split_once(':')?;
    URI_SCHEMES.into_iter().find(|allowed| scheme.eq_ignore_ascii_case(allowed))
}

/// What a log line may say about something that was to be opened: its scheme (or "path")
/// and its length. Never the text, which can hold a private address or a file name.
fn describe(target: &str) -> String {
    let scheme = target.split_once(':').map(|(scheme, _)| scheme).filter(|scheme| {
        (2..=32).contains(&scheme.len()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    });
    let kind = scheme.map_or("path".to_string(), |scheme| format!("{scheme}: URI"));
    format!("{kind}, {} characters", target.chars().count())
}

pub fn open_uri(uri: &str) {
    if uri_scheme(uri).is_some() {
        launch(uri);
    } else {
        log::warn!("OpenUri: refused ({})", describe(uri));
    }
}

/// Whether this names a file or folder the way a drive or a network share does, in full. Anything
/// else could be a URI, a device, or a command that the shell looks up.
fn is_full_path(target: &str) -> bool {
    let path = Path::new(target);
    let on_a_drive = |c| matches!(c, Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(..)));
    path.is_absolute() && path.components().next().is_some_and(on_a_drive)
}

/// Opens a file or folder.
pub fn open_path(path: &str) {
    if is_full_path(path) {
        launch(path);
    } else {
        log::warn!("OpenPath: not an absolute path");
    }
}

/// Opens a file, folder or URI with whatever Windows associates with it, the way a
/// double-click in Explorer would (Windows' own error box included, if it cannot).
fn launch(target: &str) {
    let target = target.to_string();
    // Off the island's thread: launching can take a noticeable moment.
    let open = move || unsafe {
        // Some handlers are COM objects and want an apartment.
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let file = wide(&target);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread ends right after the call, so the launch has to be complete when it returns.
            fMask: SEE_MASK_NOASYNC,
            lpFile: PCWSTR(file.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut info) {
            log::warn!("cannot open ({}): {e}", describe(&target));
        }
        if com.is_ok() {
            CoUninitialize();
        }
    };
    if let Err(e) = thread::Builder::new().name("isle-open".into()).spawn(open) {
        log::warn!("cannot open: {e}");
    }
}

/// Opens the containing folder with the file selected.
// shortcut: always a new Explorer window; SHOpenFolderAndSelectItems would reuse one that
// already shows the folder. Worth switching when the shelf module reveals files often.
pub fn reveal_path(path: &str) {
    if path.contains('"') {
        log::warn!("RevealPath: refused ({})", describe(path));
        return;
    }
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let explorer = PathBuf::from(root).join("explorer.exe");
    if let Err(e) = std::process::Command::new(explorer).raw_arg(format!("/select,\"{path}\"")).spawn() {
        log::warn!("cannot reveal ({}): {e}", describe(path));
    }
}

pub fn focus_window(window: u64) {
    let hwnd = HWND(window as usize as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            // Async: the plain call waits for the window's own thread, and a hung app would hang the island with it.
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            log::debug!("FocusWindow: Windows would not bring window {window:#x} forward");
        }
    }
}

/// The event in the user's own sound scheme that stands for each sound.
fn sound_event(sound: Sound) -> PCWSTR {
    match sound {
        Sound::TimerDone => w!("Notification.Reminder"),
        Sound::Notify => w!("Notification.Default"),
        Sound::Error => w!("SystemHand"),
    }
}

pub fn play_sound(sound: Sound) {
    // An event the scheme leaves empty stays silent: no fallback beep.
    let _ = unsafe { PlaySoundW(sound_event(sound), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT) };
}

/// Keeps the PC and its display from sleeping. The request belongs to the calling thread
/// and ends with it, so a crash cannot leave the machine awake for good.
pub fn keep_awake(on: bool) -> bool {
    let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
    unsafe { SetThreadExecutionState(state) }.0 != 0
}

pub fn lock_workstation() {
    windows::core::link!("user32.dll" "system" fn LockWorkStation() -> BOOL);
    if !unsafe { LockWorkStation() }.as_bool() {
        log::warn!("LockWorkstation failed");
    }
}

/// Turns the display off until the next input.
pub fn display_off(hwnd: HWND) {
    // Posted to our own window, whose default handling does the work (2 = off). The
    // well-known broadcast of this message can hang on any unresponsive app.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2)) };
}

pub fn exclude_from_capture(hwnd: HWND, on: bool) {
    let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    if let Err(e) = unsafe { SetWindowDisplayAffinity(hwnd, affinity) } {
        log::warn!("ExcludeFromCapture({on}): {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_mail_and_two_windows_apps_open_as_uris() {
        for uri in
            ["https://example.com", "HTTP://example.com", "mailto:a@b.c", "ms-settings:display", "ms-screenclip:"]
        {
            assert!(uri_scheme(uri).is_some(), "{uri}");
        }
        let programs =
            ["shell:startup", "file:///C:/x.exe", "FILE:x", "notepad.exe:x", r"C:\Windows\notepad.exe", "c:/x"];
        let other = ["search-ms:query=x", "ms-msdt:/id x", "javascript:alert(1)", "notepad.exe", r"\\server\share"];
        let malformed = [" https://example.com", "https", "", ":x", "1x:y", "a b:c"];
        for not in programs.into_iter().chain(other).chain(malformed) {
            assert!(uri_scheme(not).is_none(), "{not}");
        }
    }

    #[test]
    fn only_full_paths_open_as_paths() {
        for path in [r"C:\a b\c.txt", "C:/a", r"\\server\share\a.txt", r"d:\"] {
            assert!(is_full_path(path), "{path}");
        }
        for not in [
            "", "a.txt", r"\a.txt", "C:a.txt", "https://example.com", "shell:startup", "file:///C:/x.exe", "calc", r"\\.\COM1",
            r"\\?\C:\a.txt", "ms-settings:",
        ] {
            assert!(!is_full_path(not), "{not}");
        }
    }

    #[test]
    fn log_lines_describe_a_target_without_quoting_it() {
        assert_eq!(describe("https://example.com/private?token=abc"), "https: URI, 37 characters");
        assert_eq!(describe("shell:startup"), "shell: URI, 13 characters");
        assert_eq!(describe(r"C:\Users\me\secret plan.txt"), "path, 27 characters");
        assert_eq!(describe("my secret note: buy milk"), "path, 24 characters");
    }

    /// On a window that is never shown, so nothing on screen changes.
    #[test]
    fn capture_exclusion_is_set_and_cleared() {
        let hwnd = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)
        }
        .unwrap();
        let affinity = || {
            let mut affinity = u32::MAX;
            unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.unwrap();
            affinity
        };
        exclude_from_capture(hwnd, true);
        assert_eq!(affinity(), WDA_EXCLUDEFROMCAPTURE.0);
        exclude_from_capture(hwnd, false);
        assert_eq!(affinity(), WDA_NONE.0);
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// Sounds are not played in tests, but the events they name must exist on this Windows.
    #[test]
    fn every_sound_names_an_event_windows_knows() {
        use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ};
        for sound in [Sound::TimerDone, Sound::Notify, Sound::Error] {
            let event = unsafe { sound_event(sound).to_string() }.unwrap();
            let key = wide(&format!(r"AppEvents\EventLabels\{event}"));
            let mut handle = HKEY::default();
            let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, KEY_READ, &mut handle) };
            assert!(opened.is_ok(), "{event} is not a sound event here: {opened:?}");
            let _ = unsafe { RegCloseKey(handle) };
        }
    }

    #[test]
    fn keep_awake_is_accepted_and_released() {
        assert!(keep_awake(true));
        assert!(keep_awake(false));
    }
}

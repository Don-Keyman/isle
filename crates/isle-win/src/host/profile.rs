//! Profiles: with `ISLE_PROFILE=<directory>` an island keeps its files in that directory,
//! has an instance claim and a pipe of its own, and leaves the PC alone. That is how
//! several islands run side by side for testing, next to the one the user runs.

use isle_core::sys::{Command, SysEvent};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The profile directory as a full path. None: this is the user's own island (or a client of it).
pub fn dir() -> Option<PathBuf> {
    resolve(std::env::var_os("ISLE_PROFILE")?)
}

/// Why this process must not run: `ISLE_PROFILE` is there and empty. Whoever set it asked for a
/// profile, and an empty one would mean the user's own island.
pub fn problem() -> Option<&'static str> {
    let empty = std::env::var_os("ISLE_PROFILE").is_some_and(|value| value.is_empty());
    empty.then_some("ISLE_PROFILE is set but empty: give it a directory, or remove it")
}

fn resolve(value: OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    // Never None from here on: whoever asked for a profile must not end up on the user's island.
    let full = std::path::absolute(&path).unwrap_or(path);
    Some(full.components().collect()) // without a trailing separator
}

/// What a profile adds to the names of the instance mutex and the pipe. Windows does not tell
/// upper from lower case in a path, so neither does this.
pub fn suffix(dir: &Path) -> String {
    // FNV-1a, because server and client are separate programs and std promises no stable hash.
    let hash = dir
        .to_string_lossy()
        .to_lowercase()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
    format!("-{hash:016x}")
}

/// Decides what a profile island does with a command. None: it is executed, because it cannot
/// change anything outside the process. Otherwise it is not: the command's name for the log,
/// and the event to send if the core waits for one.
/// No catch-all here, so that a new command cannot be added without deciding.
pub fn refused(command: &Command) -> Option<(&'static str, Option<SysEvent>)> {
    let name = match command {
        Command::Quit
        | Command::IpcReply { .. }
        | Command::ExcludeFromCapture(_)
        | Command::SetOpacity(_)
        | Command::KeepAwake(_)
        | Command::PeekWindow { .. }
        | Command::SetHotkeys(_) => return None, // `Host` only remembers the hotkeys
        Command::StartDrag(_) => return Some(("StartDrag", Some(SysEvent::DragFinished(false)))),
        Command::SetAutostart(_) => return Some(("SetAutostart", Some(SysEvent::Autostart(false)))),
        Command::OpenUri(_) => "OpenUri",
        Command::OpenPath(_) => "OpenPath",
        Command::RevealPath(_) => "RevealPath",
        Command::FocusWindow(_) => "FocusWindow",
        Command::PlaySound(_) => "PlaySound",
        Command::SetDarkMode(_) => "SetDarkMode",
        Command::LockWorkstation => "LockWorkstation",
        Command::DisplayOff => "DisplayOff",
        Command::Media { .. } => "Media",
        Command::SetVolume(_) => "SetVolume",
        Command::SetMute(_) => "SetMute",
        Command::SetMicMute(_) => "SetMicMute",
        Command::SetDefaultOutput(_) => "SetDefaultOutput",
        Command::SetAppVolume { .. } => "SetAppVolume",
        Command::SetAppMute { .. } => "SetAppMute",
        Command::SetBrightness { .. } => "SetBrightness",
        Command::EjectDrive(_) => "EjectDrive",
        Command::ClipboardRestore(_) => "ClipboardRestore",
        Command::RequestNotificationAccess => "RequestNotificationAccess",
        Command::DismissNotification(_) => "DismissNotification",
    };
    Some((name, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::ipc::Response;
    use isle_core::sys::{MediaAction, Sound};

    #[test]
    fn only_commands_that_stay_inside_the_process_are_executed() {
        let text = || "x".to_string();
        for command in [
            Command::Quit,
            Command::IpcReply { call: 1, response: Response::ok() },
            Command::ExcludeFromCapture(true),
            Command::SetOpacity(0.5),
            Command::KeepAwake(true),
            Command::PeekWindow { window: 1, max_width: 1, max_height: 1 },
            Command::SetHotkeys(Vec::new()),
        ] {
            assert!(refused(&command).is_none(), "{command:?}");
        }
        for command in [
            Command::OpenUri(text()),
            Command::OpenPath(text()),
            Command::RevealPath(text()),
            Command::FocusWindow(1),
            Command::SetAutostart(true),
            Command::PlaySound(Sound::Notify),
            Command::SetDarkMode(true),
            Command::LockWorkstation,
            Command::DisplayOff,
            Command::StartDrag(vec![text()]),
            Command::Media { session: text(), action: MediaAction::Next },
            Command::SetVolume(0.5),
            Command::SetMute(true),
            Command::SetMicMute(true),
            Command::SetDefaultOutput(text()),
            Command::SetAppVolume { pid: 1, level: 0.5 },
            Command::SetAppMute { pid: 1, muted: true },
            Command::SetBrightness { monitor: text(), level: 0.5 },
            Command::EjectDrive('X'),
            Command::ClipboardRestore(1),
            Command::RequestNotificationAccess,
            Command::DismissNotification(1),
        ] {
            let (name, answer) = refused(&command).unwrap_or_else(|| panic!("{command:?} would be executed"));
            let debug = format!("{command:?}");
            assert_eq!(debug.split(|c: char| !c.is_alphanumeric()).next(), Some(name));
            let expected = match command {
                Command::StartDrag(_) => matches!(answer, Some(SysEvent::DragFinished(false))),
                Command::SetAutostart(_) => matches!(answer, Some(SysEvent::Autostart(false))),
                _ => answer.is_none(),
            };
            assert!(expected, "{debug}");
        }
    }

    #[test]
    fn one_directory_has_one_name_however_it_is_written() {
        let name = |path: &str| suffix(&resolve(path.into()).unwrap());
        let a = name(r"C:\Isle\out\a\profile");
        for same in [r"c:\isle\OUT\a\profile\", "C:/Isle/out/a/profile", r"C:\Isle\out\b\..\a\.\profile"] {
            assert_eq!(name(same), a, "{same}");
        }
        assert_ne!(name(r"C:\Isle\out\b\profile"), a);
        assert_eq!(resolve("".into()), None);
    }
}

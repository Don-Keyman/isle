//! The log file, `%LOCALAPPDATA%\Isle\isle.log` or `isle.log` in the profile. `isle-app` has no console, so this file
//! is where it says what happened, panics included.

use std::backtrace::Backtrace;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// At this size the file becomes `isle.log.1` (replacing the previous one) and a new one starts.
const MAX_BYTES: u64 = 1024 * 1024;

fn needs_rotation(size: u64) -> bool {
    size >= MAX_BYTES
}

/// Whether a record comes from Isle's own code. Libraries are kept out because they log what they are given to work
/// on: the one that draws text writes down the text of copies and notifications.
fn own(target: &str) -> bool {
    matches!(target.split("::").next(), Some("isle" | "isle_app" | "isle_core" | "isle_win" | "isle_sim"))
}

struct LogFile {
    path: PathBuf,
    /// The open file and its size, or None when it cannot be opened (then records are dropped).
    file: Mutex<Option<(File, u64)>>,
}

fn open(path: &Path) -> Option<(File, u64)> {
    if std::fs::metadata(path).is_ok_and(|m| needs_rotation(m.len())) {
        // If the rename fails the old file simply keeps growing.
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    let file = OpenOptions::new().create(true).append(true).open(path).ok()?;
    let size = file.metadata().map_or(0, |m| m.len());
    Some((file, size))
}

impl log::Log for LogFile {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level() && own(metadata.target())
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let t = unsafe { GetLocalTime() };
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {:5} {}: {}\n",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
            record.level().as_str().to_ascii_lowercase(),
            record.target(),
            record.args()
        );
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.as_ref().is_some_and(|(_, size)| needs_rotation(*size)) {
            *file = None; // close before renaming
            *file = open(&self.path);
        }
        if let Some((file, size)) = file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                *size += line.len() as u64;
            }
        }
    }

    fn flush(&self) {}
}

/// Starts logging to the file and routes panics into it. Safe to call more than once.
/// `ISLE_LOG=debug` (or `trace`, `warn` ...) changes the level from the default, `info`.
pub fn init() {
    let Some(dir) = super::profile::dir().or_else(super::data_dir) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("isle.log");
    let logger = Box::leak(Box::new(LogFile { file: Mutex::new(open(&path)), path }));
    if log::set_logger(logger).is_err() {
        return; // already set up
    }
    let level = std::env::var("ISLE_LOG").ok().and_then(|level| level.parse().ok());
    log::set_max_level(level.unwrap_or(log::LevelFilter::Info));

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        // Without the message: Rust quotes the text at hand in it, which can be anything the island was shown.
        let place = info.location().map(ToString::to_string).unwrap_or_default();
        log::error!("panic in thread {:?} at {place}\n{}", thread.name().unwrap_or("unnamed"), Backtrace::force_capture());
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Held by a test while it depends on the level, which is one for the whole process.
    static LEVEL: Mutex<()> = Mutex::new(());

    #[test]
    fn rotates_at_one_megabyte_not_before() {
        assert!(!needs_rotation(0));
        assert!(!needs_rotation(MAX_BYTES - 1));
        assert!(needs_rotation(MAX_BYTES));
    }

    #[test]
    fn a_full_log_moves_aside_once_and_a_new_one_starts() {
        let dir = std::env::temp_dir().join(format!("isle-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, old) = (dir.join("isle.log"), dir.join("isle.log.1"));

        std::fs::write(&path, "short").unwrap();
        let (_, size) = open(&path).unwrap();
        assert_eq!(size, 5, "a small log is appended to");
        assert!(!old.exists());

        std::fs::write(&old, "the rotation before this one").unwrap();
        std::fs::write(&path, vec![b'x'; MAX_BYTES as usize]).unwrap();
        let (_, size) = open(&path).unwrap();
        assert_eq!(size, 0, "a full log starts over");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), MAX_BYTES, "and replaces the old copy");

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_log_that_fills_up_while_running_rotates_before_the_next_line() {
        use log::Log;
        let _level = LEVEL.lock().unwrap_or_else(PoisonError::into_inner);
        log::set_max_level(log::LevelFilter::Info); // no logger is installed in tests; this only lets `log` through
        let dir = std::env::temp_dir().join(format!("isle-log-run-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, old) = (dir.join("isle.log"), dir.join("isle.log.1"));
        std::fs::write(&path, vec![b'x'; MAX_BYTES as usize - 10]).unwrap();
        let logger = LogFile { file: Mutex::new(open(&path)), path: path.clone() };
        let record = log::Record::builder;

        logger.log(
            &record().level(log::Level::Info).target("isle").args(format_args!("fills it past the limit")).build(),
        );
        assert!(!old.exists(), "the line that crosses the limit still goes to the old file");
        logger.log(&record().level(log::Level::Debug).target("isle").args(format_args!("below the level")).build());
        logger.log(&record().level(log::Level::Warn).target("isle").args(format_args!("starts the new file")).build());

        assert!(std::fs::metadata(&old).unwrap().len() > MAX_BYTES);
        let new = std::fs::read_to_string(&path).unwrap();
        assert!(new.ends_with(" warn  isle: starts the new file\n"), "{new:?}");
        assert_eq!(new.lines().count(), 1);
        drop(logger);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_lines_from_isles_own_code_are_written() {
        use log::Log;
        let dir = std::env::temp_dir().join(format!("isle-log-own-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("isle.log");
        let logger = LogFile { file: Mutex::new(open(&path)), path: path.clone() };
        let _level = LEVEL.lock().unwrap_or_else(PoisonError::into_inner);
        log::set_max_level(log::LevelFilter::Trace);

        let foreign = ["cosmic_text::shape", "isleworth::x", "isle_core_extra::x"];
        let own = ["isle_win::host::pipe", "isle_core::app", "isle_app", "isle"];
        for target in foreign.into_iter().chain(own) {
            for level in log::Level::iter() {
                logger.log(&log::Record::builder().level(level).target(target).args(format_args!("a line")).build());
            }
        }

        let written = std::fs::read_to_string(&path).unwrap();
        for target in foreign {
            assert_eq!(written.matches(&format!(" {target}: ")).count(), 0, "{target}");
        }
        for target in own {
            assert_eq!(written.matches(&format!(" {target}: ")).count(), log::Level::iter().count(), "{target}");
        }
        drop(logger);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

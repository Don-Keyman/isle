//! Browser downloads in the Downloads folder, from their partial files. Emits SysEvent::Downloads.

use crate::provider::{Provider, Sink};
use crate::util::strings::{from_wide, wide};
use crate::util::worker::watch;
use isle_core::scrape::{partial_stem, DownloadTracker, Listed};
use isle_core::sys::{DownloadItem, SysEvent};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant, SystemTime};
use windows::core::{Result, PCWSTR};
use windows::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY};

/// A folder's own time is trusted to say that nothing changed only once it is this old: a second
/// change within one tick of the clock leaves it as it was.
const SETTLED: Duration = Duration::from_secs(2);

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    watch("downloads", sink, |sink, stopped| {
        // Here and not in `start`, whose caller is the island's thread.
        let dir = match std::env::var_os("ISLE_DOWNLOADS_DIR").map(PathBuf::from).map_or_else(downloads_dir, Ok) {
            Ok(dir) => dir,
            Err(e) => return log::warn!("downloads: no Downloads folder: {e}"),
        };
        let mut folder = Folder::new(dir);
        let start = Instant::now();
        let mut last = None;
        loop {
            let now = match folder.look(start.elapsed().as_secs_f64()) {
                Ok(now) => now,
                // No folder at the start means no downloads. Later on, unreadable is not the same
                // as empty: that would cancel every download.
                Err(_) => last.is_none().then(Vec::new),
            };
            if now.is_some() && now != last {
                sink.send(SysEvent::Downloads(now.clone().unwrap_or_default()));
                last = now;
            }
            if stopped.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    })
}

struct Folder {
    dir: PathBuf,
    tracker: DownloadTracker,
    /// The folder's own time at the last listing, as long as no partial file was in that.
    idle_since: Option<SystemTime>,
}

impl Folder {
    fn new(dir: PathBuf) -> Folder {
        Folder { dir, tracker: DownloadTracker::default(), idle_since: None }
    }

    /// The downloads now, or None if the folder is as it was and was not listed.
    fn look(&mut self, now: f64) -> std::io::Result<Option<Vec<DownloadItem>>> {
        // Before the listing, so that a change in between is seen by the next look.
        let modified = std::fs::metadata(&self.dir)?.modified()?;
        let settled = modified.elapsed().is_ok_and(|age| age > SETTLED);
        if settled && self.idle_since == Some(modified) {
            return Ok(None);
        }
        let files = list(&self.dir)?;
        let mut downloads = self.tracker.update(now, &files);
        // Not after the end of a download either: the next look has to report it as over.
        let idle = downloads.is_empty() && !files.iter().any(|file| partial_stem(&file.name).is_some());
        self.idle_since = Some(modified).filter(|_| idle && settled && keeps_time(&self.dir));
        for d in &mut downloads {
            d.path = self.dir.join(&d.path).to_string_lossy().into_owned();
        }
        Ok(Some(downloads))
    }
}

/// Whether the file system changes a folder's time when a file comes or goes. FAT and exFAT do not.
fn keeps_time(dir: &Path) -> bool {
    let (path, mut root, mut kind) = (wide(&dir.to_string_lossy()), [0u16; 1024], [0u16; 32]);
    unsafe {
        GetVolumePathNameW(PCWSTR(path.as_ptr()), &mut root).is_ok()
            && GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut kind)).is_ok()
    }
    .then(|| from_wide(&kind))
    .is_some_and(|kind| kind == "NTFS" || kind == "ReFS")
}

fn downloads_dir() -> Result<PathBuf> {
    unsafe {
        // Not verified: a folder that is away for now is looked for again at every look.
        let raw = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(PathBuf::from(path?))
    }
}

fn list(dir: &Path) -> std::io::Result<Vec<Listed>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // The folder's own record of a size goes stale while the file is being written; asking the file does not.
        let size = match partial_stem(&name) {
            Some(_) => std::fs::metadata(entry.path()).map_or(meta.len(), |m| m.len()),
            None => meta.len(),
        };
        files.push(Listed { name, size, modified: meta.last_write_time() });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_folder_reports_nothing_and_drop_ends_the_thread() {
        std::env::set_var("ISLE_DOWNLOADS_DIR", r"C:\nowhere\at all");
        let (sink, events) = Sink::channel();
        let provider = start(sink).expect("starts");
        let first = events.recv_timeout(Duration::from_millis(500));
        assert!(matches!(&first, Ok(SysEvent::Downloads(d)) if d.is_empty()), "{first:?}");
        drop(provider);
        // The thread owned the only sender.
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_folder_is_listed_only_when_it_changed_or_a_download_runs() {
        let dir = std::env::temp_dir().join(format!("isle-downloads-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(keeps_time(&dir), "the test needs its folder on NTFS or ReFS");
        std::fs::write(dir.join("old.txt"), "x").unwrap();
        let mut folder = Folder::new(dir.clone());
        let mut at = 0.0;
        let mut look = || {
            at += 1.0;
            folder.look(at).unwrap().map(|downloads| downloads.len())
        };
        assert_eq!(look(), Some(0), "the first look");
        assert_eq!(look(), Some(0), "changed a moment ago: not trusted yet");
        std::thread::sleep(SETTLED + Duration::from_millis(100));
        assert_eq!(look(), Some(0));
        assert_eq!([look(), look()], [None, None], "nothing new, nothing listed");
        std::fs::write(dir.join("film.mp4.crdownload"), [0; 10]).unwrap();
        assert_eq!(look(), Some(1), "a download begins");
        std::thread::sleep(SETTLED + Duration::from_millis(100));
        assert_eq!([look(), look()], [Some(1), Some(1)], "and is followed at every look");
        std::fs::rename(dir.join("film.mp4.crdownload"), dir.join("film.mp4")).unwrap();
        assert_eq!(look(), Some(1), "its end is reported");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

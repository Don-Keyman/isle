//! A module's own file in the data folder: a list in JSON. As with the settings, a file
//! that is there and cannot be read is moved aside before anything is written in its place,
//! and an entry that cannot be read costs that entry only.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// The largest file that is read. No module comes near it, so a doctored one costs little.
pub(crate) const LARGEST: u64 = 4 << 20;
/// How many files that could not be read are kept, at most.
const KEPT: u32 = 100;

pub(crate) struct StateFile {
    name: &'static str,
    /// The file could not be read and not be moved aside either: nothing is written until it can be.
    stuck: bool,
}

impl StateFile {
    pub(crate) const fn new(name: &'static str) -> StateFile {
        StateFile { name, stuck: false }
    }

    /// The entries of the file. None are there without a data folder or a file.
    pub(crate) fn load<T: DeserializeOwned>(&mut self, dir: Option<&Path>) -> Vec<T> {
        let Some(path) = dir.map(|dir| dir.join(self.name)) else { return Vec::new() };
        let mut bytes = read(&path);
        // (a scanner or a sync client can hold a file for a moment)
        for _ in 0..4 {
            if matches!(&bytes, Err(e) if !missing(e)) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                bytes = read(&path);
            }
        }
        let entries = match bytes {
            Err(e) if missing(&e) => return Vec::new(),
            Err(e) => Err(e.to_string()),
            Ok(bytes) => parse(&bytes),
        };
        match entries {
            Ok(entries) => {
                let all = entries.len();
                let good: Vec<T> = entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect();
                if good.len() < all {
                    log::warn!("{}: {} of {all} entries cannot be read and are left out", self.name, all - good.len());
                }
                good
            }
            Err(why) => {
                self.stuck = true;
                match self.unstick(&path) {
                    Ok(()) => log::warn!("{} cannot be read ({why}): kept beside it as .bad", self.name),
                    Err(e) => log::warn!("{} cannot be read ({why}) and cannot be moved aside ({e}): nothing is saved until it can be", self.name),
                }
                Vec::new()
            }
        }
    }

    /// Writes the entries, by way of a second file, so that a crash cannot leave half of one.
    pub(crate) fn save<T: Serialize>(&mut self, dir: Option<&Path>, entries: &[T]) {
        let Some(path) = dir.map(|dir| dir.join(self.name)) else { return };
        let mut write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            self.unstick(&path)?;
            let half = path.with_extension("json.tmp");
            std::fs::write(&half, serde_json::to_vec(entries)?)?;
            std::fs::rename(half, &path)
        };
        if let Err(e) = write() {
            log::warn!("cannot save {}: {e}", self.name);
        }
    }

    fn unstick(&mut self, path: &Path) -> std::io::Result<()> {
        if self.stuck {
            match set_aside(path) {
                Err(e) if !missing(&e) => return Err(e),
                _ => self.stuck = false, // (gone since: nothing to keep)
            }
        }
        Ok(())
    }
}

fn missing(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(LARGEST + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The list in the text of a file. The error is for the log and does not quote the text:
/// paths and names of apps do not belong there.
fn parse(text: &[u8]) -> Result<Vec<Value>, String> {
    if text.len() as u64 > LARGEST {
        return Err("it is too large".into());
    }
    serde_json::from_slice(text).map_err(|e| format!("{:?} error in line {}", e.classify(), e.line()))
}

/// Moves a file to the first free name of `x.json.bad`, `x.json.bad.2` and so on.
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let name = |n: u32| path.with_extension(if n == 1 { "json.bad".to_string() } else { format!("json.bad.{n}") });
    // (an error other than "not found" says nothing about the name: it counts as taken)
    let free = (1..=KEPT).map(name).find(|aside| matches!(aside.symlink_metadata(), Err(e) if missing(&e)));
    let aside = free.ok_or_else(|| std::io::Error::other(format!("{KEPT} files are kept beside it already")))?;
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("isle-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_under_the_first_free_name() {
        let dir = folder("aside");
        let mut file = StateFile::new("x.json");
        assert!(file.load::<String>(Some(&dir)).is_empty(), "none yet");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "and nothing to keep");
        for (broken, kept) in [("[\"a", "x.json.bad"), ("{}", "x.json.bad.2")] {
            std::fs::write(dir.join("x.json"), broken).unwrap();
            assert!(file.load::<String>(Some(&dir)).is_empty());
            assert_eq!(std::fs::read_to_string(dir.join(kept)).unwrap(), broken);
            assert!(!dir.join("x.json").exists());
        }
        file.save(Some(&dir), &["new"]);
        assert_eq!(StateFile::new("x.json").load::<String>(Some(&dir)), ["new"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_written_over_a_file_that_cannot_be_moved_aside() {
        let dir = folder("stuck");
        std::fs::write(dir.join("x.json"), "not json").unwrap();
        // every name is taken
        let names: Vec<_> = (1..=KEPT).map(|n| dir.join(if n == 1 { "x.json.bad".into() } else { format!("x.json.bad.{n}") })).collect();
        names.iter().for_each(|name| std::fs::write(name, "older").unwrap());
        let mut file = StateFile::new("x.json");
        assert!(file.load::<String>(Some(&dir)).is_empty());
        file.save(Some(&dir), &["new"]);
        assert_eq!(std::fs::read_to_string(dir.join("x.json")).unwrap(), "not json");
        std::fs::remove_file(&names[4]).unwrap();
        file.save(Some(&dir), &["new"]);
        assert_eq!(std::fs::read_to_string(&names[4]).unwrap(), "not json");
        assert_eq!(std::fs::read_to_string(dir.join("x.json")).unwrap(), "[\"new\"]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_entry_costs_that_entry_and_what_is_said_quotes_nothing() {
        let dir = folder("entry");
        std::fs::write(dir.join("x.json"), r#"["a", 5, {"b": 1}, "c"]"#).unwrap();
        assert_eq!(StateFile::new("x.json").load::<String>(Some(&dir)), ["a", "c"]);
        for broken in [r#""C:\\secret\\a.txt""#, r#"{"C:\\secret\\a.txt": 1}"#, r#"["C:\\secret"#] {
            let error = parse(broken.as_bytes()).unwrap_err();
            assert!(!error.contains("secret") && error.contains("error in line 1"), "{error}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

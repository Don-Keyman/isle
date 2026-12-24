//! User settings, stored as JSON. Every field has a default, so an empty or partial
//! file is valid and old files keep working when fields are added. A file from a newer
//! build works too: what this build does not know is kept and written back as it was.
//! And a file that cannot be read at all is never written over: it is kept beside the
//! new one, under a name of its own.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub placement: Placement,
    pub appearance: Appearance,
    pub behavior: Behavior,
    /// Per-module settings keyed by module id. A missing entry means module defaults.
    pub modules: BTreeMap<String, ModuleConfig>,
    /// Action id to key combo, e.g. `"toggle": "Ctrl+Alt+Space"`. Empty string = unbound.
    pub hotkeys: BTreeMap<String, String>,
    /// What the file holds here that this build does not know (a newer build's settings).
    /// Nothing reads it; it is there so that a save does not drop it.
    #[serde(flatten)]
    pub unknown: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModuleConfig {
    /// None = the module's own default.
    pub enabled: Option<bool>,
    /// Module-specific options, flat alongside `enabled` in the JSON.
    #[serde(flatten)]
    pub options: BTreeMap<String, Value>,
}

impl ModuleConfig {
    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.options.get(key).and_then(Value::as_bool).unwrap_or(default)
    }
    pub fn f32(&self, key: &str, default: f32) -> f32 {
        self.options.get(key).and_then(Value::as_f64).map_or(default, |v| v as f32)
    }
    pub fn str<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.options.get(key).and_then(Value::as_str).unwrap_or(default)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitorChoice {
    #[default]
    Primary,
    /// Whichever monitor the pointer is on.
    Pointer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VEdge {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// What to do when the taskbar sits on the island's edge of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskbarMode {
    /// Sit on the taskbar when its middle is free (left-aligned icons), else hang below it.
    #[default]
    Auto,
    /// Always draw over the taskbar.
    Over,
    /// Always stay inside the work area.
    Avoid,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub monitor: MonitorChoice,
    pub edge: VEdge,
    pub align: HAlign,
    /// Logical pixels, added after alignment.
    pub offset_x: f32,
    pub offset_y: f32,
    pub taskbar: TaskbarMode,
    /// As [`Config::unknown`].
    #[serde(flatten)]
    pub unknown: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdleStyle {
    /// Show the time.
    #[default]
    Clock,
    /// An empty pill.
    Pill,
    /// Nothing on screen until something happens.
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// Extra size multiplier on top of the monitor's DPI scale.
    pub scale: f32,
    /// How solid the island is, from 0.4 to 1 (nothing shows through).
    #[serde(deserialize_with = "opacity")]
    pub opacity: f32,
    pub idle: IdleStyle,
    /// Swap springs and morphs for quick fades.
    pub reduce_motion: bool,
    /// As [`Config::unknown`].
    #[serde(flatten)]
    pub unknown: BTreeMap<String, Value>,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { scale: 1.0, opacity: 1.0, idle: IdleStyle::Clock, reduce_motion: false, unknown: BTreeMap::new() }
    }
}

/// Never so clear that the island, Settings included, cannot be found again.
fn opacity<'de, D: Deserializer<'de>>(from: D) -> Result<f32, D::Error> {
    let opacity = f32::deserialize(from)?;
    Ok(if opacity.is_finite() { opacity.clamp(0.4, 1.0) } else { 1.0 })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Behavior {
    /// Take the island off screen entirely while a fullscreen app has the monitor.
    pub hide_in_fullscreen: bool,
    /// Keep the island out of recordings and streams.
    pub exclude_from_capture: bool,
    /// Open the expanded view on hover instead of click.
    pub expand_on_hover: bool,
    /// As [`Config::unknown`].
    #[serde(flatten)]
    pub unknown: BTreeMap<String, Value>,
}

impl Default for Behavior {
    fn default() -> Self {
        Behavior { hide_in_fullscreen: true, exclude_from_capture: false, expand_on_hover: false, unknown: BTreeMap::new() }
    }
}

/// The config files that are there and were not read: `load` could neither read them as
/// settings nor move them aside (held open by another program, say). Such a file is still
/// all that is left of what the user had, so `save` must not write over it, whatever it is
/// given to write and however often it is tried. It is remembered by its path, and not in
/// the `Config` that `load` returns, because that one is replaced with every change.
static UNREAD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn unread() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    UNREAD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the file says, as JSON. A file that is there but cannot be read as settings is
/// moved aside (`set_aside`): the next save would otherwise write over whatever the user
/// had in it. One that cannot be moved either is remembered (`UNREAD`).
fn read(path: &Path) -> Option<Map<String, Value>> {
    use std::io::ErrorKind::{InvalidData, NotADirectory, NotFound};
    let mut text = std::fs::read_to_string(path);
    // A scanner or a sync client can hold the file for a moment. A file that was only busy
    // must not count as unreadable: the first save would write defaults over its settings.
    for _ in 0..4 {
        if matches!(&text, Err(e) if ![NotFound, NotADirectory, InvalidData].contains(&e.kind())) {
            std::thread::sleep(std::time::Duration::from_millis(50));
            text = std::fs::read_to_string(path);
        }
    }
    // (Windows PowerShell and Notepad can begin a UTF-8 file with a byte order mark)
    let text = text.map(|text| text.strip_prefix('\u{feff}').map(String::from).unwrap_or(text));
    unread().remove(path); // (what an earlier start left there may be gone, or mended)
    let why = match text {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(Value::Object(file)) => return Some(file),
            Ok(_) => "it does not hold settings".to_string(),
            Err(e) => e.to_string(),
        },
        Err(e) if [NotFound, NotADirectory].contains(&e.kind()) => return None,
        Err(e) => e.to_string(),
    };
    match set_aside(path) {
        Ok(aside) => log::warn!("config {} cannot be read ({why}): kept as {}, starting from defaults", path.display(), aside.display()),
        Err(e) => {
            log::warn!("config {} cannot be read ({why}) and cannot be moved aside ({e}): starting from defaults, and nothing is saved until it can be moved", path.display());
            unread().insert(path.to_path_buf());
        }
    }
    None
}

/// How many files that could not be read are kept beside the config file, at most. (With
/// every name taken the next such file stays where it is: see `UNREAD`.)
const KEPT: u32 = 100;

/// Moves the file out of the way, under the first name that nothing has yet:
/// `config.json.bad`, then `config.json.bad.2` and so on, so that a file kept earlier is
/// never replaced by a later one. Says which name it was.
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let name = |n: u32| path.with_extension(if n == 1 { "json.bad".to_string() } else { format!("json.bad.{n}") });
    // (whatever has the name, a folder or a link to nothing as well, is not written over;
    // and only "not found" says that nothing has it: any other error may hide a file)
    let is_free = |aside: &PathBuf| aside.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let free = (1..=KEPT).map(name).find(is_free);
    let aside = free.ok_or_else(|| std::io::Error::other(format!("none of the {KEPT} names it could be kept under is free")))?;
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

/// Whether two configs, as JSON, are the same but for the last bits of their numbers.
/// (serde_json does not read every number back exactly as it wrote it. Measured on two
/// million numbers from 0 to 1 that began as an f32, which is what a slider writes into a
/// module's option: one in ten came back one unit in the last place off.)
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| (a - b).abs() <= a.abs() * 1e-12),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same(a, b))),
        _ => a == b,
    }
}

/// The keys of a dotted path. What follows `hotkeys.` is one key: a module's action has a
/// dot in its id (`hotkeys.media.play`).
fn keys(path: &str) -> Vec<&str> {
    match path.strip_prefix("hotkeys.") {
        Some(action) if !action.is_empty() => vec!["hotkeys", action],
        _ => path.split('.').filter(|key| !key.is_empty()).collect(),
    }
}

/// The first `chars` characters of a text that came from outside, for an error that repeats it.
pub(crate) fn cut(text: &str, chars: usize) -> &str {
    text.char_indices().nth(chars).map_or(text, |(end, _)| &text[..end])
}

impl Config {
    /// Reads the file. Nothing in it stops the island from starting, and nothing in it
    /// costs more than it must: a value this build cannot take costs that one setting
    /// (logged), and a file that cannot be read as settings at all is moved aside, at once
    /// or, if it cannot be moved now, before the first [`save`](Self::save) to this path.
    pub fn load(path: &Path) -> Config {
        let mut config = Config::default();
        if let Some(file) = read(path) {
            config.take(&mut Vec::new(), Value::Object(file));
        }
        config
    }

    /// Takes `value` in at `keys`. Where it is refused its parts are tried one by one,
    /// so that one bad value costs one setting and not the file.
    fn take(&mut self, keys: &mut Vec<String>, value: Value) {
        match (self.with(keys, value.clone()), value) {
            (Ok(next), _) => *self = next,
            (Err(_), Value::Object(parts)) => {
                for (key, part) in parts {
                    keys.push(key);
                    self.take(keys, part);
                    keys.pop();
                }
            }
            (Err(why), _) => log::warn!("config: {} cannot be used ({why}), its default stands", keys.join(".")),
        }
    }

    /// This config with `value` at `keys`, if that is a config that can be saved and read again.
    fn with(&self, keys: &[impl AsRef<str>], value: Value) -> Result<Config, String> {
        let mut root = serde_json::to_value(self).map_err(|e| e.to_string())?;
        let mut at = &mut root;
        for key in keys {
            if at.is_null() {
                *at = Value::Object(Default::default()); // a module that has no entry yet
            }
            let Some(object) = at.as_object_mut() else { return Err("no such setting".into()) };
            at = object.entry(key.as_ref()).or_insert(Value::Null);
        }
        *at = value;
        let next: Config = serde_json::from_value(root).map_err(|e| e.to_string())?;
        // A number too large for its field is infinite here and `null` in the file, which
        // the next start cannot read: what does not come back from the file is no setting.
        let json = |config: &Config| serde_json::to_value(config).unwrap_or_default();
        let read = serde_json::to_string(&next).ok().and_then(|text| serde_json::from_str::<Config>(&text).ok());
        match read {
            Some(read) if same(&json(&read), &json(&next)) => Ok(next),
            _ => Err("this value cannot be saved".into()),
        }
    }

    /// Writes via a temp file and rename, so a crash mid-write cannot leave a half file.
    /// A file that `load` had to leave where it was, unread, is moved aside first; for as
    /// long as that cannot be done this fails and writes nothing.
    // shortcut: this runs on the island's thread, and `sync_all` waits for the disk: a slow
    // one can hold up a frame of an animation that is under way. Hand the text to a helper
    // thread (the newest wins, `quit` waits for it) if a save is ever seen to stutter.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        // (unless the file is gone since: then there is nothing to keep)
        if unread().contains(path) && path.try_exists().unwrap_or(true) {
            let stuck = |e: std::io::Error| std::io::Error::new(e.kind(), format!("the file there was not read and cannot be moved aside ({e})"));
            let aside = set_aside(path).map_err(stuck)?;
            log::warn!("config {} was not read: kept as {}", path.display(), aside.display());
        }
        unread().remove(path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        // On the disk before it takes the old file's place: after a power cut the name
        // must not be left pointing at a file whose content never arrived.
        file.sync_all()?;
        drop(file);
        std::fs::rename(tmp, path)
    }

    /// The settings for one module (defaults if it has no entry).
    pub fn module(&self, id: &str) -> ModuleConfig {
        self.modules.get(id).cloned().unwrap_or_default()
    }

    /// The value at a dotted path such as `appearance.scale` or `modules.clock.seconds`,
    /// as it is written in the file. The empty path is the whole config. None if nothing is there.
    pub fn get_path(&self, path: &str) -> Option<Value> {
        let mut at = serde_json::to_value(self).ok()?;
        for key in keys(path) {
            at = at.as_object_mut()?.remove(key)?;
        }
        Some(at)
    }

    /// Sets the value at a dotted path. If the path names no setting, or the value is not
    /// one that setting can take, nothing changes and the reason comes back.
    pub fn set_path(&mut self, path: &str, value: Value) -> Result<(), String> {
        // (`why` can quote the value)
        let next = self.with(&keys(path), value).map_err(|why| format!("{}: {}", cut(path, 64), cut(&why, 200)))?;
        // What this build does not know is kept when a config is read, so a made-up path gets this far.
        let made_up = |(new, old): (&BTreeMap<String, Value>, &BTreeMap<String, Value>)| new.keys().any(|key| !old.contains_key(key));
        if next.unknowns().into_iter().zip(self.unknowns()).any(made_up) {
            return Err(format!("{}: no such setting", cut(path, 64)));
        }
        *self = next;
        Ok(())
    }

    /// What the file held that this build does not know, section by section.
    fn unknowns(&self) -> [&BTreeMap<String, Value>; 4] {
        [&self.unknown, &self.placement.unknown, &self.appearance.unknown, &self.behavior.unknown]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_partial_files_fill_in_defaults() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Config::default());
        assert!(c.behavior.hide_in_fullscreen);

        let c: Config = serde_json::from_str(r#"{"placement":{"edge":"bottom"},"unknown":1}"#).unwrap();
        assert_eq!(c.placement.edge, VEdge::Bottom);
        assert_eq!(c.placement.align, HAlign::Center);
    }

    #[test]
    fn module_options_sit_flat_next_to_enabled() {
        let c: Config =
            serde_json::from_str(r#"{"modules":{"media":{"enabled":false,"visualizer":true,"bars":12}}}"#).unwrap();
        let m = c.module("media");
        assert_eq!(m.enabled, Some(false));
        assert!(m.bool("visualizer", false));
        assert_eq!(m.f32("bars", 6.0), 12.0);
        assert_eq!(m.str("missing", "x"), "x");
        assert_eq!(c.module("nope"), ModuleConfig::default());
    }

    #[test]
    fn paths_read_and_write_single_settings() {
        use serde_json::json;
        let mut c = Config::default();
        assert_eq!(c.get_path("appearance.scale"), Some(json!(1.0)));
        assert_eq!(c.get_path("placement.edge"), Some(json!("top")));
        assert_eq!(c.get_path("modules.clock.seconds"), None);
        assert_eq!(c.get_path(""), serde_json::to_value(&c).ok());

        c.set_path("appearance.scale", json!(1.5)).unwrap();
        c.set_path("placement.edge", json!("bottom")).unwrap();
        c.set_path("behavior.expand_on_hover", json!(true)).unwrap();
        c.set_path("modules.clock.seconds", json!(true)).unwrap();
        c.set_path("modules.media.enabled", json!(false)).unwrap();
        c.set_path("hotkeys.toggle", json!("Ctrl+Alt+Space")).unwrap();
        assert_eq!((c.appearance.scale, c.placement.edge, c.behavior.expand_on_hover), (1.5, VEdge::Bottom, true));
        assert!(c.module("clock").bool("seconds", false));
        assert_eq!(c.module("media").enabled, Some(false));
        assert_eq!(c.get_path("hotkeys.toggle"), Some(json!("Ctrl+Alt+Space")));
        // a module's action has a dot in its id: what follows `hotkeys.` is one key
        c.set_path("hotkeys.media.play", json!("Ctrl+Alt+P")).unwrap();
        assert_eq!((c.hotkeys["media.play"].as_str(), c.get_path("hotkeys.media.play")), ("Ctrl+Alt+P", Some(json!("Ctrl+Alt+P"))));
        c.set_path("modules.media.enabled", Value::Null).unwrap();
        assert_eq!(c.module("media").enabled, None, "null puts a module back on its default");

        let before = c.clone();
        for (path, value) in [
            ("appearance.nope", json!(1)),
            ("nope", json!(1)),
            ("placement.edge", json!("sideways")),
            ("appearance.scale", json!("big")),
            ("appearance.scale.x", json!(1)),
            ("modules", json!(3)),
            ("", json!([1, 2])),
        ] {
            assert!(c.set_path(path, value).is_err(), "{path} should be refused");
            assert_eq!(c, before, "a refused change leaves the config alone");
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = std::env::temp_dir().join(format!("isle-config-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut c = Config::default();
        c.hotkeys.insert("toggle".into(), "Ctrl+Alt+Space".into());
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path), c);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A config file with this content in a folder of its own, which the caller removes.
    fn file(name: &str, content: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("isle-config-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), content).unwrap();
        dir.join("config.json")
    }

    /// `Set-Content -Encoding UTF8` in Windows PowerShell and Notepad's "UTF-8 with BOM" write one.
    #[test]
    fn a_file_with_a_byte_order_mark_is_read() {
        let path = file("bom", "\u{feff}{ \"appearance\": { \"scale\": 1.5 } }");
        assert_eq!(Config::load(&path).appearance.scale, 1.5);
        assert!(path.exists() && !path.with_extension("json.bad").exists());
        // one mark, at the very start; a UTF-16 file stays unreadable
        for broken in [&b"\xEF\xBB\xBF\xEF\xBB\xBF{}"[..], &b"\xFF\xFE{\0}\0"[..]] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(Config::load(&path), Config::default());
            assert!(!path.exists(), "set aside");
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_aside_and_not_written_over() {
        let aside = |path: &Path| std::fs::read_to_string(path.with_extension("json.bad")).ok();
        for (name, broken) in [("cut", "{ \"appearance\": { \"scale\": 1.5"), ("list", "[1, 2]"), ("empty", ""), ("bytes", "\u{0}\u{1}")] {
            let path = file(name, broken);
            assert_eq!(Config::load(&path), Config::default(), "{name}: the island starts all the same");
            assert_eq!(aside(&path).as_deref(), Some(broken), "{name}: what the user had is still there to be mended");
            assert!(!path.exists(), "{name}: and it was moved, so nothing can write over it");
            // the first change is then a fresh file beside it
            let mut changed = Config::default();
            changed.appearance.reduce_motion = true;
            changed.save(&path).unwrap();
            assert_eq!((Config::load(&path), aside(&path).as_deref()), (changed, Some(broken)), "{name}");
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
        // no file at all is not a broken one
        let path = file("none", "");
        std::fs::remove_file(&path).unwrap();
        assert_eq!((Config::load(&path), aside(&path)), (Config::default(), None));
        // and what is there but cannot even be opened as a file is out of the way too
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), "kept").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        assert_eq!(std::fs::read_to_string(path.with_extension("json.bad").join("inside")).ok().as_deref(), Some("kept"));
        Config::default().save(&path).unwrap();
        assert!(path.is_file());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// A hand edit breaks the file, and the fresh file after it is broken again before the
    /// first one was rescued: the first held the most, and it is still there.
    #[test]
    fn each_file_that_cannot_be_read_is_kept_under_a_name_of_its_own() {
        let path = file("twice", "the first, with the most in it {");
        let kept = |n: &str| std::fs::read_to_string(path.with_extension(format!("json.bad{n}"))).ok();
        crate::sim::complaints::count(); // (the log is listened to from here on)
        let said = || crate::sim::complaints::last();
        assert_eq!(Config::load(&path), Config::default());
        assert_eq!(kept("").as_deref(), Some("the first, with the most in it {"));
        assert!(said().contains(&format!("kept as {},", path.with_extension("json.bad").display())), "the log says where it is: {}", said());

        for (n, broken) in [(".2", "the second {"), (".3", "[\"the third\"]")] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(Config::load(&path), Config::default());
            assert_eq!(kept(n).as_deref(), Some(broken), "{n}: under the next name that is free");
            assert_eq!(kept("").as_deref(), Some("the first, with the most in it {"), "{n}: and the first one kept is still there");
            assert!(!path.exists() && said().contains(&format!("kept as {},", path.with_extension(format!("json.bad{n}")).display())), "{n}: {}", said());
        }
        assert_eq!(kept(".2").as_deref(), Some("the second {"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();

        // A name that anything at all has is not free. A folder, say: a file cannot be moved
        // onto one, so a file that was sent there would stay where it is, for the first
        // save to write over.
        let path = file("folder", "what the user had {");
        std::fs::create_dir(path.with_extension("json.bad")).unwrap();
        assert_eq!(Config::load(&path), Config::default());
        assert_eq!(std::fs::read_to_string(path.with_extension("json.bad.2")).ok().as_deref(), Some("what the user had {"));
        assert!(!path.exists() && path.with_extension("json.bad").is_dir());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The file can be neither read nor moved when the island starts. It is still all that
    /// is left of what the user had, and no save may write over it, however often it is tried.
    #[test]
    fn a_file_that_was_neither_read_nor_moved_is_not_written_over() {
        let path = file("stuck", "what the user had {");
        // nowhere to keep it: every name it could get is taken
        let name = |n: u32| path.with_extension(if n == 1 { "json.bad".to_string() } else { format!("json.bad.{n}") });
        (1..=KEPT).for_each(|n| std::fs::write(name(n), "kept earlier").unwrap());
        assert_eq!(Config::load(&path), Config::default(), "the island starts all the same");
        let there = || std::fs::read_to_string(&path).ok();
        assert_eq!(there().as_deref(), Some("what the user had {"), "and the file stays where it is");

        let mut changed = Config::default();
        changed.appearance.reduce_motion = true;
        for attempt in 0..3 {
            let refused = changed.save(&path).expect_err("nothing is written while the file cannot be moved");
            assert!(refused.to_string().contains("was not read"), "attempt {attempt}: the error says why, for the log: {refused}");
            assert_eq!(there().as_deref(), Some("what the user had {"), "attempt {attempt}: the island tries again every few seconds");
        }
        assert!((1..=KEPT).all(|n| std::fs::read_to_string(name(n)).unwrap() == "kept earlier"), "nor over anything kept earlier");
        // a name comes free: the next try moves the file there, and then writes
        std::fs::remove_file(name(7)).unwrap();
        crate::sim::complaints::count();
        changed.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(name(7)).ok().as_deref(), Some("what the user had {"));
        assert!(crate::sim::complaints::last().contains(&format!("kept as {}", name(7).display())), "{}", crate::sim::complaints::last());
        assert_eq!(Config::load(&path), changed);
        // from here on the file is the island's own, and a save replaces it as ever
        Config::default().save(&path).unwrap();
        assert_eq!((Config::load(&path), std::fs::read_dir(path.parent().unwrap()).unwrap().count()), (Config::default(), KEPT as usize + 1));

        // A file that was left like that and is gone by the first save is nobody's to keep,
        // and one that could be read at the next start is not kept either.
        for mended in [false, true] {
            std::fs::write(&path, "broken again {").unwrap();
            assert_eq!(Config::load(&path), Config::default());
            assert!(changed.save(&path).is_err(), "mended {mended}: left where it is, as before");
            if mended {
                std::fs::write(&path, "{}").unwrap();
                assert_eq!(Config::load(&path), Config::default(), "the island starts again, and reads it");
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            changed.save(&path).unwrap();
            assert_eq!((Config::load(&path), std::fs::read_dir(path.parent().unwrap()).unwrap().count()), (changed.clone(), KEPT as usize + 1), "mended {mended}");
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The case this is for, on the system where it happens: another program (a scanner, a
    /// sync client) has the file open when the island starts, and shares it with nobody.
    #[cfg(windows)]
    #[test]
    fn a_good_file_that_another_program_holds_at_the_start_is_not_lost() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut good = Config::default();
        good.appearance.scale = 1.5;
        let path = file("held", &serde_json::to_string(&good).unwrap());
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert_eq!(Config::load(&path), Config::default(), "it can be neither read nor moved: the island starts from defaults");
        let mut changed = Config::default();
        changed.appearance.reduce_motion = true;
        assert!(changed.save(&path).is_err(), "and writes nothing while the file is held");
        drop(held);
        // the file is free: the next try keeps it aside, and only then writes
        changed.save(&path).unwrap();
        assert_eq!(Config::load(&path), changed);
        assert_eq!(Config::load(&path.with_extension("json.bad")), good, "what the user had is beside it, whole");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn one_bad_value_costs_one_setting() {
        // a wrong type, a null number, a word this build does not know, a number no f32 holds, and so on
        let path = file(
            "one-bad",
            r#"{
                "placement": { "edge": "bottom", "align": "sideways", "offset_x": null, "offset_y": 12, "taskbar": { "mode": "over" } },
                "appearance": { "scale": 1e40, "idle": "pill", "reduce_motion": "yes" },
                "behavior": 7,
                "modules": { "clock": { "enabled": "on", "seconds": true }, "media": { "enabled": false, "bars": 12 }, "volume": 3 },
                "hotkeys": { "toggle": "Ctrl+Alt+Space", "home": 5 }
            }"#,
        );
        let mut expected = Config::default();
        expected.placement.edge = VEdge::Bottom;
        expected.placement.offset_y = 12.0;
        expected.appearance.idle = IdleStyle::Pill;
        expected.modules.entry("clock".into()).or_default().options.insert("seconds".into(), true.into());
        expected.modules.insert("media".into(), ModuleConfig { enabled: Some(false), options: [("bars".to_string(), 12.into())].into() });
        expected.hotkeys.insert("toggle".into(), "Ctrl+Alt+Space".into());
        let loaded = Config::load(&path);
        assert_eq!(loaded, expected, "everything that can be used is used");
        assert!(path.exists() && !path.with_extension("json.bad").exists(), "a file that can be read stays where it is");
        // and what was loaded is a config that can be saved and read again
        loaded.save(&path).unwrap();
        assert_eq!(Config::load(&path), expected);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_opacity_out_of_range_is_read_as_the_nearest_one_that_is() {
        use serde_json::json;
        // (1e40 is infinite as an f32)
        for (written, read) in [("0.1", 0.4), ("-3", 0.4), ("0.4", 0.4), ("0.55", 0.55), ("7", 1.0), ("1e40", 1.0), ("\"x\"", 1.0), ("null", 1.0)] {
            let path = file("opacity", &format!(r#"{{ "appearance": {{ "opacity": {written}, "scale": 1.5 }} }}"#));
            let config = Config::load(&path);
            assert_eq!((config.appearance.opacity, config.appearance.scale), (read, 1.5), "{written}");
            assert!(path.exists() && !path.with_extension("json.bad").exists(), "{written}: the file stays where it is");
            config.save(&path).unwrap();
            assert_eq!(Config::load(&path), config, "{written}");
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
        let mut c = Config::default();
        assert_eq!(c.appearance.opacity, 1.0);
        c.set_path("appearance.opacity", json!(0.1)).unwrap();
        assert_eq!(c.appearance.opacity, 0.4, "a request is read as the file is");
        assert!(c.set_path("appearance.opacity", json!("x")).is_err());
    }

    #[test]
    fn what_this_build_does_not_know_survives_a_save() {
        let newer = r#"{
            "placement": { "edge": "bottom", "corner": "left" },
            "appearance": { "glow": { "color": "amber", "width": 2 }, "scale": 1.25 },
            "behavior": { "expand_on_hover": true, "haptics": true },
            "modules": { "clock": { "seconds": true, "blink": false } },
            "hotkeys": { "toggle": "Ctrl+Alt+Space", "future.action": "Ctrl+Alt+F" },
            "profiles": ["work", "play"],
            "version": 7
        }"#;
        let path = file("newer", newer);
        let mut config = Config::load(&path);
        assert_eq!((config.placement.edge, config.appearance.scale, config.behavior.expand_on_hover), (VEdge::Bottom, 1.25, true));
        // a setting changes and the file is written again
        config.set_path("appearance.scale", 1.5.into()).unwrap();
        config.set_path("modules.clock.seconds", false.into()).unwrap();
        config.save(&path).unwrap();
        let (was, saved): (Value, Value) = (serde_json::from_str(newer).unwrap(), serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap());
        for unknown in ["/placement/corner", "/appearance/glow", "/behavior/haptics", "/modules/clock/blink", "/hotkeys/future.action", "/profiles", "/version"] {
            assert!(was.pointer(unknown).is_some() && saved.pointer(unknown) == was.pointer(unknown), "{unknown} is {:?} now", saved.pointer(unknown));
        }
        let now = |known: &str| saved.pointer(known).cloned().unwrap_or_default();
        assert_eq!((now("/appearance/scale"), now("/modules/clock/seconds"), now("/placement/edge")), (1.5.into(), false.into(), "bottom".into()));
        assert_eq!(Config::load(&path), config);
        // it can be read, but it is not a setting of this build: nothing new can be made up
        assert_eq!(config.get_path("behavior.haptics"), Some(true.into()));
        assert_eq!(config.set_path("behavior.rumble", true.into()), Err("behavior.rumble: no such setting".into()));
        // a whole section can still be set, and then holds what it was given
        config.set_path("behavior", serde_json::json!({ "expand_on_hover": false })).unwrap();
        assert_eq!(config.behavior, Behavior::default());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_value_that_would_not_come_back_from_the_file_is_refused() {
        use serde_json::json;
        let mut c = Config::default();
        c.set_path("appearance.scale", json!(1.25)).unwrap();
        let before = c.clone();
        // too large for an f32: it would be infinite here, `null` in the file, and unreadable at the next start
        for (path, value) in [("appearance.scale", json!(1e40)), ("placement.offset_x", json!(-1e39)), ("placement", json!({ "offset_y": 1e300 }))] {
            assert_eq!(c.set_path(path, value), Err(format!("{path}: this value cannot be saved")));
            assert_eq!(c, before, "{path}: refused, so nothing changed");
        }
        // and the settings after it still work
        c.set_path("placement.offset_x", json!(3e38)).unwrap();
        c.set_path("appearance.scale", json!(2)).unwrap();
        assert_eq!((c.placement.offset_x, c.appearance.scale), (3e38, 2.0));
        // A module's own numbers are whatever they are, to the last digit and beyond an f32.
        // (The first is one that serde_json reads back a last bit off: that does not make
        // it a value that cannot be saved.)
        for number in [1.0715660391465826e-75, 0.1_f32 as f64, 0.30000000000000004, 1e40, -7.25e-300] {
            c.set_path("modules.media.level", json!(number)).unwrap();
            assert_eq!(c.module("media").options["level"], json!(number));
        }
        let text = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().appearance.scale, 2.0);
    }
}

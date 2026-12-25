//! Shelf: files parked by drag and drop.
//!
//! It holds paths, never files: nothing here reads, copies, moves or deletes what a path
//! points to. "Remove" and "Clear" forget paths, and so does opening the shelf for files
//! that are gone.

use super::state::StateFile;
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{rect, size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, TextStyle, Weight};
use crate::sim::Sim;
use crate::sys::{Command, DragEvent, DragKind, SysEvent};
use crate::ui::{Ui, THEME};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

static META: ModuleMeta = ModuleMeta {
    id: "shelf",
    name: "Shelf",
    about: "Files you parked by dropping them on the island.",
    icon: Icon::Files,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Shelf::with(is_gone))
}

const DROP_HINT: &str = "Drop to hold";
/// A drag ends with a leave or a drop. This only keeps the hint's end finite.
const LONGEST_DRAG: f64 = 3600.0;
/// What the shelf holds at most, so that a doctored state file costs little: this many paths,
/// each at most as long as Windows allows. (The 4 MB a state file can have leave over 800 bytes for each path.)
const MOST_PATHS: usize = 5_000;
const LONGEST_PATH: usize = 32_767;
/// Threads that look for the files, and how often the open view asks whether they have finished.
const CHECKERS: usize = 8;
const ASK_EVERY: f64 = 0.1;

/// The open view: a header, a grid of files, and a line about the file under the pointer.
const COLUMNS: usize = 3;
const TILE: Size = size(112.0, 92.0);
const GAP: f32 = 12.0;
const HEADER: f32 = 32.0;
const FOOTER: f32 = 18.0;
/// More rows than this scroll; the cut one shows that there are more.
const MOST_ROWS: f32 = 3.4;
/// Where the grid would be, when a line of text stands there instead.
const MESSAGE: f32 = 72.0;

struct Shelf {
    /// In the order they were dropped.
    paths: Vec<String>,
    file: StateFile,
    /// When the shelf last went from empty to holding something.
    since: f64,
    /// When the drag that is over the island now came in.
    over: Option<f64>,
    /// The files were looked for since the view opened. A cell, because `activities` is
    /// where the module hears that the view has closed.
    checked: Cell<bool>,
    /// The search for files that are gone, while it runs. It can outlive the view.
    check: Option<Check>,
    /// Whether there is nothing at a path. A field, so that tests can play a slow disk.
    gone: fn(&str) -> bool,
}

impl Shelf {
    fn with(gone: fn(&str) -> bool) -> Shelf {
        Shelf { paths: Vec::new(), file: StateFile::new("shelf.json"), since: 0.0, over: None, checked: Cell::new(false), check: None, gone }
    }

    /// Adds the paths that are not on the shelf yet. True if there were any.
    /// Never asks the disk. Two paths that differ in case stay two: on some folders they are.
    fn add(&mut self, paths: &[String], now: f64) -> bool {
        let before = self.paths.len();
        let mut held: HashSet<String> = self.paths.iter().map(|path| key(path)).collect();
        for path in paths.iter().filter(|path| (1..=LONGEST_PATH).contains(&path.len())) {
            if self.paths.len() == MOST_PATHS {
                log::warn!("the shelf is full: it holds {MOST_PATHS} files");
                break;
            }
            if held.insert(key(path)) {
                self.paths.push(path.clone());
            }
        }
        if before == 0 {
            self.since = now;
        }
        self.paths.len() > before
    }

    /// Keeps the paths for the next launch.
    fn save(&mut self, cx: &Cx) {
        self.file.save(cx.data_dir, &self.paths);
    }

    fn status(&self) -> String {
        match self.paths.len() {
            _ if self.over.is_some() => DROP_HINT.into(),
            0 => "Empty".into(),
            1 => "1 file".into(),
            n => format!("{n} files"),
        }
    }

    /// The icon and text of the pill for one of the two activities.
    fn pill(&self, key: &str) -> (Icon, String) {
        match key {
            "drop" => (Icon::ArrowDownToLine, DROP_HINT.into()),
            _ => (Icon::Files, self.status()),
        }
    }

    /// Once per opening, looks for files that are gone, and forgets those found so far. The
    /// disk is asked on other threads: a share that is offline can take many seconds to answer.
    fn forget_gone(&mut self, ui: &mut Ui) {
        // (a check from an earlier opening ends first, so there is never more than one)
        if self.check.is_none() && !self.checked.replace(true) {
            self.check = Some(Check::start(self.paths.clone(), self.gone));
        }
        let Some(check) = &mut self.check else { return };
        let mut gone = HashSet::new();
        let finished = loop {
            match check.gone.try_recv() {
                Ok(path) if check.asked.contains(&path) => _ = gone.insert(path),
                Ok(_) => {}
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if finished {
            self.check = None;
        }
        if !finished || !self.checked.get() {
            ui.wake_in(ASK_EVERY);
        }
        if !gone.is_empty() {
            self.paths.retain(|path| !gone.contains(path));
            self.save(&ui.cx);
            ui.request_frame(); // the view was measured with them
        }
    }

    fn draw_view(&mut self, ui: &mut Ui) {
        self.forget_gone(ui);
        let body = ui.rect().inset(THEME.pad_panel);
        let (header, body) = body.split_top(HEADER);
        ui.label(header, "Shelf", &THEME.primary(THEME.large));
        if !self.paths.is_empty() && ui.button("clear", header.split_right(64.0).1, "Clear") {
            self.paths.clear();
            self.save(&ui.cx);
            ui.request_frame();
        }
        if self.over.is_some() || self.paths.is_empty() {
            let (text, style) = match self.over {
                Some(_) => (DROP_HINT, THEME.primary(THEME.title)),
                None => ("Drag files here to hold them", THEME.secondary(THEME.body)),
            };
            ui.label_in(body, text, Align::Center, &style);
            return;
        }

        let (body, footer) = body.split_bottom(FOOTER);
        let grid = Rect { y: body.y + GAP, h: body.h - 2.0 * GAP, ..body };
        let (mut pointed, mut removed) = (None, None);
        // (wider than the tiles, so that the scroll thumb runs beside them)
        ui.scroll("files", Rect { w: grid.w + 10.0, ..grid }, grid_height(self.paths.len().div_ceil(COLUMNS) as f32), |ui| {
            let (left, top) = (ui.rect().x, ui.rect().y);
            let pitch = TILE.h + GAP;
            // only the rows in sight, and one more either way for Tab to go on to: a shelf can hold thousands
            let first = (((grid.y - top) / pitch).max(0.0) as usize).saturating_sub(1) * COLUMNS;
            let last = (((grid.bottom() - top) / pitch).ceil().max(0.0) as usize + 1) * COLUMNS;
            for (i, path) in self.paths.iter().enumerate().take(last).skip(first) {
                let x = left + (i % COLUMNS) as f32 * (TILE.w + GAP);
                let tile = rect(x, top + (i / COLUMNS) as f32 * pitch, TILE.w, TILE.h);
                if ui.hovered(tile) {
                    pointed = Some(i);
                }
                ui.scope(path, |ui| {
                    if draw_file(ui, path, tile) {
                        removed = Some(i);
                    }
                });
            }
        });
        match pointed.map(|i| split(&self.paths[i])) {
            Some((folder, name)) => {
                // the whole name, and which of two files with the same name this is
                let folder = shown(split(folder).1);
                let style = THEME.secondary(THEME.small);
                let width = ui.measure(&folder, &style).w.min(120.0);
                let (left, right) = footer.split_right(width);
                ui.label_in(right, &folder, Align::Right, &style);
                ui.marquee("name", Rect { w: left.w - GAP, ..left }, &shown(name), &TextStyle::new(THEME.small, Weight::Regular, THEME.ink));
            }
            None => _ = ui.label(footer, "Click a file to open it, or drag it out", &THEME.secondary(THEME.small)),
        }
        if let Some(i) = removed {
            self.paths.remove(i);
            self.save(&ui.cx);
            ui.request_frame();
        }
    }
}

/// One file of the grid. True when the user removes it from the shelf.
fn draw_file(ui: &mut Ui, path: &str, tile: Rect) -> bool {
    let hovered = ui.hovered(tile);
    ui.canvas().fill_rrect(tile, THEME.radius, if hovered { THEME.tile_hover } else { THEME.tile });
    let icon = rect(tile.x + (tile.w - 26.0) / 2.0, tile.y + 13.0, 26.0, 26.0);
    let name = shown(split(path).1);
    ui.icon(icon, icon_for(&name), THEME.ink);
    let text = Rect { y: tile.y + 48.0, h: 36.0, ..tile.inset_xy(8.0, 0.0) };
    ui.canvas().text_wrapped(&name, text, Align::Center, 2, &TextStyle::new(THEME.small, Weight::Regular, THEME.ink));
    if hovered {
        let button = |x| rect(x, tile.y + 4.0, 28.0, 28.0);
        if ui.icon_button("reveal", button(tile.x + 4.0), Icon::Folder) {
            ui.send(Command::RevealPath(path.into()));
        }
        if ui.icon_button("remove", button(tile.right() - 32.0), Icon::X) {
            return true;
        }
    }
    let file = ui.interact("file", tile);
    if file.dragged {
        ui.send(Command::StartDrag(vec![path.into()]));
    } else if file.clicked {
        ui.send(Command::OpenPath(path.into()));
    }
    false
}

fn grid_height(rows: f32) -> f32 {
    rows * (TILE.h + GAP) - GAP
}

/// What two spellings of one path have in common. Only the drive letter: some apps write it
/// small, and its case never means anything.
fn key(path: &str) -> String {
    let mut key = path.to_owned();
    if let (Some(drive), Some(b':')) = (key.get_mut(..1), path.as_bytes().get(1)) {
        drive.make_ascii_uppercase();
    }
    key
}

/// Whether a file is gone, rather than out of reach for now.
fn is_gone(path: &str) -> bool {
    let Err(e) = std::fs::metadata(path) else { return false };
    // the drive or share: `C:\`, `\\server\share\`
    let root = Path::new(path).ancestors().last();
    means_gone(e.raw_os_error(), root.is_some_and(|root| root.metadata().is_ok()))
}

/// `error` is what the system said about the file (None: it is there, or it was no system
/// error). By number, because `ErrorKind::NotFound` also covers shares and drives that are
/// offline. And those can answer "path not found" (3) as well, so their root has to be there.
fn means_gone(error: Option<i32>, root_answers: bool) -> bool {
    matches!(error, Some(2 | 3)) && root_answers
}

/// A search for files that are gone, on threads of its own.
struct Check {
    /// The paths it was started for, but for those that were dropped again since.
    asked: HashSet<String>,
    /// Those that are gone, as they are found. Disconnected when the search is over.
    gone: Receiver<String>,
}

impl Check {
    // shortcut: CHECKERS paths that all hang hold up the rest until Windows gives up on them;
    // needs a queue per drive or share if that is ever seen.
    fn start(paths: Vec<String>, gone: fn(&str) -> bool) -> Check {
        let (found, answers) = mpsc::channel();
        let asked = paths.iter().cloned().collect();
        let threads = paths.len().min(CHECKERS);
        let queue = Arc::new(Mutex::new(paths.into_iter()));
        for _ in 0..threads {
            let (found, queue) = (found.clone(), queue.clone());
            let next = move || queue.lock().ok()?.next();
            let look = move || {
                while let Some(path) = next() {
                    if gone(&path) && found.send(path).is_err() {
                        return;
                    }
                }
            };
            if let Err(e) = std::thread::Builder::new().name("isle-shelf".into()).spawn(look) {
                log::warn!("cannot check the files on the shelf: {e}");
            }
        }
        Check { asked, gone: answers }
    }
}

/// A path as its folder and its last part. By hand, because these are Windows paths
/// wherever the core runs.
fn split(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches(['\\', '/']);
    path.rsplit_once(['\\', '/']).unwrap_or(("", path))
}

/// A name as it may be drawn: without the invisible marks that reorder text, which can make
/// `gpj.exe` read as `exe.jpg`.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect()
}

fn icon_for(name: &str) -> Icon {
    match name.rsplit_once('.').map(|(_, kind)| kind.to_ascii_lowercase()).as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "heic") => Icon::Image,
        Some("mp3" | "wav" | "flac" | "ogg" | "m4a") => Icon::Music,
        Some("mp4" | "mkv" | "mov" | "avi" | "webm") => Icon::Video,
        Some("zip" | "7z" | "rar" | "tar" | "gz") => Icon::Package,
        _ => Icon::File,
    }
}

impl Module for Shelf {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        let paths: Vec<String> = self.file.load(cx.data_dir);
        self.add(&paths, cx.now);
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Drag(drag) => {
                self.over = match drag.kind {
                    DragKind::Enter | DragKind::Over => self.over.or(Some(cx.now)),
                    DragKind::Leave | DragKind::Drop => None,
                };
                if drag.kind == DragKind::Drop {
                    if let Some(check) = &mut self.check {
                        // it may have looked before these were there
                        drag.paths.iter().for_each(|path| _ = check.asked.remove(path));
                    }
                    if self.add(&drag.paths, cx.now) {
                        self.save(cx);
                    }
                }
            }
            SysEvent::DragFinished(_) => self.over = None,
            _ => {}
        }
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        if cx.view.is_none() {
            self.checked.set(false);
        }
        if let Some(since) = self.over {
            out.push(Activity::transient("drop", 120, since, since + LONGEST_DRAG).expandable());
        }
        if !self.paths.is_empty() {
            out.push(Activity::live("shelf", 20, self.since).expandable());
        }
    }

    fn measure(&self, key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Compact => {
                let text = gfx.measure(&self.pill(key).1, &THEME.primary(THEME.body)).w;
                size(16.0 + 8.0 + text + 2.0 * THEME.pad_pill, presentation.default_size().h)
            }
            Presentation::Expanded => {
                let content = match self.paths.len() {
                    0 => MESSAGE,
                    n => 2.0 * GAP + FOOTER + grid_height((n.div_ceil(COLUMNS) as f32).min(MOST_ROWS)),
                };
                let width = COLUMNS as f32 * (TILE.w + GAP) - GAP;
                size(width + 2.0 * THEME.pad_panel, HEADER + content + 2.0 * THEME.pad_panel)
            }
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        match presentation {
            Presentation::Expanded => self.draw_view(ui),
            Presentation::Minimal => ui.icon(ui.rect().inset(9.0), Icon::Files, THEME.ink),
            _ => {
                let (icon, text) = self.pill(key);
                let style = THEME.primary(THEME.body);
                let width = 16.0 + 8.0 + ui.measure(&text, &style).w;
                // centered, for the narrowest pill is wider than "1 file"
                let row = Rect::from_center(ui.rect().center(), size(width, 16.0));
                let (left, right) = row.split_left(24.0);
                ui.icon(Rect { w: 16.0, ..left }, icon, THEME.ink);
                ui.label(right, &text, &style);
            }
        }
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        let rect = ui.rect();
        if ui.tile("tile", rect).clicked {
            ui.open("");
        }
        let (top, bottom) = rect.inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(26.0);
        ui.icon(Rect { w: 18.0, ..icon }, Icon::Files, THEME.ink);
        ui.label(name, "Shelf", &THEME.primary(THEME.body));
        ui.label(bottom, &self.status(), &THEME.secondary(THEME.small));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("pill", pill_scenario), ("view", view_scenario), ("names", names_scenario), ("home", home_scenario)]
    }
}

/// Empty files in a folder of their own, gone again at the end: opening the shelf looks for
/// its files, so scenarios and tests need real ones.
struct Files(PathBuf);

impl Files {
    fn new() -> Files {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Files(std::env::temp_dir().join(format!("isle-shelf-{}-{count}", std::process::id())))
    }

    fn add(&self, folder: &str, name: &str) -> String {
        let path = self.0.join(folder).join(name);
        let made = std::fs::create_dir_all(self.0.join(folder)).and_then(|()| std::fs::write(&path, ""));
        if let Err(e) = made {
            log::warn!("cannot make a file for a scenario: {e}");
        }
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn drag(sim: &mut Sim, kind: DragKind, paths: &[String]) {
    let pos = sim.pill_center();
    sim.send(SysEvent::Drag(DragEvent { kind, pos, paths: paths.to_vec() }));
}

fn drop_files(sim: &mut Sim, paths: &[String]) {
    drag(sim, DragKind::Enter, paths);
    drag(sim, DragKind::Drop, paths);
}

/// A point in the open view, from its top-left corner.
fn in_view(sim: &mut Sim, x: f32, y: f32) -> (f32, f32) {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    (of("x") + x, of("y") + y)
}

fn pill_scenario(sim: &mut Sim) {
    let paths = |n: usize| (0..n).map(|i| format!(r"C:\Users\someone\{i}.txt")).collect::<Vec<_>>();
    sim.run(0.5);
    drag(sim, DragKind::Enter, &paths(1));
    sim.sequence("a drag comes in", 0.6, 3);
    drag(sim, DragKind::Drop, &paths(1));
    sim.sequence("dropped", 0.6, 3);
    drop_files(sim, &paths(12));
    sim.run(0.6);
    sim.snap("twelve");
    sim.enable("demo");
    sim.ipc("demo", "start", serde_json::json!({ "key": "a", "title": "Copying", "progress": 0.4 }));
    sim.run(1.0);
    sim.snap("as the bubble");
    drag(sim, DragKind::Enter, &paths(1));
    sim.run(0.8);
    sim.snap("a drag over another activity");
    drag(sim, DragKind::Leave, &paths(1));
    sim.run(0.8);
    sim.snap("and gone again");
}

fn view_scenario(sim: &mut Sim) {
    let files = Files::new();
    let report = files.add("Documents", "report.pdf");
    let more = ["holiday.jpg", "Screenshot 2026-12-24 094100.png", "mix.flac", "clip.mp4", "backup.zip", "notes"];
    let more: Vec<_> = more.iter().map(|name| files.add("Downloads", name)).collect();
    sim.columns = 3;
    drop_files(sim, &[report]);
    sim.run(0.5);
    sim.click_pill();
    sim.leave();
    sim.run(1.0);
    sim.snap("one file");
    drop_files(sim, &more);
    sim.run(1.0);
    sim.snap("seven");
    let (x, y) = in_view(sim, 200.0, 124.0);
    sim.move_to(x, y);
    sim.run(0.5);
    sim.snap("the pointer over a file");
    drag(sim, DragKind::Over, &more);
    sim.run(0.5);
    sim.snap("a drag over the open shelf");
    drag(sim, DragKind::Leave, &more);
    let many: Vec<_> = (1..=20).map(|i| files.add("Photos", &format!("IMG_{i:04}.jpg"))).collect();
    drop_files(sim, &many);
    let (x, y) = in_view(sim, 200.0, 130.0);
    sim.wheel(x, y, -3.0);
    sim.run(1.0);
    sim.snap("many, scrolled");
    let (x, y) = in_view(sim, 348.0, 36.0);
    sim.click(x, y);
    sim.run(1.0);
    sim.snap("cleared");
}

/// What other people call their files. (Names that Windows allows.)
fn names(files: &Files) -> Vec<String> {
    let long = format!("{} (final).docx", "A very long name that goes on ".repeat(5).trim());
    let names = [
        long.as_str(),
        "مرحبا بالعالم שלום.pdf",
        "🎧 mix 🔥 👨‍👩‍👧‍👦.mp3",
        "東京事変 群青日和 (ライブ) 你好世界.mkv",
        "Pneumonoultramicroscopicsilicovolcanoconiosis.txt",
        "photo\u{202e}gpj.exe",
        "Makefile",
        ".gitignore",
    ];
    let mut paths: Vec<_> = names.iter().map(|name| files.add("Downloads", name)).collect();
    paths.extend([files.add("One", "Report.pdf"), files.add("Two", "report.PDF")]);
    paths
}

fn names_scenario(sim: &mut Sim) {
    let files = Files::new();
    sim.columns = 3;
    drop_files(sim, &names(&files));
    sim.run(0.5);
    sim.click_pill();
    sim.leave();
    sim.run(1.0);
    sim.snap("hostile names");
    for (x, label) in [(76.0, "over the long one"), (200.0, "over the right-to-left one"), (324.0, "over the emoji")] {
        let (x, y) = in_view(sim, x, 124.0);
        sim.move_to(x, y);
        sim.run(1.0);
        sim.snap(label);
    }
    let (x, y) = in_view(sim, 200.0, 130.0);
    sim.wheel(x, y, -9.0);
    sim.run(1.0);
    sim.snap("the rest of them");
}

fn home_scenario(sim: &mut Sim) {
    sim.ipc("shell", "home", serde_json::Value::Null);
    sim.run(1.0);
    sim.snap("nothing held");
    drag(sim, DragKind::Enter, &[r"C:\a.txt".into()]);
    sim.run(0.5);
    sim.snap("a drag over Home");
    drag(sim, DragKind::Drop, &[r"C:\a.txt".into()]);
    sim.run(0.2);
    sim.snap("one file held");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Env;
    use crate::modules::state::LARGEST;
    use crate::sys::Key;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    fn sim() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn sim_in(files: &Files) -> Sim {
        sim().with_env(Env { data_dir: Some(files.0.join("data")), ..Env::default() })
    }

    /// What the shelf wrote to disk.
    fn saved(files: &Files) -> Vec<String> {
        serde_json::from_slice(&std::fs::read(files.0.join("data").join("shelf.json")).unwrap()).unwrap()
    }

    fn made_up(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| format!(r"C:\no such folder\{name}")).collect()
    }

    fn open(sim: &mut Sim) {
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "shelf");
        sim.commands();
    }

    /// Lets the island run until `done`. The threads that look for files take real time.
    fn wait(sim: &mut Sim, what: &str, done: impl Fn(&mut Sim) -> bool) {
        let began = Instant::now();
        while !done(sim) {
            assert!(began.elapsed() < Duration::from_secs(20), "waited too long: {what}");
            std::thread::sleep(Duration::from_millis(2));
            sim.run(0.1);
        }
    }

    /// The check is over: nothing asks to be woken any more.
    fn settle(sim: &mut Sim) {
        sim.run(1.0);
        wait(sim, "the check", |sim| {
            sim.advance(0.0); // (a wake that a frame asks for shows in the update after it)
            sim.update().next_wake.is_none() && !sim.update().animating
        });
    }

    fn click_at(sim: &mut Sim, x: f32, y: f32) {
        let (x, y) = in_view(sim, x, y);
        sim.click(x, y);
        sim.run(0.1);
    }

    #[test]
    fn a_drag_over_the_island_shows_the_hint_and_a_drop_holds_the_files() {
        let mut sim = sim();
        assert_eq!(sim.state()["owner"], Value::Null, "an empty shelf shows nothing");
        let paths = made_up(&["a.txt", "b.txt"]);
        drag(&mut sim, DragKind::Enter, &paths);
        assert_eq!(sim.state()["owner"]["key"], "drop");
        sim.run(20.0);
        drag(&mut sim, DragKind::Over, &paths);
        assert_eq!(sim.state()["owner"]["key"], "drop", "for as long as the drag lasts");
        assert!(!sim.update().animating && sim.update().next_wake.unwrap() > 60.0, "and asleep meanwhile");

        drag(&mut sim, DragKind::Leave, &paths);
        assert_eq!(sim.state()["owner"], Value::Null, "nothing was dropped");

        drop_files(&mut sim, &paths);
        assert_eq!(sim.state()["owner"]["key"], "shelf");
        assert_eq!(sim.state()["activities"][0]["priority"], 20);
        sim.run(1.0);
        assert!(!sim.update().animating);
        assert!(sim.commands().is_empty());
    }

    #[test]
    fn a_drop_adds_no_duplicates() {
        let mut shelf = Shelf::with(is_gone);
        let twice = made_up(&["a.txt", "b.txt", "a.txt"]);
        assert!(shelf.add(&twice, 5.0));
        assert!(!shelf.add(&twice, 9.0), "all of them are there");
        assert_eq!(shelf.paths, made_up(&["a.txt", "b.txt"]));
        assert_eq!(shelf.since, 5.0);
        assert!(!shelf.add(&[String::new()], 9.0));
    }

    #[test]
    fn names_that_differ_only_in_case_are_both_held() {
        let mut shelf = Shelf::with(is_gone);
        shelf.add(&made_up(&["A.txt", "a.txt"]), 0.0);
        assert_eq!(shelf.paths.len(), 2);
        assert!(!shelf.add(&[r"c:\no such folder\a.txt".into()], 0.0), "but a drive letter has no case");
        assert_eq!(["", "c", "é:", "::"].map(key), ["", "c", "é:", "::"]);
    }

    #[test]
    fn only_a_file_missing_from_a_drive_that_answers_is_gone() {
        for (error, root_answers, gone) in [
            (None, true, false),       // it is there
            (None, false, false),
            (Some(2), true, true),     // file not found
            (Some(3), true, true),     // path not found: its folder is gone too
            (Some(2), false, false),
            (Some(3), false, false),   // an unplugged drive can say this
            (Some(53), true, false),   // bad network path
            (Some(53), false, false),
            (Some(67), true, false),   // bad network name
            (Some(67), false, false),
            (Some(15), true, false),   // invalid drive
            (Some(15), false, false),
            (Some(5), true, false),    // access denied
            (Some(21), false, false),  // not ready: an empty card reader
        ] {
            assert_eq!(means_gone(error, root_answers), gone, "{error:?}, root answers: {root_answers}");
        }
    }

    #[test]
    fn files_on_a_drive_that_is_not_there_stay_on_the_shelf() {
        // a letter without a drive (elsewhere than on Windows no path starts with one)
        let not_found = |root: &str| Path::new(root).metadata().is_err_and(|e| matches!(e.raw_os_error(), Some(2 | 3)));
        let root = ('D'..='Z').rev().map(|letter| format!(r"{letter}:\")).find(|root| not_found(root)).unwrap();
        let away = format!("{root}isle test\\a.txt");
        assert!(matches!(Path::new(&away).try_exists(), Ok(false)), "the easy question gets the wrong answer");
        let no_share = r"\\127.0.0.1\isle-no-such-share\a.txt".to_string();
        let files = Files::new();
        let (here, missing) = (files.add("", "here.txt"), files.add("", "missing.txt"));
        std::fs::remove_file(&missing).unwrap();
        let without_folder = files.0.join("no folder").join("a.txt").to_string_lossy().into_owned();
        assert_eq!([&here, &missing, &without_folder, &away, &no_share].map(|path| is_gone(path)), [false, true, true, false, false]);

        let mut sim = sim_in(&files);
        drop_files(&mut sim, &[away.clone(), missing, no_share.clone(), here.clone(), without_folder]);
        open(&mut sim);
        settle(&mut sim);
        assert_eq!(saved(&files), [away, no_share, here]);
    }

    #[test]
    fn a_disk_that_does_not_answer_holds_up_neither_the_island_nor_the_other_files() {
        static ANSWER: AtomicBool = AtomicBool::new(false);
        static ASKED: AtomicU32 = AtomicU32::new(0);
        fn slow_disk(path: &str) -> bool {
            if path.ends_with("slow.txt") {
                ASKED.fetch_add(1, SeqCst);
                while !ANSWER.load(SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            !path.ends_with("here.txt")
        }
        let files = Files::new();
        let mut sim = Sim::new().with_modules(&[|| Box::new(Shelf::with(slow_disk))]);
        sim = sim.with_env(Env { data_dir: Some(files.0.join("data")), ..Env::default() });
        let paths = made_up(&["slow.txt", "gone.txt", "here.txt", "gone too.txt"]);
        drop_files(&mut sim, &paths);
        open(&mut sim);
        let left = made_up(&["slow.txt", "here.txt"]);
        wait(&mut sim, "the others", |_| saved(&files) == left);
        sim.run(1.0);
        sim.advance(0.0);
        assert!(!sim.update().animating, "it looks now and then, not on every frame");
        assert!(sim.update().next_wake.unwrap() <= ASK_EVERY + 1e-6);

        // opening it again starts no second check while that one runs
        for _ in 0..3 {
            sim.ipc("shell", "close", Value::Null);
            open(&mut sim);
        }
        assert_eq!(ASKED.load(SeqCst), 1);
        assert_eq!(saved(&files), left);

        ANSWER.store(true, SeqCst);
        settle(&mut sim);
        assert_eq!(saved(&files), made_up(&["here.txt"]), "a late answer still counts");
    }

    #[test]
    fn a_file_dropped_again_during_the_check_is_kept() {
        static ANSWER: AtomicBool = AtomicBool::new(false);
        fn looked_too_early(_: &str) -> bool {
            while !ANSWER.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        }
        let mut sim = Sim::new().with_modules(&[|| Box::new(Shelf::with(looked_too_early))]);
        let paths = made_up(&["a.txt", "b.txt"]);
        drop_files(&mut sim, &paths);
        open(&mut sim);
        drop_files(&mut sim, &paths[..1]);
        let (x, y) = in_view(&mut sim, 200.0, 20.0);
        sim.move_to(x, y); // the drop took the pointer away; the view stays open under it
        ANSWER.store(true, SeqCst);
        settle(&mut sim);
        assert_eq!(sim.state()["view"], "shelf");
        click_at(&mut sim, 76.0, 130.0);
        assert_eq!(sim.commands(), [Command::OpenPath(paths[0].clone())]);
        click_at(&mut sim, 200.0, 130.0);
        assert!(sim.commands().is_empty(), "the other one is gone");
    }

    #[test]
    fn a_doctored_state_file_costs_little() {
        static LOOKED: AtomicU32 = AtomicU32::new(0);
        fn never_gone(_: &str) -> bool {
            LOOKED.fetch_add(1, SeqCst);
            false
        }
        let files = Files::new();
        let real = files.add("", "abcdefghijklmnop.txt");
        // thousands of spellings of one file that exists: asking the disk would find them equal
        let spelling = |i: usize| {
            let name: String = ('a'..='p').enumerate().map(|(bit, c)| if i >> bit & 1 == 1 { c.to_ascii_uppercase() } else { c }).collect();
            real.replace("abcdefghijklmnop", &name)
        };
        let mut paths: Vec<_> = (0..MOST_PATHS + 1000).map(spelling).collect();
        paths.insert(0, "x".repeat(LONGEST_PATH + 1));
        paths.insert(1, spelling(0));
        let state = files.0.join("data").join("shelf.json");
        std::fs::create_dir_all(files.0.join("data")).unwrap();
        std::fs::write(&state, json!(paths).to_string()).unwrap();
        let mut sim = Sim::new().with_modules(&[|| Box::new(Shelf::with(never_gone))]);
        let began = Instant::now();
        sim = sim.with_env(Env { data_dir: Some(files.0.join("data")), ..Env::default() });
        let took = began.elapsed();
        assert_eq!(sim.state()["owner"]["key"], "shelf");
        assert_eq!(LOOKED.load(SeqCst), 0, "it looks for the files when it opens, not at launch");
        assert!(took < Duration::from_secs(1), "{took:?}");
        // what it took in, as it writes it again
        drop_files(&mut sim, &made_up(&["one too many.txt"]));
        open(&mut sim);
        settle(&mut sim);
        click_at(&mut sim, 114.0, 82.0); // removes the first
        assert!(saved(&files) == (1..MOST_PATHS).map(spelling).collect::<Vec<_>>(), "exact repeats and what is over the limits are left out");

        std::fs::write(&state, format!("[\"C:/a.txt\"]{}", " ".repeat(LARGEST as usize))).unwrap();
        sim.restart(1.0);
        assert_eq!(sim.state()["owner"], Value::Null, "too large to read");
    }

    #[test]
    fn the_shelf_survives_a_restart_and_a_broken_file() {
        let files = Files::new();
        let mut sim = sim_in(&files);
        let paths = names(&files);
        drop_files(&mut sim, &paths);
        assert_eq!(saved(&files).len(), paths.len());
        sim.restart(60.0);
        assert_eq!(sim.state()["owner"]["key"], "shelf");
        open(&mut sim);
        settle(&mut sim);
        assert_eq!(saved(&files), paths);

        // one bad entry costs that entry
        let state = files.0.join("data").join("shelf.json");
        std::fs::write(&state, json!([paths[0], 5, paths[1]]).to_string()).unwrap();
        sim.restart(1.0);
        drop_files(&mut sim, &paths[2..3]);
        assert_eq!(saved(&files), paths[..3]);
        // a file that is no list at all is kept beside the new one
        for (broken, kept) in [("", "shelf.json.bad"), ("[\"C:\\\\a", "shelf.json.bad.2"), ("{\"paths\": 1}", "shelf.json.bad.3")] {
            std::fs::write(&state, broken).unwrap();
            sim.restart(1.0);
            assert_eq!(sim.state()["owner"], Value::Null, "{broken:?}");
            drop_files(&mut sim, &paths[..1]);
            assert_eq!(saved(&files), paths[..1]);
            assert_eq!(std::fs::read_to_string(files.0.join("data").join(kept)).unwrap(), broken);
        }
    }

    #[test]
    fn files_that_are_gone_are_forgotten_each_time_the_shelf_opens() {
        let files = Files::new();
        let mut sim = sim_in(&files);
        let paths = [files.add("", "a.txt"), files.add("", "b.txt"), files.add("", "c.txt")];
        drop_files(&mut sim, &paths);
        std::fs::remove_file(&paths[0]).unwrap();
        sim.run(1.0);
        assert_eq!(saved(&files), paths, "not before it opens");
        open(&mut sim);
        settle(&mut sim);
        assert_eq!(saved(&files), paths[1..]);

        std::fs::remove_file(&paths[1]).unwrap();
        sim.run(1.0);
        assert_eq!(saved(&files), paths[1..], "nor while it stays open");
        sim.ipc("shell", "close", Value::Null);
        // not every way to open it is a click on the pill
        sim.send(SysEvent::Hotkey("toggle".into()));
        settle(&mut sim);
        assert_eq!(saved(&files), paths[2..]);
        assert!(!sim.update().animating);

        std::fs::remove_file(&paths[2]).unwrap();
        sim.ipc("shell", "close", Value::Null);
        open(&mut sim);
        settle(&mut sim);
        assert!(saved(&files).is_empty());
        assert_eq!(sim.state()["glass"]["h"], json!(MESSAGE + HEADER + 40.0), "an empty shelf says so");
        assert_eq!(sim.state()["activities"], json!([]));
    }

    #[test]
    fn a_drag_out_starts_once_and_leaves_the_file_on_the_shelf() {
        let files = Files::new();
        let mut sim = sim_in(&files);
        let paths = [files.add("", "a.txt"), files.add("", "b.txt")];
        drop_files(&mut sim, &paths);
        open(&mut sim);
        let (x, y) = in_view(&mut sim, 200.0, 130.0); // the second tile
        sim.press(x, y);
        sim.move_to(x + 2.0, y);
        assert!(sim.commands().is_empty(), "not a drag yet");
        for step in 1..5 {
            sim.move_to(x + 10.0 * step as f32, y);
        }
        assert_eq!(sim.commands(), [Command::StartDrag(vec![paths[1].clone()])]);
        // its way out led over the island itself
        drag(&mut sim, DragKind::Enter, &paths[1..]);
        sim.leave();
        sim.send(SysEvent::DragFinished(true));
        assert_eq!(sim.state()["activities"].as_array().unwrap().len(), 1, "no hint stays behind");
        sim.move_to(x, y);
        sim.run(0.1);
        assert!(sim.commands().is_empty(), "no click came of it");
        assert_eq!(saved(&files), paths);

        sim.press(x, y);
        sim.move_to(x, y + 10.0);
        assert_eq!(sim.commands().len(), 1, "the next gesture is a new one");
    }

    #[test]
    fn a_file_can_be_opened_revealed_and_removed_and_the_shelf_cleared() {
        let files = Files::new();
        let mut sim = sim_in(&files);
        let paths = [files.add("", "a.txt"), files.add("", "b.txt"), files.add("", "c.txt")];
        drop_files(&mut sim, &paths);
        open(&mut sim);
        // the first tile is at 20, 64; its buttons are in its top corners
        click_at(&mut sim, 76.0, 130.0);
        assert_eq!(sim.commands(), [Command::OpenPath(paths[0].clone())]);
        click_at(&mut sim, 38.0, 82.0);
        assert_eq!(sim.commands(), [Command::RevealPath(paths[0].clone())]);
        click_at(&mut sim, 114.0, 82.0);
        assert_eq!(saved(&files), paths[1..]);
        click_at(&mut sim, 348.0, 36.0);
        assert!(saved(&files).is_empty());
        assert!(sim.commands().is_empty());
        assert_eq!(sim.state()["view"], "shelf");
        assert!(paths.iter().all(|path| Path::new(path).exists()), "only the paths were forgotten");
    }

    #[test]
    fn a_big_shelf_scrolls_to_its_last_file() {
        let files = Files::new();
        let paths: Vec<_> = (0..301).map(|i| files.add("", &format!("{i}.txt"))).collect();
        let mut sim = sim_in(&files);
        drop_files(&mut sim, &paths);
        open(&mut sim);
        let (x, y) = in_view(&mut sim, 200.0, 130.0);
        sim.wheel(x, y, -10_000.0);
        sim.run(2.0);
        assert!(!sim.update().animating);
        // 301 is one more than 100 rows: the last file stands alone at the left, above the footer
        let bottom = sim.state()["glass"]["h"].as_f64().unwrap() as f32 - THEME.pad_panel - FOOTER - GAP;
        click_at(&mut sim, 76.0, bottom - 10.0);
        assert_eq!(sim.commands(), [Command::OpenPath(paths[300].clone())]);
    }

    #[test]
    fn tab_goes_through_every_file_of_a_shelf_that_scrolls_as_fast_as_a_held_key_repeats() {
        let files = Files::new();
        let paths: Vec<_> = (0..40).map(|i| files.add("", &format!("{i}.txt"))).collect();
        let mut sim = sim_in(&files);
        drop_files(&mut sim, &paths);
        open(&mut sim);
        assert_eq!(sim.state()["focus"], "held", "opened by a click, the view has the keyboard");
        // "Clear", then the files as they are read, thirty a second: far faster than the grid scrolls after the mark
        for _ in 0..=paths.len() {
            sim.key(Key::Tab);
            sim.run(2.0 / 60.0);
        }
        sim.key(Key::Enter);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::OpenPath(paths[39].clone())], "the last file, ten rows below what showed at first");
        // and after the last comes "Clear" again
        sim.key(Key::Tab);
        sim.key(Key::Enter);
        sim.run(0.1);
        assert!(saved(&files).is_empty());
    }

    #[test]
    fn paths_split_and_names_are_made_safe_to_show() {
        assert_eq!(split(r"C:\Users\x\Report v1.2.pdf"), (r"C:\Users\x", "Report v1.2.pdf"));
        assert_eq!(split(r"\\server\share\folder\"), (r"\\server\share", "folder"));
        assert_eq!(split(r"C:\"), ("", "C:"));
        assert_eq!(split(""), ("", ""));
        assert_eq!(shown("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!([icon_for("a.JPG"), icon_for("jpg"), icon_for("a."), icon_for("")], [Icon::Image, Icon::File, Icon::File, Icon::File]);
    }
}

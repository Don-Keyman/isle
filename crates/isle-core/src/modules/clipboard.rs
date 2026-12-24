//! Clipboard: a pulse when something is copied, and the recent copies.
//!
//! What people copy is private. It lives in this module's memory and nowhere else: no
//! file, no log line, no activity key (those are readable over the pipe).

use super::{Activity, Cx, Module, ModuleMeta, OptionKind, OptionSpec, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{size, vec2, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, TextStyle};
use crate::image::Image;
use crate::sim::scenarios::HOSTILE;
use crate::sim::Sim;
use crate::sys::{Capability, ClipContent, ClipItem, Command, SysEvent};
use crate::ui::{rows, Ui, THEME};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Arc;

static META: ModuleMeta = ModuleMeta {
    id: "clipboard",
    name: "Clipboard",
    about: "A short notice when you copy something, and recent copies.",
    icon: Icon::Clipboard,
    default_enabled: true,
    hidden: false,
    options: &[OptionSpec { key: "preview", label: "Show a preview of what was copied", kind: OptionKind::Toggle { default: true } }],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Clipboard::default())
}

const PULSE_SECS: f64 = 1.2;
/// Longer than "Copied", because it is unexpected and there is more to read.
const FAILED_SECS: f64 = 3.0;
const FAILED: &str = "Not put back on the clipboard";
/// How long the provider has to say that an entry was put back.
const ANSWER_SECS: f64 = 2.0;
/// As many as the provider remembers.
const KEEP: usize = 20;
const PREVIEW_CHARS: usize = 24;
const PREVIEW_MAX: f32 = 220.0;
const ICON: f32 = 16.0;
const GAP: f32 = 8.0;
const HEADING: f32 = 36.0;
const ROW: f32 = 40.0;
const ROWS_SHOWN: usize = 8;

#[derive(Default)]
struct Clipboard {
    /// Newest first.
    history: VecDeque<ClipItem>,
    /// What was copied and since when the pulse shows it. None in place of the content: an
    /// entry could not be put back.
    pulse: Option<(f64, Option<ClipContent>)>,
    /// The entry that was clicked, until the provider answers, and when to stop waiting for that.
    asked: Option<(f64, ClipItem)>,
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).find(|part| !part.is_empty()).unwrap_or(path)
}

/// The first characters of a text on one line.
fn shorten(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words,
    }
}

/// What the pulse says after "Copied". Empty for an image, which shows itself.
fn preview(content: &ClipContent) -> String {
    match content {
        ClipContent::Text { preview, .. } => shorten(preview),
        ClipContent::Files(paths) => match paths.as_slice() {
            [one] => shorten(file_name(one)),
            many => format!("{} files", many.len()),
        },
        ClipContent::Image { .. } | ClipContent::Other => String::new(),
    }
}

/// One line for the history and the tile.
fn line(content: &ClipContent) -> String {
    let text = match content {
        ClipContent::Text { preview, .. } => preview.split_whitespace().collect::<Vec<_>>().join(" "),
        ClipContent::Files(paths) => match paths.as_slice() {
            [] => String::new(),
            [one] => file_name(one).into(),
            [first, rest @ ..] => format!("{} and {} more", file_name(first), rest.len()),
        },
        ClipContent::Image { .. } => "Image".into(),
        ClipContent::Other => String::new(),
    };
    if text.is_empty() { "Blank text".into() } else { text }
}

/// The size of a thumbnail `height` tall in the pill; extreme shapes are cropped.
fn thumb_size(thumb: &Image, height: f32) -> Size {
    let aspect = thumb.width as f32 / thumb.height.max(1) as f32;
    size((height * aspect).clamp(height, height * 1.8).round(), height)
}

impl Clipboard {
    fn copied(&mut self, item: &ClipItem, now: f64) {
        // While a restore waits for its answer, this "Copied" would look like it.
        if self.asked.is_none() {
            self.pulse = Some((now, Some(item.content.clone())));
        }
        if item.content == ClipContent::Other {
            return; // nothing to show later, and nothing to put back
        }
        // The provider replaces its entry too when the same thing is copied again, so the old number is dead.
        if self.history.front().is_some_and(|last| last.content == item.content) {
            self.history.pop_front();
        }
        self.history.push_front(item.clone());
        self.history.truncate(KEEP);
    }

    fn draw_pulse(&self, ui: &mut Ui) {
        let Some((_, content)) = &self.pulse else { return };
        let (icon, row) = ui.rect().inset_xy(THEME.pad_pill, 0.0).split_left(ICON);
        let row = Rect { x: row.x + GAP, w: row.w - GAP, ..row };
        let Some(content) = content else {
            ui.icon(icon, Icon::CircleAlert, THEME.ink);
            ui.label(row, FAILED, &THEME.primary(THEME.body));
            return;
        };
        ui.icon(icon, Icon::Copy, THEME.ink);
        let said = ui.label(row, "Copied", &THEME.primary(THEME.body)).w;
        if !ui.cx.flag("preview") {
            return;
        }
        let rest = row.split_left(said + GAP).1;
        if let ClipContent::Image { thumb, .. } = content {
            let at = Rect::from_center(rest.center(), thumb_size(thumb, 22.0));
            return ui.image(Rect { x: rest.right() - at.w, ..at }, thumb, 5.0);
        }
        ui.label(rest, &preview(content), &THEME.secondary(THEME.body));
    }

    fn draw_history(&mut self, ui: &mut Ui) {
        let body = ui.rect().inset(THEME.pad_panel);
        let (heading, list) = body.split_top(HEADING);
        ui.label(Rect { h: 24.0, ..heading }, "Clipboard", &THEME.primary(THEME.title));
        if self.history.is_empty() {
            ui.label(Rect { h: 24.0, ..list }, "Nothing copied yet", &THEME.secondary(THEME.body));
            return;
        }
        let mut chosen = None;
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        ui.scroll("history", Rect { w: body.w + 10.0, ..list }, ROW * self.history.len() as f32, |ui| {
            let content = Rect { w: body.w, ..ui.rect() };
            for (i, row) in rows(content, ROW, self.history.len()) {
                let item = &self.history[i];
                let row = Rect { h: ROW - 4.0, ..row };
                // Only what can be put back looks and acts like something to click.
                if item.restorable && ui.tile_with_radius(("entry", item.seq), row, THEME.radius_small).clicked {
                    chosen = Some(i);
                }
                draw_entry(ui, row.inset_xy(10.0, 0.0), &item.content);
            }
        });
        if let Some(item) = chosen.and_then(|i| self.history.get(i)) {
            ui.send(Command::ClipboardRestore(item.seq));
            self.asked = Some((ui.now() + ANSWER_SECS, item.clone()));
            ui.cx.wake_in(ANSWER_SECS);
            // A copy a moment ago may still be pulsing, and its "Copied" would look like the answer.
            self.pulse = None;
            ui.close();
        }
    }
}

fn draw_entry(ui: &mut Ui, row: Rect, content: &ClipContent) {
    let (icon, text) = row.split_left(24.0);
    let mut text = Rect { x: text.x + 10.0, w: text.w - 10.0, ..text };
    let glyph = Rect::from_center(icon.center(), size(ICON, ICON));
    match content {
        ClipContent::Image { thumb, width, height } => {
            ui.image(Rect::from_center(icon.center(), size(24.0, 24.0)), thumb, 5.0);
            let pixels = format!("{width} x {height}");
            let style = THEME.secondary(THEME.small);
            let wide = ui.measure(&pixels, &style).w;
            ui.label_in(text, &pixels, Align::Right, &style);
            text.w -= wide + GAP;
        }
        ClipContent::Files(paths) => ui.icon(glyph, if paths.len() > 1 { Icon::Files } else { Icon::File }, THEME.mute),
        _ => ui.icon(glyph, Icon::Clipboard, THEME.mute),
    }
    ui.label(text, &line(content), &TextStyle { color: THEME.ink, ..THEME.secondary(THEME.body) });
}

impl Module for Clipboard {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Clipboard]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Clipboard(item) => self.copied(item, cx.now),
            // The provider does not report our own restores as copies, so the pulse that confirms one starts here.
            SysEvent::ClipboardRestored { seq, ok } => {
                if let Some((_, item)) = self.asked.take_if(|(_, item)| item.seq == *seq) {
                    self.pulse = Some((cx.now, ok.then_some(item.content)));
                }
            }
            SysEvent::Hotkey(id) if id == "clipboard.history" => {
                if cx.view.is_some() {
                    cx.close();
                } else {
                    cx.open("");
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx) {
        if self.asked.take_if(|(until, _)| cx.now >= *until).is_some() {
            self.pulse = Some((cx.now, None));
        }
        if let Some((until, _)) = self.asked {
            cx.wake_at(until);
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((at, content)) = &self.pulse {
            let (key, secs) = if content.is_some() { ("copied", PULSE_SECS) } else { ("not_put_back", FAILED_SECS) };
            out.push(Activity::transient(key, 100, *at, at + secs).expandable());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Compact => {
                let said = if matches!(self.pulse, Some((_, None))) { FAILED } else { "Copied" };
                let mut width = 2.0 * THEME.pad_pill + ICON + GAP + gfx.measure(said, &THEME.primary(THEME.body)).w;
                if let (true, Some((_, Some(content)))) = (cx.flag("preview"), &self.pulse) {
                    let more = match content {
                        ClipContent::Image { thumb, .. } => thumb_size(thumb, 22.0).w,
                        _ => gfx.measure(&preview(content), &THEME.secondary(THEME.body)).w.min(PREVIEW_MAX),
                    };
                    width += if more > 0.0 { GAP + more } else { 0.0 };
                }
                size(width, presentation.default_size().h)
            }
            Presentation::Expanded => {
                let list = ROW * self.history.len().clamp(1, ROWS_SHOWN) as f32;
                size(400.0, 2.0 * THEME.pad_panel + HEADING + list)
            }
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        match presentation {
            Presentation::Compact => self.draw_pulse(ui),
            Presentation::Expanded => self.draw_history(ui),
            _ => {}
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
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, Icon::Clipboard, THEME.ink);
        ui.label(Rect { x: name.x + GAP, w: name.w - GAP, ..name }, "Clipboard", &THEME.primary(THEME.body));
        let latest = match (self.history.front(), self.history.len()) {
            (None, _) => "Nothing copied yet".into(),
            (Some(item), _) if ui.cx.flag("preview") => line(&item.content),
            (_, 1) => "1 recent copy".into(),
            (_, n) => format!("{n} recent copies"),
        };
        ui.label(bottom, &latest, &THEME.secondary(THEME.small));
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[("history", "Show recent copies")]
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("pulse", pulse_scenario), ("hostile", hostile_scenario), ("history", history_scenario), ("tile", tile_scenario)]
    }
}

// ---- scenarios (every entry is made up) ----

fn copy(sim: &mut Sim, seq: u32, content: ClipContent) {
    let restorable = matches!(content, ClipContent::Text { .. } | ClipContent::Files(_));
    sim.send(SysEvent::Clipboard(ClipItem { seq, content, restorable }));
}

fn text(text: &str) -> ClipContent {
    ClipContent::Text { preview: text.chars().take(500).collect(), chars: text.chars().count() }
}

fn files(paths: &[&str]) -> ClipContent {
    ClipContent::Files(paths.iter().map(|path| path.to_string()).collect())
}

/// A picture of a sunset, more or less.
fn picture(width: u32, height: u32) -> ClipContent {
    let pixel = |i: u32| {
        let (x, y) = ((i % width) as f32 / width as f32, (i / width) as f32 / height as f32);
        let sun = (vec2(x, y) - vec2(0.6, 0.5)).length() < 0.2;
        if sun { [255, 214, 120, 255] } else { [(230.0 - 150.0 * y) as u8, (110.0 - 50.0 * y) as u8, (90.0 + 60.0 * y) as u8, 255] }
    };
    let rgba = (0..width * height).flat_map(pixel).collect();
    match Image::new(width, height, rgba) {
        Some(thumb) => ClipContent::Image { thumb: Arc::new(thumb), width: width * 20, height: height * 20 },
        None => ClipContent::Other,
    }
}

fn pulse_scenario(sim: &mut Sim) {
    sim.run(0.5);
    sim.snap("before");
    let copies = [
        ("a short text", text("Meet at the north gate")),
        ("a long text", text("The quick brown fox jumps over the lazy dog, twice")),
        ("one file", files(&[r"C:\Users\sam\Documents\report.pdf"])),
        ("three files", files(&["a.txt", "b.txt", "c.txt"])),
        ("an image", picture(96, 54)),
        ("a tall image", picture(20, 96)),
        ("something else", ClipContent::Other),
    ];
    for (seq, (label, content)) in copies.into_iter().enumerate() {
        copy(sim, seq as u32, content);
        sim.run(0.7);
        sim.snap(label);
    }
    sim.run(1.5);
    sim.snap("back to the clock");
    sim.ipc("shell", "config.set", json!({ "path": "modules.clipboard.preview", "value": false }));
    copy(sim, 20, text("Meet at the north gate"));
    sim.run(0.7);
    sim.snap("previews off");
}

fn hostile_scenario(sim: &mut Sim) {
    for (seq, (label, title)) in HOSTILE.iter().enumerate() {
        copy(sim, seq as u32, text(title));
        sim.run(0.7);
        sim.snap(label);
    }
}

fn history_scenario(sim: &mut Sim) {
    sim.columns = 3;
    sim.send(SysEvent::Hotkey("clipboard.history".into()));
    sim.run(0.8);
    sim.snap("nothing copied yet");
    sim.send(SysEvent::Hotkey("clipboard.history".into()));
    for (seq, (_, title)) in HOSTILE.iter().enumerate() {
        copy(sim, seq as u32, text(title));
    }
    for seq in 10..18 {
        copy(sim, seq, text(&format!("Older line {seq}")));
    }
    copy(sim, 30, files(&[r"C:\Users\sam\Documents\report.pdf"]));
    copy(sim, 31, files(&[r"D:\Photos\lake.jpg", "b.jpg", "c.jpg"]));
    copy(sim, 32, picture(96, 54));
    copy(sim, 33, text("https://example.com/a/rather/long/address/that/does/not/fit?in=the&row=it&is=given"));
    copy(sim, 34, text("Meet at the north gate"));
    sim.run(0.3);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("opened from the pulse");
    let at = sim.pill_center();
    sim.move_to(at.x, at.y);
    sim.run(0.3);
    sim.snap("pointer on an entry");
    sim.wheel(at.x, at.y, -30.0);
    sim.run(0.6);
    sim.snap("the oldest");
    for (ok, label) in [(true, "an entry put back"), (false, "an entry not put back")] {
        sim.commands();
        sim.click(at.x, at.y);
        if let Some(Command::ClipboardRestore(seq)) = sim.commands().pop() {
            sim.send(SysEvent::ClipboardRestored { seq, ok });
        }
        sim.run(0.7);
        sim.snap(label);
        sim.send(SysEvent::Hotkey("clipboard.history".into()));
        sim.run(0.8);
    }
}

fn tile_scenario(sim: &mut Sim) {
    let home = |sim: &mut Sim, label: &str| {
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.8);
        sim.snap(label);
        sim.ipc("shell", "close", Value::Null);
        sim.run(0.8);
    };
    sim.columns = 3;
    home(sim, "nothing copied yet");
    copy(sim, 1, text("The quick brown fox jumps over the lazy dog, twice"));
    sim.run(1.5);
    home(sim, "the latest copy");
    sim.ipc("shell", "config.set", json!({ "path": "modules.clipboard.preview", "value": false }));
    home(sim, "previews off");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn island() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn open(sim: &mut Sim) -> impl Fn(f32) -> (f32, f32) {
        sim.send(SysEvent::Hotkey("clipboard.history".into()));
        sim.run(1.0);
        let glass = sim.state()["glass"].clone();
        let of = move |side: &str| glass[side].as_f64().unwrap() as f32;
        // the middle of the row at this index
        move |row| (of("x") + 100.0, of("y") + THEME.pad_panel + HEADING + ROW * row + 18.0)
    }

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(preview(&text("Short")), "Short");
        assert_eq!(preview(&text("exactly twenty-four char")), "exactly twenty-four char");
        assert_eq!(preview(&text("exactly twenty-four chars")), "exactly twenty-four char…");
        assert_eq!(preview(&text("  two\r\n\tlines ")), "two lines");
        assert_eq!(preview(&text(&"日".repeat(30))), format!("{}…", "日".repeat(24)));
        assert_eq!(preview(&text(" \n ")), "");
        assert_eq!(preview(&files(&[r"C:\a\report.pdf"])), "report.pdf");
        assert_eq!(preview(&files(&["a", "b", "c"])), "3 files");
        assert_eq!(line(&files(&[r"C:\a\one.txt", "b", "c"])), "one.txt and 2 more");
        assert_eq!(line(&files(&[r"C:\"])), "C:");
        assert_eq!(line(&text(" \n ")), "Blank text");
    }

    #[test]
    fn a_copy_pulses_and_leaves() {
        let mut sim = island();
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Clipboard]);
        assert_eq!(sim.state()["presentation"], "idle");
        copy(&mut sim, 1, text("private words"));
        assert_eq!(sim.state()["owner"], json!({ "module": "clipboard", "key": "copied" }));
        assert!(!sim.state().to_string().contains("private"), "the pipe does not tell what was copied");
        sim.run(1.0);
        assert_eq!(sim.state()["presentation"], "compact");
        copy(&mut sim, 2, text("more")); // starts the 1.2 s again
        sim.run(1.0);
        assert_eq!(sim.state()["presentation"], "compact");
        sim.run(1.5);
        assert_eq!(sim.state()["owner"], Value::Null);
        assert!(!sim.update().animating);
    }

    #[test]
    fn previews_can_be_hidden() {
        let mut sim = island();
        let mut width = |preview: bool| {
            sim.ipc("shell", "config.set", json!({ "path": "modules.clipboard.preview", "value": preview }));
            copy(&mut sim, 1, text("a text of some length"));
            sim.run(1.0);
            sim.state()["glass"]["w"].as_f64().unwrap()
        };
        assert!(width(true) > width(false) + 50.0);
    }

    #[test]
    fn history_keeps_the_last_twenty_and_no_repeats() {
        let mut clipboard = Clipboard::default();
        for seq in 0..25 {
            clipboard.copied(&ClipItem { seq, content: text(&format!("t{seq}")), restorable: true }, 1.0);
        }
        assert_eq!(clipboard.history.len(), 20);
        assert_eq!((clipboard.history[0].seq, clipboard.history[19].seq), (24, 5));
        clipboard.copied(&ClipItem { seq: 30, content: text("t24"), restorable: true }, 2.0);
        assert_eq!((clipboard.history[0].seq, clipboard.history[1].seq), (30, 23), "the repeat took its place");
        clipboard.copied(&ClipItem { seq: 31, content: ClipContent::Other, restorable: false }, 3.0);
        assert_eq!(clipboard.history[0].seq, 30, "unknown content only pulses");
    }

    #[test]
    fn clicking_an_entry_restores_it() {
        let mut sim = island();
        copy(&mut sim, 7, text("older"));
        copy(&mut sim, 8, picture(40, 20));
        copy(&mut sim, 9, text("newer"));
        sim.run(2.0);
        sim.commands();
        let row = open(&mut sim);
        assert_eq!(sim.state()["view"], "clipboard");
        let (x, y) = row(1.0);
        sim.click(x, y);
        assert_eq!(sim.commands(), [], "an image cannot be put back");
        assert_eq!(sim.state()["view"], "clipboard");
        let (x, y) = row(2.0);
        sim.click(x, y);
        assert_eq!(sim.commands(), [Command::ClipboardRestore(7)]);
        sim.run(0.1);
        assert_eq!(sim.state()["view"], Value::Null);
    }

    /// The key of the pulse in the pill, null while there is none.
    fn pulse(sim: &mut Sim) -> Value {
        sim.state()["owner"]["key"].clone()
    }

    /// An island where entry 7 was just clicked, a moment after it was copied.
    fn clicked() -> Sim {
        let mut sim = island();
        copy(&mut sim, 7, text("an entry"));
        let (x, y) = open(&mut sim)(0.0);
        sim.click(x, y);
        assert_eq!(sim.commands(), [Command::ClipboardRestore(7)]);
        sim.run(0.1);
        assert_eq!(pulse(&mut sim), Value::Null, "nothing is claimed before the answer, not by the pulse of the copy either");
        sim
    }

    #[test]
    fn copied_is_said_when_the_entry_was_put_back() {
        let mut sim = clicked();
        sim.run(0.5);
        sim.send(SysEvent::ClipboardRestored { seq: 6, ok: true });
        assert_eq!(pulse(&mut sim), Value::Null, "the answer to another click");
        sim.send(SysEvent::ClipboardRestored { seq: 7, ok: true });
        assert_eq!(pulse(&mut sim), "copied");
        sim.run(3.0);
        assert_eq!(pulse(&mut sim), Value::Null, "and nothing follows");
        assert!(!sim.update().animating);
    }

    #[test]
    fn a_failed_restore_says_so_and_never_copied() {
        let mut sim = clicked();
        sim.send(SysEvent::ClipboardRestored { seq: 7, ok: false });
        assert_eq!(pulse(&mut sim), "not_put_back");
        sim.run(1.0);
        assert_eq!(sim.state()["presentation"], "compact");
        assert!(!sim.state().to_string().contains("an entry"));
        sim.run(5.0);
        assert_eq!(pulse(&mut sim), Value::Null, "said once");
    }

    #[test]
    fn no_answer_within_two_seconds_is_a_failed_restore() {
        let mut sim = clicked();
        sim.run(1.0);
        // A change of the settings uses up the wake the module asked for.
        sim.ipc("shell", "config.set", json!({ "path": "modules.clipboard.preview", "value": false }));
        sim.run(0.9);
        assert_eq!(pulse(&mut sim), Value::Null);
        sim.run(0.2);
        assert_eq!(pulse(&mut sim), "not_put_back");
        sim.send(SysEvent::ClipboardRestored { seq: 7, ok: true });
        assert_eq!(pulse(&mut sim), "not_put_back", "too late");
    }

    #[test]
    fn a_copy_during_the_wait_claims_nothing() {
        for answer in [Some(false), None] {
            let mut sim = clicked();
            copy(&mut sim, 8, text("from another app"));
            sim.run(0.5);
            assert_eq!(pulse(&mut sim), Value::Null, "its \"Copied\" would look like the answer");
            match answer {
                Some(ok) => sim.send(SysEvent::ClipboardRestored { seq: 7, ok }),
                None => sim.run(1.6),
            }
            assert_eq!(pulse(&mut sim), "not_put_back");
            sim.run(5.0);
            assert_eq!(pulse(&mut sim), Value::Null);
            let (x, y) = open(&mut sim)(0.0);
            sim.click(x, y);
            assert_eq!(sim.commands(), [Command::ClipboardRestore(8)], "the copy is in the history");
        }
    }

    /// The provider leaves our own restores out; this holds also if one is reported as a copy.
    #[test]
    fn a_restore_that_is_also_reported_as_a_copy_says_copied_once() {
        for copy_first in [true, false] {
            let mut sim = clicked();
            let report = |sim: &mut Sim| copy(sim, 8, text("an entry"));
            let answer = |sim: &mut Sim| sim.send(SysEvent::ClipboardRestored { seq: 7, ok: true });
            let mut seen = Vec::new();
            let mut watch = |sim: &mut Sim, secs: f64| {
                for _ in 0..(secs * 60.0) as u32 {
                    seen.push(pulse(sim));
                    sim.run(1.0 / 60.0);
                }
            };
            if copy_first { report(&mut sim) } else { answer(&mut sim) }
            watch(&mut sim, 0.2);
            if copy_first { answer(&mut sim) } else { report(&mut sim) }
            watch(&mut sim, 5.0);
            seen.dedup();
            let expected = if copy_first { vec![Value::Null, "copied".into(), Value::Null] } else { vec!["copied".into(), Value::Null] };
            assert_eq!(seen, expected, "copy first: {copy_first}");
        }
    }

    #[test]
    fn what_the_provider_did_not_keep_takes_no_click() {
        let mut sim = island();
        for (seq, content) in [(1, text("a text over the limit")), (2, files(&["a", "b"]))] {
            sim.send(SysEvent::Clipboard(ClipItem { seq, content, restorable: false }));
        }
        let row = open(&mut sim);
        sim.commands();
        for (x, y) in [row(0.0), row(1.0)] {
            sim.click(x, y);
        }
        assert_eq!(sim.commands(), []);
        assert_eq!(sim.state()["view"], "clipboard");
    }

    #[test]
    fn the_history_is_gone_after_the_module_was_off() {
        let mut sim = island();
        copy(&mut sim, 1, text("a"));
        sim.ipc("shell", "module.enable", json!({ "id": "clipboard", "enabled": false }));
        sim.enable("clipboard");
        assert_eq!(sim.state()["owner"], Value::Null);
        let row = open(&mut sim);
        let (x, y) = row(0.0);
        sim.commands();
        sim.click(x, y);
        assert_eq!(sim.commands(), []);
    }
}

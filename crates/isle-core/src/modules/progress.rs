//! App progress: what other apps show of their own progress, which the provider finds in
//! window titles and in Explorer's file dialogs. Each such window is a live activity, and
//! when it gets to 100% a banner says so. The open view lists them, each with a small
//! live picture of its window.
//!
//! What the provider sends: a window only once its percentage has risen twice in a row, over
//! five seconds or more; 100% once, after which the window is gone from the list; and a window
//! whose percentage falls or stands still for a minute simply leaves the list.
//!
//! That is still a guess: a level that somebody turns up slowly looks the same. So a row has
//! a button that says so, and that app's titles are left alone from then on.

use super::activities::kit::{self, Mark, Outcome};
use super::state::StateFile;
use super::{Activity, Cx, Module, ModuleMeta, OptionKind, OptionSpec, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, TextStyle};
use crate::image::{Image, SharedImage};
use crate::sim::Sim;
use crate::sys::{Capability, Command, ProgressSource, SysEvent, WindowPeek, WindowProgress};
use crate::ui::{Ui, THEME};
use std::cell::RefCell;
use std::sync::Arc;

static META: ModuleMeta = ModuleMeta {
    id: "progress",
    name: "App progress",
    about: "Percentages in window titles, and file copies.",
    icon: Icon::Loader,
    default_enabled: true,
    hidden: false,
    options: &[OptionSpec { key: "previews", label: "Show a picture of each window", kind: OptionKind::Toggle { default: true } }],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Progress::empty())
}

/// The apps whose percentages are not progress, by name, in the data folder.
const FILE: &str = "progress-muted.json";

/// How long "Done" shows: as long as a transient that names no time of its own.
const DONE_SHOWS: f64 = 2.5;
/// While a row is in view, its window's picture is asked for this often.
const PEEK_EVERY: f64 = 0.5;
/// A picture this long unasked for is from before the view was last closed.
const PEEK_STALE: f64 = 2.0;
/// The open view: its width without pictures, a row, the space between two, and at the
/// left of a row the mark's column or, with pictures, the picture and the space after it.
const VIEW_WIDTH: f32 = 420.0;
const ROW: f32 = 64.0;
const ROW_GAP: f32 = 16.0;
const MARK_COLUMN: f32 = 28.0;
const PICTURE: Size = size(96.0, 60.0);
const PICTURE_GAP: f32 = 12.0;
/// A button of a row, and the space between two.
const BUTTON: f32 = 108.0;
const BUTTON_GAP: f32 = 8.0;
/// Under the rows: the heading over the apps that are muted, one of these, and its button.
const HEADING: f32 = 28.0;
const MUTED_ROW: f32 = 40.0;
const UNMUTE: f32 = 68.0;

/// How wide the open view is. With pictures it is wider by what a picture takes more than
/// a mark, so that the texts of a row have the same room beside either: the title, next to
/// its value, more than the pill gives one, and the app's name enough next to the button.
fn view_width(previews: bool) -> f32 {
    VIEW_WIDTH + if previews { PICTURE.w + PICTURE_GAP - MARK_COLUMN } else { 0.0 }
}

/// A window that shows progress, or has just got to the end of it.
struct Window {
    info: WindowProgress,
    /// When it was first seen.
    since: f64,
    /// When it got to 100%, if it has: "Done" shows from then.
    done: Option<f64>,
    /// The newest picture of it, and when one was last asked for. Only while the view is open:
    /// it may show something private. A cell, because `activities` is where the module hears
    /// that the view has closed.
    picture: RefCell<Option<SharedImage>>,
    asked: Option<f64>,
}

impl Window {
    fn key(&self) -> String {
        self.info.window.to_string()
    }

    /// What to call it: its title, or else its app, or else what it is.
    fn title(&self) -> &str {
        let said = [&self.info.title, &self.info.app_name].into_iter().map(|text| text.trim()).find(|text| !text.is_empty());
        said.unwrap_or("Window")
    }

    /// What it is muted by: what its row calls the app, or without a name the row itself.
    /// None for a file copy, which is never a guess.
    fn app(&self) -> Option<&str> {
        let name = Some(self.info.app_name.trim()).filter(|name| !name.is_empty()).unwrap_or(self.title());
        (self.info.source == ProgressSource::Title).then_some(name)
    }

    fn mark(&self) -> Mark<'_> {
        match (&self.info.icon, self.info.source) {
            (Some(icon), _) => Mark::Image(icon),
            (None, ProgressSource::FileOperation) => Mark::Icon(Icon::Files),
            (None, ProgressSource::Title) => Mark::Icon(Icon::Loader),
        }
    }

    /// 0 to 1, whatever was reported.
    fn fraction(&self) -> f32 {
        if self.info.fraction.is_finite() {
            self.info.fraction.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Whether it has a row in the open view: while it runs, and while "Done" shows.
    fn listed(&self, now: f64) -> bool {
        self.done.is_none_or(|at| at + DONE_SHOWS > now)
    }

    /// Asks for a new picture of the window if it is time, and asks to be drawn again when it next is.
    fn peek(&mut self, ui: &mut Ui, now: f64, scale: f32) {
        if self.asked.is_none_or(|at| now - at > PEEK_STALE) {
            self.picture = RefCell::default();
        }
        if self.asked.is_none_or(|at| now - at >= PEEK_EVERY) {
            self.asked = Some(now);
            // Twice the box each way: the picture is fitted into what is asked for and then covers
            // the box here, so a window of another shape still comes out sharp.
            let pixels = |side: f32| (2.0 * side * scale).ceil().max(1.0) as u32;
            ui.send(Command::PeekWindow { window: self.info.window, max_width: pixels(PICTURE.w), max_height: pixels(PICTURE.h) });
        }
        ui.wake_in(PEEK_EVERY - self.asked.map_or(0.0, |at| now - at));
    }

    /// The text side of a row: the title and how far it is, the bar, the app, and the buttons
    /// that say it is none of this and that bring the window up.
    fn draw_row(&self, ui: &mut Ui, text: Rect) -> Option<Act> {
        let (head, rest) = text.split_top(22.0);
        let (band, foot) = rest.split_top(14.0);
        let done = self.done.is_some();
        let (value, color) = if done { ("Done".to_string(), THEME.mint) } else { (kit::percent(self.fraction() as f64), THEME.sky) };
        let style = THEME.secondary(THEME.body);
        let room = ui.measure("100%", &style).w.max(ui.measure("Done", &style).w);
        let (title, end) = head.split_right(room + 10.0);
        ui.label_in(end, &value, Align::Right, &TextStyle { color: if done { color } else { style.color }, ..style });
        ui.label(title, self.title(), &THEME.primary(THEME.body));
        ui.progress_bar(Rect { y: band.y + 5.0, h: 4.0, ..band }, self.fraction(), color);
        let (app, button) = foot.split_right(BUTTON);
        let mut act = ui.button("show", button, "Show window").then_some(Act::Show(self.info.window));
        let mut app = app.split_right(BUTTON_GAP).0;
        if let Some(muted) = self.app() {
            let (rest, button) = app.split_right(BUTTON);
            if ui.button("mute", button, "Not progress") {
                act = Some(Act::Mute(muted.into()));
            }
            app = rest.split_right(BUTTON_GAP).0;
        }
        ui.label(app, self.info.app_name.trim(), &THEME.secondary(THEME.small));
        act
    }
}

/// What was clicked in the view.
enum Act {
    Show(u64),
    Mute(String),
    Unmute(String),
}

struct Progress {
    windows: Vec<Window>,
    /// The apps whose percentages the user has said are not progress. See `Window::app`.
    muted: Vec<String>,
    file: StateFile,
    /// The provider has reported once since the module was switched on.
    reported: bool,
}

impl Progress {
    fn empty() -> Progress {
        Progress { windows: Vec::new(), muted: Vec::new(), file: StateFile::new(FILE), reported: false }
    }

    fn is_muted(&self, w: &Window) -> bool {
        w.app().is_some_and(|app| self.muted.iter().any(|muted| muted == app))
    }

    /// The windows that have a row in the open view.
    fn rows(&self, now: f64) -> Vec<usize> {
        (0..self.windows.len()).filter(|&i| self.windows[i].listed(now) && !self.is_muted(&self.windows[i])).collect()
    }

    /// How tall the view's content is with this many rows.
    fn content_height(&self, rows: usize) -> f32 {
        let muted = if self.muted.is_empty() { 0.0 } else { HEADING + MUTED_ROW * self.muted.len() as f32 + ROW_GAP };
        (rows as f32 * (ROW + ROW_GAP) + muted - ROW_GAP).max(0.0)
    }

    fn find(&self, key: &str) -> Option<&Window> {
        let window = key.parse::<u64>().ok()?;
        self.windows.iter().find(|w| w.info.window == window)
    }

    /// The open view: a row per window, then the apps that are muted.
    fn draw_view(&mut self, ui: &mut Ui) {
        let now = ui.now();
        let rows = self.rows(now);
        if rows.is_empty() && self.muted.is_empty() {
            return ui.close(); // the last one has gone: nothing to look at
        }
        let (previews, scale) = (ui.cx.flag("previews"), ui.canvas().scale());
        let body = ui.rect().inset(THEME.pad_panel);
        let content = self.content_height(rows.len());
        let mut act = None;
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        ui.scroll("windows", Rect { w: body.w + 10.0, ..body }, content, |ui| {
            // a panel is never under 120 high: in one that is taller than its content, that sits in the middle
            let top = ui.rect().y + ((ui.rect().h - content) / 2.0).max(0.0).round();
            for (i, &at) in rows.iter().enumerate() {
                let window = &mut self.windows[at];
                if let Some(done) = window.done {
                    // Its row goes when "Done" has had its time, and the view with the last
                    // row: nothing else would have that moment drawn.
                    ui.wake_in(done + DONE_SHOWS - now);
                }
                let row = Rect { x: body.x, y: top + i as f32 * (ROW + ROW_GAP), w: body.w, h: ROW };
                let text = if previews {
                    let (slot, text) = row.split_left(PICTURE.w);
                    let slot = Rect::from_center(slot.center(), PICTURE);
                    if window.done.is_none() && row.intersect(body).is_some() {
                        window.peek(ui, now, scale);
                    }
                    match &*window.picture.borrow() {
                        Some(picture) => ui.image(slot, picture, THEME.radius_small),
                        None => {
                            // until a picture comes, and for a window that cannot be pictured
                            ui.canvas().fill_rrect(slot, THEME.radius_small, THEME.tile);
                            window.mark().draw(ui, Rect::from_center(slot.center(), size(24.0, 24.0)), THEME.mute);
                        }
                    }
                    Rect { x: text.x + PICTURE_GAP, w: (text.w - PICTURE_GAP).max(0.0), ..text }
                } else {
                    let (mark, text) = row.split_left(MARK_COLUMN);
                    window.mark().draw(ui, Rect { x: mark.x, y: mark.y + 2.0, w: 18.0, h: 18.0 }, THEME.sky);
                    text
                };
                let window = &self.windows[at];
                ui.scope(window.info.window, |ui| {
                    act = window.draw_row(ui, text).or(act.take());
                });
            }
            if self.muted.is_empty() {
                return;
            }
            let rest = Rect { x: body.x, y: top + rows.len() as f32 * (ROW + ROW_GAP), w: body.w, h: HEADING + MUTED_ROW * self.muted.len() as f32 };
            let (heading, list) = rest.split_top(HEADING);
            ui.label(heading.split_bottom(6.0).0, "Not progress", &THEME.secondary(THEME.body));
            for (i, row) in crate::ui::rows(list, MUTED_ROW, self.muted.len()) {
                let (name, button) = row.split_right(UNMUTE);
                ui.label(name.split_right(BUTTON_GAP).0, &self.muted[i], &THEME.primary(THEME.body));
                if ui.button(("unmute", &self.muted[i]), button.inset_xy(0.0, 6.0), "Show") {
                    act = Some(Act::Unmute(self.muted[i].clone()));
                }
            }
        });
        match act {
            Some(Act::Show(window)) => {
                ui.send(Command::FocusWindow(window));
                return ui.close(); // or the view would lie over what was asked for
            }
            Some(Act::Mute(app)) => self.muted.push(app),
            Some(Act::Unmute(app)) => self.muted.retain(|muted| *muted != app),
            None => return,
        }
        self.file.save(ui.cx.data_dir, &self.muted);
        ui.request_frame(); // the view was measured with what was there before
    }
}

impl Module for Progress {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        self.muted = self.file.load(cx.data_dir);
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        let mut needs = vec![Capability::WindowProgress];
        // pictures only while there is a row on screen to put one in
        if cx.view.is_some() && cx.flag("previews") && self.windows.iter().any(|w| w.done.is_none() && !self.is_muted(w)) {
            needs.push(Capability::WindowPeek);
        }
        needs
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::WindowProgress(list) => {
                // Nothing is announced for what was already there when the provider started.
                let first = !std::mem::replace(&mut self.reported, true);
                let now = cx.now;
                let mut before = std::mem::take(&mut self.windows);
                for info in list {
                    if self.windows.iter().any(|w| w.info.window == info.window) {
                        continue; // listed twice
                    }
                    let known = before.iter().position(|w| w.info.window == info.window).map(|at| before.swap_remove(at));
                    let done = match (&known, info.fraction >= 1.0) {
                        (_, false) => None,
                        (Some(Window { done: Some(said), .. }), true) => Some(*said), // a report that repeats itself
                        (_, true) => Some(if first { f64::NEG_INFINITY } else { now }),
                    };
                    let since = known.as_ref().map_or(now, |w| w.since);
                    // (a picture of someone's window is kept only while the view is open to show it)
                    let (picture, asked) = known.filter(|_| cx.view.is_some()).map_or_else(Default::default, |w| (w.picture, w.asked));
                    self.windows.push(Window { info: info.clone(), since, done, picture, asked });
                }
                // one that has left the list keeps its "Done" for as long as that shows
                self.windows.extend(before.into_iter().filter(|w| w.done.is_some_and(|at| at + DONE_SHOWS > now)));
            }
            // (no picture: the window is minimized or cannot be pictured, and the last one stays)
            SysEvent::WindowPeek(WindowPeek { window, image: Some(image) }) if cx.view.is_some() => {
                if let Some(w) = self.windows.iter_mut().find(|w| w.info.window == *window) {
                    w.picture = RefCell::new(Some(image.clone()));
                }
            }
            _ => {}
        }
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        if cx.view.is_none() {
            self.windows.iter().for_each(|w| drop(w.picture.take()));
        }
        for w in self.windows.iter().filter(|w| !self.is_muted(w)) {
            match w.done {
                None => out.push(Activity::live(w.key(), 45, w.since).accent(THEME.sky).progress(w.fraction()).expandable()),
                Some(at) if at + DONE_SHOWS > cx.now => {
                    out.push(Activity::transient(w.key(), 100, at, at + DONE_SHOWS).accent(THEME.mint).progress(1.0).banner())
                }
                Some(_) => {}
            }
        }
    }

    /// A click on "Done" brings the window up. A click on a running one opens the view
    /// (the island does that).
    fn click(&mut self, key: &str, cx: &mut Cx) -> bool {
        let window = key.parse::<u64>().ok();
        let Some(w) = self.windows.iter_mut().find(|w| Some(w.info.window) == window && w.done.is_some()) else { return false };
        w.done = Some(f64::NEG_INFINITY); // it has been seen
        cx.send(Command::FocusWindow(w.info.window));
        true
    }

    fn measure(&self, key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match (presentation, self.find(key)) {
            (Presentation::Expanded, _) => {
                let content = self.content_height(self.rows(cx.now).len());
                size(view_width(cx.flag("previews")), content + 2.0 * THEME.pad_panel)
            }
            (Presentation::Compact, Some(w)) => kit::pill_size(gfx, w.title(), "100%"),
            (Presentation::Banner, Some(w)) => kit::banner_size(gfx, w.title(), "Done"),
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation == Presentation::Expanded {
            return self.draw_view(ui); // whichever window it was opened for: the view shows them all
        }
        let Some(w) = self.find(key) else { return };
        match presentation {
            Presentation::Compact => kit::pill(ui, w.mark(), THEME.sky, w.title(), &kit::percent(w.fraction() as f64), "100%"),
            Presentation::Minimal => kit::bubble(ui, w.mark(), THEME.sky, Some(w.fraction()), false),
            Presentation::Banner | Presentation::Expanded => {
                let at = kit::banner(ui, w.title(), "Done");
                kit::badge(ui, at, Outcome::Done);
            }
        }
    }

    /// Only while an app is muted: the way back to it, when nothing else opens the view.
    fn tile(&self) -> Option<TileSpan> {
        (!self.muted.is_empty()).then_some(TileSpan::One)
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        if ui.tile("tile", ui.rect()).clicked {
            ui.open("");
        }
        let (top, bottom) = ui.rect().inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, META.icon, THEME.ink);
        ui.label(name.split_left(8.0).1, META.name, &THEME.primary(THEME.body));
        let text = match &self.muted[..] {
            [app] => format!("Not progress: {app}"),
            apps => format!("Not progress: {} apps", apps.len()),
        };
        ui.label(bottom, &text, &THEME.secondary(THEME.small));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("window", scenario_window), ("hostile", scenario_hostile), ("view", scenario_view)]
    }
}

// ---- scenarios ----

/// A picture made up for scenarios and tests: `paint` gives each pixel its color.
fn picture(width: u32, height: u32, paint: impl Fn(u32, u32) -> [u8; 3]) -> SharedImage {
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let rgba = pixels.flat_map(|(x, y)| paint(x, y).into_iter().chain([255])).collect();
    Arc::new(Image { width, height, rgba })
}

/// An app's icon: a tile in one color with a lighter bar across it.
fn app_icon(color: [u8; 3]) -> SharedImage {
    picture(48, 48, move |_, y| if (20..28).contains(&y) { color.map(|c| c / 2 + 127) } else { color })
}

/// What a window that is `fraction` through something might look like: a title bar in the
/// app's color, a light page, a progress bar on it.
fn window_picture(color: [u8; 3], fraction: f32) -> SharedImage {
    picture(384, 240, move |x, y| match (x, y) {
        (_, 0..28) => color,
        (48..336, 150..166) if (x as f32 - 48.0) / 288.0 < fraction => color,
        (48..336, 150..166) => [200, 204, 212],
        (48..240, 80..92) | (48..300, 108..116) => [150, 156, 168],
        _ => [243, 244, 247],
    })
}

const ORANGE: [u8; 3] = [232, 122, 40];
const TEAL: [u8; 3] = [30, 150, 140];

fn window(id: u64, app: &str, title: &str, fraction: f32, icon: Option<[u8; 3]>) -> WindowProgress {
    WindowProgress { window: id, app_name: app.into(), title: title.into(), fraction, icon: icon.map(app_icon), ..Default::default() }
}

/// A window's title counts up to 100%, then Explorer copies files.
fn scenario_window(sim: &mut Sim) {
    sim.columns = 4;
    sim.send(SysEvent::WindowProgress(vec![]));
    sim.run(0.5);
    sim.snap("the provider starts: nothing");
    let encode = |fraction| window(7, "HandBrake", "Holiday 2026.mkv - HandBrake", fraction, Some(ORANGE));
    sim.send(SysEvent::WindowProgress(vec![encode(0.12)]));
    sim.sequence("a window's title has risen twice", 0.6, 3);
    for fraction in [0.47, 0.99] {
        sim.send(SysEvent::WindowProgress(vec![encode(fraction)]));
        sim.run(1.0);
        sim.snap(&format!("{:.0}%", fraction * 100.0));
    }
    sim.send(SysEvent::WindowProgress(vec![encode(1.0)]));
    sim.sequence("100%: done", 0.5, 2);
    sim.send(SysEvent::WindowProgress(vec![]));
    sim.run(1.7);
    sim.sequence("two and a half seconds on", 0.6, 4);
    // Explorer's own dialog: no title of its own, and here no icon either
    let copy = |fraction| WindowProgress { window: 8, source: ProgressSource::FileOperation, app_name: "Windows Explorer".into(), title: "File operation".into(), fraction, icon: None };
    sim.send(SysEvent::WindowProgress(vec![copy(0.3)]));
    sim.run(1.0);
    sim.snap("a file copy, without an icon");
    sim.send(SysEvent::WindowProgress(vec![copy(0.3), encode(0.05)]));
    sim.run(1.2);
    sim.snap("two windows: the newer has the pill");
    sim.send(SysEvent::WindowProgress(vec![encode(0.06)]));
    sim.run(1.2);
    sim.snap("the copy's dialog closed before 100%: it just goes");
}

/// Window titles nobody chose to be nice to a layout.
fn scenario_hostile(sim: &mut Sim) {
    sim.columns = 4;
    sim.send(SysEvent::WindowProgress(vec![]));
    for (name, title) in crate::sim::scenarios::HOSTILE {
        sim.send(SysEvent::WindowProgress(vec![window(7, "Some app", title, 0.5, Some(TEAL))]));
        sim.run(1.0);
        sim.snap(&format!("{name}, in the pill"));
        sim.run(4.0);
        sim.snap(&format!("{name}, 4 s on"));
        sim.send(SysEvent::WindowProgress(vec![window(7, "Some app", title, 1.0, Some(TEAL))]));
        sim.run(1.0);
        sim.snap(&format!("{name}, done"));
        sim.send(SysEvent::WindowProgress(vec![]));
        sim.run(2.2);
    }
    sim.send(SysEvent::WindowProgress(vec![window(7, "", "", 0.5, None)]));
    sim.run(1.0);
    sim.snap("no title, no app, no icon");
}

/// The open view, with pictures of the windows arriving.
fn scenario_view(sim: &mut Sim) {
    sim.columns = 3;
    sim.send(SysEvent::WindowProgress(vec![]));
    let list = |encode: f32, unpack: f32| {
        vec![
            window(7, "HandBrake", "Holiday 2026.mkv - HandBrake", encode, Some(ORANGE)),
            window(9, "7-Zip", "Extracting photos-2026.7z", unpack, Some(TEAL)),
            WindowProgress { window: 8, source: ProgressSource::FileOperation, app_name: "Windows Explorer".into(), title: "File operation".into(), fraction: 0.3, icon: None },
        ]
    };
    sim.send(SysEvent::WindowProgress(list(0.47, 0.8)));
    sim.run(1.0);
    sim.click_pill();
    sim.run(0.4);
    sim.snap("opening: no pictures yet");
    // the platform answers the requests: two windows can be pictured, Explorer's dialog cannot
    let answer = |sim: &mut Sim, encode: f32, unpack: f32| {
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 7, image: Some(window_picture(ORANGE, encode)) }));
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 9, image: Some(window_picture(TEAL, unpack)) }));
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 8, image: None }));
    };
    answer(sim, 0.47, 0.8);
    sim.run(0.6);
    sim.snap("the pictures have come");
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    sim.move_to(of("x") + of("w") - 60.0, of("y") + 70.0);
    sim.run(0.4);
    sim.snap("pointer over \"Show window\"");
    sim.leave();
    sim.send(SysEvent::WindowProgress(list(0.61, 1.0)));
    answer(sim, 0.61, 1.0);
    sim.run(0.6);
    sim.snap("one gets to 100% while the view is open");
    sim.send(SysEvent::WindowProgress(list(0.62, 0.0)[..1].to_vec()));
    sim.run(2.2);
    sim.snap("then it goes, and the copy with it");
    sim.ipc("shell", "config.set", serde_json::json!({ "path": "modules.progress.previews", "value": false }));
    sim.send(SysEvent::WindowProgress(list(0.7, 0.2)));
    sim.run(0.8);
    sim.snap("with the pictures switched off");
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    sim.click(of("x") + of("w") - 20.0 - BUTTON - BUTTON_GAP - BUTTON / 2.0, of("y") + 20.0 + ROW - 14.0);
    sim.leave();
    sim.run(0.8);
    sim.snap("\"Not progress\" clicked on the first");
    sim.ipc("shell", "home", serde_json::Value::Null);
    sim.run(0.8);
    sim.snap("the way back to it on Home");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// No command at all.
    const NONE: [Command; 0] = [];

    /// The island with this module alone: nothing else to show, so idle is an empty pill.
    fn island() -> Sim {
        Sim::new().with_modules(&[new])
    }

    /// One report of the provider: every window in progress, as (window, title, fraction).
    fn report(sim: &mut Sim, list: &[(u64, &str, f32)]) {
        sim.send(SysEvent::WindowProgress(list.iter().map(|&(id, title, fraction)| window(id, "App", title, fraction, None)).collect()));
    }

    fn glass(sim: &mut Sim) -> Rect {
        let state = sim.state();
        let of = |side: &str| state["glass"][side].as_f64().unwrap_or(f64::NAN) as f32;
        Rect { x: of("x"), y: of("y"), w: of("w"), h: of("h") }
    }

    /// What the last frame shows at a point on the monitor.
    fn pixel(sim: &Sim, x: f32, y: f32) -> [u8; 4] {
        let shot = sim.frame().expect("the island is on screen");
        let (x, y) = ((x as i32 - shot.origin.0) as usize, (y as i32 - shot.origin.1) as usize);
        let at = (y * shot.width as usize + x) * 4;
        [shot.rgba[at], shot.rgba[at + 1], shot.rgba[at + 2], shot.rgba[at + 3]]
    }

    #[test]
    fn a_window_in_progress_is_live_and_getting_to_the_end_is_announced() {
        let mut sim = island();
        report(&mut sim, &[]);
        assert_eq!(sim.state()["owner"], Value::Null);
        report(&mut sim, &[(7, "Encoding", 0.25)]);
        let state = sim.state();
        assert_eq!((&state["owner"], &state["presentation"]), (&json!({ "module": "progress", "key": "7" }), &json!("compact")));
        let a = &state["activities"][0];
        assert_eq!((&a["kind"], &a["priority"], &a["progress"], &a["expandable"]), (&json!("live"), &json!(45), &json!(0.25), &json!(true)));
        report(&mut sim, &[(7, "Encoding", 0.5)]);
        assert_eq!(sim.state()["activities"][0]["progress"], 0.5);
        sim.run(1.5);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "the edge has moved there: {:?}", sim.update());

        // 100% comes once, and then the window is gone from the list: "Done" keeps its time
        report(&mut sim, &[(7, "Encoding", 1.0)]);
        let state = sim.state();
        let a = &state["activities"][0];
        assert_eq!(state["presentation"], "banner");
        assert_eq!((&a["kind"], &a["form"], &a["progress"]), (&json!("transient"), &json!("banner"), &json!(1.0)));
        report(&mut sim, &[]);
        sim.run(2.4);
        assert_eq!(sim.state()["presentation"], "banner");
        sim.run(0.2);
        assert_eq!(sim.state()["owner"], Value::Null);
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());
    }

    #[test]
    fn what_was_there_at_the_start_shows_but_is_not_announced_and_neither_is_a_repeat() {
        let mut sim = island();
        // The provider's first report: the one in progress is how things are, and shows.
        // The one at 100% is old news.
        report(&mut sim, &[(7, "Copying", 0.4), (8, "Finished long ago", 1.0)]);
        let state = sim.state();
        assert_eq!((&state["presentation"], &state["owner"]["key"], state["activities"].as_array().map(Vec::len)), (&json!("compact"), &json!("7"), Some(1)));
        // Explorer's dialog can sit at 100% report after report: still not news
        report(&mut sim, &[(7, "Copying", 0.5), (8, "Finished long ago", 1.0)]);
        assert_eq!(sim.state()["presentation"], "compact");
        // when the other gets there, that is
        report(&mut sim, &[(7, "Copying", 1.0), (8, "Finished long ago", 1.0)]);
        let state = sim.state();
        assert_eq!((&state["presentation"], &state["owner"]["key"]), (&json!("banner"), &json!("7")));
        // and a report that repeats it does not start "Done" over, with the window listed or not
        sim.run(1.5);
        report(&mut sim, &[(7, "Copying", 1.0)]);
        sim.run(0.5);
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Copying", 1.0)]);
        sim.run(0.6);
        assert_eq!(sim.state()["owner"], Value::Null, "2.6 s after it was first said");
        // the same window with a new job is live again, and its end is news again
        report(&mut sim, &[(7, "Copying more", 0.1)]);
        assert_eq!(sim.state()["presentation"], "compact");
        report(&mut sim, &[(7, "Copying more", 1.0)]);
        assert_eq!(sim.state()["presentation"], "banner");
    }

    #[test]
    fn done_leaves_the_open_view_by_itself_and_the_view_closes_after_the_last_row() {
        let mut sim = island();
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.9)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.5);
        assert_eq!(sim.state()["view"], "progress");
        // the only window gets to 100% while the view is open: its row says so for its time
        report(&mut sim, &[(7, "Encoding", 1.0)]);
        sim.run(0.5);
        report(&mut sim, &[]);
        sim.run(1.9);
        assert_eq!(sim.state()["view"], "progress");
        // then the row goes and the view with it, though no pointer moves and nothing else is drawn
        sim.run(0.2);
        let state = sim.state();
        assert_eq!((&state["view"], &state["owner"]), (&Value::Null, &Value::Null), "2.6 s after it got there");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());
    }

    #[test]
    fn with_pictures_the_view_is_wider_so_that_the_texts_of_a_row_keep_their_room() {
        let mut sim = island();
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.4)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.5);
        let with = glass(&mut sim).w;
        assert!(sim.ipc("shell", "config.set", json!({ "path": "modules.progress.previews", "value": false })).ok);
        sim.run(1.5);
        assert_eq!((with, glass(&mut sim).w), (500.0, 420.0), "with pictures, and without");
        // Wider by what a picture takes more than a mark, so the texts have the same room beside
        // either: the title, next to its value, more than the pill gives one (220), and
        // "Windows Explorer" is whole next to the button.
        let mut gfx = Gfx::new();
        let (value, small) = (THEME.secondary(THEME.body), THEME.secondary(THEME.small));
        let text = with - 2.0 * THEME.pad_panel - PICTURE.w - PICTURE_GAP;
        assert_eq!(text, 420.0 - 2.0 * THEME.pad_panel - MARK_COLUMN);
        let title = text - gfx.measure("100%", &value).w.max(gfx.measure("Done", &value).w) - 10.0;
        // (a file copy has the one button, any other app two)
        let (app, other) = (text - BUTTON - BUTTON_GAP, text - 2.0 * (BUTTON + BUTTON_GAP));
        assert!(other >= 110.0, "{other}");
        assert!(title >= 220.0 && app >= gfx.measure("Windows Explorer", &small).w, "{title} for a title, {app} for an app's name");
    }

    #[test]
    fn a_window_that_leaves_the_list_just_goes_and_odd_reports_do_no_harm() {
        let mut sim = island();
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Falling", 0.6)]);
        assert_eq!(sim.state()["owner"]["key"], "7");
        // its percentage fell, or stood still for a minute: the provider drops it
        report(&mut sim, &[]);
        let state = sim.state();
        assert_eq!((&state["owner"], state["activities"].as_array().map(Vec::len)), (&Value::Null, Some(0)));
        // Listed twice, not a number, out of range, with no title, app or icon.
        let odd = |id, fraction| window(id, "", " ", fraction, None);
        sim.send(SysEvent::WindowProgress(vec![odd(7, f32::NAN), odd(7, 0.5), odd(8, -3.0), odd(9, 0.5)]));
        let mut module = Progress::empty();
        module.windows.push(Window { info: odd(1, f32::NAN), since: 0.0, done: None, picture: RefCell::default(), asked: None });
        assert_eq!((module.windows[0].title(), module.windows[0].fraction()), ("Window", 0.0));
        let state = sim.state();
        let shown: Vec<_> = state["activities"].as_array().unwrap().iter().map(|a| (a["key"].as_str().unwrap(), a["progress"].as_f64().unwrap())).collect();
        assert_eq!(shown, [("7", 0.0), ("8", 0.0), ("9", 0.5)]);
        sim.run(1.0);
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "progress");
        // more than fits the screen is a matter for scrolling
        sim.send(SysEvent::WindowProgress((1..=40).map(|id| odd(id, 0.3)).collect()));
        sim.run(1.0);
        assert_eq!(glass(&mut sim).h, 640.0);
    }

    #[test]
    fn hostile_titles_stay_inside_the_glass() {
        let mut sim = island();
        report(&mut sim, &[]);
        for (name, title) in crate::sim::scenarios::HOSTILE {
            report(&mut sim, &[(7, title, 0.5)]);
            for _ in 0..6 {
                sim.run(0.9); // through the marquee's rests and travels
                let pill = glass(&mut sim);
                assert!((96.0..=440.0).contains(&pill.w) && pill.h == 34.0, "{name} in the pill: {pill:?}");
            }
            report(&mut sim, &[(7, title, 1.0)]);
            sim.run(0.8);
            let banner = glass(&mut sim);
            assert_eq!(sim.state()["presentation"], "banner", "{name}");
            assert!((200.0..=440.0).contains(&banner.w) && (48.0..=96.0).contains(&banner.h), "{name} done: {banner:?}");
            report(&mut sim, &[]);
            sim.run(2.0);
        }
    }

    #[test]
    fn pictures_are_asked_for_twice_a_second_a_row_and_only_while_the_view_is_open() {
        let mut sim = island();
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.4), (9, "Unpacking", 0.6)]);
        sim.run(1.0);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::WindowProgress]);
        assert_eq!(sim.commands(), NONE, "nothing is asked of a window while the view is closed");

        sim.click_pill();
        sim.run(1.0 / 60.0);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::WindowProgress, Capability::WindowPeek]);
        // each row asks at once, for twice its picture's box in pixels of the screen
        let first = sim.commands();
        assert_eq!(first, [7, 9].map(|window| Command::PeekWindow { window, max_width: 192, max_height: 120 }));
        // then every half second, and never sooner
        let mut asked = vec![sim.now()];
        for _ in 0..180 {
            sim.run(1.0 / 60.0);
            let now = sim.now();
            asked.extend(sim.commands().iter().filter(|c| matches!(c, Command::PeekWindow { window: 7, .. })).map(|_| now));
        }
        let gaps: Vec<f64> = asked.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(gaps.len() >= 5 && gaps.iter().all(|gap| (0.5..0.53).contains(gap)), "{gaps:?}");
        assert!(!sim.update().animating, "and between two requests the island sleeps");

        // the answer is drawn in the row: the first row's picture is at the left of the panel
        let panel = glass(&mut sim);
        let (x, y) = (panel.x + 20.0 + PICTURE.w / 2.0, panel.y + 20.0 + ROW / 2.0);
        assert!(pixel(&sim, x, y)[0] < 80, "no picture yet: {:?}", pixel(&sim, x, y));
        let red = picture(8, 5, |_, _| [255, 0, 0]);
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 7, image: Some(red) }));
        assert_eq!(pixel(&sim, x, y), [255, 0, 0, 255]);
        // a window that cannot be pictured right now keeps the picture it has
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 7, image: None }));
        sim.send(SysEvent::WindowPeek(WindowPeek { window: 1234, image: None }));
        assert_eq!(pixel(&sim, x, y), [255, 0, 0, 255]);

        // closed: no more requests, the provider is let go
        sim.key(crate::sys::Key::Escape);
        sim.run(0.1);
        sim.commands();
        sim.run(3.0);
        assert_eq!(sim.commands(), NONE);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::WindowProgress]);
        // opened again later, the old picture is not passed off as a live one
        sim.click_pill();
        sim.run(0.5);
        assert!(pixel(&sim, x, y)[0] < 80, "{:?}", pixel(&sim, x, y));
    }

    #[test]
    fn a_picture_is_kept_only_while_the_view_is_open() {
        let mut module = Progress::empty();
        let wall = crate::app::WallClock { unix_secs: 0.0, utc_offset_secs: 0 };
        let config = crate::config::Config::default();
        let tell = |module: &mut Progress, open: bool, event: SysEvent| {
            crate::modules::testing::with_cx(&META, &config, 1.0, wall, |cx| {
                cx.view = open.then_some("7");
                module.event(&event, cx)
            });
        };
        let report = || SysEvent::WindowProgress(vec![window(7, "App", "Encoding", 0.4, None)]);
        let answer = || SysEvent::WindowPeek(WindowPeek { window: 7, image: Some(picture(2, 2, |_, _| [9, 9, 9])) });
        tell(&mut module, false, report());
        // an answer that comes after the view has closed is not kept
        tell(&mut module, false, answer());
        assert!(module.windows[0].picture.borrow().is_none());
        tell(&mut module, true, answer());
        tell(&mut module, true, report());
        assert!(module.windows[0].picture.borrow().is_some(), "while it is open, the picture stays from report to report");
        // the island asks what to show in the update in which the view closes: nothing is kept until another report
        crate::modules::testing::with_cx(&META, &config, 1.0, wall, |cx| module.activities(cx, &mut Vec::new()));
        assert!(module.windows[0].picture.borrow().is_none(), "closed: it goes at once");
        tell(&mut module, false, report());
        assert!(module.windows[0].asked.is_none());
    }

    #[test]
    fn previews_can_be_switched_off() {
        let mut sim = island();
        assert!(sim.ipc("shell", "config.set", json!({ "path": "modules.progress.previews", "value": false })).ok);
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.4)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(2.0);
        assert_eq!(sim.state()["view"], "progress");
        assert_eq!(sim.commands(), NONE);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::WindowProgress]);
        // and on again while the view is open: the pictures start
        assert!(sim.ipc("shell", "config.set", json!({ "path": "modules.progress.previews", "value": true })).ok);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::PeekWindow { window: 7, max_width: 192, max_height: 120 }]);
        assert!(sim.app().needs().contains(&Capability::WindowPeek));
    }

    #[test]
    fn show_window_brings_the_window_up_and_the_view_makes_way() {
        let mut sim = island();
        assert!(sim.ipc("shell", "config.set", json!({ "path": "modules.progress.previews", "value": false })).ok);
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.4), (9, "Unpacking", 0.6)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.5);
        let panel = glass(&mut sim);
        assert_eq!((panel.w, panel.h), (420.0, 2.0 * 20.0 + 2.0 * ROW + ROW_GAP));
        // the button of the second row: at the right of its last line
        sim.click(panel.right() - 20.0 - BUTTON / 2.0, panel.y + 20.0 + ROW + ROW_GAP + ROW - 14.0);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::FocusWindow(9)]);
        assert_eq!(sim.state()["view"], Value::Null);
    }

    #[test]
    fn not_progress_mutes_the_app_for_good_until_it_is_brought_back() {
        let dir = std::env::temp_dir().join(format!("isle-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut sim = island().with_env(crate::app::Env { data_dir: Some(dir.clone()), ..Default::default() });
        let list = |photo: f32| {
            let copy = WindowProgress { source: ProgressSource::FileOperation, ..window(8, "Photo viewer", "File operation", 0.3, None) };
            SysEvent::WindowProgress(vec![window(7, "Photo viewer", "a.jpg", photo, None), copy])
        };
        let keys = |sim: &mut Sim| sim.state()["activities"].as_array().unwrap().iter().map(|a| a["key"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        report(&mut sim, &[]);
        sim.send(list(0.5));
        assert_eq!(keys(&mut sim), ["7", "8"]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.0);
        let panel = glass(&mut sim);
        sim.click(panel.right() - 20.0 - BUTTON - BUTTON_GAP - BUTTON / 2.0, panel.y + 20.0 + ROW - 14.0);
        sim.run(1.0);
        assert_eq!(keys(&mut sim), ["8"], "a file copy is not a guess, whatever app shows it");
        assert_eq!(glass(&mut sim).h, 2.0 * 20.0 + ROW + ROW_GAP + HEADING + MUTED_ROW, "and the app is listed under the rows");
        sim.ipc("shell", "close", Value::Null);
        sim.send(list(1.0));
        assert_eq!(sim.state()["presentation"], "compact", "no \"Done\" for it");

        // after a restart too; the way back is the tile, for nothing of it is on the island
        sim.restart(5.0);
        report(&mut sim, &[]);
        let photo = |fraction| SysEvent::WindowProgress(vec![window(7, "Photo viewer", "a.jpg", fraction, None)]);
        sim.send(photo(0.6));
        assert_eq!(keys(&mut sim), Vec::<String>::new());
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(sim.click_tile("progress"));
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "progress");
        let panel = glass(&mut sim);
        sim.click(panel.right() - 20.0 - UNMUTE / 2.0, panel.center().y + HEADING / 2.0);
        sim.run(0.5);
        assert_eq!(keys(&mut sim), ["7"], "it is back");
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(!sim.click_tile("progress"), "nothing is muted: no tile");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_click_on_done_brings_the_window_up() {
        let mut sim = island();
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.9)]);
        report(&mut sim, &[(7, "Encoding", 1.0)]);
        sim.run(0.8);
        sim.click_pill();
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::FocusWindow(7)]);
        let state = sim.state();
        assert_eq!((&state["owner"], &state["view"]), (&Value::Null, &Value::Null), "and \"Done\" has been seen");
    }

    #[test]
    fn at_150_percent_a_picture_is_asked_for_in_the_pixels_of_that_screen() {
        let mut sim = island();
        let mut display = crate::sim::reference();
        display.scale = 1.5;
        sim.send(SysEvent::Display(display));
        report(&mut sim, &[]);
        report(&mut sim, &[(7, "Encoding", 0.4)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::PeekWindow { window: 7, max_width: 288, max_height: 180 }]);
    }
}

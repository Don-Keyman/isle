//! Downloads: what the browsers are fetching into the Downloads folder, and what they have
//! finished. A download in flight is a live activity; a finished one is announced, and a
//! click on that shows the file in its folder. The open view lists this session's downloads.
//!
//! What the provider sends: every download in flight on each report, usually without a
//! total (a partial file does not say how big it will get), and each one that ended once,
//! as finished or cancelled.

use super::activities::kit::{self, Mark, Outcome};
use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::color::Color;
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::{Capability, Command, DownloadItem, DownloadPhase, SysEvent};
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "downloads",
    name: "Downloads",
    about: "Browser downloads in progress and finished.",
    icon: Icon::Download,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Downloads::default())
}

/// How long "Downloaded .." shows. It is meant to be clicked, and the only way to the file
/// while nothing else is in flight.
const DONE_SHOWS: f64 = 5.0;
/// The widest a speed gets in the pill: three digits and the widest unit.
const WIDEST_SPEED: &str = "000 MB/s";
/// The finished downloads the view remembers.
const KEPT: usize = 50;
/// The open view: its width, the lines of a row, the space between two rows, the icon's
/// column. It is as wide as the App progress view with its pictures: a finished download's
/// name shares its line with the button, and has more room there than the pill gives it.
const VIEW_WIDTH: f32 = 440.0;
const HEAD: f32 = 24.0;
const LINE: f32 = 18.0;
const BAR_BAND: f32 = 14.0;
const ROW_GAP: f32 = 14.0;
const MARK_COLUMN: f32 = 28.0;
/// The button of a finished download, and the space between the name and it.
const BUTTON: f32 = 116.0;
const NAME_GAP: f32 = 12.0;

/// What to call a download: its file name, if it has one.
fn name(item: &DownloadItem) -> &str {
    Some(item.name.trim()).filter(|name| !name.is_empty()).unwrap_or("Download")
}

/// What the banner of a finished download says.
fn announcement(item: &DownloadItem) -> String {
    if item.name.trim().is_empty() {
        "Download finished".into()
    } else {
        format!("Downloaded {}", item.name.trim())
    }
}

/// How far along it is, 0 to 1, when the total is known.
fn fraction(item: &DownloadItem) -> Option<f32> {
    let total = item.total.filter(|total| *total > 0)?;
    Some((item.bytes as f64 / total as f64).min(1.0) as f32)
}

struct Active {
    item: DownloadItem,
    /// When it was first seen.
    since: f64,
    /// Names it on the island: over the pipe anyone can read the names of what shows there,
    /// and a path is nobody's business.
    serial: u64,
}

struct Finished {
    item: DownloadItem,
    /// When it finished: "Downloaded .." shows from then.
    at: f64,
    /// Tells its banner from any other.
    serial: u64,
}

#[derive(Default)]
struct Downloads {
    active: Vec<Active>,
    /// This session's finished downloads, the oldest first.
    finished: Vec<Finished>,
    /// The paths the last report gave as just finished: a report that repeats them is no news.
    just: Vec<String>,
    /// The provider has reported once since the module was switched on.
    reported: bool,
    serial: u64,
}

impl Downloads {
    /// The download in flight that a key of the island names (`get:<n>`).
    fn in_flight(&self, key: &str) -> Option<&DownloadItem> {
        let serial = key.strip_prefix("get:")?.parse::<u64>().ok()?;
        self.active.iter().find(|active| active.serial == serial).map(|active| &active.item)
    }

    /// The finished download whose banner a key names (`got:<n>`).
    fn announced(&self, key: &str) -> Option<&DownloadItem> {
        let serial = key.strip_prefix("got:")?.parse::<u64>().ok()?;
        self.finished.iter().find(|done| done.serial == serial).map(|done| &done.item)
    }

    /// The open view: what is in flight, then what has finished, the newest first.
    fn draw_view(&mut self, ui: &mut Ui) {
        let rows = self.active.len() + self.finished.len();
        if rows == 0 {
            return ui.close(); // the only one was cancelled: nothing to look at
        }
        let body = ui.rect().inset(THEME.pad_panel);
        let content = self.content_height();
        let mut reveal = None;
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        ui.scroll("downloads", Rect { w: body.w + 10.0, ..body }, content, |ui| {
            // a panel is never under 120 high: in one that is taller than its content, that sits in the middle
            let mut y = ui.rect().y + ((ui.rect().h - content) / 2.0).max(0.0).round();
            let mut row = |height: f32| {
                let row = Rect { x: body.x, y, w: body.w, h: height };
                y += height + ROW_GAP;
                row
            };
            for active in &self.active {
                draw_active(ui, row(active_height(&active.item)), &active.item);
            }
            for done in self.finished.iter().rev() {
                ui.scope(done.serial, |ui| {
                    if draw_finished(ui, row(HEAD + LINE), &done.item) {
                        reveal = Some(done.item.path.clone());
                    }
                });
            }
        });
        if let Some(path) = reveal {
            ui.send(Command::RevealPath(path));
            ui.close(); // or the view would lie over the folder that opens
        }
    }

    fn content_height(&self) -> f32 {
        let active = self.active.iter().map(|a| active_height(&a.item) + ROW_GAP).sum::<f32>();
        (active + self.finished.len() as f32 * (HEAD + LINE + ROW_GAP) - ROW_GAP).max(0.0)
    }
}

fn active_height(item: &DownloadItem) -> f32 {
    HEAD + LINE + if fraction(item).is_some() { BAR_BAND } else { 0.0 }
}

/// The first line of a row, with its icon: the box for the name, and the box under it for the rest.
fn row_head(ui: &mut Ui, row: Rect, icon: Icon, color: Color) -> (Rect, Rect) {
    let (head, rest) = row.split_top(HEAD);
    let (mark, head) = head.split_left(MARK_COLUMN);
    ui.icon(Rect { x: mark.x, y: mark.center().y - 9.0, w: 18.0, h: 18.0 }, icon, color);
    (head, Rect { x: rest.x + MARK_COLUMN, w: (rest.w - MARK_COLUMN).max(0.0), ..rest })
}

/// A download in flight: its name and speed, how much has come, and the bar if the total is known.
fn draw_active(ui: &mut Ui, row: Rect, item: &DownloadItem) {
    let (small, value) = (THEME.secondary(THEME.small), THEME.secondary(THEME.body));
    let (head, rest) = row_head(ui, row, Icon::Download, THEME.sky);
    let room = ui.measure(WIDEST_SPEED, &value).w;
    let (title, speed) = head.split_right(room + 10.0);
    ui.label_in(speed, &kit::speed(item.bytes_per_sec), Align::Right, &value);
    ui.label(title, name(item), &THEME.primary(THEME.body));
    let (line, band) = rest.split_top(LINE);
    let got = match item.total.filter(|total| *total > 0) {
        Some(total) => format!("{} of {}", kit::bytes(item.bytes), kit::bytes(total)),
        None => kit::bytes(item.bytes),
    };
    ui.label(line, &got, &small);
    if let Some(fraction) = fraction(item) {
        ui.progress_bar(Rect { y: band.y + 6.0, h: 4.0, ..band }, fraction, THEME.sky);
    }
}

/// A finished download: its name and size, and the button that shows it in its folder.
/// True when that was clicked.
fn draw_finished(ui: &mut Ui, row: Rect, item: &DownloadItem) -> bool {
    let (row, button) = row.split_right(BUTTON);
    let (head, rest) = row_head(ui, row, Icon::File, THEME.mute);
    ui.label(Rect { w: (head.w - NAME_GAP).max(0.0), ..head }, name(item), &THEME.primary(THEME.body));
    ui.label(rest.split_top(LINE).0, &kit::bytes(item.bytes), &THEME.secondary(THEME.small));
    ui.button("show", Rect::from_center(button.center(), size(BUTTON, 28.0)), "Show in folder")
}

impl Module for Downloads {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Downloads]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        let SysEvent::Downloads(list) = event else { return };
        // Nothing is announced for what the provider reports when it starts.
        let first = !std::mem::replace(&mut self.reported, true);
        let before = std::mem::take(&mut self.active);
        let mut just = Vec::new();
        for item in list {
            match item.phase {
                DownloadPhase::Active if self.active.iter().all(|a| a.item.path != item.path) => {
                    let known = before.iter().find(|a| a.item.path == item.path).map(|a| (a.since, a.serial));
                    let (since, serial) = known.unwrap_or_else(|| {
                        self.serial += 1;
                        (cx.now, self.serial)
                    });
                    self.active.push(Active { item: item.clone(), since, serial });
                }
                DownloadPhase::Finished => {
                    if !self.just.contains(&item.path) && !just.contains(&item.path) {
                        self.serial += 1;
                        let at = if first { f64::NEG_INFINITY } else { cx.now };
                        self.finished.push(Finished { item: item.clone(), at, serial: self.serial });
                    }
                    just.push(item.path.clone());
                }
                // cancelled, or listed twice: it is simply no longer in flight
                DownloadPhase::Active | DownloadPhase::Cancelled => {}
            }
        }
        self.just = just;
        let extra = self.finished.len().saturating_sub(KEPT);
        self.finished.drain(..extra);
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        for active in &self.active {
            let live = Activity::live(format!("get:{}", active.serial), 45, active.since).accent(THEME.sky).expandable();
            // no total, no telling how far: the segment travels
            out.push(match fraction(&active.item) {
                Some(fraction) => live.progress(fraction),
                None => live.busy(),
            });
        }
        for done in self.finished.iter().filter(|done| done.at + DONE_SHOWS > cx.now) {
            let banner = Activity::transient(format!("got:{}", done.serial), 100, done.at, done.at + DONE_SHOWS);
            out.push(banner.accent(THEME.mint).progress(1.0).banner());
        }
    }

    /// A click on "Downloaded .." shows the file in its folder. A click on a download in
    /// flight opens the view (the island does that).
    fn click(&mut self, key: &str, cx: &mut Cx) -> bool {
        let serial = key.strip_prefix("got:").and_then(|serial| serial.parse::<u64>().ok());
        let Some(done) = self.finished.iter_mut().find(|done| Some(done.serial) == serial) else { return false };
        done.at = f64::NEG_INFINITY; // it has been seen
        cx.send(Command::RevealPath(done.item.path.clone()));
        true
    }

    fn measure(&self, key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Expanded => size(VIEW_WIDTH, self.content_height() + 2.0 * THEME.pad_panel),
            Presentation::Compact => match self.in_flight(key) {
                Some(item) => kit::pill_size(gfx, name(item), WIDEST_SPEED),
                None => presentation.default_size(),
            },
            Presentation::Banner => match self.announced(key) {
                Some(item) => kit::banner_size(gfx, &announcement(item), &kit::bytes(item.bytes)),
                None => presentation.default_size(),
            },
            Presentation::Minimal => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        let mark = Mark::Icon(Icon::Download);
        match presentation {
            Presentation::Expanded => self.draw_view(ui), // whatever it was opened for: the view shows them all
            Presentation::Compact | Presentation::Minimal => {
                let Some(item) = self.in_flight(key) else { return };
                if presentation == Presentation::Compact {
                    kit::pill(ui, mark, THEME.sky, name(item), &kit::speed(item.bytes_per_sec), WIDEST_SPEED);
                } else {
                    kit::bubble(ui, mark, THEME.sky, fraction(item), true);
                }
            }
            Presentation::Banner => {
                let Some(item) = self.announced(key) else { return };
                let at = kit::banner(ui, &announcement(item), &kit::bytes(item.bytes));
                kit::badge(ui, at, Outcome::Done);
            }
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("download", scenario_download), ("hostile", scenario_hostile), ("view", scenario_view)]
    }
}

// ---- scenarios ----

const MB: u64 = 1024 * 1024;
const FOLDER: &str = r"C:\Users\me\Downloads";

/// A download as the provider reports it: Chrome's partial file while it is in flight.
fn download(file: &str, megabytes: f64, speed: f64, phase: DownloadPhase) -> DownloadItem {
    let partial = if phase == DownloadPhase::Active { ".crdownload" } else { "" };
    DownloadItem {
        path: format!("{FOLDER}\\{file}{partial}"),
        name: file.into(),
        bytes: (megabytes * MB as f64) as u64,
        total: None,
        bytes_per_sec: speed * MB as f64,
        phase,
    }
}

/// One download from its start to the click on its banner.
fn scenario_download(sim: &mut Sim) {
    sim.columns = 4;
    sim.send(SysEvent::Downloads(vec![]));
    sim.run(0.5);
    sim.snap("the provider starts: nothing");
    let file = "ubuntu-26.04-desktop-amd64.iso";
    sim.send(SysEvent::Downloads(vec![download(file, 0.4, 0.0, DownloadPhase::Active)]));
    sim.sequence("a download begins: no total, so a segment travels", 0.9, 3);
    for (megabytes, speed) in [(48.0, 11.8), (310.0, 0.62), (2900.0, 104.0)] {
        sim.send(SysEvent::Downloads(vec![download(file, megabytes, speed, DownloadPhase::Active)]));
        sim.run(1.0);
        sim.snap(&format!("at {speed} MB a second: the pill keeps its width"));
    }
    sim.send(SysEvent::Downloads(vec![download(file, 5910.0, 0.0, DownloadPhase::Finished)]));
    sim.sequence("finished", 0.5, 2);
    sim.send(SysEvent::Downloads(vec![]));
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.6);
    sim.snap("a click on the banner shows the file in its folder: the banner goes");
    // a download whose total is known shows real progress
    let known = DownloadItem { total: Some(80 * MB), ..download("setup.exe", 28.0, 3.1, DownloadPhase::Active) };
    sim.send(SysEvent::Downloads(vec![known.clone()]));
    sim.run(1.2);
    sim.snap("with a total: the edge is real progress");
    sim.send(SysEvent::Downloads(vec![known, download("notes.pdf", 0.3, 0.25, DownloadPhase::Active)]));
    sim.run(1.2);
    sim.snap("two at once: the newer has the pill");
    sim.send(SysEvent::Downloads(vec![DownloadItem { phase: DownloadPhase::Cancelled, ..download("setup.exe", 28.0, 0.0, DownloadPhase::Active) }]));
    sim.run(1.2);
    sim.snap("both cancelled: they just go");
}

/// File names nobody chose to be nice to a layout.
fn scenario_hostile(sim: &mut Sim) {
    sim.columns = 4;
    sim.send(SysEvent::Downloads(vec![]));
    for (label, text) in crate::sim::scenarios::HOSTILE {
        sim.send(SysEvent::Downloads(vec![download(text, 12.0, 3.1, DownloadPhase::Active)]));
        sim.run(1.0);
        sim.snap(&format!("{label}, in the pill"));
        sim.run(4.0);
        sim.snap(&format!("{label}, 4 s on"));
        sim.send(SysEvent::Downloads(vec![download(text, 12.0, 0.0, DownloadPhase::Finished)]));
        sim.run(1.0);
        sim.snap(&format!("{label}, finished"));
        sim.send(SysEvent::Downloads(vec![]));
        sim.run(4.7);
    }
    // numbers nobody chose either
    let odd = DownloadItem { bytes: u64::MAX, total: Some(0), bytes_per_sec: f64::NAN, ..download("odd.bin", 1.0, 1.0, DownloadPhase::Active) };
    sim.send(SysEvent::Downloads(vec![odd]));
    sim.run(1.0);
    sim.snap("a speed that is not a number, a size beyond any disk");
}

/// The open view: this session's downloads.
fn scenario_view(sim: &mut Sim) {
    sim.columns = 3;
    sim.send(SysEvent::Downloads(vec![]));
    let iso = |megabytes: f64| download("ubuntu-26.04-desktop-amd64.iso", megabytes, 11.8, DownloadPhase::Active);
    let setup = DownloadItem { total: Some(80 * MB), ..download("setup.exe", 28.0, 3.1, DownloadPhase::Active) };
    for (file, megabytes) in [("notes.pdf", 0.3), ("Holiday photos 2026 (edited, full size).zip", 1840.0)] {
        sim.send(SysEvent::Downloads(vec![iso(10.0), download(file, megabytes, 0.0, DownloadPhase::Finished)]));
        sim.run(5.5);
    }
    sim.send(SysEvent::Downloads(vec![iso(48.0), setup.clone()]));
    sim.run(1.0);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("two in flight, two finished");
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    // the button of the first finished row, under the two that are in flight
    let button = (of("x") + of("w") - 78.0, of("y") + 20.0 + (42.0 + 14.0) + (56.0 + 14.0) + 21.0);
    sim.move_to(button.0, button.1);
    sim.run(0.4);
    sim.snap("pointer over \"Show in folder\"");
    sim.leave();
    sim.send(SysEvent::Downloads(vec![iso(60.0), DownloadItem { bytes: 80 * MB, phase: DownloadPhase::Finished, ..setup }]));
    sim.run(0.8);
    sim.snap("one finishes while the view is open: it joins the finished ones");
    sim.click(button.0, button.1 - 14.0);
    sim.run(0.8);
    sim.snap("\"Show in folder\" clicked: the view makes way");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::WallClock;
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use serde_json::{json, Value};
    use DownloadPhase::{Active as InFlight, Cancelled, Finished as Done};

    /// No command at all.
    const NONE: [Command; 0] = [];

    /// The island with this module alone: nothing else to show, so idle is an empty pill.
    fn island() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn report(sim: &mut Sim, list: Vec<DownloadItem>) {
        sim.send(SysEvent::Downloads(list));
    }

    fn glass(sim: &mut Sim) -> Rect {
        let state = sim.state();
        let of = |side: &str| state["glass"][side].as_f64().unwrap_or(f64::NAN) as f32;
        Rect { x: of("x"), y: of("y"), w: of("w"), h: of("h") }
    }

    #[test]
    fn a_download_is_live_while_it_runs_and_announced_when_it_has_finished() {
        let mut sim = island();
        report(&mut sim, vec![]);
        assert_eq!(sim.state()["owner"], Value::Null);
        report(&mut sim, vec![download("a.zip", 1.0, 2.5, InFlight)]);
        let state = sim.state();
        assert_eq!(state["owner"], json!({ "module": "downloads", "key": "get:1" }));
        assert!(!state.to_string().contains("Users"), "its path is not for everyone on the pipe");
        let a = &state["activities"][0];
        // no total is known, so there is no telling how far it is: the segment travels
        assert_eq!((&a["kind"], &a["priority"], &a["busy"], &a["progress"], &a["expandable"]), (&json!("live"), &json!(45), &json!(true), &Value::Null, &json!(true)));
        sim.run(1.0);
        // (the island moves it: a step every sixtieth of a second, on a wake of its own)
        let update = sim.update();
        assert!(update.redraw && update.next_wake.is_some_and(|wake| (wake - 1.0 / 60.0).abs() < 0.001), "{update:?}");
        let width = glass(&mut sim).w;
        // whatever the speed, the pill keeps its width
        for speed in [0.0, 0.004, 9.94, 9.96, 104.0, 999.0] {
            report(&mut sim, vec![download("a.zip", 10.0, speed, InFlight)]);
            sim.run(0.5);
            assert_eq!(glass(&mut sim).w, width, "at {speed} MB a second");
        }
        // with a total the edge is real progress
        report(&mut sim, vec![DownloadItem { total: Some(40 * MB), ..download("a.zip", 10.0, 2.5, InFlight) }]);
        let a = sim.state()["activities"][0].take();
        assert_eq!((&a["busy"], &a["progress"], &a["key"]), (&json!(false), &json!(0.25), &json!("get:1")));
        sim.run(1.5);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());

        // finished: reported once, under its final name
        report(&mut sim, vec![download("a.zip", 40.0, 0.0, Done)]);
        let state = sim.state();
        let a = &state["activities"][0];
        assert_eq!(state["presentation"], "banner");
        assert_eq!((&a["kind"], &a["form"], &a["progress"], &a["key"]), (&json!("transient"), &json!("banner"), &json!(1.0), &json!("got:2")));
        report(&mut sim, vec![]);
        sim.run(4.9);
        assert_eq!(sim.state()["presentation"], "banner");
        sim.run(0.2);
        assert_eq!(sim.state()["owner"], Value::Null);
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "{:?}", sim.update());
    }

    #[test]
    fn nothing_is_announced_for_the_first_report_or_for_one_that_repeats() {
        let mut sim = island();
        // what the provider finds when it starts: the one in flight shows, the finished one is old news
        report(&mut sim, vec![download("old.zip", 5.0, 0.0, Done), download("b.zip", 1.0, 1.0, InFlight)]);
        let state = sim.state();
        assert_eq!((&state["presentation"], state["activities"].as_array().map(Vec::len)), (&json!("compact"), Some(1)));
        report(&mut sim, vec![]);
        // one that finishes later is news
        report(&mut sim, vec![download("new.zip", 5.0, 0.0, Done)]);
        assert_eq!(sim.state()["presentation"], "banner");
        // a report that says it again is not: "Downloaded" does not start over, and it is listed once
        sim.run(4.5);
        report(&mut sim, vec![download("new.zip", 5.0, 0.0, Done), download("new.zip", 5.0, 0.0, Done)]);
        sim.run(0.6);
        assert_eq!(sim.state()["owner"], Value::Null, "5.1 s after it was first said");
        // the same file fetched once more, later, is a download like any other
        report(&mut sim, vec![]);
        report(&mut sim, vec![download("new.zip", 5.0, 0.0, Done)]);
        assert_eq!(sim.state()["owner"]["key"], "got:4");
    }

    #[test]
    fn a_click_on_the_banner_shows_the_file_in_its_folder() {
        let mut sim = island();
        report(&mut sim, vec![]);
        report(&mut sim, vec![download("a.zip", 5.0, 0.0, Done)]);
        sim.run(0.8);
        sim.click_pill();
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::RevealPath(r"C:\Users\me\Downloads\a.zip".into())]);
        let state = sim.state();
        assert_eq!((&state["owner"], &state["view"]), (&Value::Null, &Value::Null), "and the banner has been seen");
    }

    #[test]
    fn a_cancelled_download_just_goes_and_odd_reports_do_no_harm() {
        let mut sim = island();
        report(&mut sim, vec![]);
        report(&mut sim, vec![download("a.zip", 1.0, 1.0, InFlight)]);
        report(&mut sim, vec![download("a.zip", 1.0, 0.0, Cancelled)]);
        let state = sim.state();
        assert_eq!((&state["owner"], state["activities"].as_array().map(Vec::len)), (&Value::Null, Some(0)));
        // no name, a size beyond any disk, a total of nothing, a speed that is not a number, listed twice
        let odd = DownloadItem { path: "x".into(), name: " ".into(), bytes: u64::MAX, total: Some(0), bytes_per_sec: f64::NAN, phase: InFlight };
        assert_eq!((name(&odd), fraction(&odd), kit::speed(odd.bytes_per_sec)), ("Download", None, "0 KB/s".to_string()));
        assert_eq!((announcement(&odd), announcement(&download("a.zip", 1.0, 0.0, Done))), ("Download finished".to_string(), "Downloaded a.zip".to_string()));
        assert_eq!(fraction(&DownloadItem { bytes: 9, total: Some(4), ..odd.clone() }), Some(1.0), "more than all of it is all of it");
        report(&mut sim, vec![odd.clone(), odd.clone(), DownloadItem { bytes_per_sec: f64::NEG_INFINITY, path: "y".into(), ..odd.clone() }]);
        assert_eq!(sim.state()["activities"].as_array().map(Vec::len), Some(2));
        sim.run(1.0);
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "downloads");
        // the only ones are cancelled while the view is open: it has nothing left to show
        report(&mut sim, vec![]);
        sim.run(0.5);
        assert_eq!(sim.state()["view"], Value::Null);
    }

    #[test]
    fn hostile_names_stay_inside_the_glass() {
        let mut sim = island();
        report(&mut sim, vec![]);
        for (label, text) in crate::sim::scenarios::HOSTILE {
            report(&mut sim, vec![download(text, 12.0, 3.1, InFlight)]);
            for _ in 0..6 {
                sim.run(0.9); // through the marquee's rests and travels
                let pill = glass(&mut sim);
                assert!((96.0..=440.0).contains(&pill.w) && pill.h == 34.0, "{label} in the pill: {pill:?}");
            }
            report(&mut sim, vec![download(text, 12.0, 0.0, Done)]);
            sim.run(0.8);
            let banner = glass(&mut sim);
            assert_eq!(sim.state()["presentation"], "banner", "{label}");
            assert!((200.0..=440.0).contains(&banner.w) && (48.0..=96.0).contains(&banner.h), "{label} finished: {banner:?}");
            report(&mut sim, vec![]);
            sim.run(4.5);
        }
    }

    #[test]
    fn the_view_lists_the_session_and_shows_a_file_in_its_folder() {
        let mut sim = island();
        report(&mut sim, vec![]);
        report(&mut sim, vec![download("first.pdf", 2.0, 0.0, Done)]);
        report(&mut sim, vec![download("second.pdf", 3.0, 0.0, Done)]);
        sim.run(5.5);
        report(&mut sim, vec![download("big.iso", 100.0, 12.0, InFlight)]);
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.5);
        let panel = glass(&mut sim);
        // the one in flight, then the finished ones, the newest first
        assert_eq!((panel.w, panel.h), (440.0, 2.0 * 20.0 + 3.0 * (HEAD + LINE) + 2.0 * ROW_GAP));
        // that wide, so that a finished download's name has more room next to its button than the pill gives one (220)
        assert!(panel.w - 2.0 * 20.0 - MARK_COLUMN - NAME_GAP - BUTTON >= 220.0);
        let button = |row: f32| (panel.right() - 20.0 - BUTTON / 2.0, panel.y + 20.0 + row * (HEAD + LINE + ROW_GAP) + (HEAD + LINE) / 2.0);
        // the row in flight has no button
        sim.click(button(0.0).0, button(0.0).1);
        sim.run(0.1);
        assert_eq!(sim.commands(), NONE);
        sim.click(button(1.0).0, button(1.0).1);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::RevealPath(r"C:\Users\me\Downloads\second.pdf".into())]);
        assert_eq!(sim.state()["view"], Value::Null, "the view makes way for the folder");
    }

    #[test]
    fn the_view_remembers_the_last_fifty() {
        let mut module = Downloads::default();
        let wall = WallClock { unix_secs: 0.0, utc_offset_secs: 0 };
        let mut report = |now: f64, list: Vec<DownloadItem>| with_cx(&META, &Config::default(), now, wall, |cx| module.event(&SysEvent::Downloads(list), cx));
        report(0.0, vec![]);
        for i in 0..60 {
            report(i as f64, vec![download(&format!("{i}.bin"), 1.0, 0.0, Done)]);
        }
        assert_eq!((module.finished.len(), module.finished[0].item.name.as_str(), module.finished[49].item.name.as_str()), (50, "10.bin", "59.bin"));
    }
}

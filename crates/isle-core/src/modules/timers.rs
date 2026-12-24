//! Timers: countdown timers and one stopwatch.
//!
//! Time is counted on `cx.now`, so setting the PC's clock changes no timer. The running and
//! paused ones are saved in `timers.json` whenever one changes, with wall-clock times, so
//! they go on across a restart. `tick` runs when a timer ends; the digits ask for their own
//! redraws in `draw`.
//!
//! shortcut: `cx.now` is taken to go on while the PC sleeps (the shell reads it from
//! `Instant`, on Windows QueryPerformanceCounter, documented to count sleep); not tried on
//! a PC that had slept. Should it stop there, timers end late by the time asleep: then add the jump of the wall clock.
//!
//!   isle call timers start {"seconds":300,"label":"Tea"}     answers {"id":1}
//!   isle call timers list
//!   isle call timers pause {"id":1}                          resume and cancel likewise
//!   isle call timers clear                                  forgets those that are done
//!   isle call timers stopwatch {"action":"start"}            or "pause", "reset"

use super::state::StateFile;
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{rect, size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::ipc::Response;
use crate::sim::{scenarios::HOSTILE, Sim};
use crate::sys::{Command, Sound, SysEvent};
use crate::ui::{Ui, THEME};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

static META: ModuleMeta = ModuleMeta {
    id: "timers",
    name: "Timers",
    about: "Timers and a stopwatch.",
    icon: Icon::Timer,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Timers::empty())
}

const PRIORITY: u8 = 60;
/// A paused one waits behind music rather than holding the pill.
const PRIORITY_PAUSED: u8 = 35;
/// How long the banner shows.
const BANNER: f64 = 6.0;
/// The key of the banner, and of the view it opens.
const DONE: &str = "done";
/// The longest timer: 99:59:59.
const LONGEST: f64 = 359_999.0;
/// The most timers there can be, those that are done and still listed among them: they outlive
/// a restart, so a script gone wrong must not leave thousands. (The stopwatch does not count.)
const MOST: usize = 64;
/// The longest a stopwatch from the file can have been running: a year.
const LONGEST_WATCH: f64 = 366.0 * 86400.0;
/// Clock arithmetic is off by a fraction of a microsecond: a second counts as over this much early.
const SLACK: f64 = 1e-3;

/// Widest label in the pill before it scrolls, and the space between it and the time.
const LABEL_MAX: f32 = 160.0;
const LABEL_GAP: f32 = 10.0;

const VIEW_WIDTH: f32 = 340.0;
const PRESETS: [u32; 6] = [1, 5, 10, 15, 25, 45];
const BUTTON: f32 = 36.0;
const GAP: f32 = 8.0;
/// Between the parts of the view: the timer in front, the others, the presets.
const SECTION: f32 = 16.0;
const NAME: f32 = 20.0;
const NUMERALS: f32 = 44.0;
const BAR: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Run {
    /// A timer ends at this time; the stopwatch began at it. On the clock of `cx.now`,
    /// but in Unix seconds in the file.
    Running { at: f64 },
    /// Seconds left of a timer, or on the stopwatch.
    Paused { secs: f64 },
    /// The timer ended at this time on the clock of `cx.now`.
    #[serde(skip)]
    Done { at: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Timer {
    id: u64,
    label: Option<String>,
    /// How long it runs, in seconds. None is the stopwatch, which counts up.
    total: Option<f64>,
    run: Run,
    /// When it was started, on the clock of `cx.now`.
    #[serde(skip)]
    since: f64,
}

impl Timer {
    /// Seconds left, or on the stopwatch, at this time.
    fn secs(&self, now: f64) -> f64 {
        let secs = match (self.run, self.total) {
            (Run::Running { at }, Some(_)) => at - now,
            (Run::Running { at }, None) => now - at,
            (Run::Paused { secs }, _) => secs,
            (Run::Done { .. }, _) => 0.0,
        };
        secs.max(0.0)
    }

    /// The whole seconds shown. A timer rounds up, so it reads 0:00 only when it is over.
    fn shown(&self, now: f64) -> u64 {
        let secs = self.secs(now);
        (if self.total.is_some() { (secs - SLACK).ceil() } else { (secs + SLACK).floor() }) as u64
    }

    fn text(&self, now: f64) -> String {
        clock(self.shown(now))
    }

    /// Seconds until `text` changes. None while it stands still.
    fn changes_in(&self, now: f64) -> Option<f64> {
        let (secs, shown) = (self.secs(now), self.shown(now) as f64);
        let next = if self.total.is_some() { secs - (shown - 1.0) } else { shown + 1.0 - secs };
        matches!(self.run, Run::Running { .. }).then_some(next.max(0.0))
    }

    /// The part of the time that is left, 0 to 1. None for the stopwatch.
    fn fraction(&self, now: f64) -> Option<f32> {
        self.total.map(|total| (self.secs(now) / total).clamp(0.0, 1.0) as f32)
    }

    fn is_done(&self) -> bool {
        matches!(self.run, Run::Done { .. })
    }

    fn is_paused(&self) -> bool {
        matches!(self.run, Run::Paused { .. })
    }

    fn pause(&mut self, now: f64) {
        if matches!(self.run, Run::Running { .. }) {
            self.run = Run::Paused { secs: self.secs(now) };
        }
    }

    fn resume(&mut self, now: f64) {
        if let Run::Paused { secs } = self.run {
            self.run = Run::Running { at: if self.total.is_some() { now + secs } else { now - secs } };
        }
    }

    fn add_minute(&mut self) {
        let Some(total) = &mut self.total else { return };
        let more = (LONGEST - *total).clamp(0.0, 60.0);
        *total += more;
        match &mut self.run {
            Run::Running { at: secs } | Run::Paused { secs } => *secs += more,
            Run::Done { .. } => {}
        }
    }

    /// What to call it: its label, or what it is.
    fn name(&self) -> String {
        match (&self.label, self.total) {
            (Some(label), _) => label.clone(),
            (None, None) => "Stopwatch".into(),
            (None, Some(total)) if total % 60.0 == 0.0 && total < 3600.0 => format!("{} minute timer", total / 60.0),
            (None, Some(total)) => format!("{} timer", clock(total.ceil() as u64)),
        }
    }

    fn icon(&self) -> Icon {
        match (self.run, self.total) {
            (Run::Paused { .. }, _) => Icon::Pause,
            (_, Some(_)) => Icon::Timer,
            (_, None) => Icon::TimerReset,
        }
    }

    /// Amber while time passes, grey while it stands still.
    fn color(&self) -> crate::color::Color {
        if self.is_paused() { THEME.mute } else { THEME.amber }
    }

    /// Which of several comes first: running, paused, done, and the newest of each.
    fn rank(&self) -> (u8, f64) {
        match self.run {
            Run::Running { .. } => (2, self.since),
            Run::Paused { .. } => (1, self.since),
            Run::Done { at } => (0, at),
        }
    }

    /// Makes something read from a file safe to use, or says it is not.
    fn restored(mut self, wall: f64, now: f64) -> Option<Timer> {
        let total = self.total.unwrap_or(LONGEST);
        if !(total > 0.0 && total <= LONGEST) || self.id >= 1 << 53 {
            return None;
        }
        // (a clock that was set back while the island was off must not make a timer longer than it was)
        match (&mut self.run, self.total) {
            (Run::Running { at }, Some(total)) => *at = now + (*at - wall).min(total),
            (Run::Running { at }, None) => *at = now + (*at - wall).clamp(-LONGEST_WATCH, 0.0),
            (Run::Paused { secs }, _) => *secs = secs.clamp(0.0, total),
            (Run::Done { .. }, _) => return None,
        }
        self.since = now;
        Some(self)
    }
}

/// `m:ss`, or `h:mm:ss` from an hour up.
fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// What was clicked in the view.
enum Action {
    Pause(u64),
    Resume(u64),
    AddMinute(u64),
    Restart(u64),
    Remove(u64),
    Show(u64),
    Start(f64),
    Stopwatch,
}

struct Timers {
    /// In the order they were started.
    timers: Vec<Timer>,
    last_id: u64,
    /// The wall clock minus `cx.now` when the file was last in line with it.
    shift: f64,
    file: StateFile,
}

/// What turns a time on the clock of `cx.now` into Unix seconds.
fn shift(cx: &Cx) -> f64 {
    cx.wall.unix_secs - cx.now
}

impl Timers {
    fn empty() -> Timers {
        Timers { timers: Vec::new(), last_id: 0, shift: 0.0, file: StateFile::new("timers.json") }
    }

    fn find(&mut self, id: u64) -> Option<&mut Timer> {
        self.timers.iter_mut().find(|timer| timer.id == id)
    }

    /// The timer a view opened with `key` is about: the one with that id, the one that
    /// ended last, or else the first of all.
    fn focus(&self, key: &str) -> Option<&Timer> {
        let first = |done: bool| {
            let among = self.timers.iter().filter(|timer| !done || timer.is_done());
            among.max_by(|a, b| a.rank().partial_cmp(&b.rank()).unwrap_or(std::cmp::Ordering::Equal))
        };
        let named = self.timers.iter().find(|timer| timer.id.to_string() == key);
        named.or_else(|| first(key == DONE)).or_else(|| first(false))
    }

    /// Those whose end the banner is showing.
    fn just_done(&self, now: f64) -> impl Iterator<Item = &Timer> {
        self.timers.iter().filter(move |timer| matches!(timer.run, Run::Done { at } if at + BANNER > now))
    }

    /// There is room for no other timer.
    fn full(&self) -> bool {
        self.timers.iter().filter(|timer| timer.total.is_some()).count() >= MOST
    }

    /// Starts a timer, or the stopwatch (`total` None). Its id, or None when there are too many.
    fn begin(&mut self, label: Option<String>, total: Option<f64>, cx: &mut Cx) -> Option<u64> {
        if total.is_some() && self.full() {
            return None;
        }
        self.last_id += 1;
        let at = cx.now + total.unwrap_or(0.0);
        self.timers.push(Timer { id: self.last_id, label, total, run: Run::Running { at }, since: cx.now });
        self.changed(cx);
        Some(self.last_id)
    }

    /// Starts the stopwatch, or lets a paused one go on.
    fn start_stopwatch(&mut self, cx: &mut Cx) -> Option<u64> {
        match self.timers.iter_mut().find(|timer| timer.total.is_none()) {
            Some(stopwatch) => {
                stopwatch.resume(cx.now);
                let id = stopwatch.id;
                self.changed(cx);
                Some(id)
            }
            None => self.begin(None, None, cx),
        }
    }

    /// To be called after every change: saves, and sets the next wake.
    fn changed(&mut self, cx: &mut Cx) {
        self.save(cx);
        self.settle(cx);
    }

    /// Ends the timers that are over and asks to be woken when the next one is.
    fn settle(&mut self, cx: &mut Cx) {
        let now = cx.now;
        let running = |timer: &Timer| matches!(timer.run, Run::Running { .. });
        let over = |timer: &Timer| timer.total.is_some() && running(timer) && timer.secs(now) <= SLACK;
        let ended = self.timers.iter().any(over);
        if ended {
            // the ones that ended before and were never dismissed make way
            self.timers.retain(|timer| !matches!(timer.run, Run::Done { at } if at + BANNER <= now));
            for timer in self.timers.iter_mut().filter(|timer| over(timer)) {
                timer.run = Run::Done { at: now };
            }
            cx.send(Command::PlaySound(Sound::TimerDone));
        }
        // the PC's clock was set: the times in the file are off by as much
        if ended || (shift(cx) - self.shift).abs() > 1.0 {
            self.save(cx);
        }
        if self.timers.iter().any(running) {
            let ends = self.timers.iter().filter(|timer| timer.total.is_some() && running(timer));
            let next = ends.map(|timer| timer.secs(now)).fold(f64::INFINITY, f64::min);
            // (at least once a minute, to notice that)
            cx.wake_in(next.min(60.0));
        }
    }

    fn save(&mut self, cx: &Cx) {
        self.shift = shift(cx);
        let mut going: Vec<_> = self.timers.iter().filter(|timer| !timer.is_done()).cloned().collect();
        for timer in &mut going {
            if let Run::Running { at } = &mut timer.run {
                *at += self.shift;
            }
        }
        self.file.save(cx.data_dir, &going);
    }

    fn load(&mut self, cx: &Cx) {
        self.shift = shift(cx);
        for timer in self.file.load::<Timer>(cx.data_dir) {
            if timer.total.is_some() && self.full() {
                continue;
            }
            let timer = timer.restored(cx.wall.unix_secs, cx.now);
            if let Some(timer) = timer.filter(|timer| self.timers.iter().all(|other| other.id != timer.id)) {
                self.last_id = self.last_id.max(timer.id);
                self.timers.push(timer);
            }
        }
    }

    fn act(&mut self, action: Action, ui: &mut Ui) {
        let cx = &mut ui.cx;
        let now = cx.now;
        // The view then stays with the timer that was clicked, whatever it was opened with.
        let id = match action {
            Action::Start(_) | Action::Stopwatch => {
                let begun = match action {
                    Action::Start(total) => self.begin(None, Some(total), cx),
                    _ => self.start_stopwatch(cx),
                };
                let Some(id) = begun else { return };
                id
            }
            Action::Remove(id) => {
                self.timers.retain(|timer| timer.id != id);
                self.changed(cx);
                if self.timers.is_empty() {
                    cx.close();
                }
                return;
            }
            Action::Show(id) => id,
            Action::Pause(id) | Action::Resume(id) | Action::AddMinute(id) | Action::Restart(id) => {
                let Some(timer) = self.find(id) else { return };
                match action {
                    Action::Pause(_) => timer.pause(now),
                    Action::Resume(_) => timer.resume(now),
                    Action::AddMinute(_) => timer.add_minute(),
                    _ => (timer.run, timer.since) = (Run::Running { at: now + timer.total.unwrap_or(0.0) }, now),
                }
                self.changed(cx);
                id
            }
        };
        cx.open(&id.to_string());
    }

    /// How tall the view's content is. `draw_view` takes the same parts from top to bottom.
    fn view_height(&self, key: &str) -> f32 {
        let front = match self.focus(key) {
            Some(timer) => NAME + NUMERALS + if has_bar(timer) { GAP + BAR } else { 0.0 } + SECTION + BUTTON,
            None => NAME,
        };
        let others = match self.timers.len() {
            0 | 1 => 0.0,
            n => SECTION + (n - 1) as f32 * (BUTTON + GAP) - GAP,
        };
        let stopwatch = if self.timers.iter().any(|timer| timer.total.is_none()) { 0.0 } else { GAP + BUTTON };
        let heading = if self.timers.is_empty() { 0.0 } else { NAME + GAP };
        front + others + SECTION + heading + 2.0 * BUTTON + GAP + stopwatch
    }

    /// Draws the open view and says what was clicked.
    fn draw_view(&self, key: &str, ui: &mut Ui) -> Option<Action> {
        let now = ui.cx.now;
        let body = ui.rect();
        let mut y = body.y;
        // the next strip of the view, `gap` below the last
        let mut strip = |gap: f32, height: f32| {
            let strip = rect(body.x, y + gap, body.w, height);
            y = strip.bottom();
            strip
        };
        let mut action = None;
        let front = self.focus(key);
        match front {
            None => drop(ui.label(strip(0.0, NAME), "Start a timer", &THEME.primary(THEME.title))),
            Some(timer) => {
                let id = timer.id;
                ui.label(strip(0.0, NAME), &timer.name(), &THEME.secondary(THEME.body));
                let numerals = if timer.is_paused() { THEME.secondary(THEME.display) } else { THEME.primary(THEME.display) };
                let numerals = crate::gfx::TextStyle { weight: crate::gfx::Weight::Semibold, ..numerals };
                let text = if timer.is_done() { "Done".into() } else { timer.text(now) };
                ui.label(strip(0.0, NUMERALS), &text, &numerals);
                if has_bar(timer) {
                    ui.progress_bar(strip(GAP, BAR), timer.fraction(now).unwrap_or(0.0), timer.color());
                }
                let turn = if timer.is_paused() { ("Resume", Action::Resume(id)) } else { ("Pause", Action::Pause(id)) };
                let buttons = match (timer.is_done(), timer.total) {
                    (true, _) => vec![("Restart", Action::Restart(id)), ("Dismiss", Action::Remove(id))],
                    (false, Some(_)) => vec![turn, ("Add 1 min", Action::AddMinute(id)), ("Cancel", Action::Remove(id))],
                    (false, None) => vec![turn, ("Clear", Action::Remove(id))],
                };
                let row = strip(SECTION, BUTTON);
                let n = buttons.len();
                for (i, (label, what)) in buttons.into_iter().enumerate() {
                    if ui.button((id, label), column(row, i, n), label) {
                        action = Some(what);
                    }
                }
            }
        }
        let others = self.timers.iter().rev().filter(|timer| front.is_some_and(|front| front.id != timer.id));
        for (i, timer) in others.enumerate() {
            let row = strip(if i == 0 { SECTION } else { GAP }, BUTTON);
            if ui.tile_with_radius(("other", timer.id), row, THEME.radius_small).clicked {
                action = Some(Action::Show(timer.id));
            }
            let time = if timer.is_done() { "Done".into() } else { timer.text(now) };
            let style = if timer.is_paused() { THEME.secondary(THEME.body) } else { THEME.primary(THEME.body) };
            let (icon, rest) = row.inset_xy(12.0, 0.0).split_left(16.0);
            ui.icon(icon, timer.icon(), timer.color());
            let width = ui.measure(&time, &style).w;
            let (name, value) = rest.split_right(width);
            ui.label_in(value, &time, Align::Right, &style);
            ui.label(Rect { x: name.x + GAP, w: name.w - GAP - LABEL_GAP, ..name }, &timer.name(), &THEME.secondary(THEME.body));
        }
        if front.is_some() {
            // (or "1 min" under "Add 1 min" reads as more of the same)
            let heading = if self.full() { "Too many timers to start another" } else { "New timer" };
            ui.label(strip(SECTION, NAME), heading, &THEME.secondary(THEME.body));
        }
        for (r, minutes) in PRESETS.chunks(3).enumerate() {
            let row = strip(if r == 0 && front.is_none() { SECTION } else { GAP }, BUTTON);
            for (i, minutes) in minutes.iter().enumerate() {
                if ui.button(("preset", minutes), column(row, i, 3), &format!("{minutes} min")) {
                    action = Some(Action::Start(*minutes as f64 * 60.0));
                }
            }
        }
        if self.timers.iter().all(|timer| timer.total.is_some()) && ui.button("stopwatch", strip(GAP, BUTTON), "Stopwatch") {
            action = Some(Action::Stopwatch);
        }
        debug_assert!((y - body.y - self.view_height(key)).abs() < 0.5, "the view was not measured as it is drawn");
        if let Some(secs) = self.timers.iter().filter_map(|timer| timer.changes_in(now)).min_by(f64::total_cmp) {
            ui.wake_in(secs);
        }
        action
    }

    /// A request over the pipe. Err says what is wrong with it.
    fn request(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Result<Value, String> {
        let now = cx.now;
        match cmd {
            "start" => {
                let seconds = args.get("seconds").and_then(Value::as_f64).filter(|secs| *secs > 0.0).ok_or("seconds must be a number above 0")?;
                if seconds > LONGEST {
                    return Err(format!("seconds must be at most {LONGEST}"));
                }
                let label = match args.get("label") {
                    None | Some(Value::Null) => None,
                    Some(label) => Some(label.as_str().ok_or("label must be text")?.trim()),
                };
                let label = label.filter(|label| !label.is_empty()).map(|label| label.chars().take(300).collect());
                let id = self.begin(label, Some(seconds), cx).ok_or("too many timers")?;
                Ok(json!({ "id": id }))
            }
            "clear" => {
                self.timers.retain(|timer| !timer.is_done());
                self.changed(cx);
                Ok(Value::Null)
            }
            "list" => {
                let state = |timer: &Timer| match timer.run {
                    Run::Running { .. } => "running",
                    Run::Paused { .. } => "paused",
                    Run::Done { .. } => "done",
                };
                let timers = self.timers.iter().filter(|timer| timer.total.is_some()).map(|timer| {
                    json!({ "id": timer.id, "label": timer.label, "seconds": timer.total, "left": timer.secs(now), "state": state(timer) })
                });
                let stopwatch = self.timers.iter().find(|timer| timer.total.is_none());
                let stopwatch = stopwatch.map(|timer| json!({ "elapsed": timer.secs(now), "state": state(timer) }));
                Ok(json!({ "timers": timers.collect::<Vec<_>>(), "stopwatch": stopwatch }))
            }
            "stopwatch" => {
                let action = args.get("action").and_then(Value::as_str);
                match action {
                    Some("start") => drop(self.start_stopwatch(cx)),
                    Some("pause") => {
                        let stopwatch = self.timers.iter_mut().find(|timer| timer.total.is_none());
                        stopwatch.ok_or("the stopwatch is not running")?.pause(now);
                        self.changed(cx);
                    }
                    Some("reset") => {
                        self.timers.retain(|timer| timer.total.is_some());
                        self.changed(cx);
                    }
                    _ => return Err("action must be start, pause or reset".into()),
                }
                Ok(Value::Null)
            }
            _ => {
                let id = args.get("id").and_then(Value::as_u64).ok_or("id must be the number that start answered with")?;
                let timer = self.timers.iter_mut().find(|timer| timer.id == id && timer.total.is_some());
                let timer = timer.ok_or_else(|| format!("no such timer: {id}"))?;
                match cmd {
                    "cancel" => self.timers.retain(|timer| timer.id != id),
                    _ if timer.is_done() => return Err(format!("timer {id} is done")),
                    "pause" => timer.pause(now),
                    _ => timer.resume(now),
                }
                self.changed(cx);
                Ok(Value::Null)
            }
        }
    }
}

fn has_bar(timer: &Timer) -> bool {
    timer.total.is_some() && !timer.is_done()
}

/// Column `i` of `n` equal ones in `row`.
fn column(row: Rect, i: usize, n: usize) -> Rect {
    let w = (row.w - GAP * (n - 1) as f32) / n as f32;
    Rect { x: row.x + (w + GAP) * i as f32, w, ..row }
}

/// How wide a time is, whichever digits it has.
fn time_width(gfx: &mut Gfx, time: &str) -> f32 {
    let zeros: String = time.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    gfx.measure(&zeros, &THEME.primary(THEME.body)).w.ceil()
}

/// The two lines of the banner.
fn banner(done: &[&Timer]) -> (String, String) {
    let title = if done.len() == 1 { "Timer done".into() } else { format!("{} timers done", done.len()) };
    (title, done.iter().map(|timer| timer.name()).collect::<Vec<_>>().join(", "))
}

impl Module for Timers {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        self.load(cx);
        self.settle(cx);
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if matches!(event, SysEvent::Hotkey(id) if id == "timers.start-5") {
            self.begin(None, Some(300.0), cx);
        }
    }

    fn tick(&mut self, cx: &mut Cx) {
        self.settle(cx);
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        // (newest first: after a restart they all have the same `since`)
        for timer in self.timers.iter().rev().filter(|timer| !timer.is_done()) {
            let priority = if timer.is_paused() { PRIORITY_PAUSED } else { PRIORITY };
            let activity = Activity::live(timer.id.to_string(), priority, timer.since).accent(timer.color()).expandable();
            out.push(match timer.fraction(cx.now) {
                Some(left) => activity.progress(left),
                None => activity,
            });
        }
        let ended = self.just_done(cx.now).map(|timer| timer.rank().1);
        if let Some(at) = ended.max_by(f64::total_cmp) {
            out.push(Activity::transient(DONE, 100, at, at + BANNER).accent(THEME.amber).banner().expandable());
        }
    }

    fn measure(&self, key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match (presentation, self.focus(key)) {
            (Presentation::Compact, Some(timer)) => {
                let label = timer.label.as_ref().map_or(0.0, |label| {
                    gfx.measure(label, &THEME.secondary(THEME.body)).w.min(LABEL_MAX).ceil() + LABEL_GAP
                });
                let time = time_width(gfx, &timer.text(cx.now));
                size(THEME.pad_pill + 16.0 + 8.0 + label + time + THEME.pad_pill, 34.0)
            }
            (Presentation::Banner, _) => {
                let (title, names) = banner(&self.just_done(cx.now).collect::<Vec<_>>());
                let title = gfx.measure(&title, &THEME.primary(THEME.title)).w;
                let names = gfx.measure(&names, &THEME.secondary(THEME.small)).w;
                size((2.0 * THEME.pad_banner + 28.0 + 12.0 + title.max(names).ceil()).clamp(240.0, 360.0), 64.0)
            }
            (Presentation::Expanded, _) => size(VIEW_WIDTH, self.view_height(key) + 2.0 * THEME.pad_panel),
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        let now = ui.cx.now;
        let bounds = ui.rect();
        match (presentation, self.focus(key)) {
            (Presentation::Compact, Some(timer)) => {
                let (icon, row) = bounds.inset_xy(THEME.pad_pill, 0.0).split_left(16.0);
                ui.icon(icon, timer.icon(), timer.color());
                let time = timer.text(now);
                let width = time_width(ui.canvas().gfx(), &time);
                let (label, value) = row.split_right(width);
                let style = if timer.is_paused() { THEME.secondary(THEME.body) } else { THEME.primary(THEME.body) };
                ui.label_in(value, &time, Align::Right, &style);
                if let Some(text) = &timer.label {
                    let label = Rect { x: label.x + 8.0, w: label.w - 8.0 - LABEL_GAP, ..label };
                    ui.marquee("label", label, text, &THEME.secondary(THEME.body));
                }
                if let Some(secs) = timer.changes_in(now) {
                    ui.wake_in(secs);
                }
            }
            (Presentation::Minimal, Some(timer)) => match (timer.fraction(now), timer.total) {
                (Some(left), Some(total)) => {
                    ui.ring(bounds.inset(8.0), left, timer.color());
                    if !timer.is_paused() {
                        // a hundredth is as little as one can see move on a ring this small
                        ui.wake_in((total / 100.0).max(1.0));
                    }
                }
                _ => ui.icon(bounds.inset(9.0), timer.icon(), timer.color()),
            },
            (Presentation::Banner, _) => {
                let (title, names) = banner(&self.just_done(ui.cx.now).collect::<Vec<_>>());
                let (icon, text) = bounds.inset_xy(THEME.pad_banner, 12.0).split_left(28.0);
                ui.icon(icon, Icon::Timer, THEME.amber);
                let (first, second) = Rect { x: text.x + 12.0, w: text.w - 12.0, ..text }.split_top(text.h / 2.0);
                ui.label(first, &title, &THEME.primary(THEME.title));
                ui.label(second, &names, &THEME.secondary(THEME.small));
            }
            (Presentation::Expanded, _) => {
                let body = bounds.inset(THEME.pad_panel);
                let mut action = None;
                // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
                ui.scroll("view", Rect { w: body.w + 10.0, ..body }, self.view_height(key), |ui| {
                    let content = Rect { w: body.w, ..ui.rect() };
                    ui.child(content, |ui| action = self.draw_view(key, ui));
                });
                if let Some(action) = action {
                    self.act(action, ui);
                }
            }
            _ => {}
        }
    }

    fn ipc(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Option<Response> {
        if !["start", "list", "pause", "resume", "cancel", "clear", "stopwatch"].contains(&cmd) {
            return None;
        }
        Some(self.request(cmd, args, cx).map_or_else(Response::err, Response::data))
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    /// The only way to the presets while no timer runs.
    fn draw_tile(&mut self, ui: &mut Ui) {
        if ui.tile("tile", ui.rect()).clicked {
            ui.open("");
        }
        let now = ui.cx.now;
        let (top, bottom) = ui.rect().inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, Icon::Timer, THEME.ink);
        ui.label(Rect { x: name.x + 8.0, w: name.w - 8.0, ..name }, META.name, &THEME.primary(THEME.body));
        match self.focus("") {
            None => drop(ui.label(bottom, "Start a timer", &THEME.secondary(THEME.small))),
            Some(timer) if timer.is_done() => drop(ui.label(bottom, "Timer done", &THEME.secondary(THEME.small))),
            Some(timer) => {
                let style = if timer.is_paused() { THEME.secondary(THEME.large) } else { THEME.primary(THEME.large) };
                ui.label(bottom, &timer.text(now), &style);
                if let Some(secs) = timer.changes_in(now) {
                    ui.wake_in(secs);
                }
            }
        }
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[("start-5", "Start a 5 minute timer")]
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("pill", pill), ("two", two), ("labels", labels), ("done", done), ("stopwatch", stopwatch), ("presets", presets), ("view", view)]
    }
}

// ---- scenarios ----

fn begin(sim: &mut Sim, seconds: f64, label: &str) -> Value {
    sim.ipc("timers", "start", json!({ "seconds": seconds, "label": label })).data["id"].clone()
}

/// Lets time jump by `secs`, then the glass settle.
fn skip(sim: &mut Sim, secs: f64) {
    sim.advance(secs - 1.0);
    sim.run(1.0);
}

/// Clicks a point of the open view, counted from the top left of its content.
fn click_view(sim: &mut Sim, x: f32, y: f32) {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    sim.click(of("x") + THEME.pad_panel + x, of("y") + THEME.pad_panel + y);
}

fn pill(sim: &mut Sim) {
    let id = begin(sim, 1500.0, "");
    sim.run(0.8);
    sim.snap("25 minutes, just started");
    for (secs, label) in [(374.0, "three quarters left"), (375.0, "half left"), (375.0, "a quarter left"), (336.0, "40 seconds left")] {
        skip(sim, secs);
        sim.snap(label);
    }
    sim.run(1.0);
    sim.snap("one second later, same width");
    sim.ipc("timers", "pause", json!({ "id": id }));
    sim.run(0.6);
    sim.snap("paused");
    sim.ipc("timers", "cancel", json!({ "id": id }));
    begin(sim, 3605.0, "Laundry");
    sim.run(1.0);
    sim.snap("over an hour, with a label");
    skip(sim, 5.0);
    sim.snap("under an hour");
}

fn two(sim: &mut Sim) {
    begin(sim, 600.0, "Pasta");
    skip(sim, 240.0);
    sim.snap("one timer");
    begin(sim, 300.0, "Tea");
    sim.sequence("a second one", 0.6, 3);
    skip(sim, 200.0);
    sim.snap("later: the bubble is the first");
    sim.enable("demo");
    sim.ipc("demo", "start", json!({ "key": "music", "title": "A song", "icon": "music", "priority": 40 }));
    for id in [1, 2] {
        sim.ipc("timers", "pause", json!({ "id": id }));
    }
    sim.run(1.0);
    sim.snap("both paused: music goes first");
    sim.ipc("demo", "end", json!({ "key": "music" }));
    for id in [1, 2] {
        sim.ipc("timers", "resume", json!({ "id": id }));
    }
    let at = sim.pill_center();
    sim.wheel(at.x, at.y, -1.0);
    sim.run(0.8);
    sim.snap("wheel: the other one in the pill");
}

fn labels(sim: &mut Sim) {
    for (name, label) in HOSTILE {
        let id = begin(sim, 754.0, label);
        sim.run(1.0);
        sim.snap(name);
        sim.ipc("timers", "cancel", json!({ "id": id }));
    }
}

fn done(sim: &mut Sim) {
    begin(sim, 60.0, "Tea");
    sim.advance(59.0);
    sim.run(0.5);
    sim.snap("half a second to go");
    sim.sequence("done", 1.0, 3);
    skip(sim, 6.0);
    sim.snap("6 s later");
    begin(sim, 300.0, "");
    skip(sim, 301.0);
    sim.snap("without a label");
    skip(sim, 6.0);
    begin(sim, 60.0, "Pasta");
    begin(sim, 60.0, HOSTILE[1].1);
    skip(sim, 61.0);
    sim.snap("two at once, one with a long label");
}

fn stopwatch(sim: &mut Sim) {
    sim.ipc("timers", "stopwatch", json!({ "action": "start" }));
    sim.run(1.0);
    sim.snap("started");
    skip(sim, 82.0);
    sim.snap("running");
    sim.ipc("timers", "stopwatch", json!({ "action": "pause" }));
    sim.run(0.6);
    sim.snap("paused");
    skip(sim, 600.0);
    sim.ipc("timers", "stopwatch", json!({ "action": "start" }));
    skip(sim, 3600.0);
    sim.snap("resumed, an hour later");
    begin(sim, 600.0, "");
    skip(sim, 60.0);
    sim.snap("in the bubble beside a timer");
}

fn presets(sim: &mut Sim) {
    sim.columns = 3;
    sim.ipc("shell", "home", Value::Null);
    sim.run(1.0);
    sim.snap("the tile on Home");
    assert!(sim.click_tile("timers"));
    sim.run(1.0);
    sim.snap("no timers: the presets");
    click_view(sim, 150.0, NAME + SECTION + BUTTON / 2.0);
    sim.run(1.0);
    sim.snap("5 min clicked");
    sim.key(crate::sys::Key::Escape);
    sim.run(1.0);
    sim.snap("closed");
    sim.ipc("shell", "home", Value::Null);
    sim.run(1.0);
    sim.snap("the tile while it runs");
}

fn view(sim: &mut Sim) {
    sim.columns = 3;
    begin(sim, 600.0, "Tea");
    skip(sim, 200.0);
    sim.click_pill();
    sim.leave();
    sim.run(1.0);
    sim.snap("one timer");
    let buttons = NAME + NUMERALS + GAP + BAR + SECTION + BUTTON / 2.0;
    click_view(sim, 40.0, buttons);
    sim.run(0.8);
    sim.snap("paused, pointer on the button");
    click_view(sim, 40.0, buttons);
    begin(sim, 2700.0, HOSTILE[1].1);
    begin(sim, 5400.0, "غسيل الملابس");
    sim.ipc("timers", "stopwatch", json!({ "action": "start" }));
    sim.leave();
    sim.run(1.0);
    sim.snap("with others");
    skip(sim, 420.0);
    sim.snap("it is done, the others go on");
    click_view(sim, 40.0, NAME + NUMERALS + SECTION + BUTTON + SECTION + BUTTON / 2.0);
    sim.leave();
    sim.run(1.0);
    sim.snap("the stopwatch in front");
    for i in 0..8 {
        begin(sim, 700.0 + i as f64 * 60.0, "");
    }
    sim.run(1.0);
    sim.snap("too many: it scrolls");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Env, WallClock};
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use crate::sim::START;
    use std::path::PathBuf;

    const NOON: f64 = START.unix_secs;

    fn alone() -> Sim {
        Sim::new().with_modules(&[new])
    }

    /// `alone` with files, in a folder of its own that `end` removes.
    fn on_disk(name: &str) -> (Sim, PathBuf) {
        let dir = std::env::temp_dir().join(format!("isle-timers-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        (alone().with_env(Env { data_dir: Some(dir.clone()), ..Env::default() }), dir)
    }

    fn list(sim: &mut Sim) -> Value {
        sim.ipc("timers", "list", Value::Null).data
    }

    fn left(sim: &mut Sim, i: usize) -> f64 {
        list(sim)["timers"][i]["left"].as_f64().unwrap()
    }

    fn sounds(sim: &mut Sim) -> usize {
        sim.commands().iter().filter(|command| **command == Command::PlaySound(Sound::TimerDone)).count()
    }

    fn timer(total: Option<f64>, run: Run) -> Timer {
        Timer { id: 1, label: None, total, run, since: 0.0 }
    }

    #[test]
    fn times_read_as_minutes_and_hours() {
        assert_eq!([0, 9, 60, 754, 3599, 3600, 86_399].map(clock), ["0:00", "0:09", "1:00", "12:34", "59:59", "1:00:00", "23:59:59"]);
        let name = |total| timer(total, Run::Paused { secs: 1.0 }).name();
        assert_eq!([Some(300.0), Some(90.0), Some(3600.0), Some(0.5), None].map(name),
            ["5 minute timer", "1:30 timer", "1:00:00 timer", "0:01 timer", "Stopwatch"]);
    }

    #[test]
    fn digits_change_exactly_when_they_say_they_will() {
        // from odd moments, so that the change is not on a whole second of the wall clock
        for total in [Some(75.0), Some(3600.4), Some(9.37), None] {
            let timer = timer(total, Run::Running { at: NOON + 0.123 + total.unwrap_or(0.0) });
            let mut wall = NOON + 0.123;
            for _ in 0..8 {
                let (text, next) = (timer.text(wall), timer.changes_in(wall).unwrap());
                assert!(next > 0.0 && next <= 1.0 + 2.0 * SLACK, "{total:?}: {next}");
                assert_eq!(timer.text(wall + next - 0.005), text, "{total:?}: not before");
                assert_ne!(timer.text(wall + next), text, "{total:?}: and then at once");
                wall += next;
            }
        }
        assert_eq!(timer(Some(60.0), Run::Paused { secs: 30.0 }).changes_in(NOON), None);
    }

    #[test]
    fn a_timer_takes_the_pill_drains_its_edge_and_ends_in_a_banner() {
        let mut sim = alone();
        assert_eq!(sim.ipc("timers", "start", json!({ "seconds": 100, "label": "Tea" })), Response::data(json!({ "id": 1 })));
        assert_eq!(sim.state()["owner"], json!({ "module": "timers", "key": "1" }));
        sim.advance(25.0);
        let activity = sim.state()["activities"][0].clone();
        assert!((activity["progress"].as_f64().unwrap() - 0.75).abs() < 1e-6 && activity["priority"] == 60, "{activity}");
        sim.advance(74.5);
        assert_eq!((sim.state()["presentation"].clone(), sounds(&mut sim)), (json!("compact"), 0));

        sim.advance(0.5);
        assert_eq!(sim.state()["presentation"], "banner");
        assert_eq!(sim.state()["owner"]["key"], DONE);
        assert_eq!(sounds(&mut sim), 1);
        sim.run(5.9);
        assert_eq!(sim.state()["presentation"], "banner");
        sim.run(0.2);
        assert_eq!(sim.state()["owner"], Value::Null, "after 6 s it is gone");
        sim.run(1.0);
        assert_eq!(sounds(&mut sim), 0, "one sound, once");
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "and the island sleeps: {:?}", sim.update());
    }

    #[test]
    fn the_island_wakes_for_every_digit_and_only_then() {
        let mut sim = alone();
        begin(&mut sim, 90.0, "");
        sim.run(1.5);
        sim.state();
        assert!(!sim.update().animating, "nothing moves between two digits");
        for _ in 0..5 {
            let (before, wake) = (left(&mut sim, 0), sim.update().next_wake.unwrap());
            assert!((wake - before.fract()).abs() < 2e-3 || before.fract() < 2e-3, "{wake} with {before} left");
            sim.advance(wake);
            sim.run(0.2);
            assert!(!sim.update().animating);
        }
        // hidden by a game, it sleeps until the timer ends (or its look at the clock)
        let mut sim = alone();
        begin(&mut sim, 45.0, "");
        sim.run(1.0);
        sim.send(SysEvent::Presence(crate::sys::PresenceState { fullscreen: true, ..Default::default() }));
        sim.advance(2.0);
        sim.advance(0.0);
        assert!((sim.update().next_wake.unwrap() - 42.0).abs() < 1e-3, "{:?}", sim.update());
    }

    #[test]
    fn the_pill_keeps_its_width_while_the_digits_change() {
        let mut sim = alone();
        begin(&mut sim, 599.0, "Laundry");
        sim.run(2.0);
        let width = sim.state()["glass"]["w"].clone();
        for _ in 0..70 {
            sim.advance(1.0);
            assert_eq!(sim.state()["glass"]["w"], width);
        }
    }

    #[test]
    fn pause_and_resume_keep_the_remainder() {
        let mut sim = alone();
        begin(&mut sim, 100.0, "");
        sim.advance(30.25);
        assert!(sim.ipc("timers", "pause", json!({ "id": 1 })).ok);
        sim.advance(1000.0);
        assert!((left(&mut sim, 0) - 69.75).abs() < 1e-6);
        assert_eq!(sim.state()["activities"][0]["priority"], PRIORITY_PAUSED);
        assert_eq!(sim.update().next_wake.filter(|secs| *secs < 1.0), None, "nothing to wake for");
        assert!(sim.ipc("timers", "resume", json!({ "id": 1 })).ok);
        sim.advance(9.75);
        assert!((left(&mut sim, 0) - 60.0).abs() < 1e-6);
        sim.advance(60.0);
        assert_eq!((sim.state()["presentation"].clone(), sounds(&mut sim)), (json!("banner"), 1));

        // the stopwatch likewise
        let mut sim = alone();
        let stopwatch = |sim: &mut Sim, action: &str| assert!(sim.ipc("timers", "stopwatch", json!({ "action": action })).ok);
        stopwatch(&mut sim, "start");
        sim.advance(10.0);
        stopwatch(&mut sim, "pause");
        sim.advance(500.0);
        stopwatch(&mut sim, "start");
        sim.advance(5.0);
        assert!((list(&mut sim)["stopwatch"]["elapsed"].as_f64().unwrap() - 15.0).abs() < 1e-6);
        assert_eq!(sim.state()["activities"][0]["progress"], Value::Null);
        stopwatch(&mut sim, "reset");
        assert_eq!(list(&mut sim), json!({ "timers": [], "stopwatch": null }));
    }

    #[test]
    fn timers_survive_a_restart_and_one_that_ended_meanwhile_shows_once() {
        let (mut sim, dir) = on_disk("restart");
        begin(&mut sim, 60.0, "Tea");
        begin(&mut sim, 4000.0, "Laundry");
        begin(&mut sim, 500.0, "Break");
        sim.ipc("timers", "pause", json!({ "id": 3 }));
        sim.ipc("timers", "stopwatch", json!({ "action": "start" }));
        sim.advance(10.0);
        sim.restart(0.0);
        assert!((left(&mut sim, 0) - 50.0).abs() < 1e-3);
        assert_eq!(sim.state()["presentation"], "compact");

        sim.restart(990.0);
        assert_eq!(sim.state()["presentation"], "banner", "the tea was done while the island was off");
        assert_eq!(sounds(&mut sim), 1);
        let now = list(&mut sim);
        assert_eq!((&now["timers"][0]["label"], &now["timers"][0]["state"]), (&json!("Tea"), &json!("done")));
        assert!((left(&mut sim, 1) - 3000.0).abs() < 1e-3);
        assert_eq!((left(&mut sim, 2), &now["timers"][2]["state"]), (500.0, &json!("paused")));
        assert!((now["stopwatch"]["elapsed"].as_f64().unwrap() - 1000.0).abs() < 1e-3);

        sim.restart(1.0);
        assert_eq!((sim.state()["presentation"].clone(), sounds(&mut sim)), (json!("compact"), 0), "once");
        assert_eq!(list(&mut sim)["timers"].as_array().unwrap().len(), 2);
        assert_eq!(begin(&mut sim, 5.0, ""), json!(5), "ids are not used again while theirs run");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_damaged_file_costs_only_what_is_damaged() {
        let (mut sim, dir) = on_disk("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        let good = json!({ "id": 7, "label": "Good", "total": 60.0, "run": { "paused": { "secs": 20.0 } } });
        let ahead = json!({ "id": 8, "label": null, "total": 60.0, "run": { "running": { "at": 1e18 } } });
        let bad = json!([good, good, ahead, 3, { "id": 9 },
            { "id": 10, "label": null, "total": -5.0, "run": { "paused": { "secs": 1.0 } } },
            { "id": u64::MAX, "label": null, "total": 5.0, "run": { "paused": { "secs": 1.0 } } }]);
        std::fs::write(dir.join("timers.json"), bad.to_string()).unwrap();
        sim.restart(0.0);
        let timers = list(&mut sim)["timers"].clone();
        assert_eq!(timers.as_array().unwrap().iter().map(|timer| timer["id"].as_u64().unwrap()).collect::<Vec<_>>(), [7, 8]);
        assert!(left(&mut sim, 1) <= 60.0, "never more than the timer's own length");
        for (garbage, kept) in [("", "timers.json.bad"), ("{\"half\":", "timers.json.bad.2"), ("[[[", "timers.json.bad.3")] {
            std::fs::write(dir.join("timers.json"), garbage).unwrap();
            sim.restart(0.0);
            assert_eq!(list(&mut sim)["timers"], json!([]), "{garbage:?}");
            begin(&mut sim, 60.0, "");
            assert_eq!(std::fs::read_to_string(dir.join(kept)).unwrap(), garbage, "kept, though a new file was written");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn requests_are_checked() {
        let mut sim = alone();
        for (cmd, args) in [
            ("start", Value::Null),
            ("start", json!({ "seconds": 0 })),
            ("start", json!({ "seconds": -3 })),
            ("start", json!({ "seconds": "5m" })),
            ("start", json!({ "seconds": 1e300 })),
            ("start", json!({ "seconds": 5, "label": 7 })),
            ("pause", Value::Null),
            ("pause", json!({ "id": 1 })),
            ("resume", json!({ "id": "1" })),
            ("cancel", json!({ "id": 99 })),
            ("stopwatch", json!({})),
            ("stopwatch", json!({ "action": "fly" })),
            ("stopwatch", json!({ "action": "pause" })),
            ("dance", Value::Null),
        ] {
            let answer = sim.ipc("timers", cmd, args.clone());
            assert!(!answer.ok && answer.error.is_some(), "{cmd} {args}: {answer:?}");
        }
        assert_eq!(list(&mut sim)["timers"], json!([]), "a refused request leaves nothing behind");
        assert!(sim.ipc("timers", "start", json!({ "seconds": 0.0001 })).ok, "any number above 0");
        sim.run(0.1);
        assert_eq!(sim.state()["presentation"], "banner");
        assert_eq!(sim.ipc("timers", "resume", json!({ "id": 1 })).error.as_deref(), Some("timer 1 is done"));
        assert!(sim.ipc("timers", "cancel", json!({ "id": 1 })).ok);
        assert_eq!(sim.state()["owner"], Value::Null);
    }

    #[test]
    fn sixty_four_timers_are_the_most_and_clear_forgets_those_that_are_done() {
        let mut sim = alone();
        for i in 0..64 {
            assert!(sim.ipc("timers", "start", json!({ "seconds": if i < 3 { 1.0 } else { 600.0 } })).ok, "{i}");
        }
        let start = |sim: &mut Sim| sim.ipc("timers", "start", json!({ "seconds": 60 }));
        assert_eq!(start(&mut sim).error.as_deref(), Some("too many timers"));
        sim.send(SysEvent::Hotkey("timers.start-5".into()));
        assert_eq!(list(&mut sim)["timers"].as_array().unwrap().len(), 64);
        assert!(sim.ipc("timers", "stopwatch", json!({ "action": "start" })).ok, "the stopwatch is none of them");
        sim.advance(1.5);
        assert_eq!(start(&mut sim).error.as_deref(), Some("too many timers"), "those that are done are still listed");
        assert_eq!(sim.ipc("timers", "clear", Value::Null), Response::data(Value::Null));
        let left = list(&mut sim);
        assert_eq!((left["timers"].as_array().unwrap().len(), &left["stopwatch"]["state"]), (61, &json!("running")));
        assert!(start(&mut sim).ok);
    }

    #[test]
    fn a_file_with_thousands_of_timers_or_an_ancient_stopwatch_costs_little() {
        let (mut sim, dir) = on_disk("thousands");
        std::fs::create_dir_all(&dir).unwrap();
        let mut all = vec![json!({ "id": 9999, "label": null, "total": null, "run": { "running": { "at": -1e300 } } })];
        all.extend((1..3000).map(|id| json!({ "id": id, "label": null, "total": 60.0, "run": { "paused": { "secs": 20.0 } } })));
        std::fs::write(dir.join("timers.json"), json!(all).to_string()).unwrap();
        sim.restart(0.0);
        let list = list(&mut sim);
        assert_eq!(list["timers"].as_array().unwrap().len(), 64);
        assert!(list["stopwatch"]["elapsed"].as_f64().unwrap() <= 366.0 * 86400.0 + 1.0, "{}", list["stopwatch"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_hotkey_starts_five_minutes() {
        let mut sim = alone();
        sim.send(SysEvent::Hotkey("timers.start-5".into()));
        sim.send(SysEvent::Hotkey("clock.start-5".into()));
        assert_eq!(list(&mut sim)["timers"].as_array().unwrap().len(), 1);
        assert_eq!(left(&mut sim, 0), 300.0);
    }

    #[test]
    fn two_timers_share_the_pill_and_the_bubble_and_end_together_in_one_banner() {
        let mut sim = alone();
        begin(&mut sim, 60.0, "Tea");
        sim.advance(1.0);
        begin(&mut sim, 59.0, "Eggs");
        let state = sim.state();
        assert_eq!((&state["owner"]["key"], &state["bubble"]["key"]), (&json!("2"), &json!("1")));
        sim.advance(59.0);
        assert_eq!((sim.state()["presentation"].clone(), sounds(&mut sim)), (json!("banner"), 1));
        let (mut a, mut b) = (timer(Some(60.0), Run::Done { at: 1.0 }), timer(Some(120.0), Run::Done { at: 1.0 }));
        a.label = Some("Tea".into());
        assert_eq!(banner(&[&a, &b]), ("2 timers done".into(), "Tea, 2 minute timer".into()));
        b.label = a.label.take();
        assert_eq!(banner(&[&b]), ("Timer done".into(), "Tea".into()));
    }

    #[test]
    fn the_view_does_what_its_buttons_say() {
        const BUTTONS: f32 = NAME + NUMERALS + GAP + BAR + SECTION + BUTTON / 2.0;
        let view = |sim: &mut Sim| (sim.state()["view"].clone(), sim.state()["owner"]["key"].clone());
        let press = |sim: &mut Sim, x: f32, y: f32| {
            click_view(sim, x, y);
            sim.run(1.0);
        };
        let mut sim = alone();
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(sim.click_tile("timers"));
        sim.run(1.0);
        assert_eq!(view(&mut sim), (json!("timers"), json!("")), "from its tile on Home");
        press(&mut sim, 250.0, NAME + SECTION + BUTTON / 2.0);
        assert_eq!(view(&mut sim), (json!("timers"), json!("1")));
        assert_eq!(list(&mut sim)["timers"][0]["seconds"], 600.0, "the third preset");

        press(&mut sim, 150.0, BUTTONS);
        assert_eq!(list(&mut sim)["timers"][0]["seconds"], 660.0, "a minute more");
        press(&mut sim, 40.0, BUTTONS);
        assert_eq!(list(&mut sim)["timers"][0]["state"], "paused");
        press(&mut sim, 40.0, BUTTONS);
        assert_eq!(list(&mut sim)["timers"][0]["state"], "running");

        // it ends while the view is open: the same view offers to restart or dismiss it
        sim.advance(700.0);
        sim.run(1.0);
        assert_eq!((view(&mut sim), sounds(&mut sim)), ((json!("timers"), json!("1")), 1));
        let buttons = NAME + NUMERALS + SECTION + BUTTON / 2.0;
        press(&mut sim, 40.0, buttons);
        assert!(left(&mut sim, 0) > 655.0, "restarted");
        sim.advance(700.0);
        sim.run(1.0);
        press(&mut sim, 250.0, buttons);
        assert_eq!((view(&mut sim).0, list(&mut sim)["timers"].clone()), (Value::Null, json!([])), "dismissed, and nothing left to show");

        // cancelling one of two leaves the view with the other
        begin(&mut sim, 60.0, "Tea");
        begin(&mut sim, 90.0, "Eggs");
        sim.run(1.0);
        sim.click_pill();
        sim.run(1.0);
        press(&mut sim, 250.0, BUTTONS);
        assert_eq!((view(&mut sim).0, list(&mut sim)["timers"][0]["label"].clone()), (json!("timers"), json!("Tea")));
        assert_eq!(list(&mut sim)["timers"].as_array().unwrap().len(), 1);
        press(&mut sim, 150.0, BUTTONS + BUTTON / 2.0 + SECTION + NAME + GAP + 2.0 * (BUTTON + GAP) + BUTTON / 2.0);
        assert_eq!(list(&mut sim)["stopwatch"]["state"], "running");
    }

    #[test]
    fn a_click_on_the_banner_opens_the_timer_that_ended() {
        let mut sim = alone();
        begin(&mut sim, 600.0, "Laundry");
        begin(&mut sim, 5.0, "Tea");
        sim.advance(5.0);
        sim.run(1.0);
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["owner"]["key"], DONE);
        click_view(&mut sim, 40.0, NAME + NUMERALS + SECTION + BUTTON / 2.0); // Restart
        sim.run(0.5);
        assert_eq!(list(&mut sim)["timers"][1]["state"], "running");
        assert_eq!(sim.state()["owner"]["key"], "2");
    }

    /// A module of its own on a PC whose clock can be set: `at` calls it at a time on the
    /// island's clock and one on the wall.
    struct Desk {
        timers: Timers,
        dir: &'static std::path::Path,
    }

    impl Desk {
        fn new(name: &str) -> Desk {
            let dir = std::env::temp_dir().join(format!("isle-timers-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            // (leaked: a context in a test can only borrow what lives forever)
            Desk { timers: Timers::empty(), dir: Box::leak(dir.into_boxed_path()) }
        }

        fn at<R>(&mut self, now: f64, unix_secs: f64, f: impl FnOnce(&mut Timers, &mut Cx) -> R) -> (R, crate::modules::Outbox) {
            let wall = WallClock { unix_secs, utc_offset_secs: 0 };
            with_cx(&META, &Config::default(), now, wall, |cx| {
                cx.data_dir = Some(self.dir);
                f(&mut self.timers, cx)
            })
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            std::fs::remove_dir_all(self.dir).ok();
        }
    }

    #[test]
    fn setting_the_clock_changes_no_timer_and_no_stopwatch() {
        for (name, jump) in [("back", -3600.0), ("forward", 3600.0)] {
            let mut desk = Desk::new(name);
            desk.at(10.0, NOON, |timers, cx| {
                timers.begin(None, Some(300.0), cx);
                timers.start_stopwatch(cx);
            });
            // an hour off from here on; the module looks within a minute
            let (_, out) = desk.at(70.0, NOON + 60.0 + jump, |timers, cx| timers.tick(cx));
            assert_eq!((out.commands.len(), out.wake), (0, Some(130.0)), "{name}: nothing ends early");
            let list = desk.at(70.0, NOON + 60.0 + jump, |timers, cx| timers.request("list", &Value::Null, cx)).0.unwrap();
            assert_eq!((&list["timers"][0]["left"], &list["stopwatch"]["elapsed"]), (&json!(240.0), &json!(60.0)), "{name}");

            // pausing the stopwatch keeps what it has counted
            let pause = json!({ "action": "pause" });
            desk.at(100.0, NOON + 90.0 + jump, |timers, cx| timers.request("stopwatch", &pause, cx)).0.unwrap();
            assert_eq!(desk.timers.timers[1].run, Run::Paused { secs: 90.0 }, "{name}");

            let (_, out) = desk.at(309.0, NOON + 299.0 + jump, |timers, cx| timers.tick(cx));
            assert_eq!((out.commands.len(), out.wake), (0, Some(310.0)), "{name}: a second to go");
            let (_, out) = desk.at(310.0, NOON + 300.0 + jump, |timers, cx| timers.tick(cx));
            assert_eq!(out.commands, [Command::PlaySound(Sound::TimerDone)], "{name}: on time");
        }
    }

    #[test]
    fn after_the_clock_was_set_the_file_follows_it() {
        for (name, jump) in [("file-back", -3600.0), ("file-forward", 3600.0)] {
            let mut desk = Desk::new(name);
            // the stopwatch alone also has the module look at the clock
            assert_eq!(desk.at(0.0, NOON, |timers, cx| timers.start_stopwatch(cx)).1.wake, Some(60.0));
            desk.at(0.0, NOON, |timers, cx| timers.begin(None, Some(300.0), cx));
            desk.at(60.0, NOON + 60.0 + jump, |timers, cx| timers.tick(cx));
            // a new process 40 s later
            desk.timers = Timers::empty();
            let (_, out) = desk.at(0.0, NOON + 100.0 + jump, |timers, cx| timers.start(cx));
            assert!(out.commands.is_empty(), "{name}: not taken for one that ended meanwhile");
            let secs: Vec<_> = desk.timers.timers.iter().map(|timer| timer.secs(0.0).round()).collect();
            assert_eq!(secs, [100.0, 200.0], "{name}");
        }
    }

    /// The loop's wait may not count time asleep, so the first look after a sleep can come
    /// late; `now` has gone on, so it finds what ended.
    #[test]
    fn a_timer_that_ended_while_the_pc_slept_ends_at_the_first_look() {
        let mut desk = Desk::new("sleep");
        desk.at(0.0, NOON, |timers, cx| timers.begin(None, Some(300.0), cx));
        let (_, out) = desk.at(5000.0, NOON + 5000.0, |timers, cx| timers.tick(cx));
        assert_eq!(out.commands, [Command::PlaySound(Sound::TimerDone)]);
    }
}

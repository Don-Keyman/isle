//! Live activities: what scripts and tools post over the pipe, with the `isle` command or
//! on their own. A build, a copy, a coding agent that waits for an answer.
//!
//! The wire format is a promise to the people who write those scripts. It is written down
//! in `docs/LIVE-ACTIVITIES.md`: the commands, their arguments, and the error texts
//! `missing id`, `missing title`, `bad color: <value>` and `no such activity: <id>` here
//! are that document's. Every other argument that cannot be taken is refused the same
//! way, as `bad <name>: ...`, and a request that is refused changes nothing.
//!
//! An error text goes back over the pipe and into the log, and what a request holds is not
//! ours to spread. So an error text repeats at most 64 characters of a value, and nothing
//! of an argument that takes any text (people's own words travel in those): for these it
//! says what was expected instead, `bad subtitle: not text`.
//!
//! An activity can ask something: `buttons` puts up to three under it in the open view, and
//! the label of the one that is clicked waits here until `answer` collects it. No request
//! is held open for that. Each is answered at once, and whoever asked asks again.
//!
//! What runs is kept in `activities.json`, so that an island that starts again (an update
//! does that) shows it as before: the script that posted it goes on and knows nothing of the
//! restart. Only within one login (`Cx::session`): after another, no script is left to end
//! what it began. Endings, messages and answers that nobody has collected are not kept.

pub(super) mod kit;
mod scenarios;
#[cfg(test)]
mod tests;

use super::state::StateFile;
use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::color::Color;
use crate::geom::{size, vec2, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, TextStyle};
use crate::ipc::Response;
use crate::sim::Sim;
use crate::ui::{Ui, THEME};
use kit::{Mark, Outcome};
use serde_json::{json, Value};

static META: ModuleMeta = ModuleMeta {
    id: "activities",
    name: "Live activities",
    about: "Progress, messages and questions that scripts and tools post.",
    icon: Icon::Activity,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Activities::default())
}

/// The icon of an activity that names none, or names one the island does not have.
const DEFAULT_ICON: Icon = Icon::Activity;
/// How long the banner of an ending shows, and a message that does not say. A message
/// that asks for more than a minute gets the minute.
const SHOWS: f64 = 4.0;
const NOTE_MAX: f64 = 60.0;
/// When more announcements than this wait for their turn, some are dropped, but never a failure.
const WAITING_MAX: usize = 8;
/// The most that is kept of a text: more is never drawn.
const TEXT_MAX: usize = 1024;
/// The longest id, and the most activities that run at once. Nothing times out by itself
/// (a command line that is killed never sends `end`), so there has to be an end to them.
const ID_MAX: usize = 64;
const RUNNING_MAX: usize = 64;
/// A new percentage or text is in the file within this many seconds: a script may say one
/// many times a second.
const KEEP_EVERY: f64 = 1.0;
/// The most an error text repeats of a value that a request holds: as much as an id can
/// be long, so that an id that exists is never cut.
const ECHO: usize = ID_MAX;
/// The open view: its width, the space between two activities, and the parts of one: the
/// line with the title, the icon's column beside it, and the lines under it. The width is
/// 380: next to the widest percentage and the dismiss button, a
/// title then has more than the 220 the pill gives it.
const VIEW_WIDTH: f32 = 380.0;
const BLOCK_GAP: f32 = 16.0;
const HEAD: f32 = 28.0;
const COLUMN: f32 = 28.0;
const LINE: f32 = 18.0;
const BAR_BAND: f32 = 14.0;
/// The buttons of one that asks: how many at most, and how long a label. In the open view
/// their row: the space over it, its height, and the space between two.
const BUTTONS_MAX: usize = 3;
const LABEL_MAX: usize = 20;
const BUTTONS_TOP: f32 = 8.0;
/// In the place of buttons that are for a question shown whole, where the island had to cut it.
const CUT_NOTE: &str = "Cut short here: answer it where it was asked.";
const BUTTON: f32 = 36.0;
const BUTTON_GAP: f32 = 8.0;
/// A click on a button counts once the question has stood where it is, saying what it says,
/// for this long. The list opens, or its blocks move up after an answer, or another text or
/// another question takes this one's place, perhaps under a click that was on its way to
/// something else: that is no answer.
const HEEDED_AFTER: f64 = 0.5;

/// What a click in an activity's block of the open view asks for.
enum Act {
    Dismiss,
    /// The button with this number was clicked.
    Answer(usize),
}

/// What is said once something is over. One at a time shows, each for its whole time.
#[derive(Clone, Copy)]
struct Over {
    /// How it ended. None for a message.
    outcome: Option<Outcome>,
    /// How long it shows, and since when. None: it waits for its turn.
    secs: f64,
    since: Option<f64>,
    /// The lower goes first.
    turn: u64,
}

impl Over {
    /// When its time is up, if it shows.
    fn until(&self) -> Option<f64> {
        self.since.map(|since| since + self.secs)
    }
}

/// One thing on the island: an activity that runs, the announcement of how one ended, or a message.
#[derive(Clone)]
struct Item {
    /// Its name on the island: `run:<id>` while it runs, `end:<n>` for the banner of its
    /// ending and `note:<n>` for a message, so that an id can run again while its last
    /// ending is still being announced.
    key: String,
    /// Empty for a message.
    id: String,
    title: String,
    /// Under the title: the subtitle while it runs, then how it ended; the body of a message.
    detail: String,
    icon: Icon,
    /// None = the default: Sky for an activity, Ink for a message.
    color: Option<Color>,
    progress: Option<f64>,
    indeterminate: bool,
    /// Seconds left, and when that was said.
    eta: Option<(f64, f64)>,
    priority: u8,
    started: f64,
    /// When that was on the wall clock, in Unix seconds, for the file: the clock of `started`
    /// begins with the island.
    born: f64,
    /// What it asks: the labels of its buttons. Empty: it asks nothing.
    buttons: Vec<String>,
    /// Asked with `buttons_if_whole`: the buttons are there only while the title and the text
    /// under it are shown whole.
    whole: bool,
    /// When what it asks was put up: its buttons, or with `start` another question under them.
    asked: f64,
    /// It has ended, or it is a message.
    over: Option<Over>,
}

impl Item {
    fn new(key: String, id: &str, now: f64) -> Item {
        Item {
            key,
            id: id.into(),
            title: String::new(),
            detail: String::new(),
            icon: DEFAULT_ICON,
            color: None,
            progress: None,
            indeterminate: false,
            eta: None,
            priority: 50,
            started: now,
            born: 0.0,
            buttons: Vec::new(),
            whole: false,
            asked: now,
            over: None,
        }
    }

    /// Changes what `args` names of a running activity. Err says which argument is bad.
    fn apply(&mut self, args: &Value, now: f64) -> Result<(), String> {
        if let Some(title) = text(args, "title")? {
            self.title = Some(title).filter(|title| !title.trim().is_empty()).ok_or("missing title")?.into();
        }
        if let Some(subtitle) = text(args, "subtitle")? {
            self.detail = subtitle.into();
        }
        if let Some(icon) = text(args, "icon")? {
            self.icon = Icon::from_name(icon).unwrap_or(DEFAULT_ICON);
        }
        if let Some(color) = color(args)? {
            self.color = Some(color);
        }
        if let Some(seconds) = number(args, "eta", f64::MAX)? {
            self.eta = Some((seconds, now));
        }
        if let Some(value) = given(args, "priority") {
            // (a whole number that arrives as a float, 60.0, is the same number)
            let whole = value.as_f64().filter(|n| n.fract() == 0.0 && (0.0..=255.0).contains(n));
            self.priority = whole.ok_or("bad priority: not a whole number from 0 to 255")? as u8;
        }
        // In this order: a request that names both gets the fraction, which is the better answer.
        if let Some(indeterminate) = arg(args, "indeterminate", Value::as_bool)? {
            self.indeterminate = indeterminate;
            self.progress = self.progress.filter(|_| !indeterminate);
        }
        if let Some(fraction) = number(args, "progress", 1.001)? {
            // (steps that are added up come out a hair over 1)
            (self.progress, self.indeterminate) = (Some(fraction.min(1.0)), false);
        }
        Ok(())
    }

    fn accent(&self) -> Color {
        match self.over {
            Some(Over { outcome: Some(outcome), .. }) => outcome.color(),
            Some(_) => self.color.unwrap_or(THEME.ink),
            None => self.color.unwrap_or(THEME.sky),
        }
    }

    /// What the pill says at its right end, and the widest that gets while it keeps its
    /// shape: the percentage, or without one how long it has been running.
    fn value(&self, now: f64) -> (String, String) {
        match self.progress {
            Some(fraction) => (kit::percent(fraction), "100%".into()),
            None => {
                let time = kit::clock(now - self.started);
                let widest = kit::zeros(&time);
                (time, widest)
            }
        }
    }

    /// Seconds until the running time next shows another second.
    fn next_second(&self, now: f64) -> f64 {
        1.0 - (now - self.started).max(0.0).fract()
    }

    /// The seconds still to go, counted down from what was last said, if any are left. It
    /// counts in step with the running time, so the two tick as one.
    fn left(&self, now: f64) -> Option<f64> {
        let tick = self.started + (now - self.started).max(0.0).floor();
        self.eta.map(|(seconds, said)| seconds - (tick - said)).filter(|left| *left >= 1.0)
    }

    /// How tall its block in the open view is.
    fn height(&self) -> f32 {
        let detail = if self.detail.is_empty() { 0.0 } else { LINE };
        let bar = if self.progress.is_some() || self.indeterminate { BAR_BAND } else { 0.0 };
        let buttons = if self.buttons.is_empty() { 0.0 } else { BUTTONS_TOP + BUTTON };
        match self.over {
            Some(_) => HEAD + detail,
            None => HEAD + detail + bar + LINE + buttons,
        }
    }

    /// Draws its block in the open view, and says what was clicked in it.
    fn draw_block(&self, ui: &mut Ui, block: Rect) -> Option<Act> {
        let now = ui.now();
        let small = THEME.secondary(THEME.small);
        let (head, rest) = block.split_top(HEAD);
        let (mark, head) = head.split_left(COLUMN);
        let mark = Rect::from_center(vec2(mark.x + 9.0, mark.center().y), size(18.0, 18.0));
        // everything under the title lines up with it
        let mut rest = Rect { x: rest.x + COLUMN, w: (rest.w - COLUMN).max(0.0), ..rest };
        let mut line = |height: f32| {
            let (line, below) = rest.split_top(height);
            rest = below;
            line
        };
        if let Some(over) = self.over {
            // How it ended, where it stood. The banner says the same once the view is closed.
            match over.outcome {
                Some(outcome) => kit::badge(ui, mark, outcome),
                None => ui.icon(mark, self.icon, self.accent()),
            }
            ui.label(head, &self.title, &THEME.primary(THEME.body));
            ui.label(line(LINE), &self.detail, &small);
            return None;
        }
        ui.icon(mark, self.icon, self.accent());
        let (head, dismiss) = head.split_right(HEAD);
        let head = match self.progress {
            Some(fraction) => {
                let style = THEME.secondary(THEME.body);
                let room = ui.measure("100%", &style).w;
                let (title, percent) = head.split_right(room + 10.0);
                ui.label_in(percent, &kit::percent(fraction), Align::Right, &style);
                title
            }
            None => head,
        };
        // Wider than its place, so the label cuts it. (Without a font nothing is shown at all.)
        let cut = |ui: &mut Ui, text: &str, style: &TextStyle, room: f32| {
            let width = ui.measure(text, style).w;
            width > room || width <= 0.0
        };
        let (title, style) = (Rect { w: (head.w - 6.0).max(0.0), ..head }, THEME.primary(THEME.body));
        let mut in_part = self.whole && cut(ui, &self.title, &style, title.w);
        ui.label(title, &self.title, &style);
        if !self.detail.is_empty() {
            let place = line(LINE);
            in_part |= self.whole && cut(ui, &self.detail, &small, place.w);
            ui.label(place, &self.detail, &small);
        }
        if self.progress.is_some() || self.indeterminate {
            let band = line(BAR_BAND);
            kit::bar(ui, Rect { y: band.y + 6.0, h: 4.0, ..band }, self.progress.map(|fraction| fraction as f32), self.accent());
        }
        // how long it has run, and how long it still takes
        let times = line(LINE);
        ui.label(times, &kit::clock(now - self.started), &small);
        if let Some(left) = self.left(now) {
            ui.label_in(times, &format!("{} left", kit::clock(left)), Align::Right, &small);
        }
        ui.wake_in(self.next_second(now));
        let mut act = None;
        // what it asks: the answers side by side, each as wide as the others
        if !self.buttons.is_empty() && in_part {
            // No answer is taken to a question that is not all there to read.
            ui.label(line(BUTTONS_TOP + BUTTON).split_top(BUTTONS_TOP).1, CUT_NOTE, &small);
        } else if !self.buttons.is_empty() {
            let row = line(BUTTONS_TOP + BUTTON).split_top(BUTTONS_TOP).1;
            let width = (row.w - BUTTON_GAP * (self.buttons.len() - 1) as f32) / self.buttons.len() as f32;
            let place = (row.x.to_bits(), row.y.to_bits());
            let heeded = ui.shown_for(("answers", place, &self.title, &self.detail, &self.buttons, self.asked.to_bits())) >= HEEDED_AFTER;
            for (i, label) in self.buttons.iter().enumerate() {
                if ui.button(("answer", i), Rect { x: row.x + (width + BUTTON_GAP) * i as f32, w: width, ..row }, label) && heeded {
                    act = Some(Act::Answer(i));
                }
            }
        }
        // (out into the panel's padding, so that the cross ends where the bar does)
        if ui.icon_button("dismiss", Rect { x: dismiss.x + 9.0, ..dismiss }, Icon::X) {
            act = Some(Act::Dismiss);
        }
        act
    }
}

// ---- reading arguments ----

/// The first characters of `text`: as many as an error text repeats.
fn cut(text: &str) -> String {
    text.chars().take(ECHO).collect()
}

/// What `update` and `end` answer for an id that nothing runs under.
fn unknown(id: &str) -> String {
    format!("no such activity: {}", cut(id))
}

/// The argument `name`, if it was given: null counts as not given.
fn given<'a>(args: &'a Value, name: &str) -> Option<&'a Value> {
    args.get(name).filter(|value| !value.is_null())
}

/// The argument `name` as `read` reads it. Err names the value that `read` does not take:
/// text bare, anything else as JSON.
fn arg<'a, T>(args: &'a Value, name: &str, read: impl FnOnce(&'a Value) -> Option<T>) -> Result<Option<T>, String> {
    let Some(value) = given(args, name) else { return Ok(None) };
    let named = || value.as_str().map_or_else(|| cut(&value.to_string()), cut);
    read(value).map(Some).ok_or_else(|| format!("bad {name}: {}", named()))
}

/// An argument that takes any text. People's own words travel in these, so what is not
/// text is not repeated: the answer says what was expected. Cut at `TEXT_MAX` characters.
fn text<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    let Some(value) = given(args, name) else { return Ok(None) };
    let text = value.as_str().ok_or_else(|| format!("bad {name}: not text"))?;
    Ok(Some(text.char_indices().nth(TEXT_MAX).map_or(text, |(end, _)| &text[..end])))
}

/// A number from 0 to `max`.
fn number(args: &Value, name: &str, max: f64) -> Result<Option<f64>, String> {
    arg(args, name, |value| value.as_f64().filter(|n| (0.0..=max).contains(n)))
}

/// `#` and six hex digits, or one of the palette's names.
fn color(args: &Value) -> Result<Option<Color>, String> {
    arg(args, "color", |value| {
        let name = value.as_str()?;
        let palette = [("amber", THEME.amber), ("mint", THEME.mint), ("sky", THEME.sky), ("coral", THEME.coral), ("violet", THEME.violet)];
        let known = palette.iter().find(|(known, _)| name.eq_ignore_ascii_case(known)).map(|(_, color)| *color);
        // (digits and nothing else: the parser would take a sign with each pair, "#+1+2+3")
        let hex = name.strip_prefix('#').filter(|hex| hex.len() == 6 && hex.bytes().all(|digit| digit.is_ascii_hexdigit()));
        known.or_else(|| hex.and_then(Color::parse))
    })
}

/// Text that has to be there and say something: white space alone is as good as nothing.
fn required<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    text(args, name)?.filter(|text| !text.trim().is_empty()).ok_or_else(|| format!("missing {name}"))
}

/// The labels of the buttons, trimmed: a list of `least` to three texts of 1 to 20
/// characters each, under `name`. Labels are people's own words, so the refusal repeats none of them.
fn buttons(args: &Value, name: &str, least: usize) -> Result<Option<Vec<String>>, String> {
    let Some(value) = given(args, name) else { return Ok(None) };
    let label = |label: &Value| Some(label.as_str()?.trim().to_string()).filter(|label| (1..=LABEL_MAX).contains(&label.chars().count()));
    let labels = value.as_array().and_then(|list| list.iter().map(label).collect::<Option<Vec<_>>>());
    let labels = labels.filter(|labels| (least..=BUTTONS_MAX).contains(&labels.len()));
    labels.map(Some).ok_or_else(|| format!("bad {name}: not a list of one to three short texts"))
}

struct Activities {
    items: Vec<Item>,
    /// Counts endings and messages, for their keys.
    serial: u64,
    /// The buttons that were clicked and not asked about yet, the oldest first: the id of
    /// the activity and the label. There are never more than activities can run.
    answers: Vec<(String, String)>,
    /// What `activities.json` holds, and when it was last written.
    kept: Vec<Value>,
    kept_at: f64,
    file: StateFile,
}

impl Default for Activities {
    fn default() -> Activities {
        let file = StateFile::new("activities.json");
        Activities { items: Vec::new(), serial: 0, answers: Vec::new(), kept: Vec::new(), kept_at: f64::NEG_INFINITY, file }
    }
}

impl Activities {
    /// What runs, each as the `start` that would post it again, with the login it runs in and
    /// its times on the wall clock.
    fn running_as_posted(&self, session: &str) -> Vec<Value> {
        let entry = |item: &Item| {
            let byte = |part: f32| (part * 255.0).round() as u8;
            json!({
                "session": session,
                "id": item.id,
                "title": item.title,
                "subtitle": item.detail,
                "icon": item.icon.name(),
                "color": item.color.map(|color| format!("#{:02x}{:02x}{:02x}", byte(color.r), byte(color.g), byte(color.b))),
                "progress": item.progress,
                "indeterminate": item.indeterminate,
                "priority": item.priority,
                // (`start` takes no empty list)
                "buttons": Some(&item.buttons).filter(|buttons| !buttons.is_empty() && !item.whole),
                "buttons_if_whole": Some(&item.buttons).filter(|buttons| !buttons.is_empty() && item.whole),
                "started": item.born,
                "ends": item.eta.map(|(seconds, said)| item.born + (said - item.started) + seconds),
            })
        };
        self.items.iter().filter(|item| item.over.is_none()).map(entry).collect()
    }

    /// Brings the file in line with what runs. At once when an activity has come or gone, has
    /// other buttons or asks something else, so that a restart costs none of that; within
    /// `KEEP_EVERY` seconds when one only says something new. To be called after every
    /// change, as `advance` is.
    fn keep(&mut self, cx: &mut Cx) {
        let Some(session) = cx.session else { return };
        let kept = self.running_as_posted(session);
        if kept == self.kept {
            return;
        }
        // (with a question its texts: a click after a restart has to be a click on what was asked last)
        let which = |kept: &[Value]| {
            let one = |entry: &Value| {
                let asks = [&entry["buttons"], &entry["buttons_if_whole"]].map(Value::clone);
                let texts = asks.iter().any(|labels| !labels.is_null()).then(|| [&entry["title"], &entry["subtitle"]].map(Value::clone));
                (entry["id"].clone(), asks, texts)
            };
            kept.iter().map(one).collect::<Vec<_>>()
        };
        if which(&kept) == which(&self.kept) && cx.now < self.kept_at + KEEP_EVERY {
            return cx.wake_at(self.kept_at + KEEP_EVERY);
        }
        self.file.save(cx.data_dir, &kept);
        (self.kept, self.kept_at) = (kept, cx.now);
    }

    /// Puts back what ran when the island before this one quit, if that was in this login.
    /// Each entry is read as a `start` request is, so a file that somebody wrote by hand can
    /// do no more than a request can. A question comes back without opening the view: it
    /// is not new.
    fn load(&mut self, cx: &mut Cx) {
        let Some(session) = cx.session else { return };
        self.kept = self.file.load(cx.data_dir);
        let (now, wall) = (cx.now, cx.wall.unix_secs);
        for kept in self.kept.clone() {
            if kept["session"] != session || self.change(&kept, cx, true, false).is_err() {
                continue;
            }
            let Some(item) = kept["id"].as_str().and_then(|id| self.running(id)).map(|at| &mut self.items[at]) else { continue };
            // Its times, from the wall clock. (One that was set back in between makes nothing younger than now.)
            let time = |name: &str| kept[name].as_f64().filter(|time| time.is_finite());
            item.born = time("started").unwrap_or(wall).min(wall);
            item.started = now - (wall - item.born);
            item.eta = time("ends").map(|ends| (ends - wall, now)).filter(|(left, _)| *left > 0.0);
        }
    }

    fn running(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|item| item.over.is_none() && item.id == id)
    }

    /// The activities, without the messages, best first as the island ranks them: by
    /// priority, then the newer. The document promises that the highest priority is shown first.
    fn ranked(&self) -> Vec<&Item> {
        let mut list: Vec<_> = self.items.iter().filter(|item| !item.id.is_empty()).collect();
        list.sort_by(|a, b| b.priority.cmp(&a.priority).then(b.started.total_cmp(&a.started)));
        list
    }

    /// Puts away the announcement whose time is up and lets the one that has waited longest
    /// have its turn. To be called after every change.
    fn advance(&mut self, cx: &mut Cx) {
        let now = cx.now;
        // (a message that asks for no time at all gets none)
        self.items.retain(|item| item.over.is_none_or(|over| over.secs > 0.0 && over.until().is_none_or(|until| until > now)));
        if !self.items.iter().any(|item| item.over.is_some_and(|over| over.since.is_some())) {
            if let Some(next) = self.items.iter_mut().filter_map(|item| item.over.as_mut()).min_by_key(|over| over.turn) {
                next.since = Some(now);
            }
        }
        let waits = |item: &&Item| item.over.is_some_and(|over| over.since.is_none());
        while self.items.iter().filter(waits).count() > WAITING_MAX {
            // the oldest success makes way, without one the oldest message or cancelled one; a failure never
            let oldest = |success: bool| {
                let may = self.items.iter().filter(waits).filter_map(|item| item.over);
                let may = may.filter(|over| over.outcome != Some(Outcome::Failed) && (!success || over.outcome == Some(Outcome::Done)));
                may.map(|over| over.turn).min()
            };
            let Some(turn) = oldest(true).or_else(|| oldest(false)) else { break };
            self.items.retain(|item| item.over.is_none_or(|over| over.turn != turn));
        }
        if let Some(until) = self.items.iter().find_map(|item| item.over?.until()) {
            cx.wake_at(until);
        }
    }

    /// `start` and `update`: changes the running activity `args` names. `start` makes it if
    /// it is not there. `show`: a question that is new opens the view.
    fn change(&mut self, args: &Value, cx: &mut Cx, start: bool, show: bool) -> Result<(), String> {
        let id = required(args, "id")?;
        if start {
            if id.chars().count() > ID_MAX {
                return Err(format!("bad id: longer than {ID_MAX} characters"));
            }
            required(args, "title")?;
        }
        let at = self.running(id);
        let mut item = match at {
            Some(at) => self.items[at].clone(),
            None if !start => return Err(unknown(id)),
            None if self.items.iter().filter(|item| item.over.is_none()).count() >= RUNNING_MAX => return Err("too many activities".into()),
            None => Item { born: cx.wall.unix_secs, ..Item::new(format!("run:{id}"), id, cx.now) },
        };
        // (what it asks, if it asks: the title, the text under it and the buttons)
        let question = |item: &Item| (!item.buttons.is_empty()).then(|| (item.title.clone(), item.detail.clone(), item.buttons.clone()));
        let before = question(&item);
        item.apply(args, cx.now)?; // on a copy: a request that is refused changes nothing
        // (`update` may take the buttons away with an empty list; `start` has none to take)
        for (name, whole) in [("buttons", false), ("buttons_if_whole", true)] {
            if let Some(buttons) = buttons(args, name, start as usize)? {
                (item.buttons, item.whole) = (buttons, whole);
            }
        }
        let asks = question(&item);
        // New: it asked nothing before, or `start` puts another question under an id that
        // still asks one (the command that asked that was killed, say).
        if asks.is_some() && (before.is_none() || start && asks != before) {
            item.asked = cx.now;
            // A question that is new opens the view, where its buttons are, so that it is seen.
            // Not over a view that is open, whoever's it is: what the user has open is not taken away.
            if show && !cx.any_view_open {
                cx.open(&item.key);
            }
        }
        match at {
            Some(at) => self.items[at] = item,
            None => {
                // a new run: what the one before was answered is not an answer to this one
                self.answers.retain(|(answered, _)| answered != id);
                self.items.push(item);
            }
        }
        Ok(())
    }

    /// `answer`: the label of the button that was clicked, once. Null while it still runs
    /// and nobody has clicked.
    fn answer(&mut self, args: &Value) -> Result<Value, String> {
        let id = required(args, "id")?;
        let label = match self.answers.iter().position(|(answered, _)| answered == id) {
            Some(at) => Some(self.answers.remove(at).1),
            None => self.running(id).map(|_| None).ok_or_else(|| unknown(id))?,
        };
        Ok(json!({ "answer": label }))
    }

    fn end(&mut self, args: &Value, now: f64) -> Result<(), String> {
        let id = required(args, "id")?;
        let at = self.running(id).ok_or_else(|| unknown(id))?;
        let result = arg(args, "result", |value| match value.as_str()? {
            "ok" => Some(Outcome::Done),
            "fail" => Some(Outcome::Failed),
            "cancel" => Some(Outcome::Cancelled),
            _ => None,
        })?;
        let outcome = result.unwrap_or(Outcome::Done);
        let message = text(args, "message")?.filter(|message| !message.is_empty());
        self.serial += 1;
        let item = &mut self.items[at];
        item.detail = message.map_or_else(|| outcome.sentence(now - item.started), String::from);
        item.key = format!("end:{}", self.serial);
        item.over = Some(Over { outcome: Some(outcome), secs: SHOWS, since: None, turn: self.serial });
        Ok(())
    }

    fn notify(&mut self, args: &Value, now: f64) -> Result<(), String> {
        let title = required(args, "title")?;
        let mut note = Item::new(String::new(), "", now);
        note.title = title.into();
        note.detail = text(args, "body")?.unwrap_or_default().into();
        note.icon = text(args, "icon")?.and_then(Icon::from_name).unwrap_or(Icon::Bell);
        note.color = color(args)?;
        let secs = number(args, "seconds", f64::MAX)?.unwrap_or(SHOWS).min(NOTE_MAX);
        self.serial += 1;
        note.over = Some(Over { outcome: None, secs, since: None, turn: self.serial });
        note.key = format!("note:{}", self.serial);
        self.items.push(note);
        Ok(())
    }

    fn list(&self, now: f64) -> Vec<Value> {
        let running = self.ranked().into_iter().filter(|item| item.over.is_none());
        let entry = |item: &Item| {
            json!({
                "id": item.id,
                "title": item.title,
                "subtitle": Some(&item.detail).filter(|detail| !detail.is_empty()),
                "progress": item.progress,
                "indeterminate": item.indeterminate,
                "elapsed": (now - item.started).max(0.0) as u64,
            })
        };
        running.map(entry).collect()
    }

    /// The open view: one block per activity, best first.
    fn draw_view(&mut self, ui: &mut Ui) {
        let blocks = self.ranked();
        if blocks.is_empty() {
            return ui.close(); // the last one has gone: nothing to look at
        }
        let body = ui.rect().inset(THEME.pad_panel);
        let content = blocks.iter().map(|item| item.height() + BLOCK_GAP).sum::<f32>() - BLOCK_GAP;
        let mut clicked = None;
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        ui.scroll("activities", Rect { w: body.w + 10.0, ..body }, content, |ui| {
            // a panel is never under 120 high: in one that is taller than its content, that sits in the middle
            let mut y = ui.rect().y + ((ui.rect().h - content) / 2.0).max(0.0).round();
            for item in &blocks {
                let block = Rect { x: body.x, y, w: body.w, h: item.height() };
                y += block.h + BLOCK_GAP;
                ui.scope(&item.key, |ui| {
                    if let Some(act) = item.draw_block(ui, block) {
                        clicked = Some((item.key.clone(), act));
                    }
                });
            }
        });
        // Dismissed or answered, it goes at once and without an announcement: the click was
        // the user's own act.
        let Some((key, act)) = clicked else { return };
        let Some(at) = self.items.iter().position(|item| item.key == key) else { return };
        let mut item = self.items.remove(at);
        if let Act::Answer(button) = act {
            self.answers.push((item.id, item.buttons.swap_remove(button)));
            // nobody may ever ask: the oldest makes way
            if self.answers.len() > RUNNING_MAX {
                self.answers.remove(0);
            }
        }
        self.keep(&mut ui.cx);
    }
}

impl Module for Activities {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        for item in &self.items {
            // (one that waits for its turn is not on the island yet)
            let Some(since) = item.over.map_or(Some(item.started), |over| over.since) else { continue };
            out.push(match item.over {
                None => {
                    let live = Activity::live(item.key.as_str(), item.priority, since).accent(item.accent()).expandable();
                    match item.progress {
                        Some(fraction) => live.progress(fraction as f32),
                        None if item.indeterminate => live.busy(),
                        None => live,
                    }
                }
                Some(over) => {
                    let banner = Activity::transient(item.key.as_str(), 100, since, since + over.secs).accent(item.accent()).banner();
                    // Success closes the loop: the whole edge lights up in Mint. Failure lights
                    // it in Coral. What was cancelled, and a message, leave it dark.
                    match over.outcome {
                        Some(Outcome::Done | Outcome::Failed) => banner.progress(1.0),
                        _ => banner,
                    }
                }
            });
        }
    }

    fn ipc(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Option<Response> {
        let now = cx.now;
        let done = |result: Result<(), String>| result.map_or_else(Response::err, |()| Response::ok());
        let answer = match cmd {
            "start" => done(self.change(args, cx, true, true)),
            "update" => done(self.change(args, cx, false, true)),
            "end" => done(self.end(args, now)),
            "notify" => done(self.notify(args, now)),
            // These two only read, and `isle ask` looks for its answer four times a second. (What
            // `advance` puts away below had its time, and the tick that is due for that draws it.)
            "answer" | "list" => {
                cx.unchanged();
                match cmd {
                    "answer" => self.answer(args).map_or_else(Response::err, Response::data),
                    _ => Response::data(json!({ "activities": self.list(now) })),
                }
            }
            "clear" => {
                self.items.clear();
                self.answers.clear();
                Response::ok()
            }
            _ => return None,
        };
        self.advance(cx);
        self.keep(cx);
        Some(answer)
    }

    fn start(&mut self, cx: &mut Cx) {
        self.load(cx);
        self.keep(cx); // (what was not put back is not in the file any longer either)
    }

    /// Switched off: nothing of it stays, in the file either.
    fn stop(&mut self, cx: &mut Cx) {
        self.items.clear();
        self.keep(cx);
    }

    fn tick(&mut self, cx: &mut Cx) {
        self.advance(cx);
        self.keep(cx);
    }

    /// A click on an activity opens the view (the island does that). A click on the banner
    /// of an ending or on a message puts it away.
    fn click(&mut self, key: &str, cx: &mut Cx) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.over.is_none() || item.key != key);
        let clicked = self.items.len() < before;
        self.advance(cx); // the next one has its turn at once
        clicked
    }

    fn measure(&self, key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match (presentation, self.items.iter().find(|item| item.key == key)) {
            (Presentation::Expanded, _) => {
                let blocks = self.ranked();
                let content = blocks.iter().map(|item| item.height() + BLOCK_GAP).sum::<f32>() - BLOCK_GAP;
                size(VIEW_WIDTH, content.max(0.0) + 2.0 * THEME.pad_panel)
            }
            (Presentation::Compact, Some(item)) => kit::pill_size(gfx, &item.title, &item.value(cx.now).1),
            (Presentation::Banner, Some(item)) => kit::banner_size(gfx, &item.title, &item.detail),
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation == Presentation::Expanded {
            return self.draw_view(ui); // whatever it was opened for: the view shows them all
        }
        let Some(item) = self.items.iter().find(|item| item.key == key) else { return };
        let (mark, accent) = (Mark::Icon(item.icon), item.accent());
        match presentation {
            Presentation::Compact => {
                let (value, widest) = item.value(ui.now());
                kit::pill(ui, mark, accent, &item.title, &value, &widest);
                if item.progress.is_none() {
                    ui.wake_in(item.next_second(ui.now()));
                }
            }
            Presentation::Minimal => kit::bubble(ui, mark, accent, item.progress.map(|fraction| fraction as f32), item.indeterminate),
            Presentation::Banner | Presentation::Expanded => {
                let at = kit::banner(ui, &item.title, &item.detail);
                match item.over {
                    Some(Over { outcome: Some(outcome), .. }) => kit::badge(ui, at, outcome),
                    _ => ui.icon(at, item.icon, accent),
                }
            }
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        scenarios::all()
    }
}

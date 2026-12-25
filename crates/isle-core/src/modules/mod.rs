//! Feature modules. Each owns one kind of activity and can be switched off.
//!
//! `docs/MODULES.md` is the guide to writing one; `clock.rs` is its worked example.
//! A module file exports one thing, `pub fn new() -> Box<dyn Module>`. A new module takes
//! three lines here: its `pub mod`, its place in `REGISTRY`, and the count in the test
//! `every_module_has_a_distinct_id_and_plain_copy`.

pub mod activities;
pub mod brightness;
pub mod clipboard;
pub mod clock;
pub mod demo;
pub mod devices;
pub mod downloads;
pub mod lockkeys;
pub mod media;
pub mod mic;
pub mod network;
pub mod notifications;
pub mod peripherals;
pub mod power;
pub mod privacy;
pub mod progress;
pub mod quick;
pub mod shelf;
pub(crate) mod state;
pub mod stats;
pub mod timers;
pub mod volume;

use crate::app::WallClock;
use crate::color::Color;
use crate::config::Config;
use crate::geom::{size, Size};
use crate::gfx::{look, Gfx, Icon};
use crate::ipc;
use crate::sim::Scenario;
use crate::sys::{Capability, Command, SysEvent};
use crate::ui::Ui;
use serde_json::Value;
use std::path::Path;

/// Every module, in the order Settings lists them and Home lays out their tiles.
pub const REGISTRY: &[fn() -> Box<dyn Module>] = &[
    clock::new,
    media::new,
    volume::new,
    mic::new,
    brightness::new,
    lockkeys::new,
    timers::new,
    activities::new,
    progress::new,
    downloads::new,
    stats::new,
    privacy::new,
    devices::new,
    network::new,
    power::new,
    peripherals::new,
    clipboard::new,
    notifications::new,
    shelf::new,
    quick::new,
    demo::new,
];

/// How high the header of a tile on Home is (its icon and name), so that tiles side by side line up.
pub(crate) const TILE_HEAD: f32 = 24.0;

/// What a module is, for Settings and the config file.
#[derive(Debug)]
pub struct ModuleMeta {
    /// Key in the config file, IPC target, prefix of its hotkey actions. Lowercase, no spaces.
    pub id: &'static str,
    /// Shown in Settings. Sentence case.
    pub name: &'static str,
    /// One plain sentence for Settings.
    pub about: &'static str,
    pub icon: Icon,
    pub default_enabled: bool,
    /// Not listed in Settings (the internal `demo` module). A tile it has still shows on Home.
    pub hidden: bool,
    /// The module's own settings. Settings draws them; read them with [`Cx::flag`] and friends.
    pub options: &'static [OptionSpec],
}

/// One setting of a module, stored in the config file as `modules.<id>.<key>`.
#[derive(Debug)]
pub struct OptionSpec {
    pub key: &'static str,
    /// Sentence case: "Show seconds".
    pub label: &'static str,
    pub kind: OptionKind,
}

#[derive(Debug)]
pub enum OptionKind {
    /// Read with [`Cx::flag`].
    Toggle { default: bool },
    /// One of a few named values, each `(value in the config file, label)`. Read with [`Cx::choice`].
    Choice { choices: &'static [(&'static str, &'static str)], default: &'static str },
    /// A number from `min` to `max` in steps of `step`. Read with [`Cx::number`].
    Slider { min: f32, max: f32, step: f32, default: f32 },
}

/// The four ways the island can show an activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Presentation {
    /// In the pill: 34 high, 96 to 440 wide.
    Compact,
    /// In the bubble beside the pill: 34 x 34.
    Minimal,
    /// A transient that needs more room than the pill: at most 440 x 96.
    Banner,
    /// The interactive panel: at most 560 x 640.
    Expanded,
}

impl Presentation {
    /// What [`Module::measure`] answers when a module does not say.
    pub fn default_size(self) -> Size {
        match self {
            Presentation::Compact => size(120.0, look::PILL_HEIGHT),
            Presentation::Minimal => size(look::PILL_HEIGHT, look::PILL_HEIGHT),
            Presentation::Banner => size(320.0, 64.0),
            Presentation::Expanded => size(360.0, 200.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Stays until the module stops reporting it.
    Live,
    /// Takes the pill over and hands it back at `until` (on the clock of [`Cx::now`]).
    Transient { until: f64 },
}

/// How a transient shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Compact,
    Banner,
}

/// Something a module wants on the island right now. Reported afresh on every update.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    /// Names this activity among the module's own; handed back to `measure`, `draw` and `click`.
    pub key: String,
    pub kind: Kind,
    pub form: Form,
    /// Among live activities the highest owns the pill. 0 is filler: it shows only when
    /// nothing else does, and never as the bubble.
    pub priority: u8,
    /// When it began (clock of [`Cx::now`]). The newer of two equals wins.
    pub since: f64,
    /// Its signal color: the lit edge, and whatever the module draws with it.
    pub accent: Color,
    /// 0..=1, shown as the lit edge of the pill.
    pub progress: Option<f32>,
    /// Work of unknown length: a lit segment travels the edge. Ignored when `progress` is set.
    pub busy: bool,
    /// A click on the pill opens `Presentation::Expanded` for it.
    pub expandable: bool,
}

impl Activity {
    /// A live activity. Add to it with the methods below.
    pub fn live(key: impl Into<String>, priority: u8, since: f64) -> Activity {
        Activity {
            key: key.into(),
            kind: Kind::Live,
            form: Form::Compact,
            priority,
            since,
            accent: look::INK,
            progress: None,
            busy: false,
            expandable: false,
        }
    }

    /// A transient that began at `since` and shows until `until`, in the pill unless [`banner`](Self::banner) is added.
    pub fn transient(key: impl Into<String>, priority: u8, since: f64, until: f64) -> Activity {
        Activity { kind: Kind::Transient { until }, ..Activity::live(key, priority, since) }
    }

    pub fn accent(mut self, color: Color) -> Activity {
        self.accent = color;
        self
    }

    pub fn progress(mut self, fraction: f32) -> Activity {
        self.progress = Some(fraction);
        self
    }

    pub fn busy(mut self) -> Activity {
        self.busy = true;
        self
    }

    pub fn banner(mut self) -> Activity {
        self.form = Form::Banner;
        self
    }

    pub fn expandable(mut self) -> Activity {
        self.expandable = true;
        self
    }
}

/// How many of Home's two columns a module's tile takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSpan {
    One,
    Two,
}

impl TileSpan {
    /// Space between two tiles on Home.
    pub const GAP: f32 = 12.0;

    /// The size Home gives a tile: 184 x 80 for one column, 380 x 80 for both.
    pub fn size(self) -> Size {
        match self {
            TileSpan::One => size(184.0, 80.0),
            TileSpan::Two => size(2.0 * 184.0 + TileSpan::GAP, 80.0),
        }
    }
}

/// What a module asked for during one call.
#[derive(Debug, Default)]
pub(crate) struct Outbox {
    pub commands: Vec<Command>,
    /// The earliest time it wants `tick` called.
    pub wake: Option<f64>,
    pub nav: Option<Nav>,
    /// It only read something: what is drawn is as it was.
    pub unchanged: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Nav {
    Open(String),
    Close,
}

/// What a module is told with every call, and what it can ask for.
pub struct Cx<'a> {
    /// Monotonic seconds. Activities' `since` and `until` are on this clock.
    pub now: f64,
    /// The time of day, for anything a person reads.
    pub wall: WallClock,
    /// All settings. The module's own are easier to read with `flag`, `choice` and `number`.
    pub config: &'a Config,
    /// Where to keep state that must outlive a restart. None in tests and the simulator.
    pub data_dir: Option<&'a Path>,
    /// The login the island runs in (`Env::session`), for state that must not outlive that.
    pub session: Option<&'a str>,
    /// The island is on screen: not hidden by a fullscreen app, the lock screen or the idle style.
    pub visible: bool,
    /// Home is open, so the module's tile, if it has one, is on screen.
    pub home_open: bool,
    /// A view is open, whoever's it is: Home, Settings, or the expanded view of this module or of another.
    pub any_view_open: bool,
    /// The key the module's expanded view is open with, while it is open.
    pub view: Option<&'a str>,
    pub(crate) meta: &'static ModuleMeta,
    pub(crate) out: &'a mut Outbox,
}

impl<'a> Cx<'a> {
    fn option(&self, key: &str) -> (Option<&'a Value>, Option<&'static OptionKind>) {
        let spec = self.meta.options.iter().find(|spec| spec.key == key).map(|spec| &spec.kind);
        debug_assert!(spec.is_some(), "module {} has no option {key:?}", self.meta.id);
        (self.config.modules.get(self.meta.id).and_then(|module| module.options.get(key)), spec)
    }

    /// The module's `Toggle` option `key`: what the user chose, else its default.
    pub fn flag(&self, key: &str) -> bool {
        match self.option(key) {
            (value, Some(OptionKind::Toggle { default })) => value.and_then(Value::as_bool).unwrap_or(*default),
            _ => false,
        }
    }

    /// The module's `Choice` option `key`: the chosen value, else its default.
    pub fn choice(&self, key: &str) -> &'static str {
        match self.option(key) {
            (value, Some(OptionKind::Choice { choices, default })) => {
                let chosen = value.and_then(Value::as_str);
                choices.iter().map(|(value, _)| *value).find(|value| Some(*value) == chosen).unwrap_or(default)
            }
            _ => "",
        }
    }

    /// The module's `Slider` option `key`, kept within its range.
    pub fn number(&self, key: &str) -> f32 {
        match self.option(key) {
            (value, Some(OptionKind::Slider { min, max, default, .. })) => {
                // (not `clamp`, which panics when a module has declared `min` above `max`)
                value.and_then(Value::as_f64).map_or(*default, |v| (v as f32).min(*max).max(*min))
            }
            _ => 0.0,
        }
    }

    /// Hands a command to the platform (set the volume, open a file, play a sound).
    pub fn send(&mut self, command: Command) {
        self.out.commands.push(command);
    }

    /// Asks for `tick` in this many seconds. The earliest request stands and the tick uses
    /// it up: in `tick`, ask again for whatever is still ahead. NaN or an infinity asks for
    /// nothing.
    pub fn wake_in(&mut self, secs: f64) {
        if secs.is_finite() {
            self.wake_at(self.now + secs.max(0.0));
        }
    }

    /// Asks for `tick` at this time on the clock of `now`. NaN or an infinity asks for nothing.
    pub fn wake_at(&mut self, at: f64) {
        // (a NaN here would be a tick that never comes due and a wake that is always pending)
        if at.is_finite() {
            self.out.wake = Some(self.out.wake.map_or(at, |earlier| earlier.min(at)));
        }
    }

    /// In `ipc`: says that the request only read something, so that the island does not draw
    /// itself again for it. A program may ask several times a second.
    pub fn unchanged(&mut self) {
        self.out.unchanged = true;
    }

    /// Opens the module's expanded view: `draw(key, Presentation::Expanded, ..)`.
    pub fn open(&mut self, key: &str) {
        self.out.nav = Some(Nav::Open(key.into()));
    }

    /// Closes whatever view is open: not only the module's own, but also another module's,
    /// Home or Settings. Unless it is called from the module's own view, ask `view` first.
    pub fn close(&mut self) {
        self.out.nav = Some(Nav::Close);
    }

    /// The same context for a shorter time (for a `Ui` inside a `Ui`).
    pub(crate) fn reborrow(&mut self) -> Cx<'_> {
        Cx {
            now: self.now,
            wall: self.wall,
            config: self.config,
            data_dir: self.data_dir,
            session: self.session,
            visible: self.visible,
            home_open: self.home_open,
            any_view_open: self.any_view_open,
            view: self.view,
            meta: self.meta,
            out: self.out,
        }
    }
}

/// One feature of the island. Every method but `meta` has a default that does nothing,
/// so a module implements only what it has. See `docs/MODULES.md` for when each is called.
pub trait Module {
    fn meta(&self) -> &'static ModuleMeta;

    /// The module was switched on: at launch, or by the user. It is a fresh `new()` each time.
    fn start(&mut self, _cx: &mut Cx) {}

    /// The module was switched off. Undo what must not stay behind. (A `KeepAwake(true)`
    /// it leaves on is ended by the island, also when a panic takes the module out and
    /// this is never called. Nothing else is undone for it.)
    fn stop(&mut self, _cx: &mut Cx) {}

    /// The providers to run right now. May depend on state: ask only for what is in use.
    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        Vec::new()
    }

    /// Something happened. Every event reaches every module that is on, except pointer,
    /// key and focus events (widgets read those from the `Ui`), IPC (see `ipc`), the
    /// island's own hotkeys (`toggle`, `home`) and `HotkeysRefused`.
    fn event(&mut self, _event: &SysEvent, _cx: &mut Cx) {}

    /// A wake asked for with `wake_in` or `wake_at` is due, or the settings changed.
    fn tick(&mut self, _cx: &mut Cx) {}

    /// What should be on the island right now. Called on every update: keep it cheap.
    fn activities(&self, _cx: &Cx, _out: &mut Vec<Activity>) {}

    /// The size `draw` wants for this activity in this presentation, in logical pixels.
    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, _gfx: &mut Gfx) -> Size {
        presentation.default_size()
    }

    /// Draws one activity in `ui.rect()`. Called only for activities reported this update,
    /// and for the expanded view for as long as it is open.
    fn draw(&mut self, _key: &str, _presentation: Presentation, _ui: &mut Ui) {}

    /// The user clicked this activity's pill or banner. True = dealt with; otherwise the
    /// island opens the expanded view (if `expandable`), else that of the live activity a
    /// transient is showing over (if that one is expandable), else Home.
    fn click(&mut self, _key: &str, _cx: &mut Cx) -> bool {
        false
    }

    /// A request over the pipe: `isle call <id> <cmd> [json]`. None = no such command.
    fn ipc(&mut self, _cmd: &str, _args: &Value, _cx: &mut Cx) -> Option<ipc::Response> {
        None
    }

    /// The module's tile on Home, if it has one.
    fn tile(&self) -> Option<TileSpan> {
        None
    }

    /// Draws that tile in `ui.rect()`.
    fn draw_tile(&mut self, _ui: &mut Ui) {}

    /// Actions that can be bound to global hotkeys: `(action id, label)`. A press arrives
    /// in `event` as `SysEvent::Hotkey("<module id>.<action id>")`.
    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Scripted runs for `isle-sim`: `(name, script)`, a script being a `fn(&mut Sim)`.
    /// Each becomes one contact sheet.
    fn scenarios(&self) -> Vec<(&'static str, Scenario)> {
        Vec::new()
    }
}

/// For a module's own unit tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Calls `f` with a context for the module `meta`, as the island would make it, and
    /// returns what `f` did with it: its result, and the commands, wake and view it asked
    /// for. This tests a module's logic without the island around it; to test what
    /// the island then shows, use `Sim`.
    pub fn with_cx<R>(meta: &'static ModuleMeta, config: &Config, now: f64, wall: WallClock, f: impl FnOnce(&mut Cx) -> R) -> (R, Outbox) {
        let mut out = Outbox::default();
        let mut cx = Cx { now, wall, config, data_dir: None, session: None, visible: true, home_open: false, any_view_open: false, view: None, meta, out: &mut out };
        let result = f(&mut cx);
        (result, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    static META: ModuleMeta = ModuleMeta {
        id: "sample",
        name: "Sample",
        about: "For the tests.",
        icon: Icon::Circle,
        default_enabled: true,
        hidden: false,
        options: &[
            OptionSpec { key: "loud", label: "Loud", kind: OptionKind::Toggle { default: true } },
            OptionSpec {
                key: "mode",
                label: "Mode",
                kind: OptionKind::Choice { choices: &[("a", "First"), ("b", "Second")], default: "a" },
            },
            OptionSpec { key: "bars", label: "Bars", kind: OptionKind::Slider { min: 2.0, max: 12.0, step: 1.0, default: 6.0 } },
            OptionSpec { key: "odd", label: "Odd", kind: OptionKind::Slider { min: 3.0, max: 1.0, step: 1.0, default: 3.0 } },
        ],
    };

    fn read<R>(config: &Config, f: impl FnOnce(&mut Cx) -> R) -> (R, Outbox) {
        testing::with_cx(&META, config, 10.0, WallClock { unix_secs: 0.0, utc_offset_secs: 0 }, f)
    }

    #[test]
    fn options_fall_back_to_their_defaults_and_stay_in_range() {
        let mut config = Config::default();
        assert_eq!(read(&config, |cx| (cx.flag("loud"), cx.choice("mode"), cx.number("bars"))).0, (true, "a", 6.0));
        config.set_path("modules.sample", json!({ "loud": false, "mode": "b", "bars": 9 })).unwrap();
        assert_eq!(read(&config, |cx| (cx.flag("loud"), cx.choice("mode"), cx.number("bars"))).0, (false, "b", 9.0));
        // what the file holds may be anything: wrong types and values out of range do not get through
        config.set_path("modules.sample", json!({ "loud": "yes", "mode": "z", "bars": 400 })).unwrap();
        assert_eq!(read(&config, |cx| (cx.flag("loud"), cx.choice("mode"), cx.number("bars"))).0, (true, "a", 12.0));
        // and a range declared the wrong way round is its lower end, not a panic
        config.set_path("modules.sample.odd", json!(2)).unwrap();
        assert_eq!(read(&config, |cx| cx.number("odd")).0, 3.0);
    }

    #[test]
    fn the_earliest_wake_stands() {
        let config = Config::default();
        let ((), out) = read(&config, |cx| {
            cx.wake_in(5.0);
            cx.wake_in(2.0);
            cx.wake_at(40.0);
            cx.wake_in(-3.0); // never in the past
            cx.send(Command::LockWorkstation);
        });
        assert_eq!(out.wake, Some(10.0));
        assert_eq!(out.commands, [Command::LockWorkstation]);
    }

    /// A remaining time worked out as 0.0 / 0.0 must not become a wake: the island could
    /// neither run a tick that never comes due nor sleep with one pending.
    #[test]
    fn a_wake_at_nan_or_an_infinity_is_not_asked_for() {
        let config = Config::default();
        for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(read(&config, |cx| cx.wake_at(odd)).1.wake, None, "wake_at({odd})");
            assert_eq!(read(&config, |cx| cx.wake_in(odd)).1.wake, None, "wake_in({odd})");
            // and it takes nothing from a request that is one, before it or after
            let ((), out) = read(&config, |cx| {
                cx.wake_in(5.0);
                cx.wake_at(odd);
                cx.wake_in(odd);
                cx.wake_at(12.0);
            });
            assert_eq!(out.wake, Some(12.0), "{odd}");
        }
    }

    #[test]
    fn a_test_context_plays_states_and_says_what_was_asked_for() {
        let config = Config::default();
        let (seen, out) = read(&config, |cx| {
            (cx.visible, cx.home_open, cx.view) = (false, true, Some("timer"));
            cx.open("timer");
            (cx.visible, cx.home_open, cx.view.map(String::from))
        });
        assert_eq!(seen, (false, true, Some("timer".to_string())));
        assert_eq!(out.nav, Some(Nav::Open("timer".into())));
        assert_eq!(read(&config, |cx| cx.close()).1.nav, Some(Nav::Close));
    }

    #[test]
    fn every_module_has_a_distinct_id_and_plain_copy() {
        let metas: Vec<_> = REGISTRY.iter().map(|new| new().meta()).collect();
        assert_eq!(metas.len(), 21, "the 20 modules of the design and demo");
        for (i, meta) in metas.iter().enumerate() {
            assert!(metas[..i].iter().all(|other| other.id != meta.id), "{} is listed twice", meta.id);
            assert!(meta.id.chars().all(|c| c.is_ascii_lowercase()), "{}", meta.id);
            assert!(!meta.name.is_empty() && meta.about.ends_with('.'), "{}", meta.id);
            for text in [meta.name, meta.about] {
                assert!(text != text.to_uppercase() && !text.contains(" · "), "{text:?}");
            }
        }
        let off: Vec<_> = metas.iter().filter(|meta| !meta.default_enabled).map(|meta| meta.id).collect();
        assert_eq!(off, ["brightness", "peripherals", "notifications", "demo"], "off by default, as the table in docs/DESIGN.md says");
        assert_eq!(metas.iter().filter(|meta| meta.hidden).map(|meta| meta.id).collect::<Vec<_>>(), ["demo"]);
    }
}

//! The island's behavior, driven through the simulator as the platform would drive it.
//!
//! No test here runs on the registry: each builds the island with the few modules it is
//! about (the clock, the demo module, the probes below), so that none of them depends on
//! what the real modules need, show or answer.

use super::host::Host;
use super::views::View;
use crate::app::Env;
use crate::config::Config;
use crate::geom::{vec2, Rect, RectI, Size, Vec2};
use crate::gfx::{Gfx, Icon};
use crate::ipc::Response;
use crate::modules::{clock, demo, Activity, Cx, Module, ModuleMeta, Presentation, TileSpan};
use crate::sim::{scenarios::HOSTILE, Sim};
use crate::sys::*;
use crate::ui::{Ui, THEME};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// ---- a module that says what happens to it ----

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Set by a test: the next time the probe's tile is drawn it opens the probe's view, as if clicked.
    static TILE_OPENS: Cell<bool> = const { Cell::new(false) };
}

fn log(line: impl Into<String>) {
    LOG.with_borrow_mut(|log| log.push(line.into()));
}

/// What the probes have logged since the last call.
pub(crate) fn logged() -> Vec<String> {
    LOG.take()
}

struct Probe {
    meta: &'static ModuleMeta,
    /// Set over IPC: `click` then says it has dealt with the click, or opens a view for it.
    takes_clicks: bool,
    opens_on_click: bool,
    live: bool,
}

static PROBE: ModuleMeta = ModuleMeta {
    id: "probe",
    name: "Probe",
    about: "Says what happens to it.",
    icon: Icon::Circle,
    default_enabled: true,
    hidden: false,
    options: &[],
};

static OTHER: ModuleMeta = ModuleMeta {
    id: "other",
    name: "Other",
    about: "A second probe, off until asked for.",
    icon: Icon::Circle,
    default_enabled: false,
    hidden: false,
    options: &[],
};

fn probe() -> Box<dyn Module> {
    Box::new(Probe { meta: &PROBE, takes_clicks: false, opens_on_click: false, live: true })
}

fn other() -> Box<dyn Module> {
    Box::new(Probe { meta: &OTHER, takes_clicks: false, opens_on_click: false, live: false })
}

impl Module for Probe {
    fn meta(&self) -> &'static ModuleMeta {
        self.meta
    }

    fn start(&mut self, _cx: &mut Cx) {
        log(format!("{} start", self.meta.id));
    }

    fn stop(&mut self, cx: &mut Cx) {
        log(format!("{} stop", self.meta.id));
        cx.send(Command::KeepAwake(false));
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        let mut needs = vec![Capability::Volume];
        needs.extend(cx.view.map(|_| Capability::AudioSessions));
        needs.extend(cx.home_open.then_some(Capability::Stats));
        needs
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if matches!(event, SysEvent::Hotkey(id) if id == "probe.open") {
            cx.open("from hotkey");
        }
        let what = match event {
            SysEvent::Volume(volume) => format!("volume {}", volume.level),
            SysEvent::Hotkey(id) => format!("hotkey {id}"),
            SysEvent::Drag(drag) => format!("drag {:?}", drag.kind),
            SysEvent::DragFinished(accepted) => format!("drag finished {accepted}"),
            SysEvent::Display(_) => "display".into(),
            other => format!("{other:?}").split('(').next().unwrap_or_default().to_string(),
        };
        log(format!("{} event {what}", self.meta.id));
    }

    fn tick(&mut self, cx: &mut Cx) {
        log(format!("{} tick at {:.2}", self.meta.id, cx.now));
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if self.live {
            out.push(Activity::live("probe", 30, 1.0).expandable());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, _gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Expanded => Size { w: 300.0, h: 200.0 },
            _ => Size { w: 150.0, h: 34.0 },
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation != Presentation::Expanded {
            return;
        }
        for key in &ui.input().keys {
            log(format!("key {:?}", key.key));
        }
        let (button, rest) = ui.rect().inset(THEME.pad_panel).split_top(40.0);
        if ui.button("poke", button, "Poke") {
            log(format!("poked in view {key}"));
        }
        let tile = ui.tile("file", rest.split_top(40.0).0);
        if tile.dragged {
            ui.send(Command::StartDrag(vec![r"C:\a.txt".into()]));
        }
        if tile.clicked {
            log("file clicked");
        }
        if ui.button("close", rest.split_bottom(40.0).1, "Close") {
            ui.close();
        }
    }

    fn click(&mut self, key: &str, cx: &mut Cx) -> bool {
        log(format!("click {key}"));
        if self.opens_on_click {
            cx.open("from click");
        }
        self.takes_clicks || self.opens_on_click
    }

    fn ipc(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Option<Response> {
        match cmd {
            "wake" => cx.wake_in(args["secs"].as_f64()?),
            // (written past `wake_at`, which may come to refuse such a time itself: this is about the island)
            "wake-at" => cx.out.wake = Some(args["at"].as_str()?.parse().ok()?),
            "take-clicks" => self.takes_clicks = true,
            "open-on-click" => self.opens_on_click = true,
            "open" => cx.open("from ipc"),
            "awake" => cx.send(Command::KeepAwake(true)),
            "now" => return Some(Response::data(json!(cx.now))),
            _ => return None,
        }
        Some(Response::ok())
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        assert_eq!(ui.rect().size(), TileSpan::One.size());
        if ui.tile("tile", ui.rect()).clicked || TILE_OPENS.take() {
            ui.open("from tile");
        }
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[("poke", "Poke the probe")]
    }
}

// ---- a module that is in the pill and in the bubble at once ----

static PAIR: ModuleMeta = ModuleMeta {
    id: "pair",
    name: "Pair",
    about: "Two activities with the same widget in each.",
    icon: Icon::Circle,
    default_enabled: true,
    hidden: false,
    options: &[],
};

struct Pair;

fn pair() -> Box<dyn Module> {
    Box::new(Pair)
}

impl Module for Pair {
    fn meta(&self) -> &'static ModuleMeta {
        &PAIR
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        out.extend([Activity::live("first", 70, 1.0), Activity::live("second", 60, 1.0)]);
    }

    /// The same id in the pill and in the bubble, heading for different values.
    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        let level = ui.animate("level", if presentation == Presentation::Compact { 0.8 } else { 0.2 });
        log(format!("{presentation:?} {level} after {:.4}", ui.dt()));
    }
}

// ---- a module that panics where it is told to ----

thread_local! {
    /// The entry point in which the rogue module panics, the next time it is called there.
    static ROGUE_PANICS_IN: Cell<&'static str> = const { Cell::new("") };
}

static ROGUE: ModuleMeta = ModuleMeta {
    id: "rogue",
    name: "Rogue",
    about: "Panics where it is told to.",
    icon: Icon::Circle,
    default_enabled: true,
    hidden: false,
    options: &[],
};

#[derive(Default)]
struct Rogue {
    panicked: Cell<bool>,
}

fn rogue() -> Box<dyn Module> {
    Box::new(Rogue::default())
}

impl Rogue {
    fn at(&self, here: &'static str) {
        if self.panicked.get() {
            log(format!("rogue was called in {here} after it had panicked"));
        }
        if ROGUE_PANICS_IN.get() == here {
            ROGUE_PANICS_IN.set("");
            self.panicked.set(true);
            panic!("the rogue module panics in {here}, as the test asked");
        }
    }
}

impl Drop for Rogue {
    fn drop(&mut self) {
        // (a module that has panicked may panic again here, which is why the island must not do this)
        assert!(!self.panicked.get() || std::thread::panicking(), "a module that has panicked was dropped");
    }
}

impl Module for Rogue {
    fn meta(&self) -> &'static ModuleMeta {
        &ROGUE
    }

    fn start(&mut self, _cx: &mut Cx) {
        self.at("start");
    }

    fn stop(&mut self, _cx: &mut Cx) {
        self.at("stop");
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        self.at("needs");
        vec![Capability::Network]
    }

    /// With every event it has the PC kept awake, and its `stop` does not undo that.
    fn event(&mut self, _event: &SysEvent, cx: &mut Cx) {
        cx.send(Command::KeepAwake(true)); // (what it asked for before it panics is not acted on)
        self.at("event");
    }

    fn tick(&mut self, _cx: &mut Cx) {
        self.at("tick");
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        // (two, so that it has the pill and the bubble: drawn twice in a frame)
        out.extend([Activity::live("rogue", 80, 2.0).expandable(), Activity::live("beside", 70, 2.0)]);
        self.at("activities");
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, _gfx: &mut Gfx) -> Size {
        self.at("measure");
        presentation.default_size()
    }

    fn draw(&mut self, _key: &str, _presentation: Presentation, ui: &mut Ui) {
        // with the canvas in a state the island has to put right: a clip pushed and never popped
        let half = ui.rect().split_left(ui.rect().w / 2.0).0;
        ui.canvas().push_clip(half);
        self.at("draw");
        ui.canvas().pop_clip();
    }

    fn click(&mut self, _key: &str, _cx: &mut Cx) -> bool {
        self.at("click");
        false
    }

    fn ipc(&mut self, cmd: &str, _args: &Value, cx: &mut Cx) -> Option<Response> {
        self.at("ipc");
        if cmd == "wake" {
            cx.wake_in(0.1);
        }
        Some(Response::ok())
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    fn draw_tile(&mut self, _ui: &mut Ui) {
        self.at("draw_tile");
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[("go", "Go rogue")]
    }
}

// ---- what a view of the island's own does, for a test ----

type ViewScript = Box<dyn FnMut(View, &mut Ui, &mut Host)>;

thread_local! {
    static VIEW_SCRIPT: RefCell<Option<ViewScript>> = const { RefCell::new(None) };
}

/// The island calls this when it has drawn one of its own views: a test can have the view
/// do more, so that what a view may ask of the island is tested here, whatever Home and
/// Settings come to do.
pub(super) fn as_the_view(view: View, ui: &mut Ui, host: &mut Host) {
    VIEW_SCRIPT.with_borrow_mut(|script| script.iter_mut().for_each(|script| script(view, ui, host)));
}

/// Takes the script away again when the test is over, however it ends.
pub(crate) struct Scripted;

impl Drop for Scripted {
    fn drop(&mut self) {
        VIEW_SCRIPT.set(None);
    }
}

pub(crate) fn view_script(script: impl FnMut(View, &mut Ui, &mut Host) + 'static) -> Scripted {
    VIEW_SCRIPT.set(Some(Box::new(script)));
    Scripted
}

/// One thing a test does to the island, named for the message when it goes wrong.
type Act = fn(&mut Sim);

/// The island with the clock, the demo module and the two probes.
pub(crate) fn sim() -> Sim {
    logged();
    Sim::new().with_modules(&[clock::new, probe, other, demo::new])
}

/// The island with the clock alone: what it does while nothing is going on.
fn idle_sim() -> Sim {
    Sim::new().with_modules(&[clock::new])
}

/// The island with the clock and the demo module, which is on.
fn demo_sim() -> Sim {
    let mut sim = Sim::new().with_modules(&[clock::new, demo::new]);
    sim.enable("demo");
    sim
}

fn start(sim: &mut Sim, args: Value) {
    let answer = sim.ipc("demo", "start", args);
    assert!(answer.ok, "{answer:?}");
}

fn set(sim: &mut Sim, path: &str, value: Value) {
    let answer = sim.ipc("shell", "config.set", json!({ "path": path, "value": value }));
    assert!(answer.ok, "{path}: {answer:?}");
}

fn owner(sim: &mut Sim) -> String {
    let state = sim.state();
    format!("{} {}", state["owner"]["module"].as_str().unwrap_or("-"), state["owner"]["key"].as_str().unwrap_or("-"))
}

pub(crate) fn view(sim: &mut Sim) -> Option<String> {
    sim.state()["view"].as_str().map(String::from)
}

/// A rectangle of the state, in physical pixels on the monitor.
pub(crate) fn glass(sim: &mut Sim, name: &str) -> Rect {
    let state = sim.state();
    let of = |side: &str| state[name][side].as_f64().unwrap_or(f64::NAN) as f32;
    Rect { x: of("x"), y: of("y"), w: of("w"), h: of("h") }
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("isle-shell-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- who shows ----

#[test]
fn idle_it_shows_the_clock_where_the_target_pc_has_its_taskbar() {
    let mut sim = idle_sim();
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "clock time");
    let state = sim.state();
    assert_eq!((state["visible"].as_bool(), state["presentation"].as_str()), (Some(true), Some("compact")));
    assert_eq!(glass(&mut sim, "glass"), Rect { x: 1232.0, y: 7.0, w: 96.0, h: 34.0 }, "the narrowest pill, centered in the 48 px strip");
    let frame = sim.frame().unwrap();
    assert_eq!((frame.origin, frame.width, frame.height), ((1212, -13), 136, 74), "the glass and a margin of 20");
    assert_eq!(frame.rgba.len(), 136 * 74 * 4);
    assert_eq!(frame.shadow.len(), frame.rgba.len());
}

#[test]
fn priority_recency_and_the_users_pick_decide_the_pill() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "music", "title": "Music", "priority": 40 }));
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "demo music", "anything beats the idle clock");
    assert_eq!(sim.state()["bubble"], Value::Null, "and the clock is nobody's bubble");
    start(&mut sim, json!({ "key": "timer", "title": "Timer", "priority": 60 }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer");
    assert_eq!(sim.state()["bubble"]["key"], "music");
    start(&mut sim, json!({ "key": "build", "title": "Build", "priority": 60 }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo build", "the newer of two equals");
    assert_eq!(sim.state()["bubble"]["key"], "timer");

    // clicking the bubble swaps; the choice holds against what was there already ("build", the
    // newer of two equals) and against a newcomer that ranks below it
    let bubble = glass(&mut sim, "bubble_glass").center();
    sim.click(bubble.x, bubble.y);
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer");
    assert_eq!(sim.state()["bubble"]["key"], "build");
    start(&mut sim, json!({ "key": "copy", "title": "Copy", "priority": 45 }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer");
    // a transient takes the pill over the choice and hands it back to it
    start(&mut sim, json!({ "key": "volume", "title": "Volume", "kind": "transient", "seconds": 1.0, "priority": 200 }));
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "demo volume");
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer");
    // the choice ends when something that outranks it begins, and does not come back after it
    start(&mut sim, json!({ "key": "urgent", "title": "Urgent", "priority": 200 }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo urgent");
    sim.ipc("demo", "end", json!({ "key": "urgent" }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo build", "back to rank, not to the choice");
}

/// One click must not decide the pill for days: the clock, which the wheel reaches, never ends.
#[test]
fn a_pick_lasts_until_something_that_outranks_it_begins_or_it_ends() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "music", "title": "Music", "priority": 40 }));
    start(&mut sim, json!({ "key": "timer", "title": "Timer", "priority": 60 }));
    sim.run(1.0);
    let at = sim.pill_center();
    sim.wheel(at.x, at.y, 1.0);
    sim.leave();
    sim.run(600.0);
    assert_eq!(owner(&mut sim), "clock time", "an activity that was already there when the pick was made does not end it");
    // nor does one that was there and moves up: it does not begin
    sim.ipc("demo", "update", json!({ "key": "music", "title": "Music, louder" }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "clock time");
    start(&mut sim, json!({ "key": "download", "title": "Download", "priority": 45 }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer", "the pick is over, and the best of all has the pill again");

    // a pick that ends by itself is over too
    let bubble = glass(&mut sim, "bubble_glass").center();
    sim.click(bubble.x, bubble.y);
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo download");
    sim.ipc("demo", "end", json!({ "key": "download" }));
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo timer");
}

/// A touchpad, a free-spinning wheel and a streaming client send fractions of a notch.
#[test]
fn the_wheel_over_the_pill_takes_one_step_a_notch_however_it_is_sent() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "music", "title": "Music", "priority": 40 }));
    start(&mut sim, json!({ "key": "timer", "title": "Timer", "priority": 60 }));
    sim.run(1.0);
    let at = sim.pill_center();
    let turn = |sim: &mut Sim, dy: f32, times: usize| (0..times).for_each(|_| sim.wheel(at.x, at.y, dy));
    turn(&mut sim, -0.1, 9);
    assert_eq!(owner(&mut sim), "demo timer", "nine tenths of a notch");
    turn(&mut sim, -0.1, 1);
    assert_eq!(owner(&mut sim), "demo music", "the tenth: one step");
    turn(&mut sim, -1.0 / 6.0, 6);
    assert_eq!(owner(&mut sim), "clock time");
    // back by less than what was turned on: the two are added up
    turn(&mut sim, -0.5, 1);
    turn(&mut sim, 0.5, 1);
    turn(&mut sim, -0.5, 1);
    assert_eq!(owner(&mut sim), "clock time");
    // what is left over goes when the pointer leaves the pill
    sim.move_to(at.x, at.y + 200.0);
    turn(&mut sim, -0.6, 1);
    assert_eq!(owner(&mut sim), "clock time");
    turn(&mut sim, -0.4, 1);
    assert_eq!(owner(&mut sim), "demo timer");
    for odd in [f32::NAN, f32::INFINITY, -1e30] {
        turn(&mut sim, odd, 1); // (nothing to assert but that it goes on)
    }
}

#[test]
fn the_wheel_over_the_pill_steps_through_the_live_activities() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "music", "title": "Music", "priority": 40 }));
    start(&mut sim, json!({ "key": "timer", "title": "Timer", "priority": 60 }));
    sim.run(1.0);
    let at = sim.pill_center();
    let mut seen = Vec::new();
    for _ in 0..3 {
        sim.wheel(at.x, at.y, -1.0);
        sim.run(1.0);
        seen.push(owner(&mut sim));
    }
    assert_eq!(seen, ["demo music", "clock time", "demo timer"], "in order of rank, and round again");
    sim.wheel(at.x, at.y, 1.0);
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "clock time", "and the other way");
    assert_eq!(sim.state()["bubble"]["key"], "timer", "the best of the rest rides along");
    // not while the pointer is elsewhere
    sim.wheel(at.x, at.y + 200.0, -1.0);
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "clock time");
}

#[test]
fn a_transient_takes_the_pill_in_its_form_and_hands_it_back() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "music", "title": "Music", "priority": 40 }));
    sim.run(1.0);
    start(&mut sim, json!({ "key": "volume", "title": "Volume", "kind": "transient", "seconds": 2.0, "priority": 1 }));
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "demo volume", "whatever its priority");
    assert_eq!(sim.state()["presentation"], "compact");
    // its end is a wake the island asks for, not something it polls
    let wake = sim.update().next_wake.unwrap();
    assert!((wake - 1.5).abs() < 0.02, "next wake in {wake}");
    start(&mut sim, json!({ "key": "done", "title": "Done", "kind": "transient", "form": "banner", "seconds": 1.0 }));
    sim.run(0.5);
    assert_eq!((owner(&mut sim), sim.state()["presentation"].clone()), ("demo done".into(), json!("banner")));
    let banner = glass(&mut sim, "glass");
    assert!(banner.h > 60.0 && banner.h <= 96.0 && banner.w <= 440.0, "{banner:?}");
    sim.run(0.6);
    assert_eq!(owner(&mut sim), "demo volume", "the older transient is still showing");
    sim.run(1.0);
    assert_eq!(owner(&mut sim), "demo music", "and then the pill goes back");
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass").h, 34.0);
    assert!(!sim.update().animating);
}

#[test]
fn events_are_acted_on_with_the_time_of_the_update_that_follows() {
    let mut sim = sim();
    sim.enable("demo");
    sim.run(1.0);
    // The platform hands events over when they arrive and updates after: half a minute
    // may lie between this update and the last.
    let request = crate::ipc::Request::new("demo", "start", json!({ "key": "t", "title": "T", "kind": "transient", "seconds": 2.0 }));
    sim.app().handle(SysEvent::Ipc(IpcCall { call: 0, request }));
    sim.advance(30.0);
    assert_eq!(owner(&mut sim), "demo t", "a transient counts from when it was asked for, not from the last update");
    sim.run(1.9);
    assert_eq!(owner(&mut sim), "demo t");
    sim.run(0.2);
    assert_eq!(owner(&mut sim), "probe probe");
}

// ---- where it is ----

#[test]
fn hit_test_is_true_on_pill_and_bubble_and_false_around_them() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "a", "title": "One", "priority": 40 }));
    start(&mut sim, json!({ "key": "b", "title": "Two", "priority": 60 }));
    sim.run(1.5);
    let (pill, bubble) = (glass(&mut sim, "glass"), glass(&mut sim, "bubble_glass"));
    assert_eq!((bubble.w, bubble.h, bubble.y), (34.0, 34.0, pill.y));
    assert!((bubble.x - pill.right() - 6.0).abs() < 0.01, "the bubble rests 6 px from the pill");
    let app = sim.app();
    let hit = |at: Vec2| app.hit_test(at);
    assert!(hit(pill.center()) && hit(bubble.center()));
    assert!(hit(vec2(pill.x + 3.0, pill.center().y)), "the pill's round end");
    assert!(!hit(vec2(pill.x + 2.0, pill.y + 2.0)), "outside its corner");
    assert!(!hit(vec2(pill.right() + 3.0, pill.center().y)), "the gap between the two");
    for margin in [vec2(pill.x - 10.0, pill.center().y), vec2(pill.center().x, pill.bottom() + 6.0), vec2(bubble.right() + 8.0, bubble.y)] {
        assert!(!hit(margin), "{margin:?} is in the frame's margin, where the shadow is");
    }
    // off screen nothing is hit
    sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
    assert!(!sim.app().hit_test(pill.center()));
}

#[test]
fn the_glass_picture_ends_at_the_glass_and_the_shadow_has_a_picture_of_its_own() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "a", "title": "One", "priority": 40 }));
    start(&mut sim, json!({ "key": "b", "title": "Two", "priority": 60, "progress": 0.5 }));
    sim.run(1.5);
    let frame = sim.frame().unwrap().clone();
    let near = [vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)];
    let (mut stray, mut covered) = (0, 0);
    for y in 0..frame.height as i32 {
        for x in 0..frame.width as i32 {
            let (px, py) = (frame.origin.0 + x, frame.origin.1 + y);
            let at = vec2(px as f32 + 0.5, py as f32 + 0.5);
            let on_glass = near.iter().any(|&d| sim.app().hit_test(at + d));
            let alpha = frame.alpha_at(px, py);
            stray += (alpha > 0 && !on_glass) as u32;
            covered += (alpha == 255) as u32;
        }
    }
    assert_eq!(stray, 0, "a window takes clicks wherever its picture has any alpha");
    assert!(covered > 34 * 100, "the glass itself is opaque: {covered} px");
    // the shadow: below the pill, where the glass picture is clear
    let pill = glass(&mut sim, "glass");
    let below = (pill.center().x as i32, pill.bottom() as i32 + 5);
    let shadow_alpha = frame.shadow[(((below.1 - frame.origin.1) * frame.width as i32 + below.0 - frame.origin.0) * 4 + 3) as usize];
    assert!(shadow_alpha > 20 && frame.alpha_at(below.0, below.1) == 0, "shadow alpha {shadow_alpha}");
}

#[test]
fn the_lit_edge_follows_the_pill_owners_progress_in_its_color() {
    let mut sim = demo_sim();
    // sky pixels: much more blue than red
    let sky = |sim: &Sim| sim.frame().unwrap().rgba.chunks_exact(4).filter(|p| p[2] as i32 > p[0] as i32 + 80).count();
    start(&mut sim, json!({ "key": "a", "title": "", "icon": "circle", "accent": "#F5F5F7" }));
    sim.run(1.0);
    assert_eq!(sky(&sim), 0, "no progress, no light");
    sim.ipc("demo", "update", json!({ "key": "a", "progress": 0.25, "accent": "#4CC2FF" }));
    sim.run(0.1);
    assert!(sim.update().animating, "the fraction is a spring");
    sim.run(1.5);
    let quarter = sky(&sim);
    sim.ipc("demo", "update", json!({ "key": "a", "progress": 0.75 }));
    sim.run(1.5);
    let three_quarters = sky(&sim);
    assert!(quarter > 40 && three_quarters > quarter + 100, "{quarter} then {three_quarters} lit pixels");
    assert!(!sim.update().animating);
    // small steps are taken at once: a countdown does not keep the island animating
    sim.ipc("demo", "update", json!({ "key": "a", "progress": 0.76 }));
    assert!(!sim.update().animating && sim.update().redraw);
    assert!(sky(&sim) > three_quarters, "and still show");
    // work of unknown length keeps moving (how often: see the test of the traveling segment)
    sim.ipc("demo", "update", json!({ "key": "a", "progress": null, "busy": true }));
    sim.run(1.0);
    assert!(sim.update().redraw && sky(&sim) > 20);
    sim.ipc("demo", "update", json!({ "key": "a", "busy": false, "accent": "#F5F5F7" }));
    sim.run(1.0);
    assert_eq!(sky(&sim), 0, "the light is out");
    assert!(!sim.update().animating);
}

#[test]
fn a_segment_that_travels_the_edge_moves_sixty_times_a_second_and_not_with_every_frame() {
    let mut sim = demo_sim();
    let sky = |sim: &Sim| sim.frame().unwrap().rgba.chunks_exact(4).filter(|p| p[2] as i32 > p[0] as i32 + 80).count();
    start(&mut sim, json!({ "key": "a", "title": "Building", "busy": true }));
    sim.run(1.0);
    // The platform's loop on a display of 165 Hz: a turn with every refresh for as long as
    // the island says it is animating or has just drawn, and asleep until `next_wake` otherwise.
    let (mut passed, mut pictures) = (0.0, 0);
    while passed < 1.0 {
        let update = sim.update();
        assert!(!update.animating, "a build can take hours: nothing here is motion at the display's rate");
        let step = if update.redraw { 1.0 / 165.0 } else { update.next_wake.expect("a wake for the segment's next step") };
        assert!(step > 0.004 && step < 0.017, "never a wake at once, never later than a sixtieth: {step}");
        sim.advance(step);
        passed += step;
        pictures += sim.update().redraw as u32;
    }
    assert!((58..=61).contains(&pictures), "{pictures} pictures in a second");
    // and it does travel
    let before = sim.frame().unwrap().rgba.clone();
    sim.run(0.5);
    assert!(sky(&sim) > 20 && sim.frame().unwrap().rgba != before);

    // with less motion asked for, the segment is lit and stays where it is: the island sleeps
    set(&mut sim, "appearance.reduce_motion", json!(true));
    sim.run(1.0);
    let still = sim.frame().unwrap().rgba.clone();
    assert!(sky(&sim) > 20, "lit");
    for i in 0..100 {
        sim.advance(0.01);
        let update = sim.update();
        assert!(!update.redraw && !update.animating && update.next_wake.is_some_and(|secs| secs > 30.0), "update {i}: {update:?}");
    }
    assert!(sim.frame().unwrap().rgba == still);
    // real progress after it starts at the top, without the turn a traveling segment finishes
    sim.ipc("demo", "update", json!({ "key": "a", "progress": 0.5, "busy": false }));
    sim.run(0.5);
    assert!(!sim.update().redraw && !sim.update().animating);
}

#[test]
fn one_module_in_the_pill_and_in_the_bubble_has_widgets_of_its_own_in_each() {
    logged();
    let mut sim = Sim::new().with_modules(&[pair]);
    sim.run(1.0);
    let state = sim.state();
    assert_eq!((&state["owner"]["key"], &state["bubble"]["key"], &state["bubble"]["module"]), (&json!("first"), &json!("second"), &json!("pair")));
    // the same id in both drawings is two values, each at rest where it belongs
    let drawn = logged();
    assert!(drawn.iter().any(|line| line.starts_with("Compact")) && drawn.iter().any(|line| line.starts_with("Minimal")), "{drawn:?}");
    for line in &drawn {
        assert!(line.starts_with("Compact 0.8 ") || line.starts_with("Minimal 0.2 "), "{line}");
    }
    // so the island settles: one value pulled both ways would ask for a frame forever
    for i in 0..100 {
        sim.advance(0.01);
        assert!(!sim.update().animating && !sim.update().redraw, "update {i}: {:?}", sim.update());
    }
}

#[test]
fn after_a_sleep_the_first_step_is_one_frame_of_the_display_and_no_more() {
    let mut sim = sim();
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass").w, 150.0);
    // The platform sleeps for half a minute. Then a request comes in, and the island is updated.
    let request = crate::ipc::Request::new("probe", "open", Value::Null);
    sim.app().handle(SysEvent::Ipc(IpcCall { call: 0, request }));
    sim.advance(30.0);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    // On its way from 150 to 300 wide. A step of the 50 ms that a late frame may take would
    // show a fifth of the way in the first picture; a frame at 165 Hz is half a percent.
    let first = glass(&mut sim, "glass").w;
    assert!(first > 150.0 && first < 152.0, "the first picture is {first} wide");
    // from then on a frame that comes late catches up, as before
    sim.advance(0.05);
    let second = glass(&mut sim, "glass").w;
    assert!(second > 175.0 && second < 300.0, "the second, 50 ms later, {second}");

    // the same for what widgets animate: their first step after a sleep
    let mut sim = Sim::new().with_modules(&[pair]);
    sim.run(1.0);
    logged();
    sim.app().handle(SysEvent::Presence(PresenceState::default())); // (anything that has the island draw)
    sim.advance(30.0);
    let drawn = logged();
    let steps: Vec<f32> = drawn.iter().filter_map(|line| line.rsplit(' ').next()?.parse().ok()).collect();
    assert!(!steps.is_empty() && steps.iter().all(|step| *step <= 1.0 / 165.0 + 1e-4), "{drawn:?}");
}

#[test]
fn a_display_change_while_a_view_is_open_moves_the_island_at_once() {
    let mut sim = sim();
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    let before = glass(&mut sim, "glass");
    assert_eq!((before.x, before.y, before.w, before.h), (1280.0 - 150.0, 7.0, 300.0, 200.0));

    // a stream starts: another size, 150%, no taskbar
    let monitor = RectI { x: 0, y: 0, w: 3000, h: 2000 };
    sim.send(SysEvent::Display(DisplayInfo { scale: 1.5, monitor, work: monitor, taskbar: None, refresh_hz: 60.0 }));
    assert_eq!(view(&mut sim).as_deref(), Some("probe"), "the view stays open");
    let after = glass(&mut sim, "glass");
    // logical: centered on 1000, 6 below the top edge, the same 300 x 200 panel
    assert_eq!((after.x, after.y, after.w, after.h), (850.0 * 1.5, 9.0, 450.0, 300.0));
    let frame = sim.frame().unwrap();
    assert_eq!(frame.origin, (1245, -21), "the very next frame is in the new place");
    // from 20 left of and above the glass to 20 right of and below it, times 1.5
    assert_eq!((frame.width, frame.height), (510, 360));
    assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
    assert!(sim.app().hit_test(vec2(1500.0, 150.0)) && !sim.app().hit_test(vec2(1100.0, 24.0)));
    // a display too small for the panel: it is cut to what fits
    let small = RectI { x: 0, y: 0, w: 280, h: 150 };
    sim.send(SysEvent::Display(DisplayInfo { scale: 1.0, monitor: small, work: small, taskbar: None, refresh_hz: 60.0 }));
    sim.run(1.0);
    let cut = glass(&mut sim, "glass");
    assert!(cut.w < 300.0 && cut.h < 200.0 && cut.x >= 8.0 && cut.right() <= 280.0 - 8.0 && cut.bottom() <= 150.0 - 8.0, "{cut:?}");
}

#[test]
fn bottom_edge_alignment_and_size_settings_apply_live() {
    let mut sim = idle_sim();
    sim.run(0.5);
    set(&mut sim, "placement.edge", json!("bottom"));
    sim.run(0.1);
    assert_eq!(glass(&mut sim, "glass"), Rect { x: 1232.0, y: 1440.0 - 6.0 - 34.0, w: 96.0, h: 34.0 }, "the top taskbar is not in the way down here");
    sim.click_pill();
    sim.run(1.0);
    let home = glass(&mut sim, "glass");
    assert_eq!(home.bottom(), 1434.0, "a panel grows upward from the same bottom edge");
    sim.key(Key::Escape);
    set(&mut sim, "placement.edge", json!("top"));
    set(&mut sim, "placement.align", json!("left"));
    set(&mut sim, "appearance.scale", json!(1.5));
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass"), Rect { x: 12.0, y: 3.0, w: 144.0, h: 51.0 }, "1.5 times the size, 8 from the left, 2 from the top");
    assert_eq!(sim.state()["scale"], 1.5);
}

// ---- when it shows ----

#[test]
fn it_leaves_the_screen_for_fullscreen_apps_and_the_lock_screen() {
    let mut sim = idle_sim();
    sim.run(0.5);
    let on = |sim: &mut Sim, presence: PresenceState| {
        sim.send(SysEvent::Presence(presence));
        sim.update().visible
    };
    assert!(!on(&mut sim, PresenceState { fullscreen: true, ..Default::default() }));
    assert!(sim.frame().is_none());
    assert!(on(&mut sim, PresenceState::default()));
    assert!(sim.update().redraw, "it owes the screen a picture when it comes back");
    assert!(!on(&mut sim, PresenceState { exclusive: true, ..Default::default() }));
    assert!(!on(&mut sim, PresenceState { locked: true, ..Default::default() }));
    assert!(on(&mut sim, PresenceState { presentation: true, foreground: "chrome.exe".into(), ..Default::default() }));

    // "hide during fullscreen apps" off: only the lock screen hides it
    set(&mut sim, "behavior.hide_in_fullscreen", json!(false));
    assert!(on(&mut sim, PresenceState { fullscreen: true, exclusive: true, ..Default::default() }));
    assert!(!on(&mut sim, PresenceState { fullscreen: true, locked: true, ..Default::default() }));
    assert_eq!(sim.app().needs(), [Capability::Presence], "which is why it watches presence even when no module asks for anything");
}

/// Clipboard pictures and other apps' windows are drawn through a cache of shrunken copies.
#[test]
fn the_small_copies_of_pictures_go_when_the_view_that_drew_them_does() {
    let picture = crate::image::Image::new(256, 256, vec![200; 256 * 256 * 4]).unwrap();
    let _scripted = view_script(move |view, ui, _| {
        if view == View::Home {
            ui.image(Rect::from_center(ui.rect().center(), Size { w: 20.0, h: 20.0 }), &picture, 0.0);
        }
    });
    for next in ["close", "settings"] {
        let mut island = super::Island::with_modules(Config::default(), Env::default(), &[clock::new]);
        let mut ask = |cmd: &str, now: f64| {
            let request = crate::ipc::Request::new("shell", cmd, Value::Null);
            island.handle(SysEvent::Ipc(IpcCall { call: 0, request }));
            island.update(now);
            island.render();
            island.gfx.mips.len()
        };
        ask("home", 0.0);
        assert_eq!(ask("ping", 0.5), 1, "it has faded in: the picture was drawn");
        assert_eq!(ask(next, 1.0), 0, "{next}");
    }
}

#[test]
fn an_open_view_closes_the_moment_the_island_leaves_the_screen() {
    let mut sim = idle_sim();
    sim.click_pill();
    sim.run(1.0);
    assert!(sim.update().wants_focus);
    sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
    assert_eq!(view(&mut sim), None);
    assert!(!sim.update().wants_focus && !sim.update().visible);
    sim.send(SysEvent::Presence(PresenceState::default()));
    sim.run(0.1);
    assert_eq!(sim.state()["presentation"], "compact", "it comes back as the pill");
    assert_eq!(glass(&mut sim, "glass").h, 34.0, "already in shape");
}

#[test]
fn the_hidden_idle_style_shows_the_island_only_while_there_is_something_to_show() {
    let mut config = Config::default();
    config.set_path("appearance.idle", json!("hidden")).unwrap();
    config.set_path("modules.demo.enabled", json!(true)).unwrap();
    let mut sim = Sim::new().with_modules(&[clock::new, demo::new]).with_config(config);
    sim.run(0.5);
    assert!(!sim.update().visible && sim.frame().is_none());
    assert!(!sim.app().hit_test(vec2(1280.0, 24.0)));
    start(&mut sim, json!({ "key": "t", "title": "T", "kind": "transient", "seconds": 1.0 }));
    assert!(sim.update().visible);
    sim.run(1.1);
    assert!(!sim.update().visible);
    // Home can still be asked for
    sim.ipc("shell", "home", Value::Null);
    assert!(sim.update().visible);
    sim.ipc("shell", "close", Value::Null);
    assert!(!sim.update().visible);
    // the pill style: an empty pill of the smallest width
    set(&mut sim, "appearance.idle", json!("pill"));
    sim.run(0.5);
    assert_eq!((sim.update().visible, sim.state()["presentation"].clone()), (true, json!("idle")));
    assert_eq!(glass(&mut sim, "glass").w, 96.0);
}

#[test]
fn after_everything_settles_it_asks_for_nothing() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "a", "title": "A long enough title", "progress": 0.4 }));
    start(&mut sim, json!({ "key": "b", "title": "B", "priority": 60 }));
    sim.run(3.0);
    for i in 0..200 {
        sim.advance(0.01);
        let update = sim.update();
        assert!(!update.redraw && !update.animating, "update {i} asked for {update:?}");
        assert!(update.visible && update.next_wake.is_some_and(|secs| secs > 40.0), "only the clock's minute is ahead: {update:?}");
    }
    // the same with a view open and the pointer resting on a widget
    sim.click_pill();
    sim.run(2.0);
    let at = sim.pill_center();
    sim.move_to(at.x, at.y);
    sim.run(2.0);
    for _ in 0..200 {
        sim.advance(0.01);
        assert!(!sim.update().redraw && !sim.update().animating, "{:?}", sim.update());
    }
}

/// The frame a fade ends on is the one that stays, since nothing draws again until something
/// changes: it has the content all the way in.
#[test]
fn the_frame_a_fade_ends_on_has_the_content_all_the_way_in() {
    let mut sim = idle_sim();
    sim.run(1.0);
    assert!(!sim.update().redraw, "the clock has faded in and nothing moves");
    // (the brightest of the colors: the glass is opaque wherever there is glass)
    let brightest = |rgba: &[u8]| rgba.chunks_exact(4).flat_map(|pixel| &pixel[..3]).copied().max();
    let stays = brightest(&sim.frame().unwrap().rgba);
    assert_eq!(stays, brightest(sim.app().render().rgba), "drawn again, the same picture is brighter");
}

#[test]
fn the_clock_wakes_the_island_on_the_minute() {
    let mut sim = idle_sim();
    assert_eq!(sim.update().next_wake, Some(60.0), "the simulator starts at 9:41:00");
    sim.run(12.5);
    let wake = sim.update().next_wake.unwrap();
    assert!((wake - 47.5).abs() < 1e-6 && wake <= 60.0, "{wake}");
    sim.advance(wake + 1e-9);
    assert!(sim.update().redraw, "9:42");
    assert!((sim.now() - 60.0).abs() < 1e-6);
    let next = sim.update().next_wake.unwrap();
    assert!((next - 60.0).abs() < 1e-6, "and the minute after: {next}");
    // with seconds shown it is the second
    set(&mut sim, "modules.clock.seconds", json!(true));
    sim.advance(0.3);
    let wake = sim.update().next_wake.unwrap();
    assert!((wake - 0.7).abs() < 1e-6, "{wake}");
}

// ---- views and focus ----

#[test]
fn a_click_opens_and_asks_for_the_keyboard_and_escape_closes() {
    let mut sim = idle_sim();
    sim.run(0.5);
    assert!(!sim.update().wants_focus);
    let at = sim.pill_center();
    sim.press(at.x, at.y);
    assert_eq!(view(&mut sim), None, "not on the press");
    sim.release(at.x, at.y);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "the clock has no view of its own: Home");
    assert!(sim.update().wants_focus);
    sim.run(1.0);
    assert_eq!(sim.state()["focus"], "held");
    assert_eq!(sim.state()["presentation"], "expanded");
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim), None);
    assert!(!sim.update().wants_focus);
    sim.leave();
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass"), Rect { x: 1232.0, y: 7.0, w: 96.0, h: 34.0 });
    // a press that leaves the pill before the release opens nothing
    sim.press(at.x, at.y);
    sim.move_to(at.x, at.y + 80.0);
    sim.release(at.x, at.y + 80.0);
    assert_eq!(view(&mut sim), None);
}

#[test]
fn a_click_opens_the_expanded_view_of_what_the_pill_shows_and_a_right_click_home() {
    let mut sim = sim();
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "probe probe");
    sim.click_pill();
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert_eq!(owner(&mut sim), "probe probe");
    assert_eq!(sim.state()["presentation"], "expanded");
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass"), Rect { x: 1280.0 - 150.0, y: 7.0, w: 300.0, h: 200.0 }, "the size the module asked for");
    sim.key(Key::Escape);
    sim.run(1.0);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert!(sim.update().wants_focus);
    sim.key(Key::Escape);

    // the module may deal with the click itself; then nothing opens
    logged();
    sim.ipc("probe", "take-clicks", Value::Null);
    sim.run(1.0);
    sim.click_pill();
    assert_eq!(view(&mut sim), None);
    assert_eq!(logged(), ["click probe"]);
}

#[test]
fn focus_lost_closes_a_view_that_had_it() {
    let mut sim = idle_sim();
    sim.click_pill();
    sim.run(0.5);
    sim.leave();
    sim.run(20.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "a view with the keyboard stays, wherever the pointer is");
    sim.send(SysEvent::Focus(false));
    assert_eq!(view(&mut sim), None, "the user clicked elsewhere");
}

#[test]
fn a_view_opened_over_the_pipe_does_not_want_the_keyboard_and_closes_by_itself() {
    let mut sim = idle_sim();
    sim.run(0.5);
    assert!(sim.ipc("shell", "home", Value::Null).ok);
    assert!(!sim.update().wants_focus);
    assert_eq!(sim.state()["focus"], "none");
    // the pointer never comes: 8 s
    sim.run(7.8);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.run(0.3);
    assert_eq!(view(&mut sim), None);

    // the pointer comes, stays as long as it likes, and leaves: 0.4 s
    sim.ipc("shell", "toggle", Value::Null);
    sim.run(0.5);
    let inside = sim.pill_center();
    sim.move_to(inside.x, inside.y);
    sim.run(20.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.send(SysEvent::Focus(false)); // focus it never had: nothing to lose
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.move_to(inside.x, inside.y + 400.0); // off the glass, still on the screen
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.move_to(inside.x, inside.y); // back in time: the count starts over
    sim.run(0.3);
    sim.leave();
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert!(sim.update().next_wake.is_some_and(|secs| secs < 0.11), "it wakes itself for this: {:?}", sim.update());
    sim.run(0.15);
    assert_eq!(view(&mut sim), None);
}

#[test]
fn a_view_that_takes_anothers_place_unseen_gets_its_own_eight_seconds() {
    let mut sim = idle_sim();
    sim.run(0.5);
    sim.ipc("shell", "home", Value::Null);
    sim.run(7.0);
    sim.ipc("shell", "settings", Value::Null);
    sim.run(7.8);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    sim.run(0.3);
    assert_eq!(view(&mut sim), None);
}

/// A click on the tray icon takes the keyboard from the island, which closes the view, and
/// then sends `toggle`: that must not open it again.
#[test]
fn a_toggle_right_after_the_keyboard_was_lost_does_not_open_the_view_again() {
    let mut sim = idle_sim();
    sim.click_pill();
    sim.run(0.5);
    sim.leave();
    sim.send(SysEvent::Focus(false));
    assert_eq!(view(&mut sim), None);
    sim.run(0.2);
    assert!(sim.ipc("shell", "toggle", Value::Null).ok);
    assert_eq!(view(&mut sim), None, "the click that closed it is this one");
    sim.run(0.2);
    sim.ipc("shell", "toggle", Value::Null);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "0.4 s later it is another");
    // closed any other way, a toggle opens at once
    sim.ipc("shell", "close", Value::Null);
    sim.ipc("shell", "toggle", Value::Null);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
}

#[test]
fn a_view_that_is_refused_the_keyboard_closes_like_one_that_never_asked() {
    // Windows refuses the foreground to a process that did not get the last input.
    let mut sim = idle_sim();
    sim.grant_focus = false;
    sim.run(0.5);
    sim.send(SysEvent::Hotkey("toggle".into()));
    assert!(sim.update().wants_focus, "a hotkey asks");
    sim.run(1.0);
    assert_eq!(sim.state()["focus"], "wanted");
    assert!(sim.update().wants_focus, "and keeps asking, so that a click on the glass can still get it");
    sim.run(6.8);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.run(0.3);
    assert_eq!(view(&mut sim), None, "8 s without the pointer");

    // opened by a click, the pointer is on it: it stays until the pointer has left for 0.4 s
    sim.click_pill();
    sim.run(3.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.leave();
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.run(0.2);
    assert_eq!(view(&mut sim), None);

    // the keyboard may come late: what counts is whether it has come when the view would close
    sim.click_pill();
    sim.leave();
    sim.run(0.2);
    sim.send(SysEvent::Focus(true));
    sim.run(5.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "it got the keyboard after all");
    assert_eq!(sim.state()["focus"], "held");
}

#[test]
fn what_a_view_was_drawn_into_is_given_back_when_it_closes() {
    let mut display = crate::sim::reference();
    display.scale = 2.0;
    let mut sim = Sim::new().with_display(display);
    sim.run(1.0);
    let pill = sim.app().pixels_held();
    for view in ["home", "settings", "home"] {
        assert!(sim.ipc("shell", view, Value::Null).ok);
        sim.run(1.0);
        assert!(sim.app().pixels_held() > 8 << 20, "{view} is large at this scale");
        assert!(sim.ipc("shell", "close", Value::Null).ok);
        sim.run(1.0);
        let held = sim.app().pixels_held();
        assert!(held <= 4 * pill, "{held} bytes after {view}, {pill} before");
    }
    // A hidden island draws no frame after it, and keeps nothing at all.
    assert!(sim.ipc("shell", "home", Value::Null).ok);
    sim.run(1.0);
    sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
    sim.run(0.5);
    assert!(!sim.update().visible);
    assert_eq!(sim.app().pixels_held(), 0);
}

#[test]
fn a_right_click_is_home_also_on_what_resting_on_the_pill_has_just_opened() {
    let mut sim = sim();
    set(&mut sim, "behavior.expand_on_hover", json!(true));
    sim.run(0.5);
    let at = sim.pill_center();
    // the pointer arrives, and the press comes a moment after the pill has opened by itself
    sim.move_to(at.x, at.y);
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    sim.right_click(at.x, at.y);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert!(sim.update().wants_focus, "by the user's own hand, as on the pill");
    // on Home itself it changes nothing, and a press that ends off the island is no click
    sim.right_click(at.x, at.y);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.key(Key::Escape);
    sim.leave();
    sim.run(0.5);
    sim.click_pill();
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    sim.move_to(at.x, at.y);
    sim.send(SysEvent::Pointer(PointerEvent { kind: PointerKind::Down(Button::Right), pos: at, mods: Modifiers::default() }));
    sim.send(SysEvent::Pointer(PointerEvent { kind: PointerKind::Up(Button::Right), pos: vec2(at.x, at.y + 900.0), mods: Modifiers::default() }));
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
}

const MOVE_KEYS: Modifiers = Modifiers { ctrl: true, alt: true, shift: false, win: false };

/// The same place, give or take the pixel that a swollen pill's edges round to.
fn near(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1.5
}

#[test]
fn with_ctrl_and_alt_down_a_drag_moves_the_island_and_where_it_is_let_go_is_saved() {
    let dir = temp_dir("drag");
    let path = dir.join("config.json");
    let on_disk = || std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Config>(&text).ok());
    let mut sim = idle_sim().with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    set(&mut sim, "behavior.expand_on_hover", json!(true));
    sim.run(0.5);
    let home = sim.pill_center();
    let far = vec2(home.x + 300.0, home.y + 200.0);

    // without the keys, a press that wanders off is a press that wandered off
    sim.press(home.x, home.y);
    sim.move_to(far.x, far.y);
    sim.release(far.x, far.y);
    sim.run(0.5);
    assert!(near(sim.pill_center(), home) && view(&mut sim).is_none(), "{:?}", sim.pill_center());

    // with them, resting on the pill opens nothing: a press is about to move it
    sim.held = MOVE_KEYS;
    sim.move_to(home.x, home.y);
    sim.run(1.0);
    assert_eq!(view(&mut sim), None);
    sim.press(home.x, home.y);
    sim.move_to(home.x + 100.0, home.y + 50.0);
    sim.move_to(far.x, far.y);
    sim.run(0.5);
    assert!(near(sim.pill_center(), far), "the pill is under the pointer, where it was taken: {:?}", sim.pill_center());
    assert_eq!(on_disk().unwrap().placement.offset_x, 0.0, "nothing is written on the way");
    sim.release(far.x, far.y);
    let saved = on_disk().unwrap().placement;
    assert_eq!((saved.offset_x, saved.offset_y), (300.0, 200.0), "letting go writes the place");

    // letting go is not a click, and staying there afterwards is not resting there
    sim.held = Modifiers::default();
    sim.move_to(far.x + 1.0, far.y);
    sim.run(1.0);
    assert!(near(sim.pill_center(), far) && view(&mut sim).is_none(), "{:?}", sim.pill_center());
    sim.leave();
    sim.run(0.2);
    sim.move_to(far.x, far.y);
    sim.run(0.5);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "off the pill and back, it opens as ever");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_drag_of_the_island_ends_when_a_key_is_let_go_or_the_mouse_is_taken_away() {
    let mut sim = idle_sim();
    sim.run(0.5);
    let home = sim.pill_center();
    sim.held = MOVE_KEYS;
    sim.press(home.x, home.y);
    sim.move_to(home.x + 100.0, home.y);
    // a key let go: the next the pointer says ends it, and moves nothing
    sim.held = Modifiers::default();
    sim.move_to(home.x + 500.0, home.y + 300.0);
    sim.move_to(home.x + 600.0, home.y + 300.0);
    sim.run(0.3);
    assert!(near(sim.pill_center(), vec2(home.x + 100.0, home.y)), "{:?}", sim.pill_center());
    // and the release that follows, back on the pill, is no click
    sim.release(home.x + 100.0, home.y);
    sim.run(0.5);
    assert_eq!(view(&mut sim), None);

    // the mouse taken by something else comes from the window as a release and a leave
    sim.held = MOVE_KEYS;
    sim.press(home.x + 100.0, home.y);
    sim.move_to(home.x + 200.0, home.y);
    sim.release(home.x + 200.0, home.y);
    sim.leave();
    sim.move_to(home.x + 900.0, home.y);
    sim.run(0.3);
    assert!(near(sim.pill_center(), vec2(home.x + 200.0, home.y)), "{:?}", sim.pill_center());
}

#[test]
fn with_open_on_hover_resting_on_the_pill_opens_and_leaving_closes() {
    let mut sim = idle_sim();
    set(&mut sim, "behavior.expand_on_hover", json!(true));
    sim.run(0.5);
    let at = sim.pill_center();
    sim.move_to(at.x, at.y);
    sim.run(0.2);
    assert_eq!(view(&mut sim), None);
    assert!(sim.update().next_wake.is_some_and(|secs| secs < 0.06), "it wakes itself to open: {:?}", sim.update());
    sim.run(0.1);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert!(!sim.update().wants_focus, "hover takes no keyboard");
    sim.run(3.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "open for as long as the pointer is on it");
    sim.leave();
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    sim.run(0.2);
    assert_eq!(view(&mut sim), None);
    // passing over the pill is not resting on it
    sim.move_to(at.x, at.y);
    sim.run(0.1);
    sim.leave();
    sim.run(1.0);
    assert_eq!(view(&mut sim), None);
    // and without the setting, resting does nothing
    set(&mut sim, "behavior.expand_on_hover", json!(false));
    sim.move_to(at.x, at.y);
    sim.run(2.0);
    assert_eq!(view(&mut sim), None);
}

#[test]
fn open_on_hover_does_not_undo_a_close() {
    let mut sim = idle_sim();
    set(&mut sim, "behavior.expand_on_hover", json!(true));
    sim.run(0.5);
    let at = sim.pill_center();
    // each way of closing a view, with the pointer where it was: on the glass
    let closes: [(&str, Act); 3] = [
        ("Escape", |sim| sim.key(Key::Escape)),
        ("a request to close", |sim| drop(sim.ipc("shell", "close", Value::Null))),
        ("the hotkey", |sim| sim.send(SysEvent::Hotkey("toggle".into()))),
    ];
    for (way, close) in closes {
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(view(&mut sim).as_deref(), Some("home"));
        close(&mut sim);
        assert_eq!(view(&mut sim), None, "{way} closes");
        for _ in 0..90 {
            sim.advance(1.0 / 60.0);
            assert_eq!(view(&mut sim), None, "{way}: and the pointer still resting there opens nothing again");
        }
        assert!(sim.update().next_wake.is_some_and(|secs| secs > 30.0), "{way}: nor is it waiting to: {:?}", sim.update());
        // off the glass and back: resting opens again
        sim.move_to(at.x, at.y + 200.0);
        sim.run(0.5);
        sim.move_to(at.x, at.y);
        sim.run(0.2);
        assert_eq!(view(&mut sim), None, "{way}");
        sim.run(0.1);
        assert_eq!(view(&mut sim).as_deref(), Some("home"), "{way}: 0.25 s after the pointer came back");
        sim.leave();
        sim.run(0.5);
        assert_eq!(view(&mut sim), None, "{way}: and leaving closes, as it did");
    }
}

#[test]
fn a_press_on_a_view_that_came_without_the_keyboard_asks_for_it() {
    let mut sim = sim();
    sim.run(0.5);
    // every way a view opens without the keyboard: the tray and the pipe, a module's own doing, resting on the pill
    let opens: [(&str, Act); 3] = [
        ("over the pipe", |sim| drop(sim.ipc("shell", "toggle", Value::Null))),
        ("by its module", |sim| drop(sim.ipc("probe", "open", Value::Null))),
        ("by hover", |sim| {
            set(sim, "behavior.expand_on_hover", json!(true));
            let at = sim.pill_center();
            sim.move_to(at.x, at.y);
            sim.run(0.3);
        }),
    ];
    for (way, open) in opens {
        open(&mut sim);
        sim.run(1.0);
        assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("probe"), json!("none")), "{way}");
        assert!(!sim.update().wants_focus, "{way}");
        logged();
        let panel = glass(&mut sim, "glass");
        sim.move_to(panel.center().x, panel.center().y);
        assert!(!sim.update().wants_focus, "{way}: the pointer on it is not a press");
        sim.press(panel.center().x, panel.center().y);
        assert!(sim.update().wants_focus, "{way}: the press is the user's hand");
        sim.release(panel.center().x, panel.center().y);
        sim.run(0.1);
        assert_eq!(sim.state()["focus"], "held", "{way}");
        // it has the keys now, and it stays wherever the pointer goes, as a view opened by a click does
        sim.key(Key::Char('b'));
        sim.run(0.1);
        assert_eq!(logged(), ["key Char('b')"], "{way}");
        sim.leave();
        sim.run(10.0);
        assert_eq!(view(&mut sim).as_deref(), Some("probe"), "{way}");
        sim.send(SysEvent::Focus(false));
        assert_eq!(view(&mut sim), None, "{way}: until the user clicks elsewhere");
        sim.run(0.5);
    }

    // Windows may refuse: then the view goes on as one without the keyboard
    sim.grant_focus = false;
    set(&mut sim, "behavior.expand_on_hover", json!(false));
    assert!(sim.ipc("probe", "open", Value::Null).ok);
    sim.run(1.0);
    let panel = glass(&mut sim, "glass");
    sim.click(panel.center().x, panel.center().y);
    sim.run(3.0);
    assert_eq!(sim.state()["focus"], "wanted");
    assert!(sim.update().wants_focus, "it keeps asking, so that the next press can get it");
    assert_eq!(view(&mut sim).as_deref(), Some("probe"), "open for as long as the pointer is on it");
    sim.leave();
    sim.run(0.3);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    sim.run(0.2);
    assert_eq!(view(&mut sim), None, "and closed 0.4 s after the pointer has left");
}

#[test]
fn a_view_that_opens_as_another_closes_starts_with_the_keyboard_the_window_has() {
    let key = |key: Key| SysEvent::Key(KeyEvent { key, down: true, repeat: false, mods: Modifiers::default() });
    let mut sim = sim();
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.5);
    assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("probe"), json!("held")));
    // In one turn of the loop: Escape closes the view and a hotkey opens Home. The window
    // had the keyboard and keeps it, and it reports changes only: nothing tells Home.
    sim.app().handle(key(Key::Escape));
    sim.app().handle(SysEvent::Hotkey("home".into()));
    sim.advance(0.0);
    assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("home"), json!("held")));
    sim.leave();
    sim.run(10.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "it has the keyboard, so it stays");
    sim.send(SysEvent::Focus(false));
    assert_eq!(view(&mut sim), None, "and it goes when the keyboard goes");

    // The other way round: the view that opens did not ask. The window gives the keyboard
    // back, and the view that never wanted it does not go with it.
    sim.click_pill();
    sim.run(0.5);
    assert_eq!(sim.state()["focus"], "held");
    sim.app().handle(key(Key::Escape));
    sim.app().handle(SysEvent::Ipc(IpcCall { call: 0, request: crate::ipc::Request::new("shell", "home", Value::Null) }));
    sim.advance(0.0);
    assert!(!sim.update().wants_focus);
    sim.run(1.0);
    assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("home"), json!("none")));
}

#[test]
fn a_view_that_reads_key_combinations_gets_them_and_escape_and_the_hotkeys_wait() {
    let mut config = Config::default();
    config.hotkeys.extend([("toggle".to_string(), "Ctrl+Alt+Space".to_string()), ("home".to_string(), "Ctrl+Alt+H".to_string())]);
    let bound = || Command::SetHotkeys(["home", "toggle"].map(|id| HotkeySpec { id: id.into(), combo: config.hotkeys[id].clone() }).into());
    let mut sim = idle_sim().with_config(config.clone());
    assert_eq!(sim.commands(), [bound()]);

    // Home, as a view that reads a combination while `reading` is set, the way a row that binds a shortcut does
    let reading = Rc::new(Cell::new(false));
    let waiting = reading.clone();
    let _scripted = view_script(move |view, ui, host| {
        for key in &ui.input().keys {
            log(format!("key {:?}", key.key));
            waiting.set(false); // (any key ends the reading, Escape too)
        }
        host.capture_keys(view == View::Home && waiting.get());
    });
    let at = sim.pill_center();
    let read = |sim: &mut Sim| {
        reading.set(true);
        sim.move_to(at.x + 1.0, at.y); // (anything that has the view drawn)
        sim.move_to(at.x, at.y);
    };
    sim.right_click(at.x, at.y);
    sim.run(0.5);
    assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("home"), json!("held")));
    assert!(sim.commands().is_empty(), "a view that does not read keys leaves the hotkeys alone");

    logged();
    read(&mut sim);
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![])], "none registered: a bound combination would run its action and never reach the view");
    sim.run(1.0);
    assert!(sim.commands().is_empty(), "said once");
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim).as_deref(), Some("home"), "Escape goes to the view that reads");
    sim.run(0.1);
    assert_eq!(logged(), ["key Escape"]);
    assert_eq!(sim.commands(), [bound()], "the reading is over: the hotkeys are back");
    // The key that ended the reading may still be down, and a key that is held repeats.
    let held = SysEvent::Key(KeyEvent { key: Key::Escape, down: true, repeat: true, mods: Modifiers::default() });
    for _ in 0..3 {
        sim.send(held.clone());
        assert_eq!(view(&mut sim).as_deref(), Some("home"), "what a held Escape repeats closes nothing");
    }
    sim.run(0.1);
    assert!(logged().is_empty(), "nor is it a key for the view");
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim), None, "a new press closes again");
    sim.run(1.0);

    // whatever the view said last, the hotkeys are back when it closes ...
    let closes: [(&str, Act); 3] = [
        ("a request to close", |sim| drop(sim.ipc("shell", "close", Value::Null))),
        ("the keyboard going elsewhere", |sim| sim.send(SysEvent::Focus(false))),
        ("the lock screen", |sim| sim.send(SysEvent::Presence(PresenceState { locked: true, ..Default::default() }))),
    ];
    for (way, close) in closes {
        sim.right_click(at.x, at.y);
        sim.run(0.5);
        read(&mut sim);
        assert_eq!(sim.commands(), [Command::SetHotkeys(vec![])], "{way}");
        close(&mut sim);
        assert_eq!((view(&mut sim), sim.commands()), (None, vec![bound()]), "{way}");
        sim.send(SysEvent::Presence(PresenceState::default()));
        sim.run(1.0);
        assert!(sim.commands().is_empty(), "{way}");
    }
    // ... and when another view takes its place
    sim.right_click(at.x, at.y);
    sim.run(0.5);
    read(&mut sim);
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![])]);
    assert!(sim.ipc("shell", "settings", Value::Null).ok);
    assert_eq!((view(&mut sim).as_deref(), sim.commands()), (Some("settings"), vec![bound()]));
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim), None, "where Escape closes, as in any view that does not read");

    // a shortcut bound while reading is registered when the reading ends, in one message
    sim.right_click(at.x, at.y);
    sim.run(0.5);
    read(&mut sim);
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![])]);
    set(&mut sim, "hotkeys.home", json!("Ctrl+Alt+J"));
    assert!(sim.commands().is_empty(), "nothing is registered while the view reads");
    sim.key(Key::Enter);
    sim.run(0.1);
    config.hotkeys.insert("home".into(), "Ctrl+Alt+J".into());
    assert_eq!(sim.commands(), [Command::SetHotkeys(["home", "toggle"].map(|id| HotkeySpec { id: id.into(), combo: config.hotkeys[id].clone() }).into())]);
}

#[test]
fn a_view_stops_reading_keys_in_the_frame_in_which_another_view_takes_its_place() {
    let mut config = Config::default();
    config.hotkeys.insert("toggle".into(), "Ctrl+Alt+Space".into());
    let bound = [Command::SetHotkeys(vec![HotkeySpec { id: "toggle".into(), combo: "Ctrl+Alt+Space".into() }])];
    let mut sim = sim().with_config(config);
    sim.run(0.5);
    sim.commands();

    // Home says in every frame that it reads key combinations. In one such frame a tile on
    // it opens its module's view, or Home itself moves on to Settings.
    let goes = Rc::new(Cell::new(false));
    let going = goes.clone();
    let _scripted = view_script(move |view, ui, host| {
        host.capture_keys(view == View::Home);
        if TILE_OPENS.get() {
            // (whatever Home shows of the modules: the probe's tile is drawn, in this frame)
            let probe = host.modules().position(|module| module.meta.id == "probe").unwrap();
            host.draw_tile(probe, Rect::from_center(ui.rect().center(), TileSpan::One.size()), ui);
        }
        if going.take() {
            host.go(View::Settings);
        }
    });
    let at = sim.pill_center();
    for (way, next) in [("a tile opens its module's view", "probe"), ("the view moves on to another", "settings")] {
        sim.right_click(at.x, at.y);
        sim.run(0.5);
        assert_eq!((view(&mut sim).as_deref(), sim.commands()), (Some("home"), vec![Command::SetHotkeys(vec![])]), "{way}: Home reads");
        if next == "probe" {
            TILE_OPENS.set(true);
        } else {
            goes.set(true);
        }
        sim.move_to(at.x + 1.0, at.y); // (anything that has the view drawn)
        assert_eq!(view(&mut sim).as_deref(), Some(next), "{way}");
        sim.run(0.5);
        assert_eq!(sim.commands(), bound, "{way}: the view that read is gone, so the hotkeys are back, and stay");
        sim.key(Key::Escape);
        assert_eq!(view(&mut sim), None, "{way}: and Escape closes the view that took its place");
        sim.leave();
        sim.run(1.0);
    }
}

#[test]
fn the_toggle_hotkey_opens_with_the_keyboard_and_closes_again() {
    let mut sim = sim();
    sim.run(0.5);
    sim.send(SysEvent::Hotkey("toggle".into()));
    assert_eq!(view(&mut sim).as_deref(), Some("probe"), "what a click would open, without asking the module");
    assert!(sim.update().wants_focus);
    sim.send(SysEvent::Hotkey("toggle".into()));
    assert_eq!(view(&mut sim), None);
    sim.send(SysEvent::Hotkey("home".into()));
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert!(!logged().iter().any(|line| line.contains("hotkey") || line.contains("click")), "the island's own hotkeys are not the modules' business");
}

// ---- widgets in a view ----

#[test]
fn widgets_in_an_open_view_take_the_input_and_the_pill_does_not() {
    let mut sim = sim();
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    logged();
    let panel = glass(&mut sim, "glass");
    let (poke, close) = (vec2(panel.center().x, panel.y + 40.0), vec2(panel.center().x, panel.bottom() - 40.0));
    sim.click(poke.x, poke.y);
    sim.run(0.1);
    assert_eq!(logged(), ["poked in view probe"]);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"), "a click in the view is not a click on the pill");
    // a wheel in the view does not switch activities
    sim.wheel(poke.x, poke.y, -1.0);
    assert_eq!(owner(&mut sim), "probe probe");
    // a widget can close the view
    sim.click(close.x, close.y);
    sim.run(0.1);
    assert_eq!(view(&mut sim), None);
    assert!(!sim.update().wants_focus);
}

#[test]
fn a_drag_out_of_a_widget_starts_once_and_its_end_ends_the_press() {
    let mut sim = sim();
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    let panel = glass(&mut sim, "glass");
    let file = vec2(panel.center().x, panel.y + 80.0);
    sim.commands();
    logged();
    sim.press(file.x, file.y);
    sim.move_to(file.x + 3.0, file.y);
    assert!(sim.commands().is_empty(), "3 px is not a drag yet");
    sim.move_to(file.x + 9.0, file.y + 2.0);
    sim.move_to(file.x + 60.0, file.y + 90.0);
    assert_eq!(sim.commands(), [Command::StartDrag(vec![r"C:\a.txt".into()])], "once per gesture");
    // Windows sends a leave and no button-up; the drag's end is the end of the press
    sim.leave();
    sim.send(SysEvent::DragFinished(true));
    sim.run(0.1);
    sim.move_to(file.x, file.y);
    sim.run(0.1);
    assert_eq!(logged(), ["probe event drag finished true"], "no click came of it, and the module heard how it ended");
    // the next press is a new one
    sim.click(file.x, file.y);
    sim.run(0.1);
    assert_eq!(logged(), ["file clicked"]);

    // the same for a press on the collapsed pill
    sim.key(Key::Escape);
    sim.run(1.0);
    let at = sim.pill_center();
    sim.press(at.x, at.y);
    sim.send(SysEvent::DragFinished(false));
    sim.release(at.x, at.y);
    assert_eq!(view(&mut sim), None, "the press was over before the release");
}

#[test]
fn files_dragged_over_the_island_count_as_the_pointer_and_reach_the_modules() {
    let mut sim = sim();
    sim.run(1.0);
    logged();
    let at = sim.pill_center();
    let rest = glass(&mut sim, "glass").w;
    let drag = |kind| SysEvent::Drag(DragEvent { kind, pos: at, paths: vec![r"C:\a.txt".into()] });
    sim.send(drag(DragKind::Enter));
    sim.send(drag(DragKind::Over));
    sim.run(1.0);
    assert!(glass(&mut sim, "glass").w > rest * 1.02, "the pill swells as under the pointer");
    sim.send(drag(DragKind::Drop));
    sim.run(1.0);
    assert_eq!(glass(&mut sim, "glass").w, rest);
    assert_eq!(logged(), ["probe event drag Enter", "probe event drag Over", "probe event drag Drop"]);
}

// ---- modules ----

#[test]
fn modules_get_their_lifecycle_and_every_event_but_the_islands_own() {
    let mut sim = sim();
    assert_eq!(logged(), ["probe start", "probe event display"], "started with the first update, before its first event");
    sim.send(SysEvent::Volume(VolumeState { level: 0.5, ..Default::default() }));
    sim.send(SysEvent::Hotkey("probe.poke".into()));
    sim.send(SysEvent::Presence(PresenceState::default()));
    sim.move_to(5.0, 5.0);
    // (sent as it is: no view holds the keyboard, and `sim.key` would send nothing)
    sim.send(SysEvent::Key(KeyEvent { key: Key::Enter, down: true, repeat: false, mods: Modifiers::default() }));
    sim.send(SysEvent::Focus(false));
    sim.send(SysEvent::HotkeysRefused(vec!["probe.poke".into()]));
    assert!(sim.ipc("shell", "ping", Value::Null).ok);
    assert_eq!(logged(), ["probe event volume 0.5", "probe event hotkey probe.poke", "probe event Presence"]);

    // a wake it asked for is its tick, once, on time
    assert!(sim.ipc("probe", "wake", json!({ "secs": 2.0 })).ok);
    assert!((sim.update().next_wake.unwrap() - 2.0).abs() < 1e-9);
    sim.run(1.9);
    assert!(logged().is_empty());
    sim.advance(0.1 + 1e-9);
    assert_eq!(logged(), [format!("probe tick at {:.2}", sim.now())]);
    assert!(sim.update().redraw, "a tick may have changed what it shows");
    sim.run(5.0);
    assert!(logged().is_empty(), "a wake is used up by its tick");
    // settings changed: a tick, so it can look at its options again
    set(&mut sim, "appearance.reduce_motion", json!(true));
    assert_eq!(logged().len(), 1);
}

thread_local! {
    static WALL_SECS: Cell<f64> = const { Cell::new(0.0) };
}

/// The time zone changes, or Windows corrects its clock after a sleep: a module worked out
/// its next wake from the old time.
#[test]
fn when_the_pcs_clock_is_set_the_modules_are_ticked() {
    fn wall() -> crate::app::WallClock {
        crate::app::WallClock { unix_secs: WALL_SECS.get(), utc_offset_secs: 0 }
    }
    WALL_SECS.set(30.0);
    let mut app = crate::app::App::with_modules(Config::default(), Env { wall, ..Env::default() }, &[clock::new]);
    let mut at = |now: f64, wall: f64| {
        WALL_SECS.set(wall);
        let update = app.update(now);
        app.render();
        (update.redraw, update.next_wake.unwrap())
    };
    at(0.0, 30.0);
    at(1.0, 31.0);
    let (redraw, wake) = at(10.0, 40.5);
    assert!(!redraw && (wake - 20.0).abs() < 1e-6, "half a second off is the two clocks' own drift: {wake}");
    let (redraw, wake) = at(11.0, 3600.0 + 55.0);
    assert!(redraw && (wake - 5.0).abs() < 1e-6, "an hour later, at 55 s past the minute: {wake}");
}

#[test]
fn a_wake_that_is_not_a_time_is_ignored() {
    let mut sim = sim();
    sim.run(1.0);
    logged();
    for at in ["NaN", "inf", "-inf"] {
        assert!(sim.ipc("probe", "wake-at", json!({ "at": at })).ok);
        sim.advance(0.01); // (the picture after a request)
        for i in 0..20 {
            sim.advance(0.01);
            let update = sim.update();
            // (not a number: it would never be due, and the island would be woken at once, every time)
            assert!(update.next_wake.is_some_and(|secs| secs > 30.0), "{at}, update {i}: only the clock's minute is ahead: {update:?}");
            assert!(!update.redraw, "{at}, update {i}");
        }
    }
    assert!(logged().is_empty(), "and none of them is a tick");
    // a real one after them is still heard
    assert!(sim.ipc("probe", "wake", json!({ "secs": 1.0 })).ok);
    assert!((sim.update().next_wake.unwrap() - 1.0).abs() < 1e-9);
    sim.run(1.1);
    assert_eq!(logged().len(), 1);
}

/// Has the island catch the panics of modules, as the app does, until it is dropped. (In
/// every other test a module's panic fails the test.)
struct Catching;

impl Drop for Catching {
    fn drop(&mut self) {
        super::host::CATCHING.set(false);
    }
}

#[test]
#[should_panic(expected = "the rogue module panics in draw")]
fn in_a_test_a_modules_panic_fails_the_test() {
    let mut sim = Sim::new().with_modules(&[clock::new, rogue]);
    sim.run(0.5);
    ROGUE_PANICS_IN.set("draw");
    sim.send(SysEvent::Presence(PresenceState::default()));
}

#[test]
fn a_module_that_panics_is_switched_off_and_the_island_goes_on() {
    super::host::CATCHING.set(true);
    let _catching = Catching;
    // (a view may draw a module's tile more than once in a frame: this one draws the rogue's a second time)
    let _scripted = view_script(|_, ui, host| {
        let rogue = host.modules().find(|module| module.meta.id == "rogue" && module.tile.is_some());
        if let Some(rogue) = rogue {
            host.draw_tile(rogue.index, Rect::from_center(ui.rect().center(), TileSpan::One.size()), ui);
        }
    });
    // each way into a module, and what makes the island go that way
    let ways: [(&str, Act); 12] = [
        ("start", |sim| {
            let answer = sim.ipc("shell", "module.enable", json!({ "id": "rogue", "enabled": true }));
            assert_eq!(answer.error.as_deref(), Some("the rogue module failed and is off until Isle starts again"));
        }),
        ("stop", |sim| drop(sim.ipc("shell", "module.enable", json!({ "id": "rogue", "enabled": false })))),
        ("tick", |sim| sim.run(0.2)),
        ("event", |sim| sim.send(SysEvent::Volume(VolumeState::default()))),
        ("click", |sim| sim.click_pill()),
        ("ipc", |sim| {
            let answer = sim.ipc("rogue", "anything", Value::Null);
            assert_eq!(answer.error.as_deref(), Some("the rogue module failed and is off until Isle starts again"), "the request is answered");
        }),
        ("activities", |sim| sim.advance(0.0)),
        ("measure", |sim| sim.advance(0.0)),
        ("needs", |sim| sim.advance(0.0)),
        ("draw", |sim| sim.send(SysEvent::Presence(PresenceState::default()))),
        ("draw in its view", |sim| sim.send(SysEvent::Presence(PresenceState::default()))),
        ("draw_tile", |sim| sim.send(SysEvent::Presence(PresenceState::default()))),
    ];
    for (way, go) in ways {
        let mut config = Config::default();
        config.hotkeys.insert("rogue.go".into(), "Ctrl+Alt+R".into());
        config.modules.entry("rogue".into()).or_default().enabled = (way == "start").then_some(false);
        let mut sim = Sim::new().with_modules(&[clock::new, probe, rogue]).with_config(config);
        sim.run(0.5);
        if way != "start" {
            assert_eq!(owner(&mut sim), "rogue rogue", "{way}");
            assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume, Capability::Network], "{way}");
            assert!(sim.ipc("rogue", "wake", Value::Null).ok);
        }
        match way {
            "draw in its view" => {
                sim.click_pill();
                sim.run(0.5);
                assert_eq!(view(&mut sim).as_deref(), Some("rogue"));
            }
            "draw_tile" => {
                sim.ipc("shell", "home", Value::Null);
                sim.run(0.5);
            }
            _ => {}
        }
        sim.commands();
        logged();
        let warnings = crate::sim::complaints::count();

        ROGUE_PANICS_IN.set(way.split(' ').next().unwrap());
        go(&mut sim);
        assert_eq!(ROGUE_PANICS_IN.get(), "", "{way}: the island went that way, and the module panicked");
        sim.run(1.0);
        // (It had the pill and the bubble, and its tile was drawn twice: after a panic in the
        // one drawing it is not asked for the other.)
        let called_again: Vec<String> = logged().into_iter().filter(|line| line.starts_with("rogue was called")).collect();
        assert!(called_again.is_empty(), "{way}: a module that has panicked is not called again: {called_again:?}");

        // the island goes on with the other modules
        assert_eq!(crate::sim::complaints::count(), warnings + 1, "{way}: one line in the log, which names the module");
        let state = sim.state();
        assert_eq!(state["visible"], true, "{way}");
        if way == "draw_tile" {
            assert_eq!(state["view"], "home", "{way}: Home goes on without the tile");
        } else {
            assert_eq!((owner(&mut sim), &state["view"]), ("probe probe".into(), &Value::Null), "{way}: the other module has the pill");
        }
        assert!(state["activities"].as_array().unwrap().iter().all(|activity| activity["module"] != "rogue"), "{way}: {state}");
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume].into_iter().chain((way == "draw_tile").then_some(Capability::Stats)).collect::<Vec<_>>(), "{way}");
        assert!(!sim.update().animating, "{way}: {:?}", sim.update());
        let frame = sim.frame().unwrap().clone();
        let glass = glass(&mut sim, "glass").center();
        assert_eq!(frame.alpha_at(glass.x as i32, glass.y as i32), 255, "{way}: and a picture");
        // (what the module asked for in the call that panicked went with it; its hotkey is no longer registered)
        let commands = sim.commands();
        assert!(way != "event" || !commands.contains(&Command::KeepAwake(true)), "{way}: {commands:?}");
        assert!(way == "start" || commands.contains(&Command::SetHotkeys(vec![])), "{way}: {commands:?}");
        // and what it had the platform keep doing ends with it: nothing is left that could end it later
        let undone = commands.iter().filter(|command| **command == Command::KeepAwake(false)).count();
        assert_eq!(undone, (way != "start") as usize, "{way}: the PC is not kept awake for a module that is gone: {commands:?}");

        // the module is off for as long as this run lasts, whatever else happens
        let off = Some("the rogue module failed and is off until Isle starts again");
        assert_eq!(sim.ipc("rogue", "anything", Value::Null).error.as_deref(), off, "{way}");
        set(&mut sim, "appearance.reduce_motion", json!(true));
        sim.send(SysEvent::Volume(VolumeState::default()));
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.ipc("rogue", "anything", Value::Null).error.as_deref(), off, "{way}: a change of settings does not start it again");
        if way != "stop" {
            let answer = sim.ipc("shell", "module.enable", json!({ "id": "rogue", "enabled": true }));
            assert_eq!(answer.error.as_deref(), off, "{way}: nor does switching it on, and the answer says so");
        }
        assert_ne!(view(&mut sim).as_deref(), Some("rogue"), "{way}");
        // but the settings still say what the user chose: the next start tries it again
        let wanted = sim.app().config().module("rogue").enabled;
        assert_eq!(wanted, match way {
            "start" => Some(true),
            "stop" => Some(false),
            _ => Some(true),
        }, "{way}");
        assert!(sim.ipc("shell", "module.enable", json!({ "id": "rogue", "enabled": false })).ok, "{way}: it can be switched off for the next start");
    }
}

#[test]
fn a_keep_awake_that_a_module_leaves_on_is_switched_off_when_the_module_goes() {
    let mut sim = Sim::new().with_modules(&[clock::new, probe, rogue]);
    sim.run(0.5);
    let off = |sim: &mut Sim, module: &str| {
        sim.commands();
        assert!(sim.ipc("shell", "module.enable", json!({ "id": module, "enabled": false })).ok);
        sim.commands()
    };
    // the rogue has had the PC kept awake since its first event, and its `stop` undoes nothing
    assert_eq!(off(&mut sim, "rogue"), [Command::KeepAwake(false)], "so the island does");
    // the probe's `stop` does undo it: once is enough
    assert!(sim.ipc("probe", "awake", Value::Null).ok);
    assert_eq!(off(&mut sim, "probe"), [Command::KeepAwake(false)], "its own, and none from the island after it");
    // The platform has one switch for all: it stays on while another module still asks for it.
    sim.enable("rogue");
    sim.enable("probe");
    sim.send(SysEvent::Volume(VolumeState::default()));
    assert!(sim.ipc("probe", "awake", Value::Null).ok);
    assert_eq!(off(&mut sim, "rogue"), [], "the probe still wants the PC awake");
    assert_eq!(off(&mut sim, "probe"), [Command::KeepAwake(false)]);
    // and that also counts when a module ends its own
    sim.enable("rogue");
    sim.enable("probe");
    assert!(sim.ipc("probe", "awake", Value::Null).ok);
    sim.send(SysEvent::Volume(VolumeState::default()));
    assert_eq!(off(&mut sim, "probe"), [], "its `stop` ends its own: the rogue still wants the PC awake");
    assert_eq!(off(&mut sim, "rogue"), [Command::KeepAwake(false)]);
}

#[test]
fn switching_a_module_off_removes_its_activities_and_needs_and_is_remembered() {
    let dir = temp_dir("toggle");
    let env = Env { config_path: Some(dir.join("config.json")), ..Env::default() };
    let mut sim = sim().with_env(env);
    sim.run(0.5);
    logged();
    assert_eq!(owner(&mut sim), "probe probe");
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    // with its view open it needs more, and less again when the view closes
    sim.click_pill();
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume, Capability::AudioSessions]);
    sim.key(Key::Escape);
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    sim.click_pill();
    sim.commands();
    logged();

    assert!(sim.ipc("shell", "module.enable", json!({ "id": "probe", "enabled": false })).ok);
    assert_eq!(logged(), ["probe stop"]);
    assert_eq!(sim.commands(), [Command::KeepAwake(false)], "what it sends while stopping still goes out");
    assert_eq!(view(&mut sim), None, "its open view is gone");
    assert_eq!(owner(&mut sim), "clock time");
    assert_eq!(sim.state()["activities"].as_array().unwrap().len(), 1);
    assert_eq!(sim.app().needs(), [Capability::Presence]);
    sim.send(SysEvent::Volume(VolumeState::default()));
    assert!(sim.ipc("probe", "wake", json!({ "secs": 1.0 })).error.is_some_and(|e| e.contains("is off")));
    sim.run(2.0);
    assert!(logged().is_empty(), "a module that is off hears and does nothing");

    // the file has it, and the next start reads it
    let saved: Config = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
    assert_eq!(saved.module("probe").enabled, Some(false));
    sim.restart(60.0);
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "clock time");
    assert_eq!(sim.app().needs(), [Capability::Presence]);
    assert!(logged().is_empty(), "it is not even started");
    // and back on: a fresh module, started again
    assert!(sim.ipc("shell", "module.enable", json!({ "id": "probe", "enabled": true })).ok);
    assert_eq!(logged(), ["probe start"]);
    sim.run(0.5);
    assert_eq!(owner(&mut sim), "probe probe");
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_module_that_starts_to_need_a_running_provider_gets_it_restarted() {
    let mut sim = sim();
    sim.run(0.5);
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    // "other" needs the volume provider too, which is already running for "probe": it
    // would not hear the current volume until the next change. So the provider is left
    // out for one update, which makes the platform stop and start it.
    sim.enable("other");
    assert_eq!(sim.app().needs(), [Capability::Presence], "left out for one update");
    assert_eq!(sim.update().next_wake, Some(0.0), "and the next update is asked for at once");
    sim.advance(0.0);
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    sim.run(1.0);
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume], "once");
    // a provider nobody else runs simply starts
    sim.ipc("shell", "home", Value::Null);
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume, Capability::Stats]);
}

#[test]
fn a_module_can_open_and_close_its_own_view() {
    let mut sim = sim();
    sim.run(0.5);
    assert!(sim.ipc("probe", "open", Value::Null).ok);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert!(!sim.update().wants_focus, "nobody clicked");
    sim.run(1.0);
    logged();
    let panel = glass(&mut sim, "glass");
    sim.click(panel.center().x, panel.y + 40.0);
    sim.run(0.1);
    assert_eq!(logged(), ["poked in view from ipc"], "the view is drawn with the key it was opened with");
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume, Capability::AudioSessions]);
}

#[test]
fn a_view_a_module_opens_for_a_hotkey_or_a_click_asks_for_the_keyboard() {
    let mut sim = sim();
    sim.run(0.5);
    sim.send(SysEvent::Hotkey("probe.open".into()));
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert!(sim.update().wants_focus, "the user is at the keyboard");
    sim.run(0.5);
    assert_eq!(sim.state()["focus"], "held");
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim), None);

    // the module's own answer to a click on its pill
    assert!(sim.ipc("probe", "open-on-click", Value::Null).ok);
    sim.run(1.0);
    logged();
    sim.click_pill();
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert!(sim.update().wants_focus, "the user clicked the island");
    sim.run(1.0);
    let panel = glass(&mut sim, "glass");
    sim.click(panel.center().x, panel.y + 40.0);
    sim.run(0.1);
    assert_eq!(logged(), ["click probe", "poked in view from click"]);
    sim.key(Key::Escape);
    sim.leave();
    sim.run(1.0);

    // a view that is open without the keyboard takes it when a hotkey moves it on
    assert!(sim.ipc("shell", "home", Value::Null).ok);
    assert!(!sim.update().wants_focus);
    sim.send(SysEvent::Hotkey("probe.open".into()));
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert!(sim.update().wants_focus);
    // and what a module opens for anything else (a provider's event, a request) does not ask
    sim.key(Key::Escape);
    assert!(sim.ipc("probe", "open", Value::Null).ok);
    assert!(!sim.update().wants_focus);
}

// ---- the pipe ----

#[test]
fn every_shell_command_answers() {
    let mut sim = sim();
    sim.run(0.5);
    let ok = |sim: &mut Sim, cmd: &str, args: Value| {
        let answer = sim.ipc("shell", cmd, args);
        assert!(answer.ok, "shell.{cmd}: {answer:?}");
        answer.data
    };
    ok(&mut sim, "ping", Value::Null);
    ok(&mut sim, "toggle", Value::Null);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    ok(&mut sim, "home", Value::Null);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    ok(&mut sim, "settings", Value::Null);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    ok(&mut sim, "toggle", Value::Null);
    assert_eq!(view(&mut sim), None);
    ok(&mut sim, "home", Value::Null);
    ok(&mut sim, "close", Value::Null);
    assert_eq!(view(&mut sim), None);
    ok(&mut sim, "close", Value::Null);

    sim.run(1.5);
    let state = ok(&mut sim, "state", Value::Null);
    for key in ["visible", "presentation", "owner", "bubble", "view", "focus", "activities", "glass", "bubble_glass", "scale", "needs"] {
        assert!(state.get(key).is_some(), "state has no {key}: {state}");
    }
    let activities = state["activities"].as_array().unwrap();
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[1], json!({ "module": "probe", "key": "probe", "kind": "live", "form": "compact", "priority": 30, "progress": null, "busy": false, "expandable": true, "role": "pill" }));
    assert_eq!(activities[0]["role"], "waiting");
    assert_eq!(state["needs"], json!(["Presence", "Volume"]));

    let png = temp_dir("frame").join("frame.png");
    let saved = ok(&mut sim, "frame", json!({ "path": png }));
    assert_eq!((saved["width"].as_u64(), saved["height"].as_u64()), (Some(150 + 40), Some(34 + 40)));
    let image = tiny_skia::Pixmap::load_png(&png).unwrap();
    assert_eq!((image.width(), image.height()), (190, 74));
    assert_eq!(image.pixel(95, 37).map(|p| p.alpha()), Some(255), "the glass");
    assert!(image.pixel(95, 60).is_some_and(|p| p.alpha() > 20 && p.alpha() < 255), "and its shadow");
    std::fs::remove_dir_all(png.parent().unwrap()).ok();

    assert_eq!(ok(&mut sim, "config.get", json!({ "path": "appearance.idle" })), "clock");
    assert_eq!(ok(&mut sim, "config.get", Value::Null)["behavior"]["hide_in_fullscreen"], true);
    ok(&mut sim, "config.set", json!({ "path": "appearance.idle", "value": "pill" }));
    assert_eq!(ok(&mut sim, "config.get", json!({ "path": "appearance.idle" })), "pill");
    ok(&mut sim, "module.enable", json!({ "id": "demo", "enabled": true }));
    assert_eq!(sim.app().config().module("demo").enabled, Some(true));

    sim.commands();
    ok(&mut sim, "quit", Value::Null);
    assert_eq!(sim.commands(), [Command::Quit]);
}

#[test]
fn requests_that_cannot_be_served_are_refused_at_once_with_the_reason() {
    let mut sim = Sim::new().with_modules(&[clock::new, other, demo::new]);
    sim.run(0.5);
    // (the simulator fails the test itself if an answer does not come with the same update)
    let refused = |sim: &mut Sim, target: &str, cmd: &str, args: Value| {
        let answer = sim.ipc(target, cmd, args);
        assert!(!answer.ok && answer.data.is_null(), "{target}.{cmd}: {answer:?}");
        answer.error.unwrap()
    };
    assert_eq!(refused(&mut sim, "shell", "dance", Value::Null), "unknown command shell.dance");
    assert_eq!(refused(&mut sim, "nobody", "ping", Value::Null), "there is no module called nobody");
    assert_eq!(refused(&mut sim, "demo", "start", json!({ "key": "a" })), "the demo module is off");
    assert_eq!(refused(&mut sim, "other", "wake", Value::Null), "the other module is off");
    assert_eq!(refused(&mut sim, "clock", "set", Value::Null), "unknown command clock.set");
    sim.enable("demo");
    assert_eq!(refused(&mut sim, "demo", "dance", json!({ "key": "a" })), "unknown command demo.dance");
    assert_eq!(refused(&mut sim, "demo", "start", json!({})), "key is missing");

    assert_eq!(refused(&mut sim, "shell", "config.get", json!({ "path": "appearance.nope" })), "no such setting");
    assert_eq!(refused(&mut sim, "shell", "config.set", json!({ "value": 1 })), "path is missing");
    assert!(refused(&mut sim, "shell", "config.set", json!({ "path": "appearance.idle", "value": "loud" })).starts_with("appearance.idle: "));
    assert_eq!(refused(&mut sim, "shell", "module.enable", json!({ "id": "nobody", "enabled": true })), "there is no module called nobody");
    assert_eq!(refused(&mut sim, "shell", "module.enable", json!({ "id": "demo" })), "enabled must be true or false");
    assert_eq!(refused(&mut sim, "shell", "frame", json!({ "path": "frame.png" })), "path must be absolute");
    assert_eq!(refused(&mut sim, "shell", "frame", Value::Null), "path is missing");
    let nowhere = std::env::temp_dir().join(format!("isle-no-such-folder-{}", std::process::id())).join("frame.png");
    assert!(refused(&mut sim, "shell", "frame", json!({ "path": nowhere })).starts_with("cannot write "));
    assert_eq!(sim.app().config(), &{
        let mut expected = Config::default();
        expected.modules.entry("demo".into()).or_default().enabled = Some(true);
        expected
    });
    // a request the tray sends has call id 0 and is answered like any other
    sim.app().handle(SysEvent::Ipc(IpcCall { call: 0, request: crate::ipc::Request::new("shell", "ping", Value::Null) }));
    sim.advance(0.0);
}

/// Every later change of a setting works through the whole config, on the island's thread.
#[test]
fn what_the_pipe_can_put_into_the_settings_is_limited() {
    let mut config = Config::default();
    config.set_path("modules.future.kept", json!(1)).unwrap();
    let mut sim = Sim::new().with_modules(&[clock::new]).with_config(config.clone());
    let refused = |sim: &mut Sim, path: &str, value: Value| {
        let answer = sim.ipc("shell", "config.set", json!({ "path": path, "value": value }));
        assert_eq!(sim.app().config(), &config, "{path}");
        answer.error.unwrap_or_else(|| panic!("{path} is not refused"))
    };
    let unknown = "there is no module called nobody";
    assert_eq!(refused(&mut sim, "modules.nobody.x", json!(1)), unknown);
    assert_eq!(refused(&mut sim, "modules.nobody", json!({ "enabled": true })), unknown);
    assert_eq!(refused(&mut sim, "modules", json!({ "future": { "kept": 1 }, "nobody": {} })), unknown);
    assert_eq!(refused(&mut sim, "modules.future.kept", json!(2)), "there is no module called future", "what the file holds of it stays as it is");
    let long = "x".repeat(5000);
    assert_eq!(refused(&mut sim, "modules.clock.note", json!(long)), "modules.clock.note: longer than 4096 bytes");
    assert!(refused(&mut sim, &format!("hotkeys.{long}"), json!("F9")).ends_with(": longer than 4096 bytes"));
    // what a request said is repeated in the answer only so far
    let cut = "x".repeat(64);
    assert_eq!(sim.ipc(&long, "ping", Value::Null).error, Some(format!("there is no module called {cut}")));
    assert_eq!(sim.ipc("shell", &long, Value::Null).error, Some(format!("unknown command shell.{cut}")));
    assert_eq!(sim.ipc("clock", &long, Value::Null).error, Some(format!("unknown command clock.{cut}")));
    assert_eq!(sim.ipc("shell", "module.enable", json!({ "id": long, "enabled": true })).error, Some(format!("there is no module called {cut}")));
    let odd = "x".repeat(300);
    assert_eq!(refused(&mut sim, &odd, json!(1)), format!("{cut}: no such setting"));
    assert!(refused(&mut sim, "appearance.idle", json!(odd)).len() < 300);
    // the rest works, an entry the file already had included
    set(&mut sim, "modules.clock.seconds", json!(true));
    set(&mut sim, "hotkeys.media.play", json!("Ctrl+Alt+P"));
    assert_eq!(sim.app().config().hotkeys["media.play"], "Ctrl+Alt+P");
}

// ---- settings ----

#[test]
fn a_setting_that_comes_right_after_quit_is_written_too() {
    let dir = temp_dir("after-quit");
    let path = dir.join("config.json");
    let mut sim = idle_sim().with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    let ask = |sim: &mut Sim, cmd: &str, args: Value| {
        let request = crate::ipc::Request::new("shell", cmd, args);
        sim.app().handle(SysEvent::Ipc(IpcCall { call: 0, request }));
    };
    // (the first change is written at once; the ones after it would wait half a second)
    set(&mut sim, "appearance.scale", json!(1.1));
    ask(&mut sim, "quit", Value::Null);
    ask(&mut sim, "config.set", json!({ "path": "appearance.scale", "value": 1.2 }));
    ask(&mut sim, "config.set", json!({ "path": "appearance.scale", "value": 1.3 }));
    sim.advance(0.0);
    assert_eq!(Config::load(&path).appearance.scale, 1.3, "answered ok, so it is in the file");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn settings_are_saved_at_once_and_then_at_most_twice_a_second_and_on_quit() {
    let dir = temp_dir("save");
    let path = dir.join("config.json");
    let mut sim = idle_sim().with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    sim.run(1.0);
    assert!(!path.exists(), "nothing changed, nothing written");
    let on_disk = || std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Config>(&text).ok());
    let scale = |sim: &mut Sim, value: f64| set(sim, "appearance.scale", json!(value));

    scale(&mut sim, 1.1);
    assert_eq!(on_disk().unwrap().appearance.scale, 1.1, "the first change is written with the update that made it");
    scale(&mut sim, 1.2);
    sim.run(0.2);
    scale(&mut sim, 1.3);
    sim.run(0.2);
    assert_eq!(on_disk().unwrap().appearance.scale, 1.1, "the next ones wait");
    assert!(sim.update().next_wake.is_some_and(|secs| secs < 0.11), "for a wake the island asks for");
    sim.run(0.15);
    assert_eq!(on_disk().unwrap().appearance.scale, 1.3, "half a second after the last write, once, with the latest");
    assert_eq!(&on_disk().unwrap(), sim.app().config());

    scale(&mut sim, 1.4);
    assert_eq!(on_disk().unwrap().appearance.scale, 1.3);
    assert!(sim.ipc("shell", "quit", Value::Null).ok);
    assert_eq!(on_disk().unwrap().appearance.scale, 1.4, "quitting does not lose the last change");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_save_that_fails_is_tried_again_until_it_is_in_the_file_and_quitting_tries_at_once() {
    let dir = temp_dir("retry");
    // a file where the folder of the config file should be: nothing can be written there
    let (folder, in_the_way) = (dir.join("settings"), dir.join("in the way"));
    std::fs::write(&folder, "not a folder").unwrap();
    let path = folder.join("config.json");
    let on_disk = || std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Config>(&text).ok());
    let mut sim = idle_sim().with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    sim.run(1.0);

    set(&mut sim, "appearance.scale", json!(1.1));
    assert_eq!(on_disk(), None, "the write has failed");
    let wake = sim.update().next_wake.unwrap();
    assert!((wake - super::SAVE_RETRY).abs() < 1e-6, "and is due again: {wake}");
    sim.run(super::SAVE_RETRY + 0.1);
    assert_eq!(on_disk(), None, "the second try fails as well");
    assert!(sim.update().next_wake.is_some_and(|secs| secs < super::SAVE_RETRY), "and is not the last: {:?}", sim.update());
    // the way is clear: the change gets into the file without anything else happening
    std::fs::rename(&folder, &in_the_way).unwrap();
    sim.run(super::SAVE_RETRY);
    assert_eq!(on_disk().map(|config| config.appearance.scale), Some(1.1));
    assert!(sim.update().next_wake.is_some_and(|secs| secs > super::SAVE_RETRY + 1.0), "saved: nothing more to try: {:?}", sim.update());

    // quitting does not wait for the next try
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::rename(&in_the_way, &folder).unwrap();
    set(&mut sim, "appearance.scale", json!(1.2));
    sim.run(1.0);
    assert_eq!(on_disk(), None);
    std::fs::rename(&folder, &in_the_way).unwrap();
    assert!(sim.ipc("shell", "quit", Value::Null).ok);
    assert_eq!(on_disk().map(|config| config.appearance.scale), Some(1.2), "a change whose write failed is written when the island quits");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_setting_that_could_not_be_read_back_is_refused_and_the_ones_after_it_work() {
    let dir = temp_dir("too-large");
    let path = dir.join("config.json");
    let mut sim = idle_sim().with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    for (setting, value) in [("appearance.scale", 1e40), ("placement.offset_x", -1e39)] {
        let answer = sim.ipc("shell", "config.set", json!({ "path": setting, "value": value }));
        assert_eq!(answer.error, Some(format!("{setting}: this value cannot be saved")), "too large for the number it is kept in");
    }
    assert_eq!(sim.app().config(), &Config::default());
    assert!(!path.exists(), "nothing changed, nothing written");
    set(&mut sim, "appearance.scale", json!(1.2));
    set(&mut sim, "behavior.expand_on_hover", json!(true));
    sim.run(1.0);
    // and what is in the file is what the next start reads
    sim.restart(1.0);
    let config = sim.app().config();
    assert_eq!((config.appearance.scale, config.behavior.expand_on_hover), (1.2, true));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn hotkeys_and_the_capture_setting_reach_the_platform_and_follow_the_settings() {
    let mut config = Config::default();
    for (action, combo) in [("toggle", "Ctrl+Alt+Space"), ("probe.poke", "Ctrl+Alt+P"), ("home", ""), ("probe.nope", "Ctrl+Alt+N"), ("gone.poke", "Ctrl+Alt+G")] {
        config.hotkeys.insert(action.into(), combo.into());
    }
    config.behavior.exclude_from_capture = true;
    let spec = |id: &str, combo: &str| HotkeySpec { id: id.into(), combo: combo.into() };
    let mut sim = sim().with_config(config);
    let bound = Command::SetHotkeys(vec![spec("probe.poke", "Ctrl+Alt+P"), spec("toggle", "Ctrl+Alt+Space")]);
    assert_eq!(sim.commands(), [bound, Command::ExcludeFromCapture(true)], "with the first update: what is bound to something that exists");

    sim.ipc("shell", "module.enable", json!({ "id": "probe", "enabled": false }));
    let commands = sim.commands();
    assert!(commands.contains(&Command::SetHotkeys(vec![spec("toggle", "Ctrl+Alt+Space")])), "a module that is off has no hotkeys: {commands:?}");
    set(&mut sim, "hotkeys.home", json!("Ctrl+Alt+H"));
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![spec("home", "Ctrl+Alt+H"), spec("toggle", "Ctrl+Alt+Space")])]);
    set(&mut sim, "behavior.exclude_from_capture", json!(false));
    assert_eq!(sim.commands(), [Command::ExcludeFromCapture(false)]);
    set(&mut sim, "appearance.reduce_motion", json!(true));
    assert!(sim.commands().is_empty(), "other settings are not the platform's business");

    // nothing to say with default settings
    let mut plain = idle_sim();
    assert!(plain.commands().is_empty());
}

#[test]
fn the_opacity_reaches_the_platform_at_the_start_and_with_every_change() {
    let mut config = Config::default();
    config.appearance.opacity = 0.5;
    let mut sim = idle_sim().with_config(config);
    assert_eq!(sim.commands(), [Command::SetOpacity(0.5)], "with the first update");
    set(&mut sim, "appearance.opacity", json!(0.75));
    assert_eq!(sim.commands(), [Command::SetOpacity(0.75)]);
    set(&mut sim, "appearance.opacity", json!(0.75));
    set(&mut sim, "appearance.scale", json!(1.2));
    assert!(sim.commands().is_empty(), "it is said once");
    set(&mut sim, "appearance.opacity", json!(1.0));
    assert_eq!(sim.commands(), [Command::SetOpacity(1.0)], "back to solid is a change too");
}

#[test]
fn reduce_motion_makes_sizes_jump_and_keeps_the_fades() {
    let mut sim = sim();
    set(&mut sim, "appearance.reduce_motion", json!(true));
    sim.run(0.5);
    sim.click_pill();
    let open = glass(&mut sim, "glass");
    assert_eq!((open.w, open.h, open.y), (300.0, 200.0, 7.0), "the panel is its full size at once");
    assert!(sim.update().animating, "while the content fades in");
    sim.run(0.3);
    assert!(!sim.update().animating);
    assert_eq!(glass(&mut sim, "glass"), open);
    sim.leave();
    sim.key(Key::Escape);
    assert_eq!(glass(&mut sim, "glass").w, 150.0, "and the pill again at once");
}

// ---- hostile content ----

#[test]
fn hostile_titles_render_without_panic_and_stay_inside_the_glass() {
    let mut sim = demo_sim();
    let complaints = crate::sim::complaints::count();
    let check = |sim: &mut Sim, what: &str| {
        let frame = sim.frame().unwrap_or_else(|| panic!("{what}: nothing rendered")).clone();
        let glass = glass(sim, "glass");
        assert!(glass.w >= 96.0 && glass.w <= 440.0 && glass.h <= 96.0, "{what}: the glass is {glass:?}");
        assert!(frame.width <= 440 + 40 && frame.height <= 96 + 40, "{what}: a frame of {}x{}", frame.width, frame.height);
        // every pixel of the glass picture is on the glass (or its antialiased edge)
        let on = |x: i32, y: i32| x as f32 >= glass.x - 1.0 && (x as f32) < glass.right() + 1.0 && y as f32 >= glass.y - 1.0 && (y as f32) < glass.bottom() + 1.0;
        let pixels = (0..frame.height as i32).flat_map(|y| (0..frame.width as i32).map(move |x| (x + frame.origin.0, y + frame.origin.1)));
        let stray = pixels.filter(|&(x, y)| frame.alpha_at(x, y) > 0 && !on(x, y)).count();
        assert_eq!(stray, 0, "{what}: drawn outside the glass");
    };
    for (name, title) in HOSTILE {
        start(&mut sim, json!({ "key": "a", "title": title, "progress": 0.5 }));
        for _ in 0..8 {
            sim.run(0.9); // through the marquee's rests and travels
            check(&mut sim, &format!("{name} in the pill"));
        }
        start(&mut sim, json!({ "key": "a", "title": title, "kind": "transient", "form": "banner", "seconds": 5 }));
        sim.run(0.7);
        check(&mut sim, &format!("{name} as a banner"));
        start(&mut sim, json!({ "key": "a", "title": title, "expandable": true }));
        sim.run(0.3);
        sim.click_pill();
        sim.run(0.7);
        assert_eq!(view(&mut sim).as_deref(), Some("demo"), "{name}");
        sim.key(Key::Escape);
        sim.leave();
        sim.run(0.5);
    }
    // nonsense from a module's numbers is survivable too
    for progress in [-3.0, 0.0, 1.0, 7.5, 1e30] {
        start(&mut sim, json!({ "key": "a", "title": "Odd progress", "progress": progress }));
        sim.run(0.5);
        check(&mut sim, &format!("progress {progress}"));
        // and in its view, where the same number fills a bar and a ring
        sim.ipc("demo", "update", json!({ "key": "a", "expandable": true }));
        sim.click_pill();
        sim.run(0.5);
        sim.key(Key::Escape);
        sim.leave();
        sim.run(0.5);
    }
    assert_eq!(crate::sim::complaints::count(), complaints, "none of it made the rasterizer log a warning");
}

#[test]
fn a_long_title_rests_then_scrolls_sixty_times_a_second_and_not_with_every_frame() {
    let mut sim = demo_sim();
    start(&mut sim, json!({ "key": "a", "title": HOSTILE[1].1 }));
    sim.run(1.0);
    assert!(!sim.update().animating, "the marquee rests for its first 1.5 s");
    let wake = sim.update().next_wake.unwrap();
    assert!(wake > 0.3 && wake < 0.6, "and has asked to be drawn again when the rest is over: {wake}");
    sim.run(wake + 0.1);
    // Then it scrolls, for as long as the title has the pill. The platform's loop on a
    // display of 165 Hz, as for the segment that travels the edge: a turn with every refresh
    // while the island says it is animating or has just drawn, asleep until `next_wake` otherwise.
    let before = sim.frame().unwrap().rgba.clone();
    let (mut passed, mut pictures) = (0.0, 0);
    while passed < 1.0 {
        let update = sim.update();
        assert!(!update.animating, "a title can show for hours: nothing here is motion at the display's rate");
        let step = if update.redraw { 1.0 / 165.0 } else { update.next_wake.expect("a wake for the title's next step") };
        assert!(step > 0.004 && step < 0.017, "never a wake at once, never later than a sixtieth: {step}");
        sim.advance(step);
        passed += step;
        pictures += sim.update().redraw as u32;
    }
    assert!((58..=61).contains(&pictures), "{pictures} pictures in a second");
    assert!(sim.frame().unwrap().rgba != before, "and it does scroll");

    // a title that fits asks for nothing
    start(&mut sim, json!({ "key": "a", "title": "Short" }));
    sim.run(1.5);
    assert!(!sim.update().animating && sim.update().next_wake.is_some_and(|secs| secs > 30.0), "{:?}", sim.update());

    // With less motion asked for, the long title does not scroll: it is cut where the box
    // ends and stays put, and the island sleeps.
    set(&mut sim, "appearance.reduce_motion", json!(true));
    start(&mut sim, json!({ "key": "a", "title": HOSTILE[1].1 }));
    sim.run(1.0);
    let still = sim.frame().unwrap().rgba.clone();
    for i in 0..300 {
        sim.advance(0.01);
        let update = sim.update();
        assert!(!update.redraw && !update.animating && update.next_wake.is_some_and(|secs| secs > 30.0), "update {i}: {update:?}");
    }
    assert!(sim.frame().unwrap().rgba == still);
}

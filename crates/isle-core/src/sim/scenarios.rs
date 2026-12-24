//! The scenarios `isle-sim` runs: the island's own, then every module's.
//!
//! A scenario is a function that drives a [`Sim`] and takes pictures with `snap` and
//! `sequence`; the runner writes them as one contact sheet. The ones here show the
//! island itself, with the `demo` module standing in for real activities. They run with
//! the clock and the demo module alone (`stage`), so that their sheets stay the same
//! whatever the other modules come to show.

use super::{reference, Scenario, Sim};
use crate::geom::RectI;
use crate::modules::REGISTRY;
use crate::sys::{DisplayInfo, Edge, Key, PresenceState, SysEvent, Taskbar};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Every scenario by name: `shell-<name>` for the island's own, `<module id>-<name>` for a module's.
pub fn all() -> Vec<(String, Scenario)> {
    let own: [(&str, Scenario); 12] = [
        ("idle", idle),
        ("transient", transient),
        ("bubble", bubble),
        ("neck", neck),
        ("edge", edge),
        ("fullscreen", fullscreen),
        ("hostile", hostile),
        ("bottom", bottom),
        ("scale", scale),
        ("widgets", widgets),
        ("hover", hover),
        ("reduce-motion", reduce_motion),
    ];
    let own = own.into_iter().chain(crate::shell::views::scenarios());
    let mut list: Vec<_> = own.map(|(name, scenario)| (format!("shell-{name}"), scenario)).collect();
    for new in REGISTRY {
        let module = new();
        let named = module.scenarios().into_iter().map(|(name, scenario)| (format!("{}-{name}", module.meta().id), scenario));
        list.extend(named);
    }
    list
}

/// Runs one scenario on a fresh simulator and writes its sheet to `<dir>/<name>.png`.
pub fn run(name: &str, scenario: Scenario, dir: &Path) -> std::io::Result<PathBuf> {
    let mut sim = Sim::new();
    scenario(&mut sim);
    let path = dir.join(format!("{name}.png"));
    let columns = sim.columns;
    sim.sheet(&path, columns)?;
    Ok(path)
}

fn set(sim: &mut Sim, path: &str, value: Value) {
    let answer = sim.ipc("shell", "config.set", json!({ "path": path, "value": value }));
    assert!(answer.ok, "{path}: {answer:?}");
}

/// The island with the clock and the demo module alone, the demo module switched on.
fn stage(sim: &mut Sim) {
    *sim = Sim::new().with_modules(&[crate::modules::clock::new, crate::modules::demo::new]);
    sim.enable("demo");
}

/// Starts (or replaces) a demo activity.
fn demo(sim: &mut Sim, args: Value) {
    let answer = sim.ipc("demo", "start", args);
    assert!(answer.ok, "{answer:?}");
}

fn idle(sim: &mut Sim) {
    stage(sim);
    sim.run(0.5);
    sim.snap("idle: the clock");
    let at = sim.pill_center();
    sim.move_to(at.x, at.y);
    sim.run(0.5);
    sim.snap("pointer over it: 1.03");
    sim.press(at.x, at.y);
    sim.run(0.5);
    sim.snap("pressed: 0.97");
    sim.move_to(at.x, at.y + 300.0);
    sim.release(at.x, at.y + 300.0);
    sim.leave();
    sim.run(0.5);
    set(sim, "appearance.idle", json!("pill"));
    sim.run(0.6);
    sim.snap("idle style: empty pill");
    set(sim, "appearance.idle", json!("hidden"));
    sim.run(0.6);
    sim.snap("idle style: hidden (nothing on screen)");
    demo(sim, json!({ "key": "a", "title": "Something happens", "kind": "transient", "seconds": 1.0 }));
    sim.run(0.5);
    sim.snap("hidden style, while something shows");
    sim.run(1.0);
    sim.snap("and gone again");
}

fn transient(sim: &mut Sim) {
    stage(sim);
    demo(sim, json!({ "key": "copy", "title": "Copying files", "icon": "files", "progress": 0.4 }));
    sim.run(1.0);
    sim.snap("a live activity");
    demo(sim, json!({ "key": "caps", "title": "Caps Lock on", "icon": "caps-lock", "accent": "#F5F5F7", "kind": "transient", "seconds": 1.5 }));
    sim.sequence("a transient takes the pill", 0.4, 4);
    sim.run(1.1);
    sim.sequence("and hands it back", 0.4, 4);
    demo(sim, json!({ "key": "done", "title": "Download finished", "icon": "check", "accent": "#3DDC97", "kind": "transient", "form": "banner", "seconds": 2.0 }));
    sim.sequence("a banner", 0.5, 4);
    sim.run(1.5);
    sim.sequence("and back", 0.5, 4);
    // the newest wins; when it ends the older one is still there
    demo(sim, json!({ "key": "done", "title": "Download finished", "icon": "check", "accent": "#3DDC97", "kind": "transient", "form": "banner", "seconds": 3.0 }));
    sim.run(0.8);
    demo(sim, json!({ "key": "caps", "title": "Caps Lock off", "icon": "caps-lock", "accent": "#F5F5F7", "kind": "transient", "seconds": 1.0 }));
    sim.run(0.6);
    sim.snap("a newer transient over the banner");
    sim.run(0.9);
    sim.snap("the banner again");
    sim.run(2.0);
    sim.snap("then the live activity");
}

fn bubble(sim: &mut Sim) {
    stage(sim);
    sim.columns = 8;
    demo(sim, json!({ "key": "music", "title": "Weightless", "icon": "music", "accent": "#B18CFF", "priority": 40 }));
    sim.run(1.0);
    demo(sim, json!({ "key": "timer", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60, "progress": 0.7 }));
    sim.sequence("a second activity: split", 0.6, 8);
    sim.run(0.6);
    let state = sim.state();
    let (x, y) = (state["bubble_glass"]["x"].as_f64().unwrap_or(0.0) as f32, state["bubble_glass"]["y"].as_f64().unwrap_or(0.0) as f32);
    sim.click(x + 17.0, y + 17.0);
    sim.sequence("click the bubble: swap", 0.5, 8);
    let at = sim.pill_center();
    sim.wheel(at.x, at.y, 1.0);
    sim.sequence("wheel over the pill: the one before", 0.5, 8);
    sim.ipc("demo", "end", json!({ "key": "music" }));
    sim.sequence("the bubble's activity ends: merge", 0.6, 8);
}

/// The liquid join frame by frame: the bubble leaving the pill and going back in.
fn neck(sim: &mut Sim) {
    stage(sim);
    sim.columns = 8;
    demo(sim, json!({ "key": "music", "title": "Weightless", "icon": "music", "accent": "#B18CFF", "priority": 40 }));
    sim.run(1.0);
    demo(sim, json!({ "key": "timer", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60 }));
    sim.run(0.05);
    for frame in 1..=16 {
        sim.run(1.0 / 60.0);
        sim.snap(&format!("out, frame {}", frame + 3));
    }
    sim.run(1.0);
    sim.ipc("demo", "end", json!({ "key": "music" }));
    for frame in 1..=16 {
        sim.run(1.0 / 60.0);
        sim.snap(&format!("back in, frame {frame}"));
    }
}

fn edge(sim: &mut Sim) {
    stage(sim);
    sim.columns = 5;
    for percent in [0, 10, 50, 90, 100] {
        demo(sim, json!({ "key": "dl", "title": "Downloading", "icon": "download", "progress": percent as f64 / 100.0 }));
        sim.run(1.2);
        sim.snap(&format!("edge progress {percent}%"));
    }
    for (name, color) in [("amber", "#FFB020"), ("mint", "#3DDC97"), ("coral", "#FF5A5F"), ("violet", "#B18CFF")] {
        sim.ipc("demo", "update", json!({ "key": "dl", "progress": 0.62, "accent": color }));
        sim.run(1.0);
        sim.snap(&format!("62% in {name}"));
    }
    demo(sim, json!({ "key": "dl", "title": "Building", "icon": "hammer", "busy": true }));
    sim.run(0.5);
    sim.snap("unknown length: a segment travels");
    sim.sequence("traveling", 1.0, 4);
    sim.ipc("demo", "update", json!({ "key": "dl", "progress": 0.3, "busy": false }));
    sim.sequence("then real progress, 30%", 0.6, 3);
    sim.ipc("demo", "end", json!({ "key": "dl" }));
    sim.sequence("ended: the light goes out", 0.3, 3);
}

fn fullscreen(sim: &mut Sim) {
    stage(sim);
    demo(sim, json!({ "key": "a", "title": "Rendering", "icon": "loader", "progress": 0.3, "expandable": true }));
    sim.run(1.0);
    sim.snap("before");
    sim.send(SysEvent::Presence(PresenceState { fullscreen: true, foreground: "game.exe".into(), ..Default::default() }));
    sim.run(0.2);
    sim.snap("a fullscreen app: off screen");
    sim.ipc("demo", "update", json!({ "key": "a", "progress": 0.8 }));
    sim.run(2.0);
    sim.send(SysEvent::Presence(PresenceState::default()));
    sim.sequence("back, already up to date", 0.3, 3);
    sim.click_pill();
    sim.run(0.6);
    sim.snap("its view is open");
    sim.send(SysEvent::Presence(PresenceState { locked: true, ..Default::default() }));
    sim.run(0.2);
    sim.snap("locked: off screen, the view closed");
    sim.send(SysEvent::Presence(PresenceState::default()));
    sim.run(0.5);
    sim.snap("unlocked: the pill");
}

/// Titles nobody chose to be nice to a layout.
pub const HOSTILE: [(&str, &str); 7] = [
    ("empty", ""),
    ("300 characters", "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu"),
    ("CJK", "東京事変 - 群青日和 (ライブ) 你好世界 안녕하세요"),
    ("emoji", "🎧 Now playing 🎶🔥 with 👨‍👩‍👧‍👦 and 🏳️‍🌈"),
    ("right to left", "مرحبا بالعالم שלום עולם"),
    ("combining marks and controls", "Z̸̢͑a̷͖͝l̵̰̈́g̶̱͝o̴͚͠\ttab\nnewline\u{202e}override"),
    ("one long word", "Pneumonoultramicroscopicsilicovolcanoconiosisantidisestablishmentarianism"),
];

fn hostile(sim: &mut Sim) {
    stage(sim);
    for (name, title) in HOSTILE {
        demo(sim, json!({ "key": "a", "title": title, "icon": "music", "progress": 0.5 }));
        sim.run(1.0);
        sim.snap(&format!("{name}, in the pill"));
        sim.run(4.0);
        sim.snap(&format!("{name}, 4 s later"));
    }
    for (name, title) in HOSTILE {
        demo(sim, json!({ "key": "a", "title": title, "kind": "transient", "form": "banner", "seconds": 5 }));
        sim.run(1.0);
        sim.snap(&format!("{name}, as a banner"));
    }
    demo(sim, json!({ "key": "a", "title": HOSTILE[2].1, "expandable": true, "progress": 0.5 }));
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    sim.snap("CJK, expanded");
}

fn bottom(sim: &mut Sim) {
    stage(sim);
    // the Windows 11 default: the taskbar at the bottom, icons centered
    let monitor = RectI { x: 0, y: 0, w: 1920, h: 1080 };
    let taskbar = Taskbar { edge: Edge::Bottom, rect: RectI { y: 1032, h: 48, ..monitor }, centered: true, auto_hide: false };
    sim.send(SysEvent::Display(DisplayInfo { work: RectI { h: 1032, ..monitor }, taskbar: Some(taskbar), monitor, scale: 1.0, refresh_hz: 60.0 }));
    set(sim, "placement.edge", json!("bottom"));
    sim.run(0.5);
    sim.snap("bottom edge, above a centered taskbar");
    demo(sim, json!({ "key": "a", "title": "Weightless", "icon": "music", "accent": "#B18CFF", "priority": 40 }));
    demo(sim, json!({ "key": "b", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60, "progress": 0.7, "expandable": true }));
    sim.run(1.0);
    sim.snap("with a bubble");
    demo(sim, json!({ "key": "c", "title": "Download finished", "icon": "check", "accent": "#3DDC97", "kind": "transient", "form": "banner", "seconds": 1.5 }));
    sim.sequence("a banner grows upward", 0.5, 3);
    sim.run(1.5);
    sim.click_pill();
    sim.sequence("a view grows upward", 0.5, 3);
}

fn scale(sim: &mut Sim) {
    stage(sim);
    // a 4K monitor at 150%
    let mut display = reference();
    for r in [&mut display.monitor, &mut display.work] {
        (r.w, r.h) = (3840, 2160);
    }
    display.work = RectI { y: 72, h: 2160 - 72, ..display.work };
    display.taskbar = Some(Taskbar { edge: Edge::Top, rect: RectI { x: 0, y: 0, w: 3840, h: 72 }, centered: false, auto_hide: false });
    display.scale = 1.5;
    sim.send(SysEvent::Display(display));
    sim.run(0.5);
    sim.snap("150%: the clock");
    demo(sim, json!({ "key": "a", "title": "Weightless", "icon": "music", "accent": "#B18CFF", "priority": 40 }));
    demo(sim, json!({ "key": "b", "title": "Downloading", "icon": "download", "priority": 60, "progress": 0.6, "expandable": true }));
    sim.run(1.0);
    sim.snap("150%: pill, bubble, lit edge");
    sim.click_pill();
    sim.run(0.8);
    sim.snap("150%: an open view");
}

fn widgets(sim: &mut Sim) {
    stage(sim);
    demo(sim, json!({ "key": "a", "title": "Every widget", "icon": "sliders-horizontal", "progress": 0.35, "expandable": true }));
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("the demo's expanded view");
    let state = sim.state();
    let of = |name: &str| state["glass"][name].as_f64().unwrap_or(0.0) as f32;
    let (x, y, w) = (of("x"), of("y"), of("w"));
    // the slider is the third row: drag it from the middle to three quarters
    sim.press(x + w / 2.0, y + 88.0);
    sim.run(0.2);
    sim.move_to(x + w * 0.75, y + 88.0);
    sim.run(0.3);
    sim.snap("dragging the slider");
    sim.release(x + w * 0.75, y + 88.0);
    sim.click(x + w - 40.0, y + 124.0);
    sim.run(0.4);
    sim.snap("the switch is on");
    sim.click(x + w / 2.0, y + 162.0);
    sim.run(0.4);
    sim.snap("the middle choice");
    sim.move_to(x + 100.0, y + 214.0);
    sim.run(0.3);
    sim.snap("pointer over the button");
    sim.press(x + 100.0, y + 214.0);
    sim.run(0.3);
    sim.snap("button pressed");
    sim.move_to(x + 100.0, y + 400.0);
    sim.release(x + 100.0, y + 400.0);
    sim.move_to(x + w - 38.0, y + 214.0);
    sim.run(0.3);
    sim.snap("pointer over the round button");
    // A setting that moves the island takes everything on it along in the same frame
    // (the thumb of the choices once came sliding after).
    sim.leave();
    sim.run(0.3);
    set(sim, "placement.offset_x", json!(60));
    sim.snap("a setting moves the panel: that frame");
    sim.sequence("and the frames after it", 3.0 / 60.0, 3);
}

fn hover(sim: &mut Sim) {
    stage(sim);
    set(sim, "behavior.expand_on_hover", json!(true));
    demo(sim, json!({ "key": "a", "title": "Every widget", "icon": "sliders-horizontal", "progress": 0.35, "expandable": true }));
    sim.run(0.8);
    let at = sim.pill_center();
    sim.move_to(at.x, at.y);
    sim.run(0.2);
    sim.snap("open on hover: 0.2 s over the pill");
    sim.sequence("after 0.25 s it opens", 0.5, 3);
    sim.move_to(at.x, at.y + 150.0);
    sim.run(0.3);
    sim.snap("pointer inside: stays");
    sim.leave();
    sim.run(0.3);
    sim.snap("0.3 s after leaving: still open");
    sim.sequence("0.4 s after leaving it closes", 0.5, 3);
}

fn reduce_motion(sim: &mut Sim) {
    stage(sim);
    set(sim, "appearance.reduce_motion", json!(true));
    demo(sim, json!({ "key": "a", "title": "Every widget", "icon": "sliders-horizontal", "progress": 0.35, "expandable": true }));
    sim.run(0.3);
    sim.snap("reduce motion: before");
    sim.click_pill();
    sim.sequence("a view: the size jumps, the content fades", 0.2, 4);
    sim.key(Key::Escape);
    sim.sequence("closing", 0.2, 4);
    demo(sim, json!({ "key": "a", "title": "Weightless", "icon": "music", "accent": "#B18CFF", "priority": 40 }));
    demo(sim, json!({ "key": "b", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60, "progress": 0.7 }));
    sim.sequence("two activities", 0.2, 4);
}

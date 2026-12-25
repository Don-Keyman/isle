//! Scripted runs of Home and Settings for `isle-sim`: each drives a simulator and takes
//! the pictures of one contact sheet. They are listed as `shell-<name>`; most come twice,
//! on the reference PC's display and on one at 150% (`-150`). See "Scenarios and contact
//! sheets" in `docs/MODULES.md`.
//!
//! Also here: the few moves these scripts share with the views' tests (put chosen modules
//! on the island, point and click at a place on the open panel, open Settings as the user
//! does). Where the things to click are is told by `settings`, which lays them out.

use super::settings::{choice_x, general_lines, opacity_x, row_y, tab, tops, Setting, GROUP_GAP, RIGHT, ROW, SIZE, TITLE, TOP};
use super::standins::standin;
use crate::app::Env;
use crate::geom::{vec2, RectI, Vec2};
use crate::modules::{clock, demo, Module, REGISTRY};
use crate::sim::{reference, Scenario, Sim};
use crate::sys::{DisplayInfo, Edge, Key, KeyEvent, Modifiers, SysEvent, Taskbar};
use crate::ui::THEME;
use serde_json::{json, Value};
use std::path::PathBuf;

/// Every scenario of the views, by name.
pub fn all() -> Vec<(&'static str, Scenario)> {
    let list: [(&'static str, Scenario); 17] = [
        ("home", |sim| home(sim, 1.0)),
        ("home-150", |sim| home(sim, 1.5)),
        ("home-tiles", home_tile),
        ("home-grid", |sim| home_grid(sim, 1.0)),
        ("home-grid-150", |sim| home_grid(sim, 1.5)),
        ("keyboard", |sim| keyboard(sim, 1.0)),
        ("keyboard-150", |sim| keyboard(sim, 1.5)),
        ("settings-general", |sim| general(sim, 1.0)),
        ("settings-general-150", |sim| general(sim, 1.5)),
        ("settings-modules", |sim| modules(sim, 1.0)),
        ("settings-modules-150", |sim| modules(sim, 1.5)),
        ("settings-shortcuts", |sim| shortcuts(sim, 1.0)),
        ("settings-shortcuts-150", |sim| shortcuts(sim, 1.5)),
        ("settings-about", |sim| about(sim, 1.0)),
        ("settings-about-150", |sim| about(sim, 1.5)),
        ("settings-sizes", sizes),
        ("settings-registry", registry),
    ];
    list.into()
}

// ---- moves ----

/// Starts the island over with these modules, on the reference PC's display or on one of the
/// same logical size at another scale. The pictures taken so far stay.
pub(super) fn stage(sim: &mut Sim, modules: &'static [fn() -> Box<dyn Module>], scale: f32) {
    let px = |logical: i32| (logical as f32 * scale).round() as i32;
    let monitor = RectI { x: 0, y: 0, w: px(2560), h: px(1440) };
    let taskbar = Taskbar { edge: Edge::Top, rect: RectI { h: px(48), ..monitor }, centered: false, auto_hide: false };
    let work = RectI { y: px(48), h: px(1440 - 48), ..monitor };
    let display = DisplayInfo { scale, monitor, work, taskbar: Some(taskbar), ..reference() };
    *sim = std::mem::take(sim).with_display(display).with_modules(modules);
}

/// The point `x`, `y` logical pixels from the corner of the open panel, in the physical
/// pixels the pointer speaks.
pub(super) fn spot(sim: &mut Sim, x: f32, y: f32) -> Vec2 {
    let state = sim.state();
    let of = |name: &str| state["glass"][name].as_f64().unwrap_or(0.0) as f32;
    let scale = state["scale"].as_f64().unwrap_or(1.0) as f32;
    vec2(of("x") + x * scale, of("y") + y * scale)
}

/// Opens Settings by hand, as the user does: a right-click on the pill, then the gear on
/// Home. Opened like this it has the keyboard and stays open.
pub(super) fn open_settings(sim: &mut Sim) {
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(0.8);
    let gear = spot(sim, 420.0 - 28.0, 36.0);
    sim.click(gear.x, gear.y);
    sim.run(0.8);
}

/// Moves the pointer to a point given from the panel's corner, and lets the picture settle.
pub(super) fn point(sim: &mut Sim, x: f32, y: f32) {
    let at = spot(sim, x, y);
    sim.move_to(at.x, at.y);
    sim.run(0.4);
}

/// Clicks a point given from the panel's corner, and lets the picture settle.
pub(super) fn click(sim: &mut Sim, x: f32, y: f32) {
    let at = spot(sim, x, y);
    sim.click(at.x, at.y);
    sim.run(0.5);
}

/// A key going down and up with these modifiers held: `chord(sim, Key::Space, "ca")` is
/// Ctrl+Alt+Space. As `sim.key` does, it plays by the window's rule: the keys arrive only
/// while a view holds the keyboard, and at any other time they are another app's.
pub(super) fn chord(sim: &mut Sim, key: Key, held: &str) {
    let mods = Modifiers { ctrl: held.contains('c'), alt: held.contains('a'), shift: held.contains('s'), win: held.contains('w') };
    for down in [true, false] {
        if sim.state()["focus"] == "held" {
            sim.send(SysEvent::Key(KeyEvent { key, down, repeat: false, mods }));
        }
    }
    sim.run(0.4);
}

// ---- Home ----

/// Home as it is, on the whole registry: opening, at rest, the pointer on the gear, closing.
/// At rest it is what a new user first sees, with every tile whole (a test holds Home to
/// that). Nothing else in it depends on which tiles the modules have.
/// `isle-sim shell-home <dir>`.
fn home(sim: &mut Sim, scale: f32) {
    stage(sim, REGISTRY, scale);
    sim.run(0.3);
    sim.snap("before");
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.sequence("a right-click opens Home", 0.375, 3);
    sim.run(0.625);
    sim.snap("Home with the modules that are on by default: whole, nothing to scroll");
    let gear = spot(sim, 420.0 - 28.0, 36.0);
    sim.move_to(gear.x, gear.y);
    sim.run(0.4);
    sim.snap("pointer on the gear");
    sim.key(Key::Escape);
    sim.sequence("Escape closes it", 0.5, 2);
}

/// Home with one tile on it, the demo module's, which has a slider inside: a tile of one
/// column, then of both. The module guide points here. `isle-sim shell-home-tiles <dir>`.
fn home_tile(sim: &mut Sim) {
    stage(sim, &[clock::new, demo::new], 1.0);
    sim.enable("demo");
    for (span, label) in [(1, "a tile of one column"), (2, "a tile of both columns")] {
        sim.ipc("demo", "tile", json!({ "span": span }));
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.8);
        sim.snap(label);
        // the tile is the first of the grid; its slider is in its lower half
        let (over, slider, dragged) = (spot(sim, 60.0, 88.0), spot(sim, 60.0, 120.0), spot(sim, 150.0, 120.0));
        sim.move_to(over.x, over.y);
        sim.run(0.3);
        sim.snap("pointer over the tile");
        sim.press(slider.x, slider.y);
        sim.move_to(dragged.x, dragged.y);
        sim.run(0.3);
        sim.snap("dragging the slider inside it");
        sim.release(dragged.x, dragged.y);
        sim.ipc("shell", "close", Value::Null);
        sim.run(0.8);
    }
}

/// The grid with stand-in tiles: none, one, two, six, twelve (which is more than Home shows
/// at once), and what the grid does with one- and two-column tiles in any order.
/// `isle-sim shell-home-grid <dir>`.
fn home_grid(sim: &mut Sim, scale: f32) {
    let show = |sim: &mut Sim, label: &str| {
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.9);
        sim.snap(label);
    };
    stage(sim, &[clock::new], scale);
    show(sim, "no tiles");
    stage(sim, &[clock::new, standin::<1>], scale);
    show(sim, "one tile");
    stage(sim, &[clock::new, standin::<1>, standin::<2>], scale);
    show(sim, "two tiles");
    stage(sim, &[clock::new, standin::<0>], scale);
    show(sim, "a tile of both columns");
    stage(sim, &[clock::new, standin::<1>, standin::<0>, standin::<2>, standin::<4>, standin::<5>, standin::<3>], scale);
    show(sim, "six: the third moved up beside the first");
    stage(sim, &[clock::new, standin::<0>, standin::<1>, standin::<3>], scale);
    show(sim, "a hole stays when nothing fits it");
    stage(sim, TWELVE, scale);
    show(sim, "twelve: more than six rows, so the tiles scroll");
    let middle = spot(sim, 110.0, 300.0);
    sim.move_to(middle.x, middle.y);
    sim.run(0.4);
    sim.snap("pointer over a tile");
    sim.wheel(middle.x, middle.y, -2.0);
    sim.run(0.6);
    sim.snap("two notches down: the header stays");
    sim.wheel(middle.x, middle.y, -100.0);
    sim.run(0.6);
    sim.snap("the end of the grid");
}

/// The keyboard on Home, in a module's view and in Settings: where Tab puts its mark, what
/// the mark looks like on each kind of control, what Enter, Space and the arrows do there,
/// a control below the fold coming into sight, and the mark gone with a press of the mouse.
/// `isle-sim shell-keyboard <dir>`.
fn keyboard(sim: &mut Sim, scale: f32) {
    stage(sim, &[clock::new, demo::new, standin::<0>, standin::<1>], scale);
    sim.enable("demo");
    sim.ipc("demo", "tile", json!({ "span": 1 }));
    sim.ipc("demo", "start", json!({ "key": "a", "title": "Every widget", "progress": 0.4, "expandable": true }));
    sim.run(0.5);
    // a key, with what is held as `chord` takes it, and a picture of what it did
    let key = |sim: &mut Sim, key: Key, held: &str, label: &str| {
        chord(sim, key, held);
        sim.snap(label);
    };
    let keys = |sim: &mut Sim, key: Key, times: usize| (0..times).for_each(|_| chord(sim, key, ""));

    // (every view here is opened by hand: one that nobody has clicked gets no keys)
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(0.8);
    sim.snap("Home: no mark before a key asks for one");
    key(sim, Key::Tab, "", "Tab: the gear, which is drawn first");
    key(sim, Key::Tab, "", "Tab: the slider in a tile");
    keys(sim, Key::Right, 2);
    key(sim, Key::Right, "", "Right, three times");
    key(sim, Key::Tab, "", "Tab: the tile around it");
    key(sim, Key::Tab, "", "Tab: the tile beside it");
    key(sim, Key::Tab, "", "Tab: the one below");
    key(sim, Key::Space, "", "Space: its view, and the mark stays behind");
    sim.key(Key::Escape);
    sim.run(0.8);

    // the demo module's view has one of every widget
    sim.click_pill();
    sim.run(0.8);
    key(sim, Key::Tab, "", "a module's view. Tab: its slider");
    key(sim, Key::End, "", "End");
    key(sim, Key::Tab, "", "Tab: a switch");
    key(sim, Key::Space, "", "Space: on");
    keys(sim, Key::Tab, 1);
    key(sim, Key::Tab, "", "Tab, twice: the second of three choices");
    key(sim, Key::Enter, "", "Enter: picked");
    keys(sim, Key::Tab, 1);
    key(sim, Key::Tab, "", "Tab, twice: a round button");
    key(sim, Key::Tab, "", "Tab: a button");
    key(sim, Key::Tab, "s", "Shift+Tab: back");
    sim.key(Key::Escape);
    sim.run(0.8);

    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(0.8);
    keys(sim, Key::Tab, 1);
    key(sim, Key::Enter, "", "Enter on Home's gear: Settings, and no mark comes along");
    key(sim, Key::Tab, "s", "Shift+Tab: the last control of the page, brought into sight");
    (0..3).for_each(|_| chord(sim, Key::Tab, "s"));
    key(sim, Key::Space, "", "three up, and Space: on");
    // (round by the end of the page to its top: the chevron, General, Modules)
    keys(sim, Key::Tab, 6);
    key(sim, Key::Enter, "", "Tab on to the tab of Modules, and Enter: the page, with the mark where it was");
    keys(sim, Key::Tab, 5);
    sim.snap("Tab on, past the tabs and a module, to a row that has options");
    key(sim, Key::Enter, "", "Enter: they open under it");
    keys(sim, Key::Tab, 2);
    key(sim, Key::Tab, "", "Tab on, past its switch and an option, to a slider");
    keys(sim, Key::Left, 1);
    key(sim, Key::Left, "", "Left, twice: two steps down");
    // (the title: nothing there to click)
    click(sim, 260.0, 36.0);
    sim.snap("a press of the mouse: the mark is gone");

    let (x, y) = tab(2);
    click(sim, x, y);
    keys(sim, Key::Tab, 5);
    key(sim, Key::Tab, "", "Shortcuts. Tab, six times: the first row");
    key(sim, Key::Enter, "", "Enter: it waits for keys");
    key(sim, Key::Tab, "", "while it waits Tab is a key like any other, and no shortcut");
    key(sim, Key::Escape, "", "Escape: nothing waits, and the mark is where it was");
}

/// The clock and twelve stand-ins, tiles of one and of both columns mixed.
pub(super) const TWELVE: &[fn() -> Box<dyn Module>] = &[
    clock::new,
    standin::<0>,
    standin::<1>,
    standin::<2>,
    standin::<3>,
    standin::<4>,
    standin::<5>,
    standin::<6>,
    standin::<7>,
    standin::<8>,
    standin::<9>,
    standin::<10>,
    standin::<11>,
];

/// The clock and every stand-in: fourteen rows on the Modules page, which shows eight and a half. The
/// last is the one with the unruly texts, and it has options.
pub(super) const FOURTEEN: &[fn() -> Box<dyn Module>] = &[
    clock::new,
    standin::<0>,
    standin::<1>,
    standin::<2>,
    standin::<3>,
    standin::<4>,
    standin::<5>,
    standin::<6>,
    standin::<7>,
    standin::<8>,
    standin::<9>,
    standin::<10>,
    standin::<11>,
    standin::<12>,
];

// ---- Settings ----

/// The General page: how it opens from Home, each choice that explains itself, a choice
/// that moves the panel it is made in, the page scrolled, switches flipped, and what the
/// page says when something is wrong.
/// `isle-sim shell-settings-general <dir>`.
fn general(sim: &mut Sim, scale: f32) {
    stage(sim, &[clock::new, standin::<0>, standin::<1>], scale);
    sim.run(0.3);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(0.8);
    sim.snap("Home");
    let gear = spot(sim, 420.0 - 28.0, 36.0);
    sim.click(gear.x, gear.y);
    sim.sequence("the gear: Settings", 0.6, 3);
    sim.run(0.4);
    sim.snap("General");

    let lines = general_lines();
    let y = |setting: Setting| row_y(&lines, |row| *row == setting);
    point(sim, choice_x(3, 2), y(Setting::Idle));
    sim.snap("pointer over Hidden");
    click(sim, choice_x(3, 2), y(Setting::Idle));
    sim.snap("Hidden: the way back is under it");
    click(sim, choice_x(3, 1), y(Setting::Idle));
    sim.snap("Pill");
    click(sim, choice_x(3, 0), y(Setting::Idle));
    click(sim, opacity_x(55.0), y(Setting::Opacity));
    sim.snap("Opacity at 55% (the platform applies it, not the picture)");
    click(sim, opacity_x(100.0), y(Setting::Opacity));
    click(sim, choice_x(3, 1), y(Setting::Taskbar));
    sim.snap("On the taskbar: Always");
    // The panel moves with the island. Each thumb is on its segment from the first frame
    // at the new place; only the one of the choice just made slides.
    let never = spot(sim, choice_x(3, 2), y(Setting::Taskbar));
    sim.click(never.x, never.y);
    sim.sequence("Never: the panel has moved, frame", 2.0 / 60.0, 2);
    sim.run(0.5);
    sim.snap("Never: it hangs below the taskbar");
    click(sim, choice_x(3, 0), y(Setting::Taskbar));

    let at = spot(sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -1.0);
    sim.run(0.5);
    sim.snap("one notch down: the header stays");
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    sim.snap("the end of the page");
    let scrolled = tops(&lines).1 - (SIZE.h - THEME.pad_panel - TOP);
    click(sim, RIGHT - 18.0, y(Setting::Capture) - scrolled);
    click(sim, RIGHT - 18.0, y(Setting::Hover) - scrolled);
    click(sim, RIGHT - 18.0, y(Setting::ReduceMotion) - scrolled);
    sim.send(SysEvent::Autostart(true));
    sim.run(0.5);
    sim.snap("switches on; Windows says it starts with it");
    // (no path has a zero in it: nothing can be written there, and nothing is)
    *sim = std::mem::take(sim).with_env(Env { config_path: Some(PathBuf::from("isle\0sim/config.json")), ..Env::default() });
    sim.run(0.3);
    open_settings(sim);
    sim.ipc("shell", "module.enable", json!({ "id": "clock", "enabled": false }));
    sim.run(0.5);
    sim.snap("changes cannot be saved; and the Clock module is off");
}

/// The Modules page with stand-in modules: the list, a row's options open under it (every
/// kind of option), a module switched off, and at the end of the list a row opened and
/// closed where the list is scrolled to, with texts that do not fit.
/// `isle-sim shell-settings-modules <dir>`.
fn modules(sim: &mut Sim, scale: f32) {
    stage(sim, FOURTEEN, scale);
    sim.run(0.3);
    open_settings(sim);
    let (x, y) = tab(1);
    let at = spot(sim, x, y);
    sim.click(at.x, at.y);
    sim.sequence("the Modules tab: the header stays, the page is there at once, frame", 2.0 / 60.0, 2);
    sim.run(0.5);
    sim.snap("Modules");
    let row = |n: usize| TOP + ROW * (n as f32 + 0.5);
    point(sim, 200.0, row(1));
    sim.snap("pointer over a module that has options");
    // (no change of view: the rows are there with the next frame, and nothing fades)
    let at = spot(sim, 200.0, row(1));
    sim.click(at.x, at.y);
    sim.run(1.0 / 60.0);
    sim.snap("a click: its options are open under it in the next frame");
    sim.run(0.5);
    // the slider of the second option: dragged to three quarters
    let (from, to) = (spot(sim, RIGHT - 44.0 - 84.0, row(3)), spot(sim, RIGHT - 44.0 - 46.0, row(3)));
    sim.press(from.x, from.y);
    sim.move_to(to.x, to.y);
    sim.run(0.3);
    sim.snap("dragging a slider");
    sim.release(to.x, to.y);
    click(sim, RIGHT - 30.0, row(4));
    click(sim, RIGHT - 18.0, row(2));
    sim.snap("a choice picked, a switch off");
    click(sim, 200.0, row(1));
    click(sim, 200.0, row(3));
    sim.snap("a choice too long for a row: one to a row");
    click(sim, 200.0, row(6));
    sim.snap("another picked");
    click(sim, 200.0, row(3));
    click(sim, RIGHT - 18.0, row(4));
    click(sim, RIGHT - 18.0, row(5));
    point(sim, 200.0, row(7));
    sim.snap("two modules switched off");
    let at = spot(sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    sim.snap("the end of the list");
    // The last row is the module with the unruly texts: its middle is half a row above the
    // page's end. Its options open under it, which is below that end: the list stays put.
    let last = SIZE.h - THEME.pad_panel - ROW / 2.0;
    click(sim, 200.0, last);
    sim.snap("the last module opened: the list has not moved, its options are below");
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    sim.snap("scrolled on to them: texts that do not fit are cut, not spilled");
    // (its row is six rows up by now)
    click(sim, 200.0, last - 6.0 * ROW);
    sim.snap("closed again: the list ends on its last row");
}

/// The About page: in a run without files, with them, and with a path nobody would
/// choose. `isle-sim shell-settings-about <dir>`.
fn about(sim: &mut Sim, scale: f32) {
    let show = |sim: &mut Sim, label: &str| {
        sim.run(0.3);
        open_settings(sim);
        let (x, y) = tab(3);
        click(sim, x, y);
        sim.snap(label);
    };
    stage(sim, &[clock::new], scale);
    show(sim, "About, in a run that keeps nothing");
    // Nothing in this scenario changes a setting, so nothing is written to these places.
    let folder = std::env::temp_dir().join("isle-sim-about");
    let files = |folder: PathBuf| Env { config_path: Some(folder.join("config.json")), data_dir: Some(folder), ..Env::default() };
    *sim = std::mem::take(sim).with_env(files(folder.clone()));
    show(sim, "About");
    point(sim, RIGHT - 60.0, TOP + 2.5 * ROW);
    sim.snap("pointer over the button");
    let long = "a folder with a name that goes on and on, 東京事変 群青日和, well past the end of its row";
    let odd = folder.join("مرحبا بالعالم").join(long);
    *sim = std::mem::take(sim).with_env(files(odd));
    show(sim, "a path nobody would choose");
}

/// The Size setting at both ends: the whole island smaller and larger, Settings with it,
/// and the first frame at a new size. `isle-sim shell-settings-sizes <dir>`.
fn sizes(sim: &mut Sim) {
    stage(sim, &[clock::new], 1.0);
    sim.columns = 2;
    sim.run(0.3);
    open_settings(sim);
    let y = row_y(&general_lines(), |row| *row == Setting::Size);
    sim.snap("100%");
    click(sim, choice_x(5, 0), y);
    sim.snap("85%");
    let largest = spot(sim, choice_x(5, 4), y);
    sim.click(largest.x, largest.y);
    sim.run(1.0 / 60.0);
    sim.snap("150%, the first frame at the new size");
    sim.run(0.5);
    sim.snap("150%");
}

/// Settings on the whole registry, as it is: the list of modules from top to bottom and
/// the shortcuts there are. Nothing in it depends on what the modules are.
/// `isle-sim shell-settings-registry <dir>`.
fn registry(sim: &mut Sim) {
    sim.run(0.3);
    open_settings(sim);
    let (x, y) = tab(1);
    click(sim, x, y);
    sim.snap("Modules, as the registry has them");
    let at = spot(sim, 260.0, 300.0);
    for notch in 1..=3 {
        sim.wheel(at.x, at.y, -8.0);
        sim.run(0.6);
        sim.snap(&format!("further down, {notch}"));
    }
    let (x, y) = tab(2);
    click(sim, x, y);
    sim.snap("Shortcuts, as the registry has them");
}

/// The Shortcuts page: the list, a row waiting, presses refused and why, a shortcut bound,
/// moved from another action, taken away, the wait ended with Escape and with a click, and
/// what a file edited by hand can hold. `isle-sim shell-settings-shortcuts <dir>`.
fn shortcuts(sim: &mut Sim, scale: f32) {
    stage(sim, &[clock::new, standin::<0>, standin::<2>, standin::<6>, standin::<12>], scale);
    // (the whole map at once: an action of a module has a dot in its name, which a path cannot hold)
    let set = |sim: &mut Sim, hotkeys: Value| {
        let answer = sim.ipc("shell", "config.set", json!({ "path": "hotkeys", "value": hotkeys }));
        assert!(answer.ok, "{answer:?}");
    };
    set(sim, json!({ "toggle": "Ctrl+Alt+Space", "media.next": "Ctrl+Alt+Shift+PageDown" }));
    sim.run(0.3);
    open_settings(sim);
    let (x, y) = tab(2);
    click(sim, x, y);
    sim.snap("Shortcuts");
    // the rows: a title, two of the island's; a title, three of Media's; ...
    let home = TOP + TITLE + 1.5 * ROW;
    let play = TOP + TITLE + 2.0 * ROW + GROUP_GAP + TITLE + 0.5 * ROW;
    point(sim, 200.0, home);
    sim.snap("pointer over a row");
    click(sim, 200.0, home);
    sim.snap("clicked: it waits for keys");
    chord(sim, Key::Other(0x48), "");
    chord(sim, Key::Char('h'), "");
    sim.snap("a bare H is refused");
    chord(sim, Key::Other(0xBA), "c");
    sim.snap("Ctrl with a key that has no name here");
    chord(sim, Key::Other(0x11), "c");
    chord(sim, Key::Other(0x12), "ca");
    chord(sim, Key::Other(0x48), "ca");
    sim.snap("Ctrl+Alt+H: bound");
    sim.send(SysEvent::HotkeysRefused(vec!["home".into()]));
    sim.run(0.3);
    sim.snap("which another app has: the row says so");
    // (while a row waits no hotkey is registered, so one that is bound arrives as keys too)
    click(sim, 200.0, play);
    chord(sim, Key::Space, "ca");
    sim.snap("Ctrl+Alt+Space, which the first row had, moves here");
    click(sim, 200.0, play);
    chord(sim, Key::F(9), "");
    sim.snap("a function key needs no other, and the row says what that costs");
    click(sim, 200.0, home);
    chord(sim, Key::Backspace, "");
    sim.snap("Backspace: no shortcut");
    click(sim, 200.0, play);
    sim.snap("another row waits");
    chord(sim, Key::Escape, "");
    sim.snap("Escape: nothing waits, and Settings stays open");
    click(sim, 200.0, play);
    // (the title of its group: no row)
    click(sim, 200.0, play - 0.5 * ROW - 0.5 * TITLE);
    sim.snap("a click elsewhere: nothing waits");
    // what a file edited by hand can hold
    set(
        sim,
        json!({
            "toggle": "ctrl + alt + shift + win + pagedown",
            "home": " Alt+مرحبا ",
            "media.play": "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore",
            "media.next": "+++",
            "media.previous": "F24",
        }),
    );
    sim.run(0.4);
    sim.snap("from a file edited by hand");
    let at = spot(sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    sim.snap("the end of the list");
    // (the last row ends where the page ends, the panel's padding above its bottom edge)
    click(sim, 200.0, SIZE.h - THEME.pad_panel - ROW / 2.0);
    sim.snap("a long name waits too");
}

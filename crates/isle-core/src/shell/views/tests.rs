//! Home and Settings on the island, driven through the simulator as the user would drive
//! them. (What needs no island is tested where it is written: the grid's packing, the
//! reading of key presses, the stacking of a page's lines.)
//!
//! Each test puts the few modules it is about on the island (the clock, the shell's
//! probes, the stand-ins). Only the two that are about Home as it really is run on the
//! registry: whether the tiles a new user gets fit, and how long Home takes to open.

use super::scenarios::{chord, click, open_settings, point, spot, stage, FOURTEEN, TWELVE};
use super::settings::{choice_x, general_lines, opacity_x, row_y, segment, tab, tops, Setting, GROUP_GAP, RIGHT, ROW, SIZE, TITLE, TOP};
use super::standins::standin;
use crate::app::Env;
use crate::config::{Config, IdleStyle};
use crate::geom::RectI;
use crate::gfx::{Gfx, Icon};
use crate::modules::{clock, demo, Cx, Module, ModuleMeta, TileSpan, REGISTRY};
use crate::shell::tests::{glass, logged, sim as probes, view, view_script, Scripted};
use crate::sim::Sim;
use crate::sys::{Capability, Command, DisplayInfo, HotkeySpec, Key, PresenceState, SysEvent};
use crate::ui::THEME;
use serde_json::{json, Value};
use std::cell::Cell;

// ---- Home ----

#[test]
fn home_is_as_tall_as_its_tiles_up_to_six_rows() {
    // the probe's one tile under the header
    let mut sim = probes();
    sim.run(0.5);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(1.0);
    let home = glass(&mut sim, "glass");
    assert_eq!((home.w, home.h), (420.0, 20.0 + 32.0 + 16.0 + 80.0 + 20.0));
    assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume, Capability::Stats], "a module can tell that its tile is on screen");

    // a click on the probe's tile opens the probe's view
    logged();
    assert!(sim.click_tile("probe"));
    sim.run(1.0);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    assert!(sim.update().wants_focus, "moving on from Home keeps the keyboard Home had");
    let panel = glass(&mut sim, "glass");
    sim.click(panel.center().x, panel.y + 40.0);
    sim.run(0.1);
    assert_eq!(logged(), ["poked in view from tile"]);

    // without tiles it says so; with twelve, which fill eight rows, it stops at six and the rest scrolls
    let mut bare = Sim::new().with_modules(&[clock::new]);
    bare.ipc("shell", "home", Value::Null);
    bare.run(1.0);
    assert_eq!(glass(&mut bare, "glass").h, 20.0 + 32.0 + 16.0 + 32.0 + 20.0);
    let mut full = Sim::new().with_modules(TWELVE);
    full.ipc("shell", "home", Value::Null);
    full.run(1.0);
    assert_eq!(glass(&mut full, "glass").h, 20.0 + 32.0 + 16.0 + 6.0 * 92.0 - 12.0 + 20.0);
}

/// Home as every new user first sees it: the registry as it is, default settings, the
/// reference PC's display. Each tile of the modules that are on by default shows whole, so
/// there is nothing to scroll to. (A module is asked for its tile as it starts out. Of
/// those that are on by default none has a tile that depends on what the PC has or on what
/// has happened, so this is the set on any PC.)
#[test]
fn home_with_the_modules_that_are_on_by_default_does_not_scroll() {
    let mut sim = Sim::new();
    sim.ipc("shell", "home", Value::Null);
    sim.run(1.0);
    let home = glass(&mut sim, "glass");
    let on_at_first = REGISTRY.iter().map(|new| new()).filter(|module| module.meta().default_enabled && module.tile().is_some());
    let tiles: Vec<&str> = on_at_first.map(|module| module.meta().id).collect();
    assert!(!tiles.is_empty());
    for id in tiles {
        let middle = sim.tile_center(id).unwrap_or_else(|| panic!("the {id} tile is out of sight on a Home {} high", home.h));
        // (the panel keeps its padding clear under the last row)
        let spare = home.bottom() - THEME.pad_panel - (middle.y + TileSpan::One.size().h / 2.0);
        assert!(spare > -0.01, "the {id} tile is cut by {} px at the fold of a Home {} high", -spare, home.h);
    }
}

#[test]
fn open_and_at_rest_home_sleeps_until_the_minute_changes() {
    // (without the clock module: the wake is Home's own)
    let mut sim = Sim::new().with_modules(&[standin::<1>]);
    sim.run(0.5);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(2.0);
    let update = sim.update();
    assert!(!update.animating && !update.redraw, "{update:?}");
    let wake = update.next_wake.expect("a wake for the header's clock");
    assert!((sim.now() + wake - 60.0).abs() < 1e-6, "at 9:42:00, {wake} s from {}", sim.now());
    sim.advance(wake + 1e-9);
    assert!(sim.update().redraw, "9:42");
}

#[test]
fn tiles_take_clicks_where_the_grid_put_them() {
    // one column, both columns, one column: the third sits beside the first
    let mut sim = Sim::new().with_modules(&[standin::<1>, standin::<0>, standin::<2>]);
    let mut open = |x: f32, y: f32| {
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        let at = spot(&mut sim, x, y);
        sim.click(at.x, at.y);
        sim.run(0.5);
        let opened = view(&mut sim);
        sim.ipc("shell", "close", Value::Null);
        sim.run(0.5);
        opened
    };
    assert_eq!(open(20.0 + 92.0, 68.0 + 40.0).as_deref(), Some("sound"));
    assert_eq!(open(20.0 + 196.0 + 92.0, 68.0 + 40.0).as_deref(), Some("timers"), "moved up into the hole");
    assert_eq!(open(20.0 + 290.0, 68.0 + 92.0 + 40.0).as_deref(), Some("media"));
}

/// `Sim::tile_center` and `click_tile` are how the modules' tests reach their tiles
/// without knowing this layout. What they say is noted here, by Home, as it draws.
#[test]
fn the_simulator_is_told_where_each_tile_is() {
    // at 150%: one column, both columns, one column, which moves up beside the first
    let mut sim = Sim::new();
    stage(&mut sim, &[standin::<1>, standin::<0>, standin::<2>], 1.5);
    sim.ipc("shell", "home", Value::Null);
    sim.run(1.0);
    for (id, x, y) in [("sound", 20.0 + 92.0, 68.0 + 40.0), ("timers", 20.0 + 196.0 + 92.0, 68.0 + 40.0), ("media", 20.0 + 190.0, 68.0 + 92.0 + 40.0)] {
        let (said, drawn) = (sim.tile_center(id).expect(id), spot(&mut sim, x, y));
        assert!((said - drawn).length() < 0.01, "{id}: {said:?}, and Home drew it around {drawn:?}");
    }
    let sound = sim.tile_center("sound");

    // Twelve do not fit: a tile is only where it can be clicked, which is not under the
    // header and not below the panel.
    let mut twelve = Sim::new().with_modules(TWELVE);
    twelve.ipc("shell", "home", Value::Null);
    twelve.run(1.0);
    assert!(twelve.tile_center("media").is_some(), "the first");
    assert_eq!(twelve.tile_center("privacy"), None, "the last, below the fold");
    assert!(!twelve.click_tile("privacy"));
    let at = spot(&mut twelve, 210.0, 300.0);
    twelve.wheel(at.x, at.y, -1.0);
    twelve.run(0.6);
    assert_eq!(twelve.tile_center("media"), None, "one notch down its middle is under the header: on the glass, and not to be clicked");
    let below = twelve.tile_center("sound");
    assert!(below.is_some(), "the row under it is all there");
    // (each island's tiles are its own: what this one has drawn, the first was not told)
    assert!(sim.tile_center("sound") == sound && sound != below && sim.tile_center("privacy").is_none());
    twelve.wheel(at.x, at.y, -100.0);
    twelve.run(0.6);
    assert_eq!(twelve.tile_center("media"), None, "scrolled away altogether");
    assert!(twelve.click_tile("privacy"));
    twelve.run(0.5);
    assert_eq!(view(&mut twelve).as_deref(), Some("privacy"));

    assert!(sim.click_tile("timers"));
    sim.run(0.5);
    assert_eq!(view(&mut sim).as_deref(), Some("timers"));
}

#[test]
fn the_gear_leads_to_settings_and_keeps_the_keyboard() {
    let mut sim = probes();
    sim.run(0.5);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(1.0);
    assert_eq!(sim.state()["focus"], "held");
    let gear = spot(&mut sim, 420.0 - 28.0, 36.0);
    sim.click(gear.x, gear.y);
    sim.run(1.0);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    assert_eq!(sim.state()["focus"], "held", "so that Settings can take a shortcut's keys");
    let settings = glass(&mut sim, "glass");
    assert_eq!((settings.w, settings.h), (520.0, 576.0));
}

/// The budget: Home opening at 3 ms a frame on average, at scale 1. Only meaningful
/// optimized, so it is not part of the everyday test run. The machine may be busy with
/// other things, so the animation is timed three times and the quietest pass counts. It is
/// timed on the whole registry (Home as it really is, whatever tiles the modules have) and
/// with twelve stand-in tiles, so that a grid is timed too.
#[test]
#[cfg(not(debug_assertions))]
fn home_opens_within_the_frame_budget() {
    for (what, mut sim) in [("the registry", Sim::new()), ("twelve tiles", Sim::new().with_modules(TWELVE))] {
        let mut passes = Vec::new();
        for _ in 0..3 {
            sim.run(1.0);
            sim.ipc("shell", "home", Value::Null);
            sim.frame_times.clear();
            // 300 frames across the half second the animation takes
            for _ in 0..300 {
                sim.advance(0.5 / 300.0);
            }
            let times = &sim.frame_times;
            assert_eq!(times.len(), 300, "every step of the animation is a frame");
            let mean = times.iter().sum::<std::time::Duration>() / 300;
            let worst = *times.iter().max().unwrap();
            println!("Home open with {what}, 300 frames: mean {mean:?}, worst {worst:?}");
            passes.push(mean);
            sim.ipc("shell", "close", Value::Null);
        }
        let best = passes.iter().min().unwrap();
        assert!(best.as_micros() < 3000, "{what}: mean frame time {best:?}");
    }
}

// ---- Settings ----

/// The island with these modules, Settings open by hand.
fn settings(modules: &'static [fn() -> Box<dyn Module>]) -> Sim {
    let mut sim = Sim::new().with_modules(modules);
    sim.run(0.3);
    open_settings(&mut sim);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    sim
}

fn get(sim: &mut Sim, path: &str) -> Value {
    sim.app().config().get_path(path).unwrap_or(Value::Null)
}

#[test]
fn picking_an_edge_or_a_side_puts_the_island_there_whatever_a_drag_added() {
    let mut sim = Sim::new().with_modules(&[clock::new]);
    sim.run(0.3);
    for (path, value) in [("placement.offset_x", 220.0), ("placement.offset_y", 90.0)] {
        assert!(sim.ipc("shell", "config.set", json!({ "path": path, "value": value })).ok);
    }
    open_settings(&mut sim);
    let lines = general_lines();
    click(&mut sim, choice_x(2, 1), row_y(&lines, |row| *row == Setting::Edge));
    assert_eq!(get(&mut sim, "placement.edge"), "bottom");
    assert_eq!((get(&mut sim, "placement.offset_x"), get(&mut sim, "placement.offset_y")), (json!(220.0), json!(0.0)), "up and down is the edge's");
    click(&mut sim, choice_x(3, 0), row_y(&lines, |row| *row == Setting::Align));
    assert_eq!((get(&mut sim, "placement.align"), get(&mut sim, "placement.offset_x")), (json!("left"), json!(0.0)));
}

#[test]
fn every_control_of_general_writes_the_setting_it_names() {
    let mut sim = settings(&[clock::new]);
    let lines = general_lines();
    // clicks at `x` in the row of `setting`, on a page scrolled down by `scrolled`, and reads the setting back
    let set = |sim: &mut Sim, setting: Setting, x: f32, scrolled: f32, path: &str| {
        click(sim, x, row_y(&lines, |row| *row == setting) - scrolled);
        assert_eq!(view(sim).as_deref(), Some("settings"), "Settings is still open after {setting:?}");
        get(sim, path)
    };
    for (i, style) in [(1, "pill"), (2, "hidden"), (0, "clock")] {
        assert_eq!(set(&mut sim, Setting::Idle, choice_x(3, i), 0.0, "appearance.idle"), style);
    }
    for (i, scale) in [(0, 0.85), (2, 1.15), (3, 1.3), (4, 1.5), (1, 1.0)] {
        // (what an f32 of that value reads as in the file)
        assert_eq!(set(&mut sim, Setting::Size, choice_x(5, i), 0.0, "appearance.scale"), json!(scale as f32));
    }
    // (the island jumps to the other edge, to the sides, off the taskbar: the next click finds it there)
    for (i, edge) in [(1, "bottom"), (0, "top")] {
        assert_eq!(set(&mut sim, Setting::Edge, choice_x(2, i), 0.0, "placement.edge"), edge);
    }
    for (i, align) in [(0, "left"), (2, "right"), (1, "center")] {
        assert_eq!(set(&mut sim, Setting::Align, choice_x(3, i), 0.0, "placement.align"), align);
    }
    for (i, taskbar) in [(1, "over"), (2, "avoid"), (0, "auto")] {
        assert_eq!(set(&mut sim, Setting::Taskbar, choice_x(3, i), 0.0, "placement.taskbar"), taskbar);
    }

    // the last group is below the fold: to the end of the page
    let at = spot(&mut sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    let end = tops(&lines).1 - (SIZE.h - THEME.pad_panel - TOP);
    assert_eq!(set(&mut sim, Setting::Fullscreen, RIGHT - 18.0, end, "behavior.hide_in_fullscreen"), false);
    assert_eq!(set(&mut sim, Setting::Fullscreen, RIGHT - 18.0, end, "behavior.hide_in_fullscreen"), true);
    sim.commands();
    assert_eq!(set(&mut sim, Setting::Capture, RIGHT - 18.0, end, "behavior.exclude_from_capture"), true);
    assert_eq!(sim.commands(), [Command::ExcludeFromCapture(true)], "which the platform is told at once");
    assert_eq!(set(&mut sim, Setting::Capture, RIGHT - 18.0, end, "behavior.exclude_from_capture"), false);
    assert_eq!(sim.commands(), [Command::ExcludeFromCapture(false)]);
    assert_eq!(set(&mut sim, Setting::Hover, RIGHT - 18.0, end, "behavior.expand_on_hover"), true);
    assert_eq!(set(&mut sim, Setting::Hover, RIGHT - 18.0, end, "behavior.expand_on_hover"), false);
    assert_eq!(set(&mut sim, Setting::ReduceMotion, RIGHT - 18.0, end, "appearance.reduce_motion"), true);
    assert_eq!(set(&mut sim, Setting::ReduceMotion, RIGHT - 18.0, end, "appearance.reduce_motion"), false);
    assert_eq!(sim.app().config(), &Config::default(), "and back where it began: nothing else was touched");
}

#[test]
fn the_opacity_slider_goes_from_40_to_100_in_steps_of_5() {
    let mut sim = settings(&[clock::new]);
    let y = row_y(&general_lines(), |row| *row == Setting::Opacity);
    assert!(sim.commands().iter().all(|command| !matches!(command, Command::SetOpacity(_))), "solid at first: nothing to say");
    // dragged from one end to the other, in moves far smaller than a step
    let end = spot(&mut sim, opacity_x(100.0), y);
    sim.press(end.x, end.y);
    let mut sent = Vec::new();
    for i in (0..=300).rev() {
        let at = spot(&mut sim, opacity_x(40.0 + i as f32 / 5.0), y);
        sim.move_to(at.x, at.y);
        sim.advance(1.0 / 60.0);
        sent.extend(sim.commands());
    }
    let start = spot(&mut sim, opacity_x(40.0), y);
    sim.release(start.x, start.y);
    sim.run(0.3);
    sent.extend(sim.commands());
    let steps: Vec<Command> = (8..20).rev().map(|step| Command::SetOpacity((step * 5) as f32 / 100.0)).collect();
    assert_eq!(sent, steps, "each value is said once, down to 40%");
    assert_eq!(get(&mut sim, "appearance.opacity"), json!(0.4_f32));
    // a click past the end is the end
    click(&mut sim, opacity_x(100.0) + 6.0, y);
    assert_eq!((sim.commands(), sim.app().config()), (vec![Command::SetOpacity(1.0)], &Config::default()));
}

#[test]
fn a_click_on_a_rows_words_changes_nothing() {
    let mut sim = settings(&[clock::new]);
    let lines = general_lines();
    for setting in [Setting::Idle, Setting::Opacity, Setting::Taskbar, Setting::Fullscreen] {
        click(&mut sim, 60.0, row_y(&lines, |row| *row == setting));
    }
    assert_eq!(sim.app().config(), &Config::default());
}

/// The left part of the row whose middle is `y` below the panel's top, as it is drawn: what
/// the row says, without its control.
fn words_at(sim: &mut Sim, y: f32) -> Vec<u8> {
    let corner = spot(sim, 14.0, y - ROW / 2.0);
    let frame = sim.frame().unwrap();
    let (x, y) = (corner.x as i32 - frame.origin.0, corner.y as i32 - frame.origin.1);
    let row = |line: i32| ((y + line) * frame.width as i32 + x) as usize * 4;
    (0..ROW as i32).flat_map(|line| frame.rgba[row(line)..][..200 * 4].to_vec()).collect()
}

/// Whether the switch of the row whose middle is `y` below the panel's top shows on, read
/// from the picture: its knob is at its left while off, at its right while on.
fn shows_on(sim: &mut Sim, y: f32) -> bool {
    let (left, right) = (spot(sim, RIGHT - 26.0, y), spot(sim, RIGHT - 10.0, y));
    let frame = sim.frame().unwrap();
    let red = |at: crate::geom::Vec2| {
        let (x, y) = (at.x as i32 - frame.origin.0, at.y as i32 - frame.origin.1);
        frame.rgba[((y * frame.width as i32 + x) * 4) as usize]
    };
    // (on: an ink track with a black knob at the right; off: a dim track with a grey knob at the left)
    red(left) > 200 && red(right) < 40
}

/// The tray icon's menu has the capture switch too: it is the way back for whoever sits in
/// a stream that no longer shows the island, Settings included. A click there arrives as
/// this request (`isle-win/src/host/tray.rs` sends it). The window must hear of it at once,
/// and Settings must show it. (That every change of a setting is saved is the island's to
/// test, and it does.)
#[test]
fn the_tray_menus_request_reaches_the_window_at_once_and_settings_shows_it() {
    let mut sim = settings(&[clock::new]);
    let lines = general_lines();
    let at = spot(&mut sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    let y = row_y(&lines, |row| *row == Setting::Capture) - (tops(&lines).1 - (SIZE.h - THEME.pad_panel - TOP));
    sim.commands();
    assert!(!shows_on(&mut sim, y));
    for on in [true, false] {
        assert!(sim.ipc("shell", "config.set", json!({ "path": "behavior.exclude_from_capture", "value": on })).ok);
        assert_eq!(sim.commands(), [Command::ExcludeFromCapture(on)], "the window is told in the same update");
        assert_eq!(get(&mut sim, "behavior.exclude_from_capture"), on);
        sim.run(0.5);
        assert_eq!(shows_on(&mut sim, y), on, "and Settings, open meanwhile, shows it");
    }
}

/// It panics at the first word about the volume.
struct Fails;

impl Module for Fails {
    fn meta(&self) -> &'static ModuleMeta {
        static META: ModuleMeta =
            ModuleMeta { id: "fails", name: "Fails", about: "Panics.", icon: Icon::Circle, default_enabled: true, hidden: false, options: &[] };
        &META
    }

    fn event(&mut self, event: &SysEvent, _cx: &mut Cx) {
        assert!(!matches!(event, SysEvent::Volume(_)), "as the test asked");
    }
}

#[test]
fn a_module_that_stopped_after_an_error_says_so_and_can_be_switched_off() {
    crate::shell::host::CATCHING.set(true);
    let mut sim = settings(&[clock::new, || Box::new(Fails)]);
    click(&mut sim, tab(1).0, tab(1).1);
    let row = TOP + ROW * 1.5;
    let before = words_at(&mut sim, row);
    sim.send(SysEvent::Volume(Default::default()));
    crate::shell::host::CATCHING.set(false);
    sim.run(0.5);
    assert!(words_at(&mut sim, row) != before);
    // its switch is the saved choice, which counts at the next start: it does not flip back
    assert!(shows_on(&mut sim, row));
    for on in [false, true] {
        click(&mut sim, RIGHT - 18.0, row);
        assert_eq!((sim.app().config().module("fails").enabled, shows_on(&mut sim, row)), (Some(on), on));
    }
}

#[test]
fn settings_says_so_while_changes_cannot_be_saved() {
    let folder = std::env::temp_dir().join(format!("isle-views-unsaved-{}", std::process::id()));
    std::fs::remove_dir_all(&folder).ok();
    std::fs::remove_file(&folder).ok();
    std::fs::write(&folder, "a file where the folder should be").unwrap();
    let mut sim = Sim::new().with_modules(&[clock::new]).with_env(Env { config_path: Some(folder.join("config.json")), ..Env::default() });
    sim.run(0.3);
    open_settings(&mut sim);
    let title = |sim: &mut Sim| {
        let corner = spot(sim, 150.0, 24.0);
        let frame = sim.frame().unwrap();
        let (x, y) = (corner.x as i32 - frame.origin.0, corner.y as i32 - frame.origin.1);
        (0..24).flat_map(|line| frame.rgba[((y + line) * frame.width as i32 + x) as usize * 4..][..340 * 4].to_vec()).any(|v| v != 0 && v != 255)
    };
    assert!(!title(&mut sim), "nothing beside the title");
    click(&mut sim, RIGHT - 18.0, row_y(&general_lines(), |row| *row == Setting::Fullscreen));
    assert!(title(&mut sim), "the change could not be written");
    std::fs::remove_file(&folder).unwrap();
    sim.run(6.0);
    assert!(!title(&mut sim), "it is in the file now");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn start_with_windows_asks_the_platform_and_shows_what_it_answers() {
    let mut sim = settings(&[clock::new]);
    let lines = general_lines();
    let at = spot(&mut sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    let y = row_y(&lines, |row| *row == Setting::Autostart) - (tops(&lines).1 - (SIZE.h - THEME.pad_panel - TOP));
    let on = |sim: &mut Sim| shows_on(sim, y);
    sim.commands();
    assert!(!on(&mut sim), "the platform has not said: off");
    click(&mut sim, RIGHT - 18.0, y);
    assert_eq!(sim.commands(), [Command::SetAutostart(true)]);
    assert!(!on(&mut sim), "asked for, not answered: it still shows what Windows has");
    assert_eq!(sim.app().config(), &Config::default(), "and it is no setting of the island's");
    click(&mut sim, RIGHT - 18.0, y);
    assert_eq!(sim.commands(), [Command::SetAutostart(true)], "a second click asks for the same again");

    sim.send(SysEvent::Autostart(true));
    sim.run(0.5);
    assert!(on(&mut sim), "the answer moves the switch");
    click(&mut sim, RIGHT - 18.0, y);
    assert_eq!(sim.commands(), [Command::SetAutostart(false)]);
    assert!(on(&mut sim));
    sim.send(SysEvent::Autostart(false));
    sim.run(0.5);
    assert!(!on(&mut sim));
    // the tray's own switch changes it from outside: Settings follows
    sim.send(SysEvent::Autostart(true));
    sim.run(0.5);
    assert!(on(&mut sim));
    assert!(sim.commands().is_empty());
}

#[test]
fn the_pages_are_reached_by_their_tabs_and_home_by_the_chevron() {
    let mut sim = settings(&[clock::new, standin::<0>]);
    sim.run(1.0);
    let panel = glass(&mut sim, "glass");
    assert_eq!((panel.w, panel.h), (520.0, 576.0));
    for page in [1, 2, 3, 0] {
        let (x, y) = tab(page);
        click(&mut sim, x, y);
        assert_eq!(view(&mut sim).as_deref(), Some("settings"));
        assert_eq!(glass(&mut sim, "glass"), panel, "every page is the same size, in the same place");
        assert_eq!(sim.state()["focus"], "held");
    }
    click(&mut sim, 20.0 + 3.0, 36.0);
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert_eq!(sim.state()["focus"], "held");
}

/// The page is not a view: as one, a change of page drew the whole panel twice for a fifth
/// of a second, the title and the tabs included.
#[test]
fn a_change_of_page_leaves_the_header_as_it_is() {
    let mut sim = settings(&[clock::new, standin::<0>]);
    sim.run(1.0);
    let title = |sim: &mut Sim| {
        let corner = spot(sim, 20.0, 20.0);
        let frame = sim.frame().unwrap();
        let (x, y) = (corner.x as i32 - frame.origin.0, corner.y as i32 - frame.origin.1);
        (0..32).flat_map(|line| frame.rgba[((y + line) * frame.width as i32 + x) as usize * 4..][..200 * 4].to_vec()).collect::<Vec<u8>>()
    };
    let before = title(&mut sim);
    for page in [1, 2, 3, 0] {
        let at = spot(&mut sim, tab(page).0, tab(page).1);
        sim.click(at.x, at.y);
        for frame in 0..20 {
            assert!(title(&mut sim) == before, "page {page}, frame {frame}");
            sim.advance(1.0 / 60.0);
        }
    }
    // asked for from outside it opens on General, whatever page it was on
    click(&mut sim, tab(1).0, tab(1).1);
    assert!(sim.ipc("shell", "settings", Value::Null).ok);
    sim.run(0.5);
    click(&mut sim, choice_x(3, 1), row_y(&general_lines(), |row| *row == Setting::Idle));
    assert_eq!(get(&mut sim, "appearance.idle"), "pill");
}

#[test]
fn a_modules_switch_turns_it_on_and_off() {
    let mut sim = settings(&[clock::new, standin::<0>, standin::<4>]);
    let (x, y) = tab(1);
    click(&mut sim, x, y);
    let row = |n: usize| TOP + ROW * (n as f32 + 0.5);
    click(&mut sim, RIGHT - 18.0, row(2));
    assert_eq!(sim.app().config().module("stats").enabled, Some(false));
    assert_eq!(get(&mut sim, "modules.media"), Value::Null, "the others are not touched");
    click(&mut sim, RIGHT - 18.0, row(2));
    assert_eq!(sim.app().config().module("stats").enabled, Some(true));
    // a module without options has nothing to open: a click on its words does nothing
    click(&mut sim, 200.0, row(2));
    click(&mut sim, 200.0, row(0) + 3.0 * ROW);
    assert_eq!(sim.app().config().module("stats").enabled, Some(true));
    assert_eq!(get(&mut sim, "modules.media"), Value::Null);
}

#[test]
fn a_modules_options_open_under_its_row_and_each_writes_its_own_key() {
    let mut sim = settings(&[clock::new, standin::<0>, standin::<1>, standin::<2>]);
    let (x, y) = tab(1);
    click(&mut sim, x, y);
    let row = |n: usize| TOP + ROW * (n as f32 + 0.5);

    // the clock, the first row: a choice of two, then two switches
    click(&mut sim, 200.0, row(0));
    let format = [("12h", "12-hour"), ("24h", "24-hour")];
    let wide = segment(&mut Gfx::new(), &format);
    click(&mut sim, RIGHT - wide / 2.0, row(1));
    assert_eq!(get(&mut sim, "modules.clock"), json!({ "enabled": null, "format": "24h" }));
    click(&mut sim, RIGHT - wide * 1.5, row(1));
    assert_eq!(get(&mut sim, "modules.clock.format"), "12h");
    click(&mut sim, RIGHT - 18.0, row(2));
    click(&mut sim, RIGHT - 18.0, row(3));
    assert_eq!(get(&mut sim, "modules.clock"), json!({ "enabled": null, "format": "12h", "date": true, "seconds": true }));
    click(&mut sim, RIGHT - 18.0, row(3));
    assert_eq!(get(&mut sim, "modules.clock.seconds"), false);

    // a second module's options open beside them, so nothing closes by itself and the row
    // that was clicked stays under the pointer: another click on it closes what it opened
    click(&mut sim, 200.0, row(4));
    click(&mut sim, RIGHT - 18.0, row(5));
    assert_eq!(get(&mut sim, "modules.media.spectrum"), false);
    click(&mut sim, RIGHT - 18.0, row(3));
    assert_eq!(get(&mut sim, "modules.clock.seconds"), true, "the clock's are still open above");
    click(&mut sim, 200.0, row(4));
    click(&mut sim, RIGHT - 18.0, row(5));
    assert_eq!(sim.app().config().module("sound").enabled, Some(false), "closed: the next module's row is under it again");
    click(&mut sim, 200.0, row(4));
    click(&mut sim, RIGHT - 18.0, row(5));
    assert_eq!(get(&mut sim, "modules.media.spectrum"), true);
    // the clock's close
    click(&mut sim, 200.0, row(0));
    // media is row 1 again, its options rows 2 to 4: a switch (on unless told), a slider from 4 to 16, a choice
    click(&mut sim, RIGHT - 18.0, row(2));
    assert_eq!(get(&mut sim, "modules.media.spectrum"), false);
    let track = |t: f32| RIGHT - 44.0 - 168.0 + 8.0 + 152.0 * t;
    click(&mut sim, track(0.5), row(3));
    assert_eq!(get(&mut sim, "modules.media.bars"), 10.0, "the middle of 4 to 16");
    click(&mut sim, track(0.26), row(3));
    assert_eq!(get(&mut sim, "modules.media.bars"), 7.0, "in whole steps");
    click(&mut sim, RIGHT - 44.0 - 1.0, row(3));
    assert_eq!(get(&mut sim, "modules.media.bars"), 16.0);
    click(&mut sim, RIGHT - 30.0, row(4));
    assert_eq!(get(&mut sim, "modules.media.color"), "violet");

    // a click on the open row closes it: sound is row 2 again, and opens in its turn
    click(&mut sim, 200.0, row(1));
    click(&mut sim, 200.0, row(2));
    click(&mut sim, track(0.25), row(3));
    assert_eq!(get(&mut sim, "modules.sound.step").to_string(), "1.5", "from 0.5 to 5 in halves, and written as a plain decimal");

    // timers: its choice has five long names, so they go one to a row under the option's name
    click(&mut sim, 200.0, row(2));
    click(&mut sim, 200.0, row(3));
    click(&mut sim, 200.0, row(3) + 3.0 * ROW);
    assert_eq!(get(&mut sim, "modules.timers.ending"), "repeat");
    click(&mut sim, 200.0, row(3) + 5.0 * ROW);
    assert_eq!(get(&mut sim, "modules.timers.ending"), "banner");
    click(&mut sim, 200.0, row(3) + ROW);
    assert_eq!(get(&mut sim, "modules.timers.ending"), "banner", "the option's own name is no choice");
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
}

/// The registry lists twenty modules and the page shows eight and a half, so most rows are opened with
/// the list scrolled. Opening a module's options changes the list and nothing else: it
/// stays where it is scrolled to, and so it does when they close.
#[test]
fn a_modules_options_open_and_close_where_the_list_is_scrolled_to() {
    // fourteen rows, 728 px in a page of 448; the last is the module with the unruly texts
    let mut sim = settings(FOURTEEN);
    click(&mut sim, tab(1).0, tab(1).1);
    let at = spot(&mut sim, 260.0, 300.0);
    let to_the_end = |sim: &mut Sim| {
        sim.wheel(at.x, at.y, -100.0);
        sim.run(0.6);
    };
    to_the_end(&mut sim);
    // (the last row ends where the page ends, the panel's padding above its bottom edge)
    let last = SIZE.h - THEME.pad_panel - ROW / 2.0;
    let on = |sim: &mut Sim| sim.app().config().module("odd").enabled;

    // Opened, its options are under it, which here is below the page's end. The row itself
    // has not moved: its switch is still where the pointer finds it.
    click(&mut sim, 200.0, last);
    click(&mut sim, RIGHT - 18.0, last);
    assert_eq!(on(&mut sim), Some(false), "the list is where it was: this is still the last module's row");
    click(&mut sim, RIGHT - 18.0, last);
    assert_eq!(on(&mut sim), Some(true));
    // and its options are a turn of the wheel away: six rows, the first a switch
    to_the_end(&mut sim);
    click(&mut sim, RIGHT - 18.0, last - 5.0 * ROW);
    assert_eq!(get(&mut sim, "modules.odd.long"), true);

    // Closed again (its row is six rows up by now), the list ends on its last row once more.
    click(&mut sim, 200.0, last - 6.0 * ROW);
    click(&mut sim, RIGHT - 18.0, last);
    assert_eq!(on(&mut sim), Some(false), "the list ends on the last module's row again");
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
}

/// Nor does anything fade: as a change of view, opening them drew the whole panel twice
/// for a fifth of a second, the header and every row that did not change included.
#[test]
fn opening_and_closing_a_modules_options_fades_nothing() {
    let mut sim = settings(&[clock::new, standin::<0>]);
    click(&mut sim, tab(1).0, tab(1).1);
    sim.run(1.0);
    let still = |sim: &mut Sim, what: &str| {
        for frame in 1..=30 {
            sim.advance(1.0 / 60.0);
            assert!(!sim.update().animating, "{what}, frame {frame}: {:?}", sim.update());
        }
    };
    // the clock's row; while its options are open, the row under it is its first option, a choice of two
    let (clock, under) = (spot(&mut sim, 200.0, TOP + ROW * 0.5), TOP + ROW * 1.5);
    sim.click(clock.x, clock.y);
    still(&mut sim, "opened");
    click(&mut sim, RIGHT - 18.0, under);
    assert_eq!(get(&mut sim, "modules.clock.format"), "24h", "they are open");
    sim.click(clock.x, clock.y);
    still(&mut sim, "closed");
    click(&mut sim, RIGHT - 18.0, under);
    assert_eq!(sim.app().config().module("media").enabled, Some(false), "and closed again: the next module's row is under the clock's");
}

/// Which modules' options are open is kept only while the Modules page shows. Whatever
/// takes the page away, the list is closed up when it next shows.
#[test]
fn a_modules_options_are_closed_when_the_page_next_shows() {
    type Leave = fn(&mut Sim);
    let ways: [(&str, Leave); 3] = [
        ("another page and back", |sim| click(sim, tab(0).0, tab(0).1)),
        ("Settings asked for again, as the tray's menu does", |sim| drop(sim.ipc("shell", "settings", Value::Null))),
        ("Settings closed and opened again", |sim| {
            sim.key(Key::Escape);
            sim.run(0.8);
            open_settings(sim);
        }),
    ];
    let mut sim = settings(&[clock::new, standin::<0>]);
    let mut media = true;
    for (way, leave) in ways {
        click(&mut sim, tab(1).0, tab(1).1);
        click(&mut sim, 200.0, TOP + ROW * 0.5);
        leave(&mut sim);
        sim.run(0.5);
        click(&mut sim, tab(1).0, tab(1).1);
        // The row under the clock's is the next module's again, and its switch is at the
        // row's end. (With the clock's options still open, its 24-hour format would be there.)
        click(&mut sim, RIGHT - 18.0, TOP + ROW * 1.5);
        media = !media;
        assert_eq!((sim.app().config().module("media").enabled, get(&mut sim, "modules.clock")), (Some(media), Value::Null), "{way}");
    }
}

#[test]
fn about_says_where_things_are_and_opens_the_log_folder() {
    let folder = std::env::temp_dir().join(format!("isle-views-about-{}", std::process::id()));
    let env = Env { config_path: Some(folder.join("config.json")), data_dir: Some(folder.clone()), ..Env::default() };
    let mut sim = Sim::new().with_modules(&[clock::new]).with_env(env);
    sim.run(0.3);
    open_settings(&mut sim);
    let (x, y) = tab(3);
    click(&mut sim, x, y);
    sim.commands();
    click(&mut sim, RIGHT - 40.0, TOP + 2.5 * ROW);
    assert_eq!(sim.commands(), [Command::OpenPath(folder.display().to_string())]);
    assert!(!folder.exists(), "looking at the page writes nothing");

    // a run without files has no folder to open, and no button for it
    let mut sim = settings(&[clock::new]);
    click(&mut sim, x, y);
    sim.commands();
    click(&mut sim, RIGHT - 40.0, TOP + 2.5 * ROW);
    assert!(sim.commands().is_empty());
}

#[test]
fn a_change_is_in_the_file_with_the_click_that_made_it() {
    let folder = std::env::temp_dir().join(format!("isle-views-save-{}", std::process::id()));
    std::fs::remove_dir_all(&folder).ok();
    let path = folder.join("config.json");
    let mut sim = Sim::new().with_modules(&[clock::new]).with_env(Env { config_path: Some(path.clone()), ..Env::default() });
    sim.run(0.3);
    open_settings(&mut sim);
    assert!(!path.exists());
    click(&mut sim, choice_x(3, 1), row_y(&general_lines(), |row| *row == Setting::Idle));
    let saved: Config = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.appearance.idle, IdleStyle::Pill);
    assert_eq!(sim.state()["presentation"], "expanded");
    // and it is in force: with Settings closed the island shows an empty pill
    sim.key(Key::Escape);
    sim.run(1.0);
    assert_eq!((sim.state()["presentation"].clone(), sim.state()["owner"].clone()), (json!("idle"), Value::Null));
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn whatever_is_set_here_settings_can_be_opened_again_to_set_it_back() {
    // hidden when idle, every module off: nothing ever shows by itself
    let mut sim = settings(&[clock::new, standin::<1>]);
    click(&mut sim, choice_x(3, 2), row_y(&general_lines(), |row| *row == Setting::Idle));
    let (x, y) = tab(1);
    click(&mut sim, x, y);
    click(&mut sim, RIGHT - 18.0, TOP + ROW * 0.5);
    click(&mut sim, RIGHT - 18.0, TOP + ROW * 1.5);
    sim.key(Key::Escape);
    sim.run(1.0);
    assert!(!sim.update().visible, "nothing on screen");
    assert_eq!(sim.state()["activities"], json!([]));

    // the tray icon's menu and `isle call shell settings` send this
    assert!(sim.ipc("shell", "settings", Value::Null).ok);
    sim.run(0.8);
    assert!(sim.update().visible);
    assert_eq!(glass(&mut sim, "glass").h, 576.0);
    click(&mut sim, choice_x(3, 0), row_y(&general_lines(), |row| *row == Setting::Idle));
    assert_eq!(get(&mut sim, "appearance.idle"), "clock");
    let (x, y) = tab(1);
    click(&mut sim, x, y);
    click(&mut sim, RIGHT - 18.0, TOP + ROW * 0.5);
    sim.ipc("shell", "close", Value::Null);
    sim.run(1.0);
    assert_eq!(sim.state()["owner"]["module"], "clock", "the clock is back in the pill");

    // and a fullscreen app or the lock screen takes Settings off the screen like any view
    open_settings(&mut sim);
    sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
    assert_eq!(view(&mut sim), None);
}

#[test]
fn on_a_screen_too_small_for_it_settings_is_cut_and_scrolls_in_what_is_left() {
    let small = RectI { x: 0, y: 0, w: 800, h: 480 };
    let display = DisplayInfo { scale: 1.0, monitor: small, work: small, taskbar: None, refresh_hz: 60.0 };
    let mut sim = Sim::new().with_modules(&[clock::new]).with_display(display);
    sim.run(0.3);
    open_settings(&mut sim);
    sim.run(1.0);
    let panel = glass(&mut sim, "glass");
    assert_eq!((panel.w, panel.h), (520.0, 480.0 - 6.0 - 8.0), "6 below the screen's top edge, 8 above its bottom");
    // the last row of General is still reached: at the end of the page it rests on the panel's padding
    let at = spot(&mut sim, 260.0, 300.0);
    sim.wheel(at.x, at.y, -100.0);
    sim.run(0.6);
    sim.commands();
    click(&mut sim, RIGHT - 18.0, panel.h - THEME.pad_panel - ROW / 2.0);
    assert_eq!(sim.commands(), [Command::SetAutostart(true)]);

    // and on a screen that leaves it almost nothing, every page still draws
    let complaints = crate::sim::complaints::count();
    let tiny = RectI { x: 0, y: 0, w: 280, h: 150 };
    sim.send(SysEvent::Display(DisplayInfo { monitor: tiny, work: tiny, ..display }));
    sim.run(1.0);
    let cut = glass(&mut sim, "glass");
    assert!(cut.w < 280.0 && cut.h < 150.0, "{cut:?}");
    // (the tabs are a quarter of what is left each: Modules, Shortcuts, About, General; then the way back to Home)
    for (x, y) in [(104.0, 80.0), (160.0, 80.0), (216.0, 80.0), (48.0, 80.0), (23.0, 36.0)] {
        click(&mut sim, x, y);
    }
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
    assert_eq!(crate::sim::complaints::count(), complaints);
}

#[test]
fn no_page_keeps_the_island_awake() {
    let mut sim = settings(&[standin::<0>, standin::<2>, standin::<12>]);
    for page in [0, 1, 2, 3] {
        let (x, y) = tab(page);
        click(&mut sim, x, y);
        if page == 1 {
            click(&mut sim, 200.0, TOP + ROW * 0.5);
        }
        sim.run(2.0);
        for _ in 0..100 {
            sim.advance(0.01);
            assert!(!sim.update().redraw && !sim.update().animating, "page {page}: {:?}", sim.update());
        }
        assert_eq!(sim.update().next_wake, None, "page {page}: and nothing ahead to wake for");
    }
}

#[test]
fn unruly_texts_and_numbers_are_drawn_without_complaint() {
    let mut sim = settings(&[standin::<12>]);
    let complaints = crate::sim::complaints::count();
    let (x, y) = tab(1);
    click(&mut sim, x, y);
    click(&mut sim, 200.0, TOP + ROW * 0.5);
    // its options: a long label with a switch, a choice of three long names (one to a row), a slider with no range
    click(&mut sim, RIGHT - 18.0, TOP + ROW * 1.5);
    assert_eq!(get(&mut sim, "modules.odd.long"), true);
    click(&mut sim, 200.0, TOP + ROW * 4.5);
    assert_eq!(get(&mut sim, "modules.odd.wide"), "b");
    click(&mut sim, RIGHT - 100.0, TOP + ROW * 6.5);
    assert_eq!(get(&mut sim, "modules.odd.flat"), Value::Null, "nothing to drag");
    // what the file holds may be anything
    for (key, value) in [("long", json!("yes")), ("wide", json!(7)), ("flat", json!(1e30)), ("flat", json!("three"))] {
        assert!(sim.ipc("shell", "config.set", json!({ "path": format!("modules.odd.{key}"), "value": value })).ok);
        sim.run(0.2);
    }
    let (x, y) = tab(2);
    click(&mut sim, x, y);
    let (x, y) = tab(3);
    click(&mut sim, x, y);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    assert_eq!(crate::sim::complaints::count(), complaints);
}

// ---- Shortcuts ----

/// The island with the probe of the shell's tests (which has an action) and these
/// shortcuts bound from the start, Settings open on Shortcuts by hand.
fn shortcuts_bound(shortcuts: &[(&str, &str)]) -> Sim {
    let mut config = Config::default();
    config.hotkeys.extend(shortcuts.iter().map(|(action, combo)| (action.to_string(), combo.to_string())));
    let mut sim = probes().with_config(config);
    sim.run(0.3);
    open_settings(&mut sim);
    let (x, y) = tab(2);
    click(&mut sim, x, y);
    sim.commands();
    logged();
    sim
}

/// The same with nothing bound, as the island starts out.
fn shortcuts() -> Sim {
    shortcuts_bound(&[])
}

/// The rows of that island: the island's two actions under their title, the probe's one under its own.
const TOGGLE: f32 = TOP + TITLE + 0.5 * ROW;
const HOME: f32 = TOP + TITLE + 1.5 * ROW;
const POKE: f32 = TOP + TITLE + 2.0 * ROW + GROUP_GAP + TITLE + 0.5 * ROW;

fn spec(id: &str, combo: &str) -> HotkeySpec {
    HotkeySpec { id: id.into(), combo: combo.into() }
}

/// Each set of hotkeys the island has told the platform to register since the last look
/// (a look takes every other command of that time along).
fn registered(sim: &mut Sim) -> Vec<Vec<HotkeySpec>> {
    let said = sim.commands().into_iter();
    said.filter_map(|command| if let Command::SetHotkeys(set) = command { Some(set) } else { None }).collect()
}

/// The shortcuts in the settings, as `(action, combination)`.
fn bound(sim: &mut Sim) -> Vec<(String, String)> {
    sim.app().config().hotkeys.clone().into_iter().collect()
}

#[test]
fn a_click_then_keys_binds_and_the_platform_gets_the_new_set() {
    let mut sim = shortcuts();
    chord(&mut sim, Key::Space, "ca");
    assert_eq!(sim.app().config(), &Config::default(), "keys bind nothing until a row is clicked");

    click(&mut sim, 200.0, TOGGLE);
    // as Windows sends it: the modifiers go down first, each a key of its own
    chord(&mut sim, Key::Other(0x11), "c");
    chord(&mut sim, Key::Other(0x12), "ca");
    assert!(sim.commands().is_empty() && sim.app().config().hotkeys.is_empty());
    chord(&mut sim, Key::Space, "ca");
    assert_eq!(sim.app().config().hotkeys.get("toggle").map(String::as_str), Some("Ctrl+Alt+Space"));
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![spec("toggle", "Ctrl+Alt+Space")])]);
    // the row no longer waits: more keys change nothing
    chord(&mut sim, Key::Other(0x4D), "ca");
    assert!(sim.commands().is_empty());

    // A module's action is bound under the module's name. (A hotkey is registered now, and
    // none is while a row waits: the click takes them away, the binding brings the new set.)
    click(&mut sim, 200.0, POKE);
    chord(&mut sim, Key::Other(0x50), "ca");
    let set = vec![spec("probe.poke", "Ctrl+Alt+P"), spec("toggle", "Ctrl+Alt+Space")];
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![]), Command::SetHotkeys(set)]);

    // a combination has one action: bound to another, it leaves the first
    click(&mut sim, 200.0, HOME);
    chord(&mut sim, Key::Space, "ca");
    let set = vec![spec("home", "Ctrl+Alt+Space"), spec("probe.poke", "Ctrl+Alt+P")];
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![]), Command::SetHotkeys(set)]);
    assert_eq!(sim.app().config().hotkeys.get("toggle"), None);

    // Backspace takes a shortcut away
    click(&mut sim, 200.0, POKE);
    chord(&mut sim, Key::Backspace, "");
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![]), Command::SetHotkeys(vec![spec("home", "Ctrl+Alt+Space")])]);
    assert_eq!(sim.app().config().hotkeys.len(), 1);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
    assert!(!logged().iter().any(|line| line.contains("event")), "no key reached a module");
}

/// Many combinations with the Windows key belong to Windows. The platform answers every
/// `SetHotkeys` with those it could not register.
#[test]
fn a_shortcut_that_the_platform_refused_says_so_until_another_is_accepted() {
    let refused = |sim: &mut Sim, ids: &[&str]| {
        sim.send(SysEvent::HotkeysRefused(ids.iter().map(|id| id.to_string()).collect()));
        sim.run(0.3);
    };
    let mut sim = shortcuts();
    let bind = |sim: &mut Sim, key: Key, held: &str| {
        click(sim, 200.0, HOME);
        chord(sim, key, held);
    };
    bind(&mut sim, Key::Other(0x45), "ca");
    refused(&mut sim, &[]);
    let fine = words_at(&mut sim, HOME);
    bind(&mut sim, Key::Other(0x45), "w");
    refused(&mut sim, &[]); // (to the empty set that was sent while the row waited)
    refused(&mut sim, &["home"]);
    let says = words_at(&mut sim, HOME);
    assert!(says != fine, "Win+E is Windows' own, and the row says so");

    // Another row waits: no hotkey is registered meanwhile, and the answer to that is not news.
    click(&mut sim, 200.0, TOGGLE);
    let waiting = words_at(&mut sim, HOME);
    refused(&mut sim, &[]);
    assert!(words_at(&mut sim, HOME) == waiting);
    chord(&mut sim, Key::Escape, "");
    refused(&mut sim, &["home"]);
    point(&mut sim, 200.0, HOME);
    assert!(words_at(&mut sim, HOME) == says, "the set was registered again, with the same answer");

    // bound to something else, which is accepted: the line is gone, with the new shortcut
    click(&mut sim, 200.0, HOME);
    chord(&mut sim, Key::Other(0x48), "ca");
    assert!(words_at(&mut sim, HOME) == fine, "nothing is said about a combination that was not refused");
    refused(&mut sim, &[]);
    refused(&mut sim, &[]);
    assert!(words_at(&mut sim, HOME) == fine);
    assert_eq!(view(&mut sim).as_deref(), Some("settings"));
}

#[test]
fn alt_f4_and_ctrl_with_a_letter_are_not_taken_from_every_app() {
    let mut sim = shortcuts();
    click(&mut sim, 200.0, HOME);
    for (key, held) in [(Key::F(4), "a"), (Key::Other(0x43), "c"), (Key::Char('v'), "c")] {
        chord(&mut sim, key, held);
        assert_eq!(sim.app().config(), &Config::default(), "{key:?} with {held:?}");
    }
    chord(&mut sim, Key::F(9), "");
    assert_eq!(bound(&mut sim), [("home".to_string(), "F9".to_string())], "a bare function key is allowed");
    let says = words_at(&mut sim, HOME);
    click(&mut sim, 200.0, HOME);
    chord(&mut sim, Key::F(9), "ca");
    assert!(words_at(&mut sim, HOME) != says, "but the row says what it costs");
}

#[test]
fn a_press_that_cannot_be_a_shortcut_is_refused_and_the_row_goes_on_waiting() {
    let mut sim = shortcuts();
    click(&mut sim, 200.0, HOME);
    // a typed letter, as Windows sends it; then Space, Enter, Tab, a digit with Shift, a key without a name
    let presses = [(Key::Other(0x48), ""), (Key::Char('h'), ""), (Key::Space, ""), (Key::Enter, ""), (Key::Tab, "")];
    for (key, held) in presses.into_iter().chain([(Key::Other(0x37), "s"), (Key::Other(0xBA), "c")]) {
        chord(&mut sim, key, held);
        assert_eq!(sim.app().config(), &Config::default(), "{key:?}");
    }
    assert!(sim.commands().is_empty());
    chord(&mut sim, Key::Other(0x48), "ca");
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![spec("home", "Ctrl+Alt+H")])], "still waiting after all that");
}

/// Windows turns a registered combination into its action before any window sees a key
/// of it. So a row can read one only while none is registered, and the island has the
/// platform take them all away for as long as a row waits.
#[test]
fn while_a_row_waits_no_hotkey_is_registered_so_a_bound_combination_is_read_and_not_run() {
    let mut sim = shortcuts_bound(&[("toggle", "Ctrl+Alt+Space"), ("probe.poke", "Ctrl+Alt+P")]);
    click(&mut sim, 200.0, HOME);
    assert_eq!(sim.commands(), [Command::SetHotkeys(vec![])], "the click on the row takes them away");
    sim.run(2.0);
    assert!(sim.commands().is_empty(), "said once, however long the row waits");

    // Ctrl+Alt+Space, which opens and closes the island, therefore arrives as keys
    chord(&mut sim, Key::Space, "ca");
    assert_eq!(view(&mut sim).as_deref(), Some("settings"), "read, not run: Settings is still open");
    let moved = [("home", "Ctrl+Alt+Space"), ("probe.poke", "Ctrl+Alt+P")].map(|(action, combo)| (action.to_string(), combo.to_string()));
    assert_eq!(bound(&mut sim), moved, "and it is this row's now");
    let set = vec![spec("home", "Ctrl+Alt+Space"), spec("probe.poke", "Ctrl+Alt+P")];
    assert_eq!(sim.commands(), [Command::SetHotkeys(set)], "the wait is over: the new set is registered, in one message");
    assert!(!logged().iter().any(|line| line.contains("hotkey")), "no module heard of a hotkey");

    // registered again, the combination is an action again
    sim.send(SysEvent::Hotkey("home".into()));
    assert_eq!(view(&mut sim).as_deref(), Some("home"));
}

#[test]
fn escape_ends_the_wait_and_leaves_settings_open() {
    let mut sim = shortcuts_bound(&[("toggle", "Ctrl+Alt+Space")]);
    let toggle = [("toggle".to_string(), "Ctrl+Alt+Space".to_string())];
    // Escape alone, and with whatever is held: no shortcut has Escape in it
    for held in ["", "s", "ca"] {
        click(&mut sim, 200.0, HOME);
        assert_eq!(registered(&mut sim), [vec![]], "{held:?}: the row waits");
        chord(&mut sim, Key::Escape, held);
        assert_eq!(view(&mut sim).as_deref(), Some("settings"), "{held:?}: Escape went to the row, and Settings stays");
        assert_eq!(registered(&mut sim), [vec![spec("toggle", "Ctrl+Alt+Space")]], "{held:?}: the hotkeys are back");
        chord(&mut sim, Key::Other(0x4D), "ca");
        assert_eq!(bound(&mut sim), toggle, "{held:?}: nothing waits, and nothing was bound");
    }
    // with nothing waiting Escape is what it is in every view
    sim.key(Key::Escape);
    assert_eq!(view(&mut sim), None);
    assert!(sim.commands().is_empty());
}

#[test]
fn a_click_on_another_row_moves_the_wait_there() {
    let mut sim = shortcuts_bound(&[("toggle", "Ctrl+Alt+Space")]);
    click(&mut sim, 200.0, HOME);
    assert_eq!(registered(&mut sim), [vec![]]);
    click(&mut sim, 200.0, POKE);
    assert!(sim.commands().is_empty(), "a row still waits: nothing is registered in between");
    chord(&mut sim, Key::Other(0x4D), "ca");
    let both = [("probe.poke", "Ctrl+Alt+M"), ("toggle", "Ctrl+Alt+Space")];
    assert_eq!(bound(&mut sim), both.map(|(action, combo)| (action.to_string(), combo.to_string())));
    assert_eq!(registered(&mut sim), [both.map(|(action, combo)| spec(action, combo)).to_vec()]);
}

/// The user's hotkeys must never stay switched off: whatever ends a wait, with or without
/// the page hearing of it, brings them back, and no row waits when the page next shows.
#[test]
fn whatever_ends_the_wait_the_hotkeys_are_back_and_nothing_waits_next_time() {
    type End = fn(&mut Sim);
    let ask = |sim: &mut Sim, target: &str, cmd: &str, args: Value| assert!(sim.ipc(target, cmd, args).ok, "{target} {cmd}");
    let ends: [(&str, End); 13] = [
        // the page ends it
        ("a second click on the row", |sim| click(sim, 200.0, POKE)),
        ("a click on nothing in particular", |sim| click(sim, 200.0, POKE + 3.0 * ROW)),
        ("Escape", |sim| sim.key(Key::Escape)),
        ("another page", |sim| click(sim, tab(0).0, tab(0).1)),
        ("the way back to Home", |sim| click(sim, 23.0, 36.0)),
        ("its module switched off", |sim| drop(sim.ipc("shell", "module.enable", json!({ "id": "probe", "enabled": false })))),
        // another view takes the page's place
        ("Settings asked for again, as the tray's menu does", |sim| drop(sim.ipc("shell", "settings", Value::Null))),
        ("a module opening its view", |sim| drop(sim.ipc("probe", "open", Value::Null))),
        // the view closes while the row waits
        ("a request to close", |sim| drop(sim.ipc("shell", "close", Value::Null))),
        ("the tray icon, which toggles", |sim| drop(sim.ipc("shell", "toggle", Value::Null))),
        ("a click in another window", |sim| sim.send(SysEvent::Focus(false))),
        ("the lock screen", |sim| sim.send(SysEvent::Presence(PresenceState { locked: true, ..Default::default() }))),
        ("a fullscreen app", |sim| sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }))),
    ];
    let mut sim = shortcuts_bound(&[("toggle", "Ctrl+Alt+Space")]);
    // (none of this is about how things move: with quick fades there is far less to draw)
    ask(&mut sim, "shell", "config.set", json!({ "path": "appearance.reduce_motion", "value": true }));
    for (way, end) in ends {
        click(&mut sim, 200.0, POKE);
        assert_eq!(registered(&mut sim), [vec![]], "{way}: the row waits, and no hotkey is registered");
        end(&mut sim);
        sim.run(0.5);
        assert_eq!(registered(&mut sim), [vec![spec("toggle", "Ctrl+Alt+Space")]], "{way}: the hotkeys are back");

        // Settings again, from wherever that left the island: on Shortcuts no row waits
        sim.send(SysEvent::Presence(PresenceState::default()));
        ask(&mut sim, "shell", "module.enable", json!({ "id": "probe", "enabled": true }));
        ask(&mut sim, "shell", "close", Value::Null);
        sim.run(0.5);
        open_settings(&mut sim);
        click(&mut sim, tab(2).0, tab(2).1);
        chord(&mut sim, Key::Other(0x4D), "ca");
        assert_eq!(bound(&mut sim), [("toggle".to_string(), "Ctrl+Alt+Space".to_string())], "{way}: Ctrl+Alt+M binds nothing");
        assert!(registered(&mut sim).is_empty(), "{way}: and the hotkeys were left alone");
    }
}

/// Settings from the tray, over the pipe or by hover opens without the keyboard, so that it
/// never takes it from what the user is doing. The first press on the island asks for it,
/// and by the time a row is clicked the keys arrive.
#[test]
fn a_shortcut_binds_however_settings_was_opened() {
    type Open = fn(&mut Sim);
    // each way, and whether Settings has the keyboard as it arrives
    let opens: [(&str, Open, &str); 5] = [
        ("by hand: a right-click on the pill, then the gear", open_settings, "held"),
        (
            "by hand: a click on the pill, then the gear",
            |sim| {
                sim.click_pill();
                sim.run(0.8);
                click(sim, 420.0 - 28.0, 36.0);
            },
            "held",
        ),
        ("from the tray's menu, or with isle call shell settings", |sim| drop(sim.ipc("shell", "settings", Value::Null)), "none"),
        (
            "from the tray icon, which toggles, then the gear",
            |sim| {
                sim.ipc("shell", "toggle", Value::Null);
                sim.run(0.8);
                assert_eq!((view(sim).as_deref(), sim.state()["focus"].clone()), (Some("home"), json!("none")));
                click(sim, 420.0 - 28.0, 36.0);
            },
            "held",
        ),
        (
            "by resting on the pill with open on hover, then the gear",
            |sim| {
                assert!(sim.ipc("shell", "config.set", json!({ "path": "behavior.expand_on_hover", "value": true })).ok);
                let at = sim.pill_center();
                sim.move_to(at.x, at.y);
                sim.run(0.8);
                assert_eq!((view(sim).as_deref(), sim.state()["focus"].clone()), (Some("home"), json!("none")));
                click(sim, 420.0 - 28.0, 36.0);
            },
            "held",
        ),
    ];
    for (way, open, arrives) in opens {
        // (the clock and a stand-in with an action: neither has a view of its own, so the tray icon and hover open Home)
        let mut sim = Sim::new().with_modules(&[clock::new, standin::<1>]);
        sim.run(0.3);
        open(&mut sim);
        sim.run(0.8);
        assert_eq!((view(&mut sim).as_deref(), sim.state()["focus"].clone()), (Some("settings"), json!(arrives)), "{way}");
        click(&mut sim, tab(2).0, tab(2).1);
        assert_eq!(sim.state()["focus"], "held", "{way}: a press on the panel is the user's hand");
        sim.commands();
        // the stand-in's action is the first row of the second group, as the probe's is
        click(&mut sim, 200.0, POKE);
        chord(&mut sim, Key::Other(0x4D), "ca");
        assert_eq!(bound(&mut sim), [("sound.mute".to_string(), "Ctrl+Alt+M".to_string())], "{way}");
        assert_eq!(registered(&mut sim), [vec![spec("sound.mute", "Ctrl+Alt+M")]], "{way}");
        assert_eq!(view(&mut sim).as_deref(), Some("settings"), "{way}: and Settings is still there for the next one");
    }
}

/// Windows can refuse to hand the keyboard over. Then the row waits and no key reaches it;
/// the page is not told. What is certain is that the hotkeys do not stay off: Settings
/// without the keyboard closes 0.4 s after the pointer has left it, and they are back.
#[test]
fn a_row_that_waits_without_the_keyboard_gives_the_hotkeys_back_when_settings_closes() {
    let mut config = Config::default();
    config.hotkeys.insert("toggle".into(), "Ctrl+Alt+Space".into());
    let mut sim = Sim::new().with_modules(&[clock::new, standin::<1>]).with_config(config.clone());
    sim.grant_focus = false;
    sim.run(0.3);
    assert!(sim.ipc("shell", "settings", Value::Null).ok);
    sim.run(0.8);
    click(&mut sim, tab(2).0, tab(2).1);
    sim.commands();
    click(&mut sim, 200.0, POKE);
    assert_eq!(sim.state()["focus"], "wanted", "asked for with every press, and refused");
    assert_eq!(registered(&mut sim), [vec![]], "the row waits all the same");
    chord(&mut sim, Key::Other(0x4D), "ca");
    sim.run(10.0);
    assert_eq!((view(&mut sim).as_deref(), sim.app().config()), (Some("settings"), &config), "the keys went to another app; the pointer is still here");
    assert!(sim.commands().is_empty());
    sim.leave();
    sim.run(0.5);
    assert_eq!(view(&mut sim), None);
    assert_eq!(registered(&mut sim), [vec![spec("toggle", "Ctrl+Alt+Space")]]);
}

#[test]
fn only_the_actions_of_modules_that_are_on_are_listed() {
    let mut sim = shortcuts();
    sim.ipc("shell", "module.enable", json!({ "id": "probe", "enabled": false }));
    sim.run(0.3);
    click(&mut sim, 200.0, POKE);
    chord(&mut sim, Key::Other(0x50), "ca");
    assert!(sim.app().config().hotkeys.is_empty(), "there is no row where the probe's was");
    // its saved shortcut is not in the way of another action's
    let saved = json!({ "probe.poke": "alt + ctrl + p", "gone.away": "Ctrl+Alt+P", "other": "Ctrl+Alt+O" });
    assert!(sim.ipc("shell", "config.set", json!({ "path": "hotkeys", "value": saved })).ok);
    click(&mut sim, 200.0, HOME);
    chord(&mut sim, Key::Other(0x50), "ca");
    assert_eq!(bound(&mut sim), [("home".to_string(), "Ctrl+Alt+P".to_string()), ("other".to_string(), "Ctrl+Alt+O".to_string())]);
}

// ---- The keyboard ----

thread_local! {
    /// Where the keyboard's mark is in Home or Settings, as the last frame drew it: on which
    /// of the view's controls, counted in the order they are drawn, and how many there are.
    static MARK: Cell<(Option<usize>, usize)> = const { Cell::new((None, 0)) };
}

/// Has every frame of Home and of Settings say where the mark is, until the test is over.
fn marks() -> Scripted {
    view_script(|_, ui, _| MARK.set(ui.marked()))
}

/// A key as the island gets one. No key reaches a view that does not hold the keyboard:
/// the test says that this one does, in the island's own word for it, which is also what
/// `chord` goes by.
fn press(sim: &mut Sim, key: Key, held: &str) {
    assert_eq!(sim.state()["focus"], "held", "{key:?} would be another app's key");
    chord(sim, key, held);
}

/// The control the mark is on after this key.
fn mark_after(sim: &mut Sim, key: Key, held: &str) -> Option<usize> {
    press(sim, key, held);
    MARK.get().0
}

/// Tab once round the open view of the island's own, and Shift+Tab once back: every
/// control is marked once on the way, in the order they are drawn, and after the last
/// comes the first. Says how many controls there are.
fn round(sim: &mut Sim) -> usize {
    let (before, controls) = MARK.get();
    assert!(before.is_none() && controls > 0, "no mark before a key asks for one, in a view that has controls: {before:?} of {controls}");
    let mut walk = |held: &str| -> Vec<Option<usize>> { (0..=controls).map(|_| mark_after(sim, Key::Tab, held)).collect() };
    let forth: Vec<_> = (0..controls).chain([0]).map(Some).collect();
    assert_eq!(walk(""), forth, "Tab, once round and one more");
    let back: Vec<_> = (0..controls).rev().chain([controls - 1]).map(Some).collect();
    assert_eq!(walk("s"), back, "Shift+Tab, from the first");
    assert_eq!(MARK.get().1, controls, "the mark adds no control and takes none away");
    controls
}

#[test]
fn tab_goes_round_home_as_it_is_read_and_space_opens_the_marked_tile() {
    let _marks = marks();
    // one column, both columns, one column: the third tile moves up beside the first, and has a slider in it
    let mut sim = Sim::new().with_modules(&[clock::new, standin::<1>, standin::<0>, demo::new]);
    sim.enable("demo");
    assert!(sim.ipc("demo", "tile", json!({ "span": 1 })).ok);
    sim.run(0.5);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(1.0);
    assert_eq!(round(&mut sim), 5, "the gear, a tile, the slider in the tile beside it and that tile, the tile below");
    // The round ended on the last. One back is the tile that moved up: Tab goes by rows, as the eye does.
    assert_eq!(mark_after(&mut sim, Key::Tab, "s"), Some(3));
    press(&mut sim, Key::Space, "");
    assert_eq!(view(&mut sim).as_deref(), Some("demo"), "Space on a tile is a click on it");

    // the mark went with the view: Home opens again without one, and Tab begins at the gear
    press(&mut sim, Key::Escape, "");
    sim.run(0.6);
    sim.right_click(at.x, at.y);
    sim.run(1.0);
    assert_eq!((view(&mut sim).as_deref(), MARK.get()), (Some("home"), (None, 5)));
    assert_eq!(mark_after(&mut sim, Key::Tab, ""), Some(0));
    press(&mut sim, Key::Enter, "");
    assert_eq!(view(&mut sim).as_deref(), Some("settings"), "Enter on the gear");
    assert_eq!(MARK.get().0, None, "and no mark comes along to Settings");
}

#[test]
fn tab_brings_a_tile_below_the_fold_into_sight() {
    let mut sim = Sim::new().with_modules(TWELVE);
    sim.run(0.5);
    let at = sim.pill_center();
    sim.right_click(at.x, at.y);
    sim.run(1.0);
    assert_eq!(sim.tile_center("privacy"), None, "the last tile, two rows below what Home shows");
    // from nowhere Shift+Tab goes to the last control
    press(&mut sim, Key::Tab, "s");
    sim.run(0.6);
    assert!(sim.tile_center("privacy").is_some(), "the grid came up with the mark");
    press(&mut sim, Key::Enter, "");
    assert_eq!(view(&mut sim).as_deref(), Some("privacy"));
}

#[test]
fn in_a_modules_view_the_mark_presses_its_controls_and_what_is_typed_stays_the_modules() {
    let mut sim = probes();
    sim.run(0.5);
    sim.click_pill();
    sim.run(1.0);
    assert_eq!(view(&mut sim).as_deref(), Some("probe"));
    logged();
    // nothing is marked: Enter and Space are keys like any other, and the module reads them
    for key in [Key::Enter, Key::Space, Key::Char('b')] {
        press(&mut sim, key, "");
    }
    assert_eq!(logged(), ["key Enter", "key Space", "key Char('b')"]);
    // Tab is never the module's. It marks the view's first control, the button that pokes.
    press(&mut sim, Key::Tab, "");
    assert!(logged().is_empty());
    for key in [Key::Enter, Key::Space, Key::Char('b')] {
        press(&mut sim, key, "");
    }
    assert_eq!(logged(), ["poked in view probe", "poked in view probe", "key Char('b')"], "Enter and Space press it and are not typed");
    press(&mut sim, Key::Tab, "");
    press(&mut sim, Key::Enter, "");
    assert_eq!(logged(), ["file clicked"], "the next control, a tile");

    // a press of the mouse takes the mark away: Enter is typed again
    let panel = glass(&mut sim, "glass");
    sim.click(panel.center().x, panel.y + 40.0);
    sim.run(0.1);
    press(&mut sim, Key::Enter, "");
    assert_eq!(logged(), ["poked in view probe", "key Enter"]);

    // The last control closes the view. Opened again it has the same controls and no mark:
    // the Enter that closed it would close it again.
    press(&mut sim, Key::Tab, "s");
    press(&mut sim, Key::Enter, "");
    assert_eq!(view(&mut sim), None);
    sim.run(0.6);
    sim.click_pill();
    sim.run(1.0);
    logged();
    press(&mut sim, Key::Enter, "");
    assert_eq!((view(&mut sim).as_deref(), logged()), (Some("probe"), vec!["key Enter".to_string()]));
}

#[test]
fn tab_goes_round_every_page_of_settings() {
    let _marks = marks();
    // (with a folder for its data About has a button; nothing is written there)
    let folder = std::env::temp_dir().join(format!("isle-views-keyboard-{}", std::process::id()));
    let mut sim = Sim::new().with_modules(&[clock::new, standin::<0>, standin::<4>]).with_env(Env { data_dir: Some(folder), ..Env::default() });
    sim.run(0.3);
    open_settings(&mut sim);
    // General: the chevron and the four tabs, as on every page, then every choice, the slider and every switch of its rows
    assert!(round(&mut sim) >= 5 + 22, "also the rows below the fold");
    // Each page is begun with a click on its tab, and a press of the mouse takes the mark away.
    // Modules: two rows that open options, a switch each, and the switch of a module without options.
    // Shortcuts: the island's two actions and the three of a stand-in. About: its button.
    for (page, controls) in [(1, 5 + 5), (2, 5 + 5), (3, 5 + 1)] {
        click(&mut sim, tab(page).0, tab(page).1);
        assert_eq!(round(&mut sim), controls, "page {page}");
    }
    sim.run(2.0);
    assert!(!sim.update().redraw && !sim.update().animating, "the mark keeps nothing awake: {:?}", sim.update());

    // Enter on a module's row opens its options under it, and they are more stops on the way
    click(&mut sim, tab(1).0, tab(1).1);
    (0..6).for_each(|_| press(&mut sim, Key::Tab, ""));
    press(&mut sim, Key::Enter, "");
    assert_eq!(MARK.get(), (Some(5), 5 + 5 + 4), "the clock's: a choice of two and two switches");
    // past its switch to the second choice, 24-hour
    (0..3).for_each(|_| press(&mut sim, Key::Tab, ""));
    press(&mut sim, Key::Space, "");
    assert_eq!(get(&mut sim, "modules.clock.format"), "24h");
    // round by the end of the list, the chevron and the tabs to the row again: Enter closes what it opened
    (0..11).for_each(|_| press(&mut sim, Key::Tab, ""));
    press(&mut sim, Key::Enter, "");
    assert_eq!(MARK.get(), (Some(5), 5 + 5));
}

#[test]
fn enter_and_space_flip_the_marked_switch_of_a_row_that_tab_brought_into_sight() {
    let mut sim = settings(&[clock::new]);
    let lines = general_lines();
    // From nowhere Shift+Tab goes to the last control, the switch of Start with Windows at
    // the page's end, and the page goes there with it. One back is Reduce motion.
    press(&mut sim, Key::Tab, "s");
    press(&mut sim, Key::Tab, "s");
    let end = tops(&lines).1 - (SIZE.h - THEME.pad_panel - TOP);
    let y = row_y(&lines, |row| *row == Setting::ReduceMotion) - end;
    assert!(!shows_on(&mut sim, y));
    press(&mut sim, Key::Enter, "");
    assert_eq!(get(&mut sim, "appearance.reduce_motion"), true);
    assert!(shows_on(&mut sim, y), "and the switch is in sight: it shows on");
    press(&mut sim, Key::Space, "");
    assert_eq!(get(&mut sim, "appearance.reduce_motion"), false);
    assert!(!shows_on(&mut sim, y));
    // one on is the last switch again, which asks the platform
    sim.commands();
    press(&mut sim, Key::Tab, "");
    press(&mut sim, Key::Enter, "");
    assert_eq!(sim.commands(), [Command::SetAutostart(true)]);
}

#[test]
fn the_arrows_move_the_marked_opacity_slider_step_by_step_and_home_and_end_to_its_ends() {
    let mut sim = settings(&[clock::new]);
    // the chevron, four tabs, three choices of When idle, five of Size: the slider is the fourteenth
    (0..14).for_each(|_| press(&mut sim, Key::Tab, ""));
    sim.commands();
    for key in [Key::Left, Key::Left, Key::Right, Key::Home, Key::End] {
        press(&mut sim, key, "");
    }
    let said = [95, 90, 95, 40, 100].map(|percent| Command::SetOpacity(percent as f32 / 100.0));
    assert_eq!(sim.commands(), said, "a step of the setting for each arrow, then both ends");
    assert_eq!(sim.app().config(), &Config::default(), "back at 100%, and nothing else was touched");
    // Enter and Space are nothing to a slider, and the keys of the mark are not typed into the page
    press(&mut sim, Key::Enter, "");
    press(&mut sim, Key::Space, "");
    assert!(sim.commands().is_empty() && view(&mut sim).as_deref() == Some("settings"));
}

#[test]
fn a_row_of_shortcuts_waits_at_enter_and_then_every_key_is_its_to_read() {
    let _marks = marks();
    let mut sim = shortcuts_bound(&[("home", "Ctrl+Alt+H")]);
    let home = ("home".to_string(), "Ctrl+Alt+H".to_string());
    // the chevron, the four tabs, then the rows: the first is the action that opens and closes the island
    (0..6).for_each(|_| press(&mut sim, Key::Tab, ""));
    assert_eq!(MARK.get(), (Some(5), 5 + 3));
    press(&mut sim, Key::Enter, "");
    assert_eq!(registered(&mut sim), [vec![]], "Enter on the row is a click on it: it waits, and no hotkey is registered meanwhile");
    // While it waits the keys of the mark are keys like any other: read by the row, refused
    // as shortcuts, and they neither move the mark nor press what it is on.
    for (key, held) in [(Key::Tab, ""), (Key::Enter, ""), (Key::Space, ""), (Key::Right, ""), (Key::Home, ""), (Key::Tab, "s")] {
        press(&mut sim, key, held);
        assert_eq!((MARK.get().0, bound(&mut sim)), (Some(5), vec![home.clone()]), "{key:?} with {held:?}");
    }
    assert!(sim.commands().is_empty(), "the row still waits");
    press(&mut sim, Key::Tab, "ca");
    assert_eq!(bound(&mut sim), [home, ("toggle".to_string(), "Ctrl+Alt+Tab".to_string())], "with Ctrl and Alt it is a combination like any other");
    let both = vec![spec("home", "Ctrl+Alt+H"), spec("toggle", "Ctrl+Alt+Tab")];
    assert_eq!(registered(&mut sim), [both.clone()]);

    // the wait is over and the mark is where it was: Tab goes on from there
    assert_eq!(mark_after(&mut sim, Key::Tab, ""), Some(6));
    // Escape ends a wait that Enter began and leaves Settings open; the next one closes it
    press(&mut sim, Key::Enter, "");
    assert_eq!(registered(&mut sim), [vec![]]);
    press(&mut sim, Key::Escape, "");
    assert_eq!((view(&mut sim).as_deref(), registered(&mut sim)), (Some("settings"), vec![both]));
    assert_eq!(MARK.get().0, Some(6));
    press(&mut sim, Key::Escape, "");
    assert_eq!(view(&mut sim), None);
    assert!(!logged().iter().any(|line| line.contains("key")), "no key reached a module");
}

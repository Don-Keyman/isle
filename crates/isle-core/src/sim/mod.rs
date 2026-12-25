//! Headless simulator: scripted events in, PNG frames out.
//!
//! A [`Sim`] is the whole island with a pretend platform around it: a display like the
//! reference PC's, a clock that moves only when told to, and the same loop the Windows
//! shell runs (events, `update`, `render` when asked, commands). Tests drive it and look
//! at state; scenarios drive it and take pictures:
//!
//! ```
//! use isle_core::sim::Sim;
//! use serde_json::json;
//!
//! let mut sim = Sim::new().with_modules(&[isle_core::modules::demo::new]); // Sim::new() alone: every module
//! sim.enable("demo");
//! sim.ipc("demo", "start", json!({ "key": "a", "title": "Copying", "progress": 0.4 }));
//! sim.run(1.0);                              // one second, in 60 steps
//! sim.snap("a copy at 40%");                 // a picture for the contact sheet
//! assert_eq!(sim.state()["owner"]["module"], "demo");
//! sim.click_pill();
//! sim.sequence("opening", 0.5, 4);           // four pictures over half a second
//! ```
//!
//! `isle-sim <scenario|all> <out dir>` runs the scenarios in `scenarios` (the island's own
//! and every module's) and writes one contact sheet each; `isle-sim list` names them.
//! `isle-sim film <clip> <out dir>` runs one of `clips` and writes its pictures as frames.

pub mod clips;
pub mod scenarios;

/// A scripted run: it drives the simulator and takes pictures with `snap` and `sequence`.
pub type Scenario = fn(&mut Sim);

use crate::app::{App, Env, Update, WallClock};
use crate::color::Color;
use crate::config::Config;
use crate::geom::{rect, vec2, RectI, Vec2};
use crate::gfx::{Canvas, Gfx, Surface};
use crate::ipc::{Request, Response};
use crate::modules::{Module, REGISTRY};
use crate::sys::*;
use serde_json::{json, Value};
use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant};

/// The simulator's wall clock starts on 2026-12-24 at 09:41:00 in a place six hours
/// behind UTC, and moves with [`Sim::run`] (and across a [`Sim::restart`]).
pub const START: WallClock = WallClock { unix_secs: 1_798_126_860.0, utc_offset_secs: -6 * 3600 };

thread_local! {
    /// `Env::wall` is a plain function, so the clock it reads lives here: one per thread,
    /// set by whichever simulator is stepping.
    static WALL: Cell<f64> = const { Cell::new(START.unix_secs) };
}

fn wall() -> WallClock {
    WallClock { unix_secs: WALL.get(), ..START }
}

/// The reference PC's display: 2560x1440 at 100%, a 48 px taskbar on the top edge with its icons at the left.
pub fn reference() -> DisplayInfo {
    let monitor = RectI { x: 0, y: 0, w: 2560, h: 1440 };
    let taskbar = Taskbar { edge: Edge::Top, rect: RectI { h: 48, ..monitor }, centered: false, auto_hide: false };
    DisplayInfo { scale: 1.0, monitor, work: RectI { y: 48, h: 1440 - 48, ..monitor }, taskbar: Some(taskbar), refresh_hz: 165.0 }
}

/// One frame as the island rendered it.
#[derive(Clone)]
pub struct Shot {
    pub label: String,
    /// The glass alone, and its shadow: premultiplied RGBA8, `width * height * 4` bytes each.
    pub rgba: Vec<u8>,
    pub shadow: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Top-left corner in physical pixels relative to the monitor.
    pub origin: (i32, i32),
}

impl Shot {
    /// Alpha of the glass picture at a point on the monitor (0 outside the frame).
    pub fn alpha_at(&self, x: i32, y: i32) -> u8 {
        let (x, y) = (x - self.origin.0, y - self.origin.1);
        let inside = x >= 0 && y >= 0 && x < self.width as i32 && y < self.height as i32;
        if inside {
            self.rgba[(y as usize * self.width as usize + x as usize) * 4 + 3]
        } else {
            0
        }
    }
}

pub struct Sim {
    app: App,
    /// What the island is started with, each time it is started.
    modules: &'static [fn() -> Box<dyn Module>],
    env: Env,
    config: Config,
    /// Seconds since the island started, and the wall clock (Unix seconds) at that moment.
    now: f64,
    started: f64,
    display: DisplayInfo,
    /// What the last `update` said.
    update: Update,
    /// The island owes a frame (it asked for one while it was hidden).
    stale: bool,
    /// The last frame rendered, while the island is on screen.
    frame: Option<Shot>,
    /// Where Home put its tiles in that frame: module id and the middle of the tile, in
    /// physical pixels on the monitor.
    tiles: Vec<(&'static str, Vec2)>,
    focused: bool,
    /// Whether the platform hands the keyboard over when the island asks. Windows can
    /// refuse; set this to false to play that.
    pub grant_focus: bool,
    /// The modifier keys that are down while the pointer does what it is told next.
    pub held: Modifiers,
    commands: Vec<Command>,
    replies: Vec<(u64, Response)>,
    calls: u64,
    shots: Vec<Shot>,
    /// Columns of the contact sheet the scenario runner writes. Scenarios may change it.
    pub columns: usize,
    /// How long `update` and `render` took together, for every frame rendered.
    pub frame_times: Vec<Duration>,
}

impl Default for Sim {
    fn default() -> Sim {
        Sim::new()
    }
}

impl Sim {
    /// The island with default settings (kept in memory) on a display like the target
    /// PC's, already through its first update.
    pub fn new() -> Sim {
        let env = Env { wall, ..Env::default() };
        let mut sim = Sim {
            app: App::new(Config::default(), env.clone()),
            modules: REGISTRY,
            env,
            config: Config::default(),
            now: 0.0,
            started: START.unix_secs,
            display: reference(),
            update: Update::default(),
            stale: false,
            frame: None,
            tiles: Vec::new(),
            focused: false,
            grant_focus: true,
            held: Modifiers::default(),
            commands: Vec::new(),
            replies: Vec::new(),
            calls: 0,
            shots: Vec::new(),
            columns: 4,
            frame_times: Vec::new(),
        };
        sim.boot();
        sim
    }

    /// Starts over with these settings.
    pub fn with_config(mut self, config: Config) -> Sim {
        self.config = config;
        self.restart(0.0);
        self
    }

    /// Starts over with settings and state that live in files, as on the real machine:
    /// `config_path` is read now and at every restart, and written when the settings
    /// change; `data_dir` is where modules keep what must outlive a restart.
    pub fn with_env(mut self, env: Env) -> Sim {
        self.env = Env { wall, ..env };
        self.restart(0.0);
        self
    }

    /// Starts over with only these modules: for tests of one module that should not
    /// depend on what the others do. `Sim::new().with_modules(&[new])`, say.
    pub fn with_modules(mut self, modules: &'static [fn() -> Box<dyn Module>]) -> Sim {
        self.modules = modules;
        self.restart(0.0);
        self
    }

    /// Quits the island and starts it again `downtime` seconds later: a new process
    /// (its clock at 0 again, every module new) on the same files, with the wall clock
    /// that much further on. For what must survive a restart. The pictures taken so far
    /// are kept.
    pub fn restart(&mut self, downtime: f64) {
        self.started += self.now + downtime;
        if let Some(path) = &self.env.config_path {
            self.config = Config::load(path);
        }
        self.app = App::with_modules(self.config.clone(), self.env.clone(), self.modules);
        self.boot();
    }

    /// Changes the display (also mid-run: it is one `SysEvent::Display`).
    pub fn with_display(mut self, display: DisplayInfo) -> Sim {
        self.display = display;
        self.send(SysEvent::Display(display));
        self
    }

    fn boot(&mut self) {
        (self.now, self.stale, self.frame, self.focused) = (0.0, false, None, false);
        (self.commands, self.replies) = (Vec::new(), Vec::new());
        self.app.handle(SysEvent::Display(self.display));
        self.step(0.0);
    }

    /// One turn of the platform's loop, `dt` seconds after the last.
    fn step(&mut self, dt: f64) {
        self.now += dt;
        WALL.set(self.started + self.now);
        let began = Instant::now();
        let update = self.app.update(self.now);
        self.stale |= update.redraw;
        if update.visible && self.stale {
            crate::shell::views::tiles_drawn(); // (only this frame's count: any noted before it are dropped)
            let frame = self.app.render();
            self.frame_times.push(began.elapsed());
            self.frame = Some(Shot {
                label: String::new(),
                rgba: frame.rgba.to_vec(),
                shadow: frame.shadow.map_or_else(|| vec![0; frame.rgba.len()], <[u8]>::to_vec),
                width: frame.width,
                height: frame.height,
                origin: frame.origin,
            });
            self.tiles = crate::shell::views::tiles_drawn();
            self.stale = false;
        } else if !update.visible {
            self.frame = None;
        }
        for command in self.app.take_commands() {
            match command {
                Command::IpcReply { call, response } => self.replies.push((call, response)),
                other => self.commands.push(other),
            }
        }
        // The platform's part in focus: it hands the keyboard over when asked (unless told
        // to refuse), and takes it back when the island no longer wants it.
        let focused = update.wants_focus && (self.focused || self.grant_focus);
        if focused != self.focused {
            self.focused = focused;
            self.app.handle(SysEvent::Focus(focused));
        }
        self.update = update;
    }

    /// Delivers an event, as a provider or the window would. It is delivered as given: a
    /// `SysEvent::Key` arrives even while no view holds the keyboard, which the window
    /// would not do. For keys, [`key`](Self::key) plays by the window's rule.
    pub fn send(&mut self, event: SysEvent) {
        self.app.handle(event);
        self.step(0.0);
    }

    /// A request over the pipe, and its answer: `sim.ipc("demo", "start", json!({ .. }))`.
    pub fn ipc(&mut self, target: &str, cmd: &str, args: Value) -> Response {
        self.calls += 1;
        let call = self.calls;
        self.send(SysEvent::Ipc(IpcCall { call, request: Request::new(target, cmd, args) }));
        let reply = self.replies.iter().position(|(id, _)| *id == call).map(|at| self.replies.remove(at).1);
        reply.unwrap_or_else(|| Response::err("the island did not answer"))
    }

    /// Switches a module on (the ones that are off by default, `demo` among them).
    pub fn enable(&mut self, module: &str) {
        let answer = self.ipc("shell", "module.enable", json!({ "id": module, "enabled": true }));
        assert!(answer.ok, "cannot switch {module} on: {answer:?}");
    }

    /// Lets `secs` pass in steps of 1/60 s, updating and rendering as the real loop would.
    pub fn run(&mut self, secs: f64) {
        for _ in 0..(secs * 60.0).round() as u64 {
            self.step(1.0 / 60.0);
        }
    }

    /// One step of any length: for tests about what happens at an exact time.
    pub fn advance(&mut self, secs: f64) {
        self.step(secs);
    }

    /// Keeps a picture of the island as it is now, for the contact sheet.
    pub fn snap(&mut self, label: &str) {
        let empty = Shot { label: String::new(), rgba: Vec::new(), shadow: Vec::new(), width: 0, height: 0, origin: (0, 0) };
        self.shots.push(Shot { label: label.into(), ..self.frame.clone().unwrap_or(empty) });
    }

    /// Lets `secs` pass and takes `n` evenly spaced pictures on the way: an animation as a strip.
    pub fn sequence(&mut self, label: &str, secs: f64, n: usize) {
        for i in 1..=n {
            self.run(secs / n as f64);
            self.snap(&format!("{label} {i}/{n}"));
        }
    }

    fn pointer(&mut self, kind: PointerKind, x: f32, y: f32) {
        self.send(SysEvent::Pointer(PointerEvent { kind, pos: vec2(x, y), mods: self.held }));
    }

    /// Moves the pointer to a point on the monitor, in physical pixels.
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.pointer(PointerKind::Move, x, y);
    }

    /// The pointer leaves the island's window.
    pub fn leave(&mut self) {
        self.pointer(PointerKind::Leave, 0.0, 0.0);
    }

    /// Presses a button at a point, without releasing it.
    pub fn press(&mut self, x: f32, y: f32) {
        self.move_to(x, y);
        self.pointer(PointerKind::Down(Button::Left), x, y);
    }

    /// Releases the left button at a point.
    pub fn release(&mut self, x: f32, y: f32) {
        self.pointer(PointerKind::Up(Button::Left), x, y);
    }

    /// A left click: move there, press, release a frame later.
    pub fn click(&mut self, x: f32, y: f32) {
        self.press(x, y);
        self.run(1.0 / 60.0);
        self.release(x, y);
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        self.move_to(x, y);
        self.pointer(PointerKind::Down(Button::Right), x, y);
        self.run(1.0 / 60.0);
        self.pointer(PointerKind::Up(Button::Right), x, y);
    }

    /// Turns the wheel `dy` notches at a point (positive = away from the user).
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        self.move_to(x, y);
        self.pointer(PointerKind::Wheel { dx: 0.0, dy }, x, y);
    }

    /// A key press and release. As on Windows, a key reaches the island only while it has
    /// the keyboard, which is while a view holds it (`state()["focus"]` is `"held"`, as in
    /// a view opened by a click on the island). At any other time the key belongs to
    /// whatever else the user is working in, and this does nothing.
    pub fn key(&mut self, key: Key) {
        for down in [true, false] {
            // (asked each time: the press may have closed the view, and the keyboard gone with it)
            if self.focused {
                self.send(SysEvent::Key(KeyEvent { key, down, repeat: false, mods: Modifiers::default() }));
            }
        }
    }

    /// The middle of the pill (or of the open panel), in physical pixels on the monitor.
    pub fn pill_center(&mut self) -> Vec2 {
        let state = self.state();
        let of = |name: &str| state["glass"][name].as_f64().unwrap_or(0.0) as f32;
        vec2(of("x") + of("w") / 2.0, of("y") + of("h") / 2.0)
    }

    /// Clicks the middle of the pill.
    pub fn click_pill(&mut self) {
        let at = self.pill_center();
        self.click(at.x, at.y);
    }

    /// The middle of a module's tile on Home, in physical pixels on the monitor, taken from
    /// where Home drew the tile in the last frame: a test that uses this does not depend on
    /// Home's layout or on which other modules have tiles. None unless Home is open and
    /// that spot can be clicked: not for a module that is off or has no tile, not where the
    /// tile is scrolled out of the panel, and not while the glass is still growing toward
    /// it (let Home open first: `sim.run(1.0)`).
    pub fn tile_center(&self, module_id: &str) -> Option<Vec2> {
        let at = self.tiles.iter().find(|(id, _)| *id == module_id)?.1;
        self.app.hit_test(at).then_some(at)
    }

    /// Clicks the middle of a module's tile on Home. False, and no click, where
    /// [`tile_center`](Self::tile_center) has none.
    pub fn click_tile(&mut self, module_id: &str) -> bool {
        let at = self.tile_center(module_id);
        at.map(|at| self.click(at.x, at.y)).is_some()
    }

    /// The commands the island has issued since the last call (answers to `ipc` aside).
    pub fn commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    /// What `isle call shell state` would print: who owns the pill, where the glass is, and so on.
    pub fn state(&mut self) -> Value {
        self.ipc("shell", "state", Value::Null).data
    }

    /// What the last update told the platform.
    pub fn update(&self) -> Update {
        self.update
    }

    /// The last frame the island rendered; None while it is off screen.
    pub fn frame(&self) -> Option<&Shot> {
        self.frame.as_ref()
    }

    /// The simulated time: seconds since the island started.
    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn app(&mut self) -> &mut App {
        &mut self.app
    }

    /// The pictures taken so far with their labels: each in a cell of the same size, cut
    /// around the island so that it stays put from cell to cell, glass over shadow.
    fn cells(&self) -> impl Iterator<Item = (String, Surface)> + '_ {
        let taken = self.shots.iter().filter(|shot| shot.width > 0);
        let x0 = taken.clone().map(|shot| shot.origin.0).min().unwrap_or(0);
        let y0 = taken.clone().map(|shot| shot.origin.1).min().unwrap_or(0);
        let x1 = taken.clone().map(|shot| shot.origin.0 + shot.width as i32).max().unwrap_or(1);
        let y1 = taken.map(|shot| shot.origin.1 + shot.height as i32).max().unwrap_or(1);
        let (wide, tall) = ((x1 - x0).max(1) as usize, (y1 - y0).max(1) as usize);
        self.shots.iter().map(move |shot| {
            let mut cell = Surface::new(wide as u32, tall as u32);
            let (left, top, width) = ((shot.origin.0 - x0) as usize, (shot.origin.1 - y0) as usize, shot.width as usize);
            let rows = cell.data_mut().chunks_exact_mut(wide * 4).skip(top);
            let pictures = shot.rgba.chunks_exact(width.max(1) * 4).zip(shot.shadow.chunks_exact(width.max(1) * 4));
            for (row, (glass, shadow)) in rows.zip(pictures) {
                for ((to, over), under) in row[left * 4..].chunks_exact_mut(4).zip(glass.chunks_exact(4)).zip(shadow.chunks_exact(4)) {
                    let keep = 255 - over[3] as u32;
                    for i in 0..4 {
                        to[i] = (over[i] as u32 + (under[i] as u32 * keep + 127) / 255).min(255) as u8;
                    }
                }
            }
            (shot.label.clone(), cell)
        })
    }

    /// Writes the pictures taken so far as one contact sheet.
    pub fn sheet(&mut self, path: &Path, columns: usize) -> std::io::Result<()> {
        let cells: Vec<(String, Surface)> = self.cells().collect();
        let frames: Vec<(String, &Surface)> = cells.iter().map(|(label, cell)| (label.clone(), cell)).collect();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Gfx::new().contact_sheet(&frames, columns).save_png(path)
    }

    /// Writes the pictures taken so far as the frames of a clip, `0001.png` and so on in
    /// `dir`, and says how many there are. Each is one cell of a contact sheet without its
    /// label: the island on a desktop that is light on the left half and dark on the right.
    pub fn film(&self, dir: &Path) -> std::io::Result<usize> {
        // shortcut: the surround and the two colors are written out here as they are in
        // `Gfx::contact_sheet`; give the two one desktop to draw on if it is ever to change.
        const PAD: u32 = 16;
        std::fs::create_dir_all(dir)?;
        let (mut gfx, mut frame, mut count) = (Gfx::new(), Surface::default(), 0);
        for (_, cell) in self.cells() {
            let (wide, tall) = (cell.width() + 2 * PAD, cell.height() + 2 * PAD);
            frame.resize(wide, tall);
            let mut canvas = Canvas::new(&mut gfx, &mut frame, 1.0);
            let (light, dark) = rect(0.0, 0.0, wide as f32, tall as f32).split_left((wide / 2) as f32);
            canvas.fill_rect(light, Color::hex(0xE6E9EE));
            canvas.fill_rect(dark, Color::hex(0x202020));
            canvas.surface(&cell, vec2(PAD as f32, PAD as f32));
            count += 1;
            frame.save_png(&dir.join(format!("{count:04}.png")))?;
        }
        Ok(count)
    }
}

/// What is logged at warn level or worse, counted per thread, so that a test can say that
/// what it did went without complaint. (The rasterizer, for one, warns about every shape
/// it is given and cannot fill: at 165 frames a second that fills a log.)
#[cfg(test)]
pub(crate) mod complaints {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static COUNT: Cell<usize> = const { Cell::new(0) };
        static LAST: RefCell<String> = const { RefCell::new(String::new()) };
    }

    struct Counter;

    impl log::Log for Counter {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Warn
        }

        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                COUNT.set(COUNT.get() + 1);
                LAST.set(record.args().to_string());
            }
        }

        fn flush(&self) {}
    }

    /// This thread's count so far. The first call starts the counting.
    pub fn count() -> usize {
        log::set_logger(&Counter).ok(); // (an error means it is set already)
        log::set_max_level(log::LevelFilter::Warn);
        COUNT.get()
    }

    /// What this thread's last complaint said.
    pub fn last() -> String {
        LAST.with_borrow(String::clone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::clock;

    #[test]
    fn the_wall_clock_moves_with_the_simulation_and_through_a_restart() {
        let mut sim = Sim::new().with_modules(&[clock::new]);
        assert_eq!((sim.now(), wall()), (0.0, START));
        sim.run(30.0);
        assert!((sim.now() - 30.0).abs() < 1e-9 && (wall().unix_secs - START.unix_secs - 30.0).abs() < 1e-6);
        // a new process two minutes later: its own clock starts over, the wall clock does not
        sim.restart(120.0);
        assert_eq!(sim.now(), 0.0);
        assert!((wall().unix_secs - START.unix_secs - 150.0).abs() < 1e-6);
        assert!((sim.update().next_wake.unwrap() - 30.0).abs() < 1e-6, "9:43:30: the clock's next minute is 30 s off");
        assert_eq!(sim.state()["owner"]["module"], "clock", "with the same modules as before");
    }

    /// A test that types into a view which could not hear it on Windows must not pass here.
    #[test]
    fn keys_arrive_only_while_a_view_holds_the_keyboard() {
        let mut sim = Sim::new().with_modules(&[clock::new]);
        let view = |sim: &mut Sim| sim.state()["view"].clone();
        // opened over the pipe, a view does not ask for the keyboard: Escape goes elsewhere
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.5);
        assert_eq!((view(&mut sim), sim.state()["focus"].clone()), (json!("home"), json!("none")));
        sim.key(Key::Escape);
        assert_eq!(view(&mut sim), "home");
        sim.ipc("shell", "close", Value::Null);
        sim.run(1.0);
        // opened by a click it has the keyboard from that moment, and Escape closes it
        sim.click_pill();
        sim.key(Key::Escape);
        assert_eq!(view(&mut sim), Value::Null);
        sim.run(1.0);
        // asked for and refused, as Windows can: no key either
        sim.grant_focus = false;
        sim.click_pill();
        assert_eq!((view(&mut sim), sim.state()["focus"].clone()), (json!("home"), json!("wanted")));
        sim.key(Key::Escape);
        assert_eq!(view(&mut sim), "home");
    }

    #[test]
    fn a_tile_is_found_and_clicked_where_home_has_put_it() {
        use crate::modules::{demo, ModuleMeta, TileSpan};
        static META: ModuleMeta =
            ModuleMeta { id: "tiled", name: "Tiled", about: "For the tests.", icon: crate::gfx::Icon::Circle, default_enabled: true, hidden: false, options: &[] };
        /// A module that is a tile, and a view which a click on the tile opens.
        struct Tiled;
        impl Module for Tiled {
            fn meta(&self) -> &'static ModuleMeta {
                &META
            }
            fn tile(&self) -> Option<TileSpan> {
                Some(TileSpan::One)
            }
            fn draw_tile(&mut self, ui: &mut crate::ui::Ui) {
                let rect = ui.rect();
                if ui.tile("tile", rect).clicked {
                    ui.open("");
                }
            }
        }
        let mut sim = Sim::new().with_modules(&[clock::new, || Box::new(Tiled), demo::new]);
        sim.run(0.5);
        assert_eq!(sim.tile_center("tiled"), None, "Home is not open");
        assert!(!sim.click_tile("tiled"));
        assert_eq!(sim.state()["view"], Value::Null, "and nothing was clicked");

        sim.ipc("shell", "home", Value::Null);
        sim.run(3.0 / 60.0);
        assert_eq!(sim.state()["view"], "home");
        assert_eq!(sim.tile_center("tiled"), None, "Home is being drawn, but the glass is still growing: where the tile will be is not on it yet");
        assert!(!sim.click_tile("tiled"));
        sim.run(1.0);
        // Where it is is Home's business. What a test can count on: it is on the glass, and a click there is a click on the tile.
        let at = sim.tile_center("tiled").expect("the tile");
        let state = sim.state();
        let glass = |side: &str| state["glass"][side].as_f64().unwrap() as f32;
        assert!(at.x > glass("x") && at.x < glass("x") + glass("w") && at.y > glass("y") && at.y < glass("y") + glass("h"), "{at:?} in {}", state["glass"]);
        let none = [sim.tile_center("clock"), sim.tile_center("demo"), sim.tile_center("nope")];
        assert_eq!(none, [None; 3], "a module without a tile, a module that is off, and no module at all");
        // another module's tile appears: each is found at its own place
        sim.enable("demo");
        assert!(sim.ipc("demo", "tile", json!({ "span": 2 })).ok);
        sim.run(0.5);
        let other = sim.tile_center("demo").expect("the demo module's tile");
        assert_eq!(sim.tile_center("tiled"), Some(at));
        assert!(other.y > at.y + 80.0, "a tile of both columns has a row of its own: {other:?} under {at:?}");

        assert!(sim.click_tile("tiled"));
        sim.run(0.5);
        assert_eq!(sim.state()["view"], "tiled", "the click was on the tile, which opens its module's view");
        assert_eq!(sim.tile_center("tiled"), None, "Home has gone, and its tiles with it");

        // back on Home, a module that is switched off takes its tile along; so does an island that leaves the screen
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        assert!(sim.tile_center("tiled").is_some() && sim.tile_center("demo").is_some());
        assert!(sim.ipc("shell", "module.enable", json!({ "id": "tiled", "enabled": false })).ok);
        sim.run(0.5);
        assert!(sim.tile_center("tiled").is_none() && sim.tile_center("demo").is_some());
        sim.send(SysEvent::Presence(PresenceState { locked: true, ..Default::default() }));
        assert_eq!(sim.tile_center("demo"), None);
    }

    /// The module guide's sleep check (`advance`, then `!update().redraw`), tried on
    /// modules that never let the island sleep. `animating` alone misses two of the three.
    #[test]
    fn an_update_after_an_advance_shows_whatever_keeps_the_island_awake() {
        use crate::modules::{Activity, Cx, ModuleMeta, Presentation};
        use crate::ui::THEME;
        static META: ModuleMeta =
            ModuleMeta { id: "restless", name: "Restless", about: "For the tests.", icon: crate::gfx::Icon::Circle, default_enabled: true, hidden: false, options: &[] };
        /// What it asks for, every time it is asked anything: nothing, a tick at once, a
        /// redraw at once, the next frame. Or what it shows: work of unknown length, a title
        /// too long for the pill.
        #[derive(PartialEq)]
        enum Restless {
            Not,
            Ticks,
            Redraws,
            Frames,
            Busy,
            Scrolls,
        }
        impl Module for Restless {
            fn meta(&self) -> &'static ModuleMeta {
                &META
            }
            fn start(&mut self, cx: &mut Cx) {
                self.tick(cx);
            }
            fn tick(&mut self, cx: &mut Cx) {
                if *self == Restless::Ticks {
                    cx.wake_in(0.0);
                }
            }
            fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
                let activity = Activity::live("a", 10, 0.0);
                out.push(if *self == Restless::Busy { activity.busy() } else { activity });
            }
            fn draw(&mut self, _key: &str, _presentation: Presentation, ui: &mut crate::ui::Ui) {
                let title = "A title that is longer than the pill it is shown in, by far";
                match self {
                    Restless::Redraws => ui.wake_in(0.0),
                    Restless::Frames => ui.request_frame(),
                    Restless::Scrolls => ui.marquee("title", ui.rect().inset_xy(THEME.pad_pill, 0.0), title, &THEME.primary(THEME.body)),
                    _ => {}
                }
            }
        }
        // (animating, redraw) of the update one second after things have settled
        let after_an_advance = |modules: &'static [fn() -> Box<dyn Module>], reduce_motion: bool| {
            let mut config = Config::default();
            config.appearance.reduce_motion = reduce_motion;
            let mut sim = Sim::new().with_modules(modules).with_config(config);
            sim.run(2.0);
            sim.advance(1.0);
            (sim.update().animating, sim.update().redraw)
        };
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Not)], false), (false, false), "asleep");
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Ticks)], false), (false, true));
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Redraws)], false), (false, true));
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Frames)], false), (true, true));
        // Two things move on timed wakes that the island and the kit ask for themselves, so
        // while either moves a picture is due in any stretch, and the check does not hold:
        // the segment that travels the edge for work of unknown length, and a title that
        // scrolls. Neither is animating, and neither moves when less motion is asked for.
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Busy)], false), (false, true));
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Scrolls)], false), (false, true));
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Busy)], true), (false, false), "asleep");
        assert_eq!(after_an_advance(&[|| Box::new(Restless::Scrolls)], true), (false, false), "asleep");
    }

    #[test]
    fn pictures_are_cut_to_one_size_around_the_island() {
        let mut sim = Sim::new().with_modules(&[clock::new]);
        sim.run(0.5);
        sim.snap("the pill");
        sim.click_pill();
        sim.run(1.0);
        sim.snap("Home");
        sim.send(SysEvent::Presence(PresenceState { locked: true, ..Default::default() }));
        sim.snap("off screen");
        let widths: Vec<u32> = sim.shots.iter().map(|shot| shot.width).collect();
        assert!(widths[0] == 136 && widths[1] > 136 && widths[2] == 0, "the pill, a panel, nothing: {widths:?}");
        let path = std::env::temp_dir().join(format!("isle-sim-sheet-{}.png", std::process::id()));
        sim.sheet(&path, 3).unwrap();
        let sheet = tiny_skia::Pixmap::load_png(&path).unwrap();
        std::fs::remove_file(&path).ok();
        // three cells in a row, each as wide as the widest picture (the panel) and its surround
        assert!(sheet.width() > 3 * widths[1] && sheet.width() < 3 * widths[1] + 200, "{} wide", sheet.width());
        assert!(sheet.pixels().iter().all(|p| p.alpha() == 255));
    }

    #[test]
    fn every_scenario_runs() {
        let dir = std::env::temp_dir().join(format!("isle-sim-scenarios-{}", std::process::id()));
        let all = scenarios::all();
        assert!(all.len() >= 10 && all.iter().any(|(name, _)| name == "clock-options"), "{:?}", all.iter().map(|(name, _)| name).collect::<Vec<_>>());
        for (name, scenario) in all {
            let path = scenarios::run(&name, scenario, &dir).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(std::fs::metadata(&path).is_ok_and(|file| file.len() > 1000), "{name} wrote no sheet");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// What `tools/clips.sh` makes the pictures of the README from.
    #[test]
    fn every_clip_is_seconds_of_frames_of_one_size_and_ends_as_it_began() {
        let dir = std::env::temp_dir().join(format!("isle-sim-clips-{}", std::process::id()));
        for (name, clip) in clips::all() {
            let count = clips::film(name, clip, &dir).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!((120..=240).contains(&count), "{name}: {count} frames are not four to eight seconds");
            assert_eq!(std::fs::read_dir(dir.join(name)).unwrap().count(), count, "{name}: a file for every frame");
            let mut frames = (1..=count).map(|i| tiny_skia::Pixmap::load_png(dir.join(name).join(format!("{i:04}.png"))).unwrap());
            let first = frames.next().unwrap();
            assert!(first.width() <= 720, "{name}: {} pixels are too wide for the README", first.width());
            let (mut last, mut moves) = (first.clone(), 0);
            for frame in frames {
                assert_eq!((frame.width(), frame.height()), (first.width(), first.height()), "{name}: frames of two sizes");
                moves += (frame.data() != last.data()) as usize;
                last = frame;
            }
            assert!(moves >= 30, "{name}: only {moves} of its {count} frames differ from the one before");
            // The last frame is the first again, but for what never rests: the bars that follow the music.
            let differing = first.data().chunks_exact(4).zip(last.data().chunks_exact(4)).filter(|(a, b)| a != b).count();
            assert!(differing * 100 < first.data().len() / 4, "{name}: {differing} pixels of the last frame are not as in the first");
        }
        std::fs::remove_dir_all(dir).ok();
    }
}

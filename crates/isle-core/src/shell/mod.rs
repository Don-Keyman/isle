//! The island itself: which activity shows, in which shape, and how it morphs.
//!
//! Each `update` goes through the same steps: take in the events that arrived, run the
//! modules' due wakes, collect their activities and decide who gets the pill and who the
//! bubble (`arbiter`), find where the glass belongs (`placement`) and how big it should
//! be, and move the springs toward that. `render` then draws the content flat and hands
//! it to the compositor, which cuts it to the glass.

mod arbiter;
pub mod host;
mod ipc;
mod placement;
pub mod views;

pub use arbiter::{arbitrate, Entry, Roles};
pub use host::{Host, ModuleInfo};
pub use placement::Anchor;

use crate::app::{Env, Frame, Update};
use crate::color::Color;
use crate::config::{Config, IdleStyle, VEdge};
use crate::geom::{lerp, size, vec2, Rect, RectI, Size, Vec2};
use crate::gfx::look::PILL_HEIGHT;
use crate::gfx::{composite_split, Blob, Canvas, EdgeProgress, Gfx, Glass, Surface};
use crate::modules::{Activity, Form, Kind, Module, Nav, Outbox, Presentation, REGISTRY};
use crate::spring::Spring;
use crate::sys::*;
use crate::ui::{Ui, UiState};
use host::{guarded, Facts, Requests, Slot, SHELL};
use views::{View, Views};

#[cfg(test)]
mod tests;

/// The island's own actions that can be bound to global hotkeys: `(action id, label)`.
/// In the config they are bound by id (`"hotkeys": { "toggle": "Ctrl+Alt+Space" }`); a
/// module's action is `<module id>.<action id>`.
pub const ACTIONS: &[(&str, &str)] = &[("toggle", "Open or close the island"), ("home", "Open Home")];

/// Clear space around the glass inside the frame: room for the shadow and the edge glow.
const MARGIN: f32 = 20.0;
const BUBBLE_GAP: f32 = 6.0;
/// The empty pill of the `pill` idle style, and the narrowest pill there is.
const PILL_MIN: f32 = 96.0;
/// Reach of the liquid join between pill and bubble while they overlap.
const MERGE: f32 = 28.0;
/// Content changes by cross-fade: the old out, the new in from slightly smaller.
const FADE_IN: f64 = 0.18;
const FADE_OUT: f64 = 0.12;
const FADE_SCALE: f32 = 0.96;
/// A lit segment this long travels the edge for work of unknown length, at this many turns a second.
const BUSY_LENGTH: f32 = 0.2;
const BUSY_SPEED: f32 = 0.4;
/// While that segment is all that moves it moves this often, however fast the display is.
const BUSY_STEP: f64 = 1.0 / 60.0;
/// With "open on hover": how long the pointer rests on the pill before it opens.
const HOVER_OPENS: f64 = 0.25;
/// A view that does not hold the keyboard closes this long after the pointer has left it,
/// or this long after opening if the pointer never came.
const LEFT_CLOSES: f64 = 0.4;
const UNVISITED_CLOSES: f64 = 8.0;
/// How long a view waits for the keyboard it asked for before it counts as not having it.
const FOCUS_GRACE: f64 = 0.3;
/// The wall clock and the clock of `update` drift apart by less than this between two
/// updates, unless the wall clock was set.
const CLOCK_SET: f64 = 1.0;
/// The config file is written at most this often.
const SAVE_EVERY: f64 = 0.5;
/// A write of the config file that failed is tried again after this long.
const SAVE_RETRY: f64 = 5.0;

/// What a piece of glass shows. Two of these being different is what starts a cross-fade.
#[derive(Clone, Debug, PartialEq)]
enum Showing {
    /// The empty pill.
    Empty,
    Activity { module: usize, key: String, presentation: Presentation },
    View(View),
}

/// The content of one piece of glass (the main one, or the bubble) and its cross-fade.
#[derive(Default)]
struct Face {
    showing: Option<Showing>,
    /// When `showing` became what it is.
    since: f64,
    /// What it showed before, as a picture that fades out.
    ghost: Option<Ghost>,
}

struct Ghost {
    picture: Surface,
    /// Logical position of the picture's top-left corner.
    at: Vec2,
    bounds: Rect,
    since: f64,
}

impl Face {
    /// How far the content has faded in, 0 to 1. Reduce motion swaps everything for 120 ms fades.
    fn arrived(&self, now: f64, reduce_motion: bool) -> f32 {
        ((now - self.since) / if reduce_motion { FADE_OUT } else { FADE_IN }).clamp(0.0, 1.0) as f32
    }

    fn fading(&self, now: f64, reduce_motion: bool) -> bool {
        self.ghost.is_some() || (self.showing.is_some() && self.arrived(now, reduce_motion) < 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    View(View),
    Module { module: usize, key: String },
}

/// The view that is open.
struct Open {
    target: Target,
    /// Opened by a click on the island or by a hotkey, or pressed since: it asks for the keyboard.
    wants_focus: bool,
    since: f64,
    /// When it began to ask for the keyboard.
    asked: f64,
    /// The pointer has been on it since it opened.
    entered: bool,
    /// When the pointer left it, if it is away now.
    left: Option<f64>,
}

impl Open {
    /// When this view closes by itself, as things stand. Never, while it holds the
    /// keyboard: `focused` says whether the island has it.
    fn closes_at(&self, focused: bool) -> Option<f64> {
        if self.wants_focus && focused {
            return None;
        }
        let at = match self.left {
            Some(left) => left + LEFT_CLOSES,
            None if !self.entered => self.since + UNVISITED_CLOSES,
            None => return None,
        };
        // Windows may still be handing over the keyboard: not before that is settled.
        Some(if self.wants_focus { at.max(self.asked + FOCUS_GRACE) } else { at })
    }
}

/// The parts of the island the pointer can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Pill,
    Bubble,
}

/// The lit edge.
struct Edge {
    /// How much of the outline is lit, in percent.
    percent: Spring,
    /// 0 = off, 1 = fully lit: the edge fades in and out rather than draining.
    alpha: f32,
    color: Color,
    /// Where the lit part begins, in turns. Whole numbers while it shows plain progress.
    start: f32,
    /// When a segment that travels the edge last moved.
    stepped: f64,
}

/// Where everything is right now, in logical pixels relative to the monitor.
struct Geometry {
    main: Blob,
    bubble: Option<Blob>,
    merge: f32,
    /// The main glass at its final size: content is laid out in this from the first frame
    /// of a morph, so nothing reflows while the glass catches up.
    content: Rect,
}

/// What the last rendered frame looked like, for taking pictures of content that is about to go.
struct Rendered {
    origin: (i32, i32),
    scale: f32,
    main: Rect,
    bubble: Option<Rect>,
}

pub struct Island {
    cfg: Config,
    env: Env,
    gfx: Gfx,
    slots: Vec<Slot>,
    views: Views,
    ui: UiState,
    /// Events wait here for the next `update`, which knows what time it is.
    inbox: Vec<SysEvent>,
    commands: Vec<Command>,
    facts: Facts,
    last_update: Option<f64>,
    /// Local wall-clock time minus the clock of `update`, as of the last update.
    wall_offset: Option<f64>,
    /// Something was moving as of the last update; and the longest step this turn takes.
    moved: bool,
    step_cap: f32,
    started: bool,
    /// Modules that have just panicked, on their way out (`retire`).
    broken: Vec<usize>,

    display: DisplayInfo,
    presence: PresenceState,
    autostart: Option<bool>,
    /// The shortcuts that the platform said it could not register.
    refused: Vec<HotkeySpec>,
    /// The platform still has to answer the empty set it was sent for a view that reads keys.
    empty_unanswered: bool,

    /// The activities as of the last update, and who has which role.
    entries: Vec<Entry>,
    roles: Roles,
    /// The live activity the user chose for the pill (module index, key), and when. The
    /// choice ends with the activity, or when one that ranks above it begins.
    picked: Option<(usize, String, f64)>,
    open: Option<Open>,
    /// The island has the keyboard. The window reports changes only, so what it last said
    /// holds for whatever view is open, and for the next one.
    focused: bool,
    /// When a view last closed because the island lost the keyboard.
    lost_focus: Option<f64>,
    /// The open view is reading key combinations (`Host::capture_keys`).
    capturing: bool,
    /// What is being handled is the user's own doing (a click on the island, a hotkey):
    /// a view that a module opens in answer asks for the keyboard, as the island's own do.
    by_hand: bool,
    main: Face,
    bubble: Face,

    /// The size and corner radius the main glass is heading for.
    target: Size,
    w: Spring,
    h: Spring,
    radius: Spring,
    /// Hover and press: the pill at 1.03 or 0.97 of its size.
    swell: Spring,
    /// 0 = the bubble is inside the pill's end, 1 = out beside it.
    bubble_out: Spring,
    edge: Edge,

    /// Where the pointer is (logical), and which part of the glass it is on.
    hover: Option<Part>,
    hover_since: f64,
    /// A view closed with the pointer on the glass: resting there opens nothing until
    /// the pointer has left the glass.
    hover_spent: bool,
    /// A press on the collapsed island that has not ended yet.
    press: Option<(Button, Part)>,
    /// A press with Ctrl and Alt down that is moving the island: where on the pill, from its
    /// top-left corner, the pointer holds it.
    moving: Option<Vec2>,
    /// Ctrl and Alt were down at the pointer's last word: a press would move the island, so
    /// resting on the pill opens nothing.
    move_keys: bool,
    /// What the wheel has turned over the collapsed island short of a whole notch.
    wheel: f32,

    /// The picture is out of date.
    dirty: bool,
    /// The island's own wake (for views), like a module's.
    wake: Option<f64>,
    /// What the platform should run, what it is told to run (the two differ for the one
    /// update in which a provider is restarted), and whether that is the case now.
    running: Vec<Capability>,
    needs: Vec<Capability>,
    restarting: bool,
    /// What the platform was last told.
    hotkeys: Vec<HotkeySpec>,
    excluded: bool,
    opacity: f32,
    /// When the settings are written next. Some for as long as a change is not in the file.
    save_due: Option<f64>,
    saved_at: f64,
    /// The last write failed (so that a file that stays out of reach is one warning, not one per try).
    save_failed: bool,
    /// `quit` was asked for: this turn is the last.
    quitting: bool,

    content: Surface,
    glass: Surface,
    shadow: Surface,
    rendered: Option<Rendered>,
    rendered_at: f64,
}

impl Island {
    pub fn new(cfg: Config, env: Env) -> Island {
        Island::with_modules(cfg, env, REGISTRY)
    }

    /// The island with these modules instead of the registry's.
    pub fn with_modules(cfg: Config, env: Env, modules: &[fn() -> Box<dyn Module>]) -> Island {
        let slots = modules.iter().map(|&new| {
            let module = new();
            Slot { meta: module.meta(), module, new, enabled: false, broken: false, wake: None, needs: Vec::new(), awake: false }
        });
        let wall = (env.wall)();
        Island {
            slots: slots.collect(),
            gfx: Gfx::new(),
            views: Views::default(),
            ui: UiState::default(),
            inbox: Vec::new(),
            commands: Vec::new(),
            facts: Facts { now: 0.0, wall, visible: true, home_open: false, any_view_open: false },
            last_update: None,
            wall_offset: None,
            moved: false,
            step_cap: 0.05,
            started: false,
            broken: Vec::new(),
            display: DisplayInfo::default(),
            presence: PresenceState::default(),
            autostart: None,
            refused: Vec::new(),
            empty_unanswered: false,
            entries: Vec::new(),
            roles: Roles::default(),
            picked: None,
            open: None,
            focused: false,
            lost_focus: None,
            capturing: false,
            by_hand: false,
            main: Face::default(),
            bubble: Face::default(),
            target: size(PILL_MIN, PILL_HEIGHT),
            w: Spring::new(PILL_MIN),
            h: Spring::new(PILL_HEIGHT),
            radius: Spring::new(PILL_HEIGHT / 2.0),
            swell: Spring::new(1.0).tuned(0.25, 0.7),
            bubble_out: Spring::new(0.0).tuned(0.45, 0.70),
            edge: Edge { percent: Spring::new(0.0).tuned(0.38, 1.0), alpha: 0.0, color: Color::WHITE, start: 0.0, stepped: 0.0 },
            hover: None,
            hover_since: 0.0,
            hover_spent: false,
            press: None,
            moving: None,
            move_keys: false,
            wheel: 0.0,
            dirty: true,
            wake: None,
            running: Vec::new(),
            needs: vec![Capability::Presence],
            restarting: false,
            hotkeys: Vec::new(),
            excluded: false,
            opacity: 1.0,
            save_due: None,
            saved_at: f64::NEG_INFINITY,
            save_failed: false,
            quitting: false,
            content: Surface::default(),
            glass: Surface::default(),
            shadow: Surface::default(),
            rendered: None,
            rendered_at: 0.0,
            cfg,
            env,
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn needs(&self) -> Vec<Capability> {
        self.needs.clone()
    }

    pub fn handle(&mut self, ev: SysEvent) {
        self.inbox.push(ev);
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    pub fn hit_test(&self, pos: Vec2) -> bool {
        self.facts.visible && self.part_at(pos * (1.0 / self.scale())).is_some()
    }

    fn scale(&self) -> f32 {
        placement::scale(&self.display, &self.cfg)
    }

    // ---- modules ----

    /// The key module `i`'s expanded view is open with, if it is open.
    fn view_key(open: &Option<Open>, i: usize) -> Option<&str> {
        match open {
            Some(Open { target: Target::Module { module, key }, .. }) if *module == i => Some(key),
            _ => None,
        }
    }

    /// Calls into module `i` with its context, then takes in what it asked for. None if
    /// the module is off, or panicked in the call (it is off then).
    fn with_module<R>(&mut self, i: usize, f: impl FnOnce(&mut dyn Module, &mut crate::modules::Cx) -> R) -> Option<R> {
        let mut out = Outbox::default();
        let slot = self.slots.get_mut(i).filter(|slot| slot.enabled)?;
        let mut cx = self.facts.cx(&self.cfg, &self.env, slot.meta, Island::view_key(&self.open, i), &mut out);
        let result = guarded(&mut self.broken, i, || f(slot.module.as_mut(), &mut cx));
        if result.is_some() {
            self.absorb(Some(i), out);
        }
        self.retire();
        result
    }

    /// Switches off the modules that have just panicked, for as long as this run lasts.
    /// The settings still say what the user chose, so the next start tries them again.
    fn retire(&mut self) {
        for i in std::mem::take(&mut self.broken) {
            let slot = &mut self.slots[i];
            if std::mem::replace(&mut slot.broken, true) {
                continue; // (listed twice, it is still retired once)
            }
            log::warn!("the {} module panicked and is off until Isle starts again", slot.meta.id);
            // A new one takes its place, for what is asked of a module that is off (its
            // tile, its hotkeys). The broken one is not dropped: its `Drop` may panic again.
            std::mem::forget(std::mem::replace(&mut slot.module, (slot.new)()));
            self.switch_off(i);
            self.sync_hotkeys();
            self.dirty = true;
        }
    }

    /// Acts on what a module (or, with None, one of the island's own views) asked for.
    fn absorb(&mut self, module: Option<usize>, mut out: Outbox) {
        self.dirty |= !out.commands.is_empty() || out.nav.is_some();
        // (remembered, because the platform goes on with it until told otherwise: `switch_off`)
        if let (Some(i), Some(Command::KeepAwake(on))) = (module, out.commands.iter().rfind(|command| matches!(command, Command::KeepAwake(_)))) {
            self.slots[i].awake = *on;
            // The platform has one switch for all: a module that is done with it does not
            // switch it off under another that still wants it on.
            if self.slots.iter().enumerate().any(|(j, slot)| j != i && slot.awake) {
                out.commands.retain(|command| *command != Command::KeepAwake(false));
            }
        }
        self.commands.extend(out.commands);
        let wake = match module {
            Some(i) => &mut self.slots[i].wake,
            None => &mut self.wake,
        };
        // (a time that is not a number would never come, and would have the island woken every millisecond)
        *wake = [*wake, out.wake.filter(|at| at.is_finite())].into_iter().flatten().min_by(f64::total_cmp);
        match (out.nav, module) {
            (Some(Nav::Open(key)), Some(module)) => self.open_view(Target::Module { module, key }, self.by_hand),
            (Some(Nav::Close), _) => self.close_view(),
            _ => {}
        }
    }

    fn set_enabled(&mut self, i: usize, on: bool) {
        if on {
            // a fresh one each time, so that nothing from before it was off lingers
            self.slots[i].module = (self.slots[i].new)();
            self.slots[i].enabled = true;
            self.with_module(i, |module, cx| module.start(cx));
        } else {
            self.with_module(i, |module, cx| module.stop(cx));
            self.switch_off(i);
        }
    }

    /// What goes when a module goes, switched off or retired: its wake, its providers, its
    /// open view, the user's pick of it, and a keep-awake it has not ended itself.
    fn switch_off(&mut self, i: usize) {
        let slot = &mut self.slots[i];
        (slot.enabled, slot.wake) = (false, None);
        slot.needs.clear();
        // Nothing else would end it before Isle exits. (The platform has one switch for
        // all: it stays on while another module still asks for it.)
        if std::mem::take(&mut slot.awake) && !self.slots.iter().any(|slot| slot.awake) {
            self.commands.push(Command::KeepAwake(false));
        }
        if Island::view_key(&self.open, i).is_some() {
            self.close_view();
        }
        self.picked.take_if(|(module, ..)| *module == i);
    }

    // ---- settings ----

    /// Changes the settings, applies the change live and schedules the save.
    fn edit_config(&mut self, edit: impl FnOnce(&mut Config)) {
        let before = self.cfg.clone();
        edit(&mut self.cfg);
        if self.cfg != before {
            self.apply_config();
            self.save_due.get_or_insert(self.facts.now.max(self.saved_at + SAVE_EVERY));
            if self.quitting {
                self.save_config(); // (there is no later)
            }
        }
    }

    /// Brings everything in line with the settings: at start, and after every change.
    fn apply_config(&mut self) {
        self.ui.reduce_motion = self.cfg.appearance.reduce_motion;
        // the size setting may have changed: pictures taken at another scale no longer fit
        (self.main.ghost, self.bubble.ghost, self.rendered) = (None, None, None);
        for i in 0..self.slots.len() {
            let meta = self.slots[i].meta;
            let wanted = self.cfg.modules.get(meta.id).and_then(|module| module.enabled).unwrap_or(meta.default_enabled);
            match (self.slots[i].enabled, wanted && !self.slots[i].broken) {
                // its options may have changed
                (true, true) => _ = self.with_module(i, |module, cx| module.tick(cx)),
                (was, wanted) if was != wanted => self.set_enabled(i, wanted),
                _ => {}
            }
        }
        self.sync_hotkeys();
        if self.cfg.behavior.exclude_from_capture != self.excluded {
            self.excluded = !self.excluded;
            self.commands.push(Command::ExcludeFromCapture(self.excluded));
        }
        if self.cfg.appearance.opacity != self.opacity {
            self.opacity = self.cfg.appearance.opacity;
            self.commands.push(Command::SetOpacity(self.opacity));
        }
        self.dirty = true;
    }

    /// The hotkeys to register: every bound action that exists right now.
    fn hotkey_specs(&self) -> Vec<HotkeySpec> {
        let exists = |id: &str| {
            let of_module = |(module, action): (&str, &str)| {
                let mut on = self.slots.iter().filter(|slot| slot.enabled && slot.meta.id == module);
                on.any(|slot| slot.module.hotkeys().iter().any(|(id, _)| *id == action))
            };
            ACTIONS.iter().any(|(action, _)| *action == id) || id.split_once('.').is_some_and(of_module)
        };
        let bound = self.cfg.hotkeys.iter().filter(|(id, combo)| !combo.is_empty() && exists(id));
        bound.map(|(id, combo)| HotkeySpec { id: id.clone(), combo: combo.clone() }).collect()
    }

    /// Tells the platform which hotkeys to register, when that has changed. None while a
    /// view reads key combinations: Windows would turn a registered one into its action
    /// before the view saw a key of it.
    fn sync_hotkeys(&mut self) {
        let hotkeys = if self.capturing { Vec::new() } else { self.hotkey_specs() };
        if hotkeys != self.hotkeys {
            self.hotkeys = hotkeys.clone();
            self.commands.push(Command::SetHotkeys(hotkeys));
            self.empty_unanswered |= self.capturing;
        }
    }

    /// A view starts or stops reading key combinations.
    fn capture_keys(&mut self, on: bool) {
        if std::mem::replace(&mut self.capturing, on) != on {
            self.sync_hotkeys();
        }
    }

    /// What the platform answers to a set of hotkeys: those it could not register.
    fn hotkeys_refused(&mut self, ids: &[String]) {
        // The answer to the empty set says nothing about the shortcuts there are. (Nothing
        // was in it to refuse, so an answer that names one is to another set.)
        if ids.is_empty() && std::mem::take(&mut self.empty_unanswered) {
            return;
        }
        let spec = |id: &String| Some(HotkeySpec { id: id.clone(), combo: self.cfg.hotkeys.get(id)?.clone() });
        self.refused = ids.iter().filter_map(spec).collect();
        self.dirty = true;
    }

    /// Writes the settings. A write that fails (the file held open by a scanner or a sync
    /// client, a full disk) stays due and is tried again, until the change is in the file.
    fn save_config(&mut self) {
        self.save_due = None;
        self.saved_at = self.facts.now;
        if let Some(path) = &self.env.config_path {
            let saved = self.cfg.save(path);
            if let Err(e) = &saved {
                self.save_due = Some(self.facts.now + SAVE_RETRY);
                if !self.save_failed {
                    log::warn!("cannot save the settings to {}: {e}; trying again every {SAVE_RETRY} s", path.display());
                }
            }
            self.dirty |= self.save_failed != saved.is_err(); // (Settings says so while it is so)
            self.save_failed = saved.is_err();
        }
    }

    // ---- views ----

    /// Opens a view, or moves on to another one in the view that is open. That one keeps
    /// how it was opened, except that it starts to ask for the keyboard if this asks.
    fn open_view(&mut self, target: Target, wants_focus: bool) {
        if matches!(&target, Target::Module { module, .. } if !self.slots[*module].enabled) {
            return;
        }
        let now = self.facts.now;
        if let Some(open) = &mut self.open {
            let replaced = open.target != target;
            if wants_focus && !open.wants_focus {
                (open.wants_focus, open.asked) = (true, now);
            }
            open.target = target;
            if replaced {
                if !open.entered {
                    open.since = now; // nobody has looked at it yet: its own 8 s
                }
                // (as when a view closes)
                self.gfx.mips.clear();
                self.views = Views::default();
                self.ui.focus = None;
                self.capture_keys(false); // what the view before was reading keys for is over
            }
        } else {
            self.open = Some(Open { target, wants_focus, since: now, asked: now, entered: self.hover.is_some(), left: None });
            // (at once, not with the next update: a request later in this one already goes by it)
            self.facts.any_view_open = true;
            self.press = None;
            self.ui.drop_press();
        }
        self.dirty = true;
    }

    fn close_view(&mut self) {
        if self.open.take().is_some() {
            self.facts.any_view_open = false;
            // Small copies of what it showed, private pictures among them, go with it, and
            // so do what the island's own views keep and the keyboard's mark.
            self.gfx.mips.clear();
            self.views = Views::default();
            self.ui.drop_press();
            self.ui.focus = None;
            self.capture_keys(false);
            // With "open on hover", a pointer that is still on the glass would open a view
            // again on the spot, and undo every close.
            self.hover_spent = self.hover.is_some();
            self.dirty = true;
        }
    }

    /// What a click on the pill does, and what `toggle` opens: the expanded view of what
    /// the pill shows, or of the primary activity, or Home.
    fn activate(&mut self, clicked: bool, wants_focus: bool) {
        let of = |entry: Option<usize>| entry.map(|i| (self.entries[i].module, self.entries[i].activity.clone()));
        let (owner, primary) = (of(self.roles.pill), of(self.roles.primary));
        if let (true, Some((module, activity))) = (clicked, &owner) {
            self.by_hand = wants_focus;
            let dealt_with = self.with_module(*module, |m, cx| m.click(&activity.key, cx));
            self.by_hand = false;
            if dealt_with == Some(true) {
                self.dirty = true;
                return;
            }
        }
        let expandable = [owner, primary].into_iter().flatten().find(|(_, activity)| activity.expandable);
        let target = expandable.map_or(Target::View(View::Home), |(module, activity)| Target::Module { module, key: activity.key });
        self.open_view(target, wants_focus);
    }

    fn toggle(&mut self, wants_focus: bool) {
        match self.open {
            Some(_) => self.close_view(),
            None => self.activate(false, wants_focus),
        }
    }

    // ---- events ----

    fn on_event(&mut self, ev: SysEvent) {
        match &ev {
            SysEvent::Pointer(pointer) => return self.on_pointer(*pointer),
            SysEvent::Key(key) => return self.on_key(*key),
            SysEvent::Focus(focused) => return self.on_focus(*focused),
            SysEvent::Ipc(call) => {
                let response = self.ipc(&call.request);
                self.commands.push(Command::IpcReply { call: call.call, response });
                return;
            }
            SysEvent::Hotkey(id) if id == "toggle" => return self.toggle(true),
            SysEvent::Hotkey(id) if id == "home" => return self.open_view(Target::View(View::Home), true),
            SysEvent::Display(display) => {
                self.display = *display;
                // pictures taken at another scale no longer fit
                (self.main.ghost, self.bubble.ghost, self.rendered) = (None, None, None);
            }
            SysEvent::Presence(presence) => self.presence = presence.clone(),
            SysEvent::Autostart(on) => self.autostart = Some(*on),
            SysEvent::HotkeysRefused(ids) => return self.hotkeys_refused(ids),
            // Files dragged over the island count as the pointer being there.
            SysEvent::Drag(drag) => {
                let over = matches!(drag.kind, DragKind::Enter | DragKind::Over);
                self.set_pointer(over.then_some(drag.pos * (1.0 / self.scale())));
            }
            // A press that became a drag out ends here: Windows sends no button-up for it.
            SysEvent::DragFinished(_) => {
                self.press = None;
                self.ui.drop_press();
            }
            _ => {}
        }
        self.by_hand = matches!(ev, SysEvent::Hotkey(_));
        for i in 0..self.slots.len() {
            self.with_module(i, |module, cx| module.event(&ev, cx));
        }
        self.by_hand = false;
        self.dirty = true;
    }

    fn set_pointer(&mut self, at: Option<Vec2>) {
        self.ui.input.pointer = at;
        let hover = at.and_then(|at| self.part_at(at));
        if hover != self.hover {
            (self.hover, self.hover_since) = (hover, self.facts.now);
            self.dirty = true;
        }
        self.hover_spent &= hover.is_some();
        if hover.is_none() {
            self.wheel = 0.0;
        }
        if let Some(open) = &mut self.open {
            if hover.is_some() {
                (open.entered, open.left) = (true, None);
            } else if open.entered && open.left.is_none() && !self.ui.input.down {
                // (a press that wanders off, a slider being dragged, has not left)
                open.left = Some(self.facts.now);
            }
        }
    }

    fn on_pointer(&mut self, e: PointerEvent) {
        let at = e.pos * (1.0 / self.scale());
        self.set_pointer((e.kind != PointerKind::Leave).then_some(at));
        // A press on an open view is the user's own hand: a view that came without the
        // keyboard (from the tray, over the pipe, by hover) asks for it now.
        if let (PointerKind::Down(_), Some(open), true) = (e.kind, &mut self.open, self.hover.is_some()) {
            if !(open.wants_focus && self.focused) {
                (open.wants_focus, open.asked) = (true, self.facts.now);
            }
        }
        self.move_keys = e.mods.ctrl && e.mods.alt;
        if let Some(held_at) = self.moving {
            // It lasts while the button and both keys are down. (A release that never comes here,
            // the mouse taken by something else, is reported by the window as a release.)
            if self.move_keys && matches!(e.kind, PointerKind::Move | PointerKind::Wheel { .. }) {
                let (rest, beside) = self.rest();
                placement::move_to(&self.display, &mut self.cfg, rest.size(), beside, at - held_at);
            } else {
                self.moving = None;
                // (let go on the pill: resting there is not asking for it to open)
                self.hover_spent = true;
                self.save_config();
            }
            self.set_pointer(self.ui.input.pointer);
            self.dirty = true;
            return;
        }
        let input = &mut self.ui.input;
        match (e.kind, self.open.is_some()) {
            // in an open view the widgets take the input, when they are next drawn
            (PointerKind::Down(Button::Left), true) => (input.down, input.pressed, input.press_at) = (true, true, at),
            (PointerKind::Up(Button::Left), true) if input.down => (input.down, input.released) = (false, true),
            (PointerKind::Wheel { dx, dy }, true) => input.wheel = input.wheel + vec2(dx, dy),
            // The right button is Home wherever the island is pressed: also on what resting on the
            // pill opened a moment before the press got there.
            (PointerKind::Down(Button::Right), true) => self.press = self.hover.map(|part| (Button::Right, part)),
            (PointerKind::Up(Button::Right), true) => {
                if self.press.take().is_some_and(|(button, _)| button == Button::Right) && self.hover.is_some() {
                    self.open_view(Target::View(View::Home), true);
                }
            }
            (PointerKind::Down(Button::Left), false) if self.move_keys && self.hover == Some(Part::Pill) => {
                let rest = self.rest().0;
                self.moving = Some(at - vec2(rest.x, rest.y));
            }
            (PointerKind::Down(button), false) => self.press = self.hover.map(|part| (button, part)),
            (PointerKind::Up(button), false) => {
                if let Some((_, part)) = self.press.take().filter(|&(pressed, part)| pressed == button && self.hover == Some(part)) {
                    match (button, part) {
                        (Button::Left, Part::Pill) => self.activate(true, true),
                        (Button::Left, Part::Bubble) => self.pick(self.roles.bubble),
                        (Button::Right, _) => self.open_view(Target::View(View::Home), true),
                        (Button::Middle, _) => {}
                    }
                }
            }
            (PointerKind::Wheel { dy, .. }, false) if self.hover.is_some() && dy.is_finite() => {
                // One step a notch, however small the parts it comes in. (Three thirds of a
                // notch add up to a hair more or less than one.)
                self.wheel += dy.clamp(-100.0, 100.0);
                let notches = (self.wheel + self.wheel.signum() * 0.01).trunc();
                if notches != 0.0 {
                    self.wheel -= notches;
                    // rolled away from the user: the one before
                    self.pick(arbiter::cycle(&self.entries, self.roles.primary, -notches as i32));
                }
            }
            _ => {}
        }
        // a release off the glass is when a press that wandered off has left
        self.set_pointer(self.ui.input.pointer);
        self.dirty = true;
    }

    /// Makes this entry the user's choice for the pill.
    fn pick(&mut self, entry: Option<usize>) {
        if let Some(entry) = entry.and_then(|i| self.entries.get(i)) {
            self.picked = Some((entry.module, entry.activity.key.clone(), self.facts.now));
            self.dirty = true;
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        if !key.down || self.open.is_none() {
            return;
        }
        match key.key {
            // What a held key repeats closes nothing: the Escape that has just ended a
            // reading (below) is still down, and would go on to close the view.
            Key::Escape if !self.capturing && key.repeat => return,
            Key::Escape if !self.capturing => self.close_view(),
            // (a view that is reading key combinations gets every key: Escape to end the
            // reading, and Tab, Enter and Space, which then mark and press nothing)
            _ if self.capturing => self.ui.input.keys.push(key),
            _ => self.ui.key(key),
        }
        self.dirty = true;
    }

    fn on_focus(&mut self, focused: bool) {
        let had = std::mem::replace(&mut self.focused, focused);
        // The user clicked somewhere else. (A view that did not ask for the keyboard does
        // not go with it: that one closes by the pointer.)
        if had && !focused && self.open.as_ref().is_some_and(|open| open.wants_focus) {
            self.lost_focus = Some(self.facts.now);
            self.close_view();
        }
    }

    // ---- update ----

    pub fn update(&mut self, now: f64) -> Update {
        // After a sleep the first step is one frame of the display and no more: what starts
        // to move now started now, not when the island last had something to do.
        let hz = self.display.refresh_hz;
        self.step_cap = if self.moved { 0.05 } else { 1.0 / if hz.is_finite() { hz.clamp(30.0, 500.0) } else { 60.0 } };
        let dt = self.last_update.map_or(0.0, |last| (now - last).clamp(0.0, self.step_cap as f64)) as f32;
        let before = self.last_update.replace(now).unwrap_or(now);
        (self.facts.now, self.facts.wall) = (now, (self.env.wall)());
        if !std::mem::replace(&mut self.started, true) {
            self.apply_config();
        }

        // The PC's clock was set (another time zone, a correction after a sleep): what the
        // modules worked out from the old time is wrong.
        let offset = self.facts.wall.local_secs() - now;
        if self.wall_offset.replace(offset).is_some_and(|before| (offset - before).abs() > CLOCK_SET) {
            for i in 0..self.slots.len() {
                self.with_module(i, |module, cx| module.tick(cx));
            }
            self.dirty = true;
        }

        for ev in std::mem::take(&mut self.inbox) {
            self.on_event(ev);
        }
        for i in 0..self.slots.len() {
            if self.slots[i].enabled && self.slots[i].wake.take_if(|at| *at <= now).is_some() {
                self.with_module(i, |module, cx| module.tick(cx));
                self.dirty = true;
            }
        }
        // what was drawn asked to be drawn again by now
        self.dirty |= self.wake.take_if(|at| *at <= now).is_some() | self.ui.wake.take_if(|at| *at <= now).is_some();
        if self.save_due.is_some_and(|at| at <= now) {
            self.save_config();
        }

        // The glass may have moved from under a pointer that did not move: ask afresh what it is on.
        self.set_pointer(self.ui.input.pointer);

        // Views that open and close by themselves.
        let resting =
            self.hover == Some(Part::Pill) && self.press.is_none() && !self.move_keys && self.open.is_none() && !self.hover_spent;
        let opens_at = (self.cfg.behavior.expand_on_hover && resting).then_some(self.hover_since + HOVER_OPENS);
        if opens_at.is_some_and(|at| at <= now) {
            self.activate(false, false);
        }
        let covered = self.presence.locked
            || (self.cfg.behavior.hide_in_fullscreen && (self.presence.fullscreen || self.presence.exclusive));
        let closes_at = self.open.as_ref().and_then(|open| open.closes_at(self.focused));
        if covered || closes_at.is_some_and(|at| at <= now) {
            self.close_view();
        }

        // Who shows where.
        self.collect();
        let picked = self.picked.as_ref().map(|(module, key, _)| (*module, key.as_str()));
        self.roles = arbitrate(&self.entries, picked, now);
        let showing = match (&self.open, self.roles.pill.map(|i| &self.entries[i])) {
            (Some(Open { target: Target::View(view), .. }), _) => Showing::View(*view),
            (Some(Open { target: Target::Module { module, key }, .. }), _) => {
                Showing::Activity { module: *module, key: key.clone(), presentation: Presentation::Expanded }
            }
            (None, Some(Entry { module, activity })) => {
                let banner = matches!(activity.kind, Kind::Transient { .. }) && activity.form == Form::Banner;
                let presentation = if banner { Presentation::Banner } else { Presentation::Compact };
                Showing::Activity { module: *module, key: activity.key.clone(), presentation }
            }
            (None, None) => Showing::Empty,
        };
        let nothing = self.cfg.appearance.idle == IdleStyle::Hidden && showing == Showing::Empty;
        let visible = !covered && !nothing;
        let appeared = visible && !self.facts.visible;
        self.dirty |= visible != self.facts.visible;
        self.facts.visible = visible;
        self.facts.home_open = showing == Showing::View(View::Home);
        if !visible {
            // nothing on screen to fade from when it comes back, and nothing for the pointer to be on
            (self.main.ghost, self.bubble.ghost, self.rendered) = (None, None, None);
            (self.ui.input.pointer, self.hover, self.press) = (None, None, None);
            // nor a frame before that, which would give back what a view was drawn into
            (self.content, self.glass, self.shadow) = Default::default();
            self.gfx.spare = Vec::new();
            if self.moving.take().is_some() {
                self.save_config();
            }
        }

        let pill = matches!(showing, Showing::Empty | Showing::Activity { presentation: Presentation::Compact, .. });
        let beside = self.roles.bubble.filter(|_| pill).map(|i| {
            let Entry { module, activity } = &self.entries[i];
            Showing::Activity { module: *module, key: activity.key.clone(), presentation: Presentation::Minimal }
        });
        let lit = match showing {
            Showing::Activity { presentation: Presentation::Compact | Presentation::Banner, .. } => self.roles.pill,
            _ => None,
        };
        let lit = lit.map(|i| self.entries[i].activity.clone());
        self.show(Some(showing), beside);
        if appeared {
            (self.main.since, self.bubble.since) = (now, now);
        }

        // Shape and motion.
        let (target, radius) = self.measure();
        self.target = target;
        let swell = match (pill && self.open.is_none(), self.press, self.hover) {
            (true, Some((_, Part::Pill)), _) => 0.97,
            (true, None, Some(Part::Pill)) => 1.03,
            _ => 1.0,
        };
        let mut moving = false;
        let jump = self.cfg.appearance.reduce_motion || !visible || appeared;
        // (the bubble hurries inside when the glass it goes into is turning into something else)
        let hurry = if pill { 1.0 } else { 2.5 };
        let springs = [&mut self.w, &mut self.h, &mut self.radius, &mut self.swell, &mut self.bubble_out];
        let targets = [target.w, target.h, radius, swell, self.bubble.showing.is_some() as u8 as f32];
        let steps = [dt, dt, dt, dt, dt * hurry];
        for ((spring, target), dt) in springs.into_iter().zip(targets).zip(steps) {
            spring.set(target);
            if jump {
                spring.snap(target);
            }
            moving |= spring.step(dt);
        }
        let reduce = self.cfg.appearance.reduce_motion;
        // (as of the update before, not of now: the frame a fade ends on is still to be drawn)
        let fading = self.main.fading(before, reduce) || self.bubble.fading(before, reduce);
        let (lighting, travels) = self.light(lit.as_ref(), dt, jump, moving || fading || self.ui.wants_frame);
        moving |= lighting;
        for face in [&mut self.main, &mut self.bubble] {
            face.ghost.take_if(|ghost| now - ghost.since >= FADE_OUT);
        }

        self.sync_needs();

        let animating = visible && (moving || fading || self.ui.wants_frame);
        self.moved = animating;
        let wakes = self.slots.iter().filter(|slot| slot.enabled).map(|slot| slot.wake);
        let wakes = wakes.chain([self.wake, self.ui.wake, self.save_due, opens_at, closes_at, arbiter::next_expiry(&self.entries, now)]);
        let wakes = wakes.chain([travels.filter(|_| visible)]);
        let wakes = wakes.chain([self.restarting.then_some(now)]).flatten();
        // (a view that has just opened or closed has new times: the next update sets them)
        let next_wake = wakes.map(|at| (at - now).max(0.0)).min_by(f64::total_cmp);
        let wants_focus = visible && self.open.as_ref().is_some_and(|open| open.wants_focus);
        let dirty = std::mem::take(&mut self.dirty);
        Update { visible, redraw: animating || dirty, animating, next_wake, wants_focus }
    }

    /// Asks every module that is on what it has to show.
    fn collect(&mut self) {
        self.entries.clear();
        let mut list = Vec::new();
        let mut unused = Outbox::default();
        for (i, slot) in self.slots.iter().enumerate().filter(|(_, slot)| slot.enabled) {
            let cx = self.facts.cx(&self.cfg, &self.env, slot.meta, Island::view_key(&self.open, i), &mut unused);
            if guarded(&mut self.broken, i, || slot.module.activities(&cx, &mut list)).is_none() {
                list.clear();
            }
            // (a module may go on listing a transient that is over: it no longer counts)
            let showing = list.drain(..).filter(|a| !matches!(a.kind, Kind::Transient { until } if until <= self.facts.now));
            self.entries.extend(showing.map(|activity| Entry { module: i, activity }));
        }
        self.retire();
        // the user's choice holds only while what was chosen is live and nothing better begins
        let holds = |(module, key, at): &mut (usize, String, f64)| {
            let mut live = self.entries.iter().filter(|e| e.activity.kind == Kind::Live);
            live.any(|e| e.module == *module && e.activity.key == *key) && !arbiter::outdone(&self.entries, (*module, key), *at)
        };
        self.picked.take_if(|picked| !holds(picked));
    }

    /// Sets what the two pieces of glass show. A change starts a cross-fade: the old
    /// content stays as a picture that fades out while the new fades in.
    fn show(&mut self, main: Option<Showing>, bubble: Option<Showing>) {
        let now = self.facts.now;
        let before = self.rendered.as_ref().map(|r| (r.main, r.bubble));
        if self.main.showing != main {
            // (without what the bubble drew where it overlaps the pill)
            let ghost = before.and_then(|(area, bubble)| self.snapshot(area, bubble));
            self.main = Face { showing: main, since: now, ghost };
            self.dirty = true;
        }
        if self.bubble.showing != bubble {
            let ghost = before.and_then(|(_, area)| self.snapshot(area?, None));
            self.bubble = Face { showing: bubble, since: now, ghost };
            self.dirty = true;
        }
    }

    /// A picture of what the last frame drew in `area`, minus `without`.
    fn snapshot(&self, area: Rect, without: Option<Rect>) -> Option<Ghost> {
        let last = self.rendered.as_ref()?;
        let (s, (ox, oy)) = (last.scale, last.origin);
        let (w, h) = (self.content.width() as i32, self.content.height() as i32);
        // pixel columns and rows of the frame that `area` covers
        let span = |from: f32, to: f32, origin: i32, limit: i32| {
            let a = ((from * s).floor() as i32 - origin).clamp(0, limit);
            (a, ((to * s).ceil() as i32 - origin).clamp(a, limit))
        };
        let ((x0, x1), (y0, y1)) = (span(area.x, area.right(), ox, w), span(area.y, area.bottom(), oy, h));
        if x0 == x1 || y0 == y1 {
            return None;
        }
        let mut picture = Surface::new((x1 - x0) as u32, (y1 - y0) as u32);
        let (stride, width) = (w as usize * 4, (x1 - x0) as usize * 4);
        let rows = self.content.data().chunks_exact(stride).skip(y0 as usize);
        for (to, from) in picture.data_mut().chunks_exact_mut(width).zip(rows) {
            to.copy_from_slice(&from[x0 as usize * 4..][..width]);
        }
        if let Some(cut) = without {
            let ((cx0, cx1), (cy0, cy1)) = (span(cut.x, cut.right(), ox + x0, x1 - x0), span(cut.y, cut.bottom(), oy + y0, y1 - y0));
            for row in picture.data_mut().chunks_exact_mut(width).take(cy1 as usize).skip(cy0 as usize) {
                row[cx0 as usize * 4..cx1 as usize * 4].fill(0);
            }
        }
        let at = vec2((ox + x0) as f32 / s, (oy + y0) as f32 / s);
        Some(Ghost { picture, at, bounds: area, since: self.facts.now })
    }

    /// The size and corner radius for what the main glass shows, within what fits on screen.
    fn measure(&mut self) -> (Size, f32) {
        let room = Anchor::of(&self.display, &self.cfg).room;
        let between = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi.max(lo)) } else { lo };
        let panel = |wanted: Size| (size(between(wanted.w, 240.0, 560.0), between(wanted.h, 120.0, 640.0)), 30.0);
        let mut unused = Outbox::default();
        let (wanted, radius) = match &self.main.showing {
            Some(Showing::Activity { module, key, presentation }) => {
                let slot = &self.slots[*module];
                let cx = self.facts.cx(&self.cfg, &self.env, slot.meta, Island::view_key(&self.open, *module), &mut unused);
                let measured = guarded(&mut self.broken, *module, || slot.module.measure(key, *presentation, &cx, &mut self.gfx));
                let wanted = measured.unwrap_or(presentation.default_size());
                match presentation {
                    Presentation::Compact | Presentation::Minimal => (size(between(wanted.w, PILL_MIN, 440.0), PILL_HEIGHT), PILL_HEIGHT / 2.0),
                    Presentation::Banner => (size(between(wanted.w, 200.0, 440.0), between(wanted.h, 48.0, 96.0)), 24.0),
                    Presentation::Expanded => panel(wanted),
                }
            }
            Some(Showing::View(view)) => {
                let mut requests = Requests::default();
                let host = Host {
                    config: &self.cfg,
                    env: &self.env,
                    autostart: self.autostart,
                    save_failed: self.save_failed,
                    refused: &self.refused,
                    slots: &mut self.slots,
                    facts: self.facts,
                    requests: &mut requests,
                };
                panel(self.views.measure(*view, &host, &mut self.gfx))
            }
            Some(Showing::Empty) | None => (size(PILL_MIN, PILL_HEIGHT), PILL_HEIGHT / 2.0),
        };
        self.retire();
        (size(wanted.w.min(room.w), wanted.h.min(room.h)), radius)
    }

    /// Moves the lit edge toward what `owner` asks for. Says whether it is moving, and
    /// when a segment that travels the edge is to move next, if one does. `others`:
    /// something else of the island moves in this update.
    fn light(&mut self, owner: Option<&Activity>, dt: f32, jump: bool, others: bool) -> (bool, Option<f64>) {
        let (now, still) = (self.facts.now, self.cfg.appearance.reduce_motion);
        let edge = &mut self.edge;
        let wanted = owner.and_then(|a| a.progress.map(|p| (p, false)).or(a.busy.then_some((BUSY_LENGTH, true))));
        let before = (edge.alpha, edge.start);
        let fade = if jump { 1.0 } else { dt / FADE_OUT as f32 };
        if let (Some((fraction, _)), Some(owner)) = (wanted, owner) {
            let percent = if fraction.is_finite() { fraction.clamp(0.0, 1.0) * 100.0 } else { 0.0 };
            if edge.alpha == 0.0 {
                edge.percent.snap(0.0); // it lights up from the top, however it last went out
            } else if (percent - edge.percent.value).abs() < 2.0 {
                // A countdown or a slow copy moves in small steps: those are taken at once,
                // or the island would be animating for as long as the activity lasts.
                edge.percent.snap(percent);
            }
            edge.percent.set(percent);
            edge.color = owner.accent;
            edge.alpha = (edge.alpha + fade).min(1.0);
        } else {
            edge.alpha = (edge.alpha - fade).max(0.0);
        }
        if jump {
            edge.percent.snap(edge.percent.target);
        }
        let mut moving = edge.percent.step(dt) | (before.0 != edge.alpha);
        let (busy, mut next) = (matches!(wanted, Some((_, true))), None);
        if busy && still {
            // reduce motion: the segment is lit and stays where it is, over the top center
            edge.start = 1.0 - BUSY_LENGTH / 2.0;
        } else if busy {
            // Work of unknown length can take hours, and a segment that moved with every
            // frame would keep the island drawing at the display's full rate all that time.
            // So by itself it moves 60 times a second, on a wake of its own, and with
            // every frame only while something else moves anyway.
            let since = now - edge.stepped;
            if others || moving || since > BUSY_STEP - 0.001 {
                edge.start = (edge.start + since.clamp(0.0, 0.05) as f32 * BUSY_SPEED).fract();
                edge.stepped = now;
            }
            next = Some(edge.stepped + BUSY_STEP);
        } else if edge.alpha == 0.0 || jump {
            edge.start = 0.0;
        } else {
            // plain progress starts at top center: a segment that was traveling finishes its turn
            edge.start = (edge.start + dt * 4.0 * BUSY_SPEED).min(edge.start.ceil());
            moving |= before.1 != edge.start;
        }
        // (a segment that has traveled on is a new picture, not a reason to draw every frame)
        self.dirty |= before.1 != self.edge.start;
        (moving, next)
    }

    /// Works out which providers the platform should run.
    fn sync_needs(&mut self) {
        let mut running = vec![Capability::Presence]; // the island's own: fullscreen apps and the lock screen
        let mut restart: Vec<Capability> = Vec::new();
        let mut unused = Outbox::default();
        for (i, slot) in self.slots.iter_mut().enumerate().filter(|(_, slot)| slot.enabled) {
            let cx = self.facts.cx(&self.cfg, &self.env, slot.meta, Island::view_key(&self.open, i), &mut unused);
            let needs = guarded(&mut self.broken, i, || slot.module.needs(&cx)).unwrap_or_default();
            // A provider reports its state when it starts. A module that begins to need one
            // that is already running for another would wait for the next change to learn
            // it, so the provider is left out for one update: the platform restarts it.
            restart.extend(needs.iter().filter(|c| !slot.needs.contains(c) && self.running.contains(c)));
            running.extend(&needs);
            slot.needs = needs;
        }
        running.sort();
        running.dedup();
        self.restarting = !restart.is_empty();
        self.needs = running.iter().copied().filter(|c| !restart.contains(c)).collect();
        self.running = running;
        self.retire();
    }

    // ---- shape ----

    /// The glass as it is now, neither swollen nor pressed in, and the room it keeps for the bubble.
    fn rest(&self) -> (Rect, f32) {
        let beside = (PILL_HEIGHT + BUBBLE_GAP) * self.bubble_out.value.clamp(0.0, 1.0);
        (Anchor::of(&self.display, &self.cfg).place(size(self.w.value.max(1.0), self.h.value.max(1.0)), beside), beside)
    }

    fn geometry(&self) -> Geometry {
        let anchor = Anchor::of(&self.display, &self.cfg);
        let out = self.bubble_out.value;
        let (rest, beside) = self.rest();
        let k = self.swell.value;
        let rect = Rect::from_center(rest.center(), size(rest.w * k, rest.h * k));
        let radius = self.radius.value.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0);
        let main = Blob { rect, radius };

        // The bubble starts as a circle tucked into the corner of the main glass, where it
        // changes nothing, and slides out to its place beside the pill.
        let half = PILL_HEIGHT / 2.0;
        let bubble = (out > 0.001).then(|| {
            let tuck = radius.max(half).min(rect.h / 2.0);
            let (edge, sign) = if anchor.edge == VEdge::Top { (rect.y, 1.0) } else { (rect.bottom(), -1.0) };
            let inside = vec2(rect.right() - tuck, edge + sign * tuck);
            let outside = vec2(rect.right() + BUBBLE_GAP + half, edge + sign * half * k);
            let center = vec2(lerp(inside.x, outside.x, out), lerp(inside.y, outside.y, out));
            Blob { rect: Rect::from_center(center, size(PILL_HEIGHT, PILL_HEIGHT)), radius: half }
        });
        // The liquid join lets go as the gap opens: at full reach the pinch-off shows cusps.
        let gap = bubble.map_or(0.0, |bubble| bubble.rect.x - rect.right());
        let merge = MERGE * (1.0 - gap / BUBBLE_GAP).clamp(0.0, 1.0);
        Geometry { main, bubble, merge, content: anchor.place(self.target, beside) }
    }

    /// Which part of the glass the logical point `at` is on.
    fn part_at(&self, at: Vec2) -> Option<Part> {
        let geo = self.geometry();
        let blobs = [geo.main, geo.bubble.unwrap_or(geo.main)];
        let glass = Glass { merge: geo.merge, ..Glass::new(&blobs[..1 + geo.bubble.is_some() as usize]) };
        let on_bubble = geo.bubble.is_some_and(|bubble| at.x >= (geo.main.rect.right() + bubble.rect.x) / 2.0);
        glass.contains(at).then_some(if on_bubble { Part::Bubble } else { Part::Pill })
    }

    // ---- render ----

    #[cfg(test)]
    pub(crate) fn pixels_held(&self) -> usize {
        [&self.content, &self.glass, &self.shadow].into_iter().chain(&self.gfx.spare).map(Surface::held).sum()
    }

    pub fn render(&mut self) -> Frame<'_> {
        let scale = self.scale();
        let geo = self.geometry();
        let blobs = [geo.main, geo.bubble.unwrap_or(geo.main)];
        let blobs = &blobs[..1 + geo.bubble.is_some() as usize];
        let around = blobs.iter().map(|blob| blob.rect).reduce(|a, b| a.union(b)).unwrap_or_default().inset(-MARGIN).scale(scale);
        let (x, y) = (around.x.floor() as i32, around.y.floor() as i32);
        // (a frame is never empty, nor larger than any screen)
        let frame = RectI { x, y, w: (around.right().ceil() as i32 - x).clamp(1, 8192), h: (around.bottom().ceil() as i32 - y).clamp(1, 8192) };
        let origin = vec2(x as f32 / scale, y as f32 / scale);

        self.content.resize(frame.w as u32, frame.h as u32);
        self.content.clear();
        (self.ui.wants_frame, self.ui.wake) = (false, None);
        self.ui.dt = (self.facts.now - self.rendered_at).clamp(0.0, self.step_cap as f64) as f32;
        self.rendered_at = self.facts.now;
        // What a widget does with a press shows in the frame after the one that saw the press.
        let input = &self.ui.input;
        self.dirty |= input.pressed || input.released || input.wheel != Vec2::default() || !input.keys.is_empty();

        let now = self.facts.now;
        let jump = self.cfg.appearance.reduce_motion;
        let mut requests = Requests::default();
        let mut outs = Vec::new();
        let mut canvas = Canvas::new(&mut self.gfx, &mut self.content, scale).with_origin(origin);
        let faces = [(&self.main, geo.content), (&self.bubble, geo.bubble.map_or(Rect::default(), |bubble| bubble.rect))];
        for (face, bounds) in faces {
            if let Some(ghost) = &face.ghost {
                let gone = ((now - ghost.since) / FADE_OUT).clamp(0.0, 1.0) as f32;
                let shrink = if jump { 1.0 } else { lerp(1.0, FADE_SCALE, gone) };
                canvas.layer(ghost.bounds, 1.0 - gone, shrink, |canvas| canvas.surface(&ghost.picture, ghost.at));
            }
            let Some(showing) = &face.showing else { continue };
            let here = face.arrived(now, jump);
            // (eased, so the content settles into place rather than stopping dead)
            let grow = if jump { 1.0 } else { lerp(FADE_SCALE, 1.0, here * (2.0 - here)) };
            canvas.layer(bounds, here, grow, |canvas| match showing {
                Showing::Empty => {}
                Showing::Activity { module, key, presentation } => {
                    let Some(slot) = self.slots.get_mut(*module).filter(|slot| slot.enabled) else { return };
                    let mut out = Outbox::default();
                    let cx = self.facts.cx(&self.cfg, &self.env, slot.meta, Island::view_key(&self.open, *module), &mut out);
                    // only the open view takes input: the pill is one button, and the island's own
                    let interactive = *presentation == Presentation::Expanded;
                    let mut ui = Ui::new(canvas, &mut self.ui, cx, bounds, interactive);
                    // One module can be in the pill and in the bubble at once, and each
                    // drawing has widgets of its own: the same id in both is two widgets.
                    let draw = || ui.scope((key, presentation), |ui| slot.module.draw(key, *presentation, ui));
                    if guarded(&mut self.broken, *module, draw).is_some() {
                        outs.push((Some(*module), out));
                    }
                }
                Showing::View(view) => {
                    let mut out = Outbox::default();
                    let cx = self.facts.cx(&self.cfg, &self.env, &SHELL, None, &mut out);
                    let mut host = Host {
                        config: &self.cfg,
                        env: &self.env,
                        autostart: self.autostart,
                        save_failed: self.save_failed,
                        refused: &self.refused,
                        slots: &mut self.slots,
                        facts: self.facts,
                        requests: &mut requests,
                    };
                    let mut ui = Ui::new(canvas, &mut self.ui, cx, bounds, true);
                    self.views.draw(*view, &mut ui, &mut host);
                    #[cfg(test)]
                    tests::as_the_view(*view, &mut ui, &mut host);
                    outs.push((None, out));
                }
            });
        }
        drop(canvas);

        let lit = self.edge.alpha > 0.0 && self.edge.percent.value > 0.0;
        let edge = lit.then(|| EdgeProgress {
            fraction: self.edge.percent.value / 100.0,
            color: self.edge.color.fade(self.edge.alpha),
            width: 2.0,
            start: self.edge.start.fract(),
        });
        let glass = Glass { origin, merge: geo.merge, edge, ..Glass::new(blobs) };
        composite_split(&self.content, &glass, &mut self.glass, &mut self.shadow, scale);
        self.rendered = Some(Rendered { origin: (x, y), scale, main: geo.main.rect, bubble: geo.bubble.map(|bubble| bubble.rect) });

        // What the drawing asked for.
        self.ui.end_frame();
        outs.extend(requests.outs.into_iter().map(|(module, out)| (Some(module), out)));
        for (module, out) in outs {
            self.absorb(module, out);
        }
        self.broken.extend(requests.broken);
        self.retire();
        for edit in requests.edits {
            self.edit_config(edit);
        }
        if let Some(reading) = requests.capture {
            // Only for the view that said so, while it is the open one: a tile on it may
            // have opened its module's view in this same frame, and that view reads nothing.
            let drawn = matches!((&self.main.showing, &self.open), (Some(Showing::View(drawn)), Some(Open { target: Target::View(open), .. })) if drawn == open);
            self.capture_keys(reading && drawn);
        }
        if let Some(view) = requests.go {
            self.open_view(Target::View(view), false);
        }
        if requests.close {
            self.close_view();
        }
        self.gfx.end_frame();
        for surface in [&mut self.content, &mut self.glass, &mut self.shadow] {
            surface.trim();
        }

        Frame { rgba: self.glass.data(), width: frame.w as u32, height: frame.h as u32, origin: (x, y), shadow: Some(self.shadow.data()) }
    }
}

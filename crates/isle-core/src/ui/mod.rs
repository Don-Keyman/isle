//! Immediate-mode widgets drawn with `gfx`.
//!
//! A module is handed a [`Ui`] when it draws. A `Ui` is a [`Canvas`] plus what widgets
//! need: the box to draw in ([`Ui::rect`]), the pointer and keys ([`Ui::input`]), the
//! module's context ([`Ui::cx`]: time, settings, `send`, `wake_in`) and a memory keyed by
//! widget id (springs, scroll positions). Nothing is retained between frames but that
//! memory: every frame the module says again what there is, and each widget call both
//! draws the widget and reports what the user did to it.
//!
//! ```ignore
//! fn draw(&mut self, _key: &str, _presentation: Presentation, ui: &mut Ui) {
//!     let (row, rest) = ui.rect().inset(THEME.pad_panel).split_top(36.0);
//!     ui.label(row, "Keep awake", &THEME.primary(THEME.body));
//!     if ui.toggle("awake", row, &mut self.awake) {
//!         ui.send(Command::KeepAwake(self.awake));
//!     }
//!     if ui.button("lock", rest.split_top(36.0).0, "Lock") {
//!         ui.send(Command::LockWorkstation);
//!     }
//! }
//! ```
//!
//! - **Layout** is plain rectangles in logical pixels: cut [`Ui::rect`] up with the
//!   `split_*` and `inset` methods of [`Rect`]. The sizes and paddings to use are in [`THEME`].
//! - **Ids** tell one widget from another between frames. Anything hashable will do: a
//!   string for a widget there is one of, `("row", i)` in a list. They only need to differ
//!   within one module.
//! - **Input** reaches widgets only in an open view (`Presentation::Expanded`) and in Home
//!   tiles. In the pill, the bubble and banners widgets draw but nothing can be clicked.
//!   The first widget drawn where a press began takes it.
//! - **The keyboard** works every clickable widget of an open view, and the module does
//!   nothing for it: Tab and Shift+Tab move a mark through them in the order they are
//!   drawn, Enter and Space click the marked one, the arrows move a marked slider. Those
//!   keys are the mark's and are not among [`Input::keys`].
//! - **Animation**: [`Ui::animate`] is a spring per id. Anything else that moves for a
//!   moment (a spinner) asks for the next frame with [`Ui::request_frame`]. Something that
//!   changes later (a countdown), or that moves for as long as it shows and need not do so
//!   at the display's rate (a spectrum; the marquee does this itself), asks with
//!   [`Ui::wake_in`]. Ask for neither and the island sleeps.
//! - For what the widgets do not cover, draw on [`Ui::canvas`] with anything in `gfx`.

mod widgets;

pub use widgets::rows;

use crate::color::Color;
use crate::geom::{Rect, Size, Vec2};
use crate::gfx::{look, Canvas, TextStyle, Weight};
use crate::modules::Cx;
use crate::spring::Spring;
use crate::sys::{Command, Key, KeyEvent};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// The design's palette, type sizes and radii, and the paddings that go with them.
pub struct Theme {
    /// Primary text.
    pub ink: Color,
    /// Secondary text.
    pub mute: Color,
    /// Signal colors, one per activity and never decorative: time, live sensor or success,
    /// progress, muted or failed, media without a cover color.
    pub amber: Color,
    pub mint: Color,
    pub sky: Color,
    pub coral: Color,
    pub violet: Color,
    /// Fill of interactive tiles: at rest (white 7%), under the pointer (11%), pressed (5%).
    pub tile: Color,
    pub tile_hover: Color,
    pub tile_pressed: Color,
    /// The unfilled part of bars, rings and switches.
    pub track: Color,
    /// Type sizes at 1x. `body` is the pill's size; nothing a person must read is under `caption`.
    pub caption: f32,
    pub small: f32,
    pub body: f32,
    pub title: f32,
    pub large: f32,
    pub display: f32,
    /// Corner radii: panels, then the controls inside them (large, small).
    pub radius_panel: f32,
    pub radius: f32,
    pub radius_small: f32,
    /// Space to keep between the edge of the glass and content: in the pill (left and
    /// right), in a banner, in an expanded panel.
    pub pad_pill: f32,
    pub pad_banner: f32,
    pub pad_panel: f32,
}

pub const THEME: Theme = Theme {
    ink: look::INK,
    mute: look::MUTE,
    amber: look::AMBER,
    mint: look::MINT,
    sky: look::SKY,
    coral: look::CORAL,
    violet: look::VIOLET,
    tile: look::TILE,
    tile_hover: Color::WHITE.with_alpha(0.11),
    tile_pressed: Color::WHITE.with_alpha(0.05),
    track: Color::WHITE.with_alpha(0.14),
    caption: look::SIZES[0],
    small: look::SIZES[1],
    body: look::SIZES[2],
    title: look::SIZES[3],
    large: look::SIZES[4],
    display: look::SIZES[5],
    radius_panel: look::PANEL_RADIUS,
    radius: look::CONTROL_RADIUS,
    radius_small: look::CONTROL_RADIUS_SMALL,
    pad_pill: 14.0,
    pad_banner: 16.0,
    pad_panel: 20.0,
};

impl Theme {
    /// The primary line: semibold, in ink.
    pub const fn primary(&self, size: f32) -> TextStyle {
        TextStyle::new(size, Weight::Semibold, self.ink)
    }

    /// The secondary line: regular, in mute.
    pub const fn secondary(&self, size: f32) -> TextStyle {
        TextStyle::new(size, Weight::Regular, self.mute)
    }
}

/// Identifies a widget from one frame to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Id(u64);

/// The pointer and keys, as of this frame.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Where the pointer is, in the logical pixels of [`Ui::rect`]. None while it is off the island.
    pub pointer: Option<Vec2>,
    /// The left button is down.
    pub down: bool,
    /// It went down since the last frame.
    pub pressed: bool,
    /// It came up since the last frame.
    pub released: bool,
    /// Where the press that is in progress (or has just ended) began.
    pub press_at: Vec2,
    /// Wheel notches since the last frame; positive y = rolled away from the user. A widget
    /// that scrolls takes them, so later widgets see none.
    pub wheel: Vec2,
    /// Keys that went down since the last frame, auto-repeats included. Not the ones the
    /// keyboard's mark takes: Tab always, and Enter, Space, Left, Right, Home and End
    /// while a control is marked. Escape is not among them as a rule either: it closes
    /// the view. The exception is one of the island's own views while it reads key
    /// combinations (`Host::capture_keys`): there every key arrives, Escape and Tab like
    /// any other, and closes or marks nothing.
    pub keys: Vec<KeyEvent>,
}

/// What a non-interactive `Ui` sees.
static NO_INPUT: Input =
    Input { pointer: None, down: false, pressed: false, released: false, press_at: Vec2 { x: 0.0, y: 0.0 }, wheel: Vec2 { x: 0.0, y: 0.0 }, keys: Vec::new() };

/// What the user did to a widget this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// The pointer is over it (and no other widget is being pressed).
    pub hovered: bool,
    /// A press that began on it is still held.
    pub pressed: bool,
    /// Pressed and released on it, or Enter or Space went down while the keyboard's mark was on it.
    pub clicked: bool,
    /// True once per press: the pointer has moved a few pixels with the button held. This is
    /// the moment to send `Command::StartDrag` for something that can be dragged out.
    /// A press that became a drag does not also click.
    pub dragged: bool,
}

/// How far a held pointer moves before the press counts as a drag (the Windows default).
const DRAG_SLOP: f32 = 4.0;
/// How thick the keyboard's mark is drawn.
const MARK: f32 = 2.0;

/// What widgets remember between frames. One per island.
#[derive(Default)]
pub(crate) struct UiState {
    pub input: Input,
    /// The widget the press in progress began on.
    active: Option<Id>,
    /// That press has already been reported as a drag.
    dragged: bool,
    /// The control the keyboard's mark is on: where Tab has put it. A press of the mouse
    /// takes it away again, so that who works with the mouse never sees it.
    pub focus: Option<Id>,
    /// The controls the last frame drew, in the order it drew them, which is the way Tab
    /// goes; and those of this frame so far.
    order: Vec<Id>,
    seen: Vec<Id>,
    /// The keys the mark took since the last frame, each with the control it is for: Tab
    /// with the one the mark came to, any other with the one that was marked when it went
    /// down, wherever the mark has gone since.
    focus_keys: Vec<(Id, Key)>,
    /// The box of the marked control, once that is drawn in a frame with a key of the
    /// mark's: a scroll area around it brings it into sight.
    reveal: Option<Rect>,
    /// Per id: a spring, or a plain number, each with the frame that last used it.
    springs: HashMap<Id, (Spring, u64)>,
    values: HashMap<Id, (f64, u64)>,
    frame: u64,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// Something drawn this frame is still moving.
    pub wants_frame: bool,
    /// When something drawn this frame wants to be drawn again (monotonic seconds).
    pub wake: Option<f64>,
    pub reduce_motion: bool,
}

impl UiState {
    /// After a frame: what happened "since the last frame" has been seen, and whatever
    /// was not drawn this frame is forgotten, so a view that reopens starts afresh.
    pub fn end_frame(&mut self) {
        let input = &mut self.input;
        // the hand has gone to the mouse: no mark until Tab asks for one again
        if input.pressed {
            self.focus = None;
        }
        (input.pressed, input.released, input.wheel) = (false, false, Vec2::default());
        input.keys.clear();
        if !input.down {
            (self.active, self.dragged) = (None, false);
        }
        self.focus_keys.clear();
        self.reveal = None;
        // (Tab goes by what is on the screen: the controls of the frame just drawn)
        std::mem::swap(&mut self.order, &mut self.seen);
        self.seen.clear();
        // A control that is gone takes the mark with it: one that comes later under its
        // name, another question's button say, is not marked before anybody went to it.
        self.focus = self.focus.filter(|id| self.order.contains(id));
        let frame = self.frame;
        self.springs.retain(|_, (_, seen)| *seen == frame);
        self.values.retain(|_, (_, seen)| *seen == frame);
        self.frame += 1;
    }

    /// The press in progress is over without a release: the view closed, or the press
    /// became a drag out of the island (Windows then sends no button-up).
    pub fn drop_press(&mut self) {
        let input = &mut self.input;
        (input.down, input.pressed, input.released) = (false, false, false);
        (self.active, self.dragged) = (None, false);
    }

    /// A key went down in the open view. The keyboard's mark takes the keys that work it,
    /// and the view reads the others in `input.keys`: no key does both.
    pub fn key(&mut self, key: KeyEvent) {
        // (with Ctrl, Alt or Win held a key is a combination, and the view's to read)
        let plain = !(key.mods.ctrl || key.mods.alt || key.mods.win);
        // A mark whose control the last frame did not draw is no mark: it presses nothing.
        let marked = self.focus.and_then(|id| self.order.iter().position(|&drawn| drawn == id));
        match (key.key, self.focus) {
            (Key::Tab, _) if plain => {
                let (n, back) = (self.order.len(), key.mods.shift);
                let next = match marked {
                    Some(at) => (at + if back { n - 1 } else { 1 }) % n,
                    None if back => n.saturating_sub(1),
                    None => 0,
                };
                self.focus = self.order.get(next).copied();
                self.focus_keys.extend(self.focus.map(|to| (to, Key::Tab)));
            }
            (Key::Enter | Key::Space | Key::Left | Key::Right | Key::Home | Key::End, Some(on)) if plain && marked.is_some() => {
                // (what a held Enter or Space repeats is no second press: a switch would flicker)
                if !(key.repeat && matches!(key.key, Key::Enter | Key::Space)) {
                    self.focus_keys.push((on, key.key));
                }
            }
            _ => self.input.keys.push(key),
        }
    }
}

/// The drawing and input context a module gets in `draw` and `draw_tile`. See the module docs.
pub struct Ui<'a, 'c> {
    canvas: &'a mut Canvas<'c>,
    st: &'a mut UiState,
    /// The module's context: `ui.cx.now`, `ui.cx.wall`, `ui.cx.flag("..")`, and the same
    /// `send`, `wake_in`, `open` and `close` as in `event` and `tick`.
    pub cx: Cx<'a>,
    rect: Rect,
    /// Mixed into every id, so that two modules (or two list rows) can use the same names.
    seed: u64,
    interactive: bool,
    /// The scroll area being drawn in: the pointer counts only inside it.
    clip: Option<Rect>,
}

impl<'a, 'c> Ui<'a, 'c> {
    pub(crate) fn new(canvas: &'a mut Canvas<'c>, st: &'a mut UiState, cx: Cx<'a>, rect: Rect, interactive: bool) -> Ui<'a, 'c> {
        let seed = hash(0, cx.meta.id);
        Ui { canvas, st, cx, rect, seed, interactive, clip: None }
    }

    /// The box to draw in, in logical pixels: the whole pill, bubble, banner, panel or tile.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The canvas, for drawing what no widget covers. Same coordinates as [`rect`](Self::rect).
    pub fn canvas(&mut self) -> &mut Canvas<'c> {
        self.canvas
    }

    /// The pointer and keys. Empty where widgets cannot be used (pill, bubble, banner).
    pub fn input(&self) -> &Input {
        if self.interactive {
            &self.st.input
        } else {
            &NO_INPUT
        }
    }

    /// Monotonic seconds: `ui.cx.now`.
    pub fn now(&self) -> f64 {
        self.cx.now
    }

    /// Seconds since the previous frame, for motion that is stepped frame by frame. It is
    /// capped, so that a pause is not taken in one stride: at 0.05 while the island is
    /// animating, and at one frame of the display (1/165 s at 165 Hz) in a frame whose
    /// update follows one that was not animating. That is the first frame after a sleep,
    /// and it is also every frame of something drawn on [`wake_in`](Self::wake_in) alone,
    /// however far apart those frames are: there, take the time from [`now`](Self::now).
    pub fn dt(&self) -> f32 {
        self.st.dt
    }

    /// The user asked for less motion: skip what only moves for show.
    pub fn reduce_motion(&self) -> bool {
        self.st.reduce_motion
    }

    /// Hands a command to the platform.
    pub fn send(&mut self, command: Command) {
        self.cx.send(command);
    }

    /// Asks for another frame right after this one. Call it every frame while something
    /// moves; stop calling it and the island goes back to sleep. It holds the island at
    /// the display's rate: for what moves for as long as it shows, `wake_in(1.0 / 60.0)`.
    pub fn request_frame(&mut self) {
        self.st.wants_frame = true;
    }

    /// Asks to be drawn again in this many seconds: for what changes later without
    /// moving meanwhile (a countdown's next digit, a marquee at rest), and with a sixtieth
    /// of a second for what moves all the time it shows (a marquee that scrolls). Call it
    /// on every frame it applies to; the earliest request of a frame stands. This is not
    /// the module's `tick`: for that, `ui.cx.wake_in`. NaN or an infinity asks for nothing.
    pub fn wake_in(&mut self, secs: f64) {
        // (as a time, NaN would be "now" on every frame: a redraw a frame)
        if secs.is_finite() {
            let at = self.cx.now + secs.max(0.0);
            self.st.wake = Some(self.st.wake.map_or(at, |earlier| earlier.min(at)));
        }
    }

    /// Opens the module's expanded view with this key. From a Home tile: `ui.open("")`.
    pub fn open(&mut self, key: &str) {
        self.cx.open(key);
    }

    /// Closes the open view.
    pub fn close(&mut self) {
        self.cx.close();
    }

    /// The id for `source` in this module (and list row, see [`scope`](Self::scope)).
    pub fn id(&self, source: impl Hash) -> Id {
        Id(hash(self.seed, source))
    }

    /// Size of `text` on one line: (advance width, line height).
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> Size {
        self.canvas.gfx().measure(text, style)
    }

    /// A value that follows `target` with the island's spring (0.38 s, slight overshoot),
    /// remembered under `id`. It starts at the first target it is given, so nothing
    /// animates just for appearing. Call it once per frame per id. NaN or an infinity is
    /// not taken as a target: the value goes on to the last target that was a number, or
    /// is 0 if there has been none.
    pub fn animate(&mut self, id: impl Hash, target: f32) -> f32 {
        let id = self.id(id);
        self.spring(id, target, Spring::new(target))
    }

    /// The spring behind `animate`; `fresh` is what it starts as when `id` is new.
    fn spring(&mut self, id: Id, target: f32, mut fresh: Spring) -> f32 {
        // NaN or an infinity must not get into a spring: it would never leave, the spring
        // would never rest, and the island would draw at full rate for as long as the
        // widget is on screen. So no spring starts on one or takes one as its target.
        if !fresh.value.is_finite() {
            fresh.snap(0.0);
        }
        let st = &mut *self.st;
        let (spring, seen) = st.springs.entry(id).or_insert((fresh, st.frame));
        *seen = st.frame;
        if target.is_finite() {
            spring.set(target);
        }
        if st.reduce_motion {
            spring.snap(spring.target);
        } else if spring.step(st.dt) {
            st.wants_frame = true;
        }
        spring.value
    }

    /// A number remembered under `id`, starting as `initial`.
    fn memory(&mut self, id: Id, initial: f64) -> &mut f64 {
        let frame = self.st.frame;
        let (value, seen) = self.st.values.entry(id).or_insert((initial, frame));
        *seen = frame;
        value
    }

    /// Seconds for which `id` has been asked about in every frame drawn: 0 in the first.
    /// A frame that does not ask ends the count. For what must have been in sight for a
    /// while before a click on it counts, such as a button that answers a question: put
    /// where it is and what it says into `id`, and the count begins anew when either
    /// changes under the pointer.
    pub fn shown_for(&mut self, id: impl Hash) -> f64 {
        let (id, now) = (self.id(id), self.now());
        now - *self.memory(id, now)
    }

    /// Runs `f` with `rect` as the box to draw in.
    pub fn child(&mut self, rect: Rect, f: impl FnOnce(&mut Ui)) {
        let mut child = Ui { rect, ..self.reborrow() };
        f(&mut child);
    }

    /// Runs `f` with ids of its own: the same widget ids can then be used again in every
    /// row of a list. `id` is the row's.
    pub fn scope(&mut self, id: impl Hash, f: impl FnOnce(&mut Ui)) {
        let mut child = Ui { seed: hash(self.seed, id), ..self.reborrow() };
        f(&mut child);
    }

    /// Draws a group as one: faded by `opacity` and scaled by `scale` about the center of
    /// `bounds`, and cut to `bounds`. See `Canvas::layer` for what it costs.
    pub fn layer(&mut self, bounds: Rect, opacity: f32, scale: f32, f: impl FnOnce(&mut Ui)) {
        let Ui { canvas, st, cx, rect, seed, interactive, clip } = self;
        canvas.layer(bounds, opacity, scale, |canvas| {
            let mut child = Ui { canvas, st, cx: cx.reborrow(), rect: *rect, seed: *seed, interactive: *interactive, clip: *clip };
            f(&mut child);
        });
    }

    /// Runs `f` as another module: its context, its ids, its box. For views that show
    /// modules' tiles.
    pub(crate) fn nested(&mut self, cx: Cx, rect: Rect, f: impl FnOnce(&mut Ui)) {
        let seed = hash(1, cx.meta.id);
        let mut child = Ui { canvas: self.canvas, st: self.st, cx, rect, seed, interactive: self.interactive, clip: self.clip };
        f(&mut child);
    }

    fn reborrow(&mut self) -> Ui<'_, 'c> {
        Ui {
            canvas: self.canvas,
            st: self.st,
            cx: self.cx.reborrow(),
            rect: self.rect,
            seed: self.seed,
            interactive: self.interactive,
            clip: self.clip,
        }
    }

    /// True if the pointer is over `rect` (and inside the scroll area being drawn in).
    pub fn hovered(&self, rect: Rect) -> bool {
        self.interactive && self.st.input.pointer.is_some_and(|p| self.reaches(rect, p))
    }

    /// Whether a point is in `rect`, and in the scroll area being drawn in.
    fn reaches(&self, rect: Rect, p: Vec2) -> bool {
        rect.contains(p) && self.clip.is_none_or(|clip| clip.contains(p))
    }

    /// Makes `rect` something that can be hovered, pressed, clicked and dragged, and says
    /// which of those is happening. Every clickable widget is built on this; use it
    /// directly for a click target of your own drawing. The keyboard reaches it like any
    /// widget, and its mark is drawn here, at the edge of `rect` with a tile's corners:
    /// call this after drawing what would cover that edge.
    pub fn interact(&mut self, id: impl Hash, rect: Rect) -> Response {
        self.interact_with_radius(id, rect, THEME.radius)
    }

    /// [`interact`](Self::interact) for a shape with other corners than a tile's, so
    /// that the keyboard's mark follows them.
    pub fn interact_with_radius(&mut self, id: impl Hash, rect: Rect, radius: f32) -> Response {
        let id = self.id(id);
        let response = self.respond(id, rect);
        self.mark(id, rect, radius);
        response
    }

    /// Draws the keyboard's mark if it is on the control `id`: a ring in ink along the
    /// inside of `rect`, where no scroll area cuts it and no neighbor is under it.
    fn mark(&mut self, id: Id, rect: Rect, radius: f32) {
        if self.st.focus == Some(id) {
            self.canvas.stroke_rrect(rect, radius, MARK, THEME.ink);
        }
    }

    /// For the tests of views: how many controls this frame has drawn so far, and which
    /// of them, counted in that order, the keyboard's mark is on.
    #[cfg(test)]
    pub(crate) fn marked(&self) -> (Option<usize>, usize) {
        let drawn = &self.st.seen;
        (self.st.focus.and_then(|id| drawn.iter().position(|&control| control == id)), drawn.len())
    }

    fn respond(&mut self, id: Id, rect: Rect) -> Response {
        let over = self.hovered(rect);
        if !self.interactive {
            return Response::default();
        }
        // (where the press began, not where the pointer is by now: after a stall a press, a
        // move and a release can all arrive before the next frame)
        let began = self.reaches(rect, self.st.input.press_at);
        let st = &mut *self.st;
        if began && st.input.pressed && st.active.is_none() {
            st.active = Some(id);
        }
        let mine = st.active == Some(id);
        let moved = st.input.pointer.is_some_and(|p| (p - st.input.press_at).length() > DRAG_SLOP);
        let dragged = mine && st.input.down && moved && !st.dragged;
        st.dragged |= dragged;
        // The keyboard: one more control on Tab's way, and Enter or Space on the marked one is a click.
        st.seen.push(id);
        let marked = st.focus == Some(id);
        // (pressed for this one, also if Tab has taken the mark on before this frame)
        let keyed = st.focus_keys.iter().any(|(on, key)| *on == id && matches!(key, Key::Enter | Key::Space));
        // (Tab came to it, or a key works it: either way it is to be seen)
        if marked && !st.focus_keys.is_empty() {
            st.reveal = Some(rect);
        }
        // (what that click does shows in the next frame, as with one of the mouse)
        st.wants_frame |= keyed;
        Response {
            hovered: over && (mine || st.active.is_none()),
            pressed: mine && st.input.down,
            clicked: mine && st.input.released && over && !st.dragged || keyed,
            dragged,
        }
    }

    /// The wheel notches turned over `rect` since the last frame, taken so that no other
    /// widget scrolls by them too.
    fn take_wheel(&mut self, rect: Rect) -> f32 {
        if self.hovered(rect) {
            std::mem::take(&mut self.st.input.wheel.y)
        } else {
            0.0
        }
    }
}

fn hash(seed: u64, source: impl Hash) -> u64 {
    // (DefaultHasher::new() always starts from the same keys, so ids are stable)
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (seed, source).hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::app::WallClock;
    use crate::config::Config;
    use crate::geom::rect;
    use crate::gfx::{Gfx, Icon, Surface};
    use crate::modules::{ModuleMeta, Outbox};
    use crate::sys::Modifiers;

    static META: ModuleMeta = ModuleMeta {
        id: "test",
        name: "Test",
        about: "For the tests.",
        icon: Icon::Circle,
        default_enabled: true,
        hidden: false,
        options: &[],
    };

    /// A 300 x 200 surface, a widget memory and a clock, for drawing frame after frame.
    pub struct Bench {
        pub gfx: Gfx,
        pub surface: Surface,
        pub st: UiState,
        pub out: Outbox,
        pub now: f64,
        config: Config,
    }

    impl Bench {
        pub fn new() -> Bench {
            Bench {
                gfx: Gfx::new(),
                surface: Surface::new(300, 200),
                st: UiState::default(),
                out: Outbox::default(),
                now: 0.0,
                config: Config::default(),
            }
        }

        /// One frame, 1/60 s after the last.
        pub fn frame<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
            self.now += 1.0 / 60.0;
            self.st.dt = 1.0 / 60.0;
            (self.st.wants_frame, self.st.wake) = (false, None);
            self.surface.clear();
            let wall = WallClock { unix_secs: 0.0, utc_offset_secs: 0 };
            let cx = Cx {
                now: self.now,
                wall,
                config: &self.config,
                data_dir: None,
                session: None,
                visible: true,
                home_open: false,
                any_view_open: false,
                view: None,
                meta: &META,
                out: &mut self.out,
            };
            let mut canvas = Canvas::new(&mut self.gfx, &mut self.surface, 1.0);
            let result = f(&mut Ui::new(&mut canvas, &mut self.st, cx, rect(0.0, 0.0, 300.0, 200.0), true));
            self.st.end_frame();
            result
        }

        pub fn move_to(&mut self, x: f32, y: f32) {
            self.st.input.pointer = Some(Vec2 { x, y });
        }

        pub fn press(&mut self, x: f32, y: f32) {
            self.move_to(x, y);
            let input = &mut self.st.input;
            (input.down, input.pressed, input.press_at) = (true, true, Vec2 { x, y });
        }

        pub fn release(&mut self) {
            (self.st.input.down, self.st.input.released) = (false, true);
        }

        /// A key goes down, with Shift held or not.
        pub fn key(&mut self, key: Key, shift: bool) {
            self.st.key(KeyEvent { key, down: true, repeat: false, mods: Modifiers { shift, ..Modifiers::default() } });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Bench;
    use super::*;
    use crate::geom::rect;
    use crate::sys::Modifiers;
    use Key::*;

    const A: Rect = rect(10.0, 10.0, 80.0, 30.0);
    const B: Rect = rect(110.0, 10.0, 80.0, 30.0);
    const C: Rect = rect(10.0, 60.0, 80.0, 30.0);

    #[test]
    fn a_click_is_a_press_and_a_release_on_the_same_widget() {
        let mut bench = Bench::new();
        let both = |ui: &mut Ui| (ui.interact("a", A), ui.interact("b", B));
        bench.move_to(20.0, 20.0);
        let (a, b) = bench.frame(both);
        assert!(a.hovered && !a.pressed && !a.clicked && !b.hovered);
        bench.press(20.0, 20.0);
        let (a, _) = bench.frame(both);
        assert!(a.pressed && !a.clicked);
        bench.release();
        let (a, b) = bench.frame(both);
        assert!(a.clicked && !a.pressed && !b.clicked);
        assert!(!bench.frame(both).0.clicked, "a click is reported once");

        // press on one, release on the other: nobody is clicked, and the other is not even hovered meanwhile
        bench.press(20.0, 20.0);
        bench.frame(both);
        bench.move_to(112.0, 12.0);
        let (a, b) = bench.frame(both);
        assert!(a.pressed && !a.hovered && !b.hovered);
        bench.release();
        let (a, b) = bench.frame(both);
        assert!(!a.clicked && !b.clicked);

        // press, move and release between two frames: the click is the first widget's or nobody's
        bench.press(20.0, 20.0);
        bench.move_to(120.0, 20.0);
        bench.release();
        let (a, b) = bench.frame(both);
        assert!(!a.clicked && !b.clicked, "it began on a and ended on b");
        bench.press(20.0, 20.0);
        bench.move_to(22.0, 20.0);
        bench.release();
        assert!(bench.frame(both).0.clicked, "began and ended on a");

        // down and up between two frames is still a click
        bench.press(120.0, 20.0);
        bench.release();
        assert!(bench.frame(both).1.clicked);
    }

    #[test]
    fn a_press_that_moves_is_a_drag_once_and_not_a_click() {
        let mut bench = Bench::new();
        let a = |ui: &mut Ui| ui.interact("a", A);
        bench.press(20.0, 20.0);
        assert!(!bench.frame(a).dragged);
        bench.move_to(23.0, 20.0);
        assert!(!bench.frame(a).dragged, "3 px is still a click");
        bench.move_to(26.0, 22.0);
        assert!(bench.frame(a).dragged);
        bench.move_to(60.0, 22.0);
        assert!(!bench.frame(a).dragged, "reported once per press");
        bench.release();
        assert!(!bench.frame(a).clicked, "a drag does not end in a click");
        // the next press starts clean
        bench.press(20.0, 20.0);
        bench.release();
        assert!(bench.frame(a).clicked);
        // and a press that the island ends itself (a drag out) leaves nothing held
        bench.press(20.0, 20.0);
        bench.frame(a);
        bench.st.drop_press();
        let after = bench.frame(a);
        assert!(!after.pressed && !after.clicked);
    }

    #[test]
    fn ids_are_stable_and_scoped() {
        let mut bench = Bench::new();
        let first = bench.frame(|ui| ui.id("x"));
        bench.frame(|ui| {
            assert_eq!(ui.id("x"), first, "the same from frame to frame");
            assert_ne!(ui.id("y"), first);
            assert_ne!(ui.id(("x", 1)), ui.id(("x", 2)));
            let outer = ui.id("x");
            ui.scope(7, |ui| assert_ne!(ui.id("x"), outer, "a scope has ids of its own"));
            ui.child(A, |ui| {
                assert_eq!(ui.id("x"), outer, "a child box does not");
                assert_eq!(ui.rect(), A);
            });
        });
    }

    #[test]
    fn animate_starts_at_its_first_target_then_follows_and_settles() {
        let mut bench = Bench::new();
        assert_eq!(bench.frame(|ui| ui.animate("v", 10.0)), 10.0);
        assert!(!bench.st.wants_frame, "nothing moves on first sight");
        let moving = bench.frame(|ui| ui.animate("v", 50.0));
        assert!(moving > 10.0 && moving < 50.0 && bench.st.wants_frame);
        let mut frames = 0;
        while bench.frame(|ui| ui.animate("v", 50.0)) != 50.0 {
            frames += 1;
            assert!(frames < 300, "never settled");
        }
        assert!(!bench.st.wants_frame, "a settled spring asks for no more frames");
        // not drawn for a frame: forgotten, so it starts afresh
        bench.frame(|_| {});
        assert_eq!(bench.frame(|ui| ui.animate("v", 80.0)), 80.0);
        bench.st.reduce_motion = true;
        assert_eq!(bench.frame(|ui| ui.animate("v", 5.0)), 5.0, "reduce motion jumps");
    }

    #[test]
    fn a_ui_that_is_not_interactive_sees_no_input() {
        let mut bench = Bench::new();
        bench.press(20.0, 20.0);
        bench.release();
        bench.frame(|ui| {
            let Ui { canvas, st, cx, rect, .. } = ui;
            let mut passive = Ui::new(canvas, st, cx.reborrow(), *rect, false);
            assert_eq!(passive.interact("a", A), Response::default());
            assert!(passive.input().pointer.is_none() && !passive.hovered(A));
        });
        bench.key(Tab, false);
        bench.frame(|_| {});
        assert_eq!(bench.st.focus, None, "and what it draws is nothing Tab could go to");
    }

    // ---- the keyboard ----

    /// Three controls, drawn in the order a, b, c. Which of them was clicked, and the keys the view may read.
    fn three(ui: &mut Ui) -> ([bool; 3], Vec<Key>) {
        let clicked = [("a", A), ("b", B), ("c", C)].map(|(id, at)| ui.interact(id, at).clicked);
        (clicked, ui.input().keys.iter().map(|event| event.key).collect())
    }

    /// The control the mark is on after this key and a frame: 0 for a, 1 for b, 2 for c.
    fn marked(bench: &mut Bench, key: Key, shift: bool) -> Option<usize> {
        bench.key(key, shift);
        bench.frame(three);
        let ids = bench.st.order.clone();
        bench.st.focus.map(|id| ids.iter().position(|&drawn| drawn == id).expect("the mark is on a control that is drawn"))
    }

    /// Whether the mark shows on b: the ring runs along the inside of its edge.
    fn ring_on_b(bench: &Bench) -> bool {
        bench.surface.pixel(150, 11) == [245, 245, 247, 255]
    }

    #[test]
    fn tab_marks_the_controls_in_the_order_they_are_drawn_and_wraps_around() {
        let mut bench = Bench::new();
        bench.frame(three);
        assert!(bench.st.focus.is_none() && !ring_on_b(&bench), "no mark before a key asks for one");
        let forth: Vec<_> = (0..7).map(|_| marked(&mut bench, Tab, false)).collect();
        assert_eq!(forth, [0, 1, 2, 0, 1, 2, 0].map(Some), "the first Tab marks the first control, and after the last comes the first");
        let back: Vec<_> = (0..4).map(|_| marked(&mut bench, Tab, true)).collect();
        assert_eq!(back, [2, 1, 0, 2].map(Some), "Shift+Tab goes the other way, from the first to the last");
        assert_eq!(marked(&mut bench, Tab, true), Some(1));
        assert!(ring_on_b(&bench), "the mark is drawn on the control it is on");
        assert!(!bench.st.wants_frame, "and asks for no frame while it stays there");

        // two presses of Tab between two frames are two steps
        bench.key(Tab, false);
        assert_eq!(marked(&mut bench, Tab, false), Some(0));
        // where nothing is marked, Shift+Tab begins at the end
        let mut fresh = Bench::new();
        fresh.frame(three);
        assert_eq!(marked(&mut fresh, Tab, true), Some(2));
        // and where there is no control at all, Tab marks nothing
        let mut empty = Bench::new();
        empty.key(Tab, false);
        empty.frame(|_| {});
        assert_eq!(empty.st.focus, None);
    }

    #[test]
    fn enter_and_space_click_the_marked_control_once() {
        let mut bench = Bench::new();
        bench.frame(three);
        assert_eq!(marked(&mut bench, Tab, false), Some(0));
        assert_eq!(marked(&mut bench, Tab, false), Some(1));
        for key in [Enter, Space] {
            bench.key(key, false);
            assert_eq!(bench.frame(three).0, [false, true, false], "{key:?} clicks what is marked, and nothing else");
            assert!(bench.st.wants_frame, "what the click did shows in the next frame");
            assert_eq!(bench.frame(three).0, [false; 3], "{key:?}: once");
            // what a held key repeats is no second click
            bench.st.key(KeyEvent { key, down: true, repeat: true, mods: Modifiers::default() });
            assert_eq!(bench.frame(three), ([false; 3], vec![]), "{key:?}: nor does the repeat reach the view");
        }
        // the mouse still clicks as before, the marked control and the others
        bench.press(20.0, 20.0);
        bench.release();
        assert_eq!(bench.frame(three).0, [true, false, false]);
    }

    #[test]
    fn a_key_is_the_marks_or_the_views_and_never_both() {
        let mut bench = Bench::new();
        bench.frame(three);
        // nothing is marked: every key but Tab is the view's to read, as before
        for key in [Enter, Space, Left, Right, Home, End, Char('a')] {
            bench.key(key, false);
        }
        assert_eq!(bench.frame(three), ([false; 3], vec![Enter, Space, Left, Right, Home, End, Char('a')]));
        assert_eq!(marked(&mut bench, Tab, false), Some(0));
        // a control is marked: the keys that work it are its own
        for key in [Tab, Enter, Space, Left, Right, Home, End, Char('a'), Up, Backspace] {
            bench.key(key, false);
        }
        assert_eq!(bench.frame(three), ([false, true, false], vec![Char('a'), Up, Backspace]), "Tab went on to b, and Enter clicked it");
        // with Ctrl, Alt or Win held a key is a combination: the view's, and the mark stays
        let held = Modifiers::default();
        for mods in [Modifiers { ctrl: true, ..held }, Modifiers { alt: true, ..held }, Modifiers { win: true, ..held }] {
            bench.st.key(KeyEvent { key: Tab, down: true, repeat: false, mods });
            bench.st.key(KeyEvent { key: Enter, down: true, repeat: false, mods });
            assert_eq!(bench.frame(three), ([false; 3], vec![Tab, Enter]), "{mods:?}");
        }
        assert_eq!(marked(&mut bench, Tab, true), Some(0), "it was on b all along");
    }

    #[test]
    fn a_key_presses_the_control_that_was_marked_when_it_went_down() {
        let mut bench = Bench::new();
        bench.frame(three);
        assert_eq!(marked(&mut bench, Tab, false), Some(0));
        // Enter, and Tab before the next frame: a is pressed, though the mark is on b by then
        bench.key(Enter, false);
        bench.key(Tab, false);
        assert_eq!(bench.frame(three).0, [true, false, false]);
        assert!(ring_on_b(&bench), "the mark went on");
        // Tab first: the key is for where the mark came to
        bench.key(Tab, false);
        bench.key(Space, false);
        assert_eq!(bench.frame(three).0, [false, false, true]);
    }

    #[test]
    fn shown_for_counts_for_as_long_as_every_frame_asks() {
        let mut bench = Bench::new();
        let seen: Vec<f64> = (0..3).map(|_| bench.frame(|ui| ui.shown_for(("answers", 7)))).collect();
        assert!(seen[0] == 0.0 && (seen[2] - 2.0 / 60.0).abs() < 1e-9, "{seen:?}");
        // in another place or with another text it is another thing, with a count of its own
        let (first, other) = bench.frame(|ui| (ui.shown_for(("answers", 7)), ui.shown_for(("answers", 8))));
        assert!(first > 0.0 && other == 0.0);
        // a frame that does not ask ends the count
        bench.frame(|_| {});
        assert_eq!(bench.frame(|ui| ui.shown_for(("answers", 7))), 0.0);
    }

    #[test]
    fn a_press_of_the_mouse_takes_the_mark_away() {
        let mut bench = Bench::new();
        bench.frame(three);
        marked(&mut bench, Tab, false);
        assert_eq!(marked(&mut bench, Tab, false), Some(1));
        assert!(ring_on_b(&bench));
        bench.press(200.0, 150.0); // on no control at all
        bench.frame(three);
        bench.release();
        bench.frame(three);
        assert!(bench.st.focus.is_none() && !ring_on_b(&bench), "who works with the mouse sees no mark");
        // Enter then clicks nothing: it is a key for the view again
        bench.key(Enter, false);
        assert_eq!(bench.frame(three), ([false; 3], vec![Enter]));
        assert_eq!(marked(&mut bench, Tab, false), Some(0), "and the next Tab begins at the first control");
        // moving the pointer, or turning the wheel, is not a press
        bench.move_to(150.0, 20.0);
        bench.st.input.wheel.y = 1.0;
        bench.frame(three);
        assert!(bench.st.focus.is_some());
    }

    #[test]
    fn a_mark_whose_control_is_gone_presses_nothing() {
        let mut bench = Bench::new();
        let without_b = |ui: &mut Ui| (ui.interact("a", A).clicked, ui.interact("c", C).clicked, ui.input().keys.len());
        bench.frame(three);
        marked(&mut bench, Tab, false);
        assert_eq!(marked(&mut bench, Tab, false), Some(1));
        bench.frame(without_b);
        // back again, it is not marked: nobody went to it
        bench.frame(three);
        assert!(bench.st.focus.is_none() && !ring_on_b(&bench));
        // nothing is marked: Enter is the view's, and nothing is clicked in b's place
        bench.key(Enter, false);
        assert_eq!(bench.frame(without_b), (false, false, 1));
        // and Tab begins again at the first control
        bench.key(Tab, false);
        bench.frame(without_b);
        assert_eq!(bench.st.focus, bench.st.order.first().copied());
        assert!(bench.st.focus.is_some());
    }
}

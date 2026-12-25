# Writing a module

A module is one kind of thing the island can show: the clock, media, timers, a download.
It lives in one file, `crates/isle-core/src/modules/<id>.rs`, which exports
`pub fn new() -> Box<dyn Module>`. A new one takes three lines in `modules/mod.rs` beside
it: `pub mod <id>;`, `<id>::new` in `REGISTRY` (the order there is the order in Settings
and on Home), and the count in the test `every_module_has_a_distinct_id_and_plain_copy`.
Settings, Home, the config file and the pipe take it from the registry.

A module never touches the operating system, the window or the island's shape. It is told
what happens (`event`), says what it wants on the island (`activities`), and draws that
when asked (`draw`). Everything runs headless, so you can see and test all of it in the
simulator without Windows.

Contents: [see it first](#see-it-first) · [the clock, line by line](#the-worked-example-the-clock) ·
[the trait](#the-trait-and-when-each-method-runs) · [the context](#the-context-cx) ·
[activities](#activities) · [presentations and layout](#the-presentations-and-how-to-lay-them-out) ·
[widgets](#the-ui-and-its-widgets) · [events, providers, commands](#events-providers-and-commands) ·
[pipe, hotkeys, clicks, views](#the-pipe-hotkeys-clicks-and-views) · [options and files](#options-and-state-on-disk) ·
[testing](#testing) · [scenarios](#scenarios-and-contact-sheets) · [rules and traps](#rules-and-traps)

## See it first

```
cargo run -p isle-core --bin isle-sim -- list            # every scenario there is
cargo run -p isle-core --bin isle-sim -- clock out       # all of one module's scenarios
cargo run -p isle-core --bin isle-sim -- shell-bubble out
cargo test -p isle-core clock                            # one module's tests
```

Each scenario writes one PNG contact sheet. Open it and look at it:
that is how you see your module. The `shell-*` scenarios show what the island does with
activities in general (taking the pill, the bubble, the lit edge, banners, hostile text);
look at a few before you design yours. On Linux the font is not the
one of Windows: before you call a design finished, run the scenarios on Windows (see
[On Windows](#on-windows)).

## The worked example: the clock

`modules/clock.rs` is a complete module in about a hundred lines. It shows the time in
the pill while nothing else is going on, has three options, and sleeps between minutes.

```rust
static META: ModuleMeta = ModuleMeta {
    id: "clock",                                   // config key, pipe target, hotkey prefix
    name: "Clock",                                 // Settings shows these two
    about: "The time while nothing else is going on.",
    icon: Icon::Clock,
    default_enabled: true,
    hidden: false,
    options: &[                                    // Settings draws these; nothing else to do
        OptionSpec {
            key: "format",
            label: "Time format",
            kind: OptionKind::Choice { choices: &[("12h", "12-hour"), ("24h", "24-hour")], default: "12h" },
        },
        OptionSpec { key: "date", label: "Show weekday and day", kind: OptionKind::Toggle { default: false } },
        OptionSpec { key: "seconds", label: "Show seconds", kind: OptionKind::Toggle { default: false } },
    ],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Clock)
}

struct Clock;                                      // no state: the wall clock and the options are all it shows
```

What the pill says comes from the context: `cx.wall` is the time of day (the core never
asks the OS itself, so the simulator can set it), and `cx.flag` / `cx.choice` read the
module's own options with their defaults.

```rust
fn texts(cx: &Cx) -> (Option<String>, String) {
    let t = cx.wall.local();
    let mut time = match cx.choice("format") {
        "24h" => format!("{:02}:{:02}", t.hour, t.minute),
        _ => format!("{}:{:02}", (t.hour + 11) % 12 + 1, t.minute),
    };
    if cx.flag("seconds") {
        time += &format!(":{:02}", t.second);
    }
    let date = cx.flag("date").then(|| format!("{} {}", WEEKDAYS[t.weekday as usize % 7], t.day));
    (date, time)
}
```

**Waking.** Nothing calls a module on a timer. The clock asks to be woken exactly when
its text changes next, and asks again each time it is woken. Between wakes the island
sleeps: no polling, no redraws. `tick` also runs when settings change, which is how the
clock notices that seconds were switched on.

```rust
fn start(&mut self, cx: &mut Cx) {
    self.tick(cx);
}

fn tick(&mut self, cx: &mut Cx) {
    let step = if cx.flag("seconds") { 1.0 } else { 60.0 };
    cx.wake_in(step - cx.wall.local_secs().rem_euclid(step));
}
```

**What to show.** `activities` is asked on every update and answers from scratch. The
clock has one live activity at priority 0, which is filler: it owns the pill only while
nothing else is live. It steps aside when the user picked another idle style.

```rust
fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
    if cx.config.appearance.idle == IdleStyle::Clock {
        out.push(Activity::live("time", 0, 0.0));
    }
}
```

**How big.** For the pill, `measure` answers with the width of the content plus the
pill's padding. The island clamps it (96 to 440) and springs the glass to it.

```rust
fn measure(&self, _key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
    if presentation != Presentation::Compact {
        return presentation.default_size();
    }
    let (date, time) = texts(cx);
    let mut width = gfx.measure(&time, &THEME.primary(THEME.body)).w;
    if let Some(date) = date {
        width += gfx.measure(&date, &THEME.secondary(THEME.body)).w + GAP;
    }
    size(width + 2.0 * THEME.pad_pill, presentation.default_size().h)
}
```

**Drawing.** `ui.rect()` is the whole pill. The clock keeps `THEME.pad_pill` clear at
both ends and puts the secondary text (regular, mute) left and the primary (semibold,
ink) right; alone, the time is centered. `ui.cx` is the same context as everywhere else.

```rust
fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
    if presentation == Presentation::Minimal {
        return ui.icon(ui.rect().inset(9.0), Icon::Clock, THEME.mute);
    }
    let (date, time) = texts(&ui.cx);
    let row = ui.rect().inset_xy(THEME.pad_pill, 0.0);
    match date {
        Some(date) => {
            ui.label(row, &date, &THEME.secondary(THEME.body));
            ui.label_in(row, &time, Align::Right, &THEME.primary(THEME.body));
        }
        None => drop(ui.label_in(row, &time, Align::Center, &THEME.primary(THEME.body))),
    }
}
```

**Seeing and testing it.** A scenario drives the simulator and takes pictures; a test
drives it and looks at state. Both are in the file: `scenarios()` returns the scenario
that `isle-sim clock <dir>` renders, and the tests check the text, the wake time, and the
module on the island:

```rust
#[test]
fn on_the_island_it_fills_the_pill_and_follows_its_options() {
    let mut sim = Sim::new().with_modules(&[new]); // the island with this module alone
    assert_eq!(sim.state()["owner"], json!({ "module": "clock", "key": "time" }));
    assert_eq!(sim.state()["glass"]["w"], 96.0, "9:41 fits the narrowest pill");
    assert_eq!(sim.update().next_wake, Some(60.0), "asleep until the minute changes");
    ...
}
```

That is the whole shape of a module. The rest of this guide is reference.

## The trait, and when each method runs

Only `meta` is required; every other method has a default that does nothing.

```rust
pub trait Module {
    fn meta(&self) -> &'static ModuleMeta;
    fn start(&mut self, cx: &mut Cx) {}
    fn stop(&mut self, cx: &mut Cx) {}
    fn needs(&self, cx: &Cx) -> Vec<Capability> { vec![] }
    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {}
    fn tick(&mut self, cx: &mut Cx) {}
    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {}
    fn measure(&self, key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size { .. }
    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {}
    fn click(&mut self, key: &str, cx: &mut Cx) -> bool { false }
    fn ipc(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Option<ipc::Response> { None }
    fn tile(&self) -> Option<TileSpan> { None }
    fn draw_tile(&mut self, ui: &mut Ui) {}
    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] { &[] }
    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> { vec![] }
}
```

| Method | Called |
|---|---|
| `start` | When the module is switched on: at launch (before its first event) and when the user turns it on later. Each time it is a fresh `new()`, so nothing lingers from before. Load saved state here, ask for the first wake here. |
| `stop` | When the user switches the module off. Undo what must not stay behind. (A `KeepAwake(true)` you leave on is ended by the island when your module goes, switched off or taken out by a panic; nothing else is undone for you.) Not called when the island quits, nor after a panic: save when things change, not here. |
| `event` | For every event, in the order they arrived, to every module that is on. All `SysEvent`s come except `Pointer`, `Key`, `Focus` (widgets get those through the `Ui`), `Ipc` (see `ipc`), `HotkeysRefused` and the island's own hotkeys, `Hotkey("toggle")` and `Hotkey("home")`. |
| `tick` | When a wake you asked for with `cx.wake_in` / `wake_at` is due, and whenever any setting changes. |
| `activities` | On every update, after the events and ticks. Push what should show right now. |
| `measure` | On every update, for the activity the main glass shows (pill, banner or open view). Not for the bubble: that is always 34 x 34. |
| `needs` | On every update, last. The providers the platform should run for you now. |
| `draw` | When the island renders, which is only when something changed: once for the activity in the main glass, once (`Minimal`) for the one in the bubble. Only for activities you listed in this update; the exception is `Expanded`, which is drawn for as long as your view is open. |
| `draw_tile` | When Home is open and renders, if `tile()` is `Some`. |
| `click` | When the user clicks the pill or banner that shows one of your activities. |
| `ipc` | When a request for your module arrives over the pipe. |
| `hotkeys`, `scenarios`, `meta` | Whenever the island needs the answer; return constants. |
| `tile` | Whenever the island needs the answer. It may change with your state (brightness has a tile only once a monitor has answered): Home lays its tiles out anew with every frame. |

One update runs in this order: events → due ticks → `activities` of every module → the
island decides who shows where → `measure` → `needs`. Then, if the picture changed,
`draw`. After every `event`, `tick` and `ipc` the island redraws, so you never ask for a
redraw from those. What changes with time alone (a countdown, an elapsed time) asks from
`draw`, with `ui.request_frame()` or `ui.wake_in()` (see [animation](#animation)).

The island is single-threaded and every call must return fast. Never block, sleep, read
a large file or wait for anything in a module.

## The context: `Cx`

Every call gets one. Through `&Cx` you can read; through `&mut Cx` you can also ask.

| Read | |
|---|---|
| `cx.now` | Monotonic seconds. `since` and `until` of activities are on this clock. It starts near 0, so use `Option<f64>` (not `0.0`) for "never". |
| `cx.wall` | The time of day: `cx.wall.local()` gives year, month, day, weekday, hour, minute, second; `cx.wall.local_secs()` for arithmetic. Use it for anything a person reads and anything that must survive a restart. |
| `cx.config` | All settings (`cx.config.appearance.reduce_motion`, say). |
| `cx.flag(key)`, `cx.choice(key)`, `cx.number(key)` | Your own options, with the defaults from your `OptionSpec`s. |
| `cx.data_dir` | Where to keep files that must outlive a restart. `None` in tests unless they set it. |
| `cx.session` | A name for the Windows login the island runs in, for what must outlive a restart and not a logout: Live activities keeps what runs under it. `None` in tests unless they set it. |
| `cx.visible` | The island is on screen (no fullscreen app, not locked, not hidden by the idle style). |
| `cx.home_open` | Home is open, so your tile is on screen. |
| `cx.any_view_open` | A view is open, whoever's it is: Home, Settings, your expanded view or another module's. |
| `cx.view` | The key your expanded view is open with, while it is open. |

| Ask | |
|---|---|
| `cx.send(Command::..)` | Hands a command to the platform: `SetVolume`, `OpenPath`, `PlaySound`, `Media { .. }`, ... (all of `sys::Command`). |
| `cx.wake_in(secs)`, `cx.wake_at(time)` | Asks for one `tick`. The earliest request stands and the tick uses it up: in `tick`, ask again for whatever is still ahead. |
| `cx.open(key)` | Opens your expanded view: `draw(key, Presentation::Expanded, ..)`. It takes the place of whatever view is open: where the user did not ask for yours, look at `cx.any_view_open` first. |
| `cx.close()` | Closes whatever view is open: yours, another module's, Home or Settings. Outside your own view's `draw`, look at `cx.view` first (`if cx.view.is_some()`), or you close something the user is in. |

In `draw` the same context is `ui.cx`, and `ui.send`, `ui.open` and `ui.close` are
shortcuts to it. (`ui.wake_in` is something else: it asks for a redraw, not a tick.)

## Activities

An activity is something you want on the island right now. You do not add and remove
them: `activities` answers afresh on every update, from your state.

```rust
out.push(Activity::live("build", 50, self.started).accent(THEME.sky).progress(0.6).expandable());
out.push(Activity::transient("done", 100, self.ended, self.ended + 4.0).accent(THEME.mint).banner());
```

Always build them like this, with `Activity::live` or `Activity::transient` and the
methods after it, not as a struct literal: fields may be added.

| Field | |
|---|---|
| `key` | Names the activity among your own. You get it back in `measure`, `draw` and `click`. Two activities that are different things need different keys; the same thing must keep its key, or the island cross-fades as if it were replaced. |
| `kind` | `Live` stays while you list it. `Transient { until }` takes the pill over and hands it back at `until`. The island stops showing a transient at `until` by itself; you may go on listing it or not. |
| `form` | How a transient shows: in the pill (`Compact`, the default) or as a `Banner` (`.banner()`). Live activities are always compact. |
| `priority` | Among live activities the highest owns the pill and the next is the bubble. See the table below. |
| `since` | When it began, on the clock of `cx.now`. Store it when the thing starts; do not pass `cx.now` each time. Of two equal priorities the newer wins; of two transients the newer wins outright. |
| `accent` | Its signal color. The lit edge uses it; draw your icon in it. |
| `progress` | `Some(0.0..=1.0)` lights that much of the pill's edge. This is the island's progress bar: do not draw another in the pill. |
| `busy` | Work of unknown length (`.busy()`): a lit segment travels the edge. Ignored when `progress` is set. The segment moves 60 times a second on a wake of the island's own, so the island is not `animating` for it; with reduce motion it is lit and stands still. |
| `expandable` | A click on the pill opens `Presentation::Expanded` with this key. Without it the click opens Home, or, when yours is a transient showing over a live activity that is expandable, that activity's view (see [clicks](#the-pipe-hotkeys-clicks-and-views)). |

**Who shows where.** The newest transient that is still showing owns the pill. Otherwise
the pill belongs to the primary: the live activity with the highest priority (the newer
of two equals), unless the user picked another with the wheel or by clicking the bubble.
A pick holds until that activity ends, or until a live activity that ranks above it
begins (its `since` is later than the pick); one that was there already does not end it,
and neither does a transient, which shows over the pick and hands the pill back. The best of the remaining live activities is the
bubble beside the pill, drawn `Minimal`. Priority 0 never becomes the bubble.

**Priorities, by convention.**

| Priority | For | Examples |
|---|---|---|
| 0 | Filler: shows only when nothing else is live | clock |
| 1 to 9 | Ambient readouts that lose to everything | stats readout 1, keep awake 5 |
| 10 to 29 | Background states worth a glance | privacy 10, shelf 20 |
| 30 to 49 | Things running that the user follows passively | media 40, captured progress and downloads 45 |
| 50 to 69 | Things the user is waiting for | live activities 50, timers 60 |
| 100 and up | Transients (it only breaks ties between two of the same instant) | volume 120 |

**Accents, by convention** (the design's signals, in `THEME`): `amber` for time (timers),
`mint` for a live sensor and for success, `sky` for progress, `coral` for muted and
failed, `violet` for media without a cover color (media otherwise takes its color from
the cover with `gfx::accent_from_image`). One signal per activity, never as decoration.
An activity with nothing to signal keeps the default, ink.

**Transients in practice.** Show nothing for the state a provider reports when it
starts, only for changes. Keep the time of the last change and list the transient while
it is recent; the same key each time, so that a second change extends it without a
cross-fade:

```rust
fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
    if let SysEvent::Volume(v) = event {
        if self.level.is_some_and(|before| before != v.level) {
            self.changed = Some(cx.now);                    // not on the first report
        }
        self.level = Some(v.level);
    }
}

fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
    if let Some(at) = self.changed {
        out.push(Activity::transient("level", 120, at, at + 2.0));   // over at `until`, no wake needed
    }
}
```

## The presentations, and how to lay them out

All numbers are logical pixels: at 150% the island multiplies them, you never do.
`ui.rect()` is always the whole shape; the paddings below are yours to keep.

**Compact: in the pill.** 34 high, as wide as `measure` says, kept between 96 and 440.
The ends are half circles: keep `THEME.pad_pill` (14) clear at both. One line. Icons are
16 square, in the accent, 8 from the text. The main text is `THEME.primary(THEME.body)`
(13.5 semibold); a trailing value (a percentage, a time) is
`THEME.secondary(THEME.body)`. Text that can be long is a `ui.marquee`, and `measure`
caps the width it asks for (about 220 for a title). Nothing in the pill can be clicked:
the whole pill is one button.

**Minimal: in the bubble.** 34 x 34, a circle. One glyph and no text: an icon
(`ui.rect().inset(9.0)`), a ring (`ui.ring(ui.rect().inset(8.0), ..)`), or a round image
(`ui.image(ui.rect(), &art, 17.0)`). Any live activity with a priority above 0 can end
up here, so draw it.

**Banner: a transient that needs more room.** At most 440 x 96; `measure` picks the size
(kept between 200 and 440 wide, 48 and 96 high), corners 24. Keep `THEME.pad_banner`
(16) clear. A 28 icon or a 56 image at the left, a title in `THEME.primary(THEME.title)`
(15), one or two lines of `THEME.secondary(THEME.small)` (12.5) under it, ellipsized.
Not interactive either; a click on it goes to `click`.

**Expanded: the open view.** At most 560 x 640 (and never more than fits the screen:
lay out from `ui.rect()`, not from what you measured), at least 240 x 120, corners 30.
Keep `THEME.pad_panel` (20) clear. This is where widgets work. Headings are
`THEME.title` (15) or `THEME.large` (20), big numerals `THEME.display` (34), body text
`THEME.body`; nothing a person must read is smaller than `THEME.caption` (11). Rows of
controls are 36 to 40 high. The glass is the only chrome: no cards with borders or
shadows inside it; things that can be clicked sit on a `ui.tile` (white at 7%), with
corners `THEME.radius` (16) or `THEME.radius_small` (10). Content taller than the view
goes in a `ui.scroll`.

**Tile: on Home.** `tile()` says you have one and how many of Home's two columns it
takes: `TileSpan::One` is 184 x 80, `TileSpan::Two` is 380 x 80, and Home gives
`draw_tile` that rectangle. Keep 12 clear inside it. A line with a 18 icon and the
name in `THEME.primary(THEME.body)`, and under it the one value or control that matters
most; everything else belongs in your view. Put the fill under your content and open
your view on a click: `if ui.tile("tile", ui.rect()).clicked { ui.open("") }`. For a
tile with a control inside, see [input](#input). To see your tile, open Home in a
scenario: `sim.ipc("shell", "home", Value::Null); sim.run(1.0); sim.snap("the tile")`.

**How it moves.** The glass is one object: its size is a spring, and what is on it
cross-fades. When the pill's owner or its presentation changes, the island fades your
content in (and the old out) by itself, and it lays your content out at the final size
from the first frame, pinned to the island's fixed edge, while the glass grows over it.
So: draw as if the glass were already the size you measured, never animate your own
arrival, and never draw outside `ui.rect()`. Within one activity nothing fades: when
your own content changes, it changes; animate the parts that should move with
`ui.animate`.

**Copy.** Plain sentence case: "Caps Lock on", "Downloaded report.pdf". No all-caps
labels, no monospace, no strings of facts joined by dots. Digits are tabular by default,
so a changing number does not jitter.

## The `Ui` and its widgets

`draw` and `draw_tile` get a `Ui`: a canvas, plus the box to draw in, the pointer, your
context and a memory keyed by widget id. Every frame you say again what there is; each
widget call draws the widget and tells you what the user did to it.

```rust
fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
    if presentation != Presentation::Expanded {
        return; // (the pill and the bubble, elsewhere)
    }
    let body = ui.rect().inset(THEME.pad_panel);
    let (title, body) = body.split_top(28.0);
    ui.label(title, "Sound", &THEME.primary(THEME.large));
    let (row, body) = body.split_top(36.0);
    if ui.slider("level", row, &mut self.level) {
        ui.send(Command::SetVolume(self.level));
    }
    let (row, _) = body.split_top(36.0);
    ui.label(row, "Mute", &THEME.primary(THEME.body));
    if ui.toggle("mute", row, &mut self.muted) {
        ui.send(Command::SetMute(self.muted));
    }
}
```

Layout is plain rectangles: cut `ui.rect()` up with `Rect`'s `inset`, `inset_xy`,
`split_left`, `split_right`, `split_top`, `split_bottom` (`geom.rs`).

| Widget | |
|---|---|
| `ui.label(rect, text, &style)` | One line at the left of `rect`, capitals centered vertically, cut with an ellipsis. `label_in(rect, text, align, &style)` for center and right. |
| `ui.measure(text, &style) -> Size` | The room one line of `text` takes: `w` is its advance width, `h` its line height. The same answer as `gfx.measure` in `measure`, for laying out around a text of unknown length. |
| `ui.marquee(id, rect, text, &style)` | Scrolls back and forth when the text does not fit, resting 1.5 s at each end; otherwise a label. For the pill. While it scrolls it is drawn 60 times a second on a wake of its own, so the island is not `animating` for it; with reduce motion it does not scroll and is cut with an ellipsis, as a label is. |
| `ui.icon(rect, icon, color)` | A Lucide icon (`gfx::Icon`), as large as fits, centered. |
| `ui.image(rect, &image, radius)` | A bitmap scaled to cover `rect`, with rounded corners. |
| `ui.tile(id, rect) -> Response` | The fill of something clickable: white 7%, 11% under the pointer, 5% pressed. Draw its content over it. `tile_with_radius` for other corners. |
| `ui.button(id, rect, label) -> bool` | A text button. True when clicked. |
| `ui.icon_button(id, rect, icon) -> bool` | A round button that is only its icon until the pointer is over it. |
| `ui.toggle(id, rect, &mut on) -> bool` | A switch at the right end of `rect`; all of `rect` is the click target, so give it the row and draw the row's label first. True when flipped. |
| `ui.slider(id, rect, &mut value) -> bool` | 0 to 1; drag, or wheel over it (not inside a `ui.scroll`: there the wheel scrolls), 5% a notch. Under the [keyboard's mark](#the-keyboard-in-a-view) Left and Right move it by as much, Home and End to its ends. True on every frame in which the user changed the value. While it is dragged it shows where the pointer is, so a late echo from a provider does not fight the hand. |
| `ui.segmented(id, rect, &["A", "B"], &mut selected) -> bool` | One of a few. True when another is picked. |
| `ui.progress_bar(rect, fraction, color)` | A bar as tall as `rect`. For the expanded view; in the pill, progress is the edge. |
| `ui.ring(rect, fraction, color)` | A ring filled clockwise from the top. |
| `ui.scroll(id, rect, content_height, \|ui\| ..)` | A box that scrolls with the wheel. Inside, `ui.rect()` is the content's box, already moved: lay out from its top as if nothing scrolled. `ui::rows(ui.rect(), 40.0, n)` gives the rows of a list. The wheel over the box belongs to the box, also while its content fits: a slider inside it cannot be turned with the wheel, and `ui.input().wheel.y` reads 0 there. A control in it that the keyboard's mark comes to, or that a key works, is brought into sight. |
| `ui.interact(id, rect) -> Response` | A click target of your own drawing: `hovered`, `pressed`, `clicked`, `dragged`. The keyboard's mark is drawn on it as on a tile; `interact_with_radius(id, rect, radius)` where your shape has other corners. |
| `ui.child(rect, \|ui\| ..)`, `ui.scope(id, \|ui\| ..)`, `ui.layer(bounds, opacity, scale, \|ui\| ..)` | A sub-box; a namespace for ids; a group faded or scaled as one. |
| `ui.shown_for(id) -> f64` | Seconds for which `id` has been asked about in every frame drawn; a frame that does not ask ends the count. For a button whose click must not count until it has stood in sight for a while: put its place and its text into the id, and the count begins anew when either changes. |

For what the widgets do not cover (spectrum bars, a sparkline), draw on `ui.canvas()`
with anything in `gfx`: its module docs are the reference. Same coordinates as
`ui.rect()`.

**Ids** tell one widget from another between frames. Anything hashable: a string for a
widget there is one of, `("row", i)` or `ui.scope(i, ..)` in a list. They only need to
differ within your module. A widget that is not drawn for a frame forgets its state, so
a view that reopens starts afresh. Each drawing has widgets of its own: the same id under
another activity key, or in another presentation (pill, bubble, view), is another widget,
so nothing a widget remembers passes from the pill to the view or from one key to the next.

### Input

Widgets take input only where it makes sense: in the open view and in Home tiles. In
the pill, the bubble and banners `ui.input()` is empty and nothing can be hovered or
clicked.

The first widget drawn under the pointer takes a press. So for a tile with a control
inside, draw the fill plainly, then the control, then claim what is left (the `demo`
module's tile does exactly this; `isle-sim shell-home-tiles <dir>` shows it):

```rust
let rect = ui.rect();
let fill = if ui.hovered(rect) { THEME.tile_hover } else { THEME.tile };
ui.canvas().fill_rrect(rect, THEME.radius, fill);
if ui.slider("level", rect.inset(12.0).split_bottom(20.0).1, &mut self.level) { .. }
if ui.interact("open", rect).clicked {
    ui.open("");
}
```

A click is a press and a release on the same widget. A press that strays more than 4 px
from where it began is a drag instead: the widget reports `dragged` once (below) and no
click when the button comes up, so a button does nothing and a switch does not flip. A
slider follows the pointer wherever the press goes. (Its wheel does not work in a Home
tile: Home's tiles are in a scroll box, and the wheel over a scroll box is the box's.)

`ui.input()` has the raw state for anything else: `pointer`, `down`, `pressed`,
`released`, `wheel`, and `keys` (key presses since the last frame, with modifiers, a held
key's repeats among them; Escape never arrives in your view, it closes the view). Keys
come only while the view has the keyboard: see [your view](#the-pipe-hotkeys-clicks-and-views).
Tab never arrives either, and a few keys not while a control is marked: see
[the keyboard in a view](#the-keyboard-in-a-view).

**Dragging something out** (files, to another app): `Response::dragged` is true once
per press, when the pointer has moved more than 4 px with the button held. That is the
moment to send `Command::StartDrag(paths)`. The press then belongs to Windows: no click
follows, and `SysEvent::DragFinished(accepted)` arrives in `event` when it is over.

```rust
let item = ui.tile(("file", i), rect);
if item.dragged {
    ui.send(Command::StartDrag(vec![path.clone()]));
} else if item.clicked {
    ui.send(Command::OpenPath(path.clone()));
}
```

Files dragged onto the island arrive as `SysEvent::Drag` (`Enter`, `Over`, `Leave`,
`Drop`, with the paths) in `event`, like any other event.

### The keyboard in a view

In a view that has the keyboard, Tab goes from control to control and Shift+Tab back, in
the order the controls are drawn; after the last comes the first. The control it is on
carries a mark: a ring in ink, in the control's own shape. Enter or Space clicks the
marked control. It reports `clicked` in that frame exactly as after a click of the mouse,
so a button returns true and a switch flips. A marked slider moves with Left and Right,
and to its ends with Home and End. The mark appears with the first Tab, goes when a mouse
button is pressed (who works with the mouse never sees it), and is forgotten when the
view closes or another takes its place.

The kit does all of this. Every widget that can be clicked is a stop, and so is every
`ui.interact`, in your view and in your Home tile alike: a module has nothing to add.
What it can get wrong:

- **The order is the order of drawing.** Draw the controls as they are read, row by row.
- **A control drawn only under the pointer is no stop.** Nobody reaches it with keys.
  Draw it always, or offer the same in another way.
- **A list that draws only the rows in sight** draws one row more above and below (the
  shelf does). Tab goes on to a row only if the last frame drew it, and `ui.scroll` then
  brings it into sight.
- **`ui.interact` draws the mark along the inside of `rect`**, with a tile's corners.
  Call it after drawing what would cover that edge, as the tile in the example above
  does, and use `ui.interact_with_radius` for a shape with other corners.
- **The mark needs a little room.** On a tile or a button it lies inside the widget.
  Around a switch it is 4 px larger than the track on every side, so it reaches 4 px
  past the right end of the `rect` you gave. On a slider it is a pill as long as `rect`
  and 20 px high; with the knob at an end of the track it gives way to the knob and
  reaches 2 px past that end (24 px high and 4 px past while the pointer is on the
  slider). A `ui.scroll` and a `ui.layer` cut whatever reaches out of them.
- **The keys of the mark do not reach you.** Tab, with or without Shift, never arrives
  in `ui.input().keys`. Enter, Space, Left, Right, Home and End do not arrive while a
  control is marked, and arrive as before while none is. A key pressed with Ctrl, Alt or
  Win held always arrives. So a view may give Enter or the arrows a meaning of its own,
  as long as nobody needs it who goes through the view with Tab.

`isle-sim shell-keyboard <dir>` shows the mark on every kind of control. In a test,
`sim.key(Key::Tab)` and `sim.key(Key::Enter)` do what the keys do on the island.

### Animation

The island draws only when something changed. Three ways to say that something will:

- `ui.animate(id, target) -> f32`: a value that follows `target` with the island's
  spring, remembered under `id`. It starts at its first target, so nothing animates just
  for appearing. It asks for frames by itself while it moves.
- `ui.request_frame()`: "draw me again next frame". Call it on every frame while
  something of yours is moving for a moment (a spinner while something loads); stop
  calling it and the island sleeps again. It holds the island at the display's rate, 165
  pictures a second on the reference PC.
- `ui.wake_in(secs)`: "draw me again then". For what changes later without moving
  meanwhile: a countdown wakes at the next change of a visible digit, not every frame.
  And for what moves for as long as it shows (bars while music plays): that asks with
  `ui.wake_in(1.0 / 60.0)`, as `ui.marquee` does for a title that scrolls, and never
  with `request_frame`. Call it on every frame it applies to. (It does not run `tick`;
  `cx.wake_in` does.)

`ui.now()` is the clock. `ui.dt()` is the seconds since the previous frame, for motion you
step frame by frame, and it is capped so that a pause is not taken in one stride: at 0.05
while the island is animating, and at one frame of the display (1/165 s at 165 Hz) in a
frame whose update follows one that was not animating. So it is that small in the first
frame after a sleep, and in every frame of something drawn on `ui.wake_in` alone, however
far apart those frames are: time that kind of motion with `ui.now()`.
`ui.reduce_motion()` is the user's setting: skip what only moves for show (`animate`
and `marquee` already do).

## Events, providers and commands

`event` gets every `SysEvent` (`sys/`): provider reports such as `Media`, `Volume`,
`Stats`, `Clipboard`, and also `Hotkey` (all but the island's own `toggle` and `home`),
`Drag`, `DragFinished`, `Display`, `Presence` and `Autostart`. Match the ones you care
about and ignore the rest.

Providers are what watch the OS, one per `Capability`. `needs` says which ones to run:

```rust
fn needs(&self, cx: &Cx) -> Vec<Capability> {
    let mut needs = vec![Capability::Volume];
    if cx.view.is_some() {
        needs.extend([Capability::AudioSessions, Capability::AudioDevices]); // only while the mixer is open
    }
    needs
}
```

Ask only for what is in use right now: `cx.visible`, `cx.view` and `cx.home_open` are
there to narrow it down, and your own state can too ("only while something plays"). A
provider nobody needs is stopped.

A provider reports its current state when it starts and then only changes. If you start
to need one that is already running for another module, the island has the platform
restart it, so you get the current state either way. That means a state report can
repeat what you already know: compare with what you have before you show anything.
`Presence` reaches every module without being asked for, because the island itself always
runs that provider; but it is not sent again to a module that is switched on later, unless
that module lists `Capability::Presence` in `needs`. For "can the user see it" use
`cx.visible`, which is always right.

Commands go the other way: `cx.send(Command::..)`. They are requests; the result comes
back as an event from the provider (after `SetVolume`, a `Volume` event). If you show
transients for changes, remember which changes were your own and do not announce those.

## The pipe, hotkeys, clicks and views

**Pipe.** `isle call <id> <cmd> '<json>'` reaches `ipc(cmd, args, cx)`. Answer with
`Response::ok()`, `Response::data(json!(..))` or `Response::err("what is wrong, in plain
words")`; return `None` for a command you do not have, and the island says so. Always
answer at once: the command line waits. The island already refuses requests for a
module that is off. Validate everything: the arguments are whatever someone typed.

**Hotkeys.** `hotkeys()` lists `(action id, label)` pairs; Settings lets the user bind
them. A press arrives in `event` as `SysEvent::Hotkey("<module id>.<action id>")`.
Every module that is on hears the presses of all modules' actions, so match on your own
id. The island's own, `toggle` and `home`, reach no module.

**Clicks.** A click on the pill or banner that shows your activity calls
`click(key, cx)`. Return true if you dealt with it (revealed the downloaded file, say).
Otherwise the island opens your expanded view if the activity is `expandable`. If it is
not, a transient hands the click on to the live activity it is showing over (the
primary): when that one is expandable its view opens, whichever module it belongs to.
In every other case Home opens.

**Your view.** It opens when the user clicks an expandable activity, or when you call
`ui.open(key)` / `cx.open(key)`; from a Home tile the convention is `ui.open("")`. While
it is open, `draw(key, Presentation::Expanded, ..)` is called whether or not an activity
with that key exists: handle the key of something that has ended, and the empty key.
You can close it with `ui.close()`. Otherwise how it closes depends on how it opened:

- Opened by the user's hand (a click on the island, a hotkey, and so also your
  `cx.open` in `click` or in `event` for a `SysEvent::Hotkey`), it takes the keyboard. It
  stays until Escape or a click anywhere else, `ui.input().keys` has what is typed, and
  Tab goes through its controls ([the keyboard in a view](#the-keyboard-in-a-view)).
- Opened any other way (your `cx.open` for a provider's event or a request over the
  pipe, or the "open on hover" setting), it takes no keyboard, so that it never steals
  it from what the user is doing. No keys arrive. It closes 0.4 s after the pointer has
  left it, or after 8 s if the pointer never came.

A view never opens while the island is off screen (a fullscreen app, the lock screen),
and it closes when that happens.

### The keyboard, for a view that opened without it

A view of the second kind becomes one of the first kind when the user presses a mouse
button inside it: the press is the user's own hand, so the island asks for the keyboard
at that moment. From then on keys arrive, the view stays wherever the pointer goes, and
it closes with Escape or a click anywhere else. This holds for every view, yours and the
island's own, however it was opened: from the tray, over the pipe, by hover, by your
`cx.open`. Windows can refuse to hand the keyboard over. Then the view goes on as before
(no keys, closed 0.4 s after the pointer has left), and the next press asks again.

So do not count on keys in a view that nobody has clicked, and do not treat "opened over
the pipe" as "never has the keyboard". In a test, `sim.state()["focus"]` says which it
is: `none` (not asked for), `wanted` (asked for, not given: set `sim.grant_focus = false`
to play that), `held`.

### The island's own views: reading a shortcut

Home and Settings are not modules. They live in `shell/views/` and get a `Host`
(`shell/host.rs`) beside the `Ui`: the settings, the modules, and what only the island
can do for a view. One of those is for a row that binds a shortcut:

```rust
host.capture_keys(self.waiting.is_some());   // on every frame, with what is true in that frame
```

While a view says `true`:

- No global hotkey is registered (the island sends `Command::SetHotkeys(vec![])`).
  Windows turns a registered combination into its action before any window sees a key
  of it, so without this a combination that is already bound could never be pressed
  into a row: it would run its action instead.
- Escape arrives in `ui.input().keys` like any other key and does not close the view.
  The view decides what it means (to stop waiting, say); the next press of Escape, with
  nothing waiting, closes the view as always. A press: what a held Escape repeats closes
  nothing, so the key that ended the wait can stay down.
- Every other key arrives in `ui.input().keys` too, Tab, Enter and Space among them: the
  keyboard's mark stays where it is and presses nothing until the reading is over.

The last call stands, so a view that says it on every frame needs nothing else. Whatever
was said last, the reading is over, and the hotkeys the settings name are registered
again, when the view closes for any reason and when another view takes its place
(`host.go(..)`, a tile that opens a module's view), also when that happens in a frame in
which the view still said `true`. A hotkey bound while a view reads is registered when
the reading ends. A module's view has no `Host` and cannot do this.

## Options and state on disk

Options live in `ModuleMeta::options`. Settings draws them, the config file stores them
as `modules.<id>.<key>`, and `cx.flag` / `cx.choice` / `cx.number` read them with the
default and inside the declared range, whatever the file says. When any setting
changes, `tick` runs.

State that must outlive a restart (running timers, the shelf) goes in files under
`cx.data_dir`: read in `start`, write when it changes. Use names that start with your
module id. `data_dir` can be `None` (tests, the simulator by default): then keep things
in memory. Store wall-clock times, not `cx.now`, which starts over with every launch.
Treat what you read back as untrusted: a file can be truncated or from an older version.

## Testing

Logic that needs no island is tested directly; `modules::testing::with_cx` makes a
context and returns what the code asked for:

```rust
use crate::modules::testing::with_cx;

let (_, out) = with_cx(&META, &Config::default(), 100.0, WALL, |cx| module.tick(cx));
assert_eq!(out.wake, Some(160.0));
assert_eq!(out.commands, [Command::KeepAwake(true)]);
assert_eq!(out.nav, Some(Nav::Open("timer".into())));     // or Some(Nav::Close), or None
```

(`WALL` is any `WallClock`: `crate::sim::START` is 9:41:00 on Thursday 2026-12-24.
Inside the closure you can set `cx.visible`, `cx.home_open`, `cx.any_view_open` and `cx.view`
to play those states.)

Everything else goes through `sim::Sim`, which is the whole island with a pretend
platform around it: a display like the reference PC's (2560 x 1440, taskbar on top), a
clock that moves only when told to, and the loop the Windows shell runs.

```rust
use crate::sim::Sim;

let mut sim = Sim::new().with_modules(&[new]);            // only this module; Sim::new() alone has them all
sim.send(SysEvent::Volume(VolumeState { level: 0.3, ..Default::default() }));
sim.send(SysEvent::Volume(VolumeState { level: 0.4, ..Default::default() }));
assert_eq!(sim.state()["owner"]["module"], "volume");     // it has the pill
assert_eq!(sim.state()["presentation"], "compact");
sim.run(2.1);                                             // 2.1 s pass, in 1/60 s steps
assert_eq!(sim.state()["owner"], serde_json::Value::Null); // the pill is handed back
sim.run(1.0);                                             // and has come to rest
sim.advance(1.0);                                         // one more second, in a single step:
assert!(!sim.update().redraw, "nothing asked to be drawn, the island is asleep again");
```

| | |
|---|---|
| `Sim::new()` | Default settings, every module of the registry. `.with_modules(&[new])`, `.with_config(config)` and `.with_env(Env { data_dir: Some(dir), ..Env::default() })` each start it over with that changed; `.with_display(display)` changes the display (mid-run it is `sim.send(SysEvent::Display(display))`). |
| `sim.send(event)` | Delivers a `SysEvent`, as given. (A `SysEvent::Key` sent this way arrives whether or not a view holds the keyboard; `sim.key` plays by the window's rule.) |
| `sim.ipc(target, cmd, json!({..})) -> Response` | A request over the pipe. `sim.enable("id")` switches a module on; settings change with `sim.ipc("shell", "config.set", json!({ "path": "modules.<id>.<key>", "value": .. }))`. |
| `sim.run(secs)`, `sim.advance(secs)` | Lets time pass: in 1/60 s steps, or in one step of exactly that length. The wall clock moves along; it starts at 9:41:00 on Thursday 2026-12-24, six hours behind UTC. |
| `sim.restart(downtime)` | Quits and starts again that many seconds later, on the same files (`with_env`): a new process, its clock at 0, every module new, the wall clock that much further on. For what must survive a restart. |
| `sim.move_to(x, y)`, `click`, `press`, `release`, `right_click`, `wheel(x, y, dy)`, `leave()` | The pointer, in physical pixels on the monitor. `sim.click_pill()` clicks the middle of the pill; `sim.pill_center()` says where that is. |
| `sim.tile_center("<module id>") -> Option<Vec2>` | The middle of that module's tile on Home, in the same pixels, as Home drew it in the last frame. Use it instead of working out where Home puts a tile: that depends on every other module's. `None` unless Home is open and the spot can be clicked: not for a module that is off or has no tile, not where the tile is scrolled out of the panel, and not while the glass is still growing toward it (open Home, then `sim.run(1.0)`). For a control inside the tile, add your own offsets from the middle, times `sim.state()["scale"]`: a tile is 184 x 80 logical pixels, or 380 x 80. |
| `sim.click_tile("<module id>") -> bool` | Clicks that spot. It is the middle of the tile, so a control the tile has there takes the click. `false`, and no click, where `tile_center` has none. |
| `sim.key(Key::..)` | A key press and release. As on Windows it arrives only while a view holds the keyboard (`sim.state()["focus"]` is `"held"`, as in a view opened with `sim.click_pill()`; which views hold it is under [your view](#the-pipe-hotkeys-clicks-and-views)). At any other time it does nothing. No modifier is held: for Shift+Tab, check `focus` and send the `SysEvent::Key` yourself, with its `mods`. |
| `sim.state() -> Value` | What `isle call shell state` prints: `visible`; `presentation` (`idle`, `compact`, `banner`, `expanded`) and `owner` of the main glass (`{module, key}` for an activity or a module's view, `{view}` with `home` or `settings` for the island's own views, null for the empty pill); `bubble` (`{module, key}`); `view` (`home`, `settings`, or the id of the module whose view is open, and then `owner.key` is the key it is open with); `focus` (`none`, `wanted`, `held`); `activities` (each with `module`, `key`, `kind`, `form`, `priority`, `progress`, `busy`, `expandable` and its `role`: `pill`, `primary`, `bubble` or `waiting`); `glass` and `bubble_glass` (`{x, y, w, h}` in physical pixels on the monitor); `scale`; `needs`. |
| `sim.commands()` | The `Command`s issued since the last call. |
| `sim.update()` | What the island told the platform in its last update: `visible`, `redraw`, `animating`, `next_wake`, `wants_focus`. Every call that delivers something (`send`, `ipc`, `state`, the pointer and keys) runs an update of its own, so read this straight after the `run` or `advance` you mean. |
| `sim.frame()` | The last rendered frame, for looking at pixels. |

To click a widget in your view, take the view's place from the state and add your own
layout:

```rust
let state = sim.state();
let at = |side: &str| state["glass"][side].as_f64().unwrap() as f32;
sim.click(at("x") + 40.0, at("y") + 60.0);
```

(`sim.click` presses and releases on one spot. A `press` followed by a `move_to` of more
than 4 px is a drag, and clicks nothing: see [input](#input).)

Test what matters about a module with these: that the first report of a
provider shows nothing, that the right thing takes the pill and gives it back, that
`sim.update().next_wake` is what you expect, that controls send the right `Command`,
that `needs()` is narrow (`sim.app().needs()`), and that the island goes back to sleep.

**What the simulator does that the Windows loop does not.** A green test does not cover these:

- One event per update. On Windows several can arrive before one update: a press, a move
  and a release, or two requests.
- `sim.run` updates every 1/60 s, where the Windows loop sleeps until `next_wake` (2 s at
  most). A module that forgets `cx.wake_at` is on time in the simulator and up to 2 s late
  in the app. Only an assertion on `sim.update().next_wake` catches it.
- The keyboard is granted whenever the island asks (unless `sim.grant_focus = false`).
- `sim.key(Key::Char('a'))` sends that one key. Windows sends a printable key twice, as
  `Key::Other(code)` and then as `Key::Char`.
- No command can fail, and nothing answers one: after `SetVolume` send the `Volume` event
  yourself, after `SetHotkeys` a `HotkeysRefused`.

**The sleep check.** An island that is asleep draws nothing. Once things have come to
rest, let a stretch of time pass in one step and ask whether that update wanted a
picture: `sim.advance(1.0); assert!(!sim.update().redraw);`. It must be false unless
something of yours was due in that stretch (a countdown's next digit). `animating`
alone does not tell: a module that asks for a wake on every frame, with
`ui.wake_in(0.0)` in `draw` or `cx.wake_in(0.0)` in `tick`, keeps the island drawing and
is never animating.

The check cannot hold while a `.busy()` activity owns the pill, nor while a title too
long for its box is on the island in a `ui.marquee`. The traveling segment and the
scrolling text move 60 times a second on timed wakes, every step is a new picture, and so
`redraw` is true after an `advance` (always for the segment; for the text whenever it
scrolled in that stretch, which it does but for the 1.5 s it rests at each end), while
`animating` stays false. Make the check without them (end the busy activity, use a title
that fits) or with `appearance.reduce_motion` on, under which neither moves. While one
of them does move, what there is to assert is `!sim.update().animating`: the island
draws 60 pictures a second for it, and not one with every frame of the display.

## Scenarios and contact sheets

A scenario is a function that drives a `Sim` and takes pictures. `scenarios()` returns
yours by name; `isle-sim <module id> <dir>` runs them all, one sheet each, named
`<module id>-<name>.png`.

```rust
fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
    vec![("ramp", |sim| {
        sim.send(SysEvent::Volume(VolumeState { level: 0.2, ..Default::default() }));
        for level in [0.3, 0.5, 0.8] {
            sim.send(SysEvent::Volume(VolumeState { level, ..Default::default() }));
            sim.run(0.4);
            sim.snap(&format!("volume {:.0}%", level * 100.0));   // one picture, with its label
        }
        sim.sequence("handing the pill back", 2.0, 4);            // four pictures over two seconds
    })]
}
```

The scenario gets a fresh `Sim::new()`: every module, default settings. If the other
modules must not show up in your pictures, start with
`*sim = Sim::new().with_modules(&[new]);`. Each picture is
the island as rendered, glass over shadow, on a strip of light and dark desktop; every
cell of a sheet is cut to the same box, so the island stays put from cell to cell.
`sim.columns` sets the columns (4 unless you change it).

Make them worth looking at: one scenario per situation (playing, paused, hostile titles,
the expanded view), with labels that say what should be seen. Keep pill pictures and
view pictures in separate scenarios, since one large frame makes every cell of its sheet
large. Use hostile content on purpose: `sim::scenarios::HOSTILE` has an empty title, a
300-character one, CJK, emoji, right-to-left text and control characters. Then read
every sheet and fix what looks wrong: text that touches the glass's edge, a pill that
jumps in width, a label that ellipsizes where a marquee belongs.

## On Windows

The design is meant for Segoe UI Variable, which only Windows 11 has; elsewhere the
simulator draws with the next font it finds. For a module the useful runs there are:

```
cargo test -p isle-core <module id>
cargo run -p isle-core --bin isle-sim -- <module id> out
```

[DEVELOPING.md](DEVELOPING.md) says how to start an island for testing beside the one you
use. The real island takes the same requests the
simulator does (`isle call shell state`, `isle call <id> <cmd> ..`) and `isle debug shot
<png>` saves what is really on screen. The internal `demo` module posts scripted
activities when you need company for yours:
`isle call shell module.enable {"id":"demo","enabled":true}`, then
`isle call demo start {"key":"a","title":"Copying","progress":0.4}` (its file lists
the rest).

## Rules and traps

- A module is its own file and its three lines in `modules/mod.rs`; nothing else of the
  island knows it. It must keep `pub fn new() -> Box<dyn Module>`.
- Test on the island built from your module alone, `Sim::new().with_modules(&[new])`
  (with `clock::new` or `demo::new` beside it when you need company). A test on plain
  `Sim::new()` runs every module in the registry, and breaks the day any other module
  changes what it needs, shows or answers.
- `activities`, `measure` and `needs` run on every update: no I/O, no heavy work.
  Measuring text is cached and cheap.
- Nothing polls. If something will change later, ask for a wake at that moment. A
  module that asks for a wake every frame, or calls `ui.request_frame()` forever, keeps
  the island (and a CPU core) awake; the [sleep check](#testing) in a test catches both
  (`!sim.update().animating` only the second).
- `cx.now` starts near zero: a "last changed at" that defaults to `0.0` shows a
  transient at launch. Use `Option<f64>`.
- `since` is when the activity began. Passing `cx.now` makes it the newest on every
  update.
- Show nothing for a provider's first report, and expect reports that repeat.
- `draw` gets only keys you listed this update, except in `Expanded`. Do not assume the
  key still exists there.
- Draw inside `ui.rect()` at the size you measured; the island does the fades and the
  growing. Never draw a progress bar in the pill: set `progress`.
- Tab reaches every control of a view unless the view prevents it: show no control only
  under the pointer, and draw the controls in the order they are read
  ([the keyboard in a view](#the-keyboard-in-a-view)).
- Titles from outside (track names, window titles, file names) can be empty, 300
  characters long, or in any script. In the pill use `ui.marquee` and cap the width in
  `measure`; elsewhere a `label` ellipsizes. Images can be any size: `ui.image` scales.
- Numbers from outside can be anything, NaN included (0.0 / 0.0 where a track has no
  length). The kit absorbs them: `progress_bar`, `ring`, `slider` and an activity's
  `progress` read a value outside 0 to 1 as the nearer end, and NaN or an infinity as 0;
  `ui.animate` does not take NaN or an infinity as a target and goes on to its last real
  one (0 while it has had none); a wake asked for with one (`cx.wake_in`, `cx.wake_at`,
  `ui.wake_in`) is not asked for. The rest is yours: your own
  arithmetic must not panic or divide by zero. A panic in a module switches that module off until the island is started again (the island and the other modules carry on, and the log names the module); in this crate's tests and in the scenario runner a module's panic still fails the run.
- No `unwrap` on anything that comes from a file, the pipe or an event.
- A setting can change at any time: read options when you need them rather than caching.
- Remember your own commands: after `SetVolume` a `Volume` event comes back, which is
  not news to the user.

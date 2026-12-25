//! Sound: the output volume. A change of level or mute shows in the pill, a new default
//! output shows its name. The expanded view is the mixer (master level, output devices,
//! apps, microphone) and the Home tile has the level and the mute.
//!
//! The pill announces only what the island is not showing already: not the state at
//! start, not the answers to its own controls, and nothing that happened while the view
//! or the tile was on screen.

use super::mic::{ONE_MUTED, UNREACHABLE};
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::color::Color;
use crate::geom::{size, Rect, Size};
use crate::gfx::{look, Align, Gfx, Icon, TextStyle};
use crate::image::{Image, SharedImage};
use crate::sim::Sim;
use crate::sys::{AppAudio, AudioDevice, AudioDevices, AudioKind, AudioSessions, Capability, Command, MicState, SysEvent, VolumeState};
use crate::ui::{rows, Response, Ui, THEME};
use std::hash::Hash;
use std::sync::Arc;

static META: ModuleMeta = ModuleMeta {
    id: "volume",
    name: "Sound",
    about: "Volume changes, a slider per app and the output device.",
    icon: Icon::Volume2,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Volume::default())
}

/// How long a change shows in the pill after the last one.
pub(super) const SHOWN: f64 = 2.0;
/// For this long after one of the island's own controls set something, what the provider
/// reports is the answer to that, not news. (The answer takes a few milliseconds; this
/// also covers a view that closes while it is on its way.)
pub(super) const ANSWER: f64 = 0.5;
/// Space between the parts of a pill.
const GAP: f32 = 8.0;
/// The level bar in the pill.
const BAR: Size = size(88.0, 4.0);
/// The longest device name the pill makes room for.
const NAME_MAX: f32 = 280.0;
/// How faint the slider of something muted is: its level is not in effect.
const FAINT: f32 = 0.4;

/// The Sound view: its width, and the heights of its rows.
const VIEW_WIDTH: f32 = 400.0;
const TITLE: f32 = 28.0;
const MASTER: f32 = 36.0;
const HEADING: f32 = 32.0;
const ROW: f32 = 40.0;
/// The slider's track in an app's row, the space kept between a track and the speaker
/// at the end of its row, and how far across that speaker's button is.
const APP_TRACK: f32 = 140.0;
const TRACK_GAP: f32 = 24.0;
const BUTTON: f32 = 32.0;

/// A number from outside as a level: 0 to 1, and 0 for what is not a number.
pub(super) fn clean(level: f32) -> f32 {
    if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// A level as the percentage people read.
pub(super) fn percent(level: f32) -> u32 {
    (clean(level) * 100.0).round() as u32
}

/// A name from outside, or `otherwise` when it says nothing.
pub(super) fn named<'a>(name: &'a str, otherwise: &'a str) -> &'a str {
    if name.trim().is_empty() {
        otherwise
    } else {
        name
    }
}

/// The percentage in a pill. One weight in every state, so the digits keep their places.
fn number(color: Color) -> TextStyle {
    TextStyle { color, ..THEME.primary(THEME.body) }
}

/// The size of the pill that shows a level: an icon, the bar, the percentage. It is made
/// for "100%" at every level, so the pill does not change size while a key is held.
pub(super) fn level_pill_size(gfx: &mut Gfx) -> Size {
    let widest = gfx.measure("100%", &number(THEME.ink)).w;
    let width = THEME.pad_pill + 16.0 + GAP + BAR.w + GAP + widest + THEME.pad_pill;
    // (an even width: the island is centered, and the bar then sits on whole pixels)
    size(2.0 * (width / 2.0).ceil(), look::PILL_HEIGHT)
}

/// Draws that pill: `icon` in `tint`, then the bar and the percentage, grey when `dim`.
pub(super) fn draw_level_pill(ui: &mut Ui, icon: Icon, tint: Color, level: f32, dim: bool) {
    let row = ui.rect().inset_xy(THEME.pad_pill, 0.0);
    let (icon_box, row) = row.split_left(16.0);
    ui.icon(icon_box, icon, tint);
    let (bar, number_box) = row.split_left(GAP).1.split_left(BAR.w);
    let ink = if dim { THEME.mute } else { THEME.ink };
    // The bar shows the percentage the number shows (what reads 0% is an empty bar) and
    // follows it with the island's spring, so the many small steps of a held key read as
    // one motion. The number is exact at once. (The spring runs in pixels: it stops where
    // the eye could no longer tell, and it judges that in the units it is given.)
    let percent = percent(level);
    let shown = ui.animate("level", percent as f32 / 100.0 * BAR.w) / BAR.w;
    ui.progress_bar(Rect::from_center(bar.center(), BAR), shown, ink);
    ui.label_in(number_box, &format!("{percent}%"), Align::Right, &number(ink));
}

/// A round button that is only its icon until the pointer is over it, like
/// `ui.icon_button`, with the icon in a color of its own: coral for what is muted. `at`
/// is where the icon goes; the button around it is `side` across. True when clicked.
fn icon_button(ui: &mut Ui, id: impl Hash, at: Rect, side: f32, icon: Icon, color: Color) -> bool {
    let response = ui.interact(id, Rect::from_center(at.center(), size(side, side)));
    let fill = match response {
        Response { pressed: true, .. } => Some(THEME.tile_pressed),
        Response { hovered: true, .. } => Some(THEME.tile_hover),
        _ => None,
    };
    if let Some(fill) = fill {
        ui.canvas().fill_circle(at.center(), side / 2.0, fill);
    }
    ui.icon(at, icon, color);
    response.clicked
}

/// A slider whose track spans `track` from end to end (the widget keeps 8 px at each end
/// for its thumb), faint when what it sets is muted. True when the user moved it.
pub(super) fn slider(ui: &mut Ui, id: impl Hash, track: Rect, level: &mut f32, faint: bool) -> bool {
    let rect = Rect { x: track.x - 8.0, w: track.w + 16.0, ..track };
    let mut moved = false;
    // (the layer cuts what it draws to its box: 4 px more all round, which is as far as the
    // keyboard's mark reaches round a knob at the end of its track)
    ui.layer(rect.inset(-4.0), if faint { FAINT } else { 1.0 }, 1.0, |ui| moved = ui.slider(id, rect, level));
    moved
}

/// What a slider sent last in the press that is still going on. While a slider is held,
/// an answer from the provider changes the value under it, and the slider then reports a
/// change the hand did not make: the same value must not go out a second time.
#[derive(Default)]
pub(super) struct Held<K>(Option<(K, f32)>);

impl<K: Clone + PartialEq> Held<K> {
    /// Once per frame, before the sliders are drawn: forgets what an earlier press sent.
    pub(super) fn frame(&mut self, ui: &Ui) {
        let input = ui.input();
        if input.pressed || !(input.down || input.released) {
            self.0 = None;
        }
    }

    /// True unless slider `key` has just sent this very `value`.
    pub(super) fn news(&mut self, key: K, value: f32) -> bool {
        self.0.replace((key.clone(), value)) != Some((key, value))
    }
}

/// The speaker for a level: crossed out when muted, without waves at zero.
fn speaker(level: f32, muted: bool) -> Icon {
    match (muted, percent(level)) {
        (true, _) => Icon::VolumeX,
        (_, 0) => Icon::Volume,
        (_, 1..=49) => Icon::Volume1,
        _ => Icon::Volume2,
    }
}

/// The icon for a kind of output device.
fn kind_icon(kind: AudioKind) -> Icon {
    match kind {
        AudioKind::Speakers => Icon::Speaker,
        AudioKind::Headphones | AudioKind::Headset => Icon::Headphones,
        AudioKind::Display => Icon::Monitor,
        AudioKind::Bluetooth => Icon::Bluetooth,
        AudioKind::Virtual | AudioKind::Other => Icon::Volume2,
    }
}

/// What the pill announces.
#[derive(Clone, Copy)]
enum Change {
    /// The level or the mute of the default output.
    Level,
    /// Another device became the default output (or the last one went away).
    Device,
}

#[derive(Default)]
struct Volume {
    /// What the provider last reported, with what the island's own controls set applied at once.
    state: Option<VolumeState>,
    /// A device has been reported since the start. Until then nothing is news: when the
    /// island starts ahead of the audio service, the state at start arrives as "no device"
    /// and then the device.
    had_device: bool,
    /// What the pill shows, and when it happened.
    changed: Option<(Change, f64)>,
    /// Until this time, what the provider reports is the answer to the island's own controls.
    own_until: f64,
    /// The slider that is held: the master level (None) or an app's (its process id).
    held: Held<Option<u32>>,
    /// The mixer's lists and the microphone, as last reported: their providers run while
    /// the view is open. They are kept in between, so that the view opens at its size.
    devices: Vec<AudioDevice>,
    apps: Vec<AppAudio>,
    mic: Option<MicState>,
}

impl Volume {
    /// The default output, if there is one.
    fn output(&self) -> Option<&VolumeState> {
        self.state.as_ref().filter(|state| !state.device_id.is_empty())
    }

    /// The view or the tile is being drawn. The controls say it all: nothing is left for
    /// the pill to announce when they close.
    fn on_screen(&mut self, ui: &Ui) {
        self.changed = None;
        self.held.frame(ui);
    }

    /// The master level and its mute, in the view and in the tile. `track` is where the
    /// slider goes, `at` where the speaker that mutes goes, a button `side` across.
    fn master(&mut self, ui: &mut Ui, track: Rect, at: Rect, side: f32) {
        let Some(state) = &mut self.state else { return };
        let mut level = state.level;
        if slider(ui, "master", track, &mut level, state.muted) {
            state.level = level;
            if self.held.news(None, level) {
                ui.send(Command::SetVolume(level));
                self.own_until = ui.now() + ANSWER;
            }
        }
        let color = if state.muted { THEME.coral } else { THEME.ink };
        if icon_button(ui, "mute", at, side, speaker(state.level, state.muted), color) {
            state.muted = !state.muted;
            ui.send(Command::SetMute(state.muted));
            self.own_until = ui.now() + ANSWER;
        }
    }

    /// Height of what scrolls in the view: the lists under the master level.
    fn lists_height(&self) -> f32 {
        let section = |rows: usize| if rows == 0 { 0.0 } else { HEADING + ROW * rows as f32 };
        section(self.devices.len()) + section(self.apps.len()) + section(self.mic.is_some() as usize)
    }

    fn draw_view(&mut self, ui: &mut Ui) {
        self.on_screen(ui);
        let body = ui.rect().inset(THEME.pad_panel);
        let (title, body) = body.split_top(TITLE);
        ui.label(title, "Sound", &THEME.primary(THEME.large));
        let (master, lists) = body.split_top(8.0).1.split_top(MASTER);
        if self.output().is_some() {
            let (row, at) = master.split_right(16.0);
            self.master(ui, row.split_right(TRACK_GAP).0, at, BUTTON);
            let level = self.output().map_or(0.0, |output| output.level);
            ui.label_in(title, &format!("{}%", percent(level)), Align::Right, &THEME.secondary(THEME.title));
        } else {
            ui.label(master, "No output device", &THEME.secondary(THEME.body));
        }
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        let area = Rect { w: lists.w + 10.0, ..lists };
        ui.scroll("lists", area, self.lists_height(), |ui| self.draw_lists(ui));
    }

    /// Output devices to pick from, apps with a level and a mute each, the microphone.
    fn draw_lists(&mut self, ui: &mut Ui) {
        let mut rest = ui.rect().split_right(10.0).0;
        let mut take = |height: f32| {
            let (top, below) = rest.split_top(height);
            rest = below;
            top
        };
        let heading = |ui: &mut Ui, row: Rect, text: &str| {
            ui.label(row.split_top(8.0).1, text, &THEME.secondary(THEME.small));
        };

        if !self.devices.is_empty() {
            heading(ui, take(HEADING), "Output");
            let list = take(ROW * self.devices.len() as f32);
            for (i, row) in rows(list, ROW, self.devices.len()) {
                let device = &self.devices[i];
                let tile = row.split_bottom(4.0).0;
                // (by id, not by place: the list can change between the press and the release)
                let clicked = ui.tile_with_radius(("device", &device.id), tile, THEME.radius_small).clicked;
                let ink = if device.is_default { THEME.ink } else { THEME.mute };
                let (icon, line) = tile.inset_xy(12.0, 0.0).split_left(18.0);
                ui.icon(icon, kind_icon(device.kind), ink);
                let (name, check) = line.split_left(10.0).1.split_right(16.0);
                let style = TextStyle { color: ink, ..THEME.primary(THEME.body) };
                ui.label(name.split_right(10.0).0, named(&device.name, "Unnamed device"), &style);
                if device.is_default {
                    ui.icon(check, Icon::Check, THEME.ink);
                } else if clicked && !device.id.is_empty() {
                    // (the check moves when the provider says the device is the default)
                    ui.send(Command::SetDefaultOutput(device.id.clone()));
                    self.own_until = ui.now() + ANSWER;
                }
            }
        }

        if !self.apps.is_empty() {
            heading(ui, take(HEADING), "Apps");
            let list = take(ROW * self.apps.len() as f32);
            for (i, row) in rows(list, ROW, self.apps.len()) {
                let (app, held) = (&mut self.apps[i], &mut self.held);
                ui.scope(("app", app.pid), |ui| app_row(ui, row, app, held));
            }
        }

        if let Some(mic) = &mut self.mic {
            heading(ui, take(HEADING), "Input");
            let (row, at) = take(ROW).split_right(16.0);
            if mic.present {
                // (the words and colors of the Microphone module's pill)
                let (line, icon, color) = match (mic.muted, mic.partial) {
                    (true, true) => (ONE_MUTED, Icon::Mic, THEME.mute),
                    (true, false) => (named(&mic.device_name, "Microphone"), Icon::MicOff, THEME.coral),
                    (false, _) => (named(&mic.device_name, "Microphone"), Icon::Mic, THEME.ink),
                };
                ui.label(row.split_right(TRACK_GAP).0, line, &THEME.primary(THEME.body));
                if icon_button(ui, "mic", at, BUTTON, icon, color) {
                    mic.muted = !mic.muted;
                    ui.send(Command::SetMicMute(mic.muted));
                }
            } else {
                ui.label(row, if mic.partial { UNREACHABLE } else { "No microphone" }, &THEME.secondary(THEME.body));
            }
        }
    }
}

/// One app of the mixer: its icon, its name, its level, its mute.
fn app_row(ui: &mut Ui, row: Rect, app: &mut AppAudio, held: &mut Held<Option<u32>>) {
    let (row, at) = row.split_right(16.0);
    let (row, track) = row.split_right(TRACK_GAP).0.split_right(APP_TRACK);
    let (icon, name) = row.split_left(24.0);
    let icon = Rect::from_center(icon.center(), size(24.0, 24.0));
    let name = name.split_left(10.0).1.split_right(16.0).0;
    let label = named(&app.app_name, "Unknown app");
    match &app.icon {
        Some(image) => ui.image(icon, image, 6.0),
        None => {
            // no icon: the first letter of the name on a small tile
            ui.canvas().fill_rrect(icon, 6.0, THEME.tile);
            let initial: String = label.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
            ui.label_in(icon, &initial, Align::Center, &THEME.secondary(THEME.small));
        }
    }
    ui.label(name, label, &THEME.primary(THEME.body));
    let mut level = clean(app.level);
    if slider(ui, "level", track, &mut level, app.muted) {
        app.level = level;
        if held.news(Some(app.pid), level) {
            ui.send(Command::SetAppVolume { pid: app.pid, level });
        }
    }
    let (speaker, color) = if app.muted { (Icon::VolumeX, THEME.coral) } else { (Icon::Volume2, THEME.ink) };
    if icon_button(ui, "mute", at, BUTTON, speaker, color) {
        app.muted = !app.muted;
        ui.send(Command::SetAppMute { pid: app.pid, muted: app.muted });
    }
}

impl Module for Volume {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        let mut needs = vec![Capability::Volume];
        if cx.view.is_some() {
            // the mixer's lists and its microphone row: only while the view is open
            needs.extend([Capability::Mic, Capability::AudioDevices, Capability::AudioSessions]);
        }
        needs
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Volume(now) => {
                let now = VolumeState { level: clean(now.level), ..now.clone() };
                // News is a change, once a device has been seen, that is not the answer to
                // the island's own controls. (A report can also repeat what is known.)
                let news = self.had_device && cx.now >= self.own_until;
                if let Some(before) = self.state.as_ref().filter(|_| news) {
                    if before.device_id != now.device_id {
                        // (the level and mute that come with it are the new device's own: not a change)
                        self.changed = Some((Change::Device, cx.now));
                    } else if (before.level, before.muted) != (now.level, now.muted) {
                        self.changed = Some((Change::Level, cx.now));
                    }
                }
                self.had_device |= !now.device_id.is_empty();
                self.state = Some(now);
            }
            SysEvent::AudioDevices(AudioDevices { outputs, .. }) => self.devices = outputs.clone(),
            SysEvent::AudioSessions(AudioSessions { apps }) => self.apps = apps.clone(),
            SysEvent::Mic(mic) => self.mic = Some(mic.clone()),
            _ => {}
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let (Some((change, at)), Some(state)) = (self.changed, &self.state) {
            let (key, silent) = match change {
                Change::Level => ("level", state.muted),
                Change::Device => ("device", state.device_id.is_empty()),
            };
            let accent = if silent { THEME.coral } else { THEME.ink };
            // a click on either opens the mixer
            out.push(Activity::transient(key, 120, at, at + SHOWN).accent(accent).expandable());
        }
    }

    fn measure(&self, key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        match (presentation, key, &self.state) {
            (Presentation::Expanded, ..) => size(VIEW_WIDTH, 2.0 * THEME.pad_panel + TITLE + 8.0 + MASTER + self.lists_height()),
            (Presentation::Compact, "device", Some(state)) => {
                let name = gfx.measure(output_name(state), &THEME.primary(THEME.body)).w.ceil().min(NAME_MAX);
                size(THEME.pad_pill + 16.0 + GAP + name + THEME.pad_pill, look::PILL_HEIGHT)
            }
            (Presentation::Compact, ..) => level_pill_size(gfx),
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        match (presentation, key, &self.state) {
            (Presentation::Expanded, ..) => self.draw_view(ui),
            (Presentation::Compact, "device", Some(state)) => {
                let row = ui.rect().inset_xy(THEME.pad_pill, 0.0);
                let (icon, name) = row.split_left(16.0);
                match state.device_id.is_empty() {
                    true => ui.icon(icon, Icon::VolumeX, THEME.coral),
                    false => ui.icon(icon, kind_icon(state.kind), THEME.ink),
                }
                // A label, not a marquee: the pill is gone before a marquee would have
                // moved, and the start of a device's name is the part that tells it apart.
                ui.label(name.split_left(GAP).1, output_name(state), &THEME.primary(THEME.body));
            }
            (Presentation::Compact, _, Some(state)) => {
                let tint = if state.muted { THEME.coral } else { THEME.ink };
                draw_level_pill(ui, speaker(state.level, state.muted), tint, state.level, state.muted);
            }
            _ => {}
        }
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    /// The level and the mute. A click anywhere else on the tile opens the mixer.
    fn draw_tile(&mut self, ui: &mut Ui) {
        self.on_screen(ui);
        let rect = ui.rect();
        let fill = if ui.hovered(rect) { THEME.tile_hover } else { THEME.tile };
        ui.canvas().fill_rrect(rect, THEME.radius, fill);
        let (top, bottom) = rect.inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        let name = name.split_left(8.0).1;
        ui.label(name, "Sound", &THEME.primary(THEME.body));
        if self.output().is_some() {
            // (a slider 20 high and a button 28 across keep clear of each other and of the name)
            self.master(ui, Rect::from_center(bottom.center(), size(bottom.w, 20.0)), icon, 28.0);
            let level = self.output().map_or(0.0, |output| output.level);
            ui.label_in(name, &format!("{}%", percent(level)), Align::Right, &THEME.secondary(THEME.body));
        } else {
            ui.icon(icon, Icon::VolumeX, THEME.mute);
            ui.label(bottom, "No output device", &THEME.secondary(THEME.small));
        }
        if ui.interact("open", rect).clicked {
            ui.open("");
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("ramp", ramp), ("mute", mute), ("device", device), ("view", view), ("view-edges", view_edges), ("tile", tile)]
    }
}

/// What the pill calls the default output.
fn output_name(state: &VolumeState) -> &str {
    if state.device_id.is_empty() {
        "No output device"
    } else {
        named(&state.device_name, "Unnamed device")
    }
}

// ---- scenarios: everything below plays made-up devices and apps ----

fn output(id: &str, name: &str, kind: AudioKind, level: f32) -> VolumeState {
    VolumeState { device_id: id.into(), device_name: name.into(), kind, level, muted: false }
}

/// The default output.
fn speakers(level: f32) -> VolumeState {
    output("spk", "Speakers (Realtek(R) Audio)", AudioKind::Speakers, level)
}

fn headphones(level: f32) -> VolumeState {
    output("hp", "Headphones (Lumen Air)", AudioKind::Headphones, level)
}

fn report(sim: &mut Sim, state: VolumeState) {
    sim.send(SysEvent::Volume(state));
}

/// The glass, in the pixels the pointer uses.
fn glass(sim: &mut Sim) -> Rect {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    Rect { x: of("x"), y: of("y"), w: of("w"), h: of("h") }
}

/// A stand-in for an app's icon: a square of one color with a lighter disc.
fn swatch(rgb: [u8; 3]) -> Option<SharedImage> {
    const SIDE: u32 = 48;
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for i in 0..SIDE * SIDE {
        let (x, y) = ((i % SIDE) as f32 - 23.5, (i / SIDE) as f32 - 23.5);
        let lift = if x.hypot(y) < 11.0 { 90 } else { 0 };
        rgba.extend(rgb.map(|c| c.saturating_add(lift)));
        rgba.push(255);
    }
    Image::new(SIDE, SIDE, rgba).map(Arc::new)
}

/// Three output devices; `default` is the id of the one in use.
fn devices(default: &str) -> SysEvent {
    let device = |id: &str, name: &str, kind| AudioDevice { id: id.into(), name: name.into(), kind, is_default: id == default };
    SysEvent::AudioDevices(AudioDevices {
        outputs: vec![
            device("spk", "Speakers (Realtek(R) Audio)", AudioKind::Speakers),
            device("hp", "Headphones (Lumen Air)", AudioKind::Headphones),
            device("tv", "Aster 27Q (NVIDIA High Definition Audio)", AudioKind::Display),
        ],
        inputs: Vec::new(),
    })
}

/// Five apps: the system's sounds, which have no icon, and four with one.
fn apps() -> Vec<AppAudio> {
    let app = |pid: u32, name: &str, icon, level: f32| AppAudio { pid, app_name: name.into(), icon, level, muted: false, active: true };
    vec![
        app(0, "System sounds", None, 1.0),
        app(4120, "Tidewave", swatch([120, 86, 214]), 0.8),
        app(9012, "Hollow Deep", swatch([196, 120, 24]), 0.55),
        app(11840, "Callisto Browser", swatch([28, 132, 196]), 1.0),
        app(15332, "Chatterbox", swatch([36, 150, 104]), 0.35),
    ]
}

fn microphone(muted: bool) -> SysEvent {
    SysEvent::Mic(MicState { present: true, device_name: "Microphone (Realtek(R) Audio)".into(), level: 0.8, muted, ..Default::default() })
}

/// Opens the Sound view by a click on the level in the pill, lets the providers that
/// start with it report, and says where the view is.
fn open_mixer(sim: &mut Sim) -> Rect {
    report(sim, speakers(0.6));
    report(sim, speakers(0.62));
    sim.run(0.3);
    sim.click_pill();
    sim.send(devices("spk"));
    sim.send(SysEvent::AudioSessions(AudioSessions { apps: apps() }));
    sim.send(microphone(false));
    sim.run(1.0);
    glass(sim)
}

fn ramp(sim: &mut Sim) {
    sim.columns = 6;
    report(sim, speakers(0.3));
    sim.run(0.5);
    sim.snap("the level at start: nothing");
    report(sim, speakers(0.32));
    sim.sequence("one press: 32%", 0.3, 3);
    sim.run(0.5);
    // a held key: 2% thirty times a second
    for step in 1..=24 {
        report(sim, speakers(0.32 + 0.02 * step as f32));
        sim.run(1.0 / 30.0);
        if step % 3 == 0 {
            sim.snap(&format!("held: {}%", 32 + 2 * step));
        }
    }
    sim.sequence("let go at 80%: the bar arrives", 0.2, 2);
    for step in 1..=40 {
        report(sim, speakers(0.8 - 0.02 * step as f32));
        sim.run(1.0 / 30.0);
        if step % 8 == 0 {
            sim.snap(&format!("held down: {}%", 80 - 2 * step));
        }
    }
    sim.run(0.5);
    sim.snap("0%: no waves");
    for (level, label) in [(0.05, "5%"), (0.49, "49%: one wave"), (0.5, "50%: two"), (1.0, "100%")] {
        report(sim, speakers(level));
        sim.run(0.6);
        sim.snap(label);
    }
    sim.run(1.2);
    sim.sequence("2 s after the last change", 0.4, 3);
}

fn mute(sim: &mut Sim) {
    report(sim, speakers(0.4));
    report(sim, speakers(0.42));
    sim.run(0.6);
    sim.snap("42%");
    report(sim, VolumeState { muted: true, ..speakers(0.42) });
    sim.run(0.1);
    sim.snap("muted, 0.1 s on: no cross-fade");
    sim.run(0.5);
    sim.snap("muted: coral, the level in grey");
    report(sim, VolumeState { muted: true, ..speakers(0.6) });
    sim.run(0.6);
    sim.snap("the level changes while muted");
    report(sim, speakers(0.6));
    sim.run(0.6);
    sim.snap("unmuted");
    report(sim, VolumeState { muted: true, ..speakers(0.0) });
    sim.run(0.6);
    sim.snap("muted at 0%");
    report(sim, VolumeState { muted: true, ..speakers(1.0) });
    sim.run(0.6);
    sim.snap("muted at 100%");
    sim.run(1.5);
    sim.snap("handed back");
}

fn device(sim: &mut Sim) {
    report(sim, speakers(0.4));
    sim.run(0.3);
    let others = [
        ("headphones", headphones(0.7)),
        ("a monitor's speakers, a long name", output("tv", "Aster 27Q (NVIDIA High Definition Audio)", AudioKind::Display, 1.0)),
        ("Bluetooth", output("bt", "Pebble Buds", AudioKind::Bluetooth, 0.5)),
        ("a virtual device", output("vs", "Loopback (Virtual Cable)", AudioKind::Virtual, 1.0)),
        ("back to the speakers", speakers(0.4)),
    ];
    for (label, state) in others {
        report(sim, state);
        sim.run(0.7);
        sim.snap(label);
    }
    report(sim, speakers(0.42));
    sim.sequence("then a change of level", 0.3, 2);
    for (label, name) in crate::sim::scenarios::HOSTILE {
        report(sim, output(label, name, AudioKind::Other, 0.5));
        sim.run(0.7);
        sim.snap(&format!("named: {label}"));
    }
    report(sim, VolumeState::default());
    sim.run(0.7);
    sim.snap("the last device went away");
    sim.run(1.5);
    sim.snap("handed back");
}

fn view(sim: &mut Sim) {
    sim.columns = 4;
    let view = open_mixer(sim);
    let at = |x: f32, y: f32| (view.x + x, view.y + y);
    sim.leave();
    sim.run(0.5);
    sim.snap("3 devices, 5 apps, the microphone");
    // the second device: pointer over it, then picked; the provider answers
    let (x, y) = at(200.0, 182.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("pointer over the headphones");
    sim.click(x, y);
    sim.send(devices("hp"));
    report(sim, headphones(0.3));
    sim.run(0.5);
    sim.snap("picked: the provider says so, at its level");
    // the master level: dragged from 30% to 85%
    let (x, y) = at(20.0 + 320.0 * 0.3, 74.0);
    sim.press(x, y);
    sim.run(0.1);
    let (x, y) = at(20.0 + 320.0 * 0.85, 74.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("dragging the master level");
    sim.release(x, y);
    report(sim, headphones(0.85));
    let (x, y) = at(372.0, 74.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("pointer over the speaker");
    sim.click(x, y);
    report(sim, VolumeState { muted: true, ..headphones(0.85) });
    sim.run(0.5);
    sim.snap("muted: coral, its level faint");
    sim.click(x, y);
    report(sim, headphones(0.85));
    // an app: its level dragged down, then muted
    let (x, y) = at(200.0 + 140.0 * 0.8, 336.0);
    sim.press(x, y);
    sim.run(0.1);
    let (x, y) = at(200.0 + 140.0 * 0.3, 336.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("dragging an app's level");
    sim.release(x, y);
    let (x, y) = at(372.0, 376.0);
    sim.click(x, y);
    let (x, y) = at(372.0, 528.0);
    sim.click(x, y);
    sim.leave();
    sim.run(0.5);
    sim.snap("an app and the microphone muted");
    sim.send(SysEvent::Mic(MicState { present: true, device_name: "Desk".into(), muted: true, partial: true, ..Default::default() }));
    sim.run(0.5);
    sim.snap("one microphone muted, the other could not be reached");
}

fn view_edges(sim: &mut Sim) {
    sim.columns = 4;
    let view = open_mixer(sim);
    // more apps than fit: the lists scroll under the master level
    let mut many = apps();
    for round in 1..3 {
        many.extend(apps().into_iter().map(|app| AppAudio { pid: app.pid + round, ..app }));
    }
    sim.send(SysEvent::AudioSessions(AudioSessions { apps: many }));
    sim.leave();
    sim.run(0.8);
    sim.snap("15 apps: as tall as a view gets");
    sim.wheel(view.x + 200.0, view.y + 300.0, -4.0);
    sim.run(0.6);
    sim.snap("scrolled four notches");
    sim.wheel(view.x + 200.0, view.y + 300.0, -40.0);
    sim.leave();
    sim.run(0.6);
    sim.snap("the end of the lists");
    // names nobody chose to be nice to a layout, apps without icons, numbers that are not numbers
    let hostile = crate::sim::scenarios::HOSTILE;
    let device = |i: usize| AudioDevice { id: format!("d{i}"), name: hostile[i].1.into(), kind: AudioKind::Other, is_default: i == 1 };
    sim.send(SysEvent::AudioDevices(AudioDevices { outputs: (0..3).map(device).collect(), inputs: Vec::new() }));
    let app = |i: usize| AppAudio { pid: i as u32, app_name: hostile[i].1.into(), icon: None, level: [f32::NAN, 0.5, 7.0][i % 3], muted: i == 3, active: false };
    sim.send(SysEvent::AudioSessions(AudioSessions { apps: (0..7).map(app).collect() }));
    sim.send(SysEvent::Mic(MicState { present: true, device_name: hostile[1].1.into(), level: 0.5, muted: true, ..Default::default() }));
    sim.run(0.8);
    sim.snap("hostile names, no icons");
    // nothing at all
    report(sim, VolumeState::default());
    sim.send(SysEvent::AudioDevices(AudioDevices::default()));
    sim.send(SysEvent::AudioSessions(AudioSessions::default()));
    sim.send(SysEvent::Mic(MicState::default()));
    sim.run(0.8);
    sim.snap("no output, no apps, no microphone");
}

fn tile(sim: &mut Sim) {
    sim.columns = 4;
    report(sim, speakers(0.62));
    sim.ipc("shell", "home", serde_json::Value::Null);
    sim.run(0.8);
    sim.snap("the tile on Home");
    let middle = sim.tile_center("volume").expect("the tile");
    let at = |x: f32, y: f32| (middle.x - 92.0 + x, middle.y - 40.0 + y); // from the tile's corner
    let (x, y) = at(100.0, 24.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("pointer over it");
    let (x, y) = at(12.0 + 160.0 * 0.62, 52.0);
    sim.press(x, y);
    let (x, y) = at(12.0 + 160.0 * 0.25, 52.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("dragging the level");
    sim.release(x, y);
    report(sim, speakers(0.25));
    let (x, y) = at(21.0, 24.0);
    sim.move_to(x, y);
    sim.run(0.3);
    sim.snap("pointer over the speaker");
    sim.click(x, y);
    report(sim, VolumeState { muted: true, ..speakers(0.25) });
    sim.run(0.4);
    sim.snap("muted");
    report(sim, speakers(1.0));
    sim.run(0.4);
    sim.snap("100%");
    report(sim, VolumeState::default());
    sim.run(0.4);
    sim.snap("no output device");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::Key;
    use serde_json::Value;

    fn sim() -> Sim {
        Sim::new().with_modules(&[new])
    }

    /// Who has the pill: `volume level`, say, or `-` when nobody has.
    fn owner(sim: &mut Sim) -> String {
        let state = sim.state();
        match (state["owner"]["module"].as_str(), state["owner"]["key"].as_str()) {
            (Some(module), Some(key)) => format!("{module} {key}"),
            _ => "-".into(),
        }
    }

    /// How many pixels of the last frame are this color, near enough.
    fn pixels(sim: &Sim, color: Color) -> usize {
        let near = |px: &&[u8]| px[3] > 200 && [color.r, color.g, color.b].iter().zip(px.iter()).all(|(c, p)| (c * 255.0 - *p as f32).abs() < 40.0);
        sim.frame().map_or(0, |frame| frame.rgba.chunks_exact(4).filter(near).count())
    }

    /// Opens the Sound view by a click on the level in the pill, and says where it is.
    fn open_view(sim: &mut Sim) -> Rect {
        report(sim, speakers(0.3));
        report(sim, speakers(0.4));
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "volume");
        sim.commands();
        glass(sim)
    }

    #[test]
    fn the_first_report_shows_nothing_and_a_change_shows_the_level_for_two_seconds() {
        let mut sim = sim();
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume], "the volume is watched from the start");
        report(&mut sim, speakers(0.3));
        assert_eq!(owner(&mut sim), "-", "the state at start is not news");
        report(&mut sim, speakers(0.3));
        assert_eq!(owner(&mut sim), "-", "nor is a report that repeats it");
        report(&mut sim, speakers(0.32));
        assert_eq!(owner(&mut sim), "volume level");
        assert_eq!(sim.state()["presentation"], "compact");
        // every further change keeps it for two more seconds
        sim.run(1.5);
        report(&mut sim, speakers(0.34));
        sim.run(1.9);
        assert_eq!(owner(&mut sim), "volume level");
        assert!(!sim.update().animating, "nothing moves while the level rests");
        sim.run(0.2);
        assert_eq!(owner(&mut sim), "-", "handed back 2 s after the last change");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "and the island is asleep again");
    }

    #[test]
    fn a_device_that_appears_after_a_start_without_one_is_still_the_state_at_start() {
        let mut sim = sim();
        report(&mut sim, VolumeState::default()); // the audio service was not up yet
        report(&mut sim, speakers(0.3));
        assert_eq!(owner(&mut sim), "-");
        // from here on, losing the device and getting one back are news
        report(&mut sim, VolumeState::default());
        assert_eq!(owner(&mut sim), "volume device");
        sim.run(0.5);
        assert!(pixels(&sim, THEME.coral) > 10, "no output at all is coral");
        sim.run(2.0);
        assert_eq!(owner(&mut sim), "-");
        report(&mut sim, speakers(0.3));
        assert_eq!(owner(&mut sim), "volume device");
    }

    #[test]
    fn a_new_default_device_shows_the_device_and_a_change_on_it_the_level() {
        let mut sim = sim();
        report(&mut sim, speakers(0.3));
        report(&mut sim, VolumeState { muted: true, ..headphones(0.8) });
        assert_eq!(owner(&mut sim), "volume device", "its level and mute are another device's, not a change");
        sim.run(1.0);
        let short = glass(&mut sim).w;
        assert_eq!(pixels(&sim, THEME.coral), 0, "the device is what is shown, not its mute");
        report(&mut sim, VolumeState { muted: true, ..headphones(0.82) });
        assert_eq!(owner(&mut sim), "volume level", "a change on the new device is a change of level");
        // the pill fits the name, up to a limit
        report(&mut sim, speakers(0.3));
        sim.run(1.0);
        let longer = glass(&mut sim).w;
        report(&mut sim, output("tv", &"Aster 27Q ".repeat(30), AudioKind::Display, 0.3));
        sim.run(1.0);
        let longest = glass(&mut sim).w;
        assert!(short < longer && longer < longest, "{short} {longer} {longest}");
        assert_eq!(longest, THEME.pad_pill + 16.0 + GAP + NAME_MAX + THEME.pad_pill);
    }

    #[test]
    fn the_pill_keeps_its_size_from_one_value_to_the_next() {
        let mut sim = sim();
        report(&mut sim, speakers(0.5));
        let mut widths = Vec::new();
        for (level, muted) in [(0.0, false), (0.07, false), (0.5, false), (1.0, false), (1.0, true), (0.0, true)] {
            report(&mut sim, VolumeState { muted, ..speakers(level) });
            sim.run(1.0);
            assert_eq!(owner(&mut sim), "volume level");
            widths.push(glass(&mut sim).w);
        }
        assert!(widths.iter().all(|w| *w == widths[0] && *w > 150.0), "{widths:?}");
    }

    /// How many pixels of the bar are filled in the last frame, counted along its middle.
    fn filled(sim: &mut Sim) -> i32 {
        let pill = glass(sim);
        let frame = sim.frame().expect("a frame");
        let (left, top) = ((pill.x - frame.origin.0 as f32) as usize, (pill.y - frame.origin.1 as f32) as usize);
        let row = &frame.rgba[(top + 17) * frame.width as usize * 4..][..frame.width as usize * 4];
        let bar = left + (THEME.pad_pill + 16.0 + GAP) as usize;
        (bar..bar + BAR.w as usize).take_while(|&x| row[x * 4] > 200).count() as i32
    }

    #[test]
    fn while_a_key_is_held_the_bar_follows_in_small_steps_and_comes_to_rest_at_the_level() {
        let mut sim = sim();
        report(&mut sim, speakers(0.2));
        report(&mut sim, speakers(0.22));
        sim.run(1.0); // (until the glass has its size: the probe below goes by where it is)
        let mut bar = vec![filled(&mut sim)];
        assert_eq!(bar[0], (BAR.w * 0.22).round() as i32, "it appears at the level, without a run-up");
        // 2% thirty times a second, up to 80%, then let go
        for step in 1..=29 {
            report(&mut sim, speakers(0.22 + 0.02 * step as f32));
            for _ in 0..2 {
                sim.run(1.0 / 60.0);
                bar.push(filled(&mut sim));
            }
        }
        for _ in 0..60 {
            sim.run(1.0 / 60.0);
            bar.push(filled(&mut sim));
        }
        assert!(bar.windows(2).all(|pair| (0..=2).contains(&(pair[1] - pair[0]))), "a pixel or two a frame, never back: {bar:?}");
        assert_eq!(bar.last(), Some(&((BAR.w * 0.8).round() as i32)), "{bar:?}");
        assert!(!sim.update().animating, "then nothing moves");
    }

    #[test]
    fn muted_is_coral_and_nothing_else_is() {
        let mut sim = sim();
        report(&mut sim, speakers(0.4));
        report(&mut sim, speakers(0.5));
        sim.run(0.5);
        assert_eq!(pixels(&sim, THEME.coral), 0);
        assert!(pixels(&sim, THEME.ink) > 88 * 2, "the filled half of the bar is ink");
        report(&mut sim, VolumeState { muted: true, ..speakers(0.5) });
        sim.run(0.5);
        assert!(pixels(&sim, THEME.coral) > 10, "the crossed-out speaker");
        assert_eq!(pixels(&sim, THEME.ink), 0, "and its level is grey");
        assert_eq!(owner(&mut sim), "volume level", "muting is the same activity: nothing cross-fades");
    }

    #[test]
    fn the_speaker_and_the_number_follow_the_level() {
        let shown = |level: f32| (percent(level), speaker(level, false));
        assert_eq!(shown(0.0), (0, Icon::Volume));
        assert_eq!(shown(0.004), (0, Icon::Volume), "what reads 0% has no waves");
        assert_eq!(shown(0.006), (1, Icon::Volume1));
        assert_eq!(shown(0.494), (49, Icon::Volume1));
        assert_eq!(shown(0.496), (50, Icon::Volume2));
        assert_eq!(shown(1.0), (100, Icon::Volume2));
        // numbers from outside can be anything
        assert_eq!([shown(7.0), shown(-1.0), shown(f32::NAN), shown(f32::INFINITY)], [(100, Icon::Volume2), (0, Icon::Volume), (0, Icon::Volume), (0, Icon::Volume)]);
        assert_eq!([speaker(0.8, true), speaker(0.0, true)], [Icon::VolumeX; 2]);
    }

    #[test]
    fn a_name_that_says_nothing_gets_words() {
        assert_eq!(named("Speakers (Realtek(R) Audio)", "Unnamed device"), "Speakers (Realtek(R) Audio)");
        assert_eq!([named("", "Unnamed device"), named(" \t\n", "Unnamed device")], ["Unnamed device"; 2]);
        assert_eq!(output_name(&output("x", "", AudioKind::Other, 0.5)), "Unnamed device");
        assert_eq!(output_name(&VolumeState::default()), "No output device");
    }

    #[test]
    fn the_mixer_providers_run_only_while_the_view_is_open() {
        let mut sim = sim();
        open_view(&mut sim);
        let open = [Capability::Presence, Capability::Volume, Capability::Mic, Capability::AudioDevices, Capability::AudioSessions];
        assert_eq!(sim.app().needs(), open);
        sim.key(Key::Escape);
        sim.run(0.5);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
        // Home shows the tile, which needs none of them
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.5);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Volume]);
    }

    #[test]
    fn what_the_islands_own_slider_sets_is_not_announced() {
        let mut sim = sim();
        let view = open_view(&mut sim);
        // the master level's track runs from 20 to 340, 74 below the top
        let at = |fraction: f32| view.x + 20.0 + 320.0 * fraction;
        sim.press(at(0.4), view.y + 74.0);
        sim.run(0.1);
        sim.move_to(at(0.75), view.y + 74.0);
        sim.run(0.1);
        sim.release(at(0.75), view.y + 74.0);
        sim.run(0.1);
        let sent = sim.commands();
        assert!(matches!(sent.last(), Some(Command::SetVolume(level)) if (level - 0.75).abs() < 0.01), "{sent:?}");
        assert!(sent.iter().all(|command| matches!(command, Command::SetVolume(_))), "{sent:?}");
        // the provider answers, the view closes: nothing to announce
        report(&mut sim, speakers(0.75));
        sim.key(Key::Escape);
        sim.run(0.3);
        assert_eq!(owner(&mut sim), "-");
        // a change from somewhere else, later, is news again
        sim.run(1.0);
        report(&mut sim, speakers(0.5));
        assert_eq!(owner(&mut sim), "volume level");
    }

    #[test]
    fn an_answer_that_comes_after_the_view_has_closed_is_still_an_answer() {
        let mut sim = sim();
        let view = open_view(&mut sim);
        sim.press(view.x + 20.0 + 320.0 * 0.9, view.y + 74.0);
        sim.run(0.05);
        assert_eq!(sim.commands().len(), 1);
        sim.key(Key::Escape); // closed with the slider still held
        report(&mut sim, speakers(0.9));
        sim.run(0.3);
        assert_eq!(owner(&mut sim), "-");
        sim.run(2.0);
        assert_eq!(owner(&mut sim), "-");
    }

    #[test]
    fn a_device_picked_in_the_view_is_not_announced() {
        let mut sim = sim();
        let view = open_mixer(&mut sim);
        sim.commands();
        sim.click(view.x + 200.0, view.y + 182.0); // the second device
        assert_eq!(sim.commands(), [Command::SetDefaultOutput("hp".into())]);
        sim.key(Key::Escape); // closed before the provider answers
        sim.run(0.1);
        report(&mut sim, headphones(0.3));
        sim.run(0.3);
        assert_eq!(owner(&mut sim), "-", "that is the answer to the click");
        sim.run(1.0);
        report(&mut sim, speakers(0.62));
        assert_eq!(owner(&mut sim), "volume device", "one that changes by itself is news");
    }

    #[test]
    fn what_was_on_screen_in_the_view_or_on_home_is_not_announced_afterwards() {
        let mut sim = sim();
        // a change from outside while the view is open: the view shows it
        open_view(&mut sim);
        report(&mut sim, speakers(0.9));
        sim.run(0.1);
        sim.key(Key::Escape);
        sim.run(0.3);
        assert_eq!(owner(&mut sim), "-");
        // a level that is showing when Home opens does not come back when Home closes
        sim.run(1.0);
        report(&mut sim, speakers(0.8));
        assert_eq!(owner(&mut sim), "volume level");
        let at = sim.pill_center();
        sim.right_click(at.x, at.y);
        sim.run(0.3);
        assert_eq!(sim.state()["view"], "home");
        sim.key(Key::Escape);
        sim.run(0.3);
        assert_eq!(owner(&mut sim), "-");
    }

    #[test]
    fn a_held_slider_asks_for_each_value_once() {
        let mut sim = sim();
        let view = open_view(&mut sim);
        let at = |fraction: f32| view.x + 20.0 + 320.0 * fraction;
        sim.press(at(0.6), view.y + 74.0);
        sim.run(0.1);
        assert_eq!(sim.commands().len(), 1);
        // real devices answer a little off what was asked; the hand has not moved
        report(&mut sim, speakers(0.5999));
        sim.run(0.5);
        report(&mut sim, speakers(0.55)); // and an answer to something older comes late
        sim.run(0.5);
        assert_eq!(sim.commands(), [], "an answer is no reason to ask again");
        sim.move_to(at(0.7), view.y + 74.0);
        sim.run(0.1);
        assert_eq!(sim.commands().len(), 1, "moving on is");
        report(&mut sim, speakers(0.66));
        sim.release(at(0.7), view.y + 74.0);
        sim.run(0.1);
        assert_eq!(sim.commands(), [], "letting go where it was held is not");
        // the next press starts afresh, even on the very same spot
        report(&mut sim, speakers(0.2));
        sim.click(at(0.7), view.y + 74.0);
        sim.run(0.1);
        assert_eq!(sim.commands().len(), 1);
    }

    #[test]
    fn the_view_sends_what_its_controls_set() {
        let mut sim = sim();
        let small = open_view(&mut sim).h;
        sim.send(devices("spk"));
        sim.send(SysEvent::AudioSessions(AudioSessions { apps: apps() }));
        sim.send(microphone(false));
        sim.run(1.0);
        let view = glass(&mut sim);
        assert_eq!((view.w, view.h), (400.0, 568.0), "three devices, five apps and the microphone under the master level");
        assert!(small < view.h, "it grows as the lists arrive");
        let mut click = |x: f32, y: f32| {
            sim.click(view.x + x, view.y + y);
            sim.run(0.1);
            sim.commands()
        };
        assert_eq!(click(372.0, 74.0), [Command::SetMute(true)], "the speaker beside the master level");
        assert_eq!(click(200.0, 142.0), [], "the default device is the default already");
        assert_eq!(click(200.0, 182.0), [Command::SetDefaultOutput("hp".into())]);
        assert_eq!(click(372.0, 336.0), [Command::SetAppMute { pid: 4120, muted: true }], "the second app's speaker");
        assert_eq!(click(372.0, 336.0), [Command::SetAppMute { pid: 4120, muted: false }], "and back");
        assert_eq!(click(372.0, 528.0), [Command::SetMicMute(true)]);
        // the third app's level: its track runs from 200 to 340
        let sent = click(200.0 + 140.0 * 0.25, 376.0);
        assert!(matches!(sent[..], [Command::SetAppVolume { pid: 9012, level }] if (level - 0.25).abs() < 0.01), "{sent:?}");
        // the wheel over the master level: 5% a notch, from the 40% it is at
        sim.wheel(view.x + 200.0, view.y + 74.0, 1.0);
        sim.run(0.1);
        let sent = sim.commands();
        assert!(matches!(sent[..], [Command::SetVolume(level)] if (level - 0.45).abs() < 0.001), "{sent:?}");
    }

    #[test]
    fn the_microphone_button_says_muted_only_when_none_is_missing_and_can_always_unmute() {
        let mut sim = sim();
        open_view(&mut sim);
        let state = |muted, partial| SysEvent::Mic(MicState { present: true, device_name: "Desk".into(), level: 0.8, muted, partial });
        sim.send(state(true, true));
        sim.run(1.0);
        let view = glass(&mut sim);
        let coral = |sim: &mut Sim| {
            sim.run(0.5);
            pixels(sim, THEME.coral)
        };
        let click = |sim: &mut Sim| {
            sim.click(view.x + 372.0, view.y + view.h - 40.0);
            sim.run(0.1);
            sim.commands()
        };
        assert_eq!(coral(&mut sim), 0, "one is muted, the other could not be reached");
        assert_eq!(click(&mut sim), [Command::SetMicMute(false)]);
        sim.send(state(false, true));
        assert_eq!(click(&mut sim), [Command::SetMicMute(true)]);
        assert_eq!(coral(&mut sim), 0, "nor is it said before the answer comes");
        sim.send(state(true, false)); // the other one could be reached, and is muted too
        assert!(coral(&mut sim) > 10);
        assert_eq!(click(&mut sim), [Command::SetMicMute(false)]);
        assert_eq!(coral(&mut sim), 0);
        sim.send(state(true, false)); // it did not work: the answer puts the icon right
        assert!(coral(&mut sim) > 10);
    }

    #[test]
    fn the_line_about_a_missing_microphone_fits_its_row() {
        let mut gfx = Gfx::new();
        let width = gfx.measure(ONE_MUTED, &THEME.primary(THEME.body)).w;
        assert!(width <= VIEW_WIDTH - 2.0 * THEME.pad_panel - 16.0 - TRACK_GAP, "{width}");
    }

    #[test]
    fn a_click_on_a_device_picks_the_one_that_was_pressed_or_none() {
        // presses the second device, reports `ids`, lets go: what goes out?
        let picked = |ids: &[&str]| {
            let mut sim = sim();
            open_view(&mut sim);
            sim.send(devices("spk"));
            sim.run(1.0);
            let view = glass(&mut sim);
            sim.press(view.x + 200.0, view.y + 182.0);
            let device = |id: &&str| AudioDevice { id: id.to_string(), name: format!("Device {id}"), kind: AudioKind::Other, is_default: *id == "spk" };
            sim.send(SysEvent::AudioDevices(AudioDevices { outputs: ids.iter().map(device).collect(), inputs: Vec::new() }));
            sim.run(0.1);
            sim.release(view.x + 200.0, view.y + 182.0);
            sim.run(0.1);
            sim.commands()
        };
        assert_eq!(picked(&["spk", "tv"]), [], "it is gone, and another is in its place");
        assert_eq!(picked(&["spk", "new", "hp", "tv"]), [], "another has pushed it down");
        assert_eq!(picked(&["hp", "tv"]), [], "it has moved up, from under the pointer");
        assert_eq!(picked(&["spk", "hp"]), [Command::SetDefaultOutput("hp".into())], "still there: a change below it is no matter");
    }

    #[test]
    fn the_tile_sets_level_and_mute_and_opens_the_view() {
        let mut sim = sim();
        report(&mut sim, speakers(0.3));
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        let middle = sim.tile_center("volume").expect("the tile");
        let (x, y) = (middle.x - 92.0, middle.y - 40.0); // the tile's corner
        // the slider's track runs the width of the tile's content, 52 below its top
        sim.click(x + 12.0 + 160.0 * 0.5, y + 52.0);
        sim.run(0.1);
        let sent = sim.commands();
        assert!(matches!(sent[..], [Command::SetVolume(level)] if (level - 0.5).abs() < 0.01), "{sent:?}");
        sim.click(x + 21.0, y + 24.0); // the speaker in its corner
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::SetMute(true)]);
        report(&mut sim, VolumeState { muted: true, ..speakers(0.5) });
        sim.click(x + 100.0, y + 24.0); // anywhere else
        sim.run(0.5);
        assert_eq!(sim.state()["view"], "volume");
        assert_eq!(sim.commands(), []);
        sim.ipc("shell", "close", Value::Null);
        sim.run(0.5);
        assert_eq!(owner(&mut sim), "-", "what was set in the tile is not announced either");
    }

    #[test]
    fn hostile_names_and_numbers_are_drawn_without_complaint() {
        for (what, name) in crate::sim::scenarios::HOSTILE {
            let mut sim = sim();
            report(&mut sim, speakers(f32::NAN));
            report(&mut sim, output("x", name, AudioKind::Other, f32::INFINITY));
            sim.run(0.5);
            assert_eq!(owner(&mut sim), "volume device", "{what}");
            assert!(glass(&mut sim).w <= 340.0, "{what}");
            sim.click_pill();
            let device = AudioDevice { id: "x".into(), name: name.into(), kind: AudioKind::Other, is_default: true };
            let nameless = AudioDevice { id: String::new(), is_default: false, ..device.clone() };
            sim.send(SysEvent::AudioDevices(AudioDevices { outputs: vec![device, nameless], inputs: Vec::new() }));
            let app = AppAudio { pid: 7, app_name: name.into(), icon: None, level: f32::NAN, muted: true, active: false };
            sim.send(SysEvent::AudioSessions(AudioSessions { apps: vec![app.clone(), app] }));
            sim.send(SysEvent::Mic(MicState { present: true, device_name: name.into(), level: -3.0, muted: true, ..Default::default() }));
            sim.run(1.0);
            assert_eq!(sim.state()["view"], "volume", "{what}");
            assert!(sim.frame().is_some(), "{what}");
            // a device without an id cannot be picked
            let view = glass(&mut sim);
            sim.commands();
            sim.click(view.x + 200.0, view.y + 182.0);
            sim.run(0.1);
            assert_eq!(sim.commands(), [], "{what}");
            // and everything goes away under the open view
            report(&mut sim, VolumeState { level: -1.0, ..Default::default() });
            sim.send(SysEvent::Mic(MicState::default()));
            sim.run(0.5);
            assert!(sim.frame().is_some(), "{what}");
        }
    }
}

//! Settings: everything the user can switch, place and bind. Four pages under one fixed
//! header; a page that is taller than the room under the header scrolls there. Every row
//! of every page is the same height and is laid out on the same lines: what it is at the
//! left, with one line of explanation under it where that helps, and its control at the
//! right.
//!
//! A control changes the settings through `Host::edit`: the island applies the change at
//! once and saves it, so nothing here waits for a restart. Two things are not settings
//! but requests to the platform, sent as commands: starting with Windows (the switch
//! shows what the platform answers) and opening the log folder.

use super::super::host::{Host, ModuleInfo};
use super::{shortcuts, View, Views};
use crate::color::Color;
use crate::config::{HAlign, IdleStyle, TaskbarMode, VEdge};
use crate::geom::{size, vec2, Rect, Size};
use crate::gfx::{Align, Gfx, Icon, TextStyle, Weight};
use crate::modules::{OptionKind, OptionSpec};
use crate::sys::Command;
use crate::ui::{Response, Ui, THEME};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::hash::Hash;

/// So tall that the bottom edge cuts a row of General and one of Modules in half, and
/// Shortcuts under the title of a group (`the_fold_cuts_a_row_where_a_page_goes_on`): a
/// page that ended between two rows would look complete, with more of it below.
pub const SIZE: Size = size(520.0, 576.0);
/// The two lines of the header (the title, the pages), and the space under each.
const BAR: f32 = 32.0;
const BAR_GAP: f32 = 12.0;
/// How far below the panel's top edge a page begins.
pub(super) const TOP: f32 = THEME.pad_panel + 2.0 * (BAR + BAR_GAP);
/// Every row of every page.
pub(super) const ROW: f32 = 52.0;
/// The title of a group of rows, and the space above one that is not the first line of its page.
pub(super) const TITLE: f32 = 28.0;
pub(super) const GROUP_GAP: f32 = 12.0;
/// What a row's control takes of its right end: one choice of a few, a switch.
pub(super) const SEGMENT: f32 = 64.0;
pub(super) const SWITCH: f32 = 56.0;
/// A slider, and the number at its right.
const SLIDER: f32 = 168.0;
const NUMBER: f32 = 44.0;
/// How tall a control with choices is in its row.
const CONTROL: f32 = 28.0;
/// How far a row that can be clicked lights up beyond its text, left and right.
pub(super) const BLEED: f32 = 10.0;
/// How far a page's box runs into the panel's padding at the right: the scroll thumb sits
/// at its end, clear of a row that is lit.
const EDGE: f32 = 15.0;
/// Where the text of a module's row begins, after its icon. Its options line up with it.
const INDENT: f32 = 32.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    General,
    Modules,
    Shortcuts,
    About,
}

const PAGES: [(&str, Page); 4] = [("General", Page::General), ("Modules", Page::Modules), ("Shortcuts", Page::Shortcuts), ("About", Page::About)];

/// What the header says for as long as the settings file cannot be written.
const UNSAVED: &str = "Changes cannot be saved to the settings file.";

/// One line of a page: the title of a group of rows, or a row.
pub(super) enum Line<T> {
    Title(&'static str),
    Row(T),
}

/// How far down its page each line begins, and how tall the page is.
pub(super) fn tops<T>(lines: &[Line<T>]) -> (Vec<f32>, f32) {
    let mut y = 0.0;
    let place = |(i, line): (usize, &Line<T>)| {
        let (gap, height) = match line {
            Line::Title(_) => (if i > 0 { GROUP_GAP } else { 0.0 }, TITLE),
            Line::Row(_) => (0.0, ROW),
        };
        y += gap + height;
        y - height
    };
    (lines.iter().enumerate().map(place).collect(), y)
}

/// Draws a page in `area`: its lines one under the other, scrolling when they are taller
/// than the area. `row` draws one row in the box it is given; the titles are drawn here,
/// faded by `titles` (1 = as they are).
pub(super) fn page<T>(ui: &mut Ui, id: &str, area: Rect, lines: &[Line<T>], titles: f32, mut row: impl FnMut(&mut Ui, &T, Rect)) {
    let (tops, height) = tops(lines);
    ui.scroll(id, area, height, |ui| {
        let content = Rect { x: ui.rect().x + BLEED, w: ui.rect().w - BLEED - EDGE, ..ui.rect() };
        for (line, top) in lines.iter().zip(tops) {
            match line {
                Line::Title(title) => {
                    let style = TextStyle::new(THEME.small, Weight::Semibold, THEME.mute.fade(titles));
                    ui.label(Rect { y: content.y + top, h: TITLE, ..content }, title, &style);
                }
                Line::Row(item) => row(ui, item, Rect { y: content.y + top, h: ROW, ..content }),
            }
        }
    });
}

/// A row's words: what it is, and under that one line that explains it, if there is one.
pub(super) fn words(ui: &mut Ui, row: Rect, label: &str, caption: &str, ink: Color) {
    // (on a panel cut to a small screen a control can leave its row's words no room at all)
    let row = Rect { w: row.w.max(0.0), ..row };
    let style = TextStyle { color: ink, ..THEME.primary(THEME.body) };
    if caption.is_empty() {
        ui.label(row, label, &style);
        return;
    }
    ui.label(Rect { y: row.y + 8.0, h: 18.0, ..row }, label, &style);
    ui.label(Rect { y: row.y + 27.0, h: 17.0, ..row }, caption, &THEME.secondary(THEME.small));
}

/// The click target of a row that does something when clicked: lit under the pointer as
/// tiles are, and nothing at rest.
pub(super) fn lit(ui: &mut Ui, id: impl Hash, area: Rect) -> Response {
    let response = ui.interact_with_radius(id, area, THEME.radius_small);
    let fill = match response {
        Response { pressed: true, .. } => THEME.tile_pressed,
        Response { hovered: true, .. } => THEME.tile_hover,
        _ => return response,
    };
    ui.canvas().fill_rrect(area, THEME.radius_small, fill);
    response
}

/// A row with a switch. Only the switch's end of the row takes the click: here a stray
/// click on a label must not change anything. Returns the new state when it was flipped.
fn switch(ui: &mut Ui, id: impl Hash, row: Rect, label: &str, caption: &str, on: bool) -> Option<bool> {
    let (text, control) = row.split_right(SWITCH);
    words(ui, Rect { w: text.w - 12.0, ..text }, label, caption, THEME.ink);
    let mut on = on;
    ui.toggle(id, control, &mut on).then_some(on)
}

/// A row that offers the values of `table` (each with its name, and a line that says
/// what choosing it means). Returns the value picked when it is another than `now`.
fn choice<V: Copy + PartialEq>(ui: &mut Ui, id: &str, row: Rect, label: &str, table: &[(V, &str, &str)], now: V) -> Option<V> {
    let at = table.iter().position(|(value, ..)| *value == now).unwrap_or(0);
    let (text, control) = row.split_right(SEGMENT * table.len() as f32);
    words(ui, Rect { w: text.w - 16.0, ..text }, label, table.get(at).map_or("", |choice| choice.2), THEME.ink);
    let names: Vec<&str> = table.iter().map(|(_, name, _)| *name).collect();
    let mut picked = at;
    let changed = ui.segmented(id, control.inset_xy(0.0, (ROW - CONTROL) / 2.0), &names, &mut picked);
    changed.then(|| table[picked].0)
}

/// A row with a slider for a number `range` (from, to, in steps of) allows, which `shown`
/// says in words. Returns the value picked when it is another than `now`.
#[allow(clippy::too_many_arguments)]
fn slider(ui: &mut Ui, id: impl Hash, row: Rect, label: &str, caption: &str, range: (f32, f32, f32), now: f32, shown: &str) -> Option<f32> {
    let (min, max, step) = range;
    let (rest, number) = row.split_right(NUMBER);
    let (text, bar) = rest.split_right(SLIDER);
    words(ui, Rect { w: text.w - 16.0, ..text }, label, caption, THEME.ink);
    ui.label_in(number, shown, Align::Right, &THEME.secondary(THEME.body));
    // (a range with nowhere to go shows its one value, and nothing to drag)
    let (ranged, mut at) = (max > min, (now - min) / (max - min));
    if !ranged || !ui.slider(id, bar.inset_xy(0.0, (ROW - CONTROL) / 2.0), &mut at) {
        return None;
    }
    // shortcut: an arrow key, like a notch of the wheel, moves the slider by 5% of the range and
    // not by `step`: by several steps where they are finer, and not at all where one is a tenth
    // of the range or more (no option of today); give `Ui::slider` the step when keys must
    // reach every value.
    let reach = at * (max - min);
    let value = (min + if step > 0.0 { (reach / step).round() * step } else { reach }).clamp(min, max);
    (value != now).then_some(value)
}

pub(super) fn draw(views: &mut Views, ui: &mut Ui, host: &mut Host) {
    let body = ui.rect().inset(THEME.pad_panel);
    let (title, rest) = body.split_top(BAR);
    // (the chevron itself, not the round button around it, begins where the rows' text begins)
    if ui.icon_button("back", Rect { x: title.x - 13.0, w: BAR, ..title }, Icon::ChevronLeft) {
        host.go(View::Home);
    }
    let title = Rect { x: title.x + 22.0, w: title.w - 22.0, ..title };
    ui.label(title, "Settings", &THEME.primary(THEME.large));
    if host.save_failed {
        ui.label_in(title, UNSAVED, Align::Right, &TextStyle { color: THEME.coral, ..THEME.secondary(THEME.small) });
    }

    let tabs = Rect { y: rest.y + BAR_GAP, h: BAR, ..rest };
    let mut tab = PAGES.iter().position(|(_, page)| *page == views.page).unwrap_or(0);
    if ui.segmented("pages", tabs, &PAGES.map(|(name, _)| name), &mut tab) {
        // (what was open or waiting on the page before is not when that page next shows)
        *views = Views { page: PAGES[tab].1, ..Views::default() };
    }

    let top = tabs.bottom() + BAR_GAP;
    let area = Rect { x: body.x - BLEED, y: top, w: body.w + BLEED + EDGE, h: (body.bottom() - top).max(0.0) };
    match views.page {
        Page::General => general(ui, host, area),
        Page::Modules => modules(ui, host, area, &mut views.options),
        Page::Shortcuts => shortcuts::draw(ui, host, area, &mut views.capture),
        Page::About => about(ui, host, area),
    }
}

// ---- General ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Setting {
    Idle,
    Size,
    Opacity,
    Edge,
    Align,
    Taskbar,
    Fullscreen,
    Capture,
    Hover,
    ReduceMotion,
    Autostart,
}

pub(super) fn general_lines() -> Vec<Line<Setting>> {
    use Line::{Row, Title};
    use Setting::*;
    // (Reduce motion is under Behavior for the fold: with it under Appearance, the panel's
    // bottom edge falls between two groups, and nothing says that more follows)
    let appearance = [Title("Appearance"), Row(Idle), Row(Size), Row(Opacity)];
    let placement = [Title("Placement"), Row(Edge), Row(Align), Row(Taskbar)];
    let behavior = [Title("Behavior"), Row(Fullscreen), Row(Capture), Row(Hover), Row(ReduceMotion), Row(Autostart)];
    appearance.into_iter().chain(placement).chain(behavior).collect()
}

const IDLE: [(IdleStyle, &str, &str); 3] = [
    (IdleStyle::Clock, "Clock", "Shows the time."),
    (IdleStyle::Pill, "Pill", "Shows an empty pill."),
    (IdleStyle::Hidden, "Hidden", "Shows nothing. The tray icon still opens it."),
];
/// What Clock says instead while the module that shows the time is off.
const NO_CLOCK: &str = "The Clock module is off, so the pill is empty.";
pub(super) const SIZES: [(f32, &str, &str); 5] = [(0.85, "85%", ""), (1.0, "100%", ""), (1.15, "115%", ""), (1.3, "130%", ""), (1.5, "150%", "")];
const EDGES: [(VEdge, &str, &str); 2] = [(VEdge::Top, "Top", ""), (VEdge::Bottom, "Bottom", "")];
const ALIGNS: [(HAlign, &str, &str); 3] = [(HAlign::Left, "Left", ""), (HAlign::Center, "Center", ""), (HAlign::Right, "Right", "")];
const TASKBAR: [(TaskbarMode, &str, &str); 3] = [
    (TaskbarMode::Auto, "Auto", "Sits on the taskbar when its middle is free."),
    (TaskbarMode::Over, "Always", "Sits on the taskbar, even over its icons."),
    (TaskbarMode::Avoid, "Never", "Keeps clear of the taskbar."),
];
const OPACITY: &str = "Lower shows more of what is behind it.";
const REDUCE_MOTION: &str = "Quick fades instead of movement.";
/// The name of the switch that keeps the island out of what is recorded or streamed. Whoever
/// uses the PC through a stream no longer sees the island with it, nor these Settings, so
/// the tray icon's menu, which a stream does show, has the same switch under this name.
pub const EXCLUDE_FROM_CAPTURE: &str = "Keep out of recordings and streams";
const CAPTURE: &str = "Also hides it from you in a stream. Turn it off in the tray icon's menu.";
const HOVER: &str = "Opens when the pointer rests on it.";

fn general(ui: &mut Ui, host: &mut Host, area: Rect) {
    page(ui, "general", area, &general_lines(), 1.0, |ui, setting, row| {
        let config = host.config;
        match setting {
            Setting::Idle => {
                let mut table = IDLE;
                if !host.modules().any(|module| module.enabled && module.meta.id == "clock") {
                    table[0].2 = NO_CLOCK;
                }
                if let Some(idle) = choice(ui, "idle", row, "When idle", &table, config.appearance.idle) {
                    host.edit(move |config| config.appearance.idle = idle);
                }
            }
            Setting::Size => {
                // (a size set by hand in the file shows as the nearest of these)
                let off = |size: &&(f32, &str, &str)| (size.0 - config.appearance.scale).abs();
                let nearest = SIZES.iter().min_by(|a, b| off(a).total_cmp(&off(b))).map_or(1.0, |size| size.0);
                if let Some(scale) = choice(ui, "size", row, "Size", &SIZES, nearest) {
                    host.edit(move |config| config.appearance.scale = scale);
                }
            }
            Setting::Opacity => {
                // (in whole percent: a slider's steps in hundredths would not add up)
                let now = (config.appearance.opacity * 100.0).round();
                if let Some(percent) = slider(ui, "opacity", row, "Opacity", OPACITY, (40.0, 100.0, 5.0), now, &format!("{now}%")) {
                    host.edit(move |config| config.appearance.opacity = percent / 100.0);
                }
            }
            Setting::ReduceMotion => {
                if let Some(on) = switch(ui, "motion", row, "Reduce motion", REDUCE_MOTION, config.appearance.reduce_motion) {
                    host.edit(move |config| config.appearance.reduce_motion = on);
                }
            }
            Setting::Edge => {
                if let Some(edge) = choice(ui, "edge", row, "Screen edge", &EDGES, config.placement.edge) {
                    // (picking a place is going there: what a drag or the file added to it is over)
                    host.edit(move |config| (config.placement.edge, config.placement.offset_y) = (edge, 0.0));
                }
            }
            Setting::Align => {
                if let Some(align) = choice(ui, "align", row, "Alignment", &ALIGNS, config.placement.align) {
                    host.edit(move |config| (config.placement.align, config.placement.offset_x) = (align, 0.0));
                }
            }
            Setting::Taskbar => {
                if let Some(taskbar) = choice(ui, "taskbar", row, "On the taskbar", &TASKBAR, config.placement.taskbar) {
                    host.edit(move |config| config.placement.taskbar = taskbar);
                }
            }
            Setting::Fullscreen => {
                if let Some(on) = switch(ui, "fullscreen", row, "Hide during fullscreen apps", "", config.behavior.hide_in_fullscreen) {
                    host.edit(move |config| config.behavior.hide_in_fullscreen = on);
                }
            }
            Setting::Capture => {
                if let Some(on) = switch(ui, "capture", row, EXCLUDE_FROM_CAPTURE, CAPTURE, config.behavior.exclude_from_capture) {
                    host.edit(move |config| config.behavior.exclude_from_capture = on);
                }
            }
            Setting::Hover => {
                if let Some(on) = switch(ui, "hover", row, "Open on hover", HOVER, config.behavior.expand_on_hover) {
                    host.edit(move |config| config.behavior.expand_on_hover = on);
                }
            }
            Setting::Autostart => {
                // The switch shows what Windows has, not what was asked for: a click only
                // asks, and the platform's answer is what moves it.
                if let Some(on) = switch(ui, "autostart", row, "Start with Windows", "", host.autostart.unwrap_or(false)) {
                    ui.send(Command::SetAutostart(on));
                }
            }
        }
    });
}

// ---- Modules ----

/// A row of the Modules page.
enum Entry {
    Module(ModuleInfo),
    /// An option of a module whose options are open, with its control in the row.
    Option(&'static str, &'static OptionSpec),
    /// The name of a choice that is too long for a row: its choices follow, one a row.
    Label(&'static OptionSpec),
    Pick(&'static str, &'static OptionSpec, usize),
}

/// How wide one segment of a choice between these is: room for the longest name.
pub(super) fn segment(gfx: &mut Gfx, choices: &[(&str, &str)]) -> f32 {
    let widest = choices.iter().map(|(_, name)| gfx.measure(name, &THEME.primary(THEME.small)).w).fold(0.0, f32::max);
    (widest + 24.0).ceil().max(SEGMENT)
}

/// Which of a choice's values is in force: the saved one if it is one of them, else the
/// default, as `Cx::choice` reads it.
fn chosen(saved: Option<&Value>, choices: &[(&str, &str)], default: &str) -> usize {
    let at = |wanted: &str| choices.iter().position(|(value, _)| *value == wanted);
    saved.and_then(Value::as_str).and_then(at).or_else(|| at(default)).unwrap_or(0)
}

/// What the row of a module that panicked says.
const STOPPED: &str = "Stopped after an error. It starts again when Isle is restarted.";

/// The Modules page. `open` is the modules whose options show under their rows, by their
/// places in the registry. A click on a row changes it, and the list is laid out anew in the
/// next frame: nothing else about the page changes, so it stays where it is scrolled to.
/// Any number can be open, so that nothing above a clicked row closes and moves the row.
fn modules(ui: &mut Ui, host: &mut Host, area: Rect, open: &mut BTreeSet<usize>) {
    let listed: Vec<ModuleInfo> = host.modules().filter(|module| !module.meta.hidden).collect();
    let room = area.w - BLEED - EDGE - INDENT;
    // (what this frame's rows are laid out for, whatever a click in it makes of `open`)
    let shown = open.clone();
    let mut lines = Vec::new();
    for module in listed {
        lines.push(Line::Row(Entry::Module(module)));
        if !shown.contains(&module.index) {
            continue;
        }
        for spec in module.meta.options {
            let gfx = ui.canvas().gfx();
            match &spec.kind {
                // Names that do not fit side by side beside the option's own name go one to a row.
                OptionKind::Choice { choices, .. }
                    if segment(gfx, choices) * choices.len() as f32 + 16.0 + gfx.measure(spec.label, &THEME.primary(THEME.body)).w > room =>
                {
                    lines.push(Line::Row(Entry::Label(spec)));
                    lines.extend((0..choices.len()).map(|i| Line::Row(Entry::Pick(module.meta.id, spec, i))));
                }
                _ => lines.push(Line::Row(Entry::Option(module.meta.id, spec))),
            }
        }
    }
    // shortcut: a view cannot move a scroll area (`Ui::scroll` keeps the position to itself),
    // so the list only ever stays where it is, and options that open at the page's end are
    // below it until the user scrolls. Bring them into sight once the kit can.
    page(ui, "modules", area, &lines, 1.0, |ui, entry, row| {
        let inner = Rect { x: row.x + INDENT, w: row.w - INDENT, ..row };
        let config = host.config;
        let saved = |id: &str, key: &str| config.modules.get(id).and_then(|module| module.options.get(key));
        match entry {
            Entry::Module(module) => {
                let ink = if module.enabled { THEME.ink } else { THEME.mute };
                let (rest, control) = row.split_right(SWITCH);
                if !module.meta.options.is_empty() {
                    // the row, up to its switch, opens the module's options under it and closes them again
                    let is_open = shown.contains(&module.index);
                    let target = Rect { x: rest.x - BLEED, w: rest.w + BLEED - 4.0, ..rest };
                    if lit(ui, ("options", module.index), target).clicked {
                        if is_open {
                            open.remove(&module.index);
                        } else {
                            open.insert(module.index);
                        }
                    }
                    let chevron = Rect::from_center(vec2(target.right() - 16.0, row.center().y), size(16.0, 16.0));
                    ui.icon(chevron, if is_open { Icon::ChevronDown } else { Icon::ChevronRight }, THEME.mute);
                }
                ui.icon(Rect::from_center(vec2(row.x + 9.0, row.center().y), size(18.0, 18.0)), module.meta.icon, ink);
                words(ui, Rect { x: inner.x, w: rest.w - INDENT - 40.0, ..rest }, module.meta.name, if module.broken { STOPPED } else { module.meta.about }, ink);
                // (of a module that stopped after an error: what the settings say, and the next start does)
                let wanted = config.modules.get(module.meta.id).and_then(|saved| saved.enabled).unwrap_or(module.meta.default_enabled);
                let mut on = if module.broken { wanted } else { module.enabled };
                if ui.toggle(("on", module.index), control, &mut on) {
                    host.set_enabled(module.meta.id, on);
                }
            }
            Entry::Option(id, spec) => {
                if let Some(value) = option(ui, inner, spec, saved(id, spec.key)) {
                    let (id, key) = (*id, spec.key);
                    host.edit(move |config| drop(config.modules.entry(id.into()).or_default().options.insert(key.into(), value)));
                }
            }
            Entry::Label(spec) => words(ui, inner, spec.label, "", THEME.ink),
            Entry::Pick(id, spec, i) => {
                let OptionKind::Choice { choices, default } = &spec.kind else { return };
                let Some((value, name)) = choices.get(*i).copied() else { return };
                let (id, key) = (*id, spec.key);
                if lit(ui, (key, *i), Rect { x: inner.x - BLEED, w: inner.w + 2.0 * BLEED, ..inner }).clicked {
                    host.edit(move |config| drop(config.modules.entry(id.into()).or_default().options.insert(key.into(), value.into())));
                }
                // the one in force in ink with a check mark, the others quieter, as in a row's own control
                let (text, mark) = inner.split_right(16.0);
                let name_box = Rect { x: text.x + 16.0, w: text.w - 32.0, ..text };
                if chosen(saved(id, key), choices, default) == *i {
                    ui.label(name_box, name, &THEME.primary(THEME.body));
                    ui.icon(mark.inset_xy(0.0, (ROW - 16.0) / 2.0), Icon::Check, THEME.ink);
                } else {
                    ui.label(name_box, name, &THEME.secondary(THEME.body));
                }
            }
        }
    });
}

/// One option of a module as a row: its name and the control for its kind. Returns the
/// value to save when the user changed it.
fn option(ui: &mut Ui, row: Rect, spec: &OptionSpec, saved: Option<&Value>) -> Option<Value> {
    match &spec.kind {
        OptionKind::Toggle { default } => {
            let on = saved.and_then(Value::as_bool).unwrap_or(*default);
            switch(ui, spec.key, row, spec.label, "", on).map(Value::from)
        }
        OptionKind::Choice { choices, default } => {
            let at = chosen(saved, choices, default);
            let width = segment(ui.canvas().gfx(), choices) * choices.len() as f32;
            let (text, control) = row.split_right(width);
            words(ui, Rect { w: text.w - 16.0, ..text }, spec.label, "", THEME.ink);
            let names: Vec<&str> = choices.iter().map(|(_, name)| *name).collect();
            let mut picked = at;
            let changed = ui.segmented(spec.key, control.inset_xy(0.0, (ROW - CONTROL) / 2.0), &names, &mut picked);
            changed.then(|| choices[picked].0.into())
        }
        OptionKind::Slider { min, max, step, default } => {
            let (min, max, step) = (*min, *max, *step);
            let saved = saved.and_then(Value::as_f64).map_or(*default, |value| value as f32);
            let now = if max > min && !saved.is_nan() { saved.clamp(min, max) } else { min };
            // (as many decimals as the step has; all of them for a slider without steps)
            let decimals = [1.0, 10.0].iter().take_while(|unit| step <= 0.0 || (step * **unit).fract() != 0.0).count();
            let picked = slider(ui, spec.key, row, spec.label, "", (min, max, step), now, &format!("{now:.decimals$}"));
            // (rounded as a decimal on its way into the file: 2.5, not 2.4999998)
            picked.map(|value| json!((value as f64 * 1e4).round() / 1e4))
        }
    }
}

// ---- About ----

enum Fact {
    Version,
    File,
    Log,
}

fn about(ui: &mut Ui, host: &mut Host, area: Rect) {
    let lines = [Line::Row(Fact::Version), Line::Row(Fact::File), Line::Row(Fact::Log)];
    page(ui, "about", area, &lines, 1.0, |ui, fact, row| match fact {
        Fact::Version => {
            words(ui, row, "Version", "", THEME.ink);
            ui.label_in(row, env!("CARGO_PKG_VERSION"), Align::Right, &THEME.secondary(THEME.body));
        }
        Fact::File => {
            let path = host.env.config_path.as_ref().map(|path| path.display().to_string());
            words(ui, row, "Settings file", path.as_deref().unwrap_or("None: this run keeps its settings in memory."), THEME.ink);
        }
        Fact::Log => {
            // (the platform keeps its log in the data folder)
            let Some(folder) = host.env.data_dir.as_ref().map(|folder| folder.display().to_string()) else {
                return words(ui, row, "Log", "This run writes no log.", THEME.ink);
            };
            let width = (ui.measure("Open log folder", &THEME.primary(THEME.body)).w + 28.0).ceil();
            let (text, button) = row.split_right(width);
            words(ui, Rect { w: text.w - 16.0, ..text }, "Log", &folder, THEME.ink);
            if ui.button("log", button.inset_xy(0.0, (ROW - 32.0) / 2.0), "Open log folder") {
                ui.send(Command::OpenPath(folder));
            }
        }
    });
}

// ---- where things are, for the scenarios and tests ----

/// The right edge of every row's control, from the panel's left edge.
pub(super) const RIGHT: f32 = SIZE.w - THEME.pad_panel;

/// The middle of the tab of page `n`, from the panel's corner.
pub(super) fn tab(n: usize) -> (f32, f32) {
    (THEME.pad_panel + (SIZE.w - 2.0 * THEME.pad_panel) / 4.0 * (n as f32 + 0.5), THEME.pad_panel + BAR + BAR_GAP + BAR / 2.0)
}

/// How far below the panel's top the middle of the first row that `is` lies, on a page that has not scrolled.
pub(super) fn row_y<T>(lines: &[Line<T>], is: impl Fn(&T) -> bool) -> f32 {
    let found = lines.iter().zip(tops(lines).0).find(|(line, _)| matches!(line, Line::Row(row) if is(row)));
    TOP + found.map_or(0.0, |(_, top)| top) + ROW / 2.0
}

/// The middle of choice `i` of `n` in a row's control, from the panel's left edge.
pub(super) fn choice_x(n: usize, i: usize) -> f32 {
    RIGHT - SEGMENT * (n - i) as f32 + SEGMENT / 2.0
}

/// Where the slider of Opacity stands at `percent`, from the panel's left edge.
pub(super) fn opacity_x(percent: f32) -> f32 {
    // (the kit's track keeps 8 clear at each end)
    RIGHT - NUMBER - SLIDER + 8.0 + (SLIDER - 16.0) * (percent - 40.0) / 60.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_stack_into_rows_of_one_height_with_room_above_a_group() {
        let lines = [Line::Title("One"), Line::Row(()), Line::Row(()), Line::Title("Two"), Line::Row(())];
        assert_eq!(tops(&lines), (vec![0.0, 28.0, 80.0, 144.0, 172.0], 224.0));
        assert_eq!(tops::<()>(&[]), (vec![], 0.0));
        assert_eq!(TOP, 108.0);
        assert_eq!(row_y(&lines, |_| true), 108.0 + 28.0 + 26.0);
        assert_eq!(tops(&general_lines()).1, 3.0 * 28.0 + 2.0 * 12.0 + 11.0 * 52.0);
    }

    /// A page that ended exactly between two rows would look complete, with more below it.
    #[test]
    fn the_fold_cuts_a_row_where_a_page_goes_on() {
        let room = SIZE.h - THEME.pad_panel - TOP;
        let modules: Vec<Line<()>> = (0..20).map(|_| Line::Row(())).collect();
        for tops in [tops(&general_lines()).0, tops(&modules).0] {
            let shown = tops.iter().map(|top| room - top).filter(|shown| *shown > 0.0).last().unwrap();
            assert!(shown > 20.0 && shown < ROW - 16.0, "{shown} px of the last row show");
        }
        // Shortcuts, as most modules have it: the island's two actions, then groups of one
        let groups = (0..9).flat_map(|_| [Line::Title("Group"), Line::Row(())]);
        let shortcuts: Vec<Line<()>> = [Line::Title("Island"), Line::Row(()), Line::Row(())].into_iter().chain(groups).collect();
        let last = shortcuts.iter().zip(tops(&shortcuts).0).filter(|(_, top)| *top < room).last();
        assert!(matches!(last, Some((Line::Title(_), top)) if room - top >= TITLE), "a title with nothing under it says that more follows");
    }

    #[test]
    fn an_option_is_read_as_the_module_reads_it() {
        let format = [("12h", "12-hour"), ("24h", "24-hour")];
        assert_eq!(chosen(None, &format, "24h"), 1, "the default");
        assert_eq!(chosen(Some(&json!("12h")), &format, "24h"), 0);
        assert_eq!(chosen(Some(&json!("noon")), &format, "24h"), 1, "a value that is no choice");
        assert_eq!(chosen(Some(&json!(24)), &format, "24h"), 1);
        assert_eq!(chosen(None, &format, "gone"), 0);
        assert_eq!(chosen(None, &[], "gone"), 0);
    }

    #[test]
    fn every_line_of_explanation_fits_its_row() {
        let mut gfx = Gfx::new();
        let mut fits = |caption: &str, control: f32, gap: f32| {
            let room = SIZE.w - 2.0 * THEME.pad_panel - control - gap;
            let width = gfx.measure(caption, &THEME.secondary(THEME.small)).w;
            assert!(width <= room, "{caption:?} is {width} wide in a column of {room}");
        };
        for (_, _, caption) in IDLE {
            fits(caption, 3.0 * SEGMENT, 16.0);
        }
        for (_, _, caption) in TASKBAR {
            fits(caption, 3.0 * SEGMENT, 16.0);
        }
        fits(NO_CLOCK, 3.0 * SEGMENT, 16.0);
        for caption in [REDUCE_MOTION, CAPTURE, HOVER] {
            fits(caption, SWITCH, 12.0);
        }
        fits(OPACITY, NUMBER + SLIDER, 16.0);
        fits(STOPPED, INDENT + SWITCH, 40.0);
        // beside the title, which begins after the chevron
        fits(UNSAVED, 22.0 + 100.0, 0.0);
        // (at the right of a waiting row: "Press keys" on its cap; of the others: the caps)
        for caption in shortcuts::CAPTIONS {
            fits(caption, 90.0, 12.0);
        }
        let names = IDLE.iter().map(|choice| choice.1).chain(SIZES.iter().map(|choice| choice.1)).chain(EDGES.iter().map(|choice| choice.1));
        let widest = gfx.measure("100%", &THEME.secondary(THEME.body)).w;
        // In the font of Windows, the one people see, the number keeps 6 clear of the slider. A
        // stand-in is wider (Inter 4.1: 39.5 of the 44) and only has to stay out of the slider.
        let clear = if gfx.family().starts_with("Segoe") { 6.0 } else { 0.0 };
        assert!(widest <= NUMBER - clear, "\"100%\" is {widest} wide in {:?}: more than {NUMBER} less {clear}", gfx.family());
        for name in names.chain(ALIGNS.iter().map(|choice| choice.1)).chain(TASKBAR.iter().map(|choice| choice.1)) {
            // (a segment keeps 6 clear at each end of its name)
            let width = gfx.measure(name, &THEME.primary(THEME.small)).w;
            assert!(width <= SEGMENT - 12.0, "{name:?} is {width} wide in a segment of {SEGMENT}");
        }
    }
}

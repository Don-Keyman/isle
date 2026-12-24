//! Brightness: a slider for every monitor that can be dimmed, on a Home tile. A level
//! that changes shows in the pill, by the volume's rule: not the state at start, not the
//! answers to the tile's own sliders, nothing that happened while the tile was on screen.

use super::volume::{clean, draw_level_pill, level_pill_size, named, percent, slider, Held, ANSWER, SHOWN};
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::{BrightnessState, Capability, Command, MonitorBrightness, SysEvent};
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "brightness",
    name: "Brightness",
    about: "Sliders for the brightness of your monitors.",
    icon: Icon::Sun,
    default_enabled: false,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Brightness::default())
}

// shortcut: the tile has room for six sliders, so a seventh monitor gets none; give the
// module a view of its own if anyone has that many monitors that can be dimmed.
const MOST: usize = 6;
/// Space between two monitors on the tile: enough to keep the thumb of one slider at
/// its end apart from the thumb of the next at its start.
const BETWEEN: f32 = 20.0;

#[derive(Default)]
struct Brightness {
    /// The monitors that can be dimmed. Most monitors refuse: this is often empty.
    monitors: Vec<MonitorBrightness>,
    /// The monitor whose level the pill shows (its id), and when that level last changed.
    changed: Option<(String, f64)>,
    /// Until this time, what the provider reports is the answer to the island's own sliders.
    own_until: f64,
    /// The slider that is held, by its monitor's id.
    held: Held<String>,
    /// Counts the changes of which monitors there are, or of their order. It is part of
    /// the sliders' ids: such a change moves the tracks under a pointer that is held, so it
    /// ends the press, or the hand would set a monitor or a level it did not choose.
    lineup: u64,
}

impl Brightness {
    /// The monitor the pill is about, while it is still there.
    fn shown(&self) -> Option<&MonitorBrightness> {
        let (id, _) = self.changed.as_ref()?;
        self.monitors.iter().find(|monitor| monitor.id == *id)
    }
}

impl Module for Brightness {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    /// Always, not only while Home is open: the provider asks the monitors once when it
    /// starts and then keeps quiet (some monitors flicker when they are asked), and the
    /// tile must be there the moment Home opens.
    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Brightness]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        let SysEvent::Brightness(BrightnessState { monitors }) = event else { return };
        let news = cx.now >= self.own_until;
        let mut monitors = monitors.clone();
        for monitor in &mut monitors {
            monitor.level = clean(monitor.level);
            // News is a monitor that was there already, at another level, when that is not
            // the answer to the island's own sliders. One that appears (at start, or when
            // the displays change) just has a level.
            let before = self.monitors.iter().find(|known| known.id == monitor.id);
            if news && before.is_some_and(|known| known.level != monitor.level) {
                self.changed = Some((monitor.id.clone(), cx.now));
            }
        }
        if !monitors.iter().map(|m| &m.id).eq(self.monitors.iter().map(|m| &m.id)) {
            self.lineup += 1;
        }
        self.monitors = monitors;
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let (Some((_, at)), Some(_)) = (&self.changed, self.shown()) {
            out.push(Activity::transient("level", 115, *at, *at + SHOWN));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Compact => level_pill_size(gfx),
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        if let (Presentation::Compact, Some(monitor)) = (presentation, self.shown()) {
            draw_level_pill(ui, Icon::Sun, THEME.ink, monitor.level, false);
        }
    }

    /// No tile without a monitor that can be dimmed; with several, the wide one.
    fn tile(&self) -> Option<TileSpan> {
        match self.monitors.len() {
            0 => None,
            1 => Some(TileSpan::One),
            _ => Some(TileSpan::Two),
        }
    }

    /// A column per monitor: its name and level over its slider. A single monitor needs
    /// no name. (Nothing to open: the tile is all there is.)
    fn draw_tile(&mut self, ui: &mut Ui) {
        // (the tile says it all: nothing is left for the pill to announce when Home closes)
        self.changed = None;
        self.held.frame(ui);
        let rect = ui.rect();
        ui.canvas().fill_rrect(rect, THEME.radius, THEME.tile);
        let inner = rect.inset(12.0);
        let count = self.monitors.len().min(MOST);
        let width = ((inner.w - BETWEEN * count.saturating_sub(1) as f32) / count.max(1) as f32).floor().max(0.0);
        let number = ui.measure("100%", &THEME.secondary(THEME.body)).w.ceil();
        for (i, monitor) in self.monitors.iter_mut().take(MOST).enumerate() {
            let column = Rect { x: inner.x + (width + BETWEEN) * i as f32, w: width, ..inner };
            let (top, bottom) = column.split_top(TILE_HEAD);
            // (narrow columns, for three monitors and more, drop the name and then the icon)
            let top = if width >= 70.0 {
                let (icon, rest) = top.split_left(18.0);
                ui.icon(icon, Icon::Sun, THEME.ink);
                rest.split_left(8.0).1
            } else {
                top
            };
            let (name, level) = top.split_right(number);
            let name = name.split_right(6.0).0;
            if name.w >= 64.0 {
                let title = if count == 1 { "Brightness" } else { named(&monitor.name, "Monitor") };
                ui.label(name, title, &THEME.primary(THEME.body));
            }
            let mut set = monitor.level;
            let id = ("level", self.lineup, &monitor.id);
            if slider(ui, id, Rect::from_center(bottom.center(), size(bottom.w, 20.0)), &mut set, false) {
                monitor.level = set;
                if self.held.news(monitor.id.clone(), set) {
                    ui.send(Command::SetBrightness { monitor: monitor.id.clone(), level: set });
                    self.own_until = ui.now() + ANSWER;
                }
            }
            ui.label_in(level, &format!("{}%", percent(monitor.level)), Align::Right, &THEME.secondary(THEME.body));
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("tile", tile)]
    }
}

// ---- scenario: made-up monitors ----

fn report(sim: &mut Sim, monitors: &[(&str, &str, f32)]) {
    let monitor = |&(id, name, level): &(&str, &str, f32)| MonitorBrightness { id: id.into(), name: name.into(), level };
    sim.send(SysEvent::Brightness(BrightnessState { monitors: monitors.iter().map(monitor).collect() }));
}

fn tile(sim: &mut Sim) {
    sim.columns = 4;
    let home = |sim: &mut Sim| {
        sim.ipc("shell", "home", serde_json::Value::Null);
        sim.run(0.8);
    };
    // the Sound tile for company, as on the real Home
    sim.send(SysEvent::Volume(crate::sys::VolumeState { device_id: "spk".into(), level: 0.62, ..Default::default() }));
    sim.enable("brightness");
    report(sim, &[]);
    home(sim);
    sim.snap("switched on, no monitor answers: no tile");
    report(sim, &[("a", "Aster 27Q", 0.6)]);
    home(sim);
    sim.snap("one monitor that can be dimmed");
    // the track runs the width of the tile's content, 12 below its middle
    let middle = sim.tile_center("brightness").expect("the tile");
    let at = |fraction: f32| middle.x - 80.0 + 160.0 * fraction;
    sim.press(at(0.6), middle.y + 12.0);
    sim.move_to(at(0.25), middle.y + 12.0);
    sim.run(0.3);
    sim.snap("dragging: 25%");
    sim.release(at(0.25), middle.y + 12.0);
    report(sim, &[("a", "Aster 27Q", 0.25)]);
    sim.ipc("shell", "close", serde_json::Value::Null);
    sim.run(0.5);
    sim.snap("Home closes: the island's own change shows nothing");
    sim.run(0.5);
    report(sim, &[("a", "Aster 27Q", 0.4)]);
    sim.run(0.5);
    sim.snap("changed from elsewhere: the level, for 2 s");
    sim.run(2.0);
    report(sim, &[("a", "Aster 27Q", 0.4), ("b", "Studio Display 5K", 0.8)]);
    home(sim);
    sim.snap("two monitors: a column each, on a row of its own");
    // (the second column: 168 wide, 20 from the first)
    let middle = sim.tile_center("brightness").expect("the wide tile");
    let second = |fraction: f32| middle.x + 10.0 + 168.0 * fraction;
    sim.press(second(0.8), middle.y + 12.0);
    sim.move_to(second(0.4), middle.y + 12.0);
    sim.run(0.3);
    sim.snap("dragging the second");
    sim.release(second(0.4), middle.y + 12.0);
    let hostile = crate::sim::scenarios::HOSTILE;
    report(sim, &[("a", hostile[1].1, 1.0), ("b", hostile[4].1, 0.0)]);
    sim.move_to(middle.x, middle.y + 46.0); // (off the sliders, still on Home: the gap under the tile)
    sim.run(0.5);
    sim.snap("a long name and right to left, 100% beside 0%");
    report(sim, &[("a", "", 0.6), ("b", hostile[2].1, f32::NAN)]);
    sim.run(0.5);
    sim.snap("no name, and a level that is not a number");
    report(sim, &[("a", "Aster 27Q", 1.0), ("b", "Studio Display 5K", 0.0), ("c", "Projector", 0.5)]);
    sim.run(0.5);
    sim.snap("three: no room for names");
    let six: Vec<_> = ["a", "b", "c", "d", "e", "f"].iter().map(|id| (*id, "Monitor", 0.5)).collect();
    report(sim, &six);
    sim.run(0.5);
    sim.snap("six: as many as the tile shows");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use serde_json::Value;

    /// The island with this module alone, switched on (it is off unless the user wants it).
    fn sim() -> Sim {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.enable("brightness");
        sim
    }

    /// A report of these monitors: `(id, level)`.
    fn monitors(list: &[(&str, f32)]) -> SysEvent {
        let monitor = |&(id, level): &(&str, f32)| MonitorBrightness { id: id.into(), name: format!("Monitor {id}"), level };
        SysEvent::Brightness(BrightnessState { monitors: list.iter().map(monitor).collect() })
    }

    /// Who has the pill: `brightness level`, or `-` when nobody has.
    fn owner(sim: &mut Sim) -> String {
        let state = sim.state();
        match (state["owner"]["module"].as_str(), state["owner"]["key"].as_str()) {
            (Some(module), Some(key)) => format!("{module} {key}"),
            _ => "-".into(),
        }
    }

    #[test]
    fn it_is_off_until_switched_on_and_then_watches_the_monitors() {
        let mut off = Sim::new().with_modules(&[new]);
        assert_eq!(off.app().needs(), [Capability::Presence]);
        let mut on = sim();
        assert_eq!(on.app().needs(), [Capability::Presence, Capability::Brightness]);
    }

    #[test]
    fn there_is_a_tile_only_while_some_monitor_can_be_dimmed() {
        let mut module = new();
        let report = |module: &mut Box<dyn Module>, list: &[(&str, f32)]| {
            with_cx(&META, &Config::default(), 1.0, crate::sim::START, |cx| module.event(&monitors(list), cx));
            module.tile()
        };
        assert_eq!(module.tile(), None, "nothing is known yet");
        assert_eq!(report(&mut module, &[]), None, "most monitors refuse: then there is nothing to show");
        assert_eq!(report(&mut module, &[("a", 0.6)]), Some(TileSpan::One));
        assert_eq!(report(&mut module, &[("a", 0.6), ("b", 0.4)]), Some(TileSpan::Two), "room for a slider each");
        assert_eq!(report(&mut module, &[]), None, "and it goes when they do");
    }

    #[test]
    fn the_first_report_of_a_monitor_shows_nothing_and_a_change_shows_its_level() {
        let mut sim = sim();
        sim.send(monitors(&[("a", 0.6)]));
        assert_eq!(owner(&mut sim), "-", "the state at start is not news");
        sim.send(monitors(&[("a", 0.6), ("b", 0.3)]));
        sim.send(monitors(&[("b", 0.3)]));
        sim.send(monitors(&[("a", 0.2), ("b", 0.3)]));
        assert_eq!(owner(&mut sim), "-", "nor is a monitor that appears, goes or comes back");
        sim.send(monitors(&[("a", 0.2), ("b", 0.35)]));
        assert_eq!(owner(&mut sim), "brightness level");
        assert_eq!(sim.state()["presentation"], "compact");
        sim.run(1.9);
        assert_eq!(owner(&mut sim), "brightness level");
        assert!(!sim.update().animating, "nothing moves while the level rests");
        sim.run(0.2);
        assert_eq!(owner(&mut sim), "-", "handed back 2 s after the change");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none());
    }

    /// Opens Home and presses the tile's first slider at 40 of its track. Says where the track
    /// begins: 12 into the tile and 52 below its top, wherever the tile's one or two columns end.
    fn press_slider(sim: &mut Sim, span: TileSpan) -> (f32, f32) {
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        let middle = sim.tile_center("brightness").expect("the tile");
        let (x, y) = (middle.x - span.size().w / 2.0 + 12.0, middle.y - 40.0 + 52.0);
        sim.press(x + 160.0 * 0.25, y);
        (x, y)
    }

    #[test]
    fn the_tiles_slider_sets_its_monitor_once_per_value_and_is_not_announced() {
        let mut sim = sim();
        sim.send(monitors(&[("a", 0.6)]));
        press_slider(&mut sim, TileSpan::One); // (a quarter of the track)
        sim.run(0.1);
        let sent = sim.commands();
        assert!(matches!(&sent[..], [Command::SetBrightness { monitor, level }] if monitor == "a" && (level - 0.25).abs() < 0.01), "{sent:?}");
        // the monitor answers with the step it took; the hand has not moved
        sim.send(monitors(&[("a", 0.26)]));
        sim.run(0.3);
        assert_eq!(sim.commands(), [], "an answer is no reason to set it again");
        sim.ipc("shell", "close", Value::Null);
        assert_eq!(owner(&mut sim), "-", "nothing to announce when Home closes");
        sim.run(1.0);
        assert_eq!(owner(&mut sim), "-");
        // a change from somewhere else, later, is news again
        sim.send(monitors(&[("a", 0.5)]));
        assert_eq!(owner(&mut sim), "brightness level");
    }

    /// The hand holds the slider of `a` while the monitors change as reported: from then on
    /// nothing goes out, whether it rests, moves or lets go. The next press counts again.
    fn hold_while_the_monitors_change(before: &[(&str, f32)], reports: &[&[(&str, f32)]]) {
        let what = format!("{before:?}, then {reports:?}");
        let mut sim = sim();
        sim.send(monitors(before));
        // (the tile keeps its corner, and with it the first track its start, when it changes its width)
        let (x, y) = press_slider(&mut sim, if before.len() == 1 { TileSpan::One } else { TileSpan::Two });
        sim.run(0.1);
        let sent = sim.commands();
        assert!(matches!(&sent[..], [Command::SetBrightness { monitor, .. }] if monitor == "a"), "{what}: {sent:?}");
        for report in reports {
            sim.send(monitors(report));
            sim.run(0.1);
        }
        assert_eq!(sim.commands(), [], "{what}: at rest");
        for along in [60.0, 100.0, 250.0, 30.0] {
            sim.move_to(x + along, y);
            sim.run(0.05);
        }
        sim.release(x + 30.0, y);
        sim.run(0.1);
        assert_eq!(sim.commands(), [], "{what}: moved and let go");
        sim.click(x + 80.0, y);
        sim.run(0.1);
        let first = reports.last().unwrap()[0].0;
        let sent = sim.commands();
        assert!(matches!(&sent[..], [Command::SetBrightness { monitor, .. }] if monitor == first), "{what}: {sent:?}");
    }

    #[test]
    fn a_held_slider_lets_go_when_the_monitors_change_under_it() {
        let both: &[(&str, f32)] = &[("a", 0.6), ("b", 0.8)];
        hold_while_the_monitors_change(both, &[&[("b", 0.8)]]); // the held one goes: another takes its place
        hold_while_the_monitors_change(both, &[&[("a", 0.6)]]); // the other goes: the held track gets wider
        hold_while_the_monitors_change(both, &[&[("b", 0.8)], both]); // it goes and is back within the press
        hold_while_the_monitors_change(both, &[&[("b", 0.8), ("a", 0.6)]]); // they change places
        hold_while_the_monitors_change(&[("a", 0.6)], &[both]); // one more appears
    }

    #[test]
    fn an_answer_that_comes_after_home_has_closed_is_still_an_answer() {
        let mut sim = sim();
        sim.send(monitors(&[("a", 0.6)]));
        press_slider(&mut sim, TileSpan::One);
        sim.run(0.05);
        assert_eq!(sim.commands().len(), 1);
        sim.ipc("shell", "close", Value::Null); // closed with the slider still held
        assert_eq!(owner(&mut sim), "-");
        sim.send(monitors(&[("a", 0.26)]));
        assert_eq!(owner(&mut sim), "-");
        sim.run(2.0);
        assert_eq!(owner(&mut sim), "-");
    }

    #[test]
    fn what_was_on_screen_on_home_is_not_announced_afterwards() {
        let mut sim = sim();
        sim.send(monitors(&[("a", 0.6)]));
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        sim.send(monitors(&[("a", 0.4)])); // not the island's doing, but the tile shows it
        sim.run(0.1);
        sim.ipc("shell", "close", Value::Null);
        assert_eq!(owner(&mut sim), "-");
    }

    #[test]
    fn hostile_names_numbers_and_counts_are_drawn_without_complaint() {
        for (what, name) in crate::sim::scenarios::HOSTILE {
            let mut sim = sim();
            // (all with one id, as if that were not unique either)
            let report = |levels: &[f32]| {
                let monitor = |&level: &f32| MonitorBrightness { id: "a".into(), name: name.into(), level };
                SysEvent::Brightness(BrightnessState { monitors: levels.iter().map(monitor).collect() })
            };
            sim.send(report(&[0.5, f32::NAN]));
            sim.send(report(&[f32::INFINITY, -4.0]));
            sim.run(0.5);
            assert_eq!(owner(&mut sim), "brightness level", "{what}");
            // two monitors: their names are on the tile. Then more than it has room for.
            sim.ipc("shell", "home", Value::Null);
            sim.run(1.0);
            assert_eq!(sim.state()["view"], "home", "{what}");
            assert!(sim.frame().is_some(), "{what}");
            sim.send(report(&[0.5; 9]));
            sim.run(0.5);
            assert!(sim.frame().is_some(), "{what}");
        }
    }
}

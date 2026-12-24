//! Lock keys: says so in the pill when Caps Lock, Num Lock or Scroll Lock is switched.

use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::geom::{size, Size};
use crate::gfx::{look, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::{Capability, LockKey, LockKeys, SysEvent};
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "lockkeys",
    name: "Lock keys",
    about: "Changes of Caps Lock, Num Lock and Scroll Lock.",
    icon: Icon::ArrowBigUpDash,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Keys::default())
}

/// How long the pill shows a key.
const SHOWN: f64 = 1.5;
/// Space between the icon and the words.
const GAP: f32 = 8.0;

/// The activity key, the name and the icon of a lock key.
fn describe(key: LockKey) -> (&'static str, &'static str, Icon) {
    match key {
        LockKey::Caps => ("caps", "Caps Lock", Icon::ArrowBigUpDash),
        LockKey::Num => ("num", "Num Lock", Icon::Hash),
        LockKey::Scroll => ("scroll", "Scroll Lock", Icon::ArrowDownToLine),
    }
}

/// What the pill says: "Caps Lock on", "Num Lock off".
fn words(key: LockKey, on: bool) -> String {
    format!("{} {}", describe(key).1, if on { "on" } else { "off" })
}

#[derive(Default)]
struct Keys {
    /// The key that was switched last: which, whether it is on now, and when.
    pressed: Option<(LockKey, bool, f64)>,
}

impl Module for Keys {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::LockKeys]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        // (a report without a key is the state at start, or the provider starting again: not news)
        if let SysEvent::LockKeys(LockKeys { caps, num, scroll, changed: Some(key) }) = event {
            let on = match key {
                LockKey::Caps => caps,
                LockKey::Num => num,
                LockKey::Scroll => scroll,
            };
            self.pressed = Some((*key, *on, cx.now));
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((key, _, at)) = self.pressed {
            // One activity per key: on and off change in place, another key cross-fades.
            out.push(Activity::transient(describe(key).0, 110, at, at + SHOWN));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        let (Presentation::Compact, Some((key, ..))) = (presentation, self.pressed) else {
            return presentation.default_size();
        };
        // room for the longer of the two, so that the pill does not twitch between on and off
        let mut wide = |on: bool| gfx.measure(&words(key, on), &THEME.primary(THEME.body)).w;
        let text = wide(true).max(wide(false)).ceil();
        size(THEME.pad_pill + 16.0 + GAP + text + THEME.pad_pill, look::PILL_HEIGHT)
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        let (Presentation::Compact, Some((key, on, _))) = (presentation, self.pressed) else { return };
        let (at, row) = ui.rect().inset_xy(THEME.pad_pill, 0.0).split_left(16.0);
        ui.icon(at, describe(key).2, if on { THEME.ink } else { THEME.mute });
        ui.label(row.split_left(GAP).1, &words(key, on), &THEME.primary(THEME.body));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("keys", |sim| {
            let press = |sim: &mut Sim, key: LockKey, on: bool| {
                let state = LockKeys { caps: on, num: on, scroll: on, changed: Some(key) };
                sim.send(SysEvent::LockKeys(state));
            };
            sim.send(SysEvent::LockKeys(LockKeys { caps: false, num: true, scroll: false, changed: None }));
            sim.run(0.5);
            sim.snap("the state at start: nothing");
            press(sim, LockKey::Caps, true);
            sim.sequence("Caps Lock on", 0.3, 2);
            press(sim, LockKey::Caps, false);
            sim.run(0.1);
            sim.snap("off, 0.1 s on: in place, same size");
            sim.run(0.5);
            sim.snap("Caps Lock off");
            press(sim, LockKey::Num, false);
            sim.sequence("another key cross-fades", 0.3, 2);
            press(sim, LockKey::Num, true);
            sim.run(0.6);
            sim.snap("Num Lock on");
            press(sim, LockKey::Scroll, true);
            sim.run(0.6);
            sim.snap("Scroll Lock on");
            press(sim, LockKey::Scroll, false);
            sim.run(0.6);
            sim.snap("Scroll Lock off");
            sim.run(1.0);
            sim.snap("handed back after 1.5 s");
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn keys(caps: bool, num: bool, scroll: bool, changed: Option<LockKey>) -> SysEvent {
        SysEvent::LockKeys(LockKeys { caps, num, scroll, changed })
    }

    /// Who has the pill: `lockkeys caps`, say, or `-` when nobody has.
    fn owner(sim: &mut Sim) -> String {
        let state = sim.state();
        match (state["owner"]["module"].as_str(), state["owner"]["key"].as_str()) {
            (Some(module), Some(key)) => format!("{module} {key}"),
            _ => "-".into(),
        }
    }

    fn width(sim: &mut Sim) -> f64 {
        sim.state()["glass"]["w"].as_f64().unwrap_or(f64::NAN)
    }

    #[test]
    fn a_press_shows_for_a_second_and_a_half_and_the_state_at_start_does_not() {
        let mut sim = sim();
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::LockKeys]);
        sim.send(keys(true, true, false, None));
        assert_eq!(owner(&mut sim), "-", "the state at start is not news");
        sim.send(keys(false, true, false, Some(LockKey::Caps)));
        assert_eq!(owner(&mut sim), "lockkeys caps");
        assert_eq!(sim.state()["presentation"], "compact");
        sim.run(1.4);
        assert_eq!(owner(&mut sim), "lockkeys caps");
        assert!(!sim.update().animating, "nothing moves while it shows");
        sim.run(0.2);
        assert_eq!(owner(&mut sim), "-");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "and the island is asleep again");
        // a provider that starts again reports the state once more, without a key
        sim.send(keys(false, true, false, None));
        assert_eq!(owner(&mut sim), "-");
    }

    #[test]
    fn the_words_name_the_key_and_its_state() {
        assert_eq!([words(LockKey::Caps, true), words(LockKey::Caps, false)], ["Caps Lock on", "Caps Lock off"]);
        assert_eq!([words(LockKey::Num, true), words(LockKey::Scroll, false)], ["Num Lock on", "Scroll Lock off"]);
    }

    #[test]
    fn each_key_is_an_activity_of_its_own_and_on_and_off_are_one_size() {
        let mut sim = sim();
        sim.send(keys(true, false, false, Some(LockKey::Caps)));
        sim.run(1.0);
        let on = width(&mut sim);
        sim.send(keys(false, false, false, Some(LockKey::Caps)));
        assert_eq!(owner(&mut sim), "lockkeys caps", "on and off are the same activity: nothing cross-fades");
        sim.run(1.0);
        assert_eq!(width(&mut sim), on, "and the pill does not change size between them");
        assert!(on > 120.0, "{on}");
        sim.send(keys(false, true, false, Some(LockKey::Num)));
        assert_eq!(owner(&mut sim), "lockkeys num");
        sim.send(keys(false, true, true, Some(LockKey::Scroll)));
        assert_eq!(owner(&mut sim), "lockkeys scroll");
        sim.run(1.0);
        assert!(width(&mut sim) > on, "Scroll Lock is the longer name");
    }
}

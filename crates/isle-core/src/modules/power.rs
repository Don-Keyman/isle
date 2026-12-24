//! Power: battery and AC on laptops. A PC without a battery never sees anything of it.

use super::devices::Notice;
use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::geom::Size;
use crate::gfx::{Gfx, Icon};
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "power",
    name: "Power",
    about: "Charger and low battery notices on laptops.",
    icon: Icon::BatteryMedium,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Power::default())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum News {
    PluggedIn,
    OnBattery,
    /// 20% left.
    Low,
    /// 10% left.
    Critical,
}

#[derive(Default)]
struct Power {
    /// None until there is a battery and it has reported.
    on_ac: Option<bool>,
    percent: u32,
    /// How many of the two warnings the user has had, or does not need.
    warned: u8,
    news: Option<(News, f64)>,
}

/// How many warnings a level is worth.
fn warnings(percent: u32) -> u8 {
    (percent <= 20) as u8 + (percent <= 10) as u8
}

impl Power {
    /// Takes a report in; what of it is worth telling, if anything.
    fn change(&mut self, new: PowerState) -> Option<News> {
        if !new.has_battery {
            self.on_ac = None;
            return None;
        }
        if !new.level.is_finite() {
            return None;
        }
        self.percent = (new.level.clamp(0.0, 1.0) * 100.0).round() as u32;
        let due = warnings(self.percent);
        let before = self.on_ac.replace(new.on_ac);
        if before != Some(new.on_ac) {
            self.warned = due; // this notice (or the start) shows the level already
            return before.map(|_| if new.on_ac { News::PluggedIn } else { News::OnBattery });
        }
        if new.on_ac {
            return None;
        }
        // The reading wavers by a percent, so a warning is armed again only well above it.
        if self.percent > 25 {
            self.warned = 0;
        }
        if due <= self.warned {
            return None;
        }
        self.warned = due;
        Some(if due == 1 { News::Low } else { News::Critical })
    }

    fn notice(&self) -> Option<Notice<'static>> {
        let (icon, color, text) = match self.news?.0 {
            News::PluggedIn => (Icon::Plug, THEME.mint, "Plugged in"),
            News::OnBattery => (Icon::BatteryMedium, THEME.ink, "On battery"),
            News::Low => (Icon::BatteryLow, THEME.coral, "Battery low"),
            News::Critical => (Icon::BatteryLow, THEME.coral, "Battery very low"),
        };
        Some(Notice { icon, color, text, detail: format!("{}%", self.percent) })
    }
}

impl Module for Power {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Power]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if let SysEvent::Power(state) = event {
            if let Some(news) = self.change(*state) {
                self.news = Some((news, cx.now));
            }
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((news, at)) = self.news {
            let shown = if matches!(news, News::Low | News::Critical) { 5.0 } else { 3.0 };
            out.push(Activity::transient("change", 100, at, at + shown));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        self.notice().map_or(presentation.default_size(), |notice| notice.measure(gfx))
    }

    fn draw(&mut self, _key: &str, _presentation: Presentation, ui: &mut Ui) {
        if let Some(notice) = self.notice() {
            notice.draw(ui);
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("changes", |sim| {
            for (has_battery, on_ac, level, label) in [
                (false, true, 0.0, "a desktop: nothing"),
                (true, true, 0.8, "a laptop's first state: nothing"),
                (true, false, 0.8, "unplugged"),
                (true, false, 0.2, "20% left"),
                (true, false, 0.1, "10% left"),
                (true, true, 0.1, "plugged in"),
                (true, true, 1.0, "full: nothing"),
                (true, false, 1.0, "unplugged when full"),
            ] {
                sim.send(SysEvent::Power(PowerState { has_battery, on_ac, level, ..Default::default() }));
                sim.run(0.8);
                sim.snap(label);
                sim.run(5.0);
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn laptop(on_ac: bool, percent: u32) -> PowerState {
        PowerState { has_battery: true, on_ac, level: percent as f32 / 100.0, ..Default::default() }
    }

    /// What each of these states announced, on a fresh module.
    fn told(states: &[PowerState]) -> Vec<Option<News>> {
        let mut power = Power::default();
        states.iter().map(|state| power.change(*state)).collect()
    }

    #[test]
    fn the_first_state_shows_nothing_and_a_change_does() {
        for first in [laptop(true, 80), laptop(false, 15), laptop(false, 4)] {
            let mut sim = Sim::new().with_modules(&[new]);
            sim.send(SysEvent::Power(first));
            sim.send(SysEvent::Power(first));
            assert_eq!(sim.state()["activities"], json!([]), "{first:?}");
        }
        let mut sim = Sim::new().with_modules(&[new]);
        sim.send(SysEvent::Power(laptop(true, 80)));
        sim.send(SysEvent::Power(laptop(false, 80)));
        assert_eq!(sim.state()["owner"]["module"], "power");
        sim.run(6.0);
        assert_eq!(sim.state()["owner"], Value::Null);
        assert!(!sim.update().animating);
    }

    #[test]
    fn a_desktop_never_shows_anything() {
        let desktop = |on_ac| PowerState { on_ac, ..Default::default() };
        assert_eq!(told(&[desktop(true), desktop(false), desktop(true)]), [None, None, None]);
        assert_eq!(new().tile(), None);
        // a battery that turns up later is a first state too
        assert_eq!(told(&[desktop(true), laptop(false, 9)]), [None, None]);
    }

    #[test]
    fn each_threshold_fires_once() {
        let levels = |levels: &[u32]| -> Vec<Option<News>> {
            told(&levels.iter().map(|l| laptop(false, *l)).collect::<Vec<_>>())
        };
        assert_eq!(levels(&[22, 21, 20, 19, 20, 21, 20]), [None, None, Some(News::Low), None, None, None, None]);
        assert_eq!(levels(&[20, 11, 10, 9, 10, 11, 10]), [None, None, Some(News::Critical), None, None, None, None]);
        assert_eq!(levels(&[50, 8, 7]), [None, Some(News::Critical), None], "a jump past both is one warning");
        assert_eq!(levels(&[21, 20, 60, 20]), [None, Some(News::Low), None, Some(News::Low)], "charged in between, asleep");
    }

    #[test]
    fn the_charger_is_told_and_resets_the_warnings() {
        let states = [laptop(false, 21), laptop(false, 20), laptop(true, 20), laptop(true, 19), laptop(false, 19), laptop(false, 10)];
        assert_eq!(
            told(&states),
            [None, Some(News::Low), Some(News::PluggedIn), None, Some(News::OnBattery), Some(News::Critical)]
        );
        let odd = PowerState { level: f32::NAN, ..laptop(false, 50) };
        assert_eq!(told(&[laptop(false, 50), odd]), [None, None], "a level that is no number is no warning");
    }
}

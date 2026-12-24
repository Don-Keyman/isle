//! Clock: the time, while nothing else is going on.
//!
//! This is the worked example of `docs/MODULES.md`: a whole module in one short file.

use super::{Activity, Cx, Module, ModuleMeta, OptionKind, OptionSpec, Presentation};
use crate::config::IdleStyle;
use crate::geom::{size, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::sim::Sim;
use crate::ui::{Ui, THEME};
use serde_json::json;

static META: ModuleMeta = ModuleMeta {
    id: "clock",
    name: "Clock",
    about: "The time while nothing else is going on.",
    icon: Icon::Clock,
    default_enabled: true,
    hidden: false,
    options: &[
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

/// The clock keeps no state: what it shows is the wall clock and its options.
struct Clock;

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// Space between the date and the time.
const GAP: f32 = 10.0;

/// What the pill says: the weekday and day if they are shown, and the time.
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

impl Module for Clock {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        self.tick(cx);
    }

    /// Runs when the text is about to change (and when the options do): asks to be woken
    /// exactly at the next change after this one. The island redraws after every tick.
    fn tick(&mut self, cx: &mut Cx) {
        let step = if cx.flag("seconds") { 1.0 } else { 60.0 };
        cx.wake_in(step - cx.wall.local_secs().rem_euclid(step));
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        // Priority 0 is filler: the time owns the pill only while nothing else is live.
        if cx.config.appearance.idle == IdleStyle::Clock {
            out.push(Activity::live("time", 0, 0.0));
        }
    }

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

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("options", |sim| {
            *sim = Sim::new().with_modules(&[new]); // the clock alone, whatever the other modules show
            sim.run(0.5);
            sim.snap("12-hour, the default");
            sim.ipc("shell", "config.set", json!({ "path": "modules.clock.format", "value": "24h" }));
            sim.run(0.5);
            sim.snap("24-hour");
            sim.ipc("shell", "config.set", json!({ "path": "modules.clock.date", "value": true }));
            sim.run(0.8);
            sim.snap("with weekday and day");
            sim.ipc("shell", "config.set", json!({ "path": "modules.clock.seconds", "value": true }));
            sim.run(0.8);
            sim.snap("with seconds");
            sim.run(1.0);
            sim.snap("one second later");
            sim.ipc("shell", "config.set", json!({ "path": "modules.clock.format", "value": "12h" }));
            sim.ipc("shell", "config.set", json!({ "path": "modules.clock.date", "value": false }));
            sim.run(60.0);
            sim.snap("12-hour with seconds, a minute on");
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::WallClock;
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use crate::modules::Outbox;

    /// 2026-12-24 09:41:07.25 at UTC-6.
    const MORNING: WallClock = WallClock { unix_secs: 1_798_126_867.25, utc_offset_secs: -6 * 3600 };

    /// Runs `f` at second 100 of the island's clock, at this time of day, with these options.
    fn with<R>(wall: WallClock, options: serde_json::Value, f: impl FnOnce(&mut Cx) -> R) -> (R, Outbox) {
        let mut config = Config::default();
        config.set_path("modules.clock", options).unwrap();
        with_cx(&META, &config, 100.0, wall, f)
    }

    #[test]
    fn the_text_follows_the_options() {
        let text = |wall, options| with(wall, options, |cx| texts(cx)).0;
        assert_eq!(text(MORNING, json!({})), (None, "9:41".to_string()));
        assert_eq!(text(MORNING, json!({ "format": "24h" })), (None, "09:41".to_string()));
        assert_eq!(text(MORNING, json!({ "seconds": true })), (None, "9:41:07".to_string()));
        assert_eq!(text(MORNING, json!({ "date": true })), (Some("Thu 24".to_string()), "9:41".to_string()));
        let at = |hour: f64| WallClock { unix_secs: hour * 3600.0, utc_offset_secs: 0 };
        let twelve_hour: Vec<_> = [0.0, 1.0, 11.5, 12.0, 13.25, 23.99].map(|h| text(at(h), json!({})).1).into();
        assert_eq!(twelve_hour, ["12:00", "1:00", "11:30", "12:00", "1:15", "11:59"]);
        assert_eq!(text(at(0.0), json!({ "format": "24h" })).1, "00:00");
        assert_eq!(text(at(23.99), json!({ "format": "24h", "seconds": true })).1, "23:59:24");
    }

    #[test]
    fn it_wakes_at_the_next_change_of_the_text() {
        let wake = |options| with(MORNING, options, |cx| Clock.tick(cx)).1.wake.unwrap() - 100.0;
        assert!((wake(json!({})) - 52.75).abs() < 1e-6, "at the next minute: {}", wake(json!({})));
        assert!((wake(json!({ "seconds": true })) - 0.75).abs() < 1e-6, "at the next second");
        // exactly on a boundary the next change is a whole step away, not now
        let on_the_minute = WallClock { unix_secs: 1_798_126_860.0, ..MORNING };
        assert_eq!(with(on_the_minute, json!({}), |cx| Clock.tick(cx)).1.wake, Some(160.0));
    }

    /// The clock on the island, through the simulator: the pattern for testing any module.
    #[test]
    fn on_the_island_it_fills_the_pill_and_follows_its_options() {
        let mut sim = Sim::new().with_modules(&[new]); // the island with this module alone
        assert_eq!(sim.state()["owner"], json!({ "module": "clock", "key": "time" }));
        assert_eq!(sim.state()["glass"]["w"], 96.0, "9:41 fits the narrowest pill");
        assert_eq!(sim.update().next_wake, Some(60.0), "asleep until the minute changes");

        // options are settings; the island ticks the module when they change
        let set = |sim: &mut Sim, option: &str| {
            sim.ipc("shell", "config.set", json!({ "path": format!("modules.clock.{option}"), "value": true }))
        };
        assert!(set(&mut sim, "date").ok);
        sim.run(1.0);
        assert!(sim.state()["glass"]["w"].as_f64().unwrap() > 100.0, "the pill grew for the date");
        assert!(set(&mut sim, "seconds").ok);
        sim.run(0.5);
        assert!(sim.update().next_wake.unwrap() <= 0.5 + 1e-6, "now it wakes every second");

        // with another idle style the clock steps aside
        sim.ipc("shell", "config.set", json!({ "path": "appearance.idle", "value": "pill" }));
        assert_eq!(sim.state()["owner"], serde_json::Value::Null);
    }

    #[test]
    fn it_is_the_idle_filler_only_when_the_idle_style_is_the_clock() {
        let listed = |idle: &str| {
            let mut config = Config::default();
            config.set_path("appearance.idle", json!(idle)).unwrap();
            let mut list = Vec::new();
            with_cx(&META, &config, 0.0, MORNING, |cx| Clock.activities(cx, &mut list));
            list
        };
        assert_eq!(listed("clock"), [Activity::live("time", 0, 0.0)]);
        assert!(listed("pill").is_empty() && listed("hidden").is_empty());
    }
}

//! Peripherals: wireless peripheral batteries.

use super::devices::{list_row, list_tile, Notice};
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan};
use crate::geom::Size;
use crate::gfx::{Gfx, Icon};
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{Ui, THEME};
use std::collections::HashMap;

static META: ModuleMeta = ModuleMeta {
    id: "peripherals",
    name: "Peripherals",
    about: "Battery levels of wireless devices.",
    icon: Icon::Mouse,
    default_enabled: false,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Batteries::default())
}

/// Below this many percent a device is low; from `CHARGED` on it can become low again.
const LOW: u32 = 15;
const CHARGED: u32 = 20;

#[derive(Default)]
struct Batteries {
    /// The devices whose level is known right now. One that sleeps for long is not among them.
    devices: Vec<PeripheralBattery>,
    /// Every device heard of, by `key`, and whether it is known to be low. Kept while it sleeps.
    low: HashMap<String, bool>,
    /// The last warning: name, percent, when.
    warning: Option<(String, u32, f64)>,
    /// Which part of the tile's list shows.
    page: usize,
}

/// What names a device: for Bluetooth the address in the id, which its classic and its
/// low-energy half share; otherwise the whole id.
fn key(id: &str) -> &str {
    let address = id.split_once("DEV_").and_then(|(_, rest)| rest.get(..12));
    address.filter(|a| a.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or(id)
}

fn percent(device: &PeripheralBattery) -> u32 {
    (device.level.clamp(0.0, 1.0) * 100.0).round() as u32
}

fn name(device: &PeripheralBattery) -> &str {
    if device.name.trim().is_empty() { "Wireless device" } else { &device.name }
}

impl Batteries {
    /// Takes a report in. True if a device has just dropped below `LOW`; `warning` then names it.
    fn change(&mut self, report: &[PeripheralBattery]) -> bool {
        self.devices.clear();
        let mut dropped = false;
        for device in report.iter().filter(|device| device.level.is_finite()) {
            if self.devices.iter().any(|other| key(&other.id) == key(&device.id)) {
                continue;
            }
            self.devices.push(device.clone());
            let percent = percent(device);
            match self.low.get_mut(key(&device.id)) {
                None => drop(self.low.insert(key(&device.id).into(), percent < LOW)),
                Some(low) if percent >= CHARGED => *low = false,
                Some(low) if percent < LOW && !*low && device.charging != Some(true) => {
                    *low = true;
                    dropped = true;
                    self.warning = Some((name(device).into(), percent, 0.0));
                }
                Some(_) => {}
            }
        }
        dropped
    }

    fn notice(&self) -> Option<Notice<'_>> {
        let (name, percent, _) = self.warning.as_ref()?;
        Some(Notice { icon: Icon::BatteryLow, color: THEME.coral, text: name, detail: format!("{percent}% left") })
    }
}

impl Module for Batteries {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Peripherals]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        let SysEvent::Peripherals(report) = event else { return };
        if self.change(&report.devices) {
            if let Some((_, _, at)) = &mut self.warning {
                *at = cx.now;
            }
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((_, _, at)) = self.warning {
            out.push(Activity::transient("low", 100, at, at + 5.0));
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

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::Two)
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        list_tile(ui, META.icon, "Battery levels show once a device is awake", self.devices.len(), &mut self.page, |ui, i, row| {
            let device = &self.devices[i];
            let percent = percent(device);
            let (icon, color) = match percent {
                _ if device.charging == Some(true) => (Icon::BatteryCharging, THEME.mint),
                0..LOW => (Icon::BatteryLow, THEME.coral),
                LOW..70 => (Icon::BatteryMedium, THEME.ink),
                _ => (Icon::BatteryFull, THEME.ink),
            };
            list_row(ui, row, icon, color, name(device), &format!("{percent}%"));
        });
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        fn report(sim: &mut Sim, devices: &[(&str, f32, Option<bool>)]) {
            let devices = devices.iter().map(|(name, level, charging)| PeripheralBattery {
                id: name.to_string(),
                name: name.to_string(),
                class: DeviceClass::Bluetooth,
                level: *level,
                charging: *charging,
            });
            sim.send(SysEvent::Peripherals(Peripherals { devices: devices.collect() }));
        }
        vec![
            ("low", |sim| {
                sim.enable("peripherals");
                report(sim, &[("Razer Viper V3 Pro", 0.15, None)]);
                sim.run(0.8);
                sim.snap("the first state: nothing");
                report(sim, &[("Razer Viper V3 Pro", 0.14, None)]);
                sim.run(0.8);
                sim.snap("below 15%");
                sim.sequence("handing the pill back", 5.0, 2);
            }),
            ("tile", |sim| {
                *sim = Sim::new().with_modules(&[new]); // alone: nothing to scroll past
                sim.columns = 2;
                sim.enable("peripherals");
                let mouse = ("Razer Viper V3 Pro", 0.62, None);
                let buds = ("WF-1000XM5", 0.12, None);
                let pad = ("Xbox Wireless Controller", 0.8, Some(true));
                let reports: [(&[_], &str); 4] =
                    [(&[], "the mouse is asleep"), (&[mouse], "one device"), (&[mouse, buds], "two, one low"), (&[pad, buds, mouse], "three: a button for the rest")];
                for (devices, label) in reports {
                    report(sim, devices);
                    sim.ipc("shell", "home", serde_json::Value::Null);
                    sim.run(1.0);
                    sim.snap(label);
                    sim.ipc("shell", "close", serde_json::Value::Null);
                    sim.run(1.0);
                }
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn device(id: &str, percent: u32) -> PeripheralBattery {
        PeripheralBattery { id: id.into(), name: "Viper V3 Pro".into(), class: DeviceClass::Usb, level: percent as f32 / 100.0, charging: None }
    }

    /// For each report (the levels of one mouse; None = asleep, not in the list), whether it warned.
    fn warned(levels: &[Option<u32>]) -> Vec<bool> {
        let mut module = Batteries::default();
        levels.iter().map(|level| module.change(&level.map(|l| device("mouse", l)).into_iter().collect::<Vec<_>>())).collect()
    }

    fn island() -> Sim {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.enable("peripherals");
        sim
    }

    #[test]
    fn the_first_state_shows_nothing_and_a_drop_does() {
        let report = |percent| SysEvent::Peripherals(Peripherals { devices: vec![device("mouse", percent)] });
        let mut sim = island();
        for event in [SysEvent::Peripherals(Peripherals::default()), report(9), report(9), report(8)] {
            sim.send(event);
            assert_eq!(sim.state()["activities"], json!([]), "low from the start is not a drop");
        }
        let mut sim = island();
        sim.send(report(15));
        assert_eq!(sim.state()["activities"], json!([]));
        sim.send(report(14));
        assert_eq!(sim.state()["owner"]["module"], "peripherals");
        sim.run(6.0);
        assert_eq!(sim.state()["owner"], Value::Null);
        assert!(!sim.update().animating);
    }

    #[test]
    fn a_drop_below_fifteen_percent_warns_once() {
        assert_eq!(warned(&[Some(40), Some(15), Some(14), Some(15), Some(14), Some(3)]), [false, false, true, false, false, false]);
        assert_eq!(warned(&[Some(14), Some(90), Some(14)]), [false, false, true], "charged in between");
        // asleep: the level is unknown, which is neither a drop nor forgotten
        assert_eq!(warned(&[Some(40), None, Some(14), None, Some(14)]), [false, false, true, false, false]);
        assert_eq!(warned(&[None, Some(9)]), [false, false], "first heard of when it woke");
    }

    #[test]
    fn charging_and_odd_levels_do_not_warn() {
        let mut module = Batteries::default();
        module.change(&[device("a", 40), device("b", 40)]);
        let charging = PeripheralBattery { charging: Some(true), ..device("a", 10) };
        assert!(!module.change(&[charging, PeripheralBattery { level: f32::NAN, ..device("b", 0) }]));
    }

    #[test]
    fn the_two_halves_of_a_bluetooth_device_are_one() {
        let mut module = Batteries::default();
        let halves = |level| [device(r"BTHLE\DEV_AABBCCDDEEFF\7&1", level), device(r"BTHENUM\DEV_AABBCCDDEEFF\8&2", level)];
        module.change(&halves(50));
        assert_eq!(module.devices.len(), 1);
        module.change(&[device(r"BTHLE\DEV_AABBCCDDEEFF\7&1", 50), device(r"BTHLE\DEV_112233445566\7&1", 50)]);
        assert_eq!(module.devices.len(), 2);
    }
}

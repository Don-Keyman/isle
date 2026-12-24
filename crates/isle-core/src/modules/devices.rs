//! Devices: devices connected and removed, drive eject.
//!
//! Also home to the two pieces of layout the small system modules share: [`Notice`], a
//! one-line transient in the pill, and [`list_tile`], a Home tile with a row per device.

use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan};
use crate::color::Color;
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{rows, Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "devices",
    name: "Devices",
    about: "Devices connected and removed, and drives to eject.",
    icon: Icon::Usb,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Devices::default())
}

#[derive(Default)]
struct Devices {
    /// Everything known to be connected, oldest first.
    present: Vec<DeviceInfo>,
    /// The last arrival (true) or removal, and when.
    news: Option<(DeviceInfo, bool, f64)>,
    /// Drives the user asked to eject, by device id, and when. Windows does not say when it refuses.
    ejecting: Vec<(String, f64)>,
    /// Which part of the tile's list shows.
    page: usize,
}

const SHOWN: f64 = 3.0;
/// How long an eject may take before the button comes back.
const EJECT_WAIT: f64 = 10.0;

impl Devices {
    /// Takes one event in. What of it is news: the device, and whether it arrived.
    fn change(&mut self, event: &DeviceEvent) -> Option<(DeviceInfo, bool)> {
        match event {
            DeviceEvent::Present(device) => {
                self.add(device);
                None
            }
            DeviceEvent::Connected(device) => self.add(device).then(|| (device.clone(), true)),
            DeviceEvent::Disconnected(device) => {
                let known = self.present.iter().any(|d| d.id == device.id);
                let told = self.news.as_ref().is_some_and(|(last, arrived, _)| last.id == device.id && !arrived);
                self.present.retain(|d| d.id != device.id);
                self.ejecting.retain(|(id, _)| *id != device.id);
                (known || !told).then(|| (device.clone(), false))
            }
        }
    }

    /// Lists a device. False if it is listed already.
    fn add(&mut self, device: &DeviceInfo) -> bool {
        if self.present.contains(device) {
            return false;
        }
        let drive = |d: &DeviceInfo| matches!(d.class, DeviceClass::Drive(_));
        // the same id again is a card put into a reader that was already here
        self.present.retain(|d| d.id != device.id && !(drive(d) && d.class == device.class));
        self.present.push(device.clone());
        true
    }

    fn drives(&self) -> impl Iterator<Item = &DeviceInfo> {
        self.present.iter().filter(|d| matches!(d.class, DeviceClass::Drive(_)))
    }

    fn notice(&self) -> Option<Notice<'_>> {
        let (device, arrived, _) = self.news.as_ref()?;
        let icon = match device.class {
            DeviceClass::Drive(_) => Icon::HardDrive,
            DeviceClass::Usb => Icon::Usb,
            DeviceClass::Bluetooth => Icon::Bluetooth,
            DeviceClass::Audio => Icon::Headphones,
            DeviceClass::Controller => Icon::Gamepad2,
            DeviceClass::Other => Icon::Plug,
        };
        let (color, detail) = if *arrived { (THEME.ink, "Connected") } else { (THEME.mute, "Disconnected") };
        Some(Notice { icon, color, text: name(device), detail: detail.into() })
    }
}

fn name(device: &DeviceInfo) -> &str {
    if device.name.trim().is_empty() { "Unnamed device" } else { &device.name }
}

impl Module for Devices {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Devices]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        let SysEvent::Device(event) = event else { return };
        if let Some((device, arrived)) = self.change(event) {
            self.news = Some((device, arrived, cx.now));
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((_, _, at)) = self.news {
            out.push(Activity::transient("change", 100, at, at + SHOWN));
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
        let drives: Vec<_> = self.drives().cloned().collect();
        list_tile(ui, META.icon, "Drives you plug in show up here", drives.len(), &mut self.page, |ui, i, row| {
            let (drive, DeviceClass::Drive(letter)) = (&drives[i], drives[i].class) else { return };
            let now = ui.now();
            let asked = self.ejecting.iter().find(|(id, _)| *id == drive.id).map(|(_, at)| at + EJECT_WAIT - now);
            let (row, button) = row.split_right(60.0);
            match asked {
                Some(left) if left > 0.0 => {
                    ui.label_in(button, "Ejecting", Align::Right, &THEME.secondary(THEME.small));
                    ui.wake_in(left);
                }
                _ => {
                    if ui.button(("eject", &drive.id), button.inset_xy(0.0, 2.0), "Eject") {
                        ui.send(Command::EjectDrive(letter));
                        self.ejecting.retain(|(id, _)| *id != drive.id);
                        self.ejecting.push((drive.id.clone(), now));
                    }
                }
            }
            let detail = if asked.is_some_and(|left| left <= 0.0) { "Not ejected".into() } else { format!("{letter}:") };
            list_row(ui, Rect { w: row.w - 12.0, ..row }, Icon::HardDrive, THEME.ink, name(drive), &detail);
        });
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        fn device(id: &str, name: &str, class: DeviceClass) -> DeviceInfo {
            DeviceInfo { id: id.into(), name: name.into(), class }
        }
        fn connect(sim: &mut Sim, device: DeviceInfo) {
            sim.send(SysEvent::Device(DeviceEvent::Connected(device)));
        }
        vec![
            ("changes", |sim| {
                for (id, name, class, label) in [
                    ("a", "SanDisk Ultra", DeviceClass::Drive('E'), "a drive"),
                    ("b", "Xbox Wireless Controller", DeviceClass::Controller, "a controller"),
                    ("c", "WH-1000XM5", DeviceClass::Bluetooth, "Bluetooth"),
                    ("d", "Scarlett 2i2 USB", DeviceClass::Audio, "audio"),
                    ("e", "USB Receiver", DeviceClass::Usb, "USB"),
                    ("f", "", DeviceClass::Other, "no name, no class"),
                ] {
                    connect(sim, device(id, name, class));
                    sim.run(0.8);
                    sim.snap(label);
                }
                sim.send(SysEvent::Device(DeviceEvent::Disconnected(device("a", "SanDisk Ultra", DeviceClass::Drive('E')))));
                sim.run(0.8);
                sim.snap("the drive removed");
                sim.sequence("handing the pill back", 3.0, 3);
                for (i, (label, title)) in crate::sim::scenarios::HOSTILE.iter().enumerate() {
                    connect(sim, device(&format!("h{i}"), title, DeviceClass::Usb));
                    sim.run(0.8);
                    sim.snap(label);
                }
            }),
            ("drives", |sim| {
                sim.columns = 2;
                let home = |sim: &mut Sim, label: &str| {
                    sim.ipc("shell", "home", serde_json::Value::Null);
                    sim.run(1.0);
                    sim.snap(label);
                };
                home(sim, "Home: no drive");
                sim.ipc("shell", "close", serde_json::Value::Null);
                sim.run(1.0);
                sim.send(SysEvent::Device(DeviceEvent::Present(device("a", "SanDisk Ultra", DeviceClass::Drive('E')))));
                sim.run(0.8);
                sim.snap("a drive there at the start: no notice");
                home(sim, "but it is listed");
                for (id, name, letter, label) in [
                    ("b", "Backups of everything since the beginning of time", 'F', "another plugged in, with a long name"),
                    ("c", "Photos", 'G', "three: a button for the rest"),
                ] {
                    connect(sim, device(id, name, DeviceClass::Drive(letter)));
                    sim.run(4.0);
                    home(sim, label);
                }
                let middle = sim.tile_center("devices").expect("the tile");
                sim.click(middle.x + 164.0, middle.y);
                sim.run(0.5);
                sim.snap("the rest");
                sim.click(middle.x + 116.0, middle.y - 14.0);
                sim.run(0.5);
                sim.snap("ejecting it");
                sim.run(EJECT_WAIT);
                sim.snap("Windows refused");
            }),
        ]
    }
}

// ---- shared by the small system modules ----

/// One line in the pill: an icon, what it is about, and what happened to it.
pub(super) struct Notice<'a> {
    pub icon: Icon,
    pub color: Color,
    pub text: &'a str,
    /// Secondary text at the right. May be empty.
    pub detail: String,
}

impl Notice<'_> {
    const TEXT_MAX: f32 = 220.0;
    const GAP: f32 = 10.0;

    pub fn measure(&self, gfx: &mut Gfx) -> Size {
        let text = gfx.measure(self.text, &THEME.primary(THEME.body)).w.min(Self::TEXT_MAX);
        let detail = if self.detail.is_empty() { 0.0 } else { gfx.measure(&self.detail, &THEME.secondary(THEME.body)).w + Self::GAP };
        size(2.0 * THEME.pad_pill + 16.0 + 8.0 + text + detail, Presentation::Compact.default_size().h)
    }

    pub fn draw(&self, ui: &mut Ui) {
        let (icon, row) = ui.rect().inset_xy(THEME.pad_pill, 0.0).split_left(16.0);
        ui.icon(icon, self.icon, self.color);
        let mut row = row.split_left(8.0).1;
        if !self.detail.is_empty() {
            let style = THEME.secondary(THEME.body);
            let width = ui.measure(&self.detail, &style).w;
            let (rest, detail) = row.split_right(width);
            ui.label_in(detail, &self.detail, Align::Right, &style);
            row = rest.split_right(Self::GAP).0;
        }
        ui.marquee("text", row, self.text, &THEME.primary(THEME.body));
    }
}

/// A two-column Home tile that is a list, two rows at a time; with more there is a button
/// for the next two, and `page` says which show. `draw_row` gets the index and the row.
pub(super) fn list_tile(ui: &mut Ui, icon: Icon, empty: &str, count: usize, page: &mut usize, mut draw_row: impl FnMut(&mut Ui, usize, Rect)) {
    const ROW: f32 = 28.0;
    const PAGE: usize = 2;
    let tile = ui.rect();
    ui.canvas().fill_rrect(tile, THEME.radius, THEME.tile);
    let mut inner = tile.inset(12.0);
    if count == 0 {
        let (glyph, text) = inner.split_left(18.0);
        ui.icon(glyph, icon, THEME.mute);
        ui.label(text.split_left(10.0).1, empty, &THEME.secondary(THEME.body));
        return;
    }
    if count > PAGE {
        let (list, next) = inner.split_right(28.0);
        if ui.icon_button("next", next, Icon::ChevronDown) {
            *page += 1;
        }
        inner = list.split_right(8.0).0;
    }
    // (past the last page, or after devices left: back to the first)
    if *page * PAGE >= count {
        *page = 0;
    }
    let first = *page * PAGE;
    let shown = (count - first).min(PAGE);
    // a list that fits is centered; a page of a longer one starts at the top
    let list = if count > PAGE { inner } else { inner.inset_xy(0.0, (inner.h - ROW * count as f32) / 2.0) };
    for (i, row) in rows(list, ROW, shown) {
        draw_row(ui, first + i, row);
    }
}

/// The content of such a row: an icon, a name, and a short value at the right.
pub(super) fn list_row(ui: &mut Ui, row: Rect, icon: Icon, color: Color, name: &str, value: &str) {
    let (glyph, row) = row.split_left(18.0);
    ui.icon(glyph, icon, color);
    let style = THEME.secondary(THEME.body);
    let width = ui.measure(value, &style).w;
    let (name_box, value_box) = row.split_left(10.0).1.split_right(width);
    ui.label_in(value_box, value, Align::Right, &style);
    ui.label(name_box.split_right(10.0).0, name, &THEME.primary(THEME.body));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn device(id: &str, name: &str, class: DeviceClass) -> DeviceInfo {
        DeviceInfo { id: id.into(), name: name.into(), class }
    }

    fn stick(letter: char) -> DeviceInfo {
        device(&format!("usb{letter}"), "SanDisk Ultra", DeviceClass::Drive(letter))
    }

    fn connected(sim: &mut Sim, device: DeviceInfo) {
        sim.send(SysEvent::Device(DeviceEvent::Connected(device)));
    }

    /// Every provider's first report on an ordinary PC, and nothing is announced.
    #[test]
    fn no_module_of_the_system_group_shows_a_transient_for_initial_states() {
        let mut sim = Sim::new();
        sim.enable("peripherals");
        let someone = AppUse { app_name: "Discord".into(), id: "discord".into(), icon: None };
        let low = PeripheralBattery { id: "mouse".into(), name: "Mouse".into(), class: DeviceClass::Usb, level: 0.05, charging: None };
        for _ in 0..2 {
            sim.send(SysEvent::Stats(SystemStats::default()));
            present(&mut sim, stick('E'));
            sim.send(SysEvent::Privacy(PrivacyState { mic: vec![someone.clone()], ..Default::default() }));
            sim.send(SysEvent::Network(NetState { kind: NetKind::Ethernet, name: "Home".into(), internet: true, vpn: true }));
            sim.send(SysEvent::Power(PowerState { on_ac: true, ..Default::default() }));
            sim.send(SysEvent::Peripherals(Peripherals { devices: vec![low.clone()] }));
            let state = sim.state();
            let kinds: Vec<_> = state["activities"].as_array().unwrap().iter().map(|a| (a["module"].clone(), a["kind"].clone())).collect();
            assert!(kinds.iter().all(|(_, kind)| kind == "live"), "{kinds:?}");
        }
    }

    #[test]
    fn arrivals_and_removals_show_and_pass() {
        let mut sim = Sim::new().with_modules(&[new]);
        assert_eq!(sim.state()["activities"], json!([]), "nothing at the start");
        let pad = device("pad", "Xbox Controller", DeviceClass::Controller);
        connected(&mut sim, pad.clone());
        assert_eq!(sim.state()["owner"]["module"], "devices");
        sim.run(4.0);
        assert_eq!(sim.state()["owner"], Value::Null);
        connected(&mut sim, pad.clone());
        assert_eq!(sim.state()["owner"], Value::Null, "the other half of a Bluetooth device, or a repeat, is not news");
        sim.send(SysEvent::Device(DeviceEvent::Disconnected(pad)));
        assert_eq!(sim.state()["owner"]["module"], "devices");
        sim.run(4.0);
        assert_eq!(sim.state()["owner"], Value::Null);
        assert!(!sim.update().animating);
    }

    fn present(sim: &mut Sim, device: DeviceInfo) {
        sim.send(SysEvent::Device(DeviceEvent::Present(device)));
    }

    #[test]
    fn a_drive_that_was_there_at_the_start_is_listed_and_not_announced() {
        let mut sim = Sim::new().with_modules(&[new]);
        for _ in 0..2 {
            present(&mut sim, stick('E')); // (twice: a provider that was restarted repeats itself)
            assert_eq!(sim.state()["activities"], json!([]));
        }
        connected(&mut sim, stick('E'));
        assert_eq!(sim.state()["activities"], json!([]), "it is known already");
        let (x, y) = eject_button(&mut sim);
        sim.click(x, y);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::EjectDrive('E')], "it is in the tile, once, with its button");
    }

    #[test]
    fn a_present_drive_that_is_removed_is_announced_once() {
        let mut sim = Sim::new().with_modules(&[new]);
        present(&mut sim, stick('E'));
        let gone = || SysEvent::Device(DeviceEvent::Disconnected(stick('E')));
        sim.send(gone());
        assert_eq!(sim.state()["owner"]["module"], "devices");
        sim.run(4.0);
        sim.send(gone());
        assert_eq!(sim.state()["owner"], Value::Null, "a repeat is not news");
        let (x, y) = eject_button(&mut sim);
        sim.click(x, y);
        assert_eq!(sim.commands(), [], "and it is out of the tile");
        // back in and out again is two more
        connected(&mut sim, stick('E'));
        assert_eq!(sim.state()["activities"][0]["kind"], "transient");
        sim.run(4.0);
        sim.send(gone());
        assert_eq!(sim.state()["activities"][0]["kind"], "transient");
    }

    #[test]
    fn other_devices_there_at_the_start_change_nothing() {
        let mut sim = Sim::new().with_modules(&[new]);
        for class in [DeviceClass::Usb, DeviceClass::Bluetooth, DeviceClass::Audio, DeviceClass::Controller, DeviceClass::Other] {
            present(&mut sim, device(&format!("{class:?}"), "Something", class));
        }
        assert_eq!(sim.state()["activities"], json!([]));
        let (x, y) = eject_button(&mut sim);
        sim.click(x, y);
        assert_eq!(sim.commands(), []);
        assert!(!sim.update().animating);
    }

    #[test]
    fn a_card_in_a_known_reader_is_news() {
        let mut sim = Sim::new().with_modules(&[new]);
        connected(&mut sim, device("reader", "Card reader", DeviceClass::Usb));
        sim.run(4.0);
        connected(&mut sim, device("reader", "Photos", DeviceClass::Drive('G')));
        assert_eq!(sim.state()["owner"]["module"], "devices");
    }

    /// Where the eject button of the first drive is, with Home open.
    fn eject_button(sim: &mut Sim) -> (f32, f32) {
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        let middle = sim.tile_center("devices").expect("the tile");
        (middle.x + 190.0 - 12.0 - 30.0, middle.y)
    }

    #[test]
    fn a_drive_is_ejected_by_a_click_on_its_button_only_and_once() {
        let mut sim = Sim::new().with_modules(&[new]);
        connected(&mut sim, stick('E'));
        sim.run(4.0);
        let (x, y) = eject_button(&mut sim);
        assert_eq!(sim.commands(), [], "neither plugging it in nor opening Home ejects it");
        sim.move_to(x, y);
        sim.run(0.5);
        sim.click(x - 200.0, y); // on the name
        sim.press(x, y);
        sim.release(x - 200.0, y); // pressed, and thought better of it
        sim.run(0.5);
        assert_eq!(sim.commands(), []);
        sim.click(x, y);
        sim.click(x, y);
        sim.run(1.0);
        sim.click(x, y);
        assert_eq!(sim.commands(), [Command::EjectDrive('E')], "a double click is one request");
        // Windows refused: nothing is sent by itself, and the button works again
        sim.run(EJECT_WAIT);
        assert_eq!(sim.commands(), []);
        sim.click(x, y);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::EjectDrive('E')]);
        sim.send(SysEvent::Device(DeviceEvent::Disconnected(stick('E'))));
        sim.run(1.0);
        sim.click(x, y);
        assert_eq!(sim.commands(), [], "the drive is gone, and so is its button");
    }

    #[test]
    fn more_than_two_drives_are_all_within_reach() {
        let mut sim = Sim::new().with_modules(&[new]);
        for letter in ['E', 'F', 'G'] {
            connected(&mut sim, stick(letter));
        }
        sim.run(4.0);
        let (x, y) = eject_button(&mut sim); // (the middle of the tile's height)
        sim.click(x + 16.0, y); // the button for the next two
        sim.run(0.5);
        assert_eq!(sim.commands(), []);
        sim.click(x - 36.0, y - 14.0);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::EjectDrive('G')]);
        // it leaves: the page that showed it is gone too
        sim.send(SysEvent::Device(DeviceEvent::Disconnected(stick('G'))));
        sim.run(0.5);
        sim.click(x, y - 14.0);
        sim.run(0.1);
        assert_eq!(sim.commands(), [Command::EjectDrive('E')]);
    }

    #[test]
    fn a_letter_that_was_reused_is_listed_once() {
        let mut devices = Devices::default();
        assert!(devices.change(&DeviceEvent::Connected(stick('E'))).is_some());
        let other = device("usb2", "Backup", DeviceClass::Drive('E'));
        assert!(devices.change(&DeviceEvent::Connected(other.clone())).is_some());
        assert_eq!(devices.drives().cloned().collect::<Vec<_>>(), [other]);
    }
}

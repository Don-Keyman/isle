//! Privacy: which app is using the microphone, camera or location.

use super::state::StateFile;
use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::color::Color;
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::image::SharedImage;
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{rows, Ui, THEME};
use serde::{Deserialize, Serialize};

static META: ModuleMeta = ModuleMeta {
    id: "privacy",
    name: "Privacy",
    about: "Which app is using the microphone, camera or location.",
    icon: Icon::Shield,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Privacy::empty())
}

/// The list of ignored apps, in the data folder.
const FILE: &str = "privacy-ignored.json";
const BANNER: f64 = 4.0;

/// Most telling first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sensor {
    Camera,
    Mic,
    Location,
}

/// All of them, which is also what an entry of the file without sensors stands for: the file
/// once held only the app.
fn every_sensor() -> Vec<Sensor> {
    vec![Sensor::Camera, Sensor::Mic, Sensor::Location]
}

/// "camera and microphone"
fn nouns(sensors: &[Sensor]) -> String {
    let nouns: Vec<_> = sensors.iter().map(|sensor| match sensor {
        Sensor::Camera => "camera",
        Sensor::Mic => "microphone",
        Sensor::Location => "location",
    }).collect();
    match &nouns[..] {
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        _ => nouns.concat(),
    }
}

/// The same with a capital, for a line of its own.
fn listed(sensors: &[Sensor]) -> String {
    let mut text = nouns(sensors);
    text[..1].make_ascii_uppercase(); // (never without a sensor)
    text
}

impl Sensor {
    fn icon(self) -> Icon {
        match self {
            Sensor::Camera => Icon::Video,
            Sensor::Mic => Icon::Mic,
            Sensor::Location => Icon::MapPin,
        }
    }

    fn color(self) -> Color {
        match self {
            Sensor::Camera => THEME.mint,
            Sensor::Mic => THEME.amber,
            Sensor::Location => THEME.sky,
        }
    }
}

/// One app and every sensor it is using. Never without a sensor.
#[derive(Clone)]
struct Use {
    key: String,
    name: String,
    icon: Option<SharedImage>,
    sensors: Vec<Sensor>,
}

impl Use {
    /// "is using the microphone", or once that is over "used the microphone".
    fn sentence(&self, over: bool) -> String {
        let whose = if self.sensors == [Sensor::Location] { "your" } else { "the" };
        format!("{} {whose} {}", if over { "used" } else { "is using" }, nouns(&self.sensors))
    }

    /// The same app with only the sensors that `keep` says. None without any.
    fn only(&self, keep: impl Fn(&Sensor) -> bool) -> Option<Use> {
        let sensors: Vec<_> = self.sensors.iter().copied().filter(keep).collect();
        (!sensors.is_empty()).then(|| Use { sensors, ..self.clone() })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Ignored {
    /// See [`key`].
    id: String,
    name: String,
    /// What it may use without a word. Anything else it uses is still reported.
    #[serde(default = "every_sensor")]
    sensors: Vec<Sensor>,
}

/// What an app is remembered by: its id without folders that name a version
/// (`app-1.0.9163`), which change with every update.
fn key(app: &AppUse) -> String {
    let versioned = |part: &str| part.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit());
    let id = if app.id.is_empty() { &app.app_name } else { &app.id };
    let (folders, file) = id.split_at(id.rfind('\\').map_or(0, |at| at + 1));
    let folders: String = folders.split_inclusive('\\').filter(|part| !versioned(part)).collect();
    (folders + file).to_lowercase()
}

/// A report turned round: by app instead of by sensor.
fn by_app(state: &PrivacyState) -> Vec<Use> {
    let mut uses: Vec<Use> = Vec::new();
    for (sensor, apps) in [(Sensor::Camera, &state.camera), (Sensor::Mic, &state.mic), (Sensor::Location, &state.location)] {
        for app in apps {
            let key = key(app);
            match uses.iter_mut().find(|u| u.key == key) {
                Some(u) if u.sensors.contains(&sensor) => {}
                Some(u) => u.sensors.push(sensor),
                None => {
                    let name = if app.app_name.trim().is_empty() { "An app" } else { &app.app_name };
                    uses.push(Use { key, name: name.into(), icon: app.icon.clone(), sensors: vec![sensor] });
                }
            }
        }
    }
    uses
}

struct Privacy {
    /// Everyone using something, ignored or not. None until the first report.
    all: Option<Vec<Use>>,
    /// When the current stretch of use began.
    since: f64,
    /// Which app last started using something, what, and when.
    started: Option<(Use, f64)>,
    ignored: Vec<Ignored>,
    file: StateFile,
}

impl Privacy {
    fn empty() -> Privacy {
        Privacy { all: None, since: 0.0, started: None, ignored: Vec::new(), file: StateFile::new(FILE) }
    }

    fn is_ignored(&self, key: &str, sensor: &Sensor) -> bool {
        self.ignored.iter().any(|ignored| ignored.id == key && ignored.sensors.contains(sensor))
    }

    /// Who is using something, without what is ignored.
    fn uses(&self) -> Vec<Use> {
        self.all.iter().flatten().filter_map(|u| u.only(|sensor| !self.is_ignored(&u.key, sensor))).collect()
    }

    /// The other half: what is in use and ignored.
    fn ignored_uses(&self) -> Vec<Use> {
        self.all.iter().flatten().filter_map(|u| u.only(|sensor| self.is_ignored(&u.key, sensor))).collect()
    }

    /// The app that started last, if it has stopped again: it can still be ignored.
    fn ended(&self) -> Option<Use> {
        let (app, _) = self.started.as_ref()?;
        let app = app.only(|sensor| !self.is_ignored(&app.key, sensor))?;
        (!self.uses().iter().any(|u| u.key == app.key)).then_some(app)
    }

    /// Leaves out from now on what this app is using, and nothing else it may use later.
    fn ignore(&mut self, app: &Use) {
        match self.ignored.iter_mut().find(|ignored| ignored.id == app.key) {
            Some(ignored) => ignored.sensors.extend(&app.sensors),
            None => self.ignored.push(Ignored { id: app.key.clone(), name: app.name.clone(), sensors: app.sensors.clone() }),
        }
    }

    fn change(&mut self, state: &PrivacyState, now: f64) {
        let new = by_app(state);
        if self.uses().is_empty() {
            self.since = now;
        }
        if let Some(old) = &self.all {
            let had = |u: &Use, sensor: &Sensor| old.iter().any(|o| o.key == u.key && o.sensors.contains(sensor));
            // shortcut: of two apps that start in the same report the banner names one; the pill
            // counts both. Queue banners if that turns out to happen.
            let mut reported = new.iter().filter_map(|u| u.only(|sensor| !self.is_ignored(&u.key, sensor)));
            let started = reported.find(|u| u.sensors.iter().any(|s| !had(u, s)));
            if let Some(app) = started {
                self.started = Some((app, now));
            }
        }
        self.all = Some(new);
    }

    /// The app the banner is about, what the banner says of it, and since when. One that has
    /// stopped meanwhile keeps its banner, or a use of a moment would be gone before it is read.
    fn starting(&self, now: f64) -> Option<(Use, String, f64)> {
        let (app, at) = self.started.as_ref().filter(|(_, at)| now < at + BANNER)?;
        if let Some(app) = self.uses().into_iter().find(|u| u.key == app.key) {
            let says = app.sentence(false);
            return Some((app, says, *at));
        }
        let app = self.ended()?;
        let says = app.sentence(true);
        Some((app, says, *at))
    }
}

const NAME_MAX: f32 = 220.0;
const ICON_STEP: f32 = 16.0 + 6.0;

/// The pill: the icon of every sensor in use, the first app, and how many more there are.
struct Pill {
    sensors: Vec<Sensor>,
    name: String,
    more: String,
}

fn pill(uses: &[Use]) -> Pill {
    let used = |sensor: &Sensor| uses.iter().any(|u| u.sensors.contains(sensor));
    Pill {
        sensors: [Sensor::Camera, Sensor::Mic, Sensor::Location].into_iter().filter(used).collect(),
        name: uses.first().map_or(String::new(), |u| u.name.clone()),
        more: if uses.len() > 1 { format!("and {} more", uses.len() - 1) } else { String::new() },
    }
}

const HEADING: f32 = 36.0;
const ROW: f32 = 44.0;
const SECTION: f32 = 36.0;

impl Module for Privacy {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        self.ignored = self.file.load(cx.data_dir);
        self.ignored.retain(|ignored| !ignored.sensors.is_empty());
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Privacy]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if let SysEvent::Privacy(state) = event {
            self.change(state, cx.now);
        }
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        if let Some(sensor) = pill(&self.uses()).sensors.first() {
            out.push(Activity::live("use", 10, self.since).accent(sensor.color()).expandable());
        }
        if let Some((app, _, at)) = self.starting(cx.now) {
            out.push(Activity::transient("start", 100, at, at + BANNER).accent(app.sensors[0].color()).banner().expandable());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        match presentation {
            Presentation::Compact => {
                let pill = pill(&self.uses());
                let name = gfx.measure(&pill.name, &THEME.primary(THEME.body)).w.min(NAME_MAX);
                let more = if pill.more.is_empty() { 0.0 } else { 5.0 + gfx.measure(&pill.more, &THEME.secondary(THEME.body)).w };
                size(2.0 * THEME.pad_pill + ICON_STEP * pill.sensors.len() as f32 + 2.0 + name + more, presentation.default_size().h)
            }
            Presentation::Banner => {
                let Some((app, says, _)) = self.starting(cx.now) else { return presentation.default_size() };
                let name = gfx.measure(&app.name, &THEME.primary(THEME.title)).w;
                let rest = gfx.measure(&says, &THEME.secondary(THEME.title)).w;
                size((2.0 * THEME.pad_banner + 28.0 + 12.0 + name + 5.0 + rest).min(440.0), 56.0)
            }
            Presentation::Expanded => {
                let ignored = if self.ignored.is_empty() { 0.0 } else { SECTION + ROW * self.ignored.len() as f32 };
                let content = HEADING + ROW * (self.uses().len() + self.ended().is_some() as usize).max(1) as f32 + ignored;
                size(380.0, (content + 2.0 * THEME.pad_panel).min(480.0))
            }
            Presentation::Minimal => presentation.default_size(),
        }
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        let area = ui.rect();
        match presentation {
            Presentation::Expanded => self.draw_view(ui),
            Presentation::Minimal => {
                if let Some(sensor) = pill(&self.uses()).sensors.first() {
                    ui.icon(area.inset(9.0), sensor.icon(), sensor.color());
                }
            }
            Presentation::Compact => {
                let pill = pill(&self.uses());
                let mut row = area.inset_xy(THEME.pad_pill, 0.0);
                for sensor in &pill.sensors {
                    ui.icon(row.split_left(16.0).0, sensor.icon(), sensor.color());
                    row = row.split_left(ICON_STEP).1;
                }
                let more = ui.measure(&pill.more, &THEME.secondary(THEME.body)).w;
                let (name, more) = row.split_left(2.0).1.split_right(more);
                ui.label_in(more, &pill.more, Align::Right, &THEME.secondary(THEME.body));
                let name = if pill.more.is_empty() { name } else { name.split_right(5.0).0 };
                ui.marquee("name", name, &pill.name, &THEME.primary(THEME.body));
            }
            Presentation::Banner => {
                let Some((app, says, _)) = self.starting(ui.now()) else { return };
                let (icon, text) = area.inset_xy(THEME.pad_banner, 0.0).split_left(28.0);
                ui.icon(icon, app.sensors[0].icon(), app.sensors[0].color());
                // a long name gives way, never what the app is doing
                let rest = ui.measure(&says, &THEME.secondary(THEME.title)).w;
                let (name, rest) = text.split_left(12.0).1.split_right(rest);
                ui.label_in(rest, &says, Align::Right, &THEME.secondary(THEME.title));
                ui.label(name.split_right(5.0).0, &app.name, &THEME.primary(THEME.title));
            }
        }
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::One)
    }

    /// Also the way to the ignored apps while nothing is in use.
    fn draw_tile(&mut self, ui: &mut Ui) {
        let tile = ui.rect();
        if ui.tile("tile", tile).clicked {
            ui.open("");
        }
        let pill = pill(&self.uses());
        let (top, bottom) = tile.inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        let sensor = pill.sensors.first();
        // what is ignored is not reported, but neither is it said that nothing is in use
        let ignored = self.ignored_uses();
        let quiet = ignored.first().filter(|_| sensor.is_none());
        let shown = sensor.or(quiet.map(|app| &app.sensors[0]));
        ui.icon(icon, shown.map_or(META.icon, |s| s.icon()), match (sensor, quiet) {
            (Some(sensor), _) => sensor.color(),
            (None, Some(_)) => THEME.mute,
            (None, None) => THEME.ink,
        });
        let name = name.split_left(8.0).1;
        ui.label(name, META.name, &THEME.primary(THEME.body));
        if quiet.is_some() {
            ui.label_in(name, "Ignored", Align::Right, &THEME.secondary(THEME.small));
        }
        let text = match (sensor, quiet) {
            (Some(_), _) => format!("{} {}", pill.name, pill.more),
            (None, Some(app)) => match ignored.len() {
                1 => format!("{}, {}", app.name, nouns(&app.sensors)),
                n => format!("{} and {} more", app.name, n - 1),
            },
            (None, None) => "Nothing in use".into(),
        };
        ui.label(bottom, text.trim_end(), &THEME.secondary(THEME.small));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        fn app(name: &str) -> AppUse {
            AppUse { app_name: name.into(), id: name.into(), icon: None }
        }
        /// Discord, with an icon of its own.
        fn discord() -> AppUse {
            let pixels = [88, 101, 242, 255].repeat(32 * 32);
            AppUse { icon: crate::image::Image::new(32, 32, pixels).map(Into::into), ..app("Discord") }
        }
        fn send(sim: &mut Sim, mic: Vec<AppUse>, camera: Vec<AppUse>, location: Vec<AppUse>) {
            sim.send(SysEvent::Privacy(PrivacyState { mic, camera, location }));
        }
        vec![
            ("use", |sim| {
                send(sim, vec![app("Discord")], vec![], vec![]);
                sim.run(0.8);
                sim.snap("in use at startup: no banner");
                send(sim, vec![], vec![], vec![]);
                sim.run(0.8);
                sim.snap("nothing in use");
                send(sim, vec![discord()], vec![], vec![]);
                sim.run(0.8);
                sim.snap("Discord starts using the microphone");
                sim.run(4.0);
                sim.snap("and is still at it");
                send(sim, vec![discord(), app("Zoom")], vec![app("Zoom")], vec![]);
                sim.run(0.8);
                sim.snap("Zoom joins with both");
                sim.run(4.0);
                sim.snap("two apps");
                send(sim, vec![], vec![], vec![app("Weather")]);
                sim.run(0.8);
                sim.snap("location");
                sim.run(4.0);
                sim.enable("demo");
                sim.ipc("demo", "start", serde_json::json!({ "key": "a", "title": "Copying" }));
                sim.run(1.0);
                sim.snap("in the bubble");
                sim.ipc("demo", "end", serde_json::json!({ "key": "a" }));
                for (label, title) in crate::sim::scenarios::HOSTILE {
                    send(sim, vec![app(title)], vec![], vec![]);
                    sim.run(0.8);
                    sim.snap(label);
                    sim.run(4.0);
                    sim.snap("in the pill");
                }
            }),
            ("view", |sim| {
                sim.columns = 2;
                send(sim, vec![discord(), app("Zoom")], vec![app("Zoom")], vec![app("A maps app with a name that does not fit in its row")]);
                sim.run(1.0);
                sim.click_pill();
                sim.run(1.0);
                sim.snap("who is using what");
                let state = sim.state();
                let at = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
                sim.click(at("x") + at("w") - 50.0, at("y") + 20.0 + HEADING + ROW / 2.0);
                sim.run(1.0);
                sim.snap("the first one ignored");
                send(sim, vec![], vec![], vec![]);
                sim.run(1.0);
                sim.snap("nothing in use, one ignored");
                send(sim, vec![app("Zoom")], vec![], vec![app("Zoom")]);
                sim.run(1.0);
                sim.snap("the ignored one uses its microphone, and the location, which is news");
                sim.click(at("x") + at("w") - 50.0, at("y") + 20.0 + HEADING + ROW / 2.0);
                sim.run(1.0);
                sim.snap("that ignored too: it is still said who uses what");
            }),
            ("tile", |sim| {
                sim.columns = 2;
                sim.ipc("shell", "home", serde_json::Value::Null);
                sim.run(1.0);
                sim.snap("nothing in use");
                send(sim, vec![discord(), app("Zoom")], vec![], vec![]);
                sim.run(1.0);
                sim.snap("two apps");
                sim.ipc("shell", "close", serde_json::Value::Null);
                sim.run(0.5);
                sim.click_pill();
                sim.run(1.0);
                let state = sim.state();
                let at = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
                for _ in 0..2 {
                    sim.click(at("x") + at("w") - 50.0, at("y") + 20.0 + HEADING + ROW / 2.0);
                    sim.run(1.0);
                }
                sim.ipc("shell", "home", serde_json::Value::Null);
                sim.run(1.0);
                sim.snap("two apps, both ignored");
                send(sim, vec![discord()], vec![], vec![]);
                sim.run(1.0);
                sim.snap("one, ignored");
            }),
            ("moment", |sim| {
                send(sim, vec![], vec![], vec![]);
                send(sim, vec![discord()], vec![], vec![]);
                sim.run(0.3);
                sim.snap("a use of a moment");
                send(sim, vec![], vec![], vec![]);
                sim.run(1.0);
                sim.snap("is over, and can still be read");
                sim.click_pill();
                sim.run(1.0);
                sim.snap("a click on the banner: it can still be ignored");
            }),
        ]
    }
}

impl Privacy {
    fn draw_view(&mut self, ui: &mut Ui) {
        // those that use something now, and the last one that did, which can still be ignored
        let now = self.uses().into_iter().map(|app| (listed(&app.sensors), app));
        let ended = self.ended().map(|app| (format!("Used the {} earlier", nouns(&app.sensors)), app));
        let uses: Vec<(String, Use)> = now.chain(ended).collect();
        let (ignored, busy) = (self.ignored.clone(), self.ignored_uses());
        let body = ui.rect().inset(THEME.pad_panel);
        let (title, list) = body.split_top(HEADING);
        ui.label(Rect { h: 24.0, ..title }, "Privacy", &THEME.primary(THEME.large));
        let used = ROW * uses.len().max(1) as f32;
        let height = used + if ignored.is_empty() { 0.0 } else { SECTION + ROW * ignored.len() as f32 };
        let mut change = false;
        // (the scroll area runs 10 px into the panel's padding, where its thumb then sits)
        ui.scroll("apps", Rect { w: list.w + 10.0, ..list }, height, |ui| {
            let content = Rect { w: list.w, ..ui.rect() };
            if uses.is_empty() {
                let text = match busy.is_empty() {
                    true => "No app is using a camera, microphone or location",
                    false => "Only apps you ignore are using something",
                };
                ui.label(Rect { h: ROW, ..content }, text, &THEME.secondary(THEME.small));
            }
            for (i, row) in rows(content, ROW, uses.len()) {
                let (detail, app) = &uses[i];
                if app_row(ui, ("ignore", &app.key), row, "Ignore", app.icon.as_ref(), &app.name, detail) {
                    self.ignore(app);
                    change = true;
                }
            }
            if ignored.is_empty() {
                return;
            }
            let (heading, rest) = content.split_top(used).1.split_top(SECTION);
            ui.label(heading, "Ignored", &THEME.secondary(THEME.body));
            for (i, row) in rows(rest, ROW, ignored.len()) {
                let app = &ignored[i];
                let detail = match busy.iter().find(|u| u.key == app.id) {
                    Some(now) => format!("Using the {} now", nouns(&now.sensors)),
                    None => listed(&app.sensors),
                };
                if app_row(ui, ("show", &app.id), row, "Show", None, &app.name, &detail) {
                    self.ignored.retain(|other| other.id != app.id);
                    change = true;
                }
            }
        });
        if change {
            self.file.save(ui.cx.data_dir, &self.ignored);
        }
    }
}

/// An app with a button. True when the button was clicked.
fn app_row(ui: &mut Ui, id: impl std::hash::Hash, row: Rect, button: &str, icon: Option<&SharedImage>, name: &str, detail: &str) -> bool {
    let (row, right) = row.split_right(68.0);
    let (glyph, text) = row.split_left(24.0);
    let glyph = Rect::from_center(glyph.center(), size(24.0, 24.0));
    match icon {
        Some(icon) => ui.image(glyph, icon, 6.0),
        None => ui.icon(glyph.inset(3.0), META.icon, THEME.mute),
    }
    let text = text.split_left(12.0).1.split_right(12.0).0;
    let (top, bottom) = text.inset_xy(0.0, 4.0).split_top(18.0);
    ui.label(top, name, &THEME.primary(THEME.body));
    ui.label(bottom, detail, &THEME.secondary(THEME.small));
    ui.button(id, right.inset_xy(0.0, 8.0), button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Env;
    use serde_json::json;

    fn app(name: &str) -> AppUse {
        AppUse { app_name: name.into(), id: format!(r"C:\Apps\{name}\{name}.exe"), icon: None }
    }

    fn mic(names: &[&str]) -> PrivacyState {
        PrivacyState { mic: names.iter().map(|name| app(name)).collect(), ..Default::default() }
    }

    fn send(sim: &mut Sim, state: PrivacyState) -> Vec<(String, String)> {
        sim.send(SysEvent::Privacy(state));
        shown(sim)
    }

    /// (key, kind) of everything on the island.
    fn shown(sim: &mut Sim) -> Vec<(String, String)> {
        let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
        sim.state()["activities"].as_array().unwrap().iter().map(|a| (text(&a["key"]), text(&a["kind"]))).collect()
    }

    fn live() -> (String, String) {
        ("use".into(), "live".into())
    }
    fn banner() -> (String, String) {
        ("start".into(), "transient".into())
    }

    #[test]
    fn use_at_startup_is_live_without_a_banner_and_a_start_has_one() {
        let mut sim = Sim::new().with_modules(&[new]);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [live()]);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [live()], "a repeat is not a start");
        assert_eq!(sim.state()["activities"][0]["priority"], 10);
        let mut sim = Sim::new().with_modules(&[new]);
        assert_eq!(send(&mut sim, mic(&[])), []);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [live(), banner()]);
        assert_eq!(sim.state()["presentation"], "banner");
        sim.run(5.0);
        assert_eq!((sim.state()["presentation"].clone(), sim.update().animating), (json!("compact"), false));
        assert_eq!(send(&mut sim, mic(&["Discord", "Zoom"]))[1], banner(), "another app starts");
        // it stops while the banner is still up: the banner keeps its four seconds
        assert_eq!(send(&mut sim, mic(&["Discord"])), [live(), banner()]);
        sim.run(4.1);
        assert_eq!(shown(&mut sim), [live()]);
        assert_eq!(send(&mut sim, mic(&[])), []);
        assert_eq!(send(&mut sim, mic(&["Discord"])).len(), 2, "a new use is a new start");
    }

    #[test]
    fn an_app_is_named_with_everything_it_uses() {
        let mut privacy = Privacy::empty();
        privacy.change(&PrivacyState { camera: vec![app("Zoom")], ..mic(&["Zoom", "Discord"]) }, 1.0);
        let uses = privacy.uses();
        assert_eq!(uses.len(), 2);
        assert_eq!((uses[0].name.as_str(), uses[0].sentence(false)), ("Zoom", "is using the camera and microphone".to_string()));
        assert_eq!(uses[1].sentence(false), "is using the microphone");
        let nameless = AppUse::default();
        privacy.change(&PrivacyState { location: vec![nameless], ..Default::default() }, 2.0);
        assert_eq!((privacy.uses()[0].name.as_str(), privacy.uses()[0].sentence(false)), ("An app", "is using your location".to_string()));
    }

    #[test]
    fn an_update_of_an_app_does_not_undo_ignoring_it() {
        let id = |path: &str| AppUse { id: path.into(), ..Default::default() };
        let old = key(&id(r"C:\Users\me\Discord\app-1.0.9163\Discord.exe"));
        assert_eq!(old, key(&id(r"C:\Users\me\Discord\app-1.0.9170\Discord.exe")));
        assert_ne!(old, key(&id(r"C:\Temp\app-1.0.9170\Discord.exe")), "the same name elsewhere is another app");
        assert_ne!(key(&id("SpotifyAB.SpotifyMusic_zpd")), key(&id("SpotifyAB.Other_zpd")));
    }

    #[test]
    fn ignored_apps_are_silent_until_they_are_not_ignored_also_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("isle-privacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut sim = Sim::new().with_modules(&[new]).with_env(Env { data_dir: Some(dir.clone()), ..Env::default() });
        send(&mut sim, mic(&["Discord"]));
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "privacy");
        let state = sim.state();
        let at = |side: &str| state["glass"][side].as_f64().unwrap() as f32;
        let button = (at("x") + at("w") - 20.0 - 30.0, at("y") + 20.0 + HEADING + ROW / 2.0);
        sim.click(button.0, button.1);
        sim.run(0.5);
        assert_eq!(shown(&mut sim), []);
        assert_eq!(send(&mut sim, mic(&[])), []);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [], "no banner either");
        assert_eq!(send(&mut sim, mic(&["Discord", "Zoom"])).len(), 2, "others still show");

        sim.restart(10.0);
        send(&mut sim, mic(&[]));
        assert_eq!(send(&mut sim, mic(&["Discord"])), []);
        std::fs::write(dir.join(FILE), "[{\"id\": 4").unwrap();
        sim.restart(10.0);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [live()], "a broken file ignores nobody");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_use_of_a_moment_can_be_read_and_ignored() {
        let mut sim = Sim::new().with_modules(&[new]);
        send(&mut sim, mic(&[]));
        send(&mut sim, mic(&["Discord"]));
        sim.run(0.3);
        assert_eq!(send(&mut sim, mic(&[])), [banner()]);
        sim.run(3.5);
        assert_eq!(sim.state()["presentation"], "banner");
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "privacy");
        first_button(&mut sim);
        assert_eq!(send(&mut sim, mic(&["Discord"])), [], "ignored, though it was over");
        // the sentence is in the past once it is
        let mut privacy = Privacy::empty();
        privacy.change(&mic(&[]), 0.0);
        privacy.change(&mic(&["Discord"]), 1.0);
        assert_eq!(privacy.starting(1.1).map(|(_, says, _)| says).as_deref(), Some("is using the microphone"));
        privacy.change(&mic(&[]), 1.3);
        assert_eq!(privacy.starting(1.4).map(|(_, says, _)| says).as_deref(), Some("used the microphone"));
        assert!(privacy.starting(5.1).is_none());
    }

    /// Clicks the button of the first row of the open view.
    fn first_button(sim: &mut Sim) {
        let state = sim.state();
        let at = |side: &str| state["glass"][side].as_f64().unwrap() as f32;
        sim.click(at("x") + at("w") - 20.0 - 30.0, at("y") + 20.0 + HEADING + ROW / 2.0);
        sim.run(0.5);
    }

    #[test]
    fn ignoring_an_apps_microphone_leaves_its_camera_reported() {
        let mut sim = Sim::new().with_modules(&[new]);
        send(&mut sim, mic(&["Discord"]));
        sim.click_pill();
        sim.run(1.0);
        first_button(&mut sim);
        sim.ipc("shell", "close", serde_json::Value::Null);
        assert_eq!(send(&mut sim, mic(&["Discord"])), []);
        let both = PrivacyState { camera: vec![app("Discord")], ..mic(&["Discord"]) };
        assert_eq!(send(&mut sim, both.clone()), [live(), banner()], "its camera is news");
        // ignored as well, it is one entry with both
        sim.run(5.0);
        sim.click_pill();
        sim.run(1.0);
        first_button(&mut sim);
        assert_eq!(send(&mut sim, both.clone()), []);
        assert_eq!(send(&mut sim, PrivacyState { location: vec![app("Discord")], ..both }), [live(), banner()], "its location still is");
    }

    #[test]
    fn what_an_ignored_app_uses_is_said_quietly() {
        let mut privacy = Privacy::empty();
        privacy.change(&PrivacyState { camera: vec![app("Discord")], ..mic(&["Discord"]) }, 0.0);
        let discord = privacy.uses()[0].clone();
        privacy.ignore(&Use { sensors: vec![Sensor::Mic], ..discord });
        assert_eq!((privacy.uses()[0].sensors.clone(), privacy.ignored_uses()[0].sensors.clone()), (vec![Sensor::Camera], vec![Sensor::Mic]));
        // the tile draws something else for it than for nothing at all, and stays grey
        let tile = |ignored: bool| {
            let dir = std::env::temp_dir().join(format!("isle-privacy-tile-{}-{ignored}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(FILE), json!([{ "id": key(&app("Discord")), "name": "Discord", "sensors": ["mic"] }]).to_string()).unwrap();
            let mut sim = Sim::new().with_modules(&[new]).with_env(Env { data_dir: Some(dir.clone()), ..Env::default() });
            assert_eq!(send(&mut sim, mic(if ignored { &["Discord"] } else { &[] })), []);
            sim.ipc("shell", "home", serde_json::Value::Null);
            sim.run(1.0);
            let _ = std::fs::remove_dir_all(&dir);
            sim.frame().unwrap().rgba.clone()
        };
        let (quiet, nothing) = (tile(true), tile(false));
        assert!(quiet != nothing);
        assert!(quiet.chunks_exact(4).all(|px| px[..3].iter().max().unwrap() - px[..3].iter().min().unwrap() < 40 || px[3] < 200), "no signal color");
    }

    #[test]
    fn an_entry_of_the_old_file_stands_for_every_sensor() {
        let dir = std::env::temp_dir().join(format!("isle-privacy-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), json!([{ "id": key(&app("Discord")), "name": "Discord" }]).to_string()).unwrap();
        let mut sim = Sim::new().with_modules(&[new]).with_env(Env { data_dir: Some(dir.clone()), ..Env::default() });
        send(&mut sim, mic(&[]));
        let all = PrivacyState { camera: vec![app("Discord")], location: vec![app("Discord")], ..mic(&["Discord"]) };
        assert_eq!(send(&mut sim, all), []);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignoring_can_be_undone_while_nothing_is_in_use() {
        let mut privacy = Privacy { ignored: vec![Ignored { id: "x".into(), name: "Discord".into(), sensors: every_sensor() }], ..Privacy::empty() };
        privacy.change(&PrivacyState { mic: vec![AppUse { id: "x".into(), ..Default::default() }], ..Default::default() }, 0.0);
        assert!(privacy.uses().is_empty());
        privacy.ignored.clear();
        assert_eq!(privacy.uses().len(), 1);
        assert_eq!(new().tile(), Some(TileSpan::One), "the way to the view then");
    }
}

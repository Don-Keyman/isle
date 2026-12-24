//! Quick actions: keep awake, dark mode, lock, display off, screenshot.
//!
//! These change something real, so each runs once per click or hotkey and there is no
//! pipe request for them.

use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan};
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::{Capability, Command, SysEvent, ThemeState};
use crate::ui::{Ui, THEME};
use serde_json::Value;

static META: ModuleMeta = ModuleMeta {
    id: "quick",
    name: "Quick actions",
    about: "Keep awake, dark mode, lock, display off and screenshot.",
    icon: Icon::Zap,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Quick::default())
}

const AWAKE_TEXT: &str = "Keeping awake";
/// Any input turns the display back on: this lets the hotkey come up and the mouse come to rest.
const DISPLAY_OFF_DELAY: f64 = 1.0;
/// How long the dark mode hotkey waits for the theme provider.
const THEME_WAIT: f64 = 3.0;

#[derive(Clone, Copy)]
enum Action {
    Awake,
    Dark,
    Lock,
    DisplayOff,
    Screenshot,
}

const ACTIONS: [(Action, Icon, &str); 5] = [
    (Action::Awake, Icon::Coffee, "Keep awake"),
    (Action::Dark, Icon::Moon, "Dark mode"),
    (Action::Lock, Icon::Lock, "Lock"),
    (Action::DisplayOff, Icon::Monitor, "Display off"),
    (Action::Screenshot, Icon::Camera, "Screenshot"),
];

/// Switching dark mode with Home closed. The theme provider both knows the current mode and
/// carries out the change, so it has to run from before the one until after the other.
struct Flip {
    /// What was asked for; None until the provider has reported the current mode.
    target: Option<bool>,
    until: f64,
}

#[derive(Default)]
struct Quick {
    /// Since when the PC is kept awake.
    awake: Option<f64>,
    theme: Option<ThemeState>,
    flip: Option<Flip>,
    display_off_at: Option<f64>,
}

impl Quick {
    fn run(&mut self, action: Action, cx: &mut Cx) {
        match action {
            Action::Awake => {
                self.awake = if self.awake.is_some() { None } else { Some(cx.now) };
                cx.send(Command::KeepAwake(self.awake.is_some()));
            }
            Action::Dark => match self.theme {
                _ if self.flip.is_some() => {}
                Some(theme) if cx.home_open => cx.send(Command::SetDarkMode(!theme.dark_apps)),
                _ => {
                    let until = cx.now + THEME_WAIT;
                    self.flip = Some(Flip { target: None, until });
                    cx.wake_at(until);
                }
            },
            Action::Lock => cx.send(Command::LockWorkstation),
            Action::DisplayOff => {
                let at = cx.now + DISPLAY_OFF_DELAY;
                self.display_off_at = Some(at);
                cx.wake_at(at);
            }
            Action::Screenshot => cx.send(Command::OpenUri("ms-screenclip:".into())),
        }
    }
}

impl Module for Quick {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn stop(&mut self, cx: &mut Cx) {
        if self.awake.is_some() {
            cx.send(Command::KeepAwake(false));
        }
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        if cx.home_open || self.flip.is_some() { vec![Capability::Theme] } else { Vec::new() }
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Theme(theme) => {
                self.theme = Some(*theme);
                match self.flip.as_mut() {
                    Some(Flip { target: Some(dark), .. }) if theme.dark_apps == *dark && theme.dark_system == *dark => self.flip = None,
                    Some(Flip { target: target @ None, .. }) => {
                        *target = Some(!theme.dark_apps);
                        cx.send(Command::SetDarkMode(!theme.dark_apps));
                    }
                    _ => {}
                }
            }
            SysEvent::Hotkey(id) => match id.as_str() {
                "quick.awake" => self.run(Action::Awake, cx),
                "quick.dark" => self.run(Action::Dark, cx),
                "quick.lock" => self.run(Action::Lock, cx),
                "quick.display" => self.run(Action::DisplayOff, cx),
                "quick.screenshot" => self.run(Action::Screenshot, cx),
                _ => {}
            },
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx) {
        if self.display_off_at.take_if(|at| *at <= cx.now).is_some() {
            cx.send(Command::DisplayOff);
        }
        self.flip.take_if(|flip| flip.until <= cx.now);
        let ahead = [self.display_off_at, self.flip.as_ref().map(|flip| flip.until)];
        ahead.into_iter().flatten().for_each(|at| cx.wake_at(at));
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some(since) = self.awake {
            out.push(Activity::live("awake", 5, since));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        if presentation != Presentation::Compact {
            return presentation.default_size();
        }
        let text = gfx.measure(AWAKE_TEXT, &THEME.primary(THEME.body)).w;
        size(2.0 * THEME.pad_pill + 16.0 + 8.0 + text, presentation.default_size().h)
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation == Presentation::Minimal {
            return ui.icon(ui.rect().inset(9.0), Icon::Coffee, THEME.ink);
        }
        let (icon, text) = ui.rect().inset_xy(THEME.pad_pill, 0.0).split_left(16.0);
        ui.icon(icon, Icon::Coffee, THEME.ink);
        ui.label(Rect { x: text.x + 8.0, w: text.w - 8.0, ..text }, AWAKE_TEXT, &THEME.primary(THEME.body));
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(TileSpan::Two)
    }

    /// Five tiles side by side. The two that are switches carry their icon on a disc, lit when on.
    fn draw_tile(&mut self, ui: &mut Ui) {
        const GAP: f32 = TileSpan::GAP;
        let row = ui.rect();
        let width = (row.w - GAP * (ACTIONS.len() - 1) as f32) / ACTIONS.len() as f32;
        for (i, (action, icon, label)) in ACTIONS.into_iter().enumerate() {
            let tile = Rect { x: row.x + (width + GAP) * i as f32, w: width, ..row };
            let clicked = ui.tile(i, tile).clicked;
            let on = match action {
                Action::Awake => Some(self.awake.is_some()),
                Action::Dark => Some(self.theme.is_some_and(|theme| theme.dark_apps)),
                _ => None,
            };
            let (top, bottom) = tile.inset_xy(0.0, 13.0).split_top(32.0);
            let color = match on {
                Some(on) => {
                    ui.canvas().fill_circle(top.center(), 16.0, if on { THEME.ink } else { THEME.track });
                    if on { crate::color::Color::BLACK } else { THEME.ink }
                }
                None => THEME.ink,
            };
            ui.icon(Rect::from_center(top.center(), size(18.0, 18.0)), icon, color);
            ui.label_in(bottom.split_bottom(14.0).1.inset_xy(2.0, 0.0), label, Align::Center, &THEME.secondary(THEME.caption));
            if clicked {
                self.run(action, &mut ui.cx);
                if on.is_none() {
                    ui.close(); // Home would only be in the picture, or in the way
                }
            }
        }
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("awake", "Keep awake on or off"),
            ("dark", "Dark mode on or off"),
            ("lock", "Lock"),
            ("display", "Turn the display off"),
            ("screenshot", "Take a screenshot"),
        ]
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("tiles", tiles_scenario), ("awake", awake_scenario)]
    }
}

fn theme(dark: bool) -> SysEvent {
    SysEvent::Theme(ThemeState { dark_apps: dark, dark_system: dark, accent: THEME.sky })
}

fn tiles_scenario(sim: &mut Sim) {
    *sim = Sim::new().with_modules(&[new]); // alone: on the full Home this tile is partly below the fold
    sim.columns = 3;
    sim.ipc("shell", "home", Value::Null);
    sim.send(theme(false));
    sim.run(0.8);
    sim.snap("nothing on");
    let middle = sim.tile_center("quick").expect("the tile");
    let at = |i: f32| (middle.x + 78.4 * (i - 2.0), middle.y);
    sim.click(at(0.0).0, at(0.0).1);
    sim.send(theme(true));
    sim.move_to(at(3.0).0, at(3.0).1);
    sim.run(0.5);
    sim.snap("awake and dark, pointer on display off");
}

fn awake_scenario(sim: &mut Sim) {
    sim.run(0.5);
    sim.snap("before");
    sim.send(SysEvent::Hotkey("quick.awake".into()));
    sim.run(0.8);
    sim.snap("kept awake");
    sim.enable("demo");
    sim.ipc("demo", "start", serde_json::json!({ "key": "a", "title": "Copying", "progress": 0.4 }));
    sim.run(1.0);
    sim.snap("in the bubble");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn island() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn hotkey(sim: &mut Sim, action: &str) -> Vec<Command> {
        sim.commands();
        sim.send(SysEvent::Hotkey(format!("quick.{action}")));
        sim.commands()
    }

    /// Opens Home and clicks the tile at this index.
    fn click(sim: &mut Sim, index: f32) -> Vec<Command> {
        sim.ipc("shell", "home", Value::Null);
        sim.run(1.0);
        sim.commands();
        let middle = sim.tile_center("quick").expect("the tile");
        sim.click(middle.x + 78.4 * (index - 2.0), middle.y);
        sim.commands()
    }

    #[test]
    fn keep_awake_goes_both_ways_and_ends_with_the_module() {
        let mut sim = island();
        assert_eq!(click(&mut sim, 0.0), [Command::KeepAwake(true)]);
        sim.ipc("shell", "close", Value::Null);
        sim.run(1.0);
        assert_eq!(sim.state()["owner"], json!({ "module": "quick", "key": "awake" }));
        assert_eq!(sim.state()["activities"][0]["priority"], 5);
        assert!(!sim.update().animating);
        assert_eq!(hotkey(&mut sim, "awake"), [Command::KeepAwake(false)]);
        assert_eq!(sim.state()["owner"], Value::Null);

        let switch_off = |sim: &mut Sim| {
            sim.commands();
            sim.ipc("shell", "module.enable", json!({ "id": "quick", "enabled": false }));
            sim.commands().into_iter().filter(|c| matches!(c, Command::KeepAwake(_))).collect::<Vec<_>>()
        };
        assert_eq!(switch_off(&mut sim), [], "nothing to undo");
        sim.enable("quick");
        hotkey(&mut sim, "awake");
        assert_eq!(switch_off(&mut sim), [Command::KeepAwake(false)]);
    }

    #[test]
    fn dark_mode_follows_the_theme_while_home_is_open() {
        let mut sim = island();
        assert_eq!(sim.app().needs(), [Capability::Presence]);
        sim.ipc("shell", "home", Value::Null);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Theme]);
        sim.send(theme(true));
        assert_eq!(click(&mut sim, 1.0), [Command::SetDarkMode(false)]);
        sim.send(theme(false));
        assert_eq!(click(&mut sim, 1.0), [Command::SetDarkMode(true)]);
        sim.ipc("shell", "close", Value::Null);
        assert_eq!(sim.app().needs(), [Capability::Presence]);
    }

    #[test]
    fn the_dark_mode_hotkey_runs_the_theme_provider_until_it_is_done() {
        let mut sim = island();
        assert_eq!(hotkey(&mut sim, "dark"), []);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Theme]);
        sim.send(theme(true)); // the provider's first report
        assert_eq!(sim.commands(), [Command::SetDarkMode(false)]);
        assert_eq!(hotkey(&mut sim, "dark"), [], "one at a time");
        // the two values change one after the other; the provider must not be stopped in between
        sim.send(SysEvent::Theme(ThemeState { dark_apps: false, dark_system: true, accent: THEME.sky }));
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Theme]);
        sim.send(theme(false));
        assert_eq!(sim.commands(), []);
        assert_eq!(sim.app().needs(), [Capability::Presence]);

        // a provider that never answers is let go
        hotkey(&mut sim, "dark");
        sim.run(3.1);
        assert_eq!(sim.app().needs(), [Capability::Presence]);
        assert_eq!(sim.commands(), []);
    }

    #[test]
    fn one_shots_run_once_for_a_click_or_a_hotkey() {
        let screenshot = || Command::OpenUri("ms-screenclip:".into());
        let mut sim = island();
        assert_eq!(click(&mut sim, 2.0), [Command::LockWorkstation]);
        sim.run(1.0);
        assert_eq!(sim.state()["view"], Value::Null, "Home makes way");
        assert_eq!(click(&mut sim, 4.0), [screenshot()]);
        assert_eq!(hotkey(&mut sim, "lock"), [Command::LockWorkstation]);
        assert_eq!(hotkey(&mut sim, "screenshot"), [screenshot()]);
        assert_eq!(hotkey(&mut sim, "nonsense"), []);
        sim.run(5.0);
        assert_eq!(sim.commands(), []);
    }

    #[test]
    fn the_display_goes_off_after_the_hand_is_still() {
        let mut sim = island();
        assert_eq!(click(&mut sim, 3.0), []);
        sim.run(0.8);
        assert_eq!(sim.commands(), []);
        sim.run(0.4);
        assert_eq!(sim.commands(), [Command::DisplayOff]);
        assert_eq!(hotkey(&mut sim, "display"), []);
        sim.run(5.0);
        assert_eq!(sim.commands(), [Command::DisplayOff], "once");
    }
}

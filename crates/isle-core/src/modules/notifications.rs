//! Notifications: other apps' toasts as banners (needs a one-time Windows consent).
//!
//! Notifications are private: their text lives in memory only, and never in a log or an activity key.

use super::{Activity, Cx, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::geom::{size, Rect, Size};
use crate::gfx::{Align, Gfx, Icon};
use crate::image::Image;
use crate::sim::scenarios::HOSTILE;
use crate::sim::Sim;
use crate::sys::{AccessState, Capability, Command, PresenceState, SysEvent, ToastInfo};
use crate::ui::{Ui, THEME};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;

static META: ModuleMeta = ModuleMeta {
    id: "notifications",
    name: "Notifications",
    about: "Notifications from other apps.",
    icon: Icon::Bell,
    default_enabled: false,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Notifications::default())
}

const BANNER_SECS: f64 = 5.0;
/// Waiting toasts beyond this drop the oldest, so a burst does not hold the pill for minutes.
const MAX_WAITING: usize = 5;
const ICON: f32 = 28.0;
/// Between the icon and the text.
const GAP: f32 = 12.0;
const MAX_WIDTH: f32 = 440.0;
/// Above and below the text: with all four lines the banner is as high as banners get.
const PAD_Y: f32 = 15.0;
const NOTIFICATION_SETTINGS: &str = "ms-settings:privacy-notifications";

#[derive(Default)]
struct Notifications {
    /// None until the provider has said.
    access: Option<AccessState>,
    /// The toast in the banner and when it went up.
    showing: Option<(ToastInfo, f64)>,
    waiting: VecDeque<ToastInfo>,
    presence: PresenceState,
}

fn key(toast: &ToastInfo) -> String {
    format!("toast-{}", toast.id)
}

/// The small line above the title, and the title. The title is never empty.
fn head(toast: &ToastInfo) -> (&str, &str) {
    match (toast.app_name.trim(), toast.title.trim()) {
        ("", "") => ("", "New notification"),
        (app, "") => ("", app),
        (app, title) => (app, title),
    }
}

/// The size of the body as drawn: up to two lines.
fn body_size(toast: &ToastInfo, gfx: &mut Gfx, width: f32) -> Size {
    if toast.body.trim().is_empty() {
        return Size::default();
    }
    gfx.measure_wrapped(&toast.body, &THEME.secondary(THEME.small), width, 2)
}

impl Notifications {
    /// The island is off screen (as the island itself decides it). `cx.visible` will not do:
    /// it is also false when an idle island hides, and then a banner brings it back.
    fn covered(&self, cx: &Cx) -> bool {
        let p = &self.presence;
        p.locked || (cx.config.behavior.hide_in_fullscreen && (p.fullscreen || p.exclusive))
    }

    /// Takes down a banner whose time is up and puts up the next one.
    fn advance(&mut self, cx: &mut Cx) {
        if self.covered(cx) {
            self.waiting.clear(); // stale by the time the island is back; Windows keeps them in its own list
        }
        if self.showing.as_ref().is_some_and(|(_, at)| at + BANNER_SECS <= cx.now) {
            self.showing = None;
        }
        if self.showing.is_none() {
            self.showing = self.waiting.pop_front().map(|toast| (toast, cx.now));
        }
        if let Some((_, at)) = &self.showing {
            cx.wake_at(at + BANNER_SECS);
        }
    }
}

impl Module for Notifications {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Notifications]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::NotificationAccess(access) => self.access = Some(*access),
            SysEvent::Presence(presence) => self.presence = presence.clone(),
            SysEvent::Notification(toast) => {
                self.waiting.push_back(toast.clone());
                if self.waiting.len() > MAX_WAITING {
                    self.waiting.pop_front();
                }
            }
            // read or dismissed in Windows
            SysEvent::NotificationRemoved(id) => {
                self.waiting.retain(|toast| toast.id != *id);
                self.showing.take_if(|(toast, _)| toast.id == *id);
            }
            _ => return,
        }
        self.advance(cx);
    }

    fn tick(&mut self, cx: &mut Cx) {
        self.advance(cx);
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((toast, at)) = &self.showing {
            out.push(Activity::transient(key(toast), 110, *at, at + BANNER_SECS).banner());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        let (Presentation::Banner, Some((toast, _))) = (presentation, &self.showing) else {
            return presentation.default_size();
        };
        let around = 2.0 * THEME.pad_banner + ICON + GAP;
        let (app, title) = head(toast);
        let (small, large) = (THEME.secondary(THEME.caption), THEME.primary(THEME.title));
        let body = body_size(toast, gfx, MAX_WIDTH - around);
        let text = gfx.measure(app, &small).w.max(gfx.measure(title, &large).w).max(body.w).ceil() + 1.0;
        let app_height = if app.is_empty() { 0.0 } else { small.line_height() };
        size((around + text).min(MAX_WIDTH), 2.0 * PAD_Y + app_height + large.line_height() + body.h)
    }

    fn draw(&mut self, key_drawn: &str, presentation: Presentation, ui: &mut Ui) {
        let Some((toast, _)) = self.showing.as_ref().filter(|(toast, _)| key(toast) == key_drawn) else { return };
        if presentation != Presentation::Banner {
            return;
        }
        let (icon, text) = ui.rect().inset_xy(THEME.pad_banner, 0.0).split_left(ICON);
        let icon = Rect::from_center(icon.center(), size(ICON, ICON));
        match &toast.icon {
            Some(image) => ui.image(icon, image, 6.0),
            None => ui.icon(icon.inset(3.0), Icon::Bell, THEME.ink),
        }
        let text = Rect { x: text.x + GAP, w: text.w - GAP, ..text };
        let (app, title) = head(toast);
        let (small, large) = (THEME.secondary(THEME.caption), THEME.primary(THEME.title));
        let body = body_size(toast, ui.canvas().gfx(), text.w);
        let app_height = if app.is_empty() { 0.0 } else { small.line_height() };
        // centered as a block, for the short ones that the island's least height makes roomier
        let height = app_height + large.line_height() + body.h;
        let block = Rect { y: text.y + ((text.h - height) / 2.0).round(), h: height, ..text };
        let (first, rest) = block.split_top(app_height);
        let (second, third) = rest.split_top(large.line_height());
        if !app.is_empty() {
            ui.label(first, app, &small);
        }
        ui.label(second, title, &large);
        if body.h > 0.0 {
            ui.canvas().text_wrapped(&toast.body, third, Align::Left, 2, &THEME.secondary(THEME.small));
        }
    }

    /// A click puts the banner away. (Windows still lists the notification: nothing is dismissed there.)
    fn click(&mut self, _key: &str, cx: &mut Cx) -> bool {
        self.showing = None;
        self.advance(cx);
        true
    }

    fn tile(&self) -> Option<TileSpan> {
        Some(match self.access {
            Some(AccessState::Allowed) | None => TileSpan::One,
            Some(AccessState::Unknown | AccessState::Denied) => TileSpan::Two, // room for the button
        })
    }

    fn draw_tile(&mut self, ui: &mut Ui) {
        let rect = ui.rect();
        ui.canvas().fill_rrect(rect, THEME.radius, THEME.tile);
        let mut text = rect.inset(12.0);
        let state = match self.access {
            None => "Checking access",
            Some(AccessState::Allowed) => "Access allowed",
            Some(AccessState::Unknown) => "Needs your permission",
            Some(AccessState::Denied) => "Blocked by Windows",
        };
        if let Some(access @ (AccessState::Unknown | AccessState::Denied)) = self.access {
            let (left, right) = text.split_right(144.0);
            let button = Rect::from_center(right.center(), size(right.w, 36.0));
            text = Rect { w: left.w - GAP, ..left };
            // Windows asks only once. After a no, or a policy, only its settings can change the answer.
            let (label, command) = if access == AccessState::Unknown {
                ("Allow in Windows", Command::RequestNotificationAccess)
            } else {
                ("Open settings", Command::OpenUri(NOTIFICATION_SETTINGS.into()))
            };
            if ui.button("access", button, label) {
                ui.send(command);
            }
        }
        let (top, bottom) = text.split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, Icon::Bell, THEME.ink);
        ui.label(Rect { x: name.x + 8.0, w: name.w - 8.0, ..name }, "Notifications", &THEME.primary(THEME.body));
        ui.label(bottom, state, &THEME.secondary(THEME.small));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("banner", banner_scenario), ("hostile", hostile_scenario), ("access", access_scenario)]
    }
}

// ---- scenarios (every notification is made up) ----

fn toast(id: u32, app: &str, title: &str, body: &str) -> ToastInfo {
    ToastInfo { id, app_name: app.into(), title: title.into(), body: body.into(), icon: None }
}

fn banner_scenario(sim: &mut Sim) {
    sim.columns = 3;
    sim.enable("notifications");
    sim.send(SysEvent::NotificationAccess(AccessState::Allowed));
    let icon = Image::new(1, 1, vec![76, 110, 245, 255]).map(Arc::new);
    let long = "The parcel was left with the neighbor at number 12. Please bring the card and some identification when you collect it, any day before six.";
    let toasts = [
        ToastInfo { icon: icon.clone(), ..toast(1, "Mail", "Dana Whitfield", long) },
        ToastInfo { icon, ..toast(2, "Chat", "Sam", "See you at eight") },
        toast(3, "Backup", "Backup finished", ""),
        toast(4, "", "No app name", "Only a title and a body"),
        toast(5, "Weather", "", ""),
        toast(6, "", "", ""),
    ];
    sim.send(SysEvent::Notification(toasts[0].clone()));
    sim.sequence("the first of two", 0.6, 3);
    sim.send(SysEvent::Notification(toasts[1].clone()));
    sim.run(4.0);
    sim.snap("the second waits");
    sim.run(1.0);
    sim.snap("and follows");
    sim.run(5.5);
    sim.snap("then the clock");
    for (toast, label) in toasts[2..].iter().zip(["no body", "no app name", "only an app name", "nothing at all"]) {
        sim.send(SysEvent::Notification(toast.clone()));
        sim.run(1.0);
        sim.snap(label);
        sim.run(5.0);
    }
}

fn hostile_scenario(sim: &mut Sim) {
    sim.columns = 2;
    sim.enable("notifications");
    for (id, (label, text)) in HOSTILE.iter().enumerate() {
        sim.send(SysEvent::Notification(toast(id as u32, text, text, text)));
        sim.run(1.0);
        sim.snap(label);
        sim.run(5.0);
    }
}

fn access_scenario(sim: &mut Sim) {
    *sim = Sim::new().with_modules(&[new]); // alone: on the full Home this tile is partly below the fold
    sim.columns = 2;
    sim.enable("notifications");
    let states = [
        (None, "not known yet"),
        (Some(AccessState::Unknown), "not asked yet"),
        (Some(AccessState::Denied), "denied"),
        (Some(AccessState::Allowed), "allowed"),
    ];
    for (access, label) in states {
        if let Some(access) = access {
            sim.send(SysEvent::NotificationAccess(access));
        }
        sim.ipc("shell", "home", Value::Null);
        sim.run(0.8);
        sim.snap(label);
        sim.ipc("shell", "close", Value::Null);
        sim.run(0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn island() -> Sim {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.enable("notifications");
        sim
    }

    fn arrive(sim: &mut Sim, id: u32) {
        sim.send(SysEvent::Notification(toast(id, "Mail", "Title", "private words")));
    }

    fn shown(sim: &mut Sim) -> Value {
        sim.state()["owner"]["key"].clone()
    }

    #[test]
    fn a_second_toast_shows_after_the_first() {
        let mut sim = island();
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Notifications]);
        arrive(&mut sim, 1);
        assert_eq!(sim.state()["presentation"], "banner");
        assert!(!sim.state().to_string().contains("private"), "the pipe does not tell what it says");
        sim.run(2.0);
        arrive(&mut sim, 2);
        sim.run(2.9);
        assert_eq!(shown(&mut sim), "toast-1");
        sim.run(0.2);
        assert_eq!(shown(&mut sim), "toast-2");
        sim.run(4.7);
        assert_eq!(shown(&mut sim), "toast-2", "with five seconds of its own");
        sim.run(1.5);
        assert_eq!(shown(&mut sim), Value::Null);
        assert!(!sim.update().animating);
    }

    #[test]
    fn a_burst_keeps_the_newest() {
        let mut sim = island();
        (1..=20).for_each(|id| arrive(&mut sim, id));
        assert_eq!(shown(&mut sim), "toast-1");
        for id in 16..=20 {
            sim.advance(5.0);
            assert_eq!(shown(&mut sim), format!("toast-{id}"));
        }
        sim.advance(5.0);
        assert_eq!(shown(&mut sim), Value::Null);
    }

    #[test]
    fn removed_and_clicked_toasts_make_way() {
        let mut sim = island();
        (1..=4).for_each(|id| arrive(&mut sim, id));
        sim.send(SysEvent::NotificationRemoved(2));
        assert_eq!(shown(&mut sim), "toast-1");
        sim.send(SysEvent::NotificationRemoved(1));
        assert_eq!(shown(&mut sim), "toast-3");
        sim.run(0.5);
        sim.commands();
        sim.click_pill();
        assert_eq!(shown(&mut sim), "toast-4");
        assert_eq!(sim.commands(), [], "a click dismisses nothing in Windows");
    }

    #[test]
    fn toasts_that_arrive_during_a_game_do_not_queue_up() {
        let mut sim = island();
        let cover = |sim: &mut Sim, fullscreen| sim.send(SysEvent::Presence(PresenceState { fullscreen, ..Default::default() }));
        cover(&mut sim, true);
        (1..=3).for_each(|id| arrive(&mut sim, id));
        cover(&mut sim, false);
        assert_eq!(shown(&mut sim), Value::Null);
        // but an island that only hides while idle comes back for one
        sim.ipc("shell", "config.set", json!({ "path": "appearance.idle", "value": "hidden" }));
        sim.run(1.0);
        assert_eq!(sim.state()["visible"], false);
        arrive(&mut sim, 4);
        assert_eq!(shown(&mut sim), "toast-4");
    }

    #[test]
    fn access_is_requested_only_by_a_click_on_the_button() {
        let click_button = |access| {
            let mut sim = island();
            sim.send(SysEvent::NotificationAccess(access));
            arrive(&mut sim, 1);
            sim.run(6.0);
            sim.ipc("shell", "home", Value::Null);
            sim.run(1.0);
            let middle = sim.tile_center("notifications").expect("the tile");
            let span = if access == AccessState::Allowed { TileSpan::One } else { TileSpan::Two }; // (room for the button)
            let (x, y) = (middle.x - span.size().w / 2.0, middle.y - 40.0);
            sim.click(x + 40.0, y + 40.0); // the text beside the button
            let asked = |commands: &[Command]| {
                commands.iter().any(|c| matches!(c, Command::RequestNotificationAccess | Command::OpenUri(_)))
            };
            assert!(!asked(&sim.commands()), "nothing is asked on its own");
            sim.click(x + 300.0, y + 40.0);
            sim.commands()
        };
        assert_eq!(click_button(AccessState::Unknown), [Command::RequestNotificationAccess]);
        assert_eq!(click_button(AccessState::Denied), [Command::OpenUri(NOTIFICATION_SETTINGS.into())]);
        assert_eq!(click_button(AccessState::Allowed), []);
    }
}

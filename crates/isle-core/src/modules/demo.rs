//! Demo: scripted activities, for tests and for showing the island before real modules
//! exist. Off by default and not listed in Settings (Home lists nothing: it shows tiles,
//! and the demo has one only when asked, see `tile` below). Everything comes over IPC:
//!
//!   isle call shell module.enable {"id":"demo","enabled":true}
//!   isle call demo start {"key":"a","title":"Copying","progress":0.4,"accent":"#4CC2FF"}
//!   isle call demo start {"key":"b","kind":"transient","form":"banner","title":"Done","seconds":3}
//!   isle call demo update {"key":"a","progress":0.9}
//!   isle call demo end {"key":"a"}
//!
//! `start` takes: key, title, kind (live | transient), seconds (how long a transient
//! shows, default 2.5), form (compact | banner), priority (default 50), progress (0..=1),
//! busy, accent (#RRGGBB), icon (a Lucide name), expandable. `update` takes the same and
//! changes what it is given. Its expanded view doubles as a page of every widget.
//! `isle call demo tile {"span":1}` gives it a tile on Home (2 = both columns, 0 = none).

use super::{Activity, Cx, Form, Kind, Module, ModuleMeta, Presentation, TileSpan, TILE_HEAD};
use crate::color::Color;
use crate::geom::{size, Rect, Size};
use crate::gfx::{Gfx, Icon};
use crate::ipc::Response;
use crate::ui::{Ui, THEME};
use serde_json::Value;

static META: ModuleMeta = ModuleMeta {
    id: "demo",
    name: "Demo",
    about: "Scripted activities for tests.",
    icon: Icon::Sparkles,
    default_enabled: false,
    hidden: true,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Demo::default())
}

struct Item {
    activity: Activity,
    title: String,
    icon: Icon,
    /// The widgets of the expanded view work on these.
    choice: usize,
    on: bool,
}

#[derive(Default)]
struct Demo {
    items: Vec<Item>,
    tile: Option<TileSpan>,
    /// What the slider in the tile is set to.
    level: f32,
}

/// Longest title the pill shows without scrolling it.
const TITLE_MAX: f32 = 220.0;

impl Demo {
    fn item(&mut self, key: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|item| item.activity.key == key)
    }

    /// Changes what `args` names. Err says which argument is wrong.
    fn apply(item: &mut Item, args: &Value, now: f64) -> Result<(), String> {
        let a = &mut item.activity;
        if let Some(title) = args.get("title") {
            item.title = title.as_str().ok_or("title must be text")?.into();
        }
        if let Some(progress) = args.get("progress") {
            a.progress = match progress {
                Value::Null => None,
                number => Some(number.as_f64().ok_or("progress must be a number")? as f32),
            };
        }
        if let Some(busy) = args.get("busy") {
            a.busy = busy.as_bool().ok_or("busy must be true or false")?;
        }
        if let Some(priority) = args.get("priority") {
            a.priority = priority.as_u64().filter(|p| *p <= 255).ok_or("priority must be 0 to 255")? as u8;
        }
        if let Some(accent) = args.get("accent") {
            a.accent = accent.as_str().and_then(Color::parse).ok_or("accent must be a color like #4CC2FF")?;
        }
        if let Some(icon) = args.get("icon") {
            item.icon = icon.as_str().and_then(Icon::from_name).ok_or("icon must be a Lucide icon name")?;
        }
        if let Some(expandable) = args.get("expandable") {
            a.expandable = expandable.as_bool().ok_or("expandable must be true or false")?;
        }
        if let Some(form) = args.get("form") {
            a.form = match form.as_str() {
                Some("compact") => Form::Compact,
                Some("banner") => Form::Banner,
                _ => return Err("form must be compact or banner".into()),
            };
        }
        let seconds = match args.get("seconds") {
            Some(seconds) => Some(seconds.as_f64().filter(|s| *s > 0.0).ok_or("seconds must be a positive number")?),
            None => None,
        };
        match (args.get("kind").map(Value::as_str), seconds) {
            (Some(Some("live")), _) => a.kind = Kind::Live,
            // a transient that is updated shows again, from now
            (Some(Some("transient")), _) | (None, Some(_)) => {
                a.since = now;
                a.kind = Kind::Transient { until: now + seconds.unwrap_or(2.5) };
            }
            (Some(_), _) => return Err("kind must be live or transient".into()),
            (None, None) => {}
        }
        Ok(())
    }
}

impl Module for Demo {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        out.extend(self.items.iter().map(|item| item.activity.clone()));
    }

    fn tile(&self) -> Option<TileSpan> {
        self.tile
    }

    /// A tile with a control inside: the fill is drawn plainly, the slider takes its
    /// presses first, and a click anywhere else on the tile opens the view.
    fn draw_tile(&mut self, ui: &mut Ui) {
        let rect = ui.rect();
        let fill = if ui.hovered(rect) { THEME.tile_hover } else { THEME.tile };
        ui.canvas().fill_rrect(rect, THEME.radius, fill);
        let (top, bottom) = rect.inset(12.0).split_top(TILE_HEAD);
        let (icon, name) = top.split_left(18.0);
        ui.icon(icon, Icon::Sparkles, THEME.ink);
        ui.label(Rect { x: name.x + 8.0, w: name.w - 8.0, ..name }, "Demo", &THEME.primary(THEME.body));
        ui.slider("level", bottom, &mut self.level);
        if ui.interact("open", rect).clicked {
            ui.open("");
        }
    }

    fn ipc(&mut self, cmd: &str, args: &Value, cx: &mut Cx) -> Option<Response> {
        if cmd == "tile" {
            self.tile = match args.get("span").and_then(Value::as_u64) {
                Some(0) => None,
                Some(1) => Some(TileSpan::One),
                Some(2) => Some(TileSpan::Two),
                _ => return Some(Response::err("span must be 0, 1 or 2")),
            };
            return Some(Response::ok());
        }
        let Some(key) = args.get("key").and_then(Value::as_str) else {
            return matches!(cmd, "start" | "update" | "end").then(|| Response::err("key is missing"));
        };
        // transients that are over are forgotten here, the next time anything is asked
        self.items.retain(|item| !matches!(item.activity.kind, Kind::Transient { until } if until <= cx.now));
        Some(match cmd {
            "start" => {
                let activity = Activity::live(key, 50, cx.now).accent(THEME.sky);
                let mut item = Item { activity, title: String::new(), icon: Icon::Sparkles, choice: 0, on: false };
                if let Err(why) = Demo::apply(&mut item, args, cx.now) {
                    return Some(Response::err(why));
                }
                self.items.retain(|item| item.activity.key != key);
                self.items.push(item);
                Response::ok()
            }
            "update" => match self.item(key).map(|item| Demo::apply(item, args, cx.now)) {
                Some(Ok(())) => Response::ok(),
                Some(Err(why)) => Response::err(why),
                None => Response::err(format!("no activity with the key {key}")),
            },
            "end" => {
                let before = self.items.len();
                self.items.retain(|item| item.activity.key != key);
                if self.items.len() < before {
                    Response::ok()
                } else {
                    Response::err(format!("no activity with the key {key}"))
                }
            }
            _ => return None,
        })
    }

    fn measure(&self, key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        let Some(item) = self.items.iter().find(|item| item.activity.key == key) else {
            return presentation.default_size();
        };
        match presentation {
            Presentation::Compact => {
                let title = gfx.measure(&item.title, &THEME.primary(THEME.body)).w.min(TITLE_MAX);
                let percent = if item.activity.progress.is_some() { 46.0 } else { 0.0 };
                size(THEME.pad_pill + 16.0 + 8.0 + title + percent + THEME.pad_pill, 34.0)
            }
            Presentation::Banner => size(340.0, 68.0),
            Presentation::Expanded => size(360.0, 252.0),
            Presentation::Minimal => presentation.default_size(),
        }
    }

    fn draw(&mut self, key: &str, presentation: Presentation, ui: &mut Ui) {
        let Some(at) = self.items.iter().position(|item| item.activity.key == key) else {
            // opened from the tile, or the view outlived its activity
            let message = if key.is_empty() { "Opened from the tile" } else { "This activity has ended" };
            let top = ui.rect().inset(THEME.pad_panel).split_top(28.0).0;
            ui.label(top, message, &THEME.secondary(THEME.body));
            return;
        };
        let item = &mut self.items[at];
        let accent = item.activity.accent;
        let rect = ui.rect();
        match presentation {
            Presentation::Compact => {
                let row = rect.inset_xy(THEME.pad_pill, 0.0);
                let (icon, row) = row.split_left(16.0);
                ui.icon(icon, item.icon, accent);
                let row = Rect { x: row.x + 8.0, w: row.w - 8.0, ..row };
                let row = match item.activity.progress {
                    Some(progress) => {
                        let (row, percent) = row.split_right(46.0);
                        let text = format!("{:.0}%", progress.clamp(0.0, 1.0) * 100.0);
                        ui.label_in(percent, &text, crate::gfx::Align::Right, &THEME.secondary(THEME.body));
                        row
                    }
                    None => row,
                };
                ui.marquee("title", row, &item.title, &THEME.primary(THEME.body));
            }
            Presentation::Minimal => match item.activity.progress {
                Some(progress) => ui.ring(rect.inset(8.0), progress, accent),
                None => ui.icon(rect.inset(9.0), item.icon, accent),
            },
            Presentation::Banner => {
                let row = rect.inset_xy(THEME.pad_banner, 14.0);
                let (icon, text) = row.split_left(28.0);
                ui.icon(icon, item.icon, accent);
                let text = Rect { x: text.x + 12.0, w: text.w - 12.0, ..text };
                let (first, second) = text.split_top(text.h / 2.0);
                ui.label(first, &item.title, &THEME.primary(THEME.title));
                ui.label(second, "Demo activity", &THEME.secondary(THEME.small));
            }
            Presentation::Expanded => {
                let body = rect.inset(THEME.pad_panel);
                let (title, body) = body.split_top(28.0);
                ui.label(title, &item.title, &THEME.primary(THEME.large));
                let (bar, body) = body.split_top(22.0);
                let mut progress = item.activity.progress.unwrap_or(0.0);
                ui.progress_bar(bar.inset_xy(0.0, 8.0), progress, accent);
                let (slider, body) = body.split_top(36.0);
                if ui.slider("progress", slider, &mut progress) {
                    item.activity.progress = Some(progress);
                }
                let (busy, body) = body.split_top(36.0);
                ui.label(busy, "Traveling edge", &THEME.primary(THEME.body));
                ui.toggle("busy", busy, &mut item.on);
                item.activity.busy = item.on;
                let (choice, body) = body.split_top(40.0);
                ui.segmented("choice", choice.inset_xy(0.0, 4.0), &["Compact", "Banner", "Neither"], &mut item.choice);
                let (ring, buttons) = body.split_bottom(36.0).1.split_left(36.0);
                ui.ring(ring.inset(4.0), progress, accent);
                let (end, close) = Rect { x: buttons.x + 12.0, w: buttons.w - 12.0, ..buttons }.split_left((buttons.w - 20.0) / 2.0);
                if ui.icon_button("close", close.split_right(36.0).1, Icon::X) {
                    ui.close();
                }
                if ui.button("end", end, "End") {
                    self.items.remove(at);
                    ui.close();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::WallClock;
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use serde_json::json;

    fn call(demo: &mut Demo, now: f64, cmd: &str, args: Value) -> Option<Response> {
        let wall = WallClock { unix_secs: 0.0, utc_offset_secs: 0 };
        with_cx(&META, &Config::default(), now, wall, |cx| demo.ipc(cmd, &args, cx)).0
    }

    #[test]
    fn start_update_and_end_shape_the_activity() {
        let mut demo = Demo::default();
        let ok = Some(Response::ok());
        assert_eq!(call(&mut demo, 5.0, "start", json!({ "key": "a", "title": "Copying", "progress": 0.4, "priority": 70 })), ok);
        let a = &demo.items[0].activity;
        assert_eq!((a.kind, a.form, a.priority, a.since, a.progress), (Kind::Live, Form::Compact, 70, 5.0, Some(0.4)));
        assert_eq!(a.accent, THEME.sky);

        assert_eq!(call(&mut demo, 6.0, "update", json!({ "key": "a", "progress": 0.9, "accent": "#FF5A5F", "icon": "download" })), ok);
        let item = &demo.items[0];
        assert_eq!((item.activity.progress, item.activity.accent, item.icon), (Some(0.9), THEME.coral, Icon::Download));
        assert_eq!(item.title, "Copying", "what an update does not name stays");
        assert_eq!(item.activity.since, 5.0);
        assert_eq!(call(&mut demo, 6.0, "update", json!({ "key": "a", "progress": null, "busy": true })), ok);
        assert_eq!((demo.items[0].activity.progress, demo.items[0].activity.busy), (None, true));

        let banner = json!({ "key": "b", "kind": "transient", "form": "banner", "title": "Done", "seconds": 3 });
        assert_eq!(call(&mut demo, 7.0, "start", banner), ok);
        let b = &demo.items[1].activity;
        assert_eq!((b.kind, b.form, b.since), (Kind::Transient { until: 10.0 }, Form::Banner, 7.0));
        assert_eq!(call(&mut demo, 8.0, "start", json!({ "key": "c", "kind": "transient" })), ok);
        assert_eq!(demo.items[2].activity.kind, Kind::Transient { until: 10.5 }, "2.5 s unless told");

        assert_eq!(call(&mut demo, 9.0, "end", json!({ "key": "a" })), ok);
        assert_eq!(demo.items.len(), 2);
        // a second start with the same key replaces the first
        assert_eq!(call(&mut demo, 9.0, "start", json!({ "key": "b", "title": "Again" })), ok);
        assert_eq!((demo.items.len(), demo.items[1].activity.kind), (2, Kind::Live));
    }

    #[test]
    fn bad_requests_get_an_answer_that_says_why() {
        let mut demo = Demo::default();
        let refused = |demo: &mut Demo, cmd: &str, args: Value| call(demo, 0.0, cmd, args).is_some_and(|r| !r.ok && r.error.is_some());
        assert!(refused(&mut demo, "start", json!({})), "no key");
        assert!(refused(&mut demo, "start", Value::Null));
        assert!(refused(&mut demo, "update", json!({ "key": "nope" })));
        assert!(refused(&mut demo, "end", json!({ "key": "nope" })));
        for bad in [
            json!({ "key": "a", "accent": "reddish" }),
            json!({ "key": "a", "form": "huge" }),
            json!({ "key": "a", "kind": "eternal" }),
            json!({ "key": "a", "priority": 900 }),
            json!({ "key": "a", "progress": "half" }),
            json!({ "key": "a", "icon": "no-such-icon" }),
            json!({ "key": "a", "seconds": -1 }),
        ] {
            assert!(refused(&mut demo, "start", bad.clone()), "{bad}");
            assert!(demo.items.is_empty(), "a refused start leaves nothing behind: {bad}");
        }
        assert_eq!(call(&mut demo, 0.0, "dance", json!({ "key": "a" })), None, "an unknown command is the island's to refuse");
        assert_eq!(call(&mut demo, 0.0, "dance", Value::Null), None);
    }
}

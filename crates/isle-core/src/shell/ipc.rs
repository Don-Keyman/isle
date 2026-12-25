//! The `shell` IPC target, and passing every other request on to its module.
//!
//! Every request is answered at once: the command line waits for the answer.

use super::views::{View, Views};
use super::{Island, Open, Showing, Target};
use crate::config::cut;
use crate::geom::Rect;
use crate::image::Image;
use crate::ipc::{Request, Response};
use crate::modules::{Form, Kind, Presentation};
use crate::sys::Command;
use serde_json::{json, Value};
use std::path::Path;

/// The most one `config.set` may bring, path and value together. Every later change of a
/// setting works through the whole config, so it must not grow without limit.
const LONGEST: usize = 4096;
/// How much of a request's own text an error answer repeats.
const SHOWN: usize = 64;
/// A toggle this soon after a view lost the keyboard is part of the same click.
const SAME_CLICK: f64 = 0.3;

impl Island {
    pub(super) fn ipc(&mut self, request: &Request) -> Response {
        let (cmd, args) = (request.cmd.as_str(), &request.args);
        if request.target != "shell" {
            let Some(i) = self.slots.iter().position(|slot| slot.meta.id == request.target) else {
                return Response::err(format!("there is no module called {}", cut(&request.target, SHOWN)));
            };
            let off = |island: &Island| Response::err(island.why_off(i));
            if !self.slots[i].enabled {
                return off(self);
            }
            let answer = self.with_module(i, |module, cx| (module.ipc(cmd, args, cx), cx.out.unchanged));
            // whatever it was, the module may show something else now, unless it says that it only read
            self.dirty |= !matches!(answer, Some((_, true)));
            return match answer.map(|(answer, _)| answer) {
                Some(answer) => answer.unwrap_or_else(|| Response::err(format!("unknown command {}.{}", request.target, cut(cmd, SHOWN)))),
                None => off(self), // it panicked over this very request
            };
        }
        let text = |name: &str| args.get(name).and_then(Value::as_str).ok_or_else(|| format!("{name} is missing"));
        let done = |result: Result<(), String>| result.map_or_else(Response::err, |()| Response::ok());
        match cmd {
            "ping" => {}
            // A click on the tray icon first takes the keyboard from the island, which closes the
            // view, and then sends this: it must not open the view again.
            "toggle" if self.open.is_none() && self.lost_focus.is_some_and(|at| self.facts.now - at < SAME_CLICK) => {}
            // Over the pipe nothing asks for the keyboard: Windows would not give it anyway.
            "toggle" => self.toggle(false),
            "home" => self.open_view(Target::View(View::Home), false),
            "settings" => {
                self.views = Views::default(); // on General, also when it is open on another page
                self.capture_keys(false);
                self.open_view(Target::View(View::Settings), false);
            }
            "close" => self.close_view(),
            "quit" => {
                // What is not in the file yet is written now, also a change whose write has
                // failed so far: this is its last try.
                if self.save_due.is_some() {
                    self.save_config();
                }
                if self.save_due.is_some() {
                    log::warn!("quitting with a change of settings that could not be saved");
                }
                self.quitting = true;
                self.commands.push(Command::Quit);
            }
            "state" => return Response::data(self.state()),
            "frame" => {
                return match text("path") {
                    Ok(path) => self.save_frame(Path::new(path)),
                    Err(why) => Response::err(why),
                }
            }
            "config.get" => {
                let found = self.cfg.get_path(args.get("path").and_then(Value::as_str).unwrap_or(""));
                return found.map_or_else(|| Response::err("no such setting"), Response::data);
            }
            "config.set" => return done(text("path").and_then(|path| {
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                if path.len() + value.to_string().len() > LONGEST {
                    return Err(format!("{}: longer than {LONGEST} bytes", cut(path, SHOWN)));
                }
                let mut next = self.cfg.clone();
                next.set_path(path, value)?;
                // (what the file holds of modules this build does not have stays as it is)
                let unknown = |(id, module): &(&String, _)| self.cfg.modules.get(*id) != Some(*module) && !self.slots.iter().any(|slot| slot.meta.id == *id);
                if let Some((id, _)) = next.modules.iter().find(unknown) {
                    return Err(format!("there is no module called {}", cut(id, SHOWN)));
                }
                self.edit_config(|config| *config = next);
                Ok(())
            })),
            "module.enable" => return done(text("id").and_then(|id| {
                let enabled = args.get("enabled").and_then(Value::as_bool).ok_or("enabled must be true or false")?;
                let known = self.slots.iter().position(|slot| slot.meta.id == id);
                let i = known.ok_or_else(|| format!("there is no module called {}", cut(id, SHOWN)))?;
                self.edit_config(|config| config.modules.entry(id.into()).or_default().enabled = Some(enabled));
                // (saved, for the next start; but it is not on, and will not be before that)
                if enabled && self.slots[i].broken { Err(self.why_off(i)) } else { Ok(()) }
            })),
            other => return Response::err(format!("unknown command shell.{}", cut(other, SHOWN))),
        }
        Response::ok()
    }

    /// Why module `i`, which is off, does not answer.
    fn why_off(&self, i: usize) -> String {
        let why = if self.slots[i].broken { "failed and is off until Isle starts again" } else { "is off" };
        format!("the {} module {why}", self.slots[i].meta.id)
    }

    /// What `shell.state` answers. Rectangles are in physical pixels relative to the
    /// monitor, the coordinates pointer events use.
    fn state(&self) -> Value {
        let (scale, geo) = (self.scale(), self.geometry());
        let px = |r: Rect| json!({ "x": r.x * scale, "y": r.y * scale, "w": r.w * scale, "h": r.h * scale });
        let name = |module: usize| self.slots[module].meta.id;
        let shown = |showing: &Option<Showing>| match showing {
            Some(Showing::Activity { module, key, presentation }) => {
                let presentation = match presentation {
                    Presentation::Compact => "compact",
                    Presentation::Minimal => "minimal",
                    Presentation::Banner => "banner",
                    Presentation::Expanded => "expanded",
                };
                (presentation, json!({ "module": name(*module), "key": key }))
            }
            Some(Showing::View(view)) => ("expanded", json!({ "view": view.name() })),
            Some(Showing::Empty) | None => ("idle", Value::Null),
        };
        let role = |i: usize| match Some(i) {
            at if at == self.roles.pill => "pill",
            at if at == self.roles.primary => "primary",
            at if at == self.roles.bubble => "bubble",
            _ => "waiting",
        };
        let activities = self.entries.iter().enumerate().map(|(i, entry)| {
            let a = &entry.activity;
            json!({
                "module": name(entry.module),
                "key": a.key,
                "kind": if a.kind == Kind::Live { "live" } else { "transient" },
                "form": if a.form == Form::Banner { "banner" } else { "compact" },
                "priority": a.priority,
                "progress": a.progress,
                "busy": a.busy,
                "expandable": a.expandable,
                "role": role(i),
            })
        });
        let view = self.open.as_ref().map(|open| match &open.target {
            Target::View(view) => view.name(),
            Target::Module { module, .. } => name(*module),
        });
        let (presentation, owner) = shown(&self.main.showing);
        json!({
            "visible": self.facts.visible,
            "presentation": presentation,
            "owner": owner,
            "bubble": shown(&self.bubble.showing).1,
            "view": view,
            "focus": match &self.open {
                Some(Open { wants_focus: true, .. }) => if self.focused { "held" } else { "wanted" },
                _ => "none",
            },
            "activities": activities.collect::<Vec<_>>(),
            "glass": px(geo.main.rect),
            "bubble_glass": geo.bubble.map(|bubble| px(bubble.rect)),
            "scale": scale,
            "needs": self.needs,
        })
    }

    /// `shell.frame`: draws the island as it is now and writes the picture, shadow included.
    fn save_frame(&mut self, path: &Path) -> Response {
        if !path.is_absolute() {
            return Response::err("path must be absolute"); // or it would land wherever the island was started
        }
        let frame = self.render();
        let (width, height, origin) = (frame.width, frame.height, frame.origin);
        let saved = Image::new(width, height, frame.stacked()).ok_or_else(|| std::io::Error::other("empty frame"));
        match saved.and_then(|image| image.save_png(path)) {
            Ok(()) => Response::data(json!({ "path": path, "x": origin.0, "y": origin.1, "width": width, "height": height })),
            Err(e) => Response::err(format!("cannot write {}: {e}", path.display())),
        }
    }
}

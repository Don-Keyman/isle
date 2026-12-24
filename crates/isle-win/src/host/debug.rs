//! The `debug` IPC target: synthetic input and inspection for tests. The host answers
//! these itself, on the pipe thread; the core never sees the request, only its effect.

use super::hotkeys::parse_key;
use super::{lock, Shared};
use crate::provider::Sink;
use crate::shell::shot;
use isle_core::geom::{vec2, RectI};
use isle_core::ipc::{Request, Response};
use isle_core::sys::{Button, KeyEvent, Modifiers, PointerEvent, PointerKind, SysEvent};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::HWND;

pub(super) fn handle(request: Request, shared: &Shared, sink: &Sink) -> Response {
    let result = match request.cmd.as_str() {
        "pointer" => pointer(request.args).map(|event| {
            sink.send(SysEvent::Pointer(event));
            Value::Null
        }),
        "key" => key(request.args).map(|events| {
            events.into_iter().for_each(|event| sink.send(SysEvent::Key(event)));
            Value::Null
        }),
        "shot" => capture(request.args, shared),
        "needs" => {
            let (running, failed) = &*lock(&shared.providers);
            Ok(json!({ "running": running, "failed": failed }))
        }
        other => Err(format!("unknown command debug.{other}")),
    };
    result.map_or_else(Response::err, Response::data)
}

fn args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))
}

/// `{ kind: "move"|"down"|"up"|"wheel"|"leave", x, y, button?: "left"|"right"|"middle", dy? }`,
/// position in physical pixels relative to the island's monitor.
fn pointer(value: Value) -> Result<PointerEvent, String> {
    #[derive(Deserialize)]
    struct Args {
        kind: String,
        #[serde(default)]
        x: f32,
        #[serde(default)]
        y: f32,
        button: Option<String>,
        #[serde(default)]
        dy: f32,
    }
    let a: Args = args(value)?;
    let button = match a.button.as_deref() {
        None | Some("left") => Button::Left,
        Some("right") => Button::Right,
        Some("middle") => Button::Middle,
        Some(other) => return Err(format!("unknown button {other:?}")),
    };
    let kind = match a.kind.as_str() {
        "move" => PointerKind::Move,
        "down" => PointerKind::Down(button),
        "up" => PointerKind::Up(button),
        "wheel" => PointerKind::Wheel { dx: 0.0, dy: a.dy },
        "leave" => PointerKind::Leave,
        other => return Err(format!("unknown pointer kind {other:?}")),
    };
    if ![a.x, a.y, a.dy].iter().all(|number| number.is_finite()) {
        return Err("x, y and dy must be finite numbers".into());
    }
    Ok(PointerEvent { kind, pos: vec2(a.x, a.y), mods: Modifiers::default() })
}

/// `{ key, down? }`: one edge if `down` is given, otherwise a full press and release.
fn key(value: Value) -> Result<Vec<KeyEvent>, String> {
    #[derive(Deserialize)]
    struct Args {
        key: String,
        down: Option<bool>,
    }
    let a: Args = args(value)?;
    let key = parse_key(&a.key).ok_or_else(|| format!("unknown key {:?}", a.key))?;
    let edge = |down| KeyEvent { key, down, repeat: false, mods: Modifiers::default() };
    Ok(match a.down {
        Some(down) => vec![edge(down)],
        None => vec![edge(true), edge(false)],
    })
}

/// `{ path, margin? }`: saves real screen pixels of the island's rectangle plus `margin`
/// (0 to 400, default 40) on every side as a PNG.
fn capture(value: Value, shared: &Shared) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Args {
        path: PathBuf,
        margin: Option<i32>,
    }
    let a: Args = args(value)?;
    if !a.path.is_absolute() {
        return Err("path must be absolute".into()); // or it would land wherever the island was started
    }
    let m = a.margin.unwrap_or(40);
    if !(0..=400).contains(&m) {
        return Err("margin must be between 0 and 400".into());
    }
    let hwnd = shared.hwnd.load(Ordering::Relaxed);
    if hwnd == 0 {
        return Err("the island has no window yet".into());
    }
    let island = shot::island_rect(HWND(hwnd as *mut _));
    // Saturating, so that no rectangle a window could report makes this overflow.
    let (x, y) = (island.x.saturating_sub(m), island.y.saturating_sub(m));
    let rect = RectI { x, y, w: island.w.saturating_add(2 * m), h: island.h.saturating_add(2 * m) };
    let image = shot::capture_screen(rect).ok_or("screen capture failed")?;
    image.save_png(&a.path).map_err(|e| format!("cannot write {}: {e}", a.path.display()))?;
    Ok(json!({ "path": a.path, "x": rect.x, "y": rect.y, "width": image.width, "height": image.height }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::sys::Key;

    #[test]
    fn pointer_requests_become_pointer_events() {
        let event = |v: Value| pointer(v).map(|e| (e.kind, e.pos.x, e.pos.y));
        assert_eq!(event(json!({"kind": "move", "x": 1280, "y": 20.5})), Ok((PointerKind::Move, 1280.0, 20.5)));
        assert_eq!(event(json!({"kind": "down", "x": 1, "y": 2})), Ok((PointerKind::Down(Button::Left), 1.0, 2.0)));
        assert_eq!(
            event(json!({"kind": "up", "x": 1, "y": 2, "button": "right"})),
            Ok((PointerKind::Up(Button::Right), 1.0, 2.0))
        );
        assert_eq!(
            event(json!({"kind": "wheel", "x": 1, "y": 2, "dy": -1})),
            Ok((PointerKind::Wheel { dx: 0.0, dy: -1.0 }, 1.0, 2.0))
        );
        assert_eq!(event(json!({"kind": "leave"})), Ok((PointerKind::Leave, 0.0, 0.0)));
        assert!(event(json!({"kind": "poke"})).is_err());
        assert!(event(json!({"kind": "down", "button": "fourth"})).is_err());
        assert!(event(json!({"x": 1})).is_err());
        assert!(event(Value::Null).is_err());
        assert!(event(json!({"kind": "move", "x": 1e300, "y": 2})).is_err(), "no f32 holds that");
    }

    #[test]
    fn key_requests_press_and_release_unless_told_which() {
        let edges = |v: Value| key(v).map(|events| events.iter().map(|e| (e.key, e.down)).collect::<Vec<_>>());
        assert_eq!(edges(json!({"key": "Escape"})), Ok(vec![(Key::Escape, true), (Key::Escape, false)]));
        assert_eq!(edges(json!({"key": "a", "down": true})), Ok(vec![(Key::Char('a'), true)]));
        assert_eq!(edges(json!({"key": "F5", "down": false})), Ok(vec![(Key::F(5), false)]));
        assert!(edges(json!({"key": "nope"})).is_err());
        assert!(edges(json!({})).is_err());
    }

    #[test]
    fn shot_refuses_relative_paths_and_a_missing_window() {
        let shared = Shared::default();
        assert_eq!(capture(json!({"path": "a.png"}), &shared), Err("path must be absolute".into()));
        assert_eq!(capture(json!({"path": r"C:\a.png"}), &shared), Err("the island has no window yet".into()));
        for margin in [-1, 401, i32::MAX] {
            let refused = capture(json!({"path": r"C:\a.png", "margin": margin}), &shared);
            assert_eq!(refused, Err("margin must be between 0 and 400".into()), "{margin}");
        }
        let allowed = capture(json!({"path": r"C:\a.png", "margin": 400}), &shared);
        assert_eq!(allowed, Err("the island has no window yet".into()), "400 gets past the margin check");
        assert!(capture(json!({}), &shared).is_err());
    }
}

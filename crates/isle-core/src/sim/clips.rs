//! The clips of the README. A clip is a scenario that takes a picture every second step,
//! 30 to the second, and ends where it began, so that it can be played round and round.
//! `isle-sim film <clip> <out dir>` writes its pictures as frames, and `tools/clips.sh`
//! makes the GIFs in `docs/img` from those. What the clips show is what the scenarios of
//! the island and its modules show, made up like theirs.

use super::{Scenario, Sim};
use crate::color::Color;
use crate::image::{Image, SharedImage};
use crate::sys::{GpuStats, MediaCaps, MediaSession, MediaState, PlaybackStatus, Spectrum, SysEvent, SystemStats, VolumeState};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Every clip by name.
pub fn all() -> Vec<(&'static str, Scenario)> {
    vec![("progress", progress), ("music", music), ("home", home)]
}

/// Plays one clip on a fresh simulator and writes its frames to `<dir>/<name>/0001.png`
/// and so on. Says how many there are.
pub fn film(name: &str, clip: Scenario, dir: &Path) -> std::io::Result<usize> {
    let mut sim = Sim::new();
    // Twice, and the second round is the one filmed: it begins where a round ends, not
    // where an island that has just started is.
    clip(&mut sim);
    sim.shots.clear();
    clip(&mut sim);
    sim.film(&dir.join(name))
}

/// Lets `secs` pass and takes a picture every second step.
fn roll(sim: &mut Sim, secs: f64) {
    sim.sequence("", secs, (secs * 30.0).round() as usize);
}

/// One request. A clip that is refused is a broken clip.
fn ask(sim: &mut Sim, target: &str, cmd: &str, args: Value) {
    let answer = sim.ipc(target, cmd, args);
    assert!(answer.ok, "{target} {cmd}: {answer:?}");
}

/// A script posts its progress: the pill takes it up, its edge fills, and a banner says
/// how it ended.
fn progress(sim: &mut Sim) {
    // a close-up: the island at twice its size
    ask(sim, "shell", "config.set", json!({ "path": "appearance.scale", "value": 2 }));
    roll(sim, 0.6);
    ask(sim, "activities", "start", json!({ "id": "backup", "title": "Backing up photos", "progress": 0.0, "icon": "folder" }));
    roll(sim, 0.3);
    for percent in 1..=100 {
        ask(sim, "activities", "update", json!({ "id": "backup", "progress": percent as f64 / 100.0 }));
        roll(sim, 1.0 / 30.0);
    }
    roll(sim, 0.3);
    ask(sim, "activities", "end", json!({ "id": "backup", "message": "1,204 photos saved" }));
    roll(sim, 2.4);
    // (left alone, the banner shows for four seconds)
    ask(sim, "activities", "clear", Value::Null);
    roll(sim, 0.9);
}

/// Music plays: the pill opens into the player and closes again. (It begins and ends as
/// the pill: the player's position moves on, and would jump back where a round ends.)
fn music(sim: &mut Sim) {
    // shortcut: the session, the cover and the sound are copies of what the Media module's
    // scenarios make up, which that module keeps to itself: a change there does not reach
    // this clip. Use the module's own once they can be reached from here.
    let track = MediaSession {
        id: "Spotify".into(),
        app_name: "Spotify".into(),
        title: "Glass Harbor".into(),
        artist: "Nine Lanterns".into(),
        status: PlaybackStatus::Playing,
        position: 42.0,
        duration: 229.0,
        rate: 1.0,
        can: MediaCaps { play_pause: true, next: true, previous: true, seek: true },
        art: cover(),
        ..Default::default()
    };
    sim.send(SysEvent::Media(MediaState { sessions: vec![track], current: Some(0) }));
    // The sound, humps that wander along the bands, comes round with the clip: the bars
    // begin where its end leaves them.
    const FRAMES: i32 = 180;
    for frame in 0..FRAMES {
        if frame == 36 || frame == 126 {
            ask(sim, "shell", "toggle", Value::Null); // the player opens, and later closes
        }
        let turn = std::f32::consts::TAU * frame as f32 / FRAMES as f32;
        let hump = |i: f32| (5.0 * turn + i * 0.7).sin() * (turn + i * 0.31).cos();
        let band = |i: f32| 0.62 - 0.03 * (i - 9.0).max(0.0) + 0.28 * hump(i);
        let bands = (0..Spectrum::BANDS).map(|i| band(i as f32).clamp(0.0, 1.0)).collect();
        sim.send(SysEvent::Spectrum(Spectrum { bands, level: 0.5, silent: false }));
        roll(sim, 1.0 / 30.0);
    }
}

/// The cover: orange running into magenta from corner to corner, with a pale disc on it.
fn cover() -> Option<SharedImage> {
    const SIDE: u32 = 256;
    let (from, to) = (Color::hex(0xFF8A3D), Color::hex(0xC2185B));
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (x, y) = (x as f32 / SIDE as f32, y as f32 / SIDE as f32);
            let on_disc = (x - 0.62).hypot(y - 0.4) < 0.24;
            let color = from.lerp(to, (x + y) / 2.0).lerp(Color::WHITE, if on_disc { 0.35 } else { 0.0 });
            rgba.extend([color.r, color.g, color.b, 1.0].map(|v| (v * 255.0) as u8));
        }
    }
    Image::new(SIDE, SIDE, rgba).map(Arc::new)
}

/// Nothing is going on: Home closes into the pill and opens from it again. It begins
/// open, because where a clip is not played its first frame is all there is to see.
fn home(sim: &mut Sim) {
    roll(sim, 1.8);
    ask(sim, "shell", "close", Value::Null);
    roll(sim, 1.6);
    // what the tiles of the sound and of the load have to show (the load for five seconds)
    sim.send(SysEvent::Volume(VolumeState { device_id: "spk".into(), level: 0.62, ..Default::default() }));
    let gpu = GpuStats { load: 0.82, temp_c: Some(54.0), ..Default::default() };
    sim.send(SysEvent::Stats(SystemStats { cpu: 0.43, gpu: Some(gpu), ..Default::default() }));
    ask(sim, "shell", "home", Value::Null);
    roll(sim, 2.2);
}

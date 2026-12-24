//! Level, mute and identity of the default output device. Emits SysEvent::Volume; executes SetVolume/SetMute.

use super::audio::{follow_default, spawn, Level};
use crate::provider::{Provider, Sink};
use isle_core::sys::{Command, SysEvent, VolumeState};
use std::ptr::null;
use windows::core::Result;
use windows::Win32::Media::Audio::{eConsole, eRender, Endpoints::IAudioEndpointVolume};

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    spawn("volume", sink, wants, |sink, tx, rx| follow_default(eRender, &[eConsole], sink, tx, rx, state, SysEvent::Volume, execute))
}

fn wants(cmd: &Command) -> bool {
    matches!(cmd, Command::SetVolume(_) | Command::SetMute(_))
}

/// With no output device at all, an empty state (empty `device_id`).
fn state(levels: Vec<Level>, _partial: bool) -> VolumeState {
    levels.into_iter().next().map_or_else(VolumeState::default, |l| VolumeState {
        device_id: l.device.id,
        device_name: l.device.name,
        kind: l.device.kind,
        level: l.level,
        muted: l.muted,
    })
}

fn execute(cmd: &Command, volume: &IAudioEndpointVolume) -> Result<()> {
    match cmd {
        Command::SetVolume(level) => unsafe { volume.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), null()) },
        Command::SetMute(muted) => unsafe { volume.SetMute(*muted, null()) },
        _ => Ok(()),
    }
}

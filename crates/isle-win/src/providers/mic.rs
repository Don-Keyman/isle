//! Level and mute of the default input devices, the one for calls and the one for everything else. Emits SysEvent::Mic; executes SetMicMute.

use super::audio::{follow_default, spawn, Level};
use crate::provider::{Provider, Sink};
use isle_core::sys::{Command, MicState, SysEvent};
use std::ptr::null;
use windows::core::Result;
use windows::Win32::Media::Audio::{eCapture, eCommunications, eConsole, ERole, Endpoints::IAudioEndpointVolume};

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    const ROLES: &[ERole] = &[eCommunications, eConsole];
    spawn("mic", sink, wants, |sink, tx, rx| {
        follow_default(eCapture, ROLES, sink, tx, rx, state, SysEvent::Mic, execute)
    })
}

fn wants(cmd: &Command) -> bool {
    matches!(cmd, Command::SetMicMute(_))
}

/// The first level is that of the microphone calls use; there is a second if other recording uses another one.
/// `partial`: one of them is missing here.
fn state(levels: Vec<Level>, partial: bool) -> MicState {
    let muted = levels.iter().all(|l| l.muted);
    levels.into_iter().next().map_or_else(|| MicState { partial, ..Default::default() }, |l| MicState {
        present: true,
        device_name: l.device.name,
        level: l.level,
        muted,
        partial,
    })
}

fn execute(cmd: &Command, volume: &IAudioEndpointVolume) -> Result<()> {
    match cmd {
        Command::SetMicMute(muted) => unsafe { volume.SetMute(*muted, null()) },
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::sys::AudioDevice;

    fn mic(name: &str, muted: bool) -> Level {
        Level { device: AudioDevice { name: name.into(), ..Default::default() }, level: 0.5, muted }
    }

    #[test]
    fn muted_means_every_default_microphone_is_and_the_name_is_the_one_calls_use() {
        let seen = |levels| {
            let state = state(levels, false);
            (state.present, state.device_name, state.muted)
        };
        assert_eq!(seen(vec![mic("Headset", true), mic("Desk", true)]), (true, "Headset".into(), true));
        assert_eq!(seen(vec![mic("Headset", true), mic("Desk", false)]), (true, "Headset".into(), false));
        assert_eq!(seen(vec![mic("Headset", false), mic("Desk", true)]), (true, "Headset".into(), false));
        assert_eq!(seen(vec![mic("Desk", true)]), (true, "Desk".into(), true));
        assert_eq!(state(Vec::new(), false), MicState::default());
        assert!(!MicState::default().muted);
    }

    #[test]
    fn a_missing_microphone_is_reported_beside_what_the_open_ones_are() {
        let seen = |levels, partial| {
            let state = state(levels, partial);
            (state.present, state.muted, state.partial)
        };
        assert_eq!(seen(vec![mic("Desk", true)], false), (true, true, false));
        assert_eq!(seen(vec![mic("Desk", true)], true), (true, true, true), "muted speaks for what is open");
        assert_eq!(seen(vec![mic("Desk", false)], true), (true, false, true));
        assert_eq!(seen(vec![], true), (false, false, true), "there is one, and none is open");
    }
}

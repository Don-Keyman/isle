//! Media transport and audio.

use crate::image::SharedImage;
use serde::{Deserialize, Serialize};

/// Everything the system media transport knows right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaState {
    pub sessions: Vec<MediaSession>,
    /// Index into `sessions` of the one Windows considers current.
    pub current: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSession {
    /// Stable id of the source app (its AppUserModelId), used to address commands.
    pub id: String,
    /// Human name of the source app, e.g. "Spotify". Falls back to `id`.
    pub app_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: PlaybackStatus,
    /// Seconds. `position` is already corrected to the moment the event was sent.
    pub position: f64,
    /// 0 when the source does not report a timeline (live streams, some browsers).
    pub duration: f64,
    /// Playback speed; 1.0 normally. The core extrapolates `position` with it while playing.
    pub rate: f64,
    pub can: MediaCaps,
    /// Cover art, scaled to at most 256 px on the long side.
    pub art: Option<SharedImage>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
    Changing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaCaps {
    pub play_pause: bool,
    pub next: bool,
    pub previous: bool,
    pub seek: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum MediaAction {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    /// Seconds from the start.
    SeekTo(f64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioKind {
    #[default]
    Speakers,
    Headphones,
    Headset,
    Display,
    Bluetooth,
    Virtual,
    Other,
}

/// The default output device. Sent on every change (level, mute, or a different default device).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VolumeState {
    pub device_id: String,
    pub device_name: String,
    pub kind: AudioKind,
    /// 0..=1, the same scale as the Windows volume slider.
    pub level: f32,
    pub muted: bool,
}

/// The default input devices: Windows has one for calls and one for everything else, often the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MicState {
    /// False when no default microphone is open: there is none, or (with `partial`) none could be reached.
    pub present: bool,
    pub device_name: String,
    pub level: f32,
    /// Every microphone that is open is muted. With `partial`, that is not every one there is.
    pub muted: bool,
    /// A default microphone exists that could not be opened or looked up.
    pub partial: bool,
}

/// One analysis frame of whatever the default output is playing, about 30 per second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spectrum {
    /// Band magnitudes, low to high frequency, each 0..=1 and already smoothed. Always `BANDS` long.
    pub bands: Vec<f32>,
    /// Overall loudness 0..=1.
    pub level: f32,
    /// Nothing audible. Sent once when the audio stops, then the provider goes quiet.
    pub silent: bool,
}

impl Spectrum {
    pub const BANDS: usize = 16;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub kind: AudioKind,
    pub is_default: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioDevices {
    pub outputs: Vec<AudioDevice>,
    pub inputs: Vec<AudioDevice>,
}

/// One app in the volume mixer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppAudio {
    pub pid: u32,
    pub app_name: String,
    pub icon: Option<SharedImage>,
    pub level: f32,
    pub muted: bool,
    /// Currently producing sound.
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioSessions {
    pub apps: Vec<AppAudio>,
}

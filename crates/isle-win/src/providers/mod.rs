//! One provider per `Capability`. The host starts and stops them as modules need them.

use crate::provider::ProviderEntry;
use isle_core::sys::Capability;

mod audio;
pub mod presence;
pub mod theme;
pub mod media;
pub mod volume;
pub mod mic;
pub mod spectrum;
pub mod audio_devices;
pub mod audio_sessions;
pub mod brightness;
pub mod stats;
pub mod power;
pub mod lockkeys;
pub mod privacy;
pub mod network;
pub mod devices;
pub mod peripherals;
pub mod clipboard;
pub mod notifications;
pub mod window_progress;
pub mod downloads;
pub mod window_peek;

pub const REGISTRY: &[ProviderEntry] = &[
    ProviderEntry { capability: Capability::Presence, name: "presence", start: presence::start },
    ProviderEntry { capability: Capability::Theme, name: "theme", start: theme::start },
    ProviderEntry { capability: Capability::Media, name: "media", start: media::start },
    ProviderEntry { capability: Capability::Volume, name: "volume", start: volume::start },
    ProviderEntry { capability: Capability::Mic, name: "mic", start: mic::start },
    ProviderEntry { capability: Capability::Spectrum, name: "spectrum", start: spectrum::start },
    ProviderEntry { capability: Capability::AudioDevices, name: "audio_devices", start: audio_devices::start },
    ProviderEntry { capability: Capability::AudioSessions, name: "audio_sessions", start: audio_sessions::start },
    ProviderEntry { capability: Capability::Brightness, name: "brightness", start: brightness::start },
    ProviderEntry { capability: Capability::Stats, name: "stats", start: stats::start },
    ProviderEntry { capability: Capability::Power, name: "power", start: power::start },
    ProviderEntry { capability: Capability::LockKeys, name: "lockkeys", start: lockkeys::start },
    ProviderEntry { capability: Capability::Privacy, name: "privacy", start: privacy::start },
    ProviderEntry { capability: Capability::Network, name: "network", start: network::start },
    ProviderEntry { capability: Capability::Devices, name: "devices", start: devices::start },
    ProviderEntry { capability: Capability::Peripherals, name: "peripherals", start: peripherals::start },
    ProviderEntry { capability: Capability::Clipboard, name: "clipboard", start: clipboard::start },
    ProviderEntry { capability: Capability::Notifications, name: "notifications", start: notifications::start },
    ProviderEntry { capability: Capability::WindowProgress, name: "window_progress", start: window_progress::start },
    ProviderEntry { capability: Capability::Downloads, name: "downloads", start: downloads::start },
    ProviderEntry { capability: Capability::WindowPeek, name: "window_peek", start: window_peek::start },
];

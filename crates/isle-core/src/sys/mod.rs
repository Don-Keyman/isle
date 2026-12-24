//! The contract between the platform layer and the core.
//!
//! Platform to core: [`SysEvent`]. Core to platform: [`Command`]. Both are plain data,
//! so the whole core runs headless (tests, simulator) on scripted events.
//!
//! Coordinates at this boundary are physical pixels relative to the top-left of the
//! island's monitor (`DisplayInfo::monitor`).

mod desk;
mod input;
mod media;
mod system;

pub use desk::*;
pub use input::*;
pub use media::*;
pub use system::*;

use crate::ipc;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub enum SysEvent {
    // ---- from the shell itself ----
    /// Sent once at startup and again whenever the monitor, DPI, work area or taskbar changes.
    Display(DisplayInfo),
    Pointer(PointerEvent),
    Key(KeyEvent),
    /// The island window gained or lost keyboard focus.
    Focus(bool),
    Drag(DragEvent),
    /// A `Command::StartDrag` finished; true if something accepted the drop.
    DragFinished(bool),
    /// A registered global hotkey fired; carries `HotkeySpec::id`.
    Hotkey(String),
    /// Sent after every `Command::SetHotkeys`: the ids (`HotkeySpec::id`) of that set which the
    /// platform could not register, because Windows or another program holds the combination
    /// or it cannot be registered at all. Empty when every one was registered.
    HotkeysRefused(Vec<String>),
    Autostart(bool),
    Ipc(IpcCall),

    // ---- from providers (each is started only while some enabled module needs its Capability) ----
    Presence(PresenceState),
    Theme(ThemeState),
    Media(MediaState),
    Volume(VolumeState),
    Mic(MicState),
    Spectrum(Spectrum),
    AudioDevices(AudioDevices),
    AudioSessions(AudioSessions),
    Brightness(BrightnessState),
    Stats(SystemStats),
    Power(PowerState),
    LockKeys(LockKeys),
    Privacy(PrivacyState),
    Network(NetState),
    Device(DeviceEvent),
    Peripherals(Peripherals),
    Clipboard(ClipItem),
    /// The answer to one `Command::ClipboardRestore`: whether that entry is on the clipboard now.
    ClipboardRestored { seq: u32, ok: bool },
    Notification(ToastInfo),
    NotificationRemoved(u32),
    NotificationAccess(AccessState),
    /// Full snapshot of every window currently showing progress (empty = none).
    WindowProgress(Vec<WindowProgress>),
    /// Full snapshot of downloads in flight, plus ones that just finished (reported once).
    Downloads(Vec<DownloadItem>),
    /// The answer to one `Command::PeekWindow`.
    WindowPeek(WindowPeek),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    // ---- executed by the shell ----
    Quit,
    /// Opens a URI with the default handler (`https:`, `ms-settings:`, `ms-screenclip:` ...).
    OpenUri(String),
    /// Opens a file or folder with its default program. An absolute path; the host refuses
    /// anything else.
    OpenPath(String),
    /// Opens the containing folder with the file selected.
    RevealPath(String),
    /// Brings a window (by HWND value) to the foreground.
    FocusWindow(u64),
    SetAutostart(bool),
    /// Replaces the full set of registered global hotkeys.
    SetHotkeys(Vec<HotkeySpec>),
    PlaySound(Sound),
    KeepAwake(bool),
    LockWorkstation,
    DisplayOff,
    /// Hide the island from screen capture (recordings, streams) while still showing it locally.
    ExcludeFromCapture(bool),
    /// How solid the whole island is, shadow included: `Appearance::opacity`. Solid until this is sent.
    SetOpacity(f32),
    IpcReply { call: u64, response: ipc::Response },
    /// Starts an OLE drag of these file paths out of the island.
    StartDrag(Vec<String>),

    // ---- routed to providers: does nothing unless the provider named is running (`App::needs`) ----
    /// The theme provider.
    SetDarkMode(bool),
    Media { session: String, action: MediaAction },
    SetVolume(f32),
    SetMute(bool),
    SetMicMute(bool),
    SetDefaultOutput(String),
    SetAppVolume { pid: u32, level: f32 },
    SetAppMute { pid: u32, muted: bool },
    SetBrightness { monitor: String, level: f32 },
    EjectDrive(char),
    /// Puts a remembered clipboard entry (by `ClipItem::seq`) back on the clipboard. Answered by
    /// one `SysEvent::ClipboardRestored`.
    ClipboardRestore(u32),
    RequestNotificationAccess,
    DismissNotification(u32),
    /// Asks for one picture of another app's window (HWND value), scaled down to fit inside
    /// `max_width` x `max_height` physical pixels, never scaled up. Answered by one
    /// `SysEvent::WindowPeek`. Ask again for a newer picture; the provider drops requests that
    /// come faster than it can serve.
    PeekWindow { window: u64, max_width: u32, max_height: u32 },
}

/// What a module can ask the platform to watch. One provider per capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Capability {
    Presence,
    Theme,
    Media,
    Volume,
    Mic,
    Spectrum,
    AudioDevices,
    AudioSessions,
    Brightness,
    Stats,
    Power,
    LockKeys,
    Privacy,
    Network,
    Devices,
    Peripherals,
    Clipboard,
    Notifications,
    WindowProgress,
    Downloads,
    WindowPeek,
}

/// A request that arrived over the local pipe; answer it with `Command::IpcReply { call, .. }`.
#[derive(Clone, Debug, PartialEq)]
pub struct IpcCall {
    pub call: u64,
    pub request: ipc::Request,
}

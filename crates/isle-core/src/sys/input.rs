//! Shell-level events: display geometry, input, presence, theme.

use crate::color::Color;
use crate::geom::{RectI, Vec2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayInfo {
    /// 1.0 at 96 DPI (100% scaling).
    pub scale: f32,
    /// The island's monitor, in virtual-screen pixels.
    pub monitor: RectI,
    /// That monitor's work area (monitor minus taskbar/appbars), in virtual-screen pixels.
    pub work: RectI,
    pub taskbar: Option<Taskbar>,
    pub refresh_hz: f32,
}

impl Default for DisplayInfo {
    fn default() -> Self {
        let monitor = RectI { x: 0, y: 0, w: 1920, h: 1080 };
        DisplayInfo { scale: 1.0, monitor, work: monitor, taskbar: None, refresh_hz: 60.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Taskbar {
    pub edge: Edge,
    /// Virtual-screen pixels.
    pub rect: RectI,
    /// Taskbar icons are centered (the Windows 11 default) rather than left-aligned.
    pub centered: bool,
    pub auto_hide: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerKind {
    Move,
    Down(Button),
    Up(Button),
    /// In wheel notches. Positive `dy` = wheel rolled away from the user.
    Wheel { dx: f32, dy: f32 },
    /// The pointer left the island window.
    Leave,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub kind: PointerKind,
    /// Physical pixels relative to the monitor's top-left.
    pub pos: Vec2,
    pub mods: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Space,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// A printable key, as the character it produces (already layout- and shift-mapped). It
    /// comes after the same press as `Other`: one press of a printable key is two events.
    /// With Ctrl or Alt held a key types nothing, and only `Other` comes.
    Char(char),
    F(u8),
    /// Any key that has no name here, letters and digits included, as a virtual-key code.
    Other(u32),
}

/// Delivered only while the island has keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub down: bool,
    pub repeat: bool,
    pub mods: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragKind {
    Enter,
    Over,
    Leave,
    Drop,
}

/// Files being dragged over (or dropped on) the island from another app.
#[derive(Clone, Debug, PartialEq)]
pub struct DragEvent {
    pub kind: DragKind,
    /// Same convention as `PointerEvent::pos`: physical pixels relative to the monitor's top-left.
    pub pos: Vec2,
    /// Absolute file paths. Known from `Enter` on.
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub id: String,
    /// For example `Ctrl+Alt+Space` or `Win+Shift+M`.
    pub combo: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sound {
    TimerDone,
    Notify,
    Error,
}

/// What the user is doing, as far as it affects whether the island may show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresenceState {
    /// The foreground window covers the island's whole monitor (game, video, slideshow).
    pub fullscreen: bool,
    /// Windows reports a Direct3D exclusive-fullscreen app.
    pub exclusive: bool,
    /// Windows presentation mode / "do not disturb me" state.
    pub presentation: bool,
    /// Nobody can see the island: the session is locked or on the secure desktop. A display that
    /// is off does not count: a stream may be showing the desktop on a virtual display.
    pub locked: bool,
    /// Executable name of the foreground app, e.g. `chrome.exe`. Empty if unknown.
    pub foreground: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeState {
    pub dark_apps: bool,
    pub dark_system: bool,
    /// The Windows accent color.
    pub accent: Color,
}

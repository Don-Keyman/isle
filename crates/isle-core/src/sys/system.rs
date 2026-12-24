//! Machine state: load, power, keys, privacy, network, devices, brightness.

use crate::image::SharedImage;

/// Sampled about once a second while some module shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemStats {
    /// 0..=1 across all cores.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub gpu: Option<GpuStats>,
    /// Bytes per second over all real network adapters.
    pub net_down: f64,
    pub net_up: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuStats {
    pub name: String,
    /// 0..=1, the busiest engine (what Task Manager shows).
    pub load: f32,
    pub vram_used: u64,
    pub vram_total: u64,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PowerState {
    /// False on desktops; the rest is then meaningless.
    pub has_battery: bool,
    pub on_ac: bool,
    pub charging: bool,
    /// 0..=1.
    pub level: f32,
    pub saver: bool,
    pub seconds_left: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKey {
    Caps,
    Num,
    Scroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockKeys {
    pub caps: bool,
    pub num: bool,
    pub scroll: bool,
    /// The key the user just pressed; None for the initial state report.
    pub changed: Option<LockKey>,
}

/// An app that is using a sensor right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppUse {
    pub app_name: String,
    /// Full exe path, or the package family name for Store apps.
    pub id: String,
    pub icon: Option<SharedImage>,
}

/// Who is using the microphone, camera and location right now (empty lists = nobody).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrivacyState {
    pub mic: Vec<AppUse>,
    pub camera: Vec<AppUse>,
    pub location: Vec<AppUse>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetKind {
    #[default]
    None,
    Ethernet,
    Wifi,
    Cellular,
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetState {
    pub kind: NetKind,
    /// Network or SSID name.
    pub name: String,
    pub internet: bool,
    pub vpn: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceClass {
    /// A removable drive; eject it with `Command::EjectDrive(letter)`.
    Drive(char),
    Usb,
    Bluetooth,
    Audio,
    Controller,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub class: DeviceClass,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEvent {
    /// Was already there when the provider started. Sent once per device at start, before
    /// any change; something to list, never something to announce.
    Present(DeviceInfo),
    Connected(DeviceInfo),
    Disconnected(DeviceInfo),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeripheralBattery {
    pub id: String,
    pub name: String,
    pub class: DeviceClass,
    /// 0..=1.
    pub level: f32,
    pub charging: Option<bool>,
}

/// Every wireless peripheral that reports a battery level right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peripherals {
    pub devices: Vec<PeripheralBattery>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorBrightness {
    /// Stable id used by `Command::SetBrightness`.
    pub id: String,
    pub name: String,
    /// 0..=1.
    pub level: f32,
}

/// Monitors whose brightness can be controlled (laptop panel or DDC/CI). Empty = none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrightnessState {
    pub monitors: Vec<MonitorBrightness>,
}

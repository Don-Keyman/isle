//! Battery and AC state. Emits SysEvent::Power.

use crate::provider::{Provider, Sink};
use crate::util::msg_thread::{MsgThread, WM_RELAY};
use isle_core::sys::{PowerState, SysEvent};
use windows::core::{Owned, Result};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{GetSystemPowerStatus, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_POWER_SAVING_STATUS};
use windows::Win32::UI::WindowsAndMessaging::{SetTimer, DEVICE_NOTIFY_WINDOW_HANDLE, MSG, WM_TIMER};

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let thread = MsgThread::spawn("isle-power", move |hwnd| {
        // Message-only windows miss the system-wide broadcast, so ask for each setting.
        let subscriptions: Vec<_> = [GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_POWER_SAVING_STATUS]
            .iter()
            .filter_map(|guid| {
                unsafe { RegisterPowerSettingNotification(HANDLE(hwnd.0), guid, DEVICE_NOTIFY_WINDOW_HANDLE) }
                    .inspect_err(|e| log::warn!("power: {e}"))
                    .ok()
            })
            .map(|h| unsafe { Owned::new(h) })
            .collect();
        let mut last = None;
        let mut report = move || {
            let mut raw = SYSTEM_POWER_STATUS::default();
            if let Err(e) = unsafe { GetSystemPowerStatus(&mut raw) } {
                log::warn!("power: {e}");
                return;
            }
            if has_battery(&raw) {
                // Charging stops and the time estimate moves without a notification.
                unsafe { SetTimer(Some(hwnd), 1, 30_000, None) };
            }
            let Some(state) = decode(&raw) else { return };
            if last != Some(state) {
                last = Some(state);
                sink.send(SysEvent::Power(state));
            }
        };
        report();
        move |msg: &MSG| {
            let _keep = &subscriptions;
            if matches!(msg.message, WM_RELAY | WM_TIMER) {
                report();
            }
        }
    })?;
    Ok(Box::new(thread))
}

const UNKNOWN: u8 = 255;

fn has_battery(raw: &SYSTEM_POWER_STATUS) -> bool {
    const NO_BATTERY: u8 = 128;
    // UNKNOWN has every bit set, this one included.
    raw.BatteryFlag & NO_BATTERY == 0
}

/// None while there is a battery whose level Windows does not know yet.
fn decode(raw: &SYSTEM_POWER_STATUS) -> Option<PowerState> {
    const CHARGING: u8 = 8;
    let on_ac = raw.ACLineStatus == 1;
    if !has_battery(raw) {
        return Some(PowerState { on_ac, ..Default::default() });
    }
    if raw.BatteryLifePercent == UNKNOWN {
        return None;
    }
    Some(PowerState {
        has_battery: true,
        on_ac,
        charging: raw.BatteryFlag & CHARGING != 0,
        level: raw.BatteryLifePercent.min(100) as f32 / 100.0,
        saver: raw.SystemStatusFlag == 1,
        seconds_left: (raw.BatteryLifeTime != u32::MAX).then_some(raw.BatteryLifeTime),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_battery_states() {
        let laptop = SYSTEM_POWER_STATUS { ACLineStatus: 0, BatteryFlag: 1, BatteryLifePercent: 80, SystemStatusFlag: 1, BatteryLifeTime: 3600, BatteryFullLifeTime: 0 };
        let s = decode(&laptop).unwrap();
        assert_eq!(s, PowerState { has_battery: true, on_ac: false, charging: false, level: 0.8, saver: true, seconds_left: Some(3600) });
        let s = decode(&SYSTEM_POWER_STATUS { ACLineStatus: 1, BatteryFlag: 9, BatteryLifeTime: u32::MAX, ..laptop }).unwrap();
        assert!(s.on_ac && s.charging && s.seconds_left.is_none());
        assert_eq!(decode(&SYSTEM_POWER_STATUS { BatteryLifePercent: 255, ..laptop }), None);
        for flag in [128, 255] {
            let s = decode(&SYSTEM_POWER_STATUS { ACLineStatus: 1, BatteryFlag: flag, BatteryLifePercent: 255, ..laptop });
            assert_eq!(s, Some(PowerState { on_ac: true, ..Default::default() }));
        }
    }
}

//! Windows light/dark mode and accent color. Emits SysEvent::Theme; executes Command::SetDarkMode.

use crate::provider::{Provider, Sink};
use isle_core::color::Color;
use isle_core::sys::{Command, SysEvent, ThemeState};
use std::mem::size_of;
use std::thread::JoinHandle;
use windows::core::{w, Error, Owned, Result, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, HANDLE, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const DWM: PCWSTR = w!(r"Software\Microsoft\Windows\DWM");
const APPS: PCWSTR = w!("AppsUseLightTheme");
const SYSTEM: PCWSTR = w!("SystemUsesLightTheme");

struct Theme {
    stop: Owned<HANDLE>,
    join: Option<JoinHandle<()>>,
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let stop = unsafe { Owned::new(CreateEventW(None, true, false, None)?) };
    let raw = stop.0 as usize; // HANDLE is not Send; `Theme` keeps it open until the thread is joined
    let body = move || {
        if let Err(e) = watch(HANDLE(raw as _), &sink) {
            log::warn!("theme: {e}");
        }
    };
    let join = std::thread::Builder::new().name("isle-theme".into()).spawn(body).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    Ok(Box::new(Theme { stop, join: Some(join) }))
}

impl Provider for Theme {
    fn command(&mut self, cmd: &Command) {
        if let Command::SetDarkMode(dark) = cmd {
            set_dark(*dark);
        }
    }

    fn alive(&self) -> bool {
        self.join.as_ref().is_some_and(|join| !join.is_finished())
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        if let Err(e) = unsafe { SetEvent(*self.stop) } {
            log::warn!("theme: {e}");
            return; // joining would hang
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn watch(stop: HANDLE, sink: &Sink) -> Result<()> {
    let keys = [open(PERSONALIZE)?, open(DWM)?];
    let changed = unsafe { Owned::new(CreateEventW(None, false, false, None)?) };
    // Armed before reading, so a change in between is not lost.
    for key in &keys {
        arm(key, *changed)?;
    }
    let mut last = None;
    loop {
        let state = ThemeState {
            dark_apps: read(PERSONALIZE, APPS) == Some(0),
            dark_system: read(PERSONALIZE, SYSTEM) == Some(0),
            accent: accent(read(DWM, w!("AccentColor"))),
        };
        if last != Some(state) {
            last = Some(state);
            sink.send(SysEvent::Theme(state));
        }
        let woke = unsafe { WaitForMultipleObjects(&[stop, *changed], false, INFINITE) };
        if woke.0 != WAIT_OBJECT_0.0 + 1 {
            return Ok(()); // told to stop, or the wait itself failed
        }
        for key in &keys {
            arm(key, *changed)?;
        }
    }
}

fn open(path: PCWSTR) -> Result<Owned<HKEY>> {
    let mut key = HKEY::default();
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_NOTIFY, &mut key).ok()?;
        Ok(Owned::new(key))
    }
}

/// One notification per call. Both keys share the event, so each wake re-arms both.
fn arm(key: &Owned<HKEY>, event: HANDLE) -> Result<()> {
    unsafe { RegNotifyChangeKeyValue(**key, false, REG_NOTIFY_CHANGE_LAST_SET, Some(event), true) }.ok()
}

fn read(path: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, path, name, RRF_RT_REG_DWORD, None, Some(&mut value as *mut _ as _), Some(&mut size)) };
    status.is_ok().then_some(value)
}

/// `AccentColor` is stored as 0xAABBGGRR. Without one, the Windows default blue.
fn accent(abgr: Option<u32>) -> Color {
    abgr.map_or(Color::hex(0x0078D4), |v| Color::hex((v & 0xff) << 16 | v & 0xff00 | (v >> 16) & 0xff))
}

fn set_dark(dark: bool) {
    let light = u32::from(!dark);
    for name in [APPS, SYSTEM] {
        let status = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, PERSONALIZE, name, REG_DWORD.0, Some(&light as *const _ as _), size_of::<u32>() as u32)
        };
        if let Err(e) = status.ok() {
            log::warn!("theme: {e}");
            return;
        }
    }
    // Waits on every top-level window, the island's included, so not on the caller's thread.
    std::thread::spawn(|| unsafe {
        let area = LPARAM(w!("ImmersiveColorSet").0 as isize);
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), area, SMTO_ABORTIFHUNG, 200, None);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_is_abgr() {
        assert_eq!(accent(Some(0xff112233)), Color::hex(0x332211));
        assert_eq!(accent(None), Color::hex(0x0078D4));
    }

    /// Run by hand on a real desktop: the probe cannot tell the fallback from a stock blue accent.
    #[test]
    #[ignore = "reads this machine's settings"]
    fn finds_the_values_on_this_machine() {
        for (path, name) in [(PERSONALIZE, APPS), (PERSONALIZE, SYSTEM), (DWM, w!("AccentColor"))] {
            assert!(read(path, name).is_some());
        }
    }
}

//! Caps/Num/Scroll Lock state and changes. Emits SysEvent::LockKeys.
//!
//! Raw input is registered per process: nothing else in this process may register for
//! keyboards, or this provider goes deaf.

use crate::provider::{Provider, Sink};
use crate::util::msg_thread::MsgThread;
use isle_core::sys::{LockKey, LockKeys, SysEvent};
use std::mem::size_of;
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::{MSG, RI_KEY_BREAK, WM_INPUT};

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let thread = MsgThread::spawn("isle-lockkeys", move |hwnd| {
        let sub = KeyboardSink::new(hwnd);
        let mut last = read();
        if let Some(state) = last {
            sink.send(SysEvent::LockKeys(state));
        }
        move |msg: &MSG| {
            let _keep = &sub;
            if msg.message == WM_INPUT {
                if let Some(key) = released_lock_key(HRAWINPUT(msg.lParam.0 as _)) {
                    let now = read();
                    let changed = last.zip(now).and_then(|(last, now)| changed_key(last, now, key));
                    if let Some(state) = now {
                        last = now;
                        if changed.is_some() {
                            sink.send(SysEvent::LockKeys(LockKeys { changed, ..state }));
                        }
                    }
                }
            }
        }
    })?;
    Ok(Box::new(thread))
}

struct KeyboardSink;

impl KeyboardSink {
    fn new(hwnd: HWND) -> KeyboardSink {
        register(RIDEV_INPUTSINK, hwnd);
        KeyboardSink
    }
}

impl Drop for KeyboardSink {
    fn drop(&mut self) {
        register(RIDEV_REMOVE, HWND::default()); // removal requires a null window
    }
}

fn register(flags: RAWINPUTDEVICE_FLAGS, hwnd: HWND) {
    // Usage page 1, usage 6: keyboards.
    let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: flags, hwndTarget: hwnd };
    if let Err(e) = unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) } {
        log::warn!("lockkeys: {e}");
    }
}

fn released_lock_key(handle: HRAWINPUT) -> Option<LockKey> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let read = unsafe { GetRawInputData(handle, RID_INPUT, Some(&mut input as *mut _ as _), &mut size, header) };
    if read == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    let keyboard = unsafe { input.data.keyboard };
    lock_key(keyboard.VKey, keyboard.Flags)
}

/// The lock key this event releases, if it is one. Nothing else about the keystroke is looked at.
fn lock_key(vkey: u16, flags: u16) -> Option<LockKey> {
    if flags as u32 & RI_KEY_BREAK == 0 {
        return None;
    }
    match VIRTUAL_KEY(vkey) {
        VK_CAPITAL => Some(LockKey::Caps),
        VK_NUMLOCK => Some(LockKey::Num),
        VK_SCROLL => Some(LockKey::Scroll),
        _ => None,
    }
}

/// The key whose state differs, the one just released first. None when the press toggled
/// nothing, as with Caps Lock remapped to Ctrl.
fn changed_key(last: LockKeys, now: LockKeys, released: LockKey) -> Option<LockKey> {
    let differs = |key: &LockKey| match key {
        LockKey::Caps => last.caps != now.caps,
        LockKey::Num => last.num != now.num,
        LockKey::Scroll => last.scroll != now.scroll,
    };
    [released, LockKey::Caps, LockKey::Num, LockKey::Scroll].into_iter().find(differs)
}

/// The current toggle states, with `changed: None`.
fn read() -> Option<LockKeys> {
    // A thread's key state only advances as it reads keyboard messages, which ours never
    // gets; a new thread starts with the current state.
    let states = || {
        let on = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } & 1 != 0;
        LockKeys { caps: on(VK_CAPITAL), num: on(VK_NUMLOCK), scroll: on(VK_SCROLL), changed: None }
    };
    let state = std::thread::Builder::new().spawn(states).ok().and_then(|t| t.join().ok());
    if state.is_none() {
        log::warn!("lockkeys: cannot read the key state");
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lock_key_releases_count() {
        assert_eq!(lock_key(0x14, 1), Some(LockKey::Caps));
        assert_eq!(lock_key(0x90, 1 | 2), Some(LockKey::Num)); // with the E0 prefix bit
        assert_eq!(lock_key(0x91, 1), Some(LockKey::Scroll));
        assert_eq!(lock_key(0x14, 0), None); // key down
        assert_eq!(lock_key(0x41, 1), None); // the letter A
    }

    #[test]
    fn only_a_changed_state_counts() {
        let off = LockKeys::default();
        let caps = LockKeys { caps: true, ..off };
        assert_eq!(changed_key(off, caps, LockKey::Caps), Some(LockKey::Caps));
        assert_eq!(changed_key(caps, off, LockKey::Caps), Some(LockKey::Caps));
        assert_eq!(changed_key(off, off, LockKey::Caps), None); // remapped key
        assert_eq!(changed_key(off, caps, LockKey::Num), Some(LockKey::Caps));
        let both = LockKeys { num: true, ..caps };
        assert_eq!(changed_key(off, both, LockKey::Num), Some(LockKey::Num));
    }
}

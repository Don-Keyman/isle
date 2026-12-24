//! Global hotkeys: combos such as `Ctrl+Alt+Space` registered on the island window.

use isle_core::sys::{HotkeySpec, Key};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// A key by name, as written in hotkey combos and `debug.key`: `Space`, `F11`, `A`, `7`.
pub(super) fn parse_key(name: &str) -> Option<Key> {
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "escape" | "esc" => Key::Escape,
        "enter" | "return" => Key::Enter,
        "space" => Key::Space,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => {
            let function = lower.strip_prefix('f').and_then(|n| n.parse().ok()).filter(|n| (1..=24).contains(n));
            let mut chars = name.chars();
            match (function, chars.next(), chars.next()) {
                (Some(n), ..) => Key::F(n),
                (None, Some(c), None) => Key::Char(c),
                _ => return None,
            }
        }
    })
}

/// `Ctrl+Alt+Space` to (modifier bits, virtual-key code). None if it is not a usable hotkey.
// shortcut: punctuation keys are not accepted because their key codes depend on the keyboard
// layout; map them with VkKeyScanW if the settings UI ever offers them.
pub(super) fn parse_combo(combo: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in combo.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" => mods |= MOD_WIN,
            _ if key.is_none() => key = Some(parse_key(part)?),
            _ => return None, // two keys
        }
    }
    let key = key?;
    let vk = match key {
        Key::Char(c) if c.is_ascii_alphanumeric() => VIRTUAL_KEY(c.to_ascii_uppercase() as u16),
        Key::F(n) => VIRTUAL_KEY(VK_F1.0 + n as u16 - 1),
        Key::Escape => VK_ESCAPE,
        Key::Enter => VK_RETURN,
        Key::Space => VK_SPACE,
        Key::Tab => VK_TAB,
        Key::Backspace => VK_BACK,
        Key::Delete => VK_DELETE,
        Key::Left => VK_LEFT,
        Key::Right => VK_RIGHT,
        Key::Up => VK_UP,
        Key::Down => VK_DOWN,
        Key::Home => VK_HOME,
        Key::End => VK_END,
        Key::PageUp => VK_PRIOR,
        Key::PageDown => VK_NEXT,
        _ => return None,
    };
    // A bare key, or one with only Shift, would take ordinary typing away from every app.
    let safe = mods.0 & (MOD_CONTROL | MOD_ALT | MOD_WIN).0 != 0 || matches!(key, Key::F(_));
    safe.then_some((mods, vk.0 as u32))
}

/// First `RegisterHotKey` id; spec number `i` gets `FIRST_ID + i`.
pub(super) const FIRST_ID: i32 = 0x1500;

#[derive(Default)]
pub(super) struct Hotkeys {
    /// (id given to Windows, `HotkeySpec::id`)
    registered: Vec<(i32, String)>,
}

impl Hotkeys {
    /// Replaces every registered hotkey. A combo that does not parse, or that another app
    /// already holds, is logged and skipped; the ids of those are returned. Must run on the
    /// thread that owns `hwnd`.
    pub fn set(&mut self, hwnd: HWND, specs: &[HotkeySpec]) -> Vec<String> {
        let mut refused = Vec::new();
        for (id, _) in self.registered.drain(..) {
            let _ = unsafe { UnregisterHotKey(Some(hwnd), id) };
        }
        // An empty combo means "unbound".
        for (i, spec) in specs.iter().enumerate().filter(|(_, spec)| !spec.combo.is_empty()) {
            let Some((mods, vk)) = parse_combo(&spec.combo) else {
                // Not the text itself: the setting takes any, of any length.
                let length = spec.combo.chars().count();
                log::warn!("hotkey {}: {length} characters that are not a usable combination", spec.id);
                refused.push(spec.id.clone());
                continue;
            };
            let id = FIRST_ID + i as i32;
            match unsafe { RegisterHotKey(Some(hwnd), id, mods | MOD_NOREPEAT, vk) } {
                Ok(()) => self.registered.push((id, spec.id.clone())),
                Err(e) => {
                    log::warn!("hotkey {} ({}) is not available: {e}", spec.id, spec.combo);
                    refused.push(spec.id.clone());
                }
            }
        }
        refused
    }

    /// The `HotkeySpec::id` behind a `WM_HOTKEY` wparam, if it is one of ours.
    pub fn fired(&self, wparam: usize) -> Option<&str> {
        self.registered.iter().find(|(id, _)| *id as usize == wparam).map(|(_, spec)| spec.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_STYLE};

    fn combo(text: &str) -> Option<(u32, u32)> {
        parse_combo(text).map(|(mods, vk)| (mods.0, vk))
    }

    #[test]
    fn parses_modifiers_and_keys_in_any_case_and_order() {
        let (ctrl, alt, shift, win) = (MOD_CONTROL.0, MOD_ALT.0, MOD_SHIFT.0, MOD_WIN.0);
        assert_eq!(combo("Ctrl+Alt+Space"), Some((ctrl | alt, 0x20)));
        assert_eq!(combo("Win+Shift+M"), Some((win | shift, 'M' as u32)));
        assert_eq!(combo("alt + control + m"), Some((ctrl | alt, 'M' as u32)));
        assert_eq!(combo("Ctrl+7"), Some((ctrl, '7' as u32)));
        assert_eq!(combo("Ctrl+Alt+Shift+F11"), Some((ctrl | alt | shift, 0x7A)));
        assert_eq!(combo("F24"), Some((0, 0x87)));
        assert_eq!(combo("Ctrl+PageDown"), Some((ctrl, 0x22)));
        assert_eq!(combo("Ctrl+Esc"), Some((ctrl, 0x1B)));
    }

    #[test]
    fn rejects_what_cannot_be_a_hotkey() {
        for bad in
            ["", "Ctrl", "Ctrl+Alt", "A", "Shift+A", "Space", "Ctrl+A+B", "Ctrl+Nope", "Ctrl++", "Ctrl+F25", "Ctrl+é"]
        {
            assert_eq!(combo(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn key_names() {
        assert_eq!(parse_key("Escape"), Some(Key::Escape));
        assert_eq!(parse_key("f5"), Some(Key::F(5)));
        assert_eq!(parse_key("a"), Some(Key::Char('a')));
        assert_eq!(parse_key("A"), Some(Key::Char('A')));
        assert_eq!(parse_key("f"), Some(Key::Char('f')));
        assert_eq!(parse_key("é"), Some(Key::Char('é')));
        assert_eq!(parse_key("F0"), None);
        assert_eq!(parse_key("nope"), None);
        assert_eq!(parse_key(""), None);
    }

    /// Registers a real global hotkey for a moment. Nothing presses it: the check is that
    /// Windows accepts the registration and that its id maps back to the spec.
    #[test]
    fn registers_maps_and_unregisters_a_real_hotkey() {
        let spec = |id: &str, combo: &str| HotkeySpec { id: id.into(), combo: combo.into() };
        let style = WINDOW_STYLE(0);
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                style,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        let hwnd = hwnd.expect("message-only window");
        // The same combination, registered directly under another id.
        let take = || unsafe { RegisterHotKey(Some(hwnd), 1, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x7A) };
        let release = || unsafe { UnregisterHotKey(Some(hwnd), 1) };
        if take().is_err() {
            eprintln!("skipped: another app holds Ctrl+Alt+Shift+F11");
            return;
        }
        release().unwrap();
        let mut hotkeys = Hotkeys::default();

        let set = [spec("unbound", ""), spec("broken", "Ctrl+Nope"), spec("test", "Ctrl+Alt+Shift+F11")];
        assert_eq!(hotkeys.set(hwnd, &set), ["broken"], "no combination at all is not a refused one");
        // The same combination twice: Windows refuses the second.
        let twice = [spec("test", "Ctrl+Alt+Shift+F11"), spec("again", "Ctrl+Alt+Shift+F11")];
        assert_eq!(hotkeys.set(hwnd, &twice), ["again"]);
        assert_eq!(hotkeys.set(hwnd, &set), ["broken"]);
        assert_eq!(hotkeys.registered, [(FIRST_ID + 2, "test".to_string())]);
        assert_eq!(hotkeys.fired((FIRST_ID + 2) as usize), Some("test"));
        assert_eq!(hotkeys.fired(FIRST_ID as usize), None);
        assert!(take().is_err(), "while it is held, nobody else can take the combination");

        assert_eq!(hotkeys.set(hwnd, &[]), [""; 0]);
        assert!(hotkeys.registered.is_empty());
        assert_eq!(hotkeys.fired((FIRST_ID + 2) as usize), None);
        assert!(take().is_ok(), "once released, it can be taken again");
        release().unwrap();
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

//! The Shortcuts page of Settings: every action of the island and of the modules that are
//! on, each with the keys that trigger it from anywhere in Windows.
//!
//! A click on a row makes it wait for keys, and the next combination pressed becomes its
//! shortcut. A press that the platform could not register, or that would take an ordinary
//! key away from every other app, is refused with the reason, and the row goes on
//! waiting. Backspace takes the shortcut away. Escape ends the waiting and changes
//! nothing; so does a click anywhere else.
//!
//! While a row waits the island registers no hotkey and hands Escape to this page instead
//! of closing the view (`Host::capture_keys`, said by `Views::draw`): a combination that
//! is bound already is then read here like any other, instead of running its action.

use super::super::host::Host;
use super::settings::{lit, page, words, Line, BLEED};
use crate::geom::Rect;
use crate::gfx::{Align, TextStyle};
use crate::sys::{Key, KeyEvent, Modifiers};
use crate::ui::{Ui, THEME};

/// The row that is waiting for keys.
pub struct Capture {
    /// The action, as the config file names it: `toggle`, `media.play`.
    action: String,
    /// What the row says under its name: what to do, or why the last press was refused.
    says: &'static str,
}

const WAITING: &str = "Press a combination. Backspace clears, Escape cancels.";
const BARE: &str = "Needs Ctrl, Alt or Win, so that typing keeps working.";
const UNUSABLE: &str = "That key cannot be part of a shortcut.";
/// What a row says under its name while nothing waits: that its shortcut does not work, or
/// what a function key without Ctrl, Alt or Win costs.
const TAKEN: &str = "Windows or another app already uses this.";
const ALONE: &str = "This key no longer reaches other apps while Isle runs.";
#[cfg(test)]
pub(super) const CAPTIONS: [&str; 5] = [WAITING, BARE, UNUSABLE, TAKEN, ALONE];

/// What one key press means to a row that waits for its shortcut.
#[derive(Debug, PartialEq)]
enum Pressed {
    /// A modifier going down, or a key repeating: the combination is still to come.
    Nothing,
    /// The waiting is over, and nothing changes.
    Cancel,
    /// The action is to lose its shortcut.
    Clear,
    /// A combination the platform can register, written as it goes into the config file.
    Bind(String),
    Refused(&'static str),
}

/// Reads a key press as a shortcut. The words it writes are the ones the platform's
/// `parse_combo` reads (`isle-win/src/host/hotkeys.rs`), and it refuses what that refuses:
/// a combination needs Ctrl, Alt or Win unless its key is a function key, because a bare
/// key, or one with only Shift, would never again reach the app it was typed into. For the
/// same reason it refuses Alt+F4 and Ctrl with a letter, which every app has a use for.
fn pressed(event: KeyEvent) -> Pressed {
    let Modifiers { ctrl, alt, shift, win } = event.mods;
    let strong = ctrl || alt || win;
    let name = match event.key {
        _ if event.repeat => return Pressed::Nothing,
        // (with whatever is held: no shortcut has Escape in it)
        Key::Escape => return Pressed::Cancel,
        Key::Backspace if !strong => return Pressed::Clear,
        Key::Char(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        // A key that types nothing arrives as its key code, and with Ctrl or Alt held no
        // key types anything. The codes of letters and digits are the characters themselves.
        Key::Other(code @ (0x30..=0x39 | 0x41..=0x5A)) => (code as u8 as char).to_string(),
        // Shift, Ctrl, Alt and Win themselves, by either hand.
        Key::Other(0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) => return Pressed::Nothing,
        Key::F(n @ 1..=24) => format!("F{n}"),
        Key::Space => "Space".into(),
        Key::Enter => "Enter".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Left => "Left".into(),
        Key::Right => "Right".into(),
        Key::Up => "Up".into(),
        Key::Down => "Down".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Char(_) | Key::Other(_) | Key::F(_) => return Pressed::Refused(UNUSABLE),
    };
    if !strong && !matches!(event.key, Key::F(_)) {
        return Pressed::Refused(BARE);
    }
    let letter = name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic());
    match (ctrl, alt, shift, win) {
        (false, true, false, false) if name == "F4" => return Pressed::Refused(WAITING),
        (true, false, false, false) if letter => return Pressed::Refused(WAITING),
        _ => {}
    }
    let held = [(ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+"), (win, "Win+")];
    Pressed::Bind(held.iter().filter(|(down, _)| *down).map(|(_, name)| *name).chain([name.as_str()]).collect())
}

/// True if two combinations are the same keys, in whatever order and case they are written.
// shortcut: other spellings the platform reads (Control, Esc, Return, Del) count as other
// keys here; only a file edited by hand has them. Teach this the platform's names if two
// actions are ever found sharing a combination because of it.
fn same(a: &str, b: &str) -> bool {
    let keys = |combo: &str| {
        let mut keys: Vec<String> = combo.split('+').map(|key| key.trim().to_ascii_lowercase()).collect();
        keys.sort();
        keys
    };
    keys(a) == keys(b)
}

/// A saved combination as the words on its key caps. One that this page would not have
/// written (too many keys, or names longer than any key's) is shown whole, on one cap.
fn caps(combo: &str) -> Vec<&str> {
    let keys: Vec<&str> = combo.split('+').map(str::trim).filter(|key| !key.is_empty()).collect();
    if keys.len() > 5 || keys.iter().any(|key| key.chars().count() > 9) {
        vec![combo.trim()]
    } else {
        keys
    }
}

/// Whether a saved combination is a function key and nothing else.
fn is_alone(combo: &str) -> bool {
    let key = combo.trim().strip_prefix(['F', 'f']).and_then(|n| n.parse::<u8>().ok());
    key.is_some_and(|n| (1..=24).contains(&n))
}

struct Action {
    id: String,
    label: &'static str,
}

/// The island's own actions, then those of each module that is on, under its name.
fn lines(host: &Host) -> Vec<Line<Action>> {
    let mut lines = vec![Line::Title("Island")];
    lines.extend(super::super::ACTIONS.iter().map(|(id, label)| Line::Row(Action { id: id.to_string(), label })));
    for module in host.modules().filter(|module| module.enabled && !module.meta.hidden && !module.hotkeys.is_empty()) {
        lines.push(Line::Title(module.meta.name));
        let actions = module.hotkeys.iter().map(|(id, label)| Action { id: format!("{}.{id}", module.meta.id), label });
        lines.extend(actions.map(Line::Row));
    }
    lines
}

pub fn draw(ui: &mut Ui, host: &mut Host, area: Rect, capture: &mut Option<Capture>) {
    let lines = lines(host);
    // (a row waits only while it is listed: its module may have been switched off meanwhile)
    let listed = |id: &str| lines.iter().any(|line| matches!(line, Line::Row(action) if action.id == id));
    capture.take_if(|waiting| !listed(&waiting.action));

    let mut decided = false;
    if let Some(waiting) = capture.as_mut() {
        for key in ui.input().keys.clone() {
            let id = waiting.action.clone();
            match pressed(key) {
                Pressed::Nothing => continue,
                Pressed::Refused(why) => {
                    waiting.says = why;
                    continue;
                }
                Pressed::Cancel => {}
                Pressed::Clear => host.edit(move |config| drop(config.hotkeys.remove(&id))),
                // A combination triggers one action: whatever else had it, listed here or not, loses it.
                Pressed::Bind(combo) => host.edit(move |config| {
                    config.hotkeys.retain(|_, taken| !same(taken, &combo));
                    config.hotkeys.insert(id, combo);
                }),
            }
            decided = true;
            break;
        }
    }
    if decided {
        *capture = None;
    }

    let mut touched = false;
    // while one row waits, everything else steps back
    let others = if capture.is_some() { 0.4 } else { 1.0 };
    page(ui, "shortcuts", area, &lines, others, |ui, action, row| {
        let says = capture.as_ref().filter(|waiting| waiting.action == action.id).map(|waiting| waiting.says);
        let fade = if says.is_some() { 1.0 } else { others };
        let target = Rect { x: row.x - BLEED, w: row.w + 2.0 * BLEED, ..row };
        let response = match says {
            Some(_) => {
                ui.canvas().fill_rrect(target, THEME.radius_small, THEME.tile_hover);
                ui.canvas().stroke_rrect(target.inset(0.5), THEME.radius_small, 1.0, THEME.ink);
                ui.interact_with_radius(&action.id, target, THEME.radius_small)
            }
            None => lit(ui, &action.id, target),
        };
        touched |= response.pressed || response.clicked;
        // shortcut: the row waits also when Windows has refused the island the keyboard, and
        // then no key reaches it (the hotkeys are back when Settings closes, 0.4 s after the
        // pointer has left). The page is not told; decline to wait, and say why, once `Host`
        // says whether the view holds the keyboard.
        if response.clicked {
            *capture = says.is_none().then(|| Capture { action: action.id.clone(), says: WAITING });
        }

        let combo = host.config.hotkeys.get(&action.id).map_or("", String::as_str);
        let keys = if says.is_some() { vec!["Press keys"] } else { caps(combo) };
        let taken = says.is_none() && host.refused(&action.id);
        // (the caps of a shortcut that does nothing are dimmed)
        let cap_fade = if taken { 0.4 * fade } else { fade };
        let style = TextStyle { color: THEME.ink.fade(cap_fade), ..THEME.primary(THEME.small) };
        let mut right = row.right();
        for key in keys.iter().rev() {
            let width = (ui.measure(key, &style).w + 16.0).ceil().min(200.0);
            let cap = Rect { x: right - width, y: row.center().y - 12.0, w: width, h: 24.0 };
            ui.canvas().fill_rrect(cap, THEME.radius_small, THEME.tile.fade(cap_fade));
            ui.label_in(cap.inset_xy(6.0, 0.0), key, Align::Center, &style);
            right = cap.x - 4.0;
        }
        if keys.is_empty() {
            right -= ui.label_in(row, "Not set", Align::Right, &TextStyle { color: THEME.mute.fade(fade), ..THEME.secondary(THEME.small) }).w;
        }
        let caption = says.unwrap_or(match taken {
            true => TAKEN,
            false if is_alone(combo) => ALONE,
            false => "",
        });
        words(ui, Rect { w: right - 12.0 - row.x, ..row }, action.label, caption, THEME.ink.fade(fade));
    });
    if ui.input().pressed && !touched {
        *capture = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, held: &str) -> Pressed {
        let mods = Modifiers { ctrl: held.contains('c'), alt: held.contains('a'), shift: held.contains('s'), win: held.contains('w') };
        pressed(KeyEvent { key, down: true, repeat: false, mods })
    }

    fn bound(combo: &str) -> Pressed {
        Pressed::Bind(combo.into())
    }

    #[test]
    fn a_combination_is_written_as_the_platform_reads_it() {
        assert_eq!(press(Key::Space, "ca"), bound("Ctrl+Alt+Space"));
        // with Ctrl or Alt held a letter arrives as its key code, since it types nothing
        assert_eq!(press(Key::Other(0x4D), "ca"), bound("Ctrl+Alt+M"));
        assert_eq!(press(Key::Other(0x37), "c"), bound("Ctrl+7"));
        assert_eq!(press(Key::Char('m'), "a"), bound("Alt+M"));
        assert_eq!(press(Key::Char('M'), "ws"), bound("Shift+Win+M"));
        assert_eq!(press(Key::Other(0x5A), "casw"), bound("Ctrl+Alt+Shift+Win+Z"));
        assert_eq!(press(Key::F(11), "cas"), bound("Ctrl+Alt+Shift+F11"));
        assert_eq!(press(Key::F(24), ""), bound("F24"), "a function key types nothing, so it may stand alone");
        assert_eq!(press(Key::F(5), "s"), bound("Shift+F5"));
        assert_eq!((press(Key::F(4), "ca"), press(Key::F(4), "")), (bound("Ctrl+Alt+F4"), bound("F4")));
        assert_eq!((press(Key::Char('c'), "cs"), press(Key::Other(0x43), "a")), (bound("Ctrl+Shift+C"), bound("Alt+C")));
        assert_eq!(press(Key::Backspace, "c"), bound("Ctrl+Backspace"));
        let named = [
            (Key::Enter, "Enter"),
            (Key::Tab, "Tab"),
            (Key::Delete, "Delete"),
            (Key::Left, "Left"),
            (Key::Right, "Right"),
            (Key::Up, "Up"),
            (Key::Down, "Down"),
            (Key::Home, "Home"),
            (Key::End, "End"),
            (Key::PageUp, "PageUp"),
            (Key::PageDown, "PageDown"),
        ];
        for (key, name) in named {
            assert_eq!(press(key, "w"), bound(&format!("Win+{name}")));
        }
        // every word that can come out is one `parse_combo` and `parse_key` know, in any case
        let known = "ctrl alt shift win space enter tab backspace delete left right up down home end pageup pagedown";
        let every = (0x30..=0x5A).map(Key::Other).chain((1..=24).map(Key::F)).chain(named.map(|(key, _)| key)).chain([Key::Space, Key::Backspace]);
        for key in every {
            let Pressed::Bind(combo) = press(key, "casw") else { continue };
            for word in combo.split('+').map(str::to_ascii_lowercase) {
                let function = word.strip_prefix('f').and_then(|n| n.parse().ok()).is_some_and(|n: u8| (1..=24).contains(&n));
                let character = word.len() == 1 && word.chars().all(|c| c.is_ascii_alphanumeric());
                assert!(known.split(' ').any(|name| name == word) || function || character, "{word:?} in {combo:?}");
            }
        }
    }

    #[test]
    fn what_would_take_a_key_away_from_typing_is_refused() {
        // a letter typed arrives twice, as its key and as its character: neither may bind
        for held in ["", "s"] {
            for key in [Key::Other(0x41), Key::Char('a'), Key::Char('A'), Key::Other(0x30), Key::Char('7')] {
                assert_eq!(press(key, held), Pressed::Refused(BARE), "{key:?} with {held:?}");
            }
            for key in [Key::Space, Key::Enter, Key::Tab, Key::Delete, Key::Left, Key::Up, Key::Home, Key::PageDown] {
                assert_eq!(press(key, held), Pressed::Refused(BARE), "{key:?} with {held:?}");
            }
        }
        // what every app has a use for: closing it, and copy, paste, undo and the rest
        for (key, held) in [(Key::F(4), "a"), (Key::Other(0x43), "c"), (Key::Char('c'), "c"), (Key::Char('Z'), "c")] {
            assert_eq!(press(key, held), Pressed::Refused(WAITING), "{key:?} with {held:?}");
        }
        // keys the platform has no name for: punctuation, the number pad, letters beyond A to Z
        for held in ["", "c", "ca", "w"] {
            let nameless = [Key::Other(0xBA), Key::Char(';'), Key::Other(0x60), Key::Char('é'), Key::Char('я'), Key::Other(0x2D)];
            for key in nameless.into_iter().chain([Key::F(0), Key::F(25)]) {
                assert_eq!(press(key, held), Pressed::Refused(UNUSABLE), "{key:?} with {held:?}");
            }
        }
        // modifiers on their way down, and a key held until it repeats, are not presses yet
        for code in [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA2, 0xA5] {
            assert_eq!(press(Key::Other(code), "cs"), Pressed::Nothing, "{code:#x}");
        }
        let repeat = KeyEvent { key: Key::Other(0x4D), down: true, repeat: true, mods: Modifiers { ctrl: true, ..Default::default() } };
        assert_eq!(pressed(repeat), Pressed::Nothing);
        // Escape ends the waiting, whatever is held with it; held until it repeats it says nothing more
        for held in ["", "c", "s", "casw"] {
            assert_eq!(press(Key::Escape, held), Pressed::Cancel, "{held:?}");
        }
        assert_eq!(pressed(KeyEvent { key: Key::Escape, repeat: true, ..repeat }), Pressed::Nothing);
        // Backspace alone, or with Shift, takes the shortcut away
        assert_eq!(press(Key::Backspace, ""), Pressed::Clear);
        assert_eq!(press(Key::Backspace, "s"), Pressed::Clear);
    }

    #[test]
    fn combinations_compare_by_their_keys_and_show_as_key_caps() {
        assert!(is_alone("F9") && is_alone(" f24 ") && !is_alone("F25") && !is_alone("Shift+F9") && !is_alone("") && !is_alone("F"));
        assert!(same("Ctrl+Alt+M", "alt + ctrl + m") && same("F5", "f5"));
        assert!(!same("Ctrl+Alt+M", "Ctrl+M") && !same("Ctrl+M", "Ctrl+N") && !same("Ctrl+M", ""));
        assert_eq!(caps("Ctrl+Alt+Space"), ["Ctrl", "Alt", "Space"]);
        assert_eq!(caps(" ctrl + alt+shift+win + pagedown "), ["ctrl", "alt", "shift", "win", "pagedown"]);
        assert_eq!(caps(""), [""; 0]);
        assert_eq!(caps("+ +"), [""; 0]);
        assert_eq!(caps("a+b+c+d+e+f"), ["a+b+c+d+e+f"], "more keys than a combination has");
        assert_eq!(caps(" Ctrl+Scroll Lock "), ["Ctrl+Scroll Lock"], "a name longer than any key's");
    }
}

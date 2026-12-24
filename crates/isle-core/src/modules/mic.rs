//! Microphone: says so in the pill when the default microphone is muted or goes live,
//! naming it (a PC can have several, and a call need not use the one people think of),
//! and offers a hotkey that switches between the two.

use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::color::Color;
use crate::geom::{size, Size};
use crate::gfx::{look, Gfx, Icon};
use crate::sim::Sim;
use crate::sys::{Capability, Command, MicState, SysEvent};
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "mic",
    name: "Microphone",
    about: "Shows when the microphone is muted or live.",
    icon: Icon::Mic,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Mic::default())
}

/// How long the pill shows a change.
const SHOWN: f64 = 2.0;
/// Space between the icon and the words.
const GAP: f32 = 8.0;
/// The longest name of a microphone the pill makes room for.
const NAME_MAX: f32 = 220.0;
/// Windows has two default microphones. What is said when the one that is open is muted and the other is missing.
pub(super) const ONE_MUTED: &str = "One microphone muted, another not reachable";
/// What is said when there is a microphone and none is open.
pub(super) const UNREACHABLE: &str = "Microphone could not be reached";

#[derive(Default)]
struct Mic {
    /// There is a microphone, as of the last report.
    present: bool,
    /// What Windows calls it. May say nothing.
    name: String,
    /// There is one that could not be reached, as of the last report.
    partial: bool,
    /// Whether the last microphone that was there was muted, and if so, whether another one was missing.
    /// None until one has been reported.
    muted: Option<(bool, bool)>,
    /// When the pill last had something to say.
    changed: Option<f64>,
}

impl Mic {
    /// What the pill says: icon, signal color, words.
    fn notice(&self) -> (Icon, Color, &'static str) {
        match self.muted.filter(|_| self.present) {
            // (neither coral nor the privacy dot's amber: whether the other one hears anything is not known)
            Some((true, true)) => (Icon::Mic, THEME.mute, ONE_MUTED),
            Some((true, false)) => (Icon::MicOff, THEME.coral, "Microphone muted"),
            Some((false, _)) => (Icon::Mic, THEME.mint, "Microphone on"),
            None if self.partial => (Icon::Mic, THEME.mute, UNREACHABLE),
            None => (Icon::MicOff, THEME.mute, "No microphone"),
        }
    }

    /// Which microphone that is about, if it is about one and that has a name.
    fn which(&self) -> &str {
        if self.present && self.muted != Some((true, true)) { self.name.trim() } else { "" }
    }
}

impl Module for Mic {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Mic]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Mic(mic) => {
                self.present = mic.present;
                self.partial = mic.partial;
                self.name = mic.device_name.clone();
                if mic.present {
                    // Compared with the last microphone that was there, also across a time
                    // without one: a live microphone taking over from a muted one is news.
                    // The first one ever reported is the state at start.
                    let muted = (mic.muted, mic.muted && mic.partial);
                    if self.muted.is_some_and(|before| before != muted) {
                        self.changed = Some(cx.now);
                    }
                    self.muted = Some(muted);
                }
            }
            SysEvent::Hotkey(action) if action == "mic.toggle" => match self.muted.filter(|_| self.present) {
                // (what shows is the provider's answer, when it comes)
                Some((muted, _)) => cx.send(Command::SetMicMute(!muted)),
                // nothing to switch: the key still gets an answer
                None => self.changed = Some(cx.now),
            },
            _ => {}
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some(at) = self.changed {
            out.push(Activity::transient("mic", 118, at, at + SHOWN).accent(self.notice().1));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        if presentation != Presentation::Compact {
            return presentation.default_size();
        }
        let words = gfx.measure(self.notice().2, &THEME.primary(THEME.body)).w.ceil();
        let name = match self.which() {
            "" => 0.0,
            name => GAP + gfx.measure(name, &THEME.secondary(THEME.body)).w.min(NAME_MAX).ceil(),
        };
        size(THEME.pad_pill + 16.0 + GAP + words + name + THEME.pad_pill, look::PILL_HEIGHT)
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation != Presentation::Compact {
            return;
        }
        let (icon, color, words) = self.notice();
        let (at, row) = ui.rect().inset_xy(THEME.pad_pill, 0.0).split_left(16.0);
        ui.icon(at, icon, color);
        let style = THEME.primary(THEME.body);
        let (words_box, name) = row.split_left(GAP).1.split_left(ui.measure(words, &style).w.ceil());
        ui.label(words_box, words, &style);
        ui.label(name.split_left(GAP).1, self.which(), &THEME.secondary(THEME.body));
    }

    fn hotkeys(&self) -> &'static [(&'static str, &'static str)] {
        &[("toggle", "Mute or unmute the microphone")]
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("mute", |sim| {
            let report = |sim: &mut Sim, muted: bool| {
                sim.send(SysEvent::Mic(MicState { present: true, device_name: "Microphone (Realtek(R) Audio)".into(), level: 0.8, muted, ..Default::default() }))
            };
            report(sim, false);
            sim.run(0.5);
            sim.snap("live at start: nothing");
            report(sim, true);
            sim.sequence("muted, and which one", 0.3, 2);
            report(sim, false);
            sim.run(0.1);
            sim.snap("live again, 0.1 s on: no cross-fade");
            sim.run(0.5);
            sim.snap("live: mint");
            sim.run(1.6);
            sim.snap("handed back after 2 s");
            sim.send(SysEvent::Mic(MicState::default()));
            sim.run(0.3);
            sim.snap("the microphone is unplugged: nothing");
            sim.send(SysEvent::Hotkey("mic.toggle".into()));
            sim.run(0.6);
            sim.snap("the hotkey, with no microphone");
            sim.send(SysEvent::Mic(MicState { present: true, device_name: "Desk".into(), muted: true, partial: true, ..Default::default() }));
            sim.run(0.6);
            sim.snap("one muted, the other could not be reached");
            sim.send(SysEvent::Mic(MicState { partial: true, ..Default::default() }));
            sim.send(SysEvent::Hotkey("mic.toggle".into()));
            sim.run(0.6);
            sim.snap("the hotkey, with none that could be reached");
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim() -> Sim {
        Sim::new().with_modules(&[new])
    }

    fn mic(muted: bool) -> SysEvent {
        SysEvent::Mic(MicState { present: true, device_name: "Microphone (Realtek(R) Audio)".into(), level: 0.8, muted, ..Default::default() })
    }

    fn toggle() -> SysEvent {
        SysEvent::Hotkey("mic.toggle".into())
    }

    /// Who has the pill: `mic mic`, or `-` when nobody has.
    fn owner(sim: &mut Sim) -> String {
        let state = sim.state();
        match (state["owner"]["module"].as_str(), state["owner"]["key"].as_str()) {
            (Some(module), Some(key)) => format!("{module} {key}"),
            _ => "-".into(),
        }
    }

    /// How many pixels of the last frame are this color, near enough.
    fn pixels(sim: &Sim, color: Color) -> usize {
        let near = |px: &&[u8]| px[3] > 200 && [color.r, color.g, color.b].iter().zip(px.iter()).all(|(c, p)| (c * 255.0 - *p as f32).abs() < 40.0);
        sim.frame().map_or(0, |frame| frame.rgba.chunks_exact(4).filter(near).count())
    }

    #[test]
    fn a_change_of_mute_shows_and_nothing_else_does() {
        let mut sim = sim();
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Mic]);
        sim.send(mic(false));
        assert_eq!(owner(&mut sim), "-", "the state at start is not news");
        sim.send(SysEvent::Mic(MicState { present: true, device_name: "Headset".into(), level: 0.2, muted: false, ..Default::default() }));
        sim.send(mic(false));
        assert_eq!(owner(&mut sim), "-", "its level and its name are not what this is about");
        sim.send(mic(true));
        assert_eq!(owner(&mut sim), "mic mic");
        sim.run(0.5);
        assert!(pixels(&sim, THEME.coral) > 10 && pixels(&sim, THEME.mint) == 0, "muted is coral");
        sim.send(mic(false));
        sim.run(0.5);
        assert!(pixels(&sim, THEME.mint) > 10 && pixels(&sim, THEME.coral) == 0, "live is mint");
        assert_eq!(owner(&mut sim), "mic mic", "the same activity: nothing cross-fades");
        sim.run(1.4);
        assert_eq!(owner(&mut sim), "mic mic");
        sim.run(0.2);
        assert_eq!(owner(&mut sim), "-", "handed back 2 s after the change");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none());
    }

    #[test]
    fn the_pill_names_the_microphone() {
        let mut sim = sim();
        let wide = |sim: &mut Sim, name: &str| {
            for muted in [false, true] {
                sim.send(SysEvent::Mic(MicState { present: true, device_name: name.into(), level: 0.8, muted, ..Default::default() }));
            }
            sim.run(1.0);
            sim.state()["glass"]["w"].as_f64().unwrap()
        };
        let bare = wide(&mut sim, "  ");
        let headset = wide(&mut sim, "Headset (Lumen Air)");
        assert!(headset > bare + 80.0, "{bare} without a name, {headset} with one");
        let long = wide(&mut sim, &"Headset ".repeat(40));
        assert!(long > headset && long <= 440.0, "{long}");
        // (the first of the two reports was no change: the pill is for the mute, and names what was muted)
        sim.send(SysEvent::Mic(MicState::default()));
        sim.send(toggle());
        sim.run(1.0);
        assert!(sim.state()["glass"]["w"].as_f64().unwrap() < headset, "no microphone, no name");
    }

    #[test]
    fn the_hotkey_asks_for_the_other_state_and_the_answer_is_what_shows() {
        let mut sim = sim();
        assert_eq!(new().hotkeys(), [("toggle", "Mute or unmute the microphone")]);
        sim.send(mic(false));
        sim.send(toggle());
        assert_eq!(sim.commands(), [Command::SetMicMute(true)]);
        assert_eq!(owner(&mut sim), "-", "not the wish");
        sim.send(mic(true));
        assert_eq!(owner(&mut sim), "mic mic");
        sim.send(toggle());
        assert_eq!(sim.commands(), [Command::SetMicMute(false)]);
        sim.send(SysEvent::Hotkey("volume.toggle".into()));
        sim.send(SysEvent::Hotkey("toggle".into()));
        assert_eq!(sim.commands(), [], "other hotkeys are not its business");
    }

    #[test]
    fn without_a_microphone_the_hotkey_says_so_and_sends_nothing() {
        let mut sim = sim();
        sim.send(toggle()); // before the provider has said anything
        assert_eq!(sim.commands(), []);
        assert_eq!(owner(&mut sim), "mic mic");
        sim.run(2.5);
        assert_eq!(owner(&mut sim), "-");
        sim.send(SysEvent::Mic(MicState::default())); // and when it says there is none
        assert_eq!(owner(&mut sim), "-", "having no microphone is not news by itself");
        sim.send(toggle());
        assert_eq!(sim.commands(), []);
        assert_eq!(owner(&mut sim), "mic mic");
    }

    #[test]
    fn the_mute_is_compared_across_a_microphone_that_went_away() {
        let mut sim = sim();
        sim.send(mic(true));
        sim.send(SysEvent::Mic(MicState::default())); // the muted headset is unplugged
        assert_eq!(owner(&mut sim), "-");
        sim.send(mic(false)); // and the webcam's microphone, which is live, takes over
        assert_eq!(owner(&mut sim), "mic mic");
        // a microphone that appears where none was ever reported has nothing to compare with
        let mut fresh = Sim::new().with_modules(&[new]);
        fresh.send(SysEvent::Mic(MicState::default()));
        fresh.send(mic(false));
        assert_eq!(owner(&mut fresh), "-");
    }

    /// Another default microphone exists that could not be reached.
    fn partial(muted: bool) -> SysEvent {
        SysEvent::Mic(MicState { present: true, device_name: "Desk".into(), level: 0.8, muted, partial: true })
    }

    #[test]
    fn muted_is_said_only_when_no_microphone_is_missing() {
        let mut sim = sim();
        sim.send(mic(false));
        sim.send(partial(true));
        assert_eq!(owner(&mut sim), "mic mic");
        sim.run(0.5);
        assert_eq!((pixels(&sim, THEME.coral), pixels(&sim, THEME.mint)), (0, 0), "neither muted nor live");
        assert!(sim.state()["glass"]["w"].as_f64().unwrap() <= 440.0);
        sim.run(2.0);
        sim.send(partial(true));
        assert_eq!(owner(&mut sim), "-", "nothing new");
        sim.send(mic(true)); // the other one could be reached, and is muted too
        sim.run(0.5);
        assert!(pixels(&sim, THEME.coral) > 10, "now it is true, and news");
        sim.run(2.0);
        sim.send(partial(true));
        assert_eq!(owner(&mut sim), "mic mic", "what was said before no longer holds");
        sim.run(2.5);
        sim.send(partial(false));
        sim.run(0.5);
        assert!(pixels(&sim, THEME.mint) > 10, "one is live, whatever the other is");
        sim.run(2.0);
        sim.send(mic(false));
        assert_eq!(owner(&mut sim), "-", "still live: the other one is no news");
    }

    #[test]
    fn the_hotkey_switches_what_is_open_whatever_is_missing() {
        let mut sim = sim();
        for (report, wish) in [(partial(true), false), (partial(false), true), (partial(true), false), (mic(true), false)] {
            sim.send(report);
            sim.send(toggle());
            assert_eq!(sim.commands(), [Command::SetMicMute(wish)]);
        }
    }

    #[test]
    fn a_microphone_that_cannot_be_reached_is_not_no_microphone() {
        let words = |present, partial| {
            let mic = Mic { present, partial, muted: Some((true, partial)), ..Default::default() };
            mic.notice().2
        };
        assert_eq!(words(true, false), "Microphone muted");
        assert_eq!(words(true, true), ONE_MUTED);
        assert_eq!(words(false, true), UNREACHABLE);
        assert_eq!(words(false, false), "No microphone");
        let mut sim = sim();
        sim.send(SysEvent::Mic(MicState { partial: true, ..Default::default() }));
        sim.send(toggle());
        assert_eq!(sim.commands(), [], "nothing is open: nothing to switch");
        assert_eq!(owner(&mut sim), "mic mic", "but the key gets an answer");
    }

    #[test]
    fn hostile_names_change_nothing() {
        for (_, name) in crate::sim::scenarios::HOSTILE {
            let mut sim = sim();
            sim.send(SysEvent::Mic(MicState { present: true, device_name: name.into(), level: f32::NAN, muted: false, ..Default::default() }));
            sim.send(SysEvent::Mic(MicState { present: true, device_name: name.into(), level: f32::NAN, muted: true, ..Default::default() }));
            sim.run(0.5);
            assert_eq!(owner(&mut sim), "mic mic");
            assert!(sim.frame().is_some());
        }
    }
}

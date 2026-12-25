//! Media: what is playing. In the pill, the cover, the title and five bars that move
//! with the sound; a banner when the track changes; opened, a player with a scrubber and
//! the transport buttons.
//!
//! The provider reports every session of the system's media transport at once, and often
//! there is none. One session is on the island while it plays and for a while after it
//! stops: the one a chip in the player chose, else one that plays, Windows' current one
//! first. The open player stays with the session it shows, whatever the others do.

use super::{Activity, Cx, Module, ModuleMeta, OptionKind, OptionSpec, Presentation};
use crate::color::Color;
use crate::geom::{rect, size, vec2, Rect, Size};
use crate::gfx::{accent_from_image, Align, Gfx, Icon};
use crate::image::{Image, SharedImage};
use crate::sim::scenarios::HOSTILE;
use crate::sim::{Scenario, Sim};
use crate::sys::{Capability, Command, MediaAction, MediaCaps, MediaSession, MediaState, PlaybackStatus, Spectrum, SysEvent};
use crate::ui::{Ui, THEME};
use serde_json::{json, Value};
use std::sync::Arc;

static META: ModuleMeta = ModuleMeta {
    id: "media",
    name: "Media",
    about: "What is playing, with playback controls.",
    icon: Icon::Music,
    default_enabled: true,
    hidden: false,
    options: &[
        OptionSpec { key: "banner", label: "Banner when the track changes", kind: OptionKind::Toggle { default: true } },
        OptionSpec { key: "visualizer", label: "Bars move with the sound", kind: OptionKind::Toggle { default: true } },
        OptionSpec {
            key: "keep",
            label: "Seconds to stay after a pause",
            kind: OptionKind::Slider { min: 5.0, max: 300.0, step: 5.0, default: 60.0 },
        },
    ],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Media::default())
}

const BANDS: usize = Spectrum::BANDS;
/// In the pill: the cover, how far it sits from the pill's left end, and the space between things.
const COVER: f32 = 22.0;
const PILL_LEFT: f32 = 8.0;
const GAP: f32 = 8.0;
/// The longest title the pill shows without scrolling it.
const TITLE_MAX: f32 = 220.0;
/// The five bars: how wide each is, how far apart they are, and how tall one can be and is at least.
const BAR: f32 = 3.0;
const BAR_GAP: f32 = 2.0;
const BAR_TALL: f32 = 16.0;
const BAR_LOW: f32 = 4.0;
/// How tall the two strokes of the pause glyph are.
const PAUSE: f32 = 12.0;
const BARS: f32 = 5.0 * BAR + 4.0 * BAR_GAP;
/// The shape the five bars stand in while they do not follow the sound (6, 12, 8, 16 and 10 high).
const STILL: [f32; 5] = [2.0 / 12.0, 8.0 / 12.0, 4.0 / 12.0, 1.0, 6.0 / 12.0];
/// Seconds in which a bar covers two thirds of the way to where the sound has it.
const EASE: f64 = 0.06;
/// Seconds between two pictures of moving bars: they move for as long as music plays, so
/// they do not get a picture for every refresh of a fast display.
const BARS_EVERY: f64 = 1.0 / 60.0;
/// How many frames of sound in a row may come without the bars being drawn before the
/// sound is no longer listened to: half a second of it. Not fewer: the platform may hold
/// the island's thread for a moment when it stops the capture, and by then whatever
/// covers the bars (a view, a banner, the move into the bubble) has come to rest.
const WATCH: u8 = 15;
/// How long the banner for a new track shows.
const BANNER_SECS: f64 = 3.0;
/// In the banner: the cover, the space between it and the text, and the longest line of text.
const BANNER_COVER: f32 = 56.0;
const BANNER_GAP: f32 = 12.0;
const BANNER_TEXT: f32 = 280.0;
/// The player: its width, its cover, the scrubber's row with the space above it, and the row of buttons.
const VIEW_WIDE: f32 = 380.0;
const ART: f32 = 76.0;
const SCRUBBER: f32 = 16.0;
const SCRUBBER_GAP: f32 = 8.0;
const BUTTON: f32 = 36.0;
/// How far the buttons for the previous and the next track are from the middle one.
const BUTTON_STEP: f32 = 52.0;
/// A control the session does not offer.
const OFF: Color = THEME.mute.with_alpha(0.4);
/// The true minus sign, as wide as a digit.
const MINUS: char = '\u{2212}';

/// One session, with what the island remembers about it between the provider's reports.
struct Source {
    session: MediaSession,
    /// When `session.position` was right (on the clock of `cx.now`).
    at: f64,
    /// It plays. A session between two tracks counts as what it was before.
    playing: bool,
    /// When it stopped playing, or was picked while it did not play: from then it stays on
    /// the island for the time the user set. None if the island never saw it play.
    paused: Option<f64>,
    /// Its signal color: from the cover, violet without one.
    accent: Color,
    /// The track (title, artist) it is known by: the one it last played, or the one it
    /// had when it came up without playing. Another one is news once it plays. None for
    /// an app that came up playing, which is news in itself.
    known: Option<(String, String)>,
}

impl Source {
    /// On the island: it plays, or stopped less than `keep` seconds ago.
    fn live(&self, now: f64, keep: f64) -> bool {
        self.playing || self.paused.is_some_and(|at| now < at + keep)
    }

    /// What to call it: its title, or without one the app it plays in.
    fn name(&self) -> &str {
        said(&[&self.session.title, &self.session.app_name]).unwrap_or("Media")
    }

    /// Who it is by: the artist, or the album.
    fn by(&self) -> &str {
        said(&[&self.session.artist, &self.session.album]).unwrap_or("")
    }

    /// The app it plays in.
    fn app(&self) -> &str {
        said(&[&self.session.app_name]).unwrap_or("Media")
    }
}

/// The first of these texts that says anything.
fn said<'a>(texts: &[&'a String]) -> Option<&'a str> {
    texts.iter().map(|text| text.trim()).find(|text| !text.is_empty())
}

/// How fast it plays. The provider sends 1 when the app does not say; anything else that is no speed counts as 1 too.
fn rate(session: &MediaSession) -> f64 {
    if session.rate.is_finite() && session.rate > 0.0 {
        session.rate
    } else {
        1.0
    }
}

/// The length of its track in seconds, if it has a timeline. (Live streams and some
/// browsers report none; a hundred hours and more is no track either.)
fn length(session: &MediaSession) -> Option<f64> {
    (session.duration > 0.0 && session.duration < 360_000.0).then_some(session.duration)
}

/// Where it is in its track `age` seconds after the report that said `session.position`:
/// it moves on only while it plays, at its rate, and stops at the end. The provider
/// reckons the same way, and reports only what differs from this.
fn position_at(session: &MediaSession, age: f64) -> f64 {
    let moved = if session.status == PlaybackStatus::Playing { age.max(0.0) * rate(session) } else { 0.0 };
    let from = if session.position.is_finite() { session.position } else { 0.0 };
    (from + moved).clamp(0.0, length(session).unwrap_or(f64::INFINITY))
}

/// Seconds as a time: 3:07, and 1:03:07 where the track (`of` seconds long) has hours.
fn clock(secs: f64, of: f64) -> String {
    let secs = secs.max(0.0) as u64;
    if of >= 3600.0 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// What the user did in the player.
enum Act {
    Send(MediaAction),
    /// Let go of the scrubber at this many seconds.
    Seek(f64),
    /// Clicked the chip of this session.
    Pick(usize),
}

#[derive(Default)]
struct Media {
    sources: Vec<Source>,
    /// Which of them Windows considers current.
    current: Option<usize>,
    /// The provider has reported. Nothing is announced for its first report: that is how things were at startup.
    seen: bool,
    /// The session a chip chose, by its id, for as long as it is on the island.
    chosen: Option<String>,
    /// The session the open player shows, by its id: it stays with it until a chip picks
    /// another. Forgotten when the island next draws the pill, the bubble or a banner,
    /// which it does only while the player is closed.
    viewed: Option<String>,
    /// Since when there is something on the island, and when a new track was last announced.
    since: Option<f64>,
    changed: Option<f64>,
    /// Where the scrubber is while it is dragged, 0 to 1, and the session and track the drag began on.
    scrub: Option<(f32, (String, String, String))>,
    /// How many more frames of sound the bars are followed for without being drawn. A
    /// picture of them fills it up and a frame of sound takes one away, so it runs out
    /// where the sound goes on and nobody sees them: in the bubble, behind a view or a
    /// banner. It starts at 0: nothing is listened to before their first picture.
    watched: u8,
    /// When a frame of sound last came.
    heard: f64,
    /// The sound as it last came, band by band, while the bars follow it.
    bands: Option<[f32; BANDS]>,
    /// The bars as drawn, which go after the sound smoothly: when they were last drawn,
    /// and whether they were still on their way then.
    bars: [f32; BANDS],
    eased: f64,
    moving: bool,
}

impl Media {
    /// The session on the island: of those that play or stopped a moment ago, the one a
    /// chip chose, else one that plays rather than one that stopped, Windows' current one first.
    fn shown(&self, cx: &Cx) -> Option<usize> {
        let keep = cx.number("keep") as f64;
        let rank = |&i: &usize| {
            let source = &self.sources[i];
            (self.chosen.as_ref() == Some(&source.session.id), source.playing, self.current == Some(i), std::cmp::Reverse(i))
        };
        (0..self.sources.len()).filter(|&i| self.sources[i].live(cx.now, keep)).max_by_key(rank)
    }

    /// The session the open player shows: the one it shows already, for as long as that
    /// one exists, so that a click never lands on another app than the one it was aimed
    /// at; else the one on the island, else Windows' current one.
    fn viewing(&self, cx: &Cx) -> Option<usize> {
        let held = self.sources.iter().position(|source| Some(&source.session.id) == self.viewed.as_ref());
        held.or_else(|| self.shown(cx)).or(self.current).or((!self.sources.is_empty()).then_some(0))
    }

    /// The bars follow the sound: what is on the island plays, its bars were on screen a
    /// moment ago, and the user wants them to move.
    fn listens(&self, cx: &Cx) -> bool {
        let wanted = cx.flag("visualizer") && !cx.config.appearance.reduce_motion;
        wanted && self.watched > 0 && self.shown(cx).is_some_and(|i| self.sources[i].playing)
    }

    /// The bars' place is being drawn, for something that plays.
    fn watch(&mut self, ui: &mut Ui) {
        if std::mem::replace(&mut self.watched, WATCH) == 0 {
            ui.request_frame(); // (one more update, so that what the island asks the platform for follows at once)
        }
    }

    /// Takes in a report of the provider's: every session there is, as it is now.
    fn report(&mut self, state: &MediaState, cx: &mut Cx) {
        /// What makes a track another track: its title and its artist.
        fn track(session: &MediaSession) -> (String, String) {
            (session.title.clone(), session.artist.clone())
        }
        let first = !std::mem::replace(&mut self.seen, true);
        let old = std::mem::take(&mut self.sources);
        for session in &state.sessions {
            // (two sessions of one app cannot be told apart in a command: the first stands for both)
            if self.sources.iter().any(|taken| taken.session.id == session.id) {
                continue;
            }
            let was = old.iter().find(|was| was.session.id == session.id);
            let playing = match session.status {
                PlaybackStatus::Playing => true,
                PlaybackStatus::Changing => was.is_some_and(|was| was.playing),
                _ => false,
            };
            let paused = match was {
                _ if playing => None,
                Some(was) if was.playing => Some(cx.now),
                was => was.and_then(|was| was.paused),
            };
            let accent = session.art.as_deref().map_or(THEME.violet, accent_from_image);
            // What a session has when it is first seen is how things were: no news. Only
            // an app that comes up playing, once the island runs, is news with whatever it plays.
            let known = match was {
                Some(was) => was.known.clone(),
                None if playing && !first => None,
                None => Some(track(session)),
            };
            self.sources.push(Source { session: session.clone(), at: cx.now, playing, paused, accent, known });
        }
        let current = state.current.and_then(|i| state.sessions.get(i));
        self.current = current.and_then(|current| self.sources.iter().position(|source| source.session.id == current.id));

        // A track is news when it plays and is not the one its session is known by: so
        // also a track that came while the session did not play, and not the same one
        // played again. What is on the island is announced, unless it changes in the
        // open player, in front of the user.
        let shown = self.shown(cx);
        for (i, source) in self.sources.iter_mut().enumerate() {
            let now = track(&source.session);
            if source.playing && !now.0.trim().is_empty() && source.known.as_ref() != Some(&now) {
                source.known = Some(now);
                if shown == Some(i) && cx.view.is_none() && cx.flag("banner") {
                    self.changed = Some(cx.now);
                }
            }
        }
        self.settle(cx);
    }

    /// After anything that can change what is on the island: forgets a choice that has
    /// left it and sound that is no longer followed, notes since when there is something
    /// to show, and asks for a tick when the time of a session that stopped is up.
    fn settle(&mut self, cx: &mut Cx) {
        let shown = self.shown(cx);
        if shown.map(|i| &self.sources[i].session.id) != self.chosen.as_ref() {
            self.chosen = None;
        }
        self.since = shown.map(|_| self.since.unwrap_or(cx.now));
        if !self.listens(cx) {
            self.bands = None;
        }
        let keep = cx.number("keep") as f64;
        let ends = self.sources.iter().filter_map(|source| source.paused.map(|at| at + keep)).filter(|at| *at > cx.now);
        if let Some(at) = ends.min_by(f64::total_cmp) {
            cx.wake_at(at);
        }
    }

    /// A chip was clicked: that session is the one to show.
    fn pick(&mut self, i: usize, cx: &mut Cx) {
        let Some(picked) = self.sources.get_mut(i) else { return };
        self.chosen = Some(picked.session.id.clone());
        self.viewed = self.chosen.clone();
        // from now it is on the island, as if it had just stopped
        if !picked.playing {
            picked.paused = Some(cx.now);
        }
        self.settle(cx);
    }

    /// The bars as they are to be drawn now, one per band, 0 to 1. They go after the
    /// sound; without sound to follow (the visualizer is off, less motion is asked for,
    /// nothing has been heard yet) they stand still in a fixed shape.
    fn bars(&mut self, ui: &mut Ui) -> [f32; BANDS] {
        let Some(target) = self.bands else {
            self.bars = std::array::from_fn(|i| STILL[i * STILL.len() / BANDS]);
            self.moving = false;
            return self.bars;
        };
        // (bars at rest set off now, however long ago they were last drawn)
        let dt = if self.moving { (ui.now() - self.eased).clamp(0.0, 0.1) } else { 0.0 };
        self.eased = ui.now();
        let k = 1.0 - (-dt / EASE).exp() as f32;
        self.moving = false;
        for (bar, to) in self.bars.iter_mut().zip(target) {
            *bar += (to - *bar) * k;
            if (to - *bar).abs() < 0.005 {
                *bar = to;
            } else {
                self.moving = true;
            }
        }
        if self.moving {
            ui.wake_in(BARS_EVERY);
        }
        self.bars
    }

    fn draw_pill(&mut self, at: usize, ui: &mut Ui) {
        let rect = ui.rect();
        let bars = self.sources[at].playing.then(|| {
            self.watch(ui);
            self.bars(ui)
        });
        let source = &self.sources[at];
        let art = Rect { x: rect.x + PILL_LEFT, y: rect.center().y - COVER / 2.0, w: COVER, h: COVER };
        cover(ui, source, art, 6.0);
        let slot = Rect { x: rect.right() - THEME.pad_pill - BARS, w: BARS, ..rect };
        match bars {
            Some(bars) => {
                // five bars, each the loudest of its share of the bands
                let share = |at: usize| (0..BANDS).filter(move |band| band * STILL.len() / BANDS == at);
                let tall = |at: usize| BAR_LOW + (BAR_TALL - BAR_LOW) * share(at).map(|band| bars[band]).fold(0.0, f32::max);
                strokes(ui, slot, &std::array::from_fn::<f32, 5, _>(tall), BAR_GAP, source.accent);
            }
            None => strokes(ui, slot, &[PAUSE, PAUSE], BAR, THEME.mute),
        }
        let title = Rect { x: art.right() + GAP, w: (slot.x - GAP - art.right() - GAP).max(0.0), ..rect };
        ui.marquee("title", title, source.name(), &THEME.primary(THEME.body));
    }

    fn draw_banner(&self, at: usize, ui: &mut Ui) {
        let source = &self.sources[at];
        let (art, text) = ui.rect().inset(THEME.pad_banner).split_left(BANNER_COVER);
        cover(ui, source, art, THEME.radius_small);
        let text = Rect { x: text.x + BANNER_GAP, w: text.w - BANNER_GAP, ..text };
        let (title, under) = banner_lines(source);
        if under.is_empty() {
            ui.label(text, title, &THEME.primary(THEME.title));
        } else {
            let (first, second) = text.inset_xy(0.0, 8.0).split_top(20.0);
            ui.label(first, title, &THEME.primary(THEME.title));
            ui.label(second, under, &THEME.secondary(THEME.small));
        }
    }

    fn draw_player(&mut self, ui: &mut Ui) {
        let (rect, now) = (ui.rect(), ui.now());
        let Some(at) = self.viewing(&ui.cx) else {
            ui.label_in(rect, "Nothing is playing", Align::Center, &THEME.secondary(THEME.body));
            return;
        };
        if self.viewed.as_deref() != Some(self.sources[at].session.id.as_str()) {
            self.viewed = Some(self.sources[at].session.id.clone());
        }
        if self.sources[at].playing {
            self.watch(ui);
            // (not before sound is heard: bars that stand still are no backdrop)
            if self.bands.is_some() {
                let bars = self.bars(ui);
                backdrop(ui, &bars, self.sources[at].accent);
            }
        }
        let source = &self.sources[at];
        let session = &source.session;
        let body = rect.inset(THEME.pad_panel);
        let mut act = None;

        // The cover, and beside it what plays, by whom and in which app.
        let (art, text) = Rect { h: ART, ..body }.split_left(ART);
        cover(ui, source, art, 14.0);
        let text = Rect { x: text.x + 14.0, w: text.w - 14.0, ..text };
        ui.label(Rect { y: text.y + 6.0, h: 20.0, ..text }, source.name(), &THEME.primary(THEME.title));
        ui.label(Rect { y: text.y + 26.0, h: 18.0, ..text }, source.by(), &THEME.secondary(THEME.small));
        let mut line = Rect { y: text.y + 50.0, h: 22.0, ..text };
        if self.sources.len() < 2 {
            ui.label(line, source.app(), &THEME.secondary(THEME.caption));
        } else {
            // With several sessions the app's name is a chip among the others': a click switches.
            for (i, other) in self.sources.iter().enumerate() {
                // (measured in the heavier of the two styles, so that picking one does not move the rest)
                let wide = (ui.measure(other.app(), &THEME.primary(THEME.caption)).w.ceil() + 20.0).min(120.0);
                // shortcut: sessions beyond what fits the line get no chip; let the line scroll if anyone has that many.
                if wide > line.w {
                    break;
                }
                let (chip, rest) = line.split_left(wide);
                let style = if i == at { THEME.primary(THEME.caption) } else { THEME.secondary(THEME.caption) };
                if i == at {
                    ui.canvas().fill_rrect(chip, chip.h / 2.0, THEME.track);
                } else if ui.tile_with_radius(("chip", &other.session.id), chip, chip.h / 2.0).clicked {
                    act = Some(Act::Pick(i));
                }
                ui.label_in(chip.inset_xy(10.0, 0.0), other.app(), Align::Center, &style);
                line = rest.split_left(6.0).1;
            }
        }

        // The scrubber, between the time gone and the time left.
        if let Some(length) = length(session) {
            let row = Rect { y: art.bottom() + SCRUBBER_GAP, h: SCRUBBER, ..body };
            let position = position_at(session, now - source.at);
            let (style, whole) = (THEME.secondary(THEME.caption), length.round());
            // (each as wide as its text can get, so that the scrubber between them keeps still)
            let gone = ui.measure(&clock(whole, whole), &style).w.ceil();
            let left = ui.measure(&format!("{MINUS}{}", clock(whole, whole)), &style).w.ceil();
            let bar = Rect { x: row.x + gone + 2.0, w: (row.w - gone - left - 4.0).max(0.0), ..row };
            let mut shown = position;
            if session.can.seek {
                let (down, released) = (ui.input().down, ui.input().released);
                if !down && !released {
                    self.scrub = None; // (a drag that the closing of the player cut short)
                }
                let track = (session.id.clone(), session.title.clone(), session.artist.clone());
                let mut to = self.scrub.as_ref().map_or((position / length) as f32, |(to, _)| *to);
                if ui.slider("scrub", bar, &mut to) {
                    let begun = self.scrub.take().map_or_else(|| track.clone(), |(_, begun)| begun);
                    self.scrub = Some((to, begun));
                }
                match &self.scrub {
                    // (the place in a track that is no longer there means nothing in this one)
                    Some((_, begun)) if *begun != track => {
                        if !down {
                            self.scrub = None;
                        }
                    }
                    Some((to, _)) => {
                        shown = *to as f64 * length;
                        // sought when the knob is let go: a seek for every pixel of a drag would stutter
                        if !down {
                            act = Some(Act::Seek(shown));
                        }
                    }
                    None => {}
                }
            } else {
                let track = Rect { x: bar.x + 8.0, y: bar.center().y - 2.0, w: (bar.w - 16.0).max(0.0), h: 4.0 };
                ui.progress_bar(track, (position / length) as f32, THEME.ink);
            }
            let seconds = shown.floor().min(whole);
            ui.label(row, &clock(seconds, whole), &style);
            ui.label_in(row, &format!("{MINUS}{}", clock(whole - seconds, whole)), Align::Right, &style);
            if session.status == PlaybackStatus::Playing && position < length {
                // Drawn again when the time shown changes; sooner where the track is so
                // short that the knob moves pixels in a second.
                let (second, pixel) = (1.0 - position.fract(), length / bar.w.max(1.0) as f64);
                let next = if pixel < 0.5 { second.min(pixel) } else { second };
                ui.wake_in((next / rate(session)).max(1.0 / 60.0));
            }
        }

        // Previous, play or pause, next: drawn in that order, which is the way Tab goes.
        let middle = body.split_bottom(BUTTON).1.center();
        let button = |dx: f32| Rect::from_center(vec2(middle.x + dx, middle.y), size(BUTTON, BUTTON));
        let side = |ui: &mut Ui, dx: f32, icon: Icon, action: MediaAction, can: bool| {
            if !can {
                ui.icon(button(dx).inset(BUTTON / 4.0), icon, OFF);
                return None;
            }
            ui.icon_button(icon.name(), button(dx), icon).then_some(Act::Send(action))
        };
        act = side(ui, -BUTTON_STEP, Icon::SkipBack, MediaAction::Previous, session.can.previous).or(act);
        // (the weight of the triangle lies left of the middle of its box: a pixel to the right centers it to the eye)
        let (icon, nudge) = if source.playing { (Icon::Pause, 0.0) } else { (Icon::Play, 1.0) };
        let glyph = button(nudge).inset(BUTTON / 4.0);
        if !session.can.play_pause {
            ui.icon(glyph, icon, OFF);
        } else {
            if ui.tile_with_radius("play", button(0.0), BUTTON / 2.0).clicked {
                act = Some(Act::Send(MediaAction::PlayPause));
            }
            ui.icon(glyph, icon, THEME.ink);
        }
        act = side(ui, BUTTON_STEP, Icon::SkipForward, MediaAction::Next, session.can.next).or(act);

        match act {
            Some(Act::Send(action)) => ui.send(Command::Media { session: session.id.clone(), action }),
            Some(Act::Seek(to)) => {
                ui.send(Command::Media { session: session.id.clone(), action: MediaAction::SeekTo(to) });
                // Taken as reached: Windows may not report the new place of a session that does not play.
                // shortcut: a report that comes for another reason before it plays again puts the old
                // place back; keep the sought place across reports if that is ever seen.
                let source = &mut self.sources[at];
                (source.session.position, source.at) = (to, now);
                self.scrub = None;
            }
            Some(Act::Pick(i)) => self.pick(i, &mut ui.cx),
            None => {}
        }
    }
}

/// The title and what stands under it in the banner: the artist or the album, else the
/// app, unless the app's name already stands in for the title.
fn banner_lines(source: &Source) -> (&str, &str) {
    let under = if source.by().is_empty() && source.name() != source.app() { source.app() } else { source.by() };
    (source.name(), under)
}

/// A width in whole pixels that leaves the glass, which is centered, on whole pixels too.
fn even(wide: f32) -> f32 {
    2.0 * (wide / 2.0).ceil()
}

/// `r` with its edges on whole pixels of the screen, so that what is drawn in it is sharp at any scale.
fn crisp(ui: &mut Ui, r: Rect) -> Rect {
    let scale = ui.canvas().scale().max(0.01);
    let snap = |v: f32| (v * scale).round() / scale;
    let (x, y) = (snap(r.x), snap(r.y));
    rect(x, y, snap(r.right()) - x, snap(r.bottom()) - y)
}

/// The cover in `r`, or without one a note on a tile.
fn cover(ui: &mut Ui, source: &Source, r: Rect, radius: f32) {
    let r = crisp(ui, r);
    match &source.session.art {
        Some(art) => ui.image(r, art, radius),
        None => {
            ui.canvas().fill_rrect(r, radius, THEME.tile);
            ui.icon(r.inset((r.w / 4.0).floor()), Icon::Music, source.accent);
        }
    }
}

/// Upright strokes about the middle of `slot`, as tall as `heights` say and `gap` apart.
fn strokes(ui: &mut Ui, slot: Rect, heights: &[f32], gap: f32, color: Color) {
    let scale = ui.canvas().scale().max(0.01);
    // whole pixels across, so that every stroke is as wide and as sharp as the next
    let px = |v: f32| (v * scale).round() / scale;
    let (wide, step) = (px(BAR).max(1.0 / scale), px(BAR + gap));
    let left = px(slot.center().x - (step * (heights.len() as f32 - 1.0) + wide) / 2.0);
    for (at, tall) in heights.iter().enumerate() {
        ui.canvas().fill_rrect(rect(left + step * at as f32, slot.center().y - tall / 2.0, wide, *tall), wide / 2.0, color);
    }
}

/// The sound as a faint row of bars along the bottom of the player, behind the buttons.
fn backdrop(ui: &mut Ui, bars: &[f32; BANDS], color: Color) {
    let area = ui.rect();
    let step = area.w / BANDS as f32;
    ui.canvas().push_clip(area);
    for (at, level) in bars.iter().enumerate() {
        // (each runs on below the player, so that only its top is round)
        let (middle, tall) = (area.x + step * (at as f32 + 0.5), 48.0 * level);
        let bar = crisp(ui, rect(middle - 4.0, area.bottom() - tall, 8.0, tall + 8.0));
        ui.canvas().fill_rrect(bar, 4.0, color.with_alpha(0.18));
    }
    ui.canvas().pop_clip();
}

impl Module for Media {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn needs(&self, cx: &Cx) -> Vec<Capability> {
        let mut needs = vec![Capability::Media];
        // the sound is listened to only while its bars can be seen moving
        if cx.visible && self.listens(cx) {
            needs.push(Capability::Spectrum);
        }
        needs
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        match event {
            SysEvent::Media(state) => self.report(state, cx),
            SysEvent::Spectrum(sound) => {
                // One more frame of sound since the bars were last drawn. Frames that waited
                // for one update together (behind a drag out of the island, say) count as
                // one: one picture follows them all.
                if std::mem::replace(&mut self.heard, cx.now) != cx.now {
                    self.watched = self.watched.saturating_sub(1);
                }
                // (a band that is missing, or is no number, counts as silent)
                let band = |i: usize| sound.bands.get(i).copied().filter(|level| level.is_finite()).unwrap_or(0.0);
                self.bands = self.listens(cx).then(|| std::array::from_fn(|i| band(i).clamp(0.0, 1.0)));
            }
            _ => {}
        }
    }

    /// The time of a session that stopped is up, or the settings changed.
    fn tick(&mut self, cx: &mut Cx) {
        self.settle(cx);
    }

    fn activities(&self, cx: &Cx, out: &mut Vec<Activity>) {
        let Some(source) = self.shown(cx).map(|i| &self.sources[i]) else { return };
        out.push(Activity::live("now", 40, self.since.unwrap_or(cx.now)).accent(source.accent).expandable());
        if let Some(at) = self.changed {
            out.push(Activity::transient("track", 100, at, at + BANNER_SECS).accent(source.accent).banner().expandable());
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, cx: &Cx, gfx: &mut Gfx) -> Size {
        let shown = self.shown(cx).map(|i| &self.sources[i]);
        match (presentation, shown) {
            (Presentation::Compact, Some(source)) => {
                let title = gfx.measure(source.name(), &THEME.primary(THEME.body)).w.min(TITLE_MAX);
                size(even(PILL_LEFT + COVER + GAP + title + GAP + BARS + THEME.pad_pill), presentation.default_size().h)
            }
            (Presentation::Banner, Some(source)) => {
                let (title, under) = banner_lines(source);
                let wide = gfx.measure(title, &THEME.primary(THEME.title)).w.max(gfx.measure(under, &THEME.secondary(THEME.small)).w);
                size(even(2.0 * THEME.pad_banner + BANNER_COVER + BANNER_GAP + wide.min(BANNER_TEXT)), 2.0 * THEME.pad_banner + BANNER_COVER)
            }
            (Presentation::Expanded, _) => {
                let tall = 2.0 * THEME.pad_panel + ART + BUTTON;
                match self.viewing(cx).map(|i| length(&self.sources[i].session)) {
                    Some(Some(_)) => size(VIEW_WIDE, tall + SCRUBBER_GAP + SCRUBBER),
                    Some(None) => size(VIEW_WIDE, tall),
                    None => size(240.0, 120.0),
                }
            }
            _ => presentation.default_size(),
        }
    }

    fn draw(&mut self, _key: &str, presentation: Presentation, ui: &mut Ui) {
        if presentation == Presentation::Expanded {
            return self.draw_player(ui);
        }
        // The player is closed: the next one opens on what is on the island then.
        // shortcut: a player that opens again before the island has drawn this (through another
        // module's transient over the pill) still has the session it showed last; forget it where
        // the view closes, if modules are ever told of that.
        self.viewed = None;
        let (Some(at), rect) = (self.shown(&ui.cx), ui.rect()) else { return };
        match presentation {
            Presentation::Minimal => match &self.sources[at].session.art {
                Some(_) => cover(ui, &self.sources[at], rect.inset(6.0), COVER / 2.0),
                None => ui.icon(rect.inset(9.0), Icon::Music, self.sources[at].accent),
            },
            Presentation::Banner => self.draw_banner(at, ui),
            _ => self.draw_pill(at, ui),
        }
    }

    fn scenarios(&self) -> Vec<(&'static str, Scenario)> {
        let list: [(&'static str, Scenario); 8] = [
            ("playing", playing),
            ("paused", paused),
            ("hostile", hostile),
            ("banner", banner),
            ("expanded", expanded),
            ("sessions", two_sessions),
            ("scale", scale),
            ("scale-expanded", scale_expanded),
        ];
        list.into()
    }
}

// ---- made-up sessions, pictures and sound, for the scenarios and the tests ----

/// A made-up session that plays, 42 s into a track of 3:49, in an app called `app`.
fn session(app: &str, title: &str, artist: &str) -> MediaSession {
    MediaSession {
        id: app.into(),
        app_name: app.into(),
        title: title.into(),
        artist: artist.into(),
        status: PlaybackStatus::Playing,
        position: 42.0,
        duration: 229.0,
        rate: 1.0,
        can: MediaCaps { play_pause: true, next: true, previous: true, seek: true },
        ..Default::default()
    }
}

/// The provider reports these sessions, the first as Windows' current one.
fn tell(sim: &mut Sim, sessions: Vec<MediaSession>) {
    sim.send(SysEvent::Media(MediaState { current: (!sessions.is_empty()).then_some(0), sessions }));
}

/// A made-up cover: one color running into another from corner to corner, with a pale disc on it.
fn picture(wide: u32, tall: u32, from: u32, to: u32) -> Option<SharedImage> {
    let (from, to, unit) = (Color::hex(from), Color::hex(to), wide.min(tall) as f32);
    let mut rgba = Vec::with_capacity(wide as usize * tall as usize * 4);
    for y in 0..tall {
        for x in 0..wide {
            let across = (x as f32 / wide as f32 + y as f32 / tall as f32) / 2.0;
            let on_disc = ((x as f32 - 0.62 * wide as f32) / unit).hypot((y as f32 - 0.4 * tall as f32) / unit) < 0.24;
            let color = from.lerp(to, across).lerp(Color::WHITE, if on_disc { 0.35 } else { 0.0 });
            rgba.extend([color.r, color.g, color.b, 1.0].map(|v| (v * 255.0) as u8));
        }
    }
    Image::new(wide, tall, rgba).map(Arc::new)
}

/// Lets `secs` pass with made-up sound: a few humps that wander along the bands.
fn hum(sim: &mut Sim, from: f32, secs: f64) {
    for frame in 0..(secs * 30.0).round() as usize {
        let t = from + frame as f32 / 30.0;
        let hump = |i: f32| (t * 5.0 + i * 0.7).sin() * (t * 1.3 + i * 0.31).cos();
        let band = |i: f32| 0.62 - 0.03 * (i - 9.0).max(0.0) + 0.28 * hump(i);
        let bands = (0..BANDS).map(|i| band(i as f32).clamp(0.0, 1.0)).collect();
        sim.send(SysEvent::Spectrum(Spectrum { bands, level: 0.5, silent: false }));
        sim.run(1.0 / 30.0);
    }
}

/// Sets one of this module's options.
fn set(sim: &mut Sim, option: &str, value: Value) {
    let answer = sim.ipc("shell", "config.set", json!({ "path": format!("modules.media.{option}"), "value": value }));
    assert!(answer.ok, "{option}: {answer:?}");
}

/// Where the glass is on the monitor.
fn glass(sim: &mut Sim) -> Rect {
    let state = sim.state();
    let of = |side: &str| state["glass"][side].as_f64().unwrap_or(0.0) as f32;
    rect(of("x"), of("y"), of("w"), of("h"))
}

fn ember() -> Option<SharedImage> {
    picture(256, 256, 0xFF8A3D, 0xC2185B)
}

fn lagoon() -> Option<SharedImage> {
    picture(256, 256, 0x19D3C5, 0x1B4FD8)
}

/// A wide one, as a video has.
fn meadow() -> Option<SharedImage> {
    picture(320, 180, 0x9BD34A, 0x0B6E4F)
}

// ---- scenarios ----

fn playing(sim: &mut Sim) {
    set(sim, "banner", json!(false)); // (the banner has a scenario of its own)
    let track = MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") };
    tell(sim, vec![track.clone()]);
    sim.run(0.6);
    sim.snap("it plays; no sound heard yet");
    for (at, label) in ["the bars follow the sound", "a moment later", "and later"].into_iter().enumerate() {
        hum(sim, at as f32 * 1.3, 0.4);
        sim.snap(label);
    }
    sim.send(SysEvent::Spectrum(Spectrum { bands: vec![0.0; BANDS], level: 0.0, silent: true }));
    sim.run(0.6);
    sim.snap("silence while it plays");
    set(sim, "visualizer", json!(false));
    sim.run(0.3);
    sim.snap("visualizer off: the bars stand still");
    set(sim, "visualizer", json!(true));
    tell(sim, vec![MediaSession { art: None, ..track.clone() }]);
    hum(sim, 0.4, 0.5);
    sim.snap("without a cover: a note, in violet");
    tell(sim, vec![MediaSession { art: picture(256, 256, 0x3A3A3C, 0x8E8E93), ..track.clone() }]);
    hum(sim, 2.0, 0.5);
    sim.snap("a cover without a color: violet too");
    tell(sim, vec![MediaSession { art: meadow(), ..track.clone() }]);
    hum(sim, 3.1, 0.5);
    sim.snap("a wide picture, cut to the square");
    tell(sim, vec![MediaSession { title: "Hey".into(), art: lagoon(), ..track.clone() }]);
    hum(sim, 4.4, 0.6);
    sim.snap("a short title: the narrowest pill");
    tell(sim, vec![MediaSession { title: "The Long Way Round the Reservoir at Night (Live)".into(), ..track.clone() }]);
    sim.run(1.0);
    sim.snap("a long title rests at its start");
    sim.run(4.0);
    sim.snap("and scrolls");
    // beside something more urgent it rides along as the bubble
    tell(sim, vec![track.clone()]);
    sim.enable("demo");
    sim.ipc("demo", "start", json!({ "key": "tea", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60 }));
    sim.run(1.0);
    sim.snap("beside a timer: the cover in the bubble");
    tell(sim, vec![MediaSession { art: None, ..track }]);
    sim.run(0.5);
    sim.snap("and without a cover, a note");
}

fn paused(sim: &mut Sim) {
    set(sim, "banner", json!(false));
    let track = MediaSession { art: lagoon(), ..session("Spotify", "Slow Tide", "Harbor Lights") };
    let resting = MediaSession { status: PlaybackStatus::Paused, ..track.clone() };
    tell(sim, vec![track.clone()]);
    hum(sim, 0.0, 0.6);
    sim.snap("playing");
    tell(sim, vec![resting.clone()]);
    sim.run(0.5);
    sim.snap("paused: a pause glyph, in mute");
    sim.run(59.0);
    sim.snap("59 s later it is still there");
    sim.sequence("a minute after the pause it leaves", 0.9, 3);
    tell(sim, vec![track]);
    sim.run(0.6);
    sim.snap("it plays again");
    tell(sim, vec![MediaSession { art: None, ..resting }]);
    sim.run(0.5);
    sim.snap("paused, without a cover");
}

fn hostile(sim: &mut Sim) {
    set(sim, "banner", json!(false));
    for (name, title) in HOSTILE {
        tell(sim, vec![MediaSession { title: title.into(), art: ember(), ..session("Firefox", "", "") }]);
        sim.run(1.0);
        sim.snap(name);
        sim.run(4.0);
        sim.snap(&format!("{name}, 4 s later"));
    }
}

fn banner(sim: &mut Sim) {
    tell(sim, vec![MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") }]);
    sim.run(0.8);
    sim.snap("playing when the island starts: no banner");
    let next = MediaSession { art: lagoon(), ..session("Spotify", "Slow Tide", "Harbor Lights") };
    tell(sim, vec![next.clone()]);
    sim.sequence("the next track: a banner", 0.5, 3);
    sim.run(2.4);
    // (the three pictures that follow are of the banner going: it is there before them, and gone after)
    assert_eq!(sim.state()["presentation"], "banner");
    sim.sequence("after 3 s the pill again", 0.6, 3);
    assert_eq!(sim.state()["presentation"], "compact");
    let (resting, bare) = (MediaSession { status: PlaybackStatus::Paused, ..next }, session("Firefox", "Lo-fi beats to file taxes to", ""));
    tell(sim, vec![resting.clone(), bare.clone()]);
    sim.run(0.8);
    sim.snap("another app starts to play: no cover, no artist");
    tell(sim, vec![resting, MediaSession { art: meadow(), ..bare }]);
    sim.run(0.8);
    sim.snap("its cover came in a later report: the same banner");
    sim.run(3.0);
    for (name, title) in HOSTILE {
        tell(sim, vec![MediaSession { title: title.into(), artist: title.into(), art: ember(), ..session("Firefox", "", "") }]);
        sim.run(0.8);
        sim.snap(&if title.is_empty() { "no title: nothing to announce".into() } else { format!("{name}: title and artist") });
    }
}

fn expanded(sim: &mut Sim) {
    let track = MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") };
    tell(sim, vec![track.clone()]);
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("the player; no sound heard yet");
    hum(sim, 0.0, 0.6);
    sim.snap("the sound along the bottom");
    let panel = glass(sim);
    let at = |dx: f32, dy: f32| (panel.x + dx, panel.y + dy);
    let (previous, play, scrubber) = (at(138.0, 138.0), at(190.0, 138.0), at(150.0, 112.0));
    sim.move_to(previous.0, previous.1);
    hum(sim, 0.6, 0.4);
    sim.snap("pointer on previous");
    sim.move_to(play.0, play.1);
    hum(sim, 1.0, 0.4);
    sim.snap("pointer on pause");
    sim.press(scrubber.0, scrubber.1);
    sim.move_to(scrubber.0 + 120.0, scrubber.1);
    hum(sim, 1.4, 0.4);
    sim.snap("dragging the scrubber: the times follow the knob");
    sim.release(scrubber.0 + 120.0, scrubber.1);
    sim.leave();
    tell(sim, vec![MediaSession { status: PlaybackStatus::Paused, position: 178.0, ..track.clone() }]);
    sim.run(0.5);
    sim.snap("paused");
    tell(sim, vec![MediaSession { duration: 3765.0, position: 3599.0, ..track.clone() }]);
    sim.run(0.5);
    sim.snap("a track with hours");
    tell(sim, vec![MediaSession { duration: 0.0, position: 0.0, art: lagoon(), ..session("Firefox", "Rain on a tin roof, live", "") }]);
    sim.run(0.8);
    sim.snap("no timeline, no artist: no scrubber");
    let can = MediaCaps { play_pause: true, ..Default::default() };
    tell(sim, vec![MediaSession { can, art: None, ..track.clone() }]);
    sim.run(0.8);
    sim.snap("no cover; only play and pause are offered");
    tell(sim, vec![MediaSession { can: MediaCaps::default(), status: PlaybackStatus::Paused, ..track.clone() }]);
    sim.run(0.5);
    sim.snap("nothing can be controlled");
    for at in [1, 2, 4] {
        let (name, title) = HOSTILE[at];
        tell(sim, vec![MediaSession { title: title.into(), artist: title.into(), app_name: title.into(), ..track.clone() }]);
        sim.run(0.5);
        sim.snap(&format!("{name}: title, artist and app"));
    }
    tell(sim, vec![]);
    sim.run(0.8);
    sim.snap("the app closed");
}

fn two_sessions(sim: &mut Sim) {
    let music = MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") };
    let video = MediaSession { status: PlaybackStatus::Paused, art: meadow(), ..session("Firefox", "How lighthouses work", "") };
    tell(sim, vec![music.clone(), video.clone()]);
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.8);
    sim.snap("two sessions: a chip for each, what plays is shown");
    let panel = glass(sim);
    sim.move_to(panel.x + 200.0, panel.y + 81.0);
    sim.run(0.3);
    sim.snap("pointer on the other chip");
    sim.click(panel.x + 200.0, panel.y + 81.0);
    sim.run(0.8);
    sim.snap("picked: the other session");
    tell(sim, vec![MediaSession { position: 60.0, ..music.clone() }, video.clone()]);
    sim.run(0.5);
    sim.snap("still chosen after the provider's next report");
    let long = session("An app with a very long name indeed", "Third", "");
    tell(sim, vec![music, MediaSession { status: PlaybackStatus::Paused, ..long }, video, session("Edge", "Fourth", "")]);
    sim.run(0.5);
    sim.snap("four sessions: a long name is cut, what does not fit is left out");
}

/// A 4K monitor at 150%, as in the island's own `scale` scenario.
fn at_150(sim: &mut Sim) {
    let mut display = crate::sim::reference();
    for r in [&mut display.monitor, &mut display.work] {
        (r.w, r.h) = (3840, 2160);
    }
    (display.work.y, display.work.h) = (72, 2160 - 72);
    if let Some(taskbar) = &mut display.taskbar {
        (taskbar.rect.w, taskbar.rect.h) = (3840, 72);
    }
    display.scale = 1.5;
    sim.send(SysEvent::Display(display));
}

fn scale(sim: &mut Sim) {
    at_150(sim);
    let track = MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") };
    tell(sim, vec![track.clone()]);
    sim.run(0.6);
    sim.snap("150%: it plays; no sound heard yet");
    hum(sim, 0.0, 0.5);
    sim.snap("150%: the bars follow the sound");
    tell(sim, vec![MediaSession { status: PlaybackStatus::Paused, ..track.clone() }]);
    sim.run(0.5);
    sim.snap("150%: paused");
    tell(sim, vec![MediaSession { art: None, ..track.clone() }]);
    hum(sim, 1.0, 0.5);
    sim.snap("150%: without a cover");
    tell(sim, vec![MediaSession { art: lagoon(), ..session("Spotify", "Slow Tide", "Harbor Lights") }]);
    sim.run(0.8);
    sim.snap("150%: the banner");
    sim.run(3.0);
    sim.enable("demo");
    sim.ipc("demo", "start", json!({ "key": "tea", "title": "Tea 3:20", "icon": "timer", "accent": "#FFB020", "priority": 60 }));
    sim.run(1.0);
    sim.snap("150%: in the bubble");
}

fn scale_expanded(sim: &mut Sim) {
    at_150(sim);
    let music = MediaSession { art: ember(), ..session("Spotify", "Glass Harbor", "Nine Lanterns") };
    tell(sim, vec![music.clone()]);
    sim.run(0.5);
    sim.click_pill();
    sim.run(0.8);
    hum(sim, 0.0, 0.6);
    sim.snap("150%: the player");
    let video = MediaSession { status: PlaybackStatus::Paused, art: None, ..session("Firefox", "How lighthouses work", "") };
    tell(sim, vec![MediaSession { status: PlaybackStatus::Paused, ..music }, video]);
    sim.run(0.6);
    sim.snap("150%: paused, with a second session");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::modules::testing::with_cx;
    use crate::modules::{clock, demo};
    use crate::sys::{Key, PresenceState};
    use PlaybackStatus::{Changing, Paused, Playing, Stopped};

    /// The island with this module alone.
    fn sim() -> Sim {
        Sim::new().with_modules(&[new])
    }

    /// Who has the main glass: "media now", "media track", or "- -".
    fn owner(sim: &mut Sim) -> String {
        let state = sim.state();
        format!("{} {}", state["owner"]["module"].as_str().unwrap_or("-"), state["owner"]["key"].as_str().unwrap_or("-"))
    }

    /// The media commands issued since the last call: (session, action).
    fn sent(sim: &mut Sim) -> Vec<(String, MediaAction)> {
        let media = |command| match command {
            Command::Media { session, action } => Some((session, action)),
            _ => None,
        };
        sim.commands().into_iter().filter_map(media).collect()
    }

    const NOTHING: [(String, MediaAction); 0] = [];

    fn track() -> MediaSession {
        session("Spotify", "Glass Harbor", "Nine Lanterns")
    }

    /// Opens the player from the pill and says where it is.
    fn open(sim: &mut Sim) -> Rect {
        sim.run(0.5);
        sim.click_pill();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "media");
        sim.commands();
        glass(sim)
    }

    /// Clicks a point of the open player, given from its top-left corner.
    fn click(sim: &mut Sim, panel: Rect, at: (f32, f32)) {
        sim.click(panel.x + at.0, panel.y + at.1);
        sim.run(0.1);
    }

    // Where things are in the player (380 x 176), from its top-left corner.
    const PREVIOUS: (f32, f32) = (138.0, 138.0);
    const PLAY: (f32, f32) = (190.0, 138.0);
    const NEXT: (f32, f32) = (242.0, 138.0);
    const SCRUBBER_MIDDLE: (f32, f32) = (190.0, 112.0);
    /// With two sessions whose apps are called "A" and something long: in the second chip.
    const SECOND_CHIP: (f32, f32) = (175.0, 81.0);

    // ---- on the island ----

    #[test]
    fn what_plays_is_on_the_island_and_stays_a_minute_after_it_stops() {
        let mut sim = sim();
        assert_eq!(owner(&mut sim), "- -", "nothing plays: nothing shows");
        tell(&mut sim, vec![track()]);
        assert_eq!(owner(&mut sim), "media now", "what plays when the island starts is shown");
        let state = sim.state();
        assert_eq!(state["presentation"], "compact", "in the pill, without a banner");
        assert_eq!((&state["activities"][0]["priority"], &state["activities"][0]["expandable"]), (&json!(40), &json!(true)));
        sim.run(5.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "while it plays the island waits for nothing: {:?}", sim.update());

        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        assert_eq!(owner(&mut sim), "media now");
        let wake = sim.update().next_wake.expect("a wake for when its minute is up");
        assert!((wake - 60.0).abs() < 1e-6, "{wake}");
        sim.run(59.5);
        assert_eq!(owner(&mut sim), "media now", "59.5 s after the pause");
        sim.run(0.6);
        assert_eq!(owner(&mut sim), "- -", "a minute after the pause it has left");
        sim.run(1.0);
        assert!(!sim.update().animating && sim.update().next_wake.is_none(), "and the island is asleep: {:?}", sim.update());

        // it comes back when it plays again; how long it stays after a stop is an option
        tell(&mut sim, vec![track()]);
        assert_eq!(owner(&mut sim), "media now");
        set(&mut sim, "keep", json!(10));
        tell(&mut sim, vec![MediaSession { status: Stopped, ..track() }]);
        sim.run(9.5);
        assert_eq!(owner(&mut sim), "media now");
        sim.run(0.6);
        assert_eq!(owner(&mut sim), "- -");
        // and when the session is gone, so is the pill, at once
        tell(&mut sim, vec![track()]);
        tell(&mut sim, vec![]);
        assert_eq!(owner(&mut sim), "- -");
    }

    #[test]
    fn nothing_shows_for_a_session_the_island_never_saw_play() {
        let mut sim = sim();
        let (resting, video) = (MediaSession { status: Paused, ..track() }, session("Firefox", "A video", ""));
        tell(&mut sim, vec![resting.clone()]);
        sim.run(1.0);
        assert_eq!(owner(&mut sim), "- -", "paused before the island started");
        // an app that opens paused later shows nothing either
        tell(&mut sim, vec![resting.clone(), MediaSession { status: Paused, ..video.clone() }]);
        assert_eq!(owner(&mut sim), "- -");
        // when it plays it is there; its track is no news, so without a banner
        tell(&mut sim, vec![resting, video]);
        assert_eq!((owner(&mut sim), sim.state()["presentation"].clone()), ("media now".into(), json!("compact")));
    }

    #[test]
    fn a_new_track_is_announced_with_a_banner_for_three_seconds() {
        let mut sim = sim();
        let shows = |sim: &mut Sim| (owner(sim), sim.state()["presentation"].as_str().unwrap_or("").to_string());
        let (pill, banner) = (("media now".to_string(), "compact".to_string()), ("media track".to_string(), "banner".to_string()));
        tell(&mut sim, vec![track()]);
        assert_eq!(shows(&mut sim), pill, "not the track that was on at startup");
        tell(&mut sim, vec![track()]);
        assert_eq!(shows(&mut sim), pill, "nor a report that repeats what is known");

        let next = session("Spotify", "Slow Tide", "Harbor Lights");
        tell(&mut sim, vec![next.clone()]);
        assert_eq!(shows(&mut sim), banner);
        sim.run(1.0);
        let size = glass(&mut sim);
        assert!(size.h == 88.0 && size.w >= 200.0 && size.w <= 440.0, "a cover of 56 and its padding: {size:?}");
        sim.run(1.9);
        assert_eq!(shows(&mut sim), banner, "2.9 s on");
        // its cover comes in a later report: the same banner, not a new one
        tell(&mut sim, vec![MediaSession { art: ember(), ..next.clone() }]);
        sim.run(0.2);
        assert_eq!(shows(&mut sim), pill, "over after 3 s");
        sim.run(1.0);
        assert!(!sim.update().animating, "{:?}", sim.update());

        // not while it does not play, not with the option off, not while the player is open
        tell(&mut sim, vec![MediaSession { status: Paused, title: "Another".into(), ..next.clone() }]);
        assert_eq!(shows(&mut sim), pill);
        set(&mut sim, "banner", json!(false));
        tell(&mut sim, vec![track()]);
        assert_eq!(shows(&mut sim), pill);
        set(&mut sim, "banner", json!(true));
        open(&mut sim);
        tell(&mut sim, vec![next]);
        sim.key(Key::Escape);
        sim.run(0.5);
        assert_eq!(shows(&mut sim), pill);
        // a track without a title has nothing to announce
        tell(&mut sim, vec![MediaSession { title: " ".into(), ..track() }]);
        assert_eq!(shows(&mut sim), pill);
        // an app that starts up playing is news
        tell(&mut sim, vec![session("Firefox", "A video", "")]);
        assert_eq!(shows(&mut sim), banner);
    }

    #[test]
    fn a_track_that_came_while_it_did_not_play_is_announced_when_it_plays() {
        let mut sim = sim();
        let banner = |sim: &mut Sim| sim.state()["presentation"] == "banner";
        let (first, second) = (track(), session("Spotify", "Slow Tide", "Harbor Lights"));
        let at_rest = |track: &MediaSession, status| MediaSession { status, ..track.clone() };
        tell(&mut sim, vec![first.clone()]);
        // paused, another song chosen, played
        tell(&mut sim, vec![at_rest(&first, Paused)]);
        tell(&mut sim, vec![at_rest(&second, Paused)]);
        assert!(!banner(&mut sim), "nothing is announced while it does not play");
        tell(&mut sim, vec![second.clone()]);
        assert!(banner(&mut sim), "the song chosen during the pause is news when it plays");
        sim.run(3.5);
        // an app that reports a stop between two tracks
        tell(&mut sim, vec![at_rest(&first, Stopped)]);
        tell(&mut sim, vec![first.clone()]);
        assert!(banner(&mut sim), "the track that came with a stop is news when it plays");
        sim.run(3.5);
        // What played before is no news when it plays again: not after a pause or a stop,
        // and not when another song was looked at in between.
        for status in [Paused, Stopped] {
            tell(&mut sim, vec![at_rest(&first, status)]);
            tell(&mut sim, vec![first.clone()]);
            assert!(!banner(&mut sim), "{status:?}, then the same track again");
        }
        for looked_at in [&first, &second, &first] {
            tell(&mut sim, vec![at_rest(looked_at, Paused)]);
        }
        tell(&mut sim, vec![first]);
        assert!(!banner(&mut sim), "back on the track it was paused in");
    }

    #[test]
    fn the_banner_sheet_shows_what_its_labels_say() {
        banner(&mut sim()); // (the scenario checks itself as it goes)
    }

    #[test]
    fn beside_something_more_urgent_it_is_the_bubble() {
        let mut sim = Sim::new().with_modules(&[clock::new, new, demo::new]);
        sim.enable("demo");
        tell(&mut sim, vec![MediaSession { art: ember(), ..track() }]);
        assert_eq!(owner(&mut sim), "media now", "it takes the pill from the clock");
        sim.run(0.1);
        assert!(listens(&mut sim), "its bars are drawn");
        sim.ipc("demo", "start", json!({ "key": "tea", "title": "Tea", "priority": 60 }));
        sim.run(1.0);
        assert_eq!(owner(&mut sim), "demo tea");
        assert_eq!(sim.state()["bubble"], json!({ "module": "media", "key": "now" }));
        hum(&mut sim, 0.0, 0.7);
        assert!(!listens(&mut sim), "the bubble has no bars: after half a second of sound there is nothing to listen for");
        sim.run(2.0);
        assert!(!sim.update().animating, "{:?}", sim.update());
        sim.ipc("demo", "end", json!({ "key": "tea" }));
        sim.run(1.0);
        assert!(owner(&mut sim) == "media now" && listens(&mut sim), "back in the pill, the bars move again");
    }

    // ---- the player ----

    #[test]
    fn the_controls_send_what_the_session_offers_and_nothing_else() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        let panel = open(&mut sim);
        assert_eq!((panel.w, panel.h), (380.0, 176.0));
        for at in [PREVIOUS, PLAY, NEXT] {
            click(&mut sim, panel, at);
        }
        let spotify = |action| ("Spotify".to_string(), action);
        assert_eq!(sent(&mut sim), [spotify(MediaAction::Previous), spotify(MediaAction::PlayPause), spotify(MediaAction::Next)]);

        // a click on the scrubber seeks there, once the button is up
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        sim.press(panel.x + SCRUBBER_MIDDLE.0, panel.y + SCRUBBER_MIDDLE.1);
        sim.run(0.1);
        assert_eq!(sent(&mut sim), NOTHING, "nothing while the knob is held");
        sim.release(panel.x + SCRUBBER_MIDDLE.0, panel.y + SCRUBBER_MIDDLE.1);
        sim.run(0.1);
        match sent(&mut sim)[..] {
            [(ref session, MediaAction::SeekTo(secs))] => {
                assert!(session == "Spotify" && (100.0..130.0).contains(&secs), "the middle of 3:49 is 1:54: {secs}")
            }
            ref other => panic!("{other:?}"),
        }
        // Windows may not report the new place of a paused session, so it is taken as
        // reached: the knob is already where a second click lands
        click(&mut sim, panel, SCRUBBER_MIDDLE);
        assert_eq!(sent(&mut sim), NOTHING);

        // a session that offers nothing: the same clicks, and a drag along the scrubber, send nothing
        tell(&mut sim, vec![MediaSession { can: MediaCaps::default(), ..track() }]);
        sim.run(0.2);
        for at in [PREVIOUS, PLAY, NEXT, SCRUBBER_MIDDLE] {
            click(&mut sim, panel, at);
        }
        sim.press(panel.x + 120.0, panel.y + SCRUBBER_MIDDLE.1);
        sim.move_to(panel.x + 300.0, panel.y + SCRUBBER_MIDDLE.1);
        sim.run(0.1);
        sim.release(panel.x + 300.0, panel.y + SCRUBBER_MIDDLE.1);
        sim.run(0.1);
        assert_eq!(sim.commands(), Vec::<Command>::new(), "controls the session does not offer are dead");
        assert_eq!(sim.state()["view"], "media", "and the clicks stayed in the player");
    }

    #[test]
    fn tab_goes_from_previous_to_play_to_next_as_they_are_read() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        open(&mut sim);
        assert_eq!(sim.state()["focus"], "held", "opened by a click, the view has the keyboard");
        // Enter after every Tab, once round the player and on: what that sends has the three in the order they are read
        for _ in 0..6 {
            sim.key(Key::Tab);
            sim.key(Key::Enter);
            sim.run(0.1);
        }
        let pressed: Vec<_> = sent(&mut sim).into_iter().map(|(_, action)| action).filter(|action| !matches!(action, MediaAction::SeekTo(_))).collect();
        let read = [MediaAction::Previous, MediaAction::PlayPause, MediaAction::Next];
        assert!(pressed.windows(3).any(|three| three == read), "{pressed:?}");
    }

    #[test]
    fn a_drag_of_the_scrubber_seeks_once_where_it_ends() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        let panel = open(&mut sim);
        let y = panel.y + SCRUBBER_MIDDLE.1;
        sim.press(panel.x + 100.0, y);
        for x in [140.0, 180.0, 220.0, 260.0] {
            sim.move_to(panel.x + x, y);
            sim.run(0.05);
        }
        assert_eq!(sent(&mut sim), NOTHING, "not a seek for every step of the way");
        sim.release(panel.x + 260.0, y);
        sim.run(0.1);
        match sent(&mut sim)[..] {
            [(ref session, MediaAction::SeekTo(secs))] => assert!(session == "Spotify" && (150.0..190.0).contains(&secs), "{secs}"),
            ref other => panic!("{other:?}"),
        }
        // the wheel over it seeks too, a twentieth of the track a notch
        sim.wheel(panel.x + 190.0, y, 1.0);
        sim.run(0.1);
        assert!(matches!(sent(&mut sim)[..], [(_, MediaAction::SeekTo(secs))] if secs > 160.0 && secs < 205.0), "one notch on");
    }

    #[test]
    fn a_drag_that_began_on_another_track_seeks_nothing() {
        let next = MediaSession { title: "Salt and Lantern".into(), ..track() };
        let other = session("Second player", "Second", "");
        for (what, becomes) in [("the next track", next), ("another session", other)] {
            let mut sim = sim();
            tell(&mut sim, vec![track()]);
            let panel = open(&mut sim);
            let y = panel.y + SCRUBBER_MIDDLE.1;
            sim.press(panel.x + 100.0, y);
            sim.move_to(panel.x + 180.0, y);
            sim.run(0.1);
            tell(&mut sim, vec![becomes.clone()]);
            sim.run(0.1);
            sim.move_to(panel.x + 260.0, y); // the hand goes on, and lets go
            sim.run(0.1);
            sim.release(panel.x + 260.0, y);
            sim.run(0.1);
            assert_eq!(sent(&mut sim), NOTHING, "{what}");
            click(&mut sim, panel, SCRUBBER_MIDDLE);
            assert!(matches!(&sent(&mut sim)[..], [(id, MediaAction::SeekTo(_))] if *id == becomes.id), "{what}: the next one counts");
        }
    }

    #[test]
    fn a_chip_that_moves_under_the_pointer_is_not_clicked_for_another() {
        let mut sim = sim();
        let (a, b, c) = (session("A", "First", ""), session("Second player", "Second", ""), session("Third player ab", "Third", ""));
        tell(&mut sim, vec![a.clone(), b.clone(), c.clone()]);
        let panel = open(&mut sim);
        sim.press(panel.x + SECOND_CHIP.0, panel.y + SECOND_CHIP.1);
        tell(&mut sim, vec![a, c, b]); // the list changes its order between press and release
        sim.run(0.1);
        sim.release(panel.x + SECOND_CHIP.0, panel.y + SECOND_CHIP.1);
        sim.run(0.1);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [("A".to_string(), MediaAction::PlayPause)], "the chip that was pressed is not under the pointer any more");
    }

    #[test]
    fn the_player_is_as_tall_as_what_the_session_has() {
        let mut sim = sim();
        tell(&mut sim, vec![MediaSession { duration: 0.0, position: 0.0, ..track() }]);
        let panel = open(&mut sim);
        assert_eq!((panel.w, panel.h), (380.0, 152.0), "no timeline: no row for the scrubber");
        click(&mut sim, panel, (PLAY.0, PLAY.1 - 24.0));
        assert_eq!(sent(&mut sim), [("Spotify".to_string(), MediaAction::PlayPause)], "the buttons moved up with it");
        tell(&mut sim, vec![track()]);
        sim.run(1.0);
        assert_eq!(glass(&mut sim).h, 176.0);
        // the app closes while its player is open
        tell(&mut sim, vec![]);
        sim.run(1.0);
        let empty = glass(&mut sim);
        assert_eq!((sim.state()["view"].clone(), empty.w, empty.h), (json!("media"), 240.0, 120.0));
        sim.key(Key::Escape);
        sim.run(1.0);
        assert_eq!(owner(&mut sim), "- -");
    }

    #[test]
    fn the_players_clock_is_drawn_again_when_its_next_second_is_due() {
        let mut sim = sim();
        tell(&mut sim, vec![MediaSession { position: 42.25, ..track() }]);
        open(&mut sim);
        sim.run(1.0);
        let update = sim.update();
        assert!(!update.animating && update.next_wake.is_some_and(|secs| secs > 0.0 && secs <= 1.0), "{update:?}");
        // paused, nothing changes with time but that its minute on the island runs out
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        sim.run(1.0);
        let update = sim.update();
        assert!(!update.animating && update.next_wake.is_some_and(|secs| secs > 50.0), "{update:?}");
    }

    #[test]
    fn a_chip_switches_the_player_and_the_pill_to_its_session() {
        let mut sim = sim();
        let (a, b) = (session("A", "First", ""), MediaSession { status: Paused, ..session("Second player", "Second", "") });
        tell(&mut sim, vec![a.clone(), b.clone()]);
        let panel = open(&mut sim);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [("A".to_string(), MediaAction::PlayPause)], "what plays is what the player shows");
        click(&mut sim, panel, SECOND_CHIP);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [("Second player".to_string(), MediaAction::PlayPause)]);
        tell(&mut sim, vec![MediaSession { position: 80.0, ..a }, b]);
        sim.run(0.2);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [("Second player".to_string(), MediaAction::PlayPause)], "still chosen after the provider's next report");
        // the pill shows it too, for its minute
        sim.key(Key::Escape);
        sim.run(1.0);
        assert_eq!((owner(&mut sim), sim.state()["presentation"].clone()), ("media now".into(), json!("compact")));
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Media], "it does not play: no bars to move");
        sim.run(60.0);
        assert_eq!(sim.app().needs(), [Capability::Presence, Capability::Media, Capability::Spectrum], "then the island is back with what plays");
    }

    #[test]
    fn the_open_player_stays_with_its_session_until_a_chip_picks_another() {
        let mut sim = sim();
        set(&mut sim, "keep", json!(5));
        let (a, b, c) = (session("A", "First", ""), session("Second player", "Second", ""), session("C", "Third", ""));
        let resting = MediaSession { status: Paused, ..a.clone() };
        let to = |app: &str| (app.to_string(), MediaAction::PlayPause);
        // both play; the player opens on A, Windows' current one, and its button pauses it
        tell(&mut sim, vec![a, b.clone()]);
        let panel = open(&mut sim);
        click(&mut sim, panel, PLAY);
        // A says that it has stopped. What plays now is B, but a second click is still meant for A
        tell(&mut sim, vec![resting.clone(), b.clone()]);
        sim.run(0.2);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [to("A"), to("A")], "the player does not go over to another session under the pointer");
        // nor when A's time on the island is up and a third app starts to play, as Windows' current one
        sim.run(6.0);
        sim.send(SysEvent::Media(MediaState { sessions: vec![resting.clone(), b.clone(), c.clone()], current: Some(2) }));
        sim.run(0.2);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [to("A")], "nor when its time on the island is up and another app starts to play");
        // closed and opened again, it shows what the pill shows
        sim.key(Key::Escape);
        let panel = open(&mut sim);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [to("C")], "opened again, it shows what is on the island");
        // a chip changes it, and then it stays with that one
        click(&mut sim, panel, SECOND_CHIP);
        let stopped = MediaSession { status: Paused, ..b };
        sim.send(SysEvent::Media(MediaState { sessions: vec![resting.clone(), stopped, c.clone()], current: Some(2) }));
        sim.run(0.2);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [to("Second player")], "a chip changes it");
        // until its session is gone: then the player shows what is on the island
        tell(&mut sim, vec![resting, c]);
        sim.run(0.2);
        click(&mut sim, panel, PLAY);
        assert_eq!(sent(&mut sim), [to("C")], "its session is gone");
    }

    // ---- the sound ----

    #[test]
    fn the_sound_is_listened_to_only_while_its_bars_can_be_seen_moving() {
        let mut sim = sim();
        let quiet = vec![Capability::Presence, Capability::Media];
        let loud = vec![Capability::Presence, Capability::Media, Capability::Spectrum];
        assert_eq!(sim.app().needs(), quiet, "nothing plays");
        tell(&mut sim, vec![track()]);
        assert_eq!(sim.app().needs(), quiet, "its bars have not been drawn yet");
        sim.run(0.1); // (the pill fades in, and what its first picture asks for is in the update after it)
        assert_eq!(sim.app().needs(), loud);
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        assert_eq!(sim.app().needs(), quiet, "paused");
        tell(&mut sim, vec![track()]);
        set(&mut sim, "visualizer", json!(false));
        assert_eq!(sim.app().needs(), quiet, "the visualizer is off");
        set(&mut sim, "visualizer", json!(true));
        assert_eq!(sim.app().needs(), loud);
        sim.ipc("shell", "config.set", json!({ "path": "appearance.reduce_motion", "value": true }));
        assert_eq!(sim.app().needs(), quiet, "less motion is asked for");
        sim.ipc("shell", "config.set", json!({ "path": "appearance.reduce_motion", "value": false }));
        sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
        assert_eq!(sim.app().needs(), quiet, "a fullscreen app has the screen");
        sim.send(SysEvent::Presence(PresenceState::default()));
        assert_eq!(sim.app().needs(), loud);
    }

    /// The platform is asked to capture the sound.
    fn listens(sim: &mut Sim) -> bool {
        sim.app().needs().contains(&Capability::Spectrum)
    }

    /// A thirtieth of a second passes, and a frame of sound comes.
    fn frame(sim: &mut Sim) {
        sim.run(1.0 / 30.0);
        sim.send(loud(0.5));
    }

    #[test]
    fn music_that_starts_where_no_bars_are_drawn_is_not_listened_to() {
        // two things more urgent than music have the pill and the bubble
        let mut sim = Sim::new().with_modules(&[new, demo::new]);
        sim.enable("demo");
        for (key, priority) in [("tea", 60), ("copy", 50)] {
            sim.ipc("demo", "start", json!({ "key": key, "title": key, "priority": priority }));
        }
        sim.run(1.0);
        tell(&mut sim, vec![track()]);
        let state = sim.state();
        let role = state["activities"].as_array().and_then(|all| all.iter().find(|activity| activity["module"] == "media")).map(|music| &music["role"]);
        assert_eq!(role, Some(&json!("waiting")), "music is live, and neither the pill nor the bubble");
        for at in 0..30 {
            assert!(!listens(&mut sim), "frame {at}: its bars are nowhere to be seen, so there is nothing to listen for");
            frame(&mut sim);
        }
        // in the bubble there are no bars either; in the pill there are
        sim.ipc("demo", "end", json!({ "key": "copy" }));
        sim.run(1.0);
        assert_eq!(sim.state()["bubble"]["module"], "media");
        assert!(!listens(&mut sim), "the bubble");
        sim.ipc("demo", "end", json!({ "key": "tea" }));
        sim.run(1.0);
        assert!(owner(&mut sim) == "media now" && listens(&mut sim), "in the pill its bars are drawn, and the sound is listened to");
    }

    #[test]
    fn the_sound_is_let_go_when_the_bars_are_covered_and_taken_up_again_after() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        sim.run(0.5);
        for at in 0..30 {
            frame(&mut sim);
            assert!(listens(&mut sim), "frame {at}: in the pill every frame of sound is followed by a picture of its bars");
        }
        // Two seconds in which the island did not get to turn (behind a drag out of it,
        // say): the sound of all that time comes at once, and one picture follows it.
        for _ in 0..60 {
            sim.app().handle(loud(0.5));
        }
        sim.advance(2.0);
        assert!(listens(&mut sim), "sound that waited is not sound that nobody saw the bars of");
        // Home opens over the pill. The sound goes on, and no picture of the bars follows
        // it: it is let go, but not before Home has come to rest.
        assert!(sim.ipc("shell", "home", Value::Null).ok);
        for _ in 0..12 {
            frame(&mut sim);
        }
        assert!(sim.state()["view"] == "home" && listens(&mut sim), "0.4 s on: not while the glass may still be moving");
        for _ in 0..8 {
            frame(&mut sim);
        }
        assert!(!listens(&mut sim), "more than half a second of sound that nobody saw the bars of");
        // Home closes: the pill is back, and with it the bars
        assert!(sim.ipc("shell", "close", Value::Null).ok);
        sim.run(0.5);
        assert!(owner(&mut sim) == "media now" && listens(&mut sim), "the pill shows again");
        // Covered once more, and paused while it is: the pill comes back without bars. When
        // it plays again nothing else moves, so the picture of its bars has to ask for
        // the update in which the island asks for the sound.
        sim.ipc("shell", "home", Value::Null);
        for _ in 0..20 {
            frame(&mut sim);
        }
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        sim.ipc("shell", "close", Value::Null);
        sim.run(1.0);
        tell(&mut sim, vec![track()]);
        assert!(!listens(&mut sim), "its bars have not been drawn again yet");
        sim.advance(0.0);
        assert!(sim.update().animating && listens(&mut sim), "{:?}", sim.update());
    }

    #[test]
    fn the_bars_go_after_the_sound_and_come_to_rest() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        sim.run(1.0);
        assert!(!sim.update().animating, "no sound yet: the bars stand still");
        let sound = |level: f32, silent: bool| SysEvent::Spectrum(Spectrum { bands: vec![level; BANDS], level, silent });
        // How tall the first bar is: the bars are 3 px wide and 5 px apart, and the last ends 14 px from the pill's end.
        let first_bar = |sim: &mut Sim| {
            let (pill, frame) = (glass(sim), sim.frame().expect("a frame").clone());
            let (x, rows) = (pill.right() as i32 - 36, pill.y as i32..pill.bottom() as i32);
            let red = |y: i32| frame.rgba[((y - frame.origin.1) as usize * frame.width as usize + (x - frame.origin.0) as usize) * 4];
            rows.filter(|y| red(*y) > 100).count()
        };
        assert_eq!(first_bar(&mut sim), 6, "the still shape");
        sim.send(sound(1.0, false));
        sim.run(0.05);
        sim.advance(0.0); // (what a picture asks for is in the update after it)
        assert!(sim.update().next_wake.is_some_and(|secs| secs < 0.02), "they move toward it, picture by picture: {:?}", sim.update());
        let rising = first_bar(&mut sim);
        assert!(rising > 6 && rising < 16, "{rising}");
        sim.run(1.0);
        assert!(!sim.update().animating && first_bar(&mut sim) == 16, "and stand at full height");
        sim.send(sound(0.0, true));
        sim.run(1.0);
        assert!(!sim.update().animating && first_bar(&mut sim) == 4, "silence: dots");
        for i in 0..200 {
            sim.advance(0.01);
            assert!(!sim.update().redraw && sim.update().next_wake.is_none(), "update {i}: {:?}", sim.update());
        }
        // sound that comes while nothing plays is not shown when it plays again
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        sim.send(sound(1.0, false));
        tell(&mut sim, vec![track()]);
        sim.run(0.5);
        assert_eq!(first_bar(&mut sim), 6, "the still shape again, until sound is heard");
        // and with the visualizer off the bars do not follow it
        set(&mut sim, "visualizer", json!(false));
        sim.send(sound(1.0, false));
        sim.run(0.5);
        assert!(first_bar(&mut sim) == 6 && !sim.update().animating);
    }

    /// One frame of sound, every band this loud.
    fn loud(level: f32) -> SysEvent {
        SysEvent::Spectrum(Spectrum { bands: vec![level; BANDS], level, silent: level == 0.0 })
    }

    #[test]
    fn moving_bars_are_drawn_sixty_times_a_second_however_fast_the_loop_turns() {
        let mut sim = sim();
        tell(&mut sim, vec![track()]);
        sim.run(1.0);
        // 1 s in steps of 1 ms, with sound that jumps up and down 30 times in it, so that the bars never rest
        let drawn = sim.frame_times.len();
        for ms in 0..1000 {
            if ms % 33 == 0 {
                sim.send(loud((ms / 33 % 2) as f32));
            }
            sim.advance(0.001);
            assert!(!sim.update().animating, "{ms} ms: {:?}", sim.update());
        }
        let drawn = sim.frame_times.len() - drawn;
        assert!((55..=65).contains(&drawn), "{drawn} pictures in a second");
        // right after a picture the next one is a sixtieth of a second ahead
        sim.send(loud(0.5));
        sim.advance(0.0);
        let update = sim.update();
        assert!(!update.redraw && update.next_wake.is_some_and(|secs| (secs - 1.0 / 60.0).abs() < 1e-6), "{update:?}");
    }

    #[test]
    fn bars_that_are_paused_hidden_or_switched_off_ask_for_no_pictures() {
        let moving = || {
            let mut sim = sim();
            tell(&mut sim, vec![track()]);
            sim.run(1.0);
            sim.send(loud(1.0));
            sim.run(0.05);
            sim.advance(0.0);
            assert!(sim.update().next_wake.is_some_and(|secs| secs < 0.02), "the bars move: {:?}", sim.update());
            sim
        };
        let sleeps = |mut sim: Sim, why: &str| {
            sim.run(1.0); // (the pill settles)
            let drawn = sim.frame_times.len();
            for _ in 0..600 {
                sim.advance(1.0 / 60.0);
                let update = sim.update();
                assert!(!update.redraw && !update.animating && update.next_wake.is_none_or(|secs| secs > 40.0), "{why}: {update:?}");
            }
            assert_eq!(sim.frame_times.len(), drawn, "{why}");
        };
        let mut sim = moving();
        tell(&mut sim, vec![MediaSession { status: Paused, ..track() }]);
        sleeps(sim, "paused");
        let mut sim = moving();
        sim.send(SysEvent::Presence(PresenceState { fullscreen: true, ..Default::default() }));
        sleeps(sim, "hidden");
        let mut sim = moving();
        set(&mut sim, "visualizer", json!(false));
        sleeps(sim, "visualizer off");
    }

    // ---- whatever comes ----

    #[test]
    fn hostile_sessions_draw_in_every_shape_without_panic() {
        let mut sim = Sim::new().with_modules(&[new, demo::new]);
        sim.enable("demo");
        let arts = [None, picture(1, 1, 0xFF0000, 0xFF0000), picture(3, 400, 0x00FF00, 0x0000FF), picture(1024, 1024, 0x101010, 0xF0F0F0)];
        for (at, (name, title)) in HOSTILE.into_iter().enumerate() {
            let odd = [f64::NAN, -5.0, 1e300, f64::INFINITY, 0.0, 3.5, f64::NEG_INFINITY][at];
            let hostile = MediaSession {
                id: title.into(),
                app_name: title.into(),
                title: title.into(),
                artist: title.into(),
                album: title.into(),
                position: odd,
                duration: [odd, 229.0][at % 2],
                rate: odd,
                art: arts[at % arts.len()].clone(),
                ..track()
            };
            tell(&mut sim, vec![track()]);
            tell(&mut sim, vec![hostile, MediaSession { status: Paused, ..track() }]);
            sim.send(SysEvent::Spectrum(Spectrum { bands: vec![f32::NAN, 7.0, -1.0], level: f32::NAN, silent: false }));
            sim.run(1.0);
            let banner = glass(&mut sim);
            assert!(banner.w <= 440.0 && banner.h <= 96.0, "{name} as a banner: {banner:?}");
            sim.run(4.0);
            let pill = glass(&mut sim);
            assert!(pill.w >= 96.0 && pill.w <= 440.0 && pill.h == 34.0, "{name} in the pill: {pill:?}");
            sim.ipc("demo", "start", json!({ "key": "tea", "title": "Tea", "priority": 60 }));
            sim.run(0.6);
            assert_eq!(sim.state()["bubble"]["module"], "media", "{name} in the bubble");
            sim.ipc("demo", "end", json!({ "key": "tea" }));
            sim.run(0.6);
            let panel = open(&mut sim);
            assert!(panel.w == 380.0 && panel.h <= 176.0, "{name} in the player: {panel:?}");
            for at in [PREVIOUS, PLAY, NEXT, SCRUBBER_MIDDLE] {
                click(&mut sim, panel, at);
            }
            sim.key(Key::Escape);
            sim.leave();
            sim.run(0.5);
        }
        // fifty sessions at once
        tell(&mut sim, (0..50).map(|i| session(&format!("App {i}"), "Title", "")).collect());
        let panel = open(&mut sim);
        click(&mut sim, panel, SECOND_CHIP);
    }

    // ---- its parts ----

    /// Runs `f` on the module at second `now` of the island's clock.
    fn at<R>(media: &mut Media, now: f64, f: impl FnOnce(&mut Media, &mut Cx) -> R) -> R {
        with_cx(&META, &Config::default(), now, crate::sim::START, |cx| f(media, cx)).0
    }

    /// The provider reports these sessions at `now`.
    fn report(media: &mut Media, now: f64, sessions: Vec<MediaSession>, current: Option<usize>) {
        at(media, now, |media, cx| media.event(&SysEvent::Media(MediaState { sessions, current }), cx));
    }

    /// The id of the session on the island at `now`.
    fn shown(media: &mut Media, now: f64) -> Option<String> {
        at(media, now, |media, cx| media.shown(cx).map(|i| media.sources[i].session.id.clone()))
    }

    #[test]
    fn of_several_sessions_one_that_plays_is_shown_windows_current_one_first() {
        let mut media = Media::default();
        let (a, b) = (session("a", "A", ""), session("b", "B", ""));
        let resting = |s: &MediaSession| MediaSession { status: Paused, ..s.clone() };
        report(&mut media, 1.0, vec![a.clone(), b.clone()], Some(1));
        assert_eq!(shown(&mut media, 1.0).as_deref(), Some("b"), "both play: the one Windows calls current");
        report(&mut media, 2.0, vec![a.clone(), b.clone()], None);
        assert_eq!(shown(&mut media, 2.0).as_deref(), Some("a"), "no current one: the first");
        report(&mut media, 3.0, vec![a.clone(), resting(&b)], Some(1));
        assert_eq!(shown(&mut media, 3.0).as_deref(), Some("a"), "what plays comes before what stopped, current or not");
        report(&mut media, 4.0, vec![resting(&a), resting(&b)], Some(1));
        assert_eq!(shown(&mut media, 4.0).as_deref(), Some("b"), "both stopped a moment ago: the current one");
        assert_eq!(shown(&mut media, 62.9).as_deref(), Some("b"));
        assert_eq!(shown(&mut media, 63.0).as_deref(), Some("a"), "b's minute is up a second before a's");
        assert_eq!(shown(&mut media, 64.0), None);
        // between two tracks a session counts as what it was before
        report(&mut media, 70.0, vec![a.clone()], Some(0));
        report(&mut media, 71.0, vec![MediaSession { status: Changing, ..a.clone() }], Some(0));
        assert!(media.sources[0].playing && media.sources[0].paused.is_none());
        report(&mut media, 72.0, vec![resting(&a)], Some(0));
        report(&mut media, 73.0, vec![MediaSession { status: Changing, ..a.clone() }], Some(0));
        assert!(!media.sources[0].playing && media.sources[0].paused == Some(72.0));
        // two sessions of one app: the first stands for both
        report(&mut media, 80.0, vec![a.clone(), a.clone(), b.clone()], Some(1));
        assert_eq!((media.sources.len(), media.current), (2, Some(0)));
    }

    #[test]
    fn a_chosen_session_stays_chosen_through_the_providers_reports() {
        let mut media = Media::default();
        let (a, b) = (session("a", "A", ""), MediaSession { status: Paused, ..session("b", "B", "") });
        report(&mut media, 10.0, vec![a.clone(), b.clone()], Some(0));
        assert_eq!(shown(&mut media, 10.0).as_deref(), Some("a"));
        let wake = at(&mut media, 11.0, |media, cx| {
            media.pick(1, cx);
            cx.out.wake
        });
        assert_eq!(shown(&mut media, 11.0).as_deref(), Some("b"), "the chip's session, though it does not play");
        assert_eq!(wake, Some(71.0), "and a tick for when its time on the island is up");
        // the provider reports again: other positions, another order, another current one
        report(&mut media, 12.0, vec![MediaSession { position: 99.0, ..a.clone() }, b.clone()], Some(0));
        assert_eq!(shown(&mut media, 12.0).as_deref(), Some("b"));
        report(&mut media, 13.0, vec![b.clone(), a.clone()], Some(1));
        assert_eq!((shown(&mut media, 13.0).as_deref(), media.chosen.as_deref()), (Some("b"), Some("b")));
        // it plays: chosen for as long as it does, and for its minute after
        report(&mut media, 20.0, vec![MediaSession { status: Playing, ..b.clone() }, a.clone()], Some(1));
        report(&mut media, 500.0, vec![b.clone(), a.clone()], Some(1));
        assert_eq!(shown(&mut media, 559.0).as_deref(), Some("b"));
        at(&mut media, 560.0, |media, cx| media.tick(cx));
        assert_eq!((shown(&mut media, 560.0).as_deref(), media.chosen.as_deref()), (Some("a"), None), "then the island is back with what plays");
        // a choice ends with its session
        at(&mut media, 561.0, |media, cx| media.pick(0, cx));
        assert_eq!(media.chosen.as_deref(), Some("b"));
        report(&mut media, 562.0, vec![a.clone()], Some(0));
        assert_eq!((shown(&mut media, 562.0).as_deref(), media.chosen.as_deref()), (Some("a"), None));
        at(&mut media, 563.0, |media, cx| media.pick(7, cx)); // (a chip that is no longer there)
    }

    #[test]
    fn the_position_moves_on_only_while_it_plays_and_stops_at_the_end() {
        let playing = MediaSession { status: Playing, position: 10.0, duration: 200.0, rate: 1.0, ..Default::default() };
        assert_eq!(position_at(&playing, 5.0), 15.0);
        assert_eq!(position_at(&MediaSession { rate: 2.0, ..playing.clone() }, 5.0), 20.0, "at its rate");
        assert_eq!(position_at(&playing, 500.0), 200.0, "not past the end");
        assert_eq!(position_at(&MediaSession { duration: 0.0, ..playing.clone() }, 500.0), 510.0, "no timeline: no end");
        assert_eq!(position_at(&playing, -5.0), 10.0, "never backward");
        for frozen in [Paused, Stopped, Changing] {
            assert_eq!(position_at(&MediaSession { status: frozen, ..playing.clone() }, 5.0), 10.0, "{frozen:?}");
        }
        // numbers from outside can be anything
        for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0] {
            assert_eq!(position_at(&MediaSession { rate: odd, ..playing.clone() }, 5.0), 15.0, "a rate of {odd} counts as 1");
            assert_eq!(length(&MediaSession { duration: odd, ..playing.clone() }), None, "a duration of {odd} is no timeline");
            let from = position_at(&MediaSession { position: odd, ..playing.clone() }, 0.0);
            assert!((0.0..=200.0).contains(&from), "a position of {odd} became {from}");
        }
        assert_eq!(length(&playing), Some(200.0));
        assert_eq!(length(&MediaSession { duration: 1e9, ..playing }), None, "a track of thirty years is none");
    }

    #[test]
    fn the_module_reckons_the_position_from_the_time_of_the_report() {
        let mut media = Media::default();
        let place = |media: &Media, now: f64| position_at(&media.sources[0].session, now - media.sources[0].at);
        report(&mut media, 100.0, vec![track()], Some(0));
        assert_eq!((place(&media, 100.0), place(&media, 130.0)), (42.0, 72.0), "it plays: half a minute on");
        report(&mut media, 130.0, vec![MediaSession { status: Paused, position: 72.0, ..track() }], Some(0));
        assert_eq!(place(&media, 500.0), 72.0, "paused: it stays");
        report(&mut media, 500.0, vec![MediaSession { position: 72.0, rate: 1.5, ..track() }], Some(0));
        assert_eq!(place(&media, 510.0), 87.0, "at one and a half times the speed");
        assert_eq!(place(&media, 5000.0), 229.0, "and no further than the end");
    }

    #[test]
    fn times_read_as_minutes_and_seconds_with_hours_where_the_track_has_them() {
        assert_eq!([clock(0.0, 229.0), clock(42.9, 229.0), clock(229.0, 229.0)], ["0:00", "0:42", "3:49"]);
        assert_eq!([clock(42.0, 3765.0), clock(3599.0, 3765.0), clock(3765.0, 3765.0)], ["0:00:42", "0:59:59", "1:02:45"]);
        assert_eq!([clock(-3.0, 60.0), clock(f64::NAN, 60.0)], ["0:00", "0:00"]);
    }

    #[test]
    fn a_session_is_called_by_what_it_has() {
        let lines = |title: &str, artist: &str, album: &str, app: &str| {
            let said = MediaSession { title: title.into(), artist: artist.into(), album: album.into(), app_name: app.into(), ..Default::default() };
            let source = Source { session: said, at: 0.0, playing: true, paused: None, accent: THEME.violet, known: None };
            let (title, under) = banner_lines(&source);
            [title.to_string(), under.to_string()]
        };
        assert_eq!(lines("Glass Harbor", "Nine Lanterns", "Tides", "Spotify"), ["Glass Harbor", "Nine Lanterns"]);
        assert_eq!(lines("Glass Harbor", " ", "Tides", "Spotify"), ["Glass Harbor", "Tides"], "no artist: the album");
        assert_eq!(lines("A video", "", "", "Firefox"), ["A video", "Firefox"], "neither: the app");
        assert_eq!(lines("", "", "", "Firefox"), ["Firefox", ""], "no title: the app, once");
        assert_eq!(lines("\n", "", "", ""), ["Media", ""]);
    }

    #[test]
    fn the_accent_comes_from_the_cover_and_is_violet_without_one() {
        let mut media = Media::default();
        report(&mut media, 1.0, vec![track(), MediaSession { art: lagoon(), ..session("Firefox", "A video", "") }], Some(1));
        assert_eq!(media.sources[0].accent, THEME.violet);
        let sea = media.sources[1].accent;
        assert!(sea.b > sea.r && sea.g > sea.r, "the lagoon's cover gives a blue-green: {sea:?}");
        let mut listed = Vec::new();
        at(&mut media, 1.0, |media, cx| media.activities(cx, &mut listed));
        assert_eq!(listed, [Activity::live("now", 40, 1.0).accent(sea).expandable()], "one activity, in the color of what is shown");
    }
}

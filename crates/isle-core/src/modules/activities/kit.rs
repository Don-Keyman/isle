//! What the three kinds of live activity share (posted ones, captured window progress,
//! downloads): how something running looks in the pill and in the bubble, how its ending is
//! announced, and how its numbers are written. One look for all three, so that a build, a
//! copy and a download read as the same kind of thing.

use crate::color::Color;
use crate::geom::{size, vec2, Rect, Size};
use crate::gfx::{look, Align, Gfx, Icon, TextStyle};
use crate::image::Image;
use crate::ui::{Ui, THEME};

/// In the pill: the mark and the space after it, the longest title that is shown without
/// scrolling it, and the space between the title and the value at the right end.
const MARK: f32 = 16.0;
const MARK_GAP: f32 = 8.0;
const TITLE_MAX: f32 = 220.0;
const VALUE_GAP: f32 = 10.0;
/// The lit segment that stands for work of unknown length: this much of a turn long, at this
/// many turns a second, a step this often however fast the display is. They are the island's
/// own numbers for the pill's edge, so the ring in the bubble and the bar in the open view
/// move as the edge does.
const BUSY_LENGTH: f32 = 0.2;
const BUSY_SPEED: f64 = 0.4;
const BUSY_STEP: f64 = 1.0 / 60.0;
/// The mark at the left of a banner, and the space between it and the text.
const BADGE: f32 = 28.0;
const BADGE_GAP: f32 = 12.0;
/// The room a banner's text can get: the widest banner there is, less mark and padding.
const BANNER_TEXT: f32 = 440.0 - 2.0 * THEME.pad_banner - BADGE - BADGE_GAP;
/// Above and below a banner's text.
const BANNER_PAD: f32 = 14.0;

/// What stands for the thing itself: one of the island's icons, or the app's own.
#[derive(Clone, Copy)]
pub enum Mark<'a> {
    Icon(Icon),
    Image(&'a Image),
}

impl Mark<'_> {
    pub fn draw(self, ui: &mut Ui, rect: Rect, color: Color) {
        match self {
            Mark::Icon(icon) => ui.icon(rect, icon, color),
            Mark::Image(image) => ui.image(rect, image, rect.w.min(rect.h) / 4.0),
        }
    }
}

/// How something ended. It decides the mark and the color of the banner that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Cancelled,
}

impl Outcome {
    /// Mint for success and Coral for failure, the design's signals; a cancelled thing has
    /// nothing to signal.
    pub fn color(self) -> Color {
        match self {
            Outcome::Done => THEME.mint,
            Outcome::Failed => THEME.coral,
            Outcome::Cancelled => THEME.mute,
        }
    }

    /// The line under the title when the program gave no message of its own:
    /// "Done in 1m 12s", or the bare word for what took under a second.
    pub fn sentence(self, secs: f64) -> String {
        let (word, link) = match self {
            Outcome::Done => ("Done", "in"),
            Outcome::Failed => ("Failed", "after"),
            Outcome::Cancelled => ("Cancelled", "after"),
        };
        span(secs).map_or(word.into(), |span| format!("{word} {link} {span}"))
    }
}

// ---- numbers ----

/// "62%". Whole percent, rounded down: 100 stands only for all of it. Whatever comes in
/// (the fraction is someone else's arithmetic), a percentage from 0 to 100 comes out.
pub fn percent(fraction: f64) -> String {
    // (the sliver is for fractions that arrive a hair under their value: 0.29 times 100 is 28.999..)
    let whole = if fraction.is_finite() { (fraction.clamp(0.0, 1.0) * 100.0 + 1e-4).floor() } else { 0.0 };
    format!("{whole}%")
}

fn whole_secs(secs: f64) -> u64 {
    if secs.is_finite() {
        secs.max(0.0) as u64
    } else {
        0
    }
}

/// A running time as a clock shows it: "0:07", "1:12", "1:02:03".
pub fn clock(secs: f64) -> String {
    let secs = whole_secs(secs);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A length of time as a sentence says it: "45s", "1m 12s", "2h 5m". None for under a second.
pub fn span(secs: f64) -> Option<String> {
    let secs = whole_secs(secs);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let parts = if h > 0 { [(h, "h"), (m, "m")] } else { [(m, "m"), (s, "s")] };
    let said: Vec<String> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| format!("{n}{unit}")).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// A size as Windows writes it, in steps of 1024: "850 KB", "3.1 MB", "12 MB", "1.2 GB".
pub fn bytes(n: u64) -> String {
    let (mut value, mut unit) = (n as f64 / 1024.0, 0);
    while value >= 999.5 && unit < 3 {
        (value, unit) = (value / 1024.0, unit + 1);
    }
    let unit = ["KB", "MB", "GB", "TB"][unit];
    // one decimal under ten and none from there on, so it is never more than three digits
    if n > 0 && value < 9.95 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}

/// "3.1 MB/s". A speed that is not a number (it is measured by someone else) reads as none.
pub fn speed(bytes_per_sec: f64) -> String {
    format!("{}/s", bytes(whole_secs(bytes_per_sec)))
}

/// `text` with a zero for every digit: as wide as it gets while it keeps this many digits,
/// since digits are tabular. For the room a changing number is given.
pub fn zeros(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

/// Where the lit segment is right now, in turns. It travels, and asks to be drawn again
/// for its next step: on a wake, not with every frame of the display, because work of
/// unknown length can take hours. With less motion asked for it stays at `rest` and asks
/// for nothing. Both are what the island does with the segment on the pill's edge.
fn travel(ui: &mut Ui, rest: f32) -> f32 {
    if ui.reduce_motion() {
        return rest;
    }
    ui.wake_in(BUSY_STEP);
    (ui.now() * BUSY_SPEED).fract() as f32
}

// ---- the pill ----

/// The size of a pill with a mark, `title` and a value at the right that gets as wide as
/// `widest` at most. Measuring for the widest keeps the pill still while the value changes.
pub fn pill_size(gfx: &mut Gfx, title: &str, widest: &str) -> Size {
    let title = gfx.measure(title, &THEME.primary(THEME.body)).w.min(TITLE_MAX);
    let value = gfx.measure(widest, &THEME.secondary(THEME.body)).w;
    size(2.0 * THEME.pad_pill + MARK + MARK_GAP + title + VALUE_GAP + value, look::PILL_HEIGHT)
}

/// The pill: the mark in the accent, the title, and `value` at the right in the room `widest`
/// takes. There is no bar: progress is the pill's lit edge, which the island draws.
pub fn pill(ui: &mut Ui, mark: Mark, accent: Color, title: &str, value: &str, widest: &str) {
    let value_style = THEME.secondary(THEME.body);
    let row = ui.rect().inset_xy(THEME.pad_pill, 0.0);
    let (icon, row) = row.split_left(MARK);
    mark.draw(ui, Rect::from_center(icon.center(), size(MARK, MARK)), accent);
    let room = ui.measure(widest, &value_style).w;
    let (text, end) = Rect { x: row.x + MARK_GAP, w: (row.w - MARK_GAP).max(0.0), ..row }.split_right(room);
    ui.label_in(end, value, Align::Right, &value_style);
    ui.marquee("title", Rect { w: (text.w - VALUE_GAP).max(0.0), ..text }, title, &THEME.primary(THEME.body));
}

// ---- the bubble ----

/// The bubble: the mark, and around it the bubble's own edge lit as the pill's would be,
/// to `progress`, or with a segment traveling round it for work of unknown length (one
/// that is to stay put sits over the top, where the pill's does).
pub fn bubble(ui: &mut Ui, mark: Mark, accent: Color, progress: Option<f32>, busy: bool) {
    let rect = ui.rect();
    let (center, radius) = (rect.center(), rect.w.min(rect.h) / 2.0 - 1.0);
    match progress {
        Some(fraction) if fraction.is_finite() => ui.canvas().ring(center, radius, 2.0, 0.0, fraction.clamp(0.0, 1.0), accent),
        None if busy => {
            let at = travel(ui, 1.0 - BUSY_LENGTH / 2.0);
            ui.canvas().ring(center, radius, 2.0, at, at + BUSY_LENGTH, accent);
        }
        _ => {}
    }
    mark.draw(ui, rect.inset(9.0), accent);
}

// ---- the banner ----

fn banner_styles() -> (TextStyle, TextStyle) {
    (THEME.primary(THEME.title), THEME.secondary(THEME.small))
}

/// Height of `line` under a banner's title when the text is `width` wide: up to two lines.
fn banner_line(gfx: &mut Gfx, line: &str, width: f32) -> Size {
    if line.is_empty() {
        return Size::default();
    }
    gfx.measure_wrapped(line, &banner_styles().1, width, 2)
}

/// The size of a banner with a mark, `title` and under it `line` (which may be empty, and
/// wraps once if it is long): as wide as its text, as far as banners go.
pub fn banner_size(gfx: &mut Gfx, title: &str, line: &str) -> Size {
    let head = banner_styles().0;
    let below = banner_line(gfx, line, BANNER_TEXT);
    let width = gfx.measure(title, &head).w.max(below.w).min(BANNER_TEXT);
    size(2.0 * THEME.pad_banner + BADGE + BADGE_GAP + width.ceil(), 2.0 * BANNER_PAD + head.line_height() + below.h)
}

/// Draws a banner's text and returns the box for its mark. In a banner wider than its
/// text (there is a narrowest banner) mark and text sit in the middle together.
pub fn banner(ui: &mut Ui, title: &str, line: &str) -> Rect {
    let (head, body) = banner_styles();
    let inner = ui.rect().inset_xy(THEME.pad_banner, 0.0);
    let room = (inner.w - BADGE - BADGE_GAP).max(0.0);
    let below = banner_line(ui.canvas().gfx(), line, room);
    let width = ui.measure(title, &head).w.max(below.w).min(room);
    let mark = Rect { x: inner.x + ((room - width) / 2.0).floor(), w: BADGE, ..inner };
    // (laid out in the room it was measured for, so that it wraps here as it did there)
    let text = Rect { x: mark.right() + BADGE_GAP, w: room, ..inner };
    let block = Rect::from_center(text.center(), size(room, head.line_height() + below.h));
    let (first, rest) = block.split_top(head.line_height());
    ui.label(first, title, &head);
    if !line.is_empty() {
        ui.canvas().text_wrapped(line, rest, Align::Left, 2, &body);
    }
    Rect::from_center(mark.center(), size(BADGE, BADGE))
}

/// The mark of an ending: a disc in the outcome's color with a check, a cross or a dash on
/// it. Shape and color both say which, so that neither has to be read.
pub fn badge(ui: &mut Ui, rect: Rect, outcome: Outcome) {
    let (center, side) = (rect.center(), rect.w.min(rect.h));
    // Drawn here, as fractions of the disc, and cut out of it to the glass: the icon set's
    // hairlines get lost on a disc this small.
    let strokes: &[[f32; 4]] = match outcome {
        Outcome::Done => &[[-0.2, 0.03, -0.06, 0.17], [-0.06, 0.17, 0.21, -0.13]],
        Outcome::Failed => &[[-0.15, -0.15, 0.15, 0.15], [-0.15, 0.15, 0.15, -0.15]],
        Outcome::Cancelled => &[[-0.17, 0.0, 0.17, 0.0]],
    };
    let canvas = ui.canvas();
    canvas.fill_circle(center, side / 2.0, outcome.color());
    for [x0, y0, x1, y1] in strokes {
        canvas.line(center + vec2(*x0, *y0) * side, center + vec2(*x1, *y1) * side, side * 0.085, look::GLASS);
    }
}

// ---- the open view ----

/// A thin bar for the open view: filled to `progress`, or with the lit segment passing
/// through it when there is no telling how far along things are (one that is to stay put
/// sits in the middle of the bar).
pub fn bar(ui: &mut Ui, rect: Rect, progress: Option<f32>, color: Color) {
    ui.progress_bar(rect, progress.unwrap_or(0.0), color);
    if progress.is_none() {
        let width = rect.w * BUSY_LENGTH;
        let x = rect.x - width + (rect.w + width) * travel(ui, 0.5);
        let c = ui.canvas();
        c.push_clip(rect);
        c.fill_rrect(Rect { x, w: width, ..rect }, rect.h / 2.0, color);
        c.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_whole_and_only_all_of_it_is_100() {
        for (fraction, text) in [(0.0, "0%"), (0.004, "0%"), (0.07, "7%"), (0.29, "29%"), (0.425, "42%"), (0.57, "57%"), (0.999, "99%"), (1.0, "100%")] {
            assert_eq!(percent(fraction), text, "{fraction}");
        }
        // every whole percent survives the trip through an f32, which is how captured progress arrives
        for whole in 0..=100u32 {
            assert_eq!(percent((whole as f32 / 100.0) as f64), format!("{whole}%"));
            assert_eq!(percent(whole as f64 / 100.0), format!("{whole}%"));
        }
        for (odd, text) in [(-0.5, "0%"), (7.0, "100%"), (f64::NAN, "0%"), (f64::INFINITY, "0%"), (f64::NEG_INFINITY, "0%")] {
            assert_eq!(percent(odd), text, "{odd}");
        }
    }

    #[test]
    fn running_times_read_like_a_clock() {
        for (secs, text) in [(0.0, "0:00"), (7.9, "0:07"), (59.99, "0:59"), (60.0, "1:00"), (72.0, "1:12"), (725.0, "12:05"), (3599.0, "59:59"), (3723.0, "1:02:03"), (360_000.0, "100:00:00")] {
            assert_eq!(clock(secs), text, "{secs}");
        }
        for odd in [-5.0, f64::NAN, f64::INFINITY] {
            assert_eq!(clock(odd), "0:00", "{odd}");
        }
        assert_eq!((zeros("1:12"), zeros("12:05"), zeros("1:02:03"), zeros("3.1 MB/s")), ("0:00".into(), "00:00".into(), "0:00:00".into(), "0.0 MB/s".into()));
    }

    #[test]
    fn lengths_of_time_read_like_a_sentence() {
        for (secs, text) in [(1.0, "1s"), (45.9, "45s"), (60.0, "1m"), (72.0, "1m 12s"), (600.0, "10m"), (3600.0, "1h"), (7530.0, "2h 5m"), (90_000.0, "25h")] {
            assert_eq!(span(secs).as_deref(), Some(text), "{secs}");
        }
        for none in [0.0, 0.99, -3.0, f64::NAN] {
            assert_eq!(span(none), None, "{none}");
        }
        assert_eq!(Outcome::Done.sentence(72.4), "Done in 1m 12s");
        assert_eq!(Outcome::Failed.sentence(72.4), "Failed after 1m 12s");
        assert_eq!(Outcome::Cancelled.sentence(5.0), "Cancelled after 5s");
        assert_eq!((Outcome::Done.sentence(0.2), Outcome::Failed.sentence(0.2), Outcome::Cancelled.sentence(f64::NAN)), ("Done".into(), "Failed".into(), "Cancelled".into()));
    }

    #[test]
    fn sizes_and_speeds_never_take_more_than_three_digits() {
        const MB: u64 = 1024 * 1024;
        for (n, text) in [
            (0, "0 KB"),
            (512, "0.5 KB"),
            (1024, "1.0 KB"),
            (10 * 1024, "10 KB"),
            (850 * 1024, "850 KB"),
            (1023 * 1024, "1.0 MB"),
            (3 * MB + 100_000, "3.1 MB"),
            (13 * MB - 600_000, "12 MB"),
            (999 * MB, "999 MB"),
            (1000 * MB, "1.0 GB"),
            (1288 * MB, "1.3 GB"),
            (u64::MAX, "16777216 TB"),
        ] {
            assert_eq!(bytes(n), text, "{n}");
        }
        // 9.95 and up would round to "10.0": it is written without the decimal instead
        assert_eq!(bytes((9.96 * MB as f64) as u64), "10 MB");
        assert_eq!(speed(3.1 * MB as f64), "3.1 MB/s");
        for odd in [0.0, -1.0, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!(speed(odd), "0 KB/s", "{odd}");
        }
    }
}

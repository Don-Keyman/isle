//! The widgets. Each takes the rectangle it fills; the clickable ones take an id first.

use super::{Id, Response, Ui, MARK, THEME};
use crate::color::Color;
use crate::geom::{rect, vec2, Rect, Size};
use crate::gfx::{Align, Brush, Icon, TextStyle};
use crate::image::Image;
use crate::spring::Spring;
use crate::sys::Key;
use std::hash::Hash;

/// How long a marquee rests at each end, and how fast it moves (logical pixels a second).
const MARQUEE_PAUSE: f64 = 1.5;
const MARQUEE_SPEED: f64 = 28.0;
/// While it moves it is drawn this often, however fast the display is.
const MARQUEE_STEP: f64 = 1.0 / 60.0;
/// Width of the soft edge where a marquee's text is cut.
const MARQUEE_FADE: f32 = 12.0;
/// Logical pixels a scroll area moves per wheel notch.
const WHEEL_STEP: f32 = 56.0;
/// Height of the soft edge where a scroll area's content continues.
const SCROLL_FADE: f32 = 16.0;

impl Ui<'_, '_> {
    /// One line of text at the left of `rect`, capitals centered vertically, cut with an
    /// ellipsis if it is too long. Returns the size drawn.
    pub fn label(&mut self, rect: Rect, text: &str, style: &TextStyle) -> Size {
        self.label_in(rect, text, Align::Left, style)
    }

    /// [`label`](Self::label), centered or at the right.
    pub fn label_in(&mut self, rect: Rect, text: &str, align: Align, style: &TextStyle) -> Size {
        // A box cut to the text's measured width can come out a hair too narrow after the
        // layout arithmetic. That must not cost the text its last letters: half a pixel of
        // slack, on the side the text is not aligned to.
        let slack = match align {
            Align::Left => 0.0,
            Align::Center => 0.25,
            Align::Right => 0.5,
        };
        self.canvas.text_in(text, Rect { x: rect.x - slack, w: rect.w + 0.5, ..rect }, align, style)
    }

    /// One line of text that scrolls back and forth when it does not fit `rect`, resting
    /// 1.5 s at each end. Text that fits is a plain label, and so is any text when the user
    /// asked for less motion: cut with an ellipsis, it stays put. For text in the pill that
    /// can be long; elsewhere a label's ellipsis is quieter.
    pub fn marquee(&mut self, id: impl Hash, rect: Rect, text: &str, style: &TextStyle) {
        let width = self.measure(text, style).w;
        let overflow = width - rect.w;
        if overflow <= 0.5 || self.st.reduce_motion {
            self.label(rect, text, style);
            return;
        }
        // (the text is part of the id, so a new text starts from its beginning)
        let id = self.id((id, text));
        let now = self.cx.now;
        let since = now - *self.memory(id, now);
        let travel = overflow as f64 / MARQUEE_SPEED;
        let t = since.rem_euclid(2.0 * (MARQUEE_PAUSE + travel));
        // where in the cycle: resting at the start, moving, resting at the end, moving back
        let (shift, rest) = if t < MARQUEE_PAUSE {
            (0.0, Some(MARQUEE_PAUSE - t))
        } else if t < MARQUEE_PAUSE + travel {
            ((t - MARQUEE_PAUSE) * MARQUEE_SPEED, None)
        } else if t < 2.0 * MARQUEE_PAUSE + travel {
            (overflow as f64, Some(2.0 * MARQUEE_PAUSE + travel - t))
        } else {
            (overflow as f64 - (t - 2.0 * MARQUEE_PAUSE - travel) * MARQUEE_SPEED, None)
        };
        // A long title scrolls for as long as it shows, which can be hours: by itself it
        // moves 60 times a second, on a wake of its own, and not with every frame of the
        // display. (While something else moves it is drawn with that, where the time puts it.)
        self.wake_in(rest.unwrap_or(MARQUEE_STEP));
        let shift = shift as f32;
        let c = &mut *self.canvas;
        c.push_clip(rect);
        c.text_in(text, Rect { x: rect.x - shift, w: width + 2.0, ..rect }, Align::Left, style);
        // The glass is black, so black over the text fades it out toward a cut end.
        let (black, clear) = (Color::BLACK, Color::BLACK.with_alpha(0.0));
        if shift > 0.5 {
            c.fill_rect(Rect { w: MARQUEE_FADE, ..rect }, Brush::Horizontal(black, clear));
        }
        if shift < overflow - 0.5 {
            c.fill_rect(Rect { x: rect.right() - MARQUEE_FADE, w: MARQUEE_FADE, ..rect }, Brush::Horizontal(clear, black));
        }
        c.pop_clip();
    }

    /// An icon as large as fits in `rect`, centered.
    pub fn icon(&mut self, rect: Rect, icon: Icon, color: Color) {
        self.canvas.icon(icon, rect, color);
    }

    /// A bitmap scaled to cover `rect`, with rounded corners.
    pub fn image(&mut self, rect: Rect, image: &Image, radius: f32) {
        self.canvas.image(image, rect, radius, 1.0);
    }

    /// The fill of something clickable: white at 7%, 11% under the pointer, 5% pressed
    /// (fading between them), with corners of `radius`. Draw its content over it.
    pub fn tile_with_radius(&mut self, id: impl Hash, rect: Rect, radius: f32) -> Response {
        let id = self.id(id);
        let response = self.respond(id, rect);
        let alpha = match response {
            Response { pressed: true, .. } => THEME.tile_pressed.a,
            Response { hovered: true, .. } => THEME.tile_hover.a,
            _ => THEME.tile.a,
        };
        let alpha = self.spring(id, alpha, Spring::new(alpha).tuned(0.15, 1.0));
        self.canvas.fill_rrect(rect, radius, Color::WHITE.with_alpha(alpha));
        self.mark(id, rect, radius);
        response
    }

    /// A tile: the island's one kind of surface for things that can be clicked.
    pub fn tile(&mut self, id: impl Hash, rect: Rect) -> Response {
        self.tile_with_radius(id, rect, THEME.radius)
    }

    /// A button with a text label. True when clicked.
    pub fn button(&mut self, id: impl Hash, rect: Rect, label: &str) -> bool {
        let response = self.tile_with_radius(id, rect, THEME.radius_small);
        self.label_in(rect.inset_xy(8.0, 0.0), label, Align::Center, &THEME.primary(THEME.body));
        response.clicked
    }

    /// A round button that is only its icon until the pointer is over it. True when clicked.
    pub fn icon_button(&mut self, id: impl Hash, rect: Rect, icon: Icon) -> bool {
        let id = self.id(id);
        let response = self.respond(id, rect);
        let alpha = match response {
            Response { pressed: true, .. } => THEME.tile_pressed.a,
            Response { hovered: true, .. } => THEME.tile_hover.a,
            _ => 0.0,
        };
        let alpha = self.spring(id, alpha, Spring::new(alpha).tuned(0.15, 1.0));
        let side = rect.w.min(rect.h);
        self.canvas.fill_circle(rect.center(), side / 2.0, Color::WHITE.with_alpha(alpha));
        self.canvas.icon(icon, Rect::from_center(rect.center(), Size { w: (side / 2.0).round(), h: (side / 2.0).round() }), THEME.ink);
        self.mark(id, Rect::from_center(rect.center(), Size { w: side, h: side }), side / 2.0);
        response.clicked
    }

    /// A switch at the right end of `rect`. All of `rect` is the click target, so give it
    /// the whole row and draw the row's label first. True when the user flipped it.
    pub fn toggle(&mut self, id: impl Hash, rect: Rect, on: &mut bool) -> bool {
        let id = self.id(id);
        let response = self.respond(id, rect);
        if response.clicked {
            *on = !*on;
        }
        let t = self.spring(id, *on as u8 as f32, Spring::new(*on as u8 as f32).tuned(0.2, 1.0)).clamp(0.0, 1.0);
        let track = rect.split_right(36.0).1.inset_xy(0.0, (rect.h - 20.0) / 2.0);
        let lift = if response.hovered { 0.06 } else { 0.0 };
        // off: a dim track with a grey knob. on: an ink track with a black knob.
        self.canvas.fill_rrect(track, 10.0, THEME.track.lerp(THEME.ink, t).fade(1.0 + lift / THEME.track.a * (1.0 - t)));
        let knob = vec2(track.x + 10.0 + 16.0 * t, track.center().y);
        self.canvas.fill_circle(knob, 7.0, THEME.mute.lerp(Color::BLACK, t));
        // (around the switch and clear of it: on a track that is ink the ring would not show)
        self.mark(id, track.inset(-2.0 * MARK), 10.0 + 2.0 * MARK);
        response.clicked
    }

    /// A horizontal slider for a value from 0 to 1: drag it, or turn the wheel over it
    /// (5% a notch). Under the keyboard's mark Left and Right move it by as much, Home
    /// and End to its ends. True on every frame in which the user changed the value. While
    /// it is being dragged it shows where the pointer is, whatever `value` was set to meanwhile.
    /// A value outside 0 to 1 is read as the nearer end, NaN or an infinity as 0, and
    /// handed back so; that alone is not a change.
    pub fn slider(&mut self, id: impl Hash, rect: Rect, value: &mut f32) -> bool {
        let id = self.id(id);
        let response = self.respond(id, rect);
        let track = Rect { x: rect.x + 8.0, y: rect.center().y - 2.0, w: (rect.w - 16.0).max(1.0), h: 4.0 };
        // (NaN would pass through `clamp`, and never equal itself in the comparison at the end)
        let before = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let mut v = before;
        let dragging = self.st.active == Some(id) && (self.st.input.down || self.st.input.released);
        if let (true, Some(p)) = (dragging, self.st.input.pointer) {
            v = ((p.x - track.x) / track.w).clamp(0.0, 1.0);
        } else {
            v = (v + self.take_wheel(rect) * 0.05).clamp(0.0, 1.0);
            let st = &mut *self.st;
            // (its keys went down while it was marked, wherever Tab has taken the mark since)
            let mut marked = st.focus == Some(id);
            for (_, key) in st.focus_keys.iter().filter(|(on, _)| *on == id) {
                marked = true;
                v = match key {
                    Key::Left => (v - 0.05).max(0.0),
                    Key::Right => (v + 0.05).min(1.0),
                    Key::Home => 0.0,
                    Key::End => 1.0,
                    _ => v,
                };
            }
            // (what the new value does shows in the next frame, as after a notch of the wheel)
            st.wants_frame |= marked && v != before;
        }
        *value = v;
        let grow = self.spring(id, if response.hovered || dragging { 8.0 } else { 6.0 }, Spring::new(6.0).tuned(0.15, 1.0));
        let c = &mut *self.canvas;
        c.fill_rrect(track, 2.0, THEME.track);
        c.fill_rrect(Rect { w: track.w * v, ..track }, 2.0, THEME.ink);
        let knob = vec2(track.x + track.w * v, track.center().y);
        c.fill_circle(knob, grow, THEME.ink);
        // A pill as long as the slider, and as clear of the knob as the ring of a switch is of
        // its track: of a knob at an end of its track too, where the pill gives way to it.
        let clear = grow + 2.0 * MARK;
        let (left, right) = (rect.x.min(knob.x - clear), rect.right().max(knob.x + clear));
        self.mark(id, Rect { x: left, y: knob.y - clear, w: right - left, h: 2.0 * clear }, f32::MAX);
        v != before
    }

    /// A row of choices with one selected. True when the user picked another.
    pub fn segmented(&mut self, id: impl Hash, rect: Rect, labels: &[&str], selected: &mut usize) -> bool {
        let id = self.id(id);
        let n = labels.len().max(1);
        let width = rect.w / n as f32;
        let segment = |i: usize| Rect { x: rect.x + width * i as f32, w: width, ..rect };
        let before = *selected;
        for i in 0..labels.len() {
            if self.respond(Id(super::hash(id.0, i)), segment(i)).clicked {
                *selected = i;
            }
        }
        self.canvas.fill_rrect(rect, THEME.radius_small, THEME.tile);
        // The thumb's place is remembered as a segment number, not as a pixel: whatever
        // moves or resizes the control (a setting that moves the island it is on) takes
        // the thumb along in the same frame, and only another choice makes it slide. (In
        // hundredths of a segment: a spring comes to rest within 0.01 of its target,
        // which is then a few hundredths of a pixel.)
        let at = (*selected).min(n - 1) as f32 * 100.0;
        let at = self.spring(id, at, Spring::new(at).tuned(0.25, 0.9)) / 100.0;
        self.canvas.fill_rrect(Rect { x: rect.x + width * at, w: width, ..rect }.inset(2.0), THEME.radius_small - 2.0, THEME.track);
        for (i, label) in labels.iter().enumerate() {
            let style = if i == *selected { THEME.primary(THEME.small) } else { THEME.secondary(THEME.small) };
            self.label_in(segment(i).inset_xy(6.0, 0.0), label, Align::Center, &style);
            self.mark(Id(super::hash(id.0, i)), segment(i), THEME.radius_small);
        }
        *selected != before
    }

    /// A bar filled from the left to `fraction` (0 to 1) in `color`. As tall as `rect`.
    pub fn progress_bar(&mut self, rect: Rect, fraction: f32, color: Color) {
        let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
        self.canvas.fill_rrect(rect, rect.h / 2.0, THEME.track);
        if fraction > 0.0 {
            // never narrower than it is tall, so the filled end stays round
            self.canvas.fill_rrect(Rect { w: (rect.w * fraction).max(rect.h.min(rect.w)), ..rect }, rect.h / 2.0, color);
        }
    }

    /// A ring filled clockwise from the top to `fraction` (0 to 1) in `color`, as large as fits `rect`.
    pub fn ring(&mut self, rect: Rect, fraction: f32, color: Color) {
        let side = rect.w.min(rect.h);
        let width = (side / 9.0).clamp(2.0, 4.0);
        let (center, radius) = (rect.center(), (side - width) / 2.0);
        self.canvas.ring(center, radius, width, 0.0, 1.0, THEME.track);
        if fraction.is_finite() {
            self.canvas.ring(center, radius, width, 0.0, fraction.clamp(0.0, 1.0), color);
        }
    }

    /// A box that scrolls with the wheel. Inside `f`, [`rect`](Ui::rect) is the content's
    /// box: as wide as `rect`, `content_height` tall, already moved by the scroll position.
    /// Lay the content out from its top as if nothing scrolled. A control in it that the
    /// keyboard's mark comes to, or that a key works, is brought into sight.
    pub fn scroll(&mut self, id: impl Hash, rect: Rect, content_height: f32, f: impl FnOnce(&mut Ui)) {
        let id = self.id(id);
        let max = (content_height - rect.h).max(0.0);
        let turned = self.take_wheel(rect);
        let target = self.memory(id, 0.0);
        *target = (*target - (turned * WHEEL_STEP) as f64).clamp(0.0, max as f64);
        let target = *target as f32;
        let at = self.spring(id, target, Spring::new(target).tuned(0.22, 1.0)).clamp(0.0, max);
        // whole pixels, so that text does not shimmer while it moves
        let scale = self.canvas.scale().max(0.01);
        let at = (at * scale).round() / scale;

        self.canvas.push_clip(rect);
        let clip = self.clip.map_or(Some(rect), |outer| outer.intersect(rect)).unwrap_or_default();
        let content = Rect { y: rect.y - at, h: content_height.max(rect.h), ..rect };
        let outside = self.st.reveal.take();
        let mut child = Ui { rect: content, seed: id.0, clip: Some(clip), ..self.reborrow() };
        f(&mut child);
        self.canvas.pop_clip();
        match self.st.reveal {
            // A key has brought the mark to a control in here, or works the marked one: it
            // comes into sight, clear of the soft edges. (Top first: of one taller than the
            // box, its beginning shows.)
            Some(marked) => {
                let top = marked.y - content.y;
                let to = target.max(top + marked.h + SCROLL_FADE - rect.h).min(top - SCROLL_FADE).clamp(0.0, max);
                if to != target {
                    *self.memory(id, 0.0) = to as f64;
                    self.request_frame();
                }
            }
            None => self.st.reveal = outside,
        }

        if max > 0.0 {
            // Where there is more above or below, the content fades out toward the edge of
            // the box (the glass is black, so black over it is a fade), and a thumb shows where.
            let (black, clear) = (Color::BLACK, Color::BLACK.with_alpha(0.0));
            let c = &mut *self.canvas;
            if at > 0.5 {
                c.fill_rect(Rect { h: SCROLL_FADE, ..rect }, Brush::Vertical(black, clear));
            }
            if at < max - 0.5 {
                c.fill_rect(Rect { y: rect.bottom() - SCROLL_FADE, h: SCROLL_FADE, ..rect }, Brush::Vertical(clear, black));
            }
            let thumb = (rect.h * rect.h / content_height).max(24.0).min(rect.h);
            let y = rect.y + (rect.h - thumb) * at / max;
            c.fill_rrect(Rect { x: rect.right() - 3.0, y: y + 2.0, w: 3.0, h: thumb - 4.0 }, 1.5, THEME.track);
        }
    }
}

/// The rows of a list `row_height` tall inside a scroll area's content box, top to bottom.
/// A helper for the common "scrolling list" layout: `for (i, row) in rows(ui.rect(), 40.0, n)`.
pub fn rows(content: Rect, row_height: f32, count: usize) -> impl Iterator<Item = (usize, Rect)> {
    (0..count).map(move |i| (i, rect(content.x, content.y + row_height * i as f32, content.w, row_height)))
}

#[cfg(test)]
mod tests {
    use super::super::testing::Bench;
    use super::*;
    use crate::gfx::Surface;

    const ROW: Rect = rect(10.0, 10.0, 200.0, 30.0);

    fn ink(surface: &Surface, area: Rect) -> usize {
        let (xs, ys) = (area.x as u32..area.right() as u32, area.y as u32..area.bottom() as u32);
        ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| surface.pixel(x, y)[3] > 40).count()
    }

    #[test]
    fn buttons_and_tiles_click_and_change_their_fill() {
        let mut bench = Bench::new();
        let draw = |ui: &mut Ui| ui.button("go", ROW, "Go");
        assert!(!bench.frame(draw));
        let at = |bench: &Bench| bench.surface.pixel(15, 25)[3]; // tile fill beside the label
        let rest = at(&bench);
        assert!((16..=20).contains(&rest), "white at 7% is alpha 18, got {rest}");
        bench.move_to(100.0, 20.0);
        (0..30).for_each(|_| _ = bench.frame(draw));
        let hover = at(&bench);
        assert!((26..=30).contains(&hover), "hover is 11%: {hover}");
        bench.press(100.0, 20.0);
        (0..30).for_each(|_| _ = bench.frame(draw));
        let pressed = at(&bench);
        assert!((11..=15).contains(&pressed), "pressed is 5%: {pressed}");
        bench.release();
        assert!(bench.frame(draw), "released on the button: clicked");
        assert!(ink(&bench.surface, rect(95.0, 15.0, 30.0, 20.0)) > 10, "the label is drawn on it");

        let clicked = |bench: &mut Bench| bench.frame(|ui| ui.icon_button("x", rect(10.0, 60.0, 32.0, 32.0), Icon::X));
        assert!(!clicked(&mut bench));
        bench.press(26.0, 76.0);
        bench.release();
        assert!(clicked(&mut bench));
    }

    #[test]
    fn toggle_flips_on_a_click_anywhere_in_its_row() {
        let mut bench = Bench::new();
        let mut on = false;
        assert!(!bench.frame(|ui| ui.toggle("t", ROW, &mut on)));
        let knob = |bench: &Bench, x: u32| bench.surface.pixel(x, 25);
        assert!(knob(&bench, 184)[3] > 200 && knob(&bench, 200)[3] < 120, "off: the knob is at the left of the switch");
        bench.press(20.0, 20.0); // the far left of the row
        bench.release();
        assert!(bench.frame(|ui| ui.toggle("t", ROW, &mut on)) && on);
        (0..60).for_each(|_| _ = bench.frame(|ui| ui.toggle("t", ROW, &mut on)));
        assert_eq!(knob(&bench, 200), [0, 0, 0, 255], "on: the knob is black, at the right");
        assert!(knob(&bench, 184)[0] > 200, "on an ink track");
        assert!(on && !bench.st.wants_frame, "and it has come to rest");
    }

    #[test]
    fn slider_follows_a_drag_and_the_wheel() {
        let mut bench = Bench::new();
        let mut v = 0.5;
        assert!(!bench.frame(|ui| ui.slider("s", ROW, &mut v)));
        assert_eq!(v, 0.5);
        // the track runs from x = 18 to 202
        bench.press(64.0, 25.0);
        assert!(bench.frame(|ui| ui.slider("s", ROW, &mut v)));
        assert!((v - 0.25).abs() < 0.01, "{v}");
        bench.move_to(400.0, -50.0); // a drag may leave the slider, and the island
        assert!(bench.frame(|ui| ui.slider("s", ROW, &mut v)));
        assert_eq!(v, 1.0);
        bench.move_to(110.0, 300.0);
        bench.release();
        bench.frame(|ui| ui.slider("s", ROW, &mut v));
        assert!((v - 0.5).abs() < 0.01, "the release position still counts: {v}");
        // released: moving the pointer no longer changes it, the wheel over it does
        bench.move_to(30.0, 25.0);
        assert!(!bench.frame(|ui| ui.slider("s", ROW, &mut v)));
        bench.st.input.wheel.y = 2.0;
        assert!(bench.frame(|ui| ui.slider("s", ROW, &mut v)));
        assert!((v - 0.6).abs() < 0.01, "{v}");
        bench.move_to(30.0, 120.0);
        bench.st.input.wheel.y = 2.0;
        assert!(!bench.frame(|ui| ui.slider("s", ROW, &mut v)), "not while the pointer is elsewhere");
        // the filled part is drawn in ink up to the value
        assert!(bench.surface.pixel(60, 25)[0] > 200 && bench.surface.pixel(190, 25)[0] < 80);
    }

    #[test]
    fn segmented_picks_the_clicked_choice() {
        let mut bench = Bench::new();
        let mut choice = 0;
        let draw = |ui: &mut Ui, choice: &mut usize| ui.segmented("seg", ROW, &["One", "Two", "Three", "Four"], choice);
        assert!(!bench.frame(|ui| draw(ui, &mut choice)));
        bench.press(130.0, 20.0); // the third quarter of the row
        bench.release();
        assert!(bench.frame(|ui| draw(ui, &mut choice)));
        assert_eq!(choice, 2);
        assert!(!bench.frame(|ui| draw(ui, &mut choice)));
        assert!(bench.st.wants_frame, "the thumb slides to the new choice");
        (0..60).for_each(|_| _ = bench.frame(|ui| draw(ui, &mut choice)));
        assert!(!bench.st.wants_frame, "and comes to rest");
        // The thumb belongs to its segment. When the control is somewhere else or another
        // size in the next frame, the thumb is there with it in that frame, and nothing slides.
        let elsewhere = rect(60.0, 100.0, 230.0, 30.0); // quarters of 57.5: the third begins at x = 175
        bench.frame(|ui| ui.segmented("seg", elsewhere, &["One", "Two", "Three", "Four"], &mut choice));
        assert!(!bench.st.wants_frame, "a control that moved is not a choice that changed");
        // (a strip above the labels and between the thumb's round corners: the thumb's fill
        // counts as ink, the plain fill under it does not)
        assert_eq!(ink(&bench.surface, rect(186.0, 103.0, 36.0, 4.0)), 36 * 4, "the thumb covers the third quarter");
        assert_eq!(ink(&bench.surface, rect(60.0, 103.0, 115.0, 4.0)) + ink(&bench.surface, rect(234.0, 103.0, 56.0, 4.0)), 0, "and nothing else");
        // an out-of-range selection and an empty list are harmless
        choice = 9;
        bench.frame(|ui| draw(ui, &mut choice));
        bench.frame(|ui| ui.segmented("none", ROW, &[], &mut choice));
    }

    /// Reported from Settings: choosing where the island sits moves the panel the choice
    /// was made in, and for a dozen frames the thumb was drawn where the panel had been.
    #[test]
    fn segmented_keeps_its_thumb_on_its_segment_when_a_setting_moves_the_panel() {
        use serde_json::json;
        let mut sim = crate::sim::Sim::new().with_modules(&[crate::modules::clock::new, crate::modules::demo::new]);
        sim.enable("demo");
        assert!(sim.ipc("demo", "start", json!({ "key": "a", "title": "Every widget", "expandable": true })).ok);
        sim.run(0.5);
        sim.click_pill();
        sim.leave();
        sim.run(1.0);
        assert_eq!(sim.state()["view"], "demo", "the demo's view: every widget, a segmented among them, all at rest");
        let before = sim.frame().unwrap().clone();

        assert!(sim.ipc("shell", "config.set", json!({ "path": "placement.offset_x", "value": 60 })).ok);
        let after = sim.frame().unwrap();
        assert_eq!(after.origin, (before.origin.0 + 60, before.origin.1), "the panel has moved, all at once");
        // The very next picture of the panel is the one from before, pixel for pixel. (Its
        // inside is compared, 50 px in: the last hair's breadth of a morph is never drawn,
        // so the glass's own edge can be a shade off between two pictures.)
        let (w, h) = (before.width as usize, before.height as usize);
        let inside = |i: &usize| (50..w - 50).contains(&(i % w)) && (50..h - 50).contains(&(i / w));
        let changed: Vec<usize> = (0..w * h).filter(inside).filter(|i| before.rgba[i * 4..][..4] != after.rgba[i * 4..][..4]).collect();
        let rows = changed.iter().map(|i| i / w);
        assert!(changed.is_empty(), "{} pixels changed, in rows {:?} to {:?} of the picture", changed.len(), rows.clone().min(), rows.max());
    }

    #[test]
    fn bar_and_ring_fill_to_their_fraction() {
        let mut bench = Bench::new();
        let bar = rect(10.0, 10.0, 200.0, 6.0);
        let red = Color::rgb(1.0, 0.0, 0.0);
        bench.frame(|ui| ui.progress_bar(bar, 0.5, red));
        assert_eq!(bench.surface.pixel(60, 13), [255, 0, 0, 255]);
        assert!(bench.surface.pixel(160, 13)[0] < 60 && bench.surface.pixel(160, 13)[3] > 0, "the rest is track");
        bench.frame(|ui| ui.ring(rect(10.0, 40.0, 34.0, 34.0), 0.25, red));
        let (top_right, bottom_left) = (bench.surface.pixel(37, 46), bench.surface.pixel(17, 67));
        assert!(top_right[0] > 150 && top_right[1] < 60, "the first quarter is in color: {top_right:?}");
        assert!(bottom_left[3] > 0 && bottom_left[0] < 80, "the rest is track: {bottom_left:?}");
    }

    /// A module's numbers can be anything: 0.0 / 0.0 where a track has no length is enough.
    #[test]
    fn odd_numbers_are_absorbed_by_bar_ring_slider_spring_and_wake() {
        let mut bench = Bench::new();
        let red = Color::rgb(1.0, 0.0, 0.0);
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 7.0] {
            bench.frame(|ui| {
                ui.progress_bar(rect(10.0, 10.0, 200.0, 6.0), odd, red);
                ui.ring(rect(10.0, 40.0, 34.0, 34.0), odd, red);
            });
            // A slider is handed the same number frame after frame. It is never the user who
            // changed it, and what comes back is a place on the track: the end for 7, else the start.
            let wanted = if odd == 7.0 { 1.0 } else { 0.0 };
            for _ in 0..3 {
                let mut value = odd;
                assert!(!bench.frame(|ui| ui.slider("s", ROW, &mut value)), "{odd}: nobody touched it");
                assert_eq!(value, wanted, "{odd}");
            }
            let knob = if wanted == 1.0 { 202 } else { 18 }; // the track runs from x = 18 to 202
            assert!(bench.surface.pixel(knob, 25)[0] > 200, "{odd}: the knob is drawn at that end");
            // and the user can still move it from there
            let mut value = odd;
            bench.press(110.0, 25.0);
            assert!(bench.frame(|ui| ui.slider("s", ROW, &mut value)), "{odd}");
            assert!((value - 0.5).abs() < 0.01, "{odd}: {value}");
            bench.release();
            bench.frame(|_| {});
        }

        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            // a spring whose first target is no number starts at 0, at rest
            assert_eq!(bench.frame(|ui| ui.animate("new", odd)), 0.0, "{odd}");
            assert!(!bench.st.wants_frame, "{odd}");
            bench.frame(|_| {});
            // one that is moving does not take such a target: it goes on to where it was going, and rests there
            bench.frame(|ui| ui.animate("v", 10.0));
            bench.frame(|ui| ui.animate("v", 50.0));
            let mut frames = 0;
            while bench.frame(|ui| ui.animate("v", odd)) != 50.0 {
                frames += 1;
                assert!(frames < 300, "{odd}: never settled");
            }
            assert!(!bench.st.wants_frame, "{odd}: at rest it asks for no more frames");
            // nor under reduce motion, where a target is jumped to
            bench.st.reduce_motion = true;
            assert_eq!(bench.frame(|ui| ui.animate("v", odd)), 50.0, "{odd}");
            bench.st.reduce_motion = false;
            // and the next real target is followed as ever
            let moving = bench.frame(|ui| ui.animate("v", 20.0));
            assert!(moving < 50.0 && moving > 20.0 && bench.st.wants_frame, "{odd}: {moving}");
            bench.frame(|_| {});
        }

        // a redraw asked for in NaN or infinitely many seconds is not asked for
        for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            bench.frame(|ui| ui.wake_in(odd));
            assert_eq!(bench.st.wake, None, "{odd}");
        }
        bench.frame(|ui| {
            ui.wake_in(f64::NAN);
            ui.wake_in(2.0);
            ui.wake_in(f64::INFINITY);
        });
        assert_eq!(bench.st.wake, Some(bench.now + 2.0), "and takes nothing from a request that is one");
    }

    #[test]
    fn widgets_at_their_empty_values_draw_without_a_complaint_from_the_rasterizer() {
        let mut bench = Bench::new();
        let before = crate::sim::complaints::count(); // (after the bench: fonts may be missing here)
        let (mut zero, mut off, mut choice) = (0.0, false, 0);
        let none = rect(40.0, 40.0, 0.0, 0.0);
        let image = Image::new(2, 2, vec![255; 16]).unwrap();
        // (eight frames: in the last six the keyboard's mark is drawn too, on each control in turn)
        for _ in 0..8 {
            bench.frame(|ui| {
                ui.slider("s", ROW, &mut zero); // nothing of it is filled at 0
                ui.progress_bar(ROW, 0.0, THEME.sky);
                ui.ring(ROW, 0.0, THEME.sky);
                ui.toggle("t", ROW, &mut off);
                ui.segmented("g", ROW, &[], &mut choice);
                ui.marquee("m", ROW, "", &THEME.primary(THEME.body));
                ui.scroll("c", ROW, 0.0, |_| {});
                // and with no room at all
                ui.tile("tile", none);
                ui.button("b", none, "Go");
                ui.icon_button("i", none, Icon::X);
                ui.slider("s0", none, &mut zero);
                ui.progress_bar(none, 0.5, THEME.sky);
                ui.ring(none, 0.5, THEME.sky);
                ui.image(none, &image, 4.0);
                ui.icon(none, Icon::X, THEME.ink);
                ui.label(none, "Text", &THEME.primary(THEME.body));
            });
            bench.key(Key::Tab, false);
        }
        assert!(bench.st.focus.is_some(), "the mark was on them, on those without room too");
        assert_eq!(crate::sim::complaints::count(), before, "a warning a frame fills the log of an island that animates");
    }

    /// Whether the pixel is drawn in ink, as the keyboard's mark is. (No fill of a tile is, nor the knob of a switch.)
    fn in_ink(bench: &Bench, x: u32, y: u32) -> bool {
        let [red, .., alpha] = bench.surface.pixel(x, y);
        red > 200 && alpha > 200
    }

    #[test]
    fn enter_and_space_work_the_widgets_as_a_click_does() {
        let mut bench = Bench::new();
        let (mut on, mut choice) = (false, 0);
        let draw = |bench: &mut Bench, on: &mut bool, choice: &mut usize| {
            bench.frame(|ui| {
                let button = ui.button("go", rect(10.0, 10.0, 80.0, 30.0), "Go");
                let tile = ui.tile("tile", rect(100.0, 10.0, 80.0, 30.0)).clicked;
                let icon = ui.icon_button("x", rect(190.0, 10.0, 30.0, 30.0), Icon::X);
                ui.toggle("t", rect(10.0, 50.0, 200.0, 30.0), on);
                ui.segmented("seg", rect(10.0, 90.0, 240.0, 30.0), &["One", "Two", "Three"], choice);
                (button, tile, icon)
            })
        };
        draw(&mut bench, &mut on, &mut choice);
        // each press of Tab goes on to the next widget, and the key after it works that one
        for (key, clicked) in [(Key::Enter, (true, false, false)), (Key::Space, (false, true, false)), (Key::Enter, (false, false, true))] {
            bench.key(Key::Tab, false);
            bench.key(key, false);
            assert_eq!(draw(&mut bench, &mut on, &mut choice), clicked, "{key:?}");
        }
        bench.key(Key::Tab, false);
        bench.key(Key::Space, false);
        draw(&mut bench, &mut on, &mut choice);
        assert!(on, "the switch is flipped");
        bench.key(Key::Enter, false);
        draw(&mut bench, &mut on, &mut choice);
        assert!(!on, "and flipped back");
        // every choice of a row of choices is a stop on Tab's way
        (0..3).for_each(|_| bench.key(Key::Tab, false));
        draw(&mut bench, &mut on, &mut choice);
        assert_eq!(choice, 0, "the mark alone picks nothing");
        bench.key(Key::Enter, false);
        draw(&mut bench, &mut on, &mut choice);
        assert_eq!(choice, 2);
        bench.key(Key::Tab, true);
        bench.key(Key::Space, false);
        draw(&mut bench, &mut on, &mut choice);
        assert_eq!(choice, 1);
        // after the last choice comes the first widget again
        (0..2).for_each(|_| bench.key(Key::Tab, false));
        bench.key(Key::Enter, false);
        assert_eq!(draw(&mut bench, &mut on, &mut choice), (true, false, false));
    }

    #[test]
    fn a_marked_slider_moves_with_the_arrows_and_jumps_with_home_and_end() {
        let mut bench = Bench::new();
        let mut v = 0.5;
        let draw = |bench: &mut Bench, v: &mut f32| {
            bench.frame(|ui| {
                ui.button("other", rect(10.0, 60.0, 80.0, 30.0), "Other");
                ui.slider("s", ROW, v)
            })
        };
        draw(&mut bench, &mut v);
        bench.key(Key::Right, false);
        assert!(!draw(&mut bench, &mut v) && v == 0.5, "not while the mark is nowhere");
        bench.key(Key::Tab, false);
        bench.key(Key::Right, false);
        assert!(!draw(&mut bench, &mut v) && v == 0.5, "nor while it is on something else");

        bench.key(Key::Tab, false);
        bench.key(Key::Right, false);
        assert!(draw(&mut bench, &mut v), "the slider says that the user moved it");
        assert!((v - 0.55).abs() < 1e-6, "by as much as a notch of the wheel: {v}");
        assert!(bench.st.wants_frame, "what the new value does shows in the next frame");
        (0..3).for_each(|_| bench.key(Key::Left, false));
        assert!(draw(&mut bench, &mut v));
        assert!((v - 0.4).abs() < 1e-6, "every press between two frames counts: {v}");
        bench.key(Key::End, false);
        assert!(draw(&mut bench, &mut v) && v == 1.0);
        bench.key(Key::Right, false);
        assert!(!draw(&mut bench, &mut v) && v == 1.0, "at the end there is nowhere to go");
        bench.key(Key::Home, false);
        assert!(draw(&mut bench, &mut v) && v == 0.0);
        // Enter and Space are no keys of a slider
        bench.key(Key::Enter, false);
        bench.key(Key::Space, false);
        assert!(!draw(&mut bench, &mut v) && v == 0.0);
        assert!(!draw(&mut bench, &mut v) && !bench.st.wants_frame, "and at rest it asks for nothing");
        // an arrow, and Tab on to the button before the next frame: the arrow was the slider's
        bench.key(Key::Right, false);
        bench.key(Key::Tab, false);
        assert!(draw(&mut bench, &mut v) && (v - 0.05).abs() < 1e-6, "{v}");
    }

    #[test]
    fn tab_brings_a_control_into_sight_where_its_box_scrolls() {
        let mut bench = Bench::new();
        let area = rect(10.0, 10.0, 200.0, 100.0);
        // ten rows of 40 in a box of 100, beside a button that does not scroll
        let draw = |bench: &mut Bench| {
            bench.frame(|ui| {
                ui.button("beside", rect(220.0, 10.0, 60.0, 30.0), "Up");
                let mut tops = Vec::new();
                ui.scroll("list", area, 400.0, |ui| {
                    for (i, row) in rows(ui.rect(), 40.0, 10) {
                        tops.push(row.y);
                        ui.button(("row", i), row.inset(2.0), "Row");
                    }
                });
                tops
            })
        };
        // where the list has come to rest after a key
        let after = |bench: &mut Bench, key: Key, shift: bool| {
            bench.key(key, shift);
            let mut tops = Vec::new();
            (0..60).for_each(|_| tops = draw(bench));
            assert!(!bench.st.wants_frame, "it comes to rest");
            tops[0]
        };
        draw(&mut bench);
        assert_eq!(after(&mut bench, Key::Tab, false), 10.0, "the button beside the list");
        assert_eq!(after(&mut bench, Key::Tab, false), 10.0, "the first row is in sight");
        assert_eq!(after(&mut bench, Key::Tab, false), 10.0, "and so is the second, clear of the soft edge");
        // The third row is cut by the box. It comes up until it shows whole, with the soft
        // edge (16) clear below it: its button ends 118 down the list, in a box of 100.
        assert_eq!(after(&mut bench, Key::Tab, false), 10.0 - 34.0);
        assert!(in_ink(&bench, 110, 10 + 82 - 34), "there the mark is drawn: the top of its ring");
        assert_eq!(after(&mut bench, Key::Tab, false), 10.0 - 74.0, "one row on");
        // The wheel still moves the list, and the mark does not pull it back.
        bench.move_to(50.0, 50.0);
        bench.st.input.wheel.y = -100.0;
        (0..90).for_each(|_| _ = draw(&mut bench));
        assert_eq!(draw(&mut bench)[0], 10.0 - 300.0, "the end of the list, with the marked row far above the box");
        // A key that works the marked row does: it comes down until the soft edge at the top is clear of it.
        assert_eq!(after(&mut bench, Key::Enter, false), 10.0 - 106.0, "the fourth row: its button begins 122 down the list");
        assert_eq!(after(&mut bench, Key::Tab, true), 10.0 - 66.0, "and the third after it, 40 higher");
        assert_eq!(after(&mut bench, Key::Tab, true), 10.0 - 26.0, "the second");
        assert_eq!(after(&mut bench, Key::Tab, true), 10.0, "the first: the list is at its top, where nothing is soft");
        assert_eq!(after(&mut bench, Key::Tab, true), 10.0, "the button beside the list: nothing scrolls for that");
        assert_eq!(after(&mut bench, Key::Tab, true), 10.0 - 300.0, "and round to the last row, at the far end");
    }

    #[test]
    fn the_mark_is_a_ring_in_the_shape_of_what_it_is_on() {
        let mut bench = Bench::new();
        let (mut on, mut v) = (true, 0.5);
        let draw = |bench: &mut Bench, on: &mut bool, v: &mut f32| {
            bench.frame(|ui| {
                ui.tile("tile", rect(10.0, 10.0, 100.0, 60.0));
                ui.icon_button("x", rect(120.0, 10.0, 32.0, 32.0), Icon::X);
                ui.toggle("t", rect(10.0, 80.0, 200.0, 30.0), on);
                ui.slider("s", rect(10.0, 120.0, 200.0, 30.0), v);
            })
        };
        let next = |bench: &mut Bench, on: &mut bool, v: &mut f32| {
            bench.key(Key::Tab, false);
            draw(bench, on, v);
        };
        draw(&mut bench, &mut on, &mut v);
        assert!(!in_ink(&bench, 60, 11) && !in_ink(&bench, 136, 11) && !in_ink(&bench, 110, 126), "no mark before Tab");
        // A tile: along the inside of its edge, two pixels wide, round where the tile is.
        next(&mut bench, &mut on, &mut v);
        assert!(in_ink(&bench, 60, 10) && in_ink(&bench, 60, 11) && !in_ink(&bench, 60, 12), "its top edge");
        assert!(in_ink(&bench, 10, 40) && in_ink(&bench, 109, 40) && in_ink(&bench, 60, 69), "left, right and bottom");
        assert!(!in_ink(&bench, 11, 11) && in_ink(&bench, 15, 15), "the corner is the tile's, of radius 16");
        assert!(!in_ink(&bench, 60, 9) && !in_ink(&bench, 9, 40) && !in_ink(&bench, 110, 40) && !in_ink(&bench, 60, 70), "nothing of it is outside the tile");
        // A round button: a circle.
        next(&mut bench, &mut on, &mut v);
        assert!(!in_ink(&bench, 60, 11), "the mark has left the tile");
        assert!(in_ink(&bench, 136, 11) && in_ink(&bench, 121, 26) && !in_ink(&bench, 122, 12), "round, not square");
        // A switch: around the track and clear of it, so that it shows on a track that is ink.
        next(&mut bench, &mut on, &mut v);
        // (the track is 174..210 across and 85..105 down)
        assert!(in_ink(&bench, 192, 81) && in_ink(&bench, 192, 82), "the ring, four pixels above the track");
        assert!(!in_ink(&bench, 192, 83) && !in_ink(&bench, 192, 84), "two of them are the gap");
        assert!(in_ink(&bench, 192, 86), "then the track, which is on");
        // A slider: a pill 20 high, as long as the slider's box (10..210) and inside it.
        next(&mut bench, &mut on, &mut v);
        assert!(!in_ink(&bench, 192, 81));
        assert!(in_ink(&bench, 110, 125) && in_ink(&bench, 110, 126) && !in_ink(&bench, 110, 128), "above the knob, clear of it");
        assert!(in_ink(&bench, 110, 144) && in_ink(&bench, 10, 135) && in_ink(&bench, 209, 135), "below it and at both ends");
        assert!(!in_ink(&bench, 110, 123) && !in_ink(&bench, 9, 135) && !in_ink(&bench, 210, 135), "nothing of it is outside the box");
        assert!(!in_ink(&bench, 11, 126), "and its ends are round");
        // With the knob at an end of its track (6 around x = 18) the pill gives way: it is as clear of the knob there.
        bench.key(Key::Home, false);
        draw(&mut bench, &mut on, &mut v);
        assert!(in_ink(&bench, 8, 135) && in_ink(&bench, 9, 135) && !in_ink(&bench, 7, 135), "the ring, two pixels out of the box");
        assert!(!in_ink(&bench, 10, 135) && !in_ink(&bench, 11, 135) && in_ink(&bench, 12, 135), "two pixels of nothing, the knob");
    }

    #[test]
    fn marquee_rests_moves_and_comes_back_and_short_text_stays_put() {
        let mut bench = Bench::new();
        let style = THEME.primary(THEME.body);
        let narrow = rect(10.0, 10.0, 80.0, 30.0);
        let long = "A title that is much too long for the box it has been given";
        // bright pixels in the first few columns of the box: text that has not been faded out
        let first_column = |bench: &Bench| (10..16).flat_map(|x| (10..40).map(move |y| (x, y))).filter(|&(x, y)| bench.surface.pixel(x, y)[0] > 100).count();

        bench.frame(|ui| ui.marquee("m", narrow, long, &style));
        assert!(!bench.st.wants_frame, "it rests first");
        let wake = bench.st.wake.expect("and asks to be drawn again when the rest is over");
        assert!((wake - bench.now - MARQUEE_PAUSE).abs() < 0.05, "{wake}");
        assert!(bench.out.wake.is_none(), "which is not the module's tick");
        let at_rest = first_column(&bench);
        assert!(at_rest > 0, "the text starts at the left edge");
        assert_eq!(ink(&bench.surface, rect(90.0, 0.0, 200.0, 60.0)), 0, "and is cut at the box");

        bench.now += MARQUEE_PAUSE + 1.0;
        bench.frame(|ui| ui.marquee("m", narrow, long, &style));
        assert!(!bench.st.wants_frame, "then it moves, but not with every frame of the display: a title can scroll for hours");
        let wake = bench.st.wake.expect("a wake of its own for its next step");
        assert!((wake - bench.now - MARQUEE_STEP).abs() < 1e-9, "sixty times a second: {}", wake - bench.now);
        assert!(first_column(&bench) < at_rest, "the cut left end fades out");

        // far later it is at some point of its cycle, and never draws outside the box
        for step in 0..40 {
            bench.now += 0.7 * step as f64;
            bench.frame(|ui| ui.marquee("m", narrow, long, &style));
            assert_eq!(ink(&bench.surface, rect(90.0, 0.0, 200.0, 60.0)) + ink(&bench.surface, rect(0.0, 0.0, 10.0, 60.0)), 0);
        }

        // text that fits does not move or ask for anything
        bench.frame(|ui| ui.marquee("s", narrow, "Short", &style));
        assert!(!bench.st.wants_frame && bench.st.wake.is_none());
        // Nor does any text under reduce motion: there the long one is a label, cut with an
        // ellipsis where the box ends, the same picture whenever it is drawn.
        bench.st.reduce_motion = true;
        bench.frame(|ui| ui.marquee("m", narrow, long, &style));
        assert!(!bench.st.wants_frame && bench.st.wake.is_none());
        let cut = bench.surface.data().to_vec();
        assert!(first_column(&bench) > 0 && ink(&bench.surface, rect(90.0, 0.0, 200.0, 60.0)) == 0, "from its beginning, inside the box");
        bench.now += 7.0;
        bench.frame(|ui| ui.label(narrow, long, &style));
        assert!(bench.surface.data() == cut, "what a label draws, and no other picture seven seconds on");
    }

    #[test]
    fn scroll_moves_its_content_with_the_wheel_and_keeps_clicks_inside() {
        let mut bench = Bench::new();
        let area = rect(10.0, 10.0, 200.0, 100.0);
        // ten rows of 40: the content is 400 tall in a box of 100
        let mut clicked = None;
        let draw = |bench: &mut Bench, clicked: &mut Option<usize>| {
            bench.frame(|ui| {
                let mut tops = Vec::new();
                ui.scroll("list", area, 400.0, |ui| {
                    assert_eq!(ui.rect().h, 400.0);
                    for (i, row) in rows(ui.rect(), 40.0, 10) {
                        tops.push(row.y);
                        if ui.button(("row", i), row.inset(2.0), "Row") {
                            *clicked = Some(i);
                        }
                    }
                });
                tops
            })
        };
        assert_eq!(draw(&mut bench, &mut clicked)[0], 10.0);
        bench.move_to(50.0, 50.0);
        bench.st.input.wheel.y = -1.0; // toward the user: the content moves up
        draw(&mut bench, &mut clicked);
        let mut tops = Vec::new();
        (0..60).for_each(|_| tops = draw(&mut bench, &mut clicked));
        assert_eq!(tops[0], 10.0 - WHEEL_STEP, "one notch, once it has come to rest");
        assert!(!bench.st.wants_frame);
        bench.st.input.wheel.y = -100.0;
        (0..90).for_each(|_| tops = draw(&mut bench, &mut clicked));
        assert_eq!(tops[0], 10.0 - 300.0, "it stops at the end of the content");
        assert_eq!(ink(&bench.surface, rect(0.0, 110.0, 300.0, 90.0)), 0, "nothing is drawn below the box");

        // a row scrolled out of the box cannot be clicked through the box's edge
        bench.press(50.0, 120.0);
        bench.release();
        draw(&mut bench, &mut clicked);
        assert_eq!(clicked, None);
        bench.press(50.0, 100.0); // content y 390: the last row
        bench.release();
        draw(&mut bench, &mut clicked);
        assert_eq!(clicked, Some(9));
        // content shorter than the box does not scroll
        bench.st.input.wheel.y = -3.0;
        let short = bench.frame(|ui| {
            let mut y = 0.0;
            ui.scroll("short", area, 50.0, |ui| y = ui.rect().y);
            y
        });
        assert_eq!(short, 10.0);
    }
}

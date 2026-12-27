//! The drawing surface API: shapes, images, icons, text, clips and layers, in logical pixels.

use super::surface::{premultiply, Clip};
use super::text::Layout;
use super::{Gfx, Icon, Surface, TextStyle};
use crate::color::Color;
use crate::geom::{rect, vec2, Rect, Size, Vec2};
use crate::image::Image;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;
use tiny_skia as ts;

/// What a shape is filled with. A plain [`Color`] converts into this, so every fill
/// takes either: `c.fill_rect(r, look::TILE)` or `c.fill_rect(r, Brush::Vertical(top, bottom))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Brush {
    Solid(Color),
    /// Linear gradient from the top of the shape's bounds to the bottom.
    Vertical(Color, Color),
    /// Linear gradient from the left of the shape's bounds to the right.
    Horizontal(Color, Color),
}

impl From<Color> for Brush {
    fn from(c: Color) -> Brush {
        Brush::Solid(c)
    }
}

/// Horizontal placement of text inside a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Draws into a [`Surface`] in logical pixels. See the module docs for an example.
///
/// Shapes are drawn exactly where they are asked for, so put edges on whole pixels when
/// they should be sharp. Text baselines and icons are always snapped to whole pixels.
/// No argument makes a call panic: what cannot be drawn (not-a-number coordinates, a
/// shape a million pixels away) is skipped.
pub struct Canvas<'a> {
    gfx: &'a mut Gfx,
    surface: &'a mut Surface,
    /// Physical pixels per logical pixel; 0 if the caller passed nonsense (then nothing draws).
    scale: f32,
    origin: Vec2,
    /// Clip rectangles in physical pixels, each already cut to the one below. Never empty.
    clips: Vec<Clip>,
    /// tiny-skia clips through a mask: this is the one for the clip it is tagged with.
    mask: Option<(Clip, ts::Mask)>,
}

impl<'a> Canvas<'a> {
    /// A canvas over `surface` where one logical pixel is `scale` physical pixels and
    /// logical (0, 0) is the surface's top-left corner.
    pub fn new(gfx: &'a mut Gfx, surface: &'a mut Surface, scale: f32) -> Canvas<'a> {
        let whole = Clip { x0: 0, y0: 0, x1: surface.width() as i32, y1: surface.height() as i32 };
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 0.0 };
        Canvas { gfx, surface, scale, origin: Vec2::default(), clips: vec![whole], mask: None }
    }

    /// Makes `origin` the logical point that lands on the surface's top-left corner.
    pub fn with_origin(mut self, origin: Vec2) -> Canvas<'a> {
        self.origin = origin;
        self
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The shared resources, e.g. to measure text while drawing.
    pub fn gfx(&mut self) -> &mut Gfx {
        self.gfx
    }

    pub fn fill_rect(&mut self, r: Rect, brush: impl Into<Brush>) {
        let p = self.px(r);
        // Only the part on the surface is handed on, so a rectangle may be as large as it
        // likes ("fill everything"). A gradient still runs across the whole of it.
        let on_surface = rect(-1.0, -1.0, self.surface.width() as f32 + 2.0, self.surface.height() as f32 + 2.0);
        // (a rectangle without area is nothing to draw; the rasterizer would log a warning for it)
        let Some(seen) = p.intersect(on_surface).filter(|seen| seen.w > 0.0 && seen.h > 0.0) else {
            return;
        };
        let (Some(shape), Some(paint)) = (ts::Rect::from_xywh(seen.x, seen.y, seen.w, seen.h), paint(brush.into(), p)) else {
            return;
        };
        self.raster(seen, |pixmap, mask| pixmap.fill_rect(shape, &paint, ts::Transform::identity(), mask));
    }

    /// A rectangle with rounded corners. The radius is capped at half the shorter side,
    /// so a large radius gives a pill.
    pub fn fill_rrect(&mut self, r: Rect, radius: f32, brush: impl Into<Brush>) {
        let p = self.px(r);
        self.fill(rrect_path(p, radius * self.scale), p, brush.into());
    }

    /// Outlines a rounded rectangle. The stroke lies inside `r`, so a 1 px border on
    /// whole coordinates is crisp.
    pub fn stroke_rrect(&mut self, r: Rect, radius: f32, width: f32, color: Color) {
        if width * 2.0 >= r.w.min(r.h) {
            // nothing of the middle is left: the stroke is the whole shape
            return self.fill_rrect(r, radius, color);
        }
        let p = self.px(r);
        let path = rrect_path(p.inset(width * self.scale / 2.0), (radius - width / 2.0) * self.scale);
        self.stroke(path, p, width, ts::LineJoin::Miter, color);
    }

    pub fn fill_circle(&mut self, center: Vec2, radius: f32, brush: impl Into<Brush>) {
        let p = self.px(Rect::from_center(center, Size { w: radius * 2.0, h: radius * 2.0 }));
        self.fill(rrect_path(p, f32::MAX), p, brush.into());
    }

    /// An arc with round caps, for progress rings. `from` and `to` are fractions of a full
    /// turn, clockwise from 12 o'clock: `ring(c, r, w, 0.0, 0.25, ..)` is the top-right quarter.
    /// `radius` is to the middle of the line.
    pub fn ring(&mut self, center: Vec2, radius: f32, width: f32, from: f32, to: f32, color: Color) {
        let sweep = to - from;
        if !(radius > 0.0 && sweep > 0.0 && sweep.is_finite() && from.is_finite()) {
            return;
        }
        let outer = radius + width / 2.0;
        let p = self.px(Rect::from_center(center, Size { w: outer * 2.0, h: outer * 2.0 }));
        let (c, r) = (p.center(), radius * self.scale);
        let path = if sweep >= 1.0 { ts::PathBuilder::from_circle(c.x, c.y, r) } else { arc_path(c, r, from * TAU, sweep * TAU) };
        self.stroke(path, p, width, ts::LineJoin::Round, color);
    }

    /// A straight line with round caps.
    pub fn line(&mut self, a: Vec2, b: Vec2, width: f32, color: Color) {
        let bounds = Rect { x: a.x.min(b.x), y: a.y.min(b.y), w: (a.x - b.x).abs(), h: (a.y - b.y).abs() };
        let (a, b, p) = (self.pt(a), self.pt(b), self.px(bounds.inset(-width / 2.0)));
        let mut pb = ts::PathBuilder::new();
        pb.move_to(a.x, a.y);
        pb.line_to(b.x, b.y);
        self.stroke(pb.finish(), p, width, ts::LineJoin::Round, color);
    }

    /// Fills a path given in logical pixels (build it with [`PathBuilder`](super::PathBuilder)).
    pub fn fill_path(&mut self, path: &ts::Path, brush: impl Into<Brush>) {
        let path = path.clone().transform(self.transform());
        let bounds = path.as_ref().map(|p| p.bounds());
        let bounds = bounds.map_or(Rect::default(), |b| rect(b.x(), b.y(), b.width(), b.height()));
        self.fill(path, bounds, brush.into());
    }

    /// Strokes a path with round caps and joins.
    pub fn stroke_path(&mut self, path: &ts::Path, width: f32, color: Color) {
        let path = path.clone().transform(self.transform());
        let bounds = path.as_ref().map(|p| p.bounds());
        let bounds = bounds.map_or(Rect::default(), |b| rect(b.x(), b.y(), b.width(), b.height()));
        self.stroke(path, bounds.inset(-width * self.scale / 2.0), width, ts::LineJoin::Round, color);
    }

    /// Draws `image` scaled to cover `r` (centered, overflow cropped) with rounded corners.
    pub fn image(&mut self, image: &Image, r: Rect, radius: f32, opacity: f32) {
        let p = self.px(r);
        let Some(path) = rrect_path(p, radius * self.scale).filter(|_| opacity > 0.0) else {
            return;
        };
        // physical pixels per image pixel so that the image covers the rectangle
        let cover = (p.w / image.width as f32).max(p.h / image.height as f32);
        // Bilinear sampling only looks right when it shrinks by less than half, so start
        // from a copy that was box-filtered down by a power of two (4096 at most: the
        // sums in `shrink` fit 32 bits up to there).
        let level = (1.0 / cover).log2().floor().clamp(0.0, 12.0) as u32;
        let small;
        let (data, w, h) = if level == 0 {
            (&image.rgba[..], image.width, image.height)
        } else {
            small = self.gfx.mips.get(image, level);
            (&small.rgba[..], small.width, small.height)
        };
        let Some(pixels) = ts::PixmapRef::from_bytes(data, w, h) else {
            return;
        };
        let k = cover * (1u32 << level) as f32;
        let corner = p.center() - vec2(image.width as f32, image.height as f32) * (cover / 2.0);
        let place = ts::Transform::from_row(k, 0.0, 0.0, k, corner.x, corner.y);
        let shader = ts::Pattern::new(pixels, ts::SpreadMode::Pad, ts::FilterQuality::Bilinear, opacity, place);
        let paint = ts::Paint { shader, ..Default::default() };
        self.raster(p, |pixmap, mask| pixmap.fill_path(&path, &paint, ts::FillRule::Winding, ts::Transform::identity(), mask));
    }

    /// Draws another surface pixel for pixel (not scaled by the canvas) with its top-left
    /// corner at `at`, snapped to a whole pixel.
    pub fn surface(&mut self, source: &Surface, at: Vec2) {
        let at = self.pt(at);
        let (x, y, w, h) = (at.x.round() as i32, at.y.round() as i32, source.width(), source.height());
        self.surface.blit_premultiplied(self.clip(), x, y, w, h, source.data());
    }

    /// Draws `icon` in `color`, as large as fits in `r` and centered in it.
    pub fn icon(&mut self, icon: Icon, r: Rect, color: Color) {
        let p = self.px(r);
        let side = p.w.min(p.h).round();
        if !(1.0..=2048.0).contains(&side) {
            return;
        }
        let corner = p.center() - vec2(side, side) * 0.5;
        let mask = self.gfx.icons.mask(icon, side as u32);
        let (x, y) = (corner.x.round() as i32, corner.y.round() as i32);
        self.surface.blit_mask(self.clip(), x, y, side as u32, side as u32, &mask, premultiply(color));
    }

    /// Limits drawing to `r` (edges snap to whole pixels) until the matching [`pop_clip`](Self::pop_clip).
    /// Clips nest: the new one is intersected with the current one.
    pub fn push_clip(&mut self, r: Rect) {
        let (p, top) = (self.px(r), self.clip());
        // Every edge stays within the clip below, so a clip is always inside the surface.
        // (A NaN lands on 0, which leaves an empty clip: nothing draws until the pop.)
        let (x0, y0) = ((p.x.round() as i32).clamp(top.x0, top.x1), (p.y.round() as i32).clamp(top.y0, top.y1));
        let (x1, y1) = ((p.right().round() as i32).clamp(x0, top.x1), (p.bottom().round() as i32).clamp(y0, top.y1));
        self.clips.push(Clip { x0, y0, x1, y1 });
    }

    pub fn pop_clip(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }

    /// Draws a group as one: everything `draw` paints inside `bounds` is faded by `opacity`
    /// and scaled by `scale` about the center of `bounds`. Coordinates inside `draw` are
    /// the same as outside. Anything outside `bounds` is cut off, and `draw` is not called
    /// at all when the result would be invisible (or `bounds` is over 4096 physical pixels
    /// a side). (Whatever `draw` returns is dropped, so a closure can end in a call like
    /// `c.text_in(..)`.)
    pub fn layer<R>(&mut self, bounds: Rect, opacity: f32, scale: f32, draw: impl FnOnce(&mut Canvas) -> R) {
        if !(opacity > 0.0 && scale > 0.0 && scale.is_finite()) {
            return;
        }
        self.push_clip(bounds);
        let cut = self.clip();
        if opacity >= 1.0 && scale == 1.0 {
            let depth = self.clips.len();
            draw(self);
            // also drops any clip that `draw` pushed and did not pop
            self.clips.truncate(depth - 1);
            return;
        }
        self.pop_clip();
        // Paint into a spare surface, then blend that as one image. Unscaled, only the
        // visible part is needed; scaled, the whole of `bounds` is, since shrinking can
        // bring any of it into view.
        let p = self.px(bounds);
        let area = if scale == 1.0 {
            cut
        } else {
            Clip { x0: p.x.floor() as i32, y0: p.y.floor() as i32, x1: p.right().ceil() as i32, y1: p.bottom().ceil() as i32 }
        };
        let (w, h) = (area.x1 as i64 - area.x0 as i64, area.y1 as i64 - area.y0 as i64);
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
            return;
        }
        self.gfx.layered = true;
        let mut layer = self.gfx.spare.pop().unwrap_or_default();
        layer.resize(w as u32, h as u32);
        layer.clear();
        let shift = vec2(area.x0 as f32, area.y0 as f32);
        let whole = Clip { x0: 0, y0: 0, x1: w as i32, y1: h as i32 };
        // the same pixel edges as the unfaded path above, so a fade ending does not move them
        let inner = if scale == 1.0 {
            whole
        } else {
            let (bx0, by0) = (p.x.round() as i32 - area.x0, p.y.round() as i32 - area.y0);
            let (bx1, by1) = (p.right().round() as i32 - area.x0, p.bottom().round() as i32 - area.y0);
            let (bx0, by0) = (bx0.max(0), by0.max(0));
            Clip { x0: bx0, y0: by0, x1: bx1.min(w as i32).max(bx0), y1: by1.min(h as i32).max(by0) }
        };
        let mut canvas = Canvas {
            gfx: &mut *self.gfx,
            surface: &mut layer,
            scale: self.scale,
            origin: self.origin + shift * (1.0 / self.scale),
            clips: vec![inner],
            mask: None,
        };
        draw(&mut canvas);

        if let Some(pixels) = ts::PixmapRef::from_bytes(layer.data(), w as u32, h as u32) {
            let c = p.center();
            let about_center = ts::Transform::from_row(scale, 0.0, 0.0, scale, c.x * (1.0 - scale), c.y * (1.0 - scale));
            let quality = if scale == 1.0 { ts::FilterQuality::Nearest } else { ts::FilterQuality::Bilinear };
            let paint = ts::PixmapPaint { opacity: opacity.min(1.0), quality, ..Default::default() };
            let covered = Rect::from_center(c, Size { w: w as f32 * scale + 2.0, h: h as f32 * scale + 2.0 });
            self.raster(covered, |pixmap, mask| pixmap.draw_pixmap(area.x0, area.y0, pixels, &paint, about_center, mask));
        }
        // keep a few for the next frame, but do not hold on to an unusually large one
        if self.gfx.spare.len() < 4 && layer.data().len() <= 8 << 20 {
            self.gfx.spare.push(layer);
        }
    }

    /// Draws one line of text with its left end and baseline at `pos`. Returns its size
    /// (advance width, line height), same as [`Gfx::measure`].
    pub fn text(&mut self, text: &str, pos: Vec2, style: &TextStyle) -> Size {
        let layout = self.gfx.text.layout(text, style, None, 1);
        self.draw_text(&layout, pos.x, 0.0, pos.y, Align::Left, style);
        layout.size
    }

    /// Draws one line of text in `r`: placed by `align`, capitals centered vertically,
    /// and cut with an ellipsis if it is wider than `r`. Returns the size actually drawn.
    pub fn text_in(&mut self, text: &str, r: Rect, align: Align, style: &TextStyle) -> Size {
        let layout = self.gfx.text.fit(text, style, r.w, 1);
        let baseline = r.y + (r.h + self.gfx.text.cap_height(style.size)) / 2.0;
        self.draw_text(&layout, r.x, r.w, baseline, align, style);
        layout.size
    }

    /// Draws text wrapped to the width of `r`, from the top of `r`, at most `max_lines`
    /// lines (at least one; the last ends in an ellipsis if text is left over). Returns
    /// the size actually drawn, same as [`Gfx::measure_wrapped`].
    pub fn text_wrapped(&mut self, text: &str, r: Rect, align: Align, max_lines: usize, style: &TextStyle) -> Size {
        let layout = self.gfx.text.fit(text, style, r.w, max_lines);
        let baseline = r.y + (style.line_height() + self.gfx.text.cap_height(style.size)) / 2.0;
        self.draw_text(&layout, r.x, r.w, baseline, align, style);
        layout.size
    }

    /// Draws `layout` with its first baseline at logical `baseline`, each line placed by
    /// `align` in the span `width` wide that starts at `left`.
    fn draw_text(&mut self, layout: &Layout, left: f32, width: f32, baseline: f32, align: Align, style: &TextStyle) {
        let clip = self.clip();
        for (i, line_width) in layout.line_widths().enumerate() {
            let x = left
                + match align {
                    Align::Left => 0.0,
                    Align::Center => (width - line_width) / 2.0,
                    Align::Right => width - line_width,
                };
            let at = self.pt(vec2(x, baseline + i as f32 * style.line_height()));
            self.gfx.text.draw_line(self.surface, clip, layout, i, at.x, at.y, self.scale, style.color);
        }
    }

    fn clip(&self) -> Clip {
        self.clips.last().copied().unwrap_or(Clip { x0: 0, y0: 0, x1: 0, y1: 0 })
    }

    /// Logical point to physical.
    fn pt(&self, p: Vec2) -> Vec2 {
        (p - self.origin) * self.scale
    }

    /// Logical rectangle to physical.
    fn px(&self, r: Rect) -> Rect {
        r.translate(vec2(-self.origin.x, -self.origin.y)).scale(self.scale)
    }

    fn transform(&self) -> ts::Transform {
        let at = self.pt(Vec2::default());
        ts::Transform::from_row(self.scale, 0.0, 0.0, self.scale, at.x, at.y)
    }

    fn fill(&mut self, path: Option<ts::Path>, bounds: Rect, brush: Brush) {
        // A shape without area (a bar at 0%, say) is nothing to draw, and the rasterizer
        // logs a warning for every one it is handed: at a frame's pace that fills a log.
        let (Some(path), Some(paint), true) = (path, paint(brush, bounds), bounds.w > 0.0 && bounds.h > 0.0) else {
            return;
        };
        self.raster(bounds, |pixmap, mask| pixmap.fill_path(&path, &paint, ts::FillRule::Winding, ts::Transform::identity(), mask));
    }

    /// Strokes a physical-pixel `path` with a line `width` logical pixels wide.
    fn stroke(&mut self, path: Option<ts::Path>, bounds: Rect, width: f32, line_join: ts::LineJoin, color: Color) {
        let width = width * self.scale;
        let (Some(path), Some(paint), true) = (path, paint(Brush::Solid(color), bounds), width > 0.0 && width.is_finite()) else {
            return;
        };
        let stroke = ts::Stroke { width, line_cap: ts::LineCap::Round, line_join, ..Default::default() };
        self.raster(bounds, |pixmap, mask| pixmap.stroke_path(&path, &paint, &stroke, ts::Transform::identity(), mask));
    }

    /// Runs `draw` on the surface with the clip to apply. `bounds` is the physical
    /// extent of what is about to be drawn: nothing happens if it is out of sight, and
    /// the (slower) clip mask is left out when it is fully in sight.
    fn raster(&mut self, bounds: Rect, draw: impl FnOnce(&mut ts::PixmapMut, Option<&ts::Mask>)) {
        let clip = self.clip();
        // one pixel of slack, added before the casts (which saturate) so nothing can overflow
        let (x0, y0) = ((bounds.x.floor() - 1.0) as i32, (bounds.y.floor() - 1.0) as i32);
        let (x1, y1) = ((bounds.right().ceil() + 1.0) as i32, (bounds.bottom().ceil() + 1.0) as i32);
        // (written so that NaN bounds fail the test)
        let visible = x0 < clip.x1 && x1 > clip.x0 && y0 < clip.y1 && y1 > clip.y0 && bounds.w >= 0.0 && bounds.h >= 0.0;
        // The rasterizer's math gives out on curves hundreds of millions of pixels across
        // (it asserts). Nothing real is a million pixels away, so such shapes are not drawn.
        const FAR: f32 = 1e6;
        let sane = bounds.x > -FAR && bounds.y > -FAR && bounds.right() < FAR && bounds.bottom() < FAR;
        if !(visible && sane) {
            return;
        }
        let (w, h) = (self.surface.width(), self.surface.height());
        let inside = x0 >= clip.x0 && x1 <= clip.x1 && y0 >= clip.y0 && y1 <= clip.y1;
        let whole = clip.x0 <= 0 && clip.y0 <= 0 && clip.x1 >= w as i32 && clip.y1 >= h as i32;
        if !(inside || whole) && self.mask.as_ref().map(|(tag, _)| *tag) != Some(clip) {
            let mut cover = self.mask.take().map(|(_, mask)| mask.take()).unwrap_or_default();
            cover.clear();
            cover.resize(w as usize * h as usize, 0);
            for row in cover.chunks_exact_mut(w as usize).take(clip.y1 as usize).skip(clip.y0 as usize) {
                row[clip.x0 as usize..clip.x1 as usize].fill(255);
            }
            self.mask = ts::IntSize::from_wh(w, h).and_then(|size| ts::Mask::from_vec(cover, size)).map(|mask| (clip, mask));
        }
        let mask = if inside || whole { None } else { self.mask.as_ref().map(|(_, mask)| mask) };
        if let Some(mut pixmap) = ts::PixmapMut::from_bytes(self.surface.data_mut(), w, h) {
            draw(&mut pixmap, mask);
        }
    }
}

/// tiny-skia color from ours. Out-of-range and NaN channels are clamped.
fn color(c: Color) -> ts::Color {
    let unit = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    ts::Color::from_rgba(unit(c.r), unit(c.g), unit(c.b), unit(c.a)).unwrap_or(ts::Color::TRANSPARENT)
}

/// A paint for a shape whose physical bounds are `bounds` (gradients run across them).
fn paint(brush: Brush, bounds: Rect) -> Option<ts::Paint<'static>> {
    let gradient = |from: Color, to: Color, end: Vec2| {
        let stops = vec![ts::GradientStop::new(0.0, color(from)), ts::GradientStop::new(1.0, color(to))];
        let (start, end) = (ts::Point::from_xy(bounds.x, bounds.y), ts::Point::from_xy(end.x, end.y));
        ts::LinearGradient::new(start, end, stops, ts::SpreadMode::Pad, ts::Transform::identity())
    };
    let shader = match brush {
        Brush::Solid(c) => ts::Shader::SolidColor(color(c)),
        Brush::Vertical(top, bottom) => gradient(top, bottom, vec2(bounds.x, bounds.bottom()))?,
        Brush::Horizontal(left, right) => gradient(left, right, vec2(bounds.right(), bounds.y))?,
    };
    Some(ts::Paint { shader, ..Default::default() })
}

/// A rounded rectangle in physical pixels. None if `r` is empty or not finite.
fn rrect_path(r: Rect, radius: f32) -> Option<ts::Path> {
    let shape = ts::Rect::from_xywh(r.x, r.y, r.w, r.h).filter(|_| r.w > 0.0 && r.h > 0.0)?;
    let radius = if radius.is_nan() { 0.0 } else { radius.min(r.w / 2.0).min(r.h / 2.0) };
    if radius <= 0.0 {
        return Some(ts::PathBuilder::from_rect(shape));
    }
    // a quarter circle as one cubic: the control points sit this far from the corner
    let k = radius * (1.0 - 0.552_284_8);
    let (l, t, rt, b) = (r.x, r.y, r.right(), r.bottom());
    let mut pb = ts::PathBuilder::new();
    pb.move_to(l + radius, t);
    pb.line_to(rt - radius, t);
    pb.cubic_to(rt - k, t, rt, t + k, rt, t + radius);
    pb.line_to(rt, b - radius);
    pb.cubic_to(rt, b - k, rt - k, b, rt - radius, b);
    pb.line_to(l + radius, b);
    pb.cubic_to(l + k, b, l, b - k, l, b - radius);
    pb.line_to(l, t + radius);
    pb.cubic_to(l, t + k, l + k, t, l + radius, t);
    pb.close();
    pb.finish()
}

/// An open arc of radius `r` around `c`: `sweep` radians clockwise, starting `start`
/// radians clockwise from 12 o'clock.
fn arc_path(c: Vec2, r: f32, start: f32, sweep: f32) -> Option<ts::Path> {
    // one cubic per quarter turn at most keeps the curve true to a circle
    let pieces = (sweep / FRAC_PI_2).ceil().max(1.0);
    let step = sweep / pieces;
    let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
    // point on the circle and the direction of travel there
    let at = |a: f32| (vec2(c.x + r * a.sin(), c.y - r * a.cos()), vec2(a.cos(), a.sin()));
    let mut pb = ts::PathBuilder::new();
    let (first, _) = at(start);
    pb.move_to(first.x, first.y);
    for i in 0..pieces as usize {
        let ((p0, d0), (p1, d1)) = (at(start + step * i as f32), at(start + step * (i + 1) as f32));
        let (c0, c1) = (p0 + d0 * k, p1 - d1 * k);
        pb.cubic_to(c0.x, c0.y, c1.x, c1.y, p1.x, p1.y);
    }
    pb.finish()
}

/// Shrunken copies of images, by (image key, power of two).
#[derive(Default)]
pub(crate) struct Mips {
    cache: HashMap<(u64, u32), Arc<Image>>,
}

impl Mips {
    /// Forgets them all: some are of private pictures (what was copied, other apps' windows).
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// `image` box-filtered down by `2^level` in each direction.
    fn get(&mut self, image: &Image, level: u32) -> Arc<Image> {
        // shortcut: emptied when full, like the other caches.
        if self.cache.len() >= 64 {
            self.cache.clear();
        }
        self.cache.entry((image.key(), level)).or_insert_with(|| Arc::new(shrink(image, 1 << level))).clone()
    }
}

/// Averages every `f` x `f` block of `image` into one pixel.
fn shrink(image: &Image, f: usize) -> Image {
    let (sw, sh) = (image.width as usize, image.height as usize);
    let (w, h) = ((sw / f).max(1), (sh / f).max(1));
    let mut rgba = Vec::with_capacity(w * h * 4);
    let mut sums = vec![[0u32; 4]; w];
    for y in 0..h {
        sums.fill([0; 4]);
        let rows = y * f..((y + 1) * f).min(sh);
        for row in image.rgba.chunks_exact(sw * 4).take(rows.end).skip(rows.start) {
            for (sum, block) in sums.iter_mut().zip(row.chunks(f * 4)) {
                for px in block.chunks_exact(4) {
                    for (s, &v) in sum.iter_mut().zip(px) {
                        *s += v as u32;
                    }
                }
            }
        }
        let n = (rows.len() * f.min(sw)) as u32;
        rgba.extend(sums.iter().flatten().map(|&s| ((s + n / 2) / n) as u8));
    }
    Image { width: w as u32, height: h as u32, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{rect, vec2};
    use crate::gfx::{look, PathBuilder};

    const WHITE: [u8; 4] = [255; 4];
    const CLEAR: [u8; 4] = [0; 4];

    thread_local! {
        // one font scan per test thread instead of one per drawing
        static GFX: std::cell::RefCell<Gfx> = std::cell::RefCell::new(Gfx::new());
    }

    fn draw(w: u32, h: u32, scale: f32, f: impl FnOnce(&mut Canvas)) -> Surface {
        let mut s = Surface::new(w, h);
        GFX.with(|gfx| f(&mut Canvas::new(&mut gfx.borrow_mut(), &mut s, scale)));
        s
    }

    fn close(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 2)
    }

    fn opaque(s: &Surface) -> usize {
        s.data().chunks_exact(4).filter(|p| p[3] == 255).count()
    }

    #[test]
    fn rect_lands_on_scaled_and_offset_pixels() {
        let mut gfx = Gfx::new();
        let mut s = Surface::new(12, 8);
        let mut c = Canvas::new(&mut gfx, &mut s, 2.0).with_origin(vec2(10.0, 5.0));
        assert_eq!(c.scale(), 2.0);
        c.fill_rect(rect(11.0, 6.0, 2.0, 1.0), Color::WHITE);
        c.gfx().measure("measuring through the canvas works", &TextStyle::new(12.0, crate::gfx::Weight::Regular, Color::WHITE));
        for y in 0..8 {
            for x in 0..12 {
                let inside = (2..6).contains(&x) && (2..4).contains(&y);
                assert_eq!(s.pixel(x, y), if inside { WHITE } else { CLEAR }, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn colors_are_premultiplied_and_blend_over() {
        let s = draw(4, 4, 1.0, |c| {
            c.fill_rect(rect(0.0, 0.0, 4.0, 4.0), Color::rgb(1.0, 0.0, 0.0));
            c.fill_rect(rect(0.0, 0.0, 2.0, 4.0), Color::rgb(0.0, 0.0, 1.0).with_alpha(0.5));
        });
        assert_eq!(s.pixel(3, 0), [255, 0, 0, 255]);
        let p = s.pixel(0, 0);
        assert!((p[0] as i32 - 128).abs() <= 1 && p[1] == 0 && (p[2] as i32 - 128).abs() <= 1 && p[3] == 255, "{p:?}");
        let t = draw(2, 2, 1.0, |c| c.fill_rect(rect(0.0, 0.0, 2.0, 2.0), Color::WHITE.with_alpha(0.25)));
        assert!(close(t.pixel(0, 0), [64, 64, 64, 64]), "{:?}", t.pixel(0, 0));
    }

    #[test]
    fn rrect_has_round_corners_and_becomes_a_pill() {
        let s = draw(40, 20, 1.0, |c| c.fill_rrect(rect(0.0, 0.0, 40.0, 20.0), 6.0, Color::WHITE));
        assert_eq!(s.pixel(0, 0), CLEAR);
        assert_eq!(s.pixel(39, 19), CLEAR);
        assert_eq!(s.pixel(20, 0), WHITE);
        assert_eq!(s.pixel(0, 10), WHITE);
        assert_eq!(s.pixel(3, 3), WHITE);
        let pill = draw(40, 20, 1.0, |c| c.fill_rrect(rect(0.0, 0.0, 40.0, 20.0), 999.0, Color::WHITE));
        assert_eq!(pill.pixel(1, 1), CLEAR, "an oversized radius is capped at half the height");
        assert_eq!(pill.pixel(20, 10), WHITE);
        let area = pill.data().chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum::<f32>();
        let exact = 20.0 * 20.0 + std::f32::consts::PI * 100.0;
        assert!((area - exact).abs() < 3.0, "pill area {area} vs {exact}");
    }

    #[test]
    fn stroke_stays_inside_its_rect_and_is_crisp() {
        let s = draw(20, 20, 1.0, |c| c.stroke_rrect(rect(2.0, 2.0, 16.0, 16.0), 0.0, 1.0, Color::WHITE));
        assert_eq!(s.pixel(10, 2), WHITE, "the border row is fully covered, not smeared over two rows");
        assert_eq!(s.pixel(10, 1), CLEAR);
        assert_eq!(s.pixel(10, 3), CLEAR);
        assert_eq!(s.pixel(17, 10), WHITE);
        assert_eq!(s.pixel(18, 10), CLEAR);
        assert_eq!(s.pixel(10, 10), CLEAR, "the middle is not filled");
        let round = draw(20, 20, 1.0, |c| c.stroke_rrect(rect(2.0, 2.0, 16.0, 16.0), 8.0, 2.0, Color::WHITE));
        assert_eq!(round.pixel(2, 2), CLEAR);
        assert_eq!(round.pixel(10, 3), WHITE);
        assert_eq!(round.pixel(10, 10), CLEAR);
        // a stroke thicker than the shape fills it, and still stays inside
        let thick = draw(20, 20, 1.0, |c| c.stroke_rrect(rect(5.0, 5.0, 10.0, 8.0), 0.0, 50.0, Color::WHITE));
        assert_eq!(opaque(&thick), 10 * 8, "exactly the rectangle is covered");
        assert_eq!(thick.pixel(10, 9), WHITE);
    }

    #[test]
    fn circle_and_line() {
        let s = draw(20, 20, 1.0, |c| c.fill_circle(vec2(10.0, 10.0), 8.0, Color::WHITE));
        assert_eq!(s.pixel(10, 10), WHITE);
        assert_eq!(s.pixel(10, 3), WHITE);
        assert_eq!(s.pixel(3, 3), CLEAR);
        let area = s.data().chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum::<f32>();
        assert!((area - std::f32::consts::PI * 64.0).abs() < 2.0, "{area}");

        let l = draw(30, 12, 1.0, |c| c.line(vec2(6.0, 6.0), vec2(24.0, 6.0), 4.0, Color::WHITE));
        assert_eq!(l.pixel(15, 5), WHITE);
        assert_eq!(l.pixel(15, 2), CLEAR);
        assert!(l.pixel(4, 5)[3] > 200, "round cap extends past the end point");
        assert_eq!(l.pixel(2, 5), CLEAR);
        assert!(l.pixel(4, 4)[3].abs_diff(l.pixel(4, 7)[3]) <= 12, "cap is symmetric");
        assert!(l.pixel(4, 4)[3] < 255, "and round, not square");
    }

    #[test]
    fn ring_draws_the_requested_part_of_the_turn() {
        let center = vec2(30.0, 30.0);
        let at = |s: &Surface, turn: f32| {
            let a = turn * std::f32::consts::TAU;
            s.pixel((center.x + 20.0 * a.sin()) as u32, (center.y - 20.0 * a.cos()) as u32)[3]
        };
        let quarter = draw(60, 60, 1.0, |c| c.ring(center, 20.0, 4.0, 0.0, 0.25, Color::WHITE));
        assert!(at(&quarter, 0.02) == 255 && at(&quarter, 0.125) == 255 && at(&quarter, 0.23) == 255);
        for turn in [0.32, 0.5, 0.75, 0.93] {
            assert_eq!(at(&quarter, turn), 0, "nothing at {turn} of the turn");
        }
        assert_eq!(quarter.pixel(30, 30), CLEAR);
        assert!(quarter.pixel(28, 10)[3] > 0, "the round cap reaches back past the start");

        let full = draw(60, 60, 1.0, |c| c.ring(center, 20.0, 4.0, 0.0, 1.0, Color::WHITE));
        assert!((0..40).all(|i| at(&full, i as f32 / 40.0) == 255), "a full turn closes");
        let none = draw(60, 60, 1.0, |c| c.ring(center, 20.0, 4.0, 0.3, 0.3, Color::WHITE));
        assert_eq!(opaque(&none), 0, "an empty arc draws nothing");
        let wrapped = draw(60, 60, 1.0, |c| c.ring(center, 20.0, 4.0, 0.9, 1.1, Color::WHITE));
        assert!(at(&wrapped, 0.95) == 255 && at(&wrapped, 0.05) == 255 && at(&wrapped, 0.5) == 0);
    }

    #[test]
    fn paths_fill_and_stroke() {
        let mut pb = PathBuilder::new();
        pb.move_to(2.0, 2.0);
        pb.line_to(18.0, 2.0);
        pb.line_to(2.0, 18.0);
        pb.close();
        let tri = pb.finish().unwrap();
        let filled = draw(40, 40, 2.0, |c| c.fill_path(&tri, Color::WHITE));
        assert_eq!(filled.pixel(10, 10), WHITE, "paths are in logical pixels: (5,5) is inside");
        assert_eq!(filled.pixel(30, 30), CLEAR);
        let stroked = draw(40, 40, 2.0, |c| c.stroke_path(&tri, 2.0, Color::WHITE));
        assert_eq!(stroked.pixel(20, 4), WHITE, "the top edge is stroked");
        assert_eq!(stroked.pixel(12, 12), CLEAR, "the inside is not filled");
    }

    #[test]
    fn gradients_run_across_the_shape() {
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let v = draw(10, 40, 1.0, |c| c.fill_rect(rect(0.0, 0.0, 10.0, 40.0), Brush::Vertical(red, blue)));
        assert!(v.pixel(5, 0)[0] > 240 && v.pixel(5, 0)[2] < 15, "{:?}", v.pixel(5, 0));
        assert!(v.pixel(5, 39)[2] > 240 && v.pixel(5, 39)[0] < 15, "{:?}", v.pixel(5, 39));
        assert!((v.pixel(5, 20)[0] as i32 - 128).abs() < 12);
        assert_eq!(v.pixel(0, 20), v.pixel(9, 20), "a vertical gradient is constant along a row");
        let h = draw(40, 10, 1.0, |c| c.fill_rrect(rect(0.0, 0.0, 40.0, 10.0), 3.0, Brush::Horizontal(red, blue)));
        assert!(h.pixel(1, 5)[0] > 240 && h.pixel(38, 5)[2] > 240);
        assert_eq!(h.pixel(20, 2), h.pixel(20, 7));
    }

    #[test]
    fn clips_nest_and_cut_every_kind_of_drawing() {
        let everything = |c: &mut Canvas| {
            c.fill_rect(rect(0.0, 0.0, 60.0, 40.0), Color::WHITE.with_alpha(0.2));
            c.fill_circle(vec2(30.0, 20.0), 19.0, look::SKY);
            c.icon(Icon::Settings, rect(0.0, 0.0, 40.0, 40.0), look::INK);
            c.text("Clipped text", vec2(2.0, 30.0), &TextStyle::new(20.0, crate::gfx::Weight::Bold, look::INK));
            c.image(&Image::new(1, 1, vec![9, 9, 9, 255]).unwrap(), rect(40.0, 0.0, 20.0, 40.0), 4.0, 1.0);
            c.layer(rect(0.0, 0.0, 60.0, 40.0), 0.5, 1.0, |c| c.fill_rect(rect(0.0, 0.0, 60.0, 40.0), look::CORAL));
        };
        let free = draw(60, 40, 1.0, everything);
        let clipped = draw(60, 40, 1.0, |c| {
            c.push_clip(rect(10.0, 5.0, 30.0, 20.0));
            c.push_clip(rect(20.0, 0.0, 100.0, 100.0));
            everything(c);
            c.pop_clip();
            c.pop_clip();
            c.pop_clip(); // one too many must be harmless
        });
        for y in 0..40 {
            for x in 0..60 {
                let inside = (20..40).contains(&x) && (5..25).contains(&y);
                if inside {
                    assert!(close(clipped.pixel(x, y), free.pixel(x, y)), "pixel {x},{y}: {:?} vs {:?}", clipped.pixel(x, y), free.pixel(x, y));
                } else {
                    assert_eq!(clipped.pixel(x, y), CLEAR, "pixel {x},{y}");
                }
            }
        }
        let after = draw(60, 40, 1.0, |c| {
            c.push_clip(rect(0.0, 0.0, 5.0, 5.0));
            c.pop_clip();
            c.fill_rect(rect(50.0, 30.0, 10.0, 10.0), Color::WHITE);
        });
        assert_eq!(after.pixel(55, 35), WHITE, "a popped clip no longer applies");
        // a clip that misses the surface, or the clip under it, hides everything
        for miss in [rect(100.0, 0.0, 20.0, 20.0), rect(0.0, 90.0, 20.0, 20.0), rect(-50.0, -50.0, 20.0, 20.0), rect(30.0, 30.0, 5.0, 5.0)] {
            let hidden = draw(60, 40, 1.0, |c| {
                c.push_clip(rect(0.0, 0.0, 20.0, 20.0));
                c.push_clip(miss);
                everything(c);
                c.fill_rect(rect(-1e5, -1e5, 2e5, 2e5), Color::WHITE);
            });
            assert_eq!(opaque(&hidden), 0, "clip {miss:?} should hide everything");
        }
    }

    #[test]
    fn layer_fades_scales_and_cuts_to_its_bounds() {
        let content = |c: &mut Canvas| c.fill_rect(rect(-50.0, -50.0, 200.0, 200.0), Color::WHITE);
        let bounds = rect(10.0, 10.0, 40.0, 20.0);

        let plain = draw(60, 40, 1.0, |c| c.layer(bounds, 1.0, 1.0, content));
        assert_eq!(opaque(&plain), 40 * 20, "a layer cuts what it draws to its bounds");
        assert_eq!(plain.pixel(10, 10), WHITE);

        let faded = draw(60, 40, 1.0, |c| c.layer(bounds, 0.5, 1.0, content));
        let p = faded.pixel(30, 20);
        assert!((p[3] as i32 - 128).abs() <= 1 && p[0] == p[3], "{p:?}");
        assert_eq!(faded.pixel(9, 20), CLEAR);

        // overlapping shapes inside a layer fade as one, not each on its own
        let group = draw(60, 40, 1.0, |c| {
            c.layer(bounds, 0.5, 1.0, |c| {
                content(c);
                content(c);
            })
        });
        assert_eq!(group.pixel(30, 20), faded.pixel(30, 20), "a group fades as one");

        let small = draw(60, 40, 1.0, |c| c.layer(bounds, 1.0, 0.5, content));
        assert_eq!(small.pixel(30, 20), WHITE, "scaling is about the center");
        assert_eq!(small.pixel(12, 12), CLEAR);
        assert_eq!(small.pixel(22, 16), WHITE);
        assert_eq!(small.pixel(18, 13), CLEAR);
        let area = small.data().chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum::<f32>();
        assert!((area - 200.0).abs() < 6.0, "half scale is a quarter of the area: {area}");

        // a clip left pushed inside a layer ends with the layer, faded or not
        for opacity in [1.0, 0.5] {
            let leaky = draw(60, 40, 1.0, |c| {
                c.layer(bounds, opacity, 1.0, |c| c.push_clip(rect(12.0, 12.0, 4.0, 4.0)));
                c.fill_rect(rect(0.0, 0.0, 60.0, 40.0), Color::WHITE);
            });
            assert_eq!(opaque(&leaky), 60 * 40, "opacity {opacity}: a clip leaked out of the layer");
        }

        let mut called = false;
        let hidden = draw(60, 40, 1.0, |c| c.layer(bounds, 0.0, 1.0, |_| called = true));
        assert!(!called && opaque(&hidden) == 0, "an invisible layer is skipped");

        let nested = draw(60, 40, 2.0, |c| {
            c.layer(rect(0.0, 0.0, 30.0, 20.0), 0.5, 1.0, |c| {
                assert_eq!(c.scale(), 2.0);
                c.layer(rect(5.0, 5.0, 10.0, 10.0), 0.5, 1.0, content)
            })
        });
        assert!((nested.pixel(20, 20)[3] as i32 - 64).abs() <= 2, "{:?}", nested.pixel(20, 20));
        assert_eq!(nested.pixel(8, 8), CLEAR);
    }

    #[test]
    fn image_covers_its_rect_with_round_corners_and_opacity() {
        // 4x2 image: left half red, right half blue. Covering a 20x20 square crops the sides.
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for x in 0..4 {
                rgba.extend_from_slice(if x < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let img = Image::new(4, 2, rgba).unwrap();
        let s = draw(40, 30, 1.0, |c| c.image(&img, rect(10.0, 5.0, 20.0, 20.0), 6.0, 1.0));
        assert_eq!(s.pixel(11, 15), [255, 0, 0, 255], "left of center is the red half");
        assert_eq!(s.pixel(28, 15), [0, 0, 255, 255], "right of center is the blue half");
        assert_eq!(s.pixel(10, 5), CLEAR, "corners are rounded");
        assert_eq!(s.pixel(9, 15), CLEAR);
        assert_eq!(s.pixel(20, 4), CLEAR);
        assert_eq!(s.pixel(20, 5)[3], 255, "the image reaches the edge of its rect");
        let faded = draw(40, 30, 1.0, |c| c.image(&img, rect(10.0, 5.0, 20.0, 20.0), 0.0, 0.5));
        assert!((faded.pixel(11, 15)[3] as i32 - 128).abs() <= 1);
        assert!(faded.pixel(10, 5)[3] > 100, "no radius, square corners");
    }

    #[test]
    fn large_images_are_filtered_down_not_point_sampled() {
        // A 1 px checkerboard seen from far away is mid gray everywhere, never black or white.
        let n = 512u32;
        let mut rgba = Vec::with_capacity((n * n * 4) as usize);
        for y in 0..n {
            for x in 0..n {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let img = Image::new(n, n, rgba).unwrap();
        let s = draw(40, 40, 1.0, |c| c.image(&img, rect(4.0, 4.0, 32.0, 32.0), 0.0, 1.0));
        for y in 6..34 {
            for x in 6..34 {
                let v = s.pixel(x, y)[0];
                assert!((110..=146).contains(&v), "pixel {x},{y} is {v}: aliased");
            }
        }
        // and a huge one is fine too
        let big = Image::new(4000, 3000, vec![200; 4000 * 3000 * 4]).unwrap();
        let t = draw(40, 40, 1.0, |c| c.image(&big, rect(4.0, 4.0, 32.0, 32.0), 8.0, 1.0));
        assert_eq!(t.pixel(20, 20), [200, 200, 200, 200]);
    }

    #[test]
    fn icon_is_tinted_centered_and_as_large_as_fits() {
        let s = draw(60, 30, 1.0, |c| c.icon(Icon::Square, rect(10.0, 0.0, 40.0, 30.0), look::MINT));
        // Lucide's square is a 18x18 rounded outline in a 24 box: at 30 px it spans 3.75..26.25 around the center.
        let mint = [61, 220, 151, 255];
        assert_eq!(s.pixel(30, 4), mint, "top stroke, tinted");
        assert_eq!(s.pixel(30, 15), CLEAR, "hollow middle");
        assert_eq!(s.pixel(12, 15), CLEAR, "nothing outside the centered 30 px box");
        let (mut x0, mut x1) = (60, 0);
        for x in 0..60 {
            if s.pixel(x, 15)[3] > 128 {
                x0 = x0.min(x);
                x1 = x1.max(x);
            }
        }
        assert_eq!(x0 + x1, 59, "centered: ink spans {x0}..={x1}");
        let faded = draw(60, 30, 1.0, |c| c.icon(Icon::Square, rect(10.0, 0.0, 40.0, 30.0), look::MINT.with_alpha(0.5)));
        assert!((faded.pixel(30, 4)[3] as i32 - 128).abs() <= 1);
    }

    /// Layout math upstream can hand over anything. Whatever it is, drawing must not panic.
    #[test]
    fn any_arguments_are_survivable() {
        const VALUES: [f32; 24] = [
            0.0, 0.3, -0.3, 1.0, -1.0, 7.5, 20.0, -20.0, 63.9, 500.0, -1e4, 1e5, -3e5, 9e5, 2e6, -1e7, 3e9, -3e9, 1e30, -1e30,
            f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MIN_POSITIVE,
        ];
        let seed = std::cell::Cell::new(0x2545_f491u32);
        let v = || {
            seed.set(seed.get().wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
            VALUES[(seed.get() >> 24) as usize % VALUES.len()]
        };
        let image = Image::new(3, 2, vec![200; 24]).unwrap();
        let style = |size: f32| TextStyle::new(size, crate::gfx::Weight::Medium, Color::WHITE);
        for round in 0..4000 {
            let (scale, origin) = (if round % 4 == 0 { v() } else { 1.5 }, vec2(v(), v()));
            let mut s = Surface::new(64, 48);
            GFX.with(|gfx| {
                let mut gfx = gfx.borrow_mut();
                let mut c = Canvas::new(&mut gfx, &mut s, scale).with_origin(origin);
                let r = || rect(v(), v(), v(), v());
                c.push_clip(r());
                c.fill_rect(r(), Color::rgba(v(), v(), v(), v()));
                c.fill_rrect(r(), v(), Brush::Vertical(Color::WHITE, look::SKY));
                c.stroke_rrect(r(), v(), v(), look::INK);
                c.fill_circle(vec2(v(), v()), v(), Brush::Horizontal(look::MINT, look::CORAL));
                c.ring(vec2(v(), v()), v(), v(), v(), v(), look::AMBER);
                c.line(vec2(v(), v()), vec2(v(), v()), v(), look::INK);
                c.image(&image, r(), v(), v());
                c.icon(Icon::Bell, r(), look::INK);
                c.surface(&Surface::new(5, 5), vec2(v(), v()));
                c.layer(r(), v(), v(), |c| {
                    c.fill_rect(rect(v(), v(), v(), v()), Color::WHITE);
                    c.text("in a layer", vec2(v(), v()), &style(v()));
                    c.push_clip(rect(v(), v(), v(), v()));
                    c.icon(Icon::Bell, rect(v(), v(), v(), v()), look::INK);
                });
                c.text("Text 12:34", vec2(v(), v()), &style(v()));
                c.text_in("Text in a box", r(), Align::Center, &style(v()));
                c.text_wrapped("Text wrapped in a box of any size", r(), Align::Right, 3, &style(v()));
                c.pop_clip();
                c.fill_rect(r(), look::TILE);
            });
            assert!(s.data().chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "round {round}: not premultiplied");
        }
    }

    #[test]
    fn nonsense_arguments_draw_nothing_and_do_not_panic() {
        let nan = f32::NAN;
        let s = draw(20, 20, 1.0, |c| {
            c.fill_rect(rect(nan, 0.0, 10.0, 10.0), Color::WHITE);
            c.fill_rrect(rect(-1e30, 1e30, 10.0, 10.0), 3.0, Color::WHITE);
            c.fill_rect(rect(-3e9, -3e9, 10.0, 10.0), Color::WHITE);
            c.surface(&Surface::new(2, 2), vec2(-1e30, 1e30));
            c.fill_rect(rect(5.0, 5.0, -3.0, 4.0), Color::WHITE);
            c.fill_rrect(rect(0.0, 0.0, 0.0, 0.0), 5.0, Color::WHITE);
            c.fill_rrect(rect(0.0, 0.0, 10.0, 10.0), nan, Color::rgba(nan, 2.0, -1.0, nan));
            c.stroke_rrect(rect(0.0, 0.0, 10.0, 10.0), 3.0, 50.0, Color::TRANSPARENT);
            c.stroke_rrect(rect(0.0, 0.0, 10.0, 10.0), 3.0, -1.0, Color::WHITE);
            c.fill_circle(vec2(nan, nan), 5.0, Color::WHITE);
            c.fill_circle(vec2(5.0, 5.0), -5.0, Color::WHITE);
            c.ring(vec2(10.0, 10.0), 0.0, 0.0, 0.0, 1.0, Color::WHITE);
            c.ring(vec2(10.0, 10.0), 5.0, 2.0, nan, f32::INFINITY, Color::WHITE);
            c.line(vec2(0.0, 0.0), vec2(0.0, 0.0), 0.0, Color::WHITE);
            c.line(vec2(nan, 0.0), vec2(5.0, f32::INFINITY), 2.0, Color::WHITE);
            c.image(&Image::new(1, 1, vec![255; 4]).unwrap(), rect(0.0, 0.0, 0.0, 10.0), 3.0, 1.0);
            c.image(&Image::new(1, 1, vec![255; 4]).unwrap(), rect(0.0, 0.0, 10.0, 10.0), 3.0, nan);
            c.icon(Icon::X, rect(0.0, 0.0, 0.0, 0.0), Color::WHITE);
            c.icon(Icon::X, rect(0.0, 0.0, 1e9, 1e9), Color::WHITE);
            c.push_clip(rect(nan, nan, nan, nan));
            c.pop_clip();
            c.layer(rect(0.0, 0.0, 1e9, 1e9), 0.5, 1.0, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
            c.layer(rect(0.0, 0.0, 10.0, 10.0), nan, nan, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
            c.layer(rect(0.0, 0.0, 10.0, 10.0), 0.5, 0.0, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
        });
        assert!(s.data().chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "stays premultiplied");
        // zero-sized surfaces and odd scales are fine too
        draw(0, 0, 1.0, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
        draw(8, 8, 0.0, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
        for scale in [nan, 1e6, f32::INFINITY, -2.0] {
            draw(8, 8, scale, |c| {
                c.text("x", vec2(1.0, 5.0), &TextStyle::new(12.0, crate::gfx::Weight::Regular, Color::WHITE));
                c.icon(Icon::X, rect(0.0, 0.0, 4.0, 4.0), Color::WHITE);
                c.layer(rect(0.0, 0.0, 4.0, 4.0), 0.5, 0.5, |c| c.fill_rect(rect(0.0, 0.0, 5.0, 5.0), Color::WHITE));
            });
        }
    }
}

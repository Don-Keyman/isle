//! The glass: turns flat content into the island's shape.

use super::look;
use super::Surface;
use crate::color::Color;
use crate::geom::{rect, vec2, Rect, RectI, Vec2};
use std::f32::consts::{FRAC_PI_2, TAU};

/// One piece of glass: a rounded rectangle in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blob {
    pub rect: Rect,
    pub radius: f32,
}

/// The soft shadow under the glass. It is the glass's own shape, shifted and blurred,
/// with the same meaning as a CSS box-shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// Color and opacity. The opacity is that of the unblurred shadow: at the shadow's
    /// own outline it is half of this, and it fades from there.
    pub color: Color,
    /// How far the shadow reaches past its outline, in logical pixels.
    pub blur: f32,
    /// Shift in logical pixels (positive y = below the glass).
    pub offset: Vec2,
}

/// Progress drawn on the first blob's outline, clockwise from top center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeProgress {
    /// 0..=1 of the perimeter.
    pub fraction: f32,
    pub color: Color,
    /// Line width in logical pixels.
    pub width: f32,
    /// Where the lit part begins, as a fraction of the perimeter clockwise from top center.
    /// 0 for progress. Moving it sends a lit segment of length `fraction` round the edge,
    /// which is how work of unknown length shows.
    pub start: f32,
}

/// Everything [`composite`] needs to know about the shape, in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Glass<'a> {
    pub blobs: &'a [Blob],
    /// The logical point at the top-left corner of the surfaces: the same value as
    /// [`Canvas::with_origin`](super::Canvas::with_origin) got when the content was drawn.
    pub origin: Vec2,
    /// Reach of the liquid merge in logical pixels: blobs closer than about half of this
    /// grow a neck between them. 0 = plain union. A blob that lies inside an earlier one
    /// changes nothing; it starts to merge as it comes out, so a bubble can be born inside
    /// the pill and leave it.
    pub merge: f32,
    pub shadow: Shadow,
    /// Color of the inner hairline (its alpha is its strength). Transparent = none.
    pub hairline: Color,
    pub edge: Option<EdgeProgress>,
}

impl<'a> Glass<'a> {
    /// The design's glass: liquid merge, soft shadow below, white 12% hairline, no edge progress.
    pub fn new(blobs: &'a [Blob]) -> Glass<'a> {
        Glass {
            blobs,
            origin: Vec2::default(),
            merge: 28.0,
            shadow: Shadow { color: Color::BLACK.with_alpha(0.5), blur: 14.0, offset: vec2(0.0, 3.0) },
            hairline: look::HAIRLINE,
            edge: None,
        }
    }

    /// True if the logical point `p` is on the glass (necks included). For hit-testing.
    pub fn contains(&self, p: Vec2) -> bool {
        self.field(Vec2::default(), 1.0).distance(p.x, p.y).0 <= 0.0
    }

    /// The smallest logical rectangle holding everything [`composite`] draws: glass, necks
    /// and shadow. Size the frame from this. None without blobs.
    pub fn bounds(&self) -> Option<Rect> {
        let glass = self.blobs.iter().map(|b| b.rect).reduce(|a, b| a.union(b))?;
        let [left, top, right, bottom] = self.reach();
        Some(rect(glass.x - left, glass.y - top, glass.w + left + right, glass.h + top + bottom))
    }

    /// [`bounds`](Self::bounds) in physical pixels, grown to whole pixels: the frame to
    /// render. Its corner divided by `scale` is the origin to draw and composite with.
    pub fn frame(&self, scale: f32) -> Option<RectI> {
        let b = self.bounds()?.scale(scale);
        let (x, y) = (b.x.floor() as i32, b.y.floor() as i32);
        // (saturating: a nonsense blob must give a nonsense frame, not a panic)
        Some(RectI { x, y, w: (b.right().ceil() as i32).saturating_sub(x), h: (b.bottom().ceil() as i32).saturating_sub(y) })
    }

    /// The merged shape in physical pixels.
    fn field(&self, origin: Vec2, scale: f32) -> Field {
        let merge = clean(self.merge).max(0.0);
        let mut field = Field { shapes: Vec::new(), hulls: Vec::new() };
        let mut around: Option<Blob> = None; // the rounded box around the blobs so far
        for (i, b) in self.blobs.iter().enumerate() {
            // A smooth minimum swells two shapes that overlap, so a blob lying inside an
            // earlier one would fatten it. Its reach therefore grows from nothing as it
            // comes out: as far as it sticks out of every earlier blob, up to `merge`.
            let sticks_out = |of: &Blob| {
                let (b, of) = (b.rect, of.rect);
                (b.right() - of.right()).max(of.x - b.x).max(b.bottom() - of.bottom()).max(of.y - b.y)
            };
            let reach = self.blobs[..i].iter().map(sticks_out).fold(merge, f32::min).max(0.0);
            field.shapes.push(Shape::new(b, origin, scale, if i == 0 { 0.0 } else { reach * scale }));
            let hull = around.map_or(*b, |a| Blob { rect: a.rect.union(b.rect), radius: a.radius.min(b.radius) });
            field.hulls.push(Shape::new(&hull, origin, scale, 0.0));
            around = Some(hull);
        }
        field
    }

    /// How far beyond the box around the blobs anything is drawn (the merged shape never
    /// leaves that box), in logical pixels: left, top, right, bottom.
    fn reach(&self) -> [f32; 4] {
        let (blur, off) = (clean(self.shadow.blur).max(0.0), self.shadow.offset);
        let glow = if self.edge.is_some() { GLOW_OUT } else { 0.0 };
        // (+1 for antialiasing)
        [-off.x, -off.y, off.x, off.y].map(|shift| (blur + clean(shift)).max(glow).max(0.0) + 1.0)
    }
}

// Tuning of the lit edge, in logical pixels: how far its light spills into the glass,
// onto the desktop and past its two ends, and the length of the brighter head.
const GLOW_IN: f32 = 7.0;
const GLOW_OUT: f32 = 6.0;
const GLOW_END: f32 = 5.0;
const HEAD: f32 = 18.0;

fn clean(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// A blob in physical pixels.
struct Shape {
    cx: f32,
    cy: f32,
    /// Half extents of the straight part (half the size minus the radius).
    hx: f32,
    hy: f32,
    r: f32,
    /// Reach of the liquid merge between this shape and the ones before it.
    k: f32,
}

impl Shape {
    fn new(b: &Blob, origin: Vec2, scale: f32, k: f32) -> Shape {
        let (w, h) = (clean(b.rect.w).max(0.0) * scale, clean(b.rect.h).max(0.0) * scale);
        let r = (clean(b.radius).max(0.0) * scale).min(w / 2.0).min(h / 2.0);
        let (x, y) = (clean(b.rect.x - origin.x) * scale, clean(b.rect.y - origin.y) * scale);
        Shape { cx: x + w / 2.0, cy: y + h / 2.0, hx: w / 2.0 - r, hy: h / 2.0 - r, r, k }
    }

    /// Signed distance from a point to the outline: negative inside.
    #[inline]
    fn distance(&self, x: f32, y: f32) -> f32 {
        let (qx, qy) = ((x - self.cx).abs() - self.hx, (y - self.cy).abs() - self.hy);
        if qx > 0.0 && qy > 0.0 {
            (qx * qx + qy * qy).sqrt() - self.r
        } else {
            qx.max(qy) - self.r
        }
    }

    /// The distance and its direction of steepest increase (a unit vector).
    fn distance_and_slope(&self, x: f32, y: f32) -> (f32, f32, f32) {
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (qx, qy) = (dx.abs() - self.hx, dy.abs() - self.hy);
        if qx > 0.0 && qy > 0.0 {
            let len = (qx * qx + qy * qy).sqrt();
            (len - self.r, qx / len * dx.signum(), qy / len * dy.signum())
        } else if qx > qy {
            (qx - self.r, dx.signum(), 0.0)
        } else {
            (qy - self.r, 0.0, dy.signum())
        }
    }

    /// The pixels of the row through `y` whose centers are at least `inset` inside the outline.
    fn inner_span(&self, y: f32, inset: f32) -> Option<(i32, i32)> {
        // Inset by less than the radius it is still a rounded box, with a smaller radius;
        // by more, a plain box.
        let r = self.r - inset;
        let dy = (y - self.cy).abs() - self.hy;
        let half = self.hx
            + if dy <= r.min(0.0) {
                r
            } else if dy < r {
                (r * r - dy * dy).sqrt()
            } else {
                return None;
            };
        // (the +1 is added before the cast, which saturates, so a vast shape cannot overflow)
        let (a, b) = ((self.cx - half - 0.5).ceil() as i32, ((self.cx + half - 0.5).floor() + 1.0) as i32);
        (a < b).then_some((a, b))
    }

    fn perimeter(&self) -> f32 {
        4.0 * (self.hx + self.hy) + TAU * self.r
    }

    /// How far along the outline the point nearest to (x, y) is, clockwise from top center.
    fn along(&self, x: f32, y: f32) -> f32 {
        let (x, y, a, b, r) = (x - self.cx, y - self.cy, self.hx, self.hy, self.r);
        let q = FRAC_PI_2 * r; // one corner
        let (ex, ey) = (x.abs() - a, y.abs() - b);
        // where each stretch of the outline starts: top-right corner, right side, and so on round
        let (tr, right, br, bottom) = (a, a + q, a + q + 2.0 * b, a + 2.0 * q + 2.0 * b);
        let (bl, left, tl, top) = (bottom + 2.0 * a, bottom + 2.0 * a + q, bottom + 2.0 * a + q + 2.0 * b, bottom + 2.0 * a + 2.0 * q + 2.0 * b);
        if ex > 0.0 && ey > 0.0 {
            // a corner: the angle swept so far, times the radius
            return match (x > 0.0, y > 0.0) {
                (true, false) => tr + r * ex.atan2(ey),
                (true, true) => br + r * ey.atan2(ex),
                (false, true) => bl + r * ex.atan2(ey),
                (false, false) => tl + r * ey.atan2(ex),
            };
        }
        // a straight side: the nearer pair of sides is the one the point is closer to leaving
        if ey > ex {
            if y < 0.0 {
                if x >= 0.0 { x } else { top + a + x }
            } else {
                bottom + a - x
            }
        } else if x > 0.0 {
            right + b + y
        } else {
            left + b - y
        }
    }
}

/// Polynomial smooth minimum: where the two are within `k` of each other the result dips
/// below both, by up to k/4. That dip is what grows a neck between two blobs.
#[inline]
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = k - (a - b).abs();
    if h > 0.0 {
        a.min(b) - h * h / (4.0 * k)
    } else {
        a.min(b)
    }
}

/// The union of the shapes with liquid necks: a smooth minimum of their distances.
struct Field {
    shapes: Vec<Shape>,
    /// For each shape, the rounded box around it and all earlier ones. A merge may fill
    /// the gap between shapes but not swell past this box: without the limit, a bubble
    /// halfway out of the pill makes a bulge taller than the pill.
    hulls: Vec<Shape>,
}

impl Field {
    /// Distance to the merged outline, and whether any blending happened at this point.
    /// Where it did, the value is not a true distance (the blend flattens it), which is
    /// fine for the shadow and for hit-testing.
    fn distance(&self, x: f32, y: f32) -> (f32, bool) {
        let mut blended = false;
        let d = self.shapes.iter().zip(&self.hulls).fold(f32::INFINITY, |d, (s, hull)| {
            let e = s.distance(x, y);
            if (d - e).abs() < s.k {
                blended = true;
                smooth_min(d, e, s.k).max(hull.distance(x, y))
            } else {
                d.min(e)
            }
        });
        (d, blended)
    }

    /// Distance to the merged outline in true pixels, for antialiasing and the hairline.
    fn edge_distance(&self, x: f32, y: f32) -> f32 {
        let (plain, blended) = self.distance(x, y);
        if !blended {
            return plain;
        }
        // In a neck the blended field changes more slowly than one unit per pixel, which
        // would smear the edge and fatten the hairline. Dividing by its slope fixes that.
        let (mut d, mut gx, mut gy) = (f32::INFINITY, 0.0, 0.0);
        for (s, hull) in self.shapes.iter().zip(&self.hulls) {
            let (e, ex, ey) = s.distance_and_slope(x, y);
            let h = s.k - (d - e).abs();
            // weight of the farther of the two in the blend (0 when there is none)
            let far = if h > 0.0 { h / s.k / 2.0 } else { 0.0 };
            (gx, gy) = if d < e { (gx + (ex - gx) * far, gy + (ey - gy) * far) } else { (ex + (gx - ex) * far, ey + (gy - ey) * far) };
            d = smooth_min(d, e, s.k);
            if h > 0.0 {
                let (limit, lx, ly) = hull.distance_and_slope(x, y);
                if limit > d {
                    (d, gx, gy) = (limit, lx, ly);
                }
            }
        }
        // (the slope vanishes at the very middle of a neck: the floor keeps that finite and
        // lets a neck fade out softly as it pinches off)
        d / (gx * gx + gy * gy).sqrt().max(0.3)
    }
}

/// Edge progress in physical pixels.
struct Edge {
    width: f32,
    /// Length of the outline, how much of it is lit, and where along it the lit part begins.
    perimeter: f32,
    lit: f32,
    start: f32,
    color: [f32; 3],
    alpha: f32,
    scale: f32,
}

impl Edge {
    fn new(e: &EdgeProgress, first: &Shape, scale: f32) -> Option<Edge> {
        let c = premultiply_f32(e.color);
        let fraction = clean(e.fraction).clamp(0.0, 1.0);
        let perimeter = first.perimeter();
        let on = fraction > 0.0 && e.width > 0.0 && c[3] > 0.0 && perimeter > 0.0;
        on.then(|| Edge {
            width: e.width * scale,
            perimeter,
            lit: fraction * perimeter,
            start: clean(e.start).rem_euclid(1.0) * perimeter,
            color: [c[0] / c[3], c[1] / c[3], c[2] / c[3]],
            alpha: c[3],
            scale,
        })
    }

    /// Adds the light of the lit edge at a pixel `d` from the outline and `s` along it.
    /// `own` is how much this stretch of outline belongs to the first blob (it fades out
    /// where the outline runs into a neck). `inside` is the opaque color on the glass,
    /// `outside` the premultiplied color around it.
    fn light(&self, d: f32, s: f32, own: f32, inside: &mut [f32; 3], outside: &mut [f32; 4]) {
        let px = self.scale;
        // `line`: on the lit stretch, with antialiased ends. `spill`: its light, which also
        // reaches a little past both ends. `head`: 0 along the tail, 1 at the leading end.
        let (line, spill, head) = if self.lit >= self.perimeter {
            (1.0, 1.0, 0.0)
        } else {
            let (ahead, behind) = (s - self.lit, self.perimeter - s);
            let line = (0.5 - ahead).clamp(0.0, 1.0).max((0.5 - behind).clamp(0.0, 1.0));
            let past = (1.0 - ahead.min(behind).max(0.0) / (GLOW_END * px)).max(0.0);
            let head = (1.0 + ahead / (HEAD * px).min(self.lit)).clamp(0.0, 1.0);
            (line, past * past, head * head * (3.0 - 2.0 * head))
        };
        let tint = self.color.map(|c| c + (1.0 - c) * 0.6 * head);
        let strength = self.alpha * own;
        let fall = |t: f32| t.max(0.0) * t.max(0.0) * t.max(0.0);
        if d < 0.5 {
            let depth = -d;
            let on_line = line * (0.5 + self.width - depth).clamp(0.0, 1.0);
            let glow = spill * (0.26 + 0.5 * head) * fall(1.0 - depth.max(0.0) / (GLOW_IN * px));
            let a = strength * on_line.max(glow).min(1.0);
            for (c, t) in inside.iter_mut().zip(tint) {
                *c += (t - *c) * a;
            }
        }
        if d > -0.5 {
            let a = strength * spill * (0.2 + 0.4 * head) * fall(1.0 - d.max(0.0) / (GLOW_OUT * px));
            for (c, t) in outside.iter_mut().zip([tint[0], tint[1], tint[2], 1.0]) {
                *c = t * a + *c * (1.0 - a);
            }
        }
    }
}

fn premultiply_f32(c: Color) -> [f32; 4] {
    super::surface::premultiply(c).map(|v| v as f32 / 255.0)
}

/// Shapes `content` into glass and writes the result to `out` (resized to match).
///
/// `scale` is physical pixels per logical pixel. Inside the glass the result is `content`
/// over true black, so content only needs what is drawn on the glass; outside it is the
/// shadow; the edge is antialiased and carries the hairline and, if set, edge progress.
pub fn composite(content: &Surface, glass: &Glass, out: &mut Surface, scale: f32) {
    render(content, glass, out, None, scale);
}

/// [`composite`] as two pictures of the same size, for a window that takes the mouse
/// wherever it has any alpha: `out` gets the glass alone, transparent beyond its
/// antialiased edge, and `under` gets the rest: the shadow, and the glow that edge
/// progress throws outward. `out` shown over `under` is the picture `composite` makes.
/// The shadow in `under` is whole, beneath the glass too, so the two need not be shown
/// in the same instant.
pub fn composite_split(content: &Surface, glass: &Glass, out: &mut Surface, under: &mut Surface, scale: f32) {
    render(content, glass, out, Some(under), scale);
}

fn render(content: &Surface, glass: &Glass, out: &mut Surface, mut around: Option<&mut Surface>, scale: f32) {
    let (w, h) = (content.width() as usize, content.height() as usize);
    for surface in std::iter::once(&mut *out).chain(around.as_deref_mut()) {
        surface.resize(w as u32, h as u32);
        surface.clear();
    }
    if !(scale > 0.0 && scale.is_finite()) || glass.blobs.is_empty() || w == 0 || h == 0 {
        return;
    }
    let field = glass.field(glass.origin, scale);
    let shapes = &field.shapes;
    let edge = glass.edge.and_then(|e| Edge::new(&e, &shapes[0], scale));
    let hairline = premultiply_f32(glass.hairline);
    // the hairline is one logical pixel, but never thinner than one real one
    let hair_width = scale.max(1.0);
    let shadow = premultiply_f32(glass.shadow.color);
    let blur = clean(glass.shadow.blur).max(0.0) * scale;
    let shift = vec2(clean(glass.shadow.offset.x), clean(glass.shadow.offset.y)) * scale;

    // Pixels deeper inside than `inner` are plain content: whole runs of them are copied.
    // Pixels farther out than the reach are empty. Only the band between is computed.
    let inner = hair_width.max(edge.as_ref().map_or(0.0, |e| e.width.max(GLOW_IN * scale))) + 1.0;
    let [left, top, right, bottom] = glass.reach().map(|r| r * scale);

    // The shadow at a point: an S-curve across its outline, full strength `blur` inside
    // it, none `blur` outside.
    let shadow_at = |px: f32, py: f32| -> [f32; 4] {
        let from_shadow = field.distance(px - shift.x, py - shift.y).0;
        let t = if blur > 0.0 { (0.5 - from_shadow / (2.0 * blur)).clamp(0.0, 1.0) } else { (from_shadow <= 0.0) as u8 as f32 };
        shadow.map(|c| c * t * t * (3.0 - 2.0 * t))
    };
    // With a picture of its own the shadow is drawn whole, beneath the glass too. That deep
    // inside the glass it is at full strength (its soft edge is `blur` wide, and all of it
    // is shifted), so whole runs can be filled there as well.
    let split = around.is_some();
    let deep = blur + shift.x.abs() + shift.y.abs() + 1.0;
    let full_shadow = shadow.map(|c| (c * 255.0 + 0.5) as u8);

    // How much of a pixel the glass covers, the opaque color on the glass there, and the
    // premultiplied color around the glass there.
    let shade = |x: usize, y: usize, under: &[u8]| -> (f32, [f32; 3], [f32; 4]) {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = field.edge_distance(px, py);
        let cover = (0.5 - d).clamp(0.0, 1.0);
        let mut outside = [0.0f32; 4];
        if cover < 1.0 || split {
            outside = shadow_at(px, py);
        }
        let mut inside = [0.0f32; 3];
        if cover > 0.0 {
            // content over black glass: its premultiplied color is the result
            let on_hairline = hairline[3] * (0.5 + hair_width + d).clamp(0.0, 1.0);
            for i in 0..3 {
                let c = under[i] as f32 / 255.0;
                inside[i] = c * (1.0 - on_hairline) + hairline[i] / hairline[3].max(1e-6) * on_hairline;
            }
        }
        if let Some(edge) = edge.as_ref().filter(|_| d > -inner && d < GLOW_OUT * scale + 0.5) {
            let own = match &shapes[..] {
                [_] => 1.0,
                [first, rest @ ..] => {
                    let others = rest.iter().map(|s| s.distance(px, py)).fold(f32::INFINITY, f32::min);
                    (0.5 + (others - first.distance(px, py)) / (glass.merge * scale).max(2.0)).clamp(0.0, 1.0)
                }
                [] => 0.0,
            };
            if own > 0.0 {
                let along = (shapes[0].along(px, py) - edge.start).rem_euclid(edge.perimeter);
                edge.light(d, along, own, &mut inside, &mut outside);
            }
        }
        (cover, inside, outside)
    };
    // Soft shadow and glow would band in 8 bits: outside the glass, round with a fine
    // noise instead of to nearest. (Same offset for all four channels keeps rgb <= a.)
    let dither = |x: usize, y: usize| {
        let fraction = |v: f32| v - v as i32 as f32; // of a small positive number, without a libm call
        fraction(52.982_92 * fraction(0.067_110_56 * (x as f32 + 0.5) + 0.005_837_15 * (y as f32 + 0.5)))
    };

    let mut spans: Vec<(i32, i32)> = Vec::with_capacity(shapes.len());
    let mut deep_spans: Vec<(i32, i32)> = Vec::new();
    let mut around_rows = around.map(|surface| surface.data_mut().chunks_exact_mut(w * 4));
    let rows = out.data_mut().chunks_exact_mut(w * 4).zip(content.data().chunks_exact(w * 4));
    for (y, (row, under)) in rows.enumerate() {
        let mut around_row = around_rows.as_mut().and_then(|rows| rows.next());
        let py = y as f32 + 0.5;
        let (mut lo, mut hi) = (i32::MAX, i32::MIN);
        spans.clear();
        for s in shapes {
            let (half_w, half_h) = (s.hx + s.r, s.hy + s.r);
            if py >= s.cy - half_h - top && py <= s.cy + half_h + bottom {
                (lo, hi) = (lo.min((s.cx - half_w - left).floor() as i32), hi.max((s.cx + half_w + right).ceil() as i32));
            }
            spans.extend(s.inner_span(py, inner));
        }
        let (lo, hi) = (lo.max(0), hi.min(w as i32));
        if lo >= hi {
            continue;
        }
        spans.sort_unstable();
        if split {
            deep_spans.clear();
            deep_spans.extend(shapes.iter().filter_map(|s| s.inner_span(py, deep)));
            deep_spans.sort_unstable();
        }
        let mut x = lo;
        for &(a, b) in spans.iter().chain(std::iter::once(&(hi, hi))) {
            let (a, b) = (a.clamp(x, hi), b.clamp(x, hi));
            for x in x as usize..a as usize {
                let (cover, inside, outside) = shade(x, y, &under[x * 4..x * 4 + 4]);
                let at = x * 4..x * 4 + 4;
                if let Some(around_row) = around_row.as_deref_mut() {
                    let glass = [inside[0] * cover, inside[1] * cover, inside[2] * cover, cover];
                    row[at.clone()].copy_from_slice(&glass.map(|v| (v * 255.0 + 0.5) as u8));
                    let noise = dither(x, y);
                    around_row[at].copy_from_slice(&outside.map(|v| (v * 255.0 + noise) as u8));
                } else {
                    let keep = 1.0 - cover;
                    let mixed = [inside[0] * cover + outside[0] * keep, inside[1] * cover + outside[1] * keep, inside[2] * cover + outside[2] * keep, cover + outside[3] * keep];
                    let noise = if cover > 0.0 { 0.5 } else { dither(x, y) };
                    row[at].copy_from_slice(&mixed.map(|v| (v * 255.0 + noise) as u8));
                }
            }
            let run = a as usize * 4..b as usize * 4;
            for (px, content) in row[run.clone()].chunks_exact_mut(4).zip(under[run].chunks_exact(4)) {
                px.copy_from_slice(&[content[0], content[1], content[2], 255]);
            }
            if let Some(around_row) = around_row.as_deref_mut() {
                let mut x = a;
                for &(deep_a, deep_b) in deep_spans.iter().chain(std::iter::once(&(b, b))) {
                    let (deep_a, deep_b) = (deep_a.clamp(x, b), deep_b.clamp(x, b));
                    for x in x as usize..deep_a as usize {
                        let noise = dither(x, y);
                        around_row[x * 4..x * 4 + 4].copy_from_slice(&shadow_at(x as f32 + 0.5, py).map(|v| (v * 255.0 + noise) as u8));
                    }
                    for px in around_row[deep_a as usize * 4..deep_b as usize * 4].chunks_exact_mut(4) {
                        px.copy_from_slice(&full_shadow);
                    }
                    x = deep_b;
                }
            }
            x = b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: Blob = Blob { rect: rect(40.0, 40.0, 160.0, 34.0), radius: 17.0 };

    fn filled(w: u32, h: u32, px: [u8; 4]) -> Surface {
        let mut s = Surface::new(w, h);
        for p in s.data_mut().chunks_exact_mut(4) {
            p.copy_from_slice(&px);
        }
        s
    }

    fn render(glass: &Glass, w: u32, h: u32, scale: f32, content_px: [u8; 4]) -> Surface {
        let mut out = Surface::default();
        composite(&filled(w, h, content_px), glass, &mut out, scale);
        assert_eq!((out.width(), out.height()), (w, h));
        out
    }

    /// The same picture as its two layers: (the glass, what is around it).
    fn render_split(glass: &Glass, w: u32, h: u32, scale: f32, content_px: [u8; 4]) -> (Surface, Surface) {
        let (mut out, mut under) = (Surface::default(), Surface::default());
        composite_split(&filled(w, h, content_px), glass, &mut out, &mut under, scale);
        assert_eq!((out.width(), out.height(), under.width(), under.height()), (w, h, w, h));
        (out, under)
    }

    /// The point `t` (0..1, clockwise from top center) along the blob's outline, moved `inset` px inward.
    fn on_outline(b: &Blob, t: f32, inset: f32) -> Vec2 {
        let (r, c) = (b.radius, b.rect.center());
        let (a, bb) = (b.rect.w / 2.0 - r, b.rect.h / 2.0 - r); // half lengths of the straight sides
        let q = FRAC_PI_2 * r;
        // half the top, then corner, side, corner.. back round to the other half of the top
        let lengths = [a, q, 2.0 * bb, q, 2.0 * a, q, 2.0 * bb, q, a];
        let mut s = t.rem_euclid(1.0) * lengths.iter().sum::<f32>();
        let mut run = 0;
        while run < 8 && s > lengths[run] {
            s -= lengths[run];
            run += 1;
        }
        // on a corner: around its center, from the angle (clockwise from "up") where it starts
        let arc = |center: Vec2, start: f32| {
            let angle = start + s / r;
            center + vec2(angle.sin(), -angle.cos()) * (r - inset)
        };
        match run {
            0 => vec2(c.x + s, b.rect.y + inset),
            1 => arc(vec2(c.x + a, c.y - bb), 0.0),
            2 => vec2(b.rect.right() - inset, c.y - bb + s),
            3 => arc(vec2(c.x + a, c.y + bb), FRAC_PI_2),
            4 => vec2(c.x + a - s, b.rect.bottom() - inset),
            5 => arc(vec2(c.x - a, c.y + bb), 2.0 * FRAC_PI_2),
            6 => vec2(b.rect.x + inset, c.y + bb - s),
            7 => arc(vec2(c.x - a, c.y - bb), 3.0 * FRAC_PI_2),
            _ => vec2(c.x - a + s, b.rect.y + inset),
        }
    }

    fn px(s: &Surface, p: Vec2) -> [u8; 4] {
        s.pixel(p.x as u32, p.y as u32)
    }

    #[test]
    fn glass_is_opaque_content_inside_shadow_around_and_nothing_beyond() {
        let blobs = [PILL];
        let glass = Glass::new(&blobs);
        let out = render(&glass, 240, 114, 1.0, [10, 20, 30, 255]);

        assert_eq!(out.pixel(120, 57), [10, 20, 30, 255], "center of the blob is the content, fully covered");
        let below = out.pixel(120, 78); // 4 px under the bottom edge: shadow only
        assert!(below[3] > 0 && below[3] < 255, "shadow below the glass, got {below:?}");
        assert_eq!(&below[..3], &[0, 0, 0], "the shadow is black");

        let bounds = glass.bounds().expect("one blob");
        assert!(bounds.w < 240.0 && bounds.h < 114.0, "bounds must fit the test surface: {bounds:?}");
        let mut drawn_outside = 0;
        for y in 0..114 {
            for x in 0..240 {
                let inside = bounds.contains(vec2(x as f32 + 0.5, y as f32 + 0.5));
                if !inside && out.pixel(x, y) != [0; 4] {
                    drawn_outside += 1;
                }
            }
        }
        assert_eq!(drawn_outside, 0, "nothing may be drawn outside Glass::bounds()");
        assert_eq!(out.pixel(0, 0), [0; 4]);
        // the same holds with a neck and a lit edge: a merge never leaves the box around its blobs
        for gap in [-10.0, 0.0, 6.0, 12.0] {
            let pair = [PILL, Blob { rect: rect(200.0 + gap, 40.0, 34.0, 34.0), radius: 17.0 }];
            let mut merged = Glass::new(&pair);
            merged.edge = Some(EdgeProgress { fraction: 0.8, color: look::AMBER, width: 2.0, start: 0.0 });
            let inside = merged.bounds().unwrap();
            let out = render(&merged, 300, 114, 1.0, [10, 20, 30, 255]);
            let stray = (0..114u32).flat_map(|y| (0..300u32).map(move |x| (x, y)));
            let stray = stray.filter(|&(x, y)| !inside.contains(vec2(x as f32 + 0.5, y as f32 + 0.5)) && out.pixel(x, y) != [0; 4]).count();
            assert_eq!(stray, 0, "gap {gap}: drawn outside the bounds {inside:?}");
        }
        // the bounds are tight: the shadow is still visible 6 px inside them (its last few
        // pixels are too faint for 8 bits)
        let near = |x: f32, y: f32| out.pixel(x as u32, y as u32)[3] > 0;
        assert!(near(120.0, bounds.bottom() - 6.0), "shadow reaches the bottom of the bounds");
        assert!(near(bounds.x + 6.0, 57.0 + glass.shadow.offset.y), "shadow reaches the left of the bounds");
    }

    #[test]
    fn frame_and_origin_place_the_glass_anywhere() {
        // the same pill, far from the origin and off the pixel grid
        let at = vec2(1203.3, -57.6);
        let moved = [Blob { rect: PILL.rect.translate(at), ..PILL }];
        for scale in [1.0f32, 1.25, 2.0] {
            let mut glass = Glass::new(&moved);
            glass.edge = Some(EdgeProgress { fraction: 0.3, color: look::AMBER, width: 2.0, start: 0.0 });
            let frame = glass.frame(scale).expect("one blob");
            let bounds = glass.bounds().unwrap().scale(scale);
            assert!(frame.x as f32 <= bounds.x && frame.y as f32 <= bounds.y, "{frame:?} holds {bounds:?}");
            assert!((frame.x + frame.w) as f32 >= bounds.right() && (frame.y + frame.h) as f32 >= bounds.bottom());
            assert!(frame.w as f32 - bounds.w < 2.0 && frame.h as f32 - bounds.h < 2.0, "and is no larger than needed");

            glass.origin = vec2(frame.x as f32 / scale, frame.y as f32 / scale);
            let out = render(&glass, frame.w as u32, frame.h as u32, scale, [9, 9, 9, 255]);
            // the reference: the blob moved by hand into the frame, no origin
            let local = [Blob { rect: moved[0].rect.translate(vec2(-glass.origin.x, -glass.origin.y)), ..PILL }];
            let reference = render(&Glass { blobs: &local, origin: Vec2::default(), ..glass }, frame.w as u32, frame.h as u32, scale, [9, 9, 9, 255]);
            assert!(out.data() == reference.data(), "scale {scale}: origin and moving the blobs by hand agree");
            let center = (moved[0].rect.center() - glass.origin) * scale;
            assert_eq!(px(&out, center), [9, 9, 9, 255], "scale {scale}: the pill is in the frame");
            assert!(glass.contains(moved[0].rect.center()), "hit-testing stays in blob coordinates");
        }
        assert_eq!(Glass::new(&[]).frame(1.0), None);
    }

    #[test]
    fn transparent_content_shows_black_glass() {
        let blobs = [PILL];
        let glass = Glass::new(&blobs);
        assert_eq!(render(&glass, 240, 114, 1.0, [0, 0, 0, 0]).pixel(120, 57), [0, 0, 0, 255]);
        assert_eq!(render(&glass, 240, 114, 1.0, [128, 64, 0, 128]).pixel(120, 57), [128, 64, 0, 255]);
    }

    #[test]
    fn hairline_is_one_logical_pixel_just_inside_the_edge() {
        let blobs = [PILL];
        let glass = Glass::new(&blobs);
        for scale in [1.0f32, 2.0] {
            let out = render(&glass, (240.0 * scale) as u32, (114.0 * scale) as u32, scale, [0, 0, 0, 255]);
            let x = (120.0 * scale) as u32;
            let top = (40.0 * scale) as u32;
            let lit = (0.12f32 * 255.0).round() as i32;
            for row in 0..scale as u32 {
                let p = out.pixel(x, top + row);
                assert!((p[0] as i32 - lit).abs() <= 1 && p[3] == 255, "scale {scale} row {row}: {p:?}");
            }
            assert_eq!(out.pixel(x, top + scale as u32), [0, 0, 0, 255], "scale {scale}: below the hairline is plain glass");
            assert_eq!(&out.pixel(x, top - 1)[..3], &[0, 0, 0], "scale {scale}: nothing lit outside the glass");
            // no gaps: around the whole outline there is a clearly lit pixel within one pixel
            // of the point half a logical pixel inside the edge
            let gaps = (0..500)
                .filter(|i| {
                    let p = on_outline(&PILL, *i as f32 / 500.0, 0.5) * scale;
                    let near = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)));
                    let brightest = near.map(|(dx, dy)| out.pixel((p.x as i32 + dx) as u32, (p.y as i32 + dy) as u32)[0]);
                    brightest.max().unwrap_or(0) < 18
                })
                .count();
            assert_eq!(gaps, 0, "scale {scale}: hairline has gaps");
        }
    }

    #[test]
    fn edge_progress_lights_the_right_fraction_clockwise_from_top_center() {
        let blobs = [PILL];
        const N: usize = 1000;
        for fraction in [0.0f32, 0.1, 0.5, 0.9, 1.0] {
            let mut glass = Glass::new(&blobs);
            glass.edge = Some(EdgeProgress { fraction, color: look::SKY, width: 2.0, start: 0.0 });
            let out = render(&glass, 240, 114, 1.0, [0, 0, 0, 255]);
            // Sky is #4CC2FF, so lit pixels have a strong blue channel; the bare hairline is 31.
            let is_lit = |t: f32| px(&out, on_outline(&PILL, t, 1.0))[2] > 120;
            let lit = (0..N).filter(|i| is_lit((*i as f32 + 0.5) / N as f32)).count();
            let got = lit as f32 / N as f32;
            assert!((got - fraction).abs() < 0.015, "fraction {fraction}: {got} of the outline is lit");
            if fraction > 0.0 && fraction < 1.0 {
                assert!(is_lit(fraction * 0.5), "fraction {fraction}: the lit part starts at top center, clockwise");
                assert!(!is_lit(fraction + (1.0 - fraction) * 0.5), "fraction {fraction}: the rest stays dark");
            }
        }
    }

    #[test]
    fn edge_progress_can_start_anywhere_and_wraps_past_top_center() {
        let blobs = [PILL];
        let mut glass = Glass::new(&blobs);
        // a fifth of the outline, from 90% round to 10% past top center
        glass.edge = Some(EdgeProgress { fraction: 0.2, color: look::SKY, width: 2.0, start: 0.9 });
        let out = render(&glass, 240, 114, 1.0, [0, 0, 0, 255]);
        let is_lit = |t: f32| px(&out, on_outline(&PILL, t, 1.0))[2] > 120;
        assert!(is_lit(0.93) && is_lit(0.99) && is_lit(0.01) && is_lit(0.07), "lit from 0.9 to 0.1");
        assert!(!is_lit(0.15) && !is_lit(0.5) && !is_lit(0.85), "dark elsewhere");
        const N: usize = 1000;
        let lit = (0..N).filter(|i| is_lit((*i as f32 + 0.5) / N as f32)).count();
        assert!((lit as f32 / N as f32 - 0.2).abs() < 0.015, "{lit} of {N} samples lit");
        // a start beyond one turn, or negative, is the same place on the outline
        for start in [1.9, -0.1] {
            glass.edge = Some(EdgeProgress { fraction: 0.2, color: look::SKY, width: 2.0, start });
            let same = render(&glass, 240, 114, 1.0, [0, 0, 0, 255]);
            let worst = same.data().iter().zip(out.data()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 1, "start {start}: differs by {worst}");
        }
    }

    #[test]
    fn edge_progress_head_is_brighter_than_its_tail() {
        let blobs = [PILL];
        let mut glass = Glass::new(&blobs);
        glass.edge = Some(EdgeProgress { fraction: 0.5, color: look::SKY, width: 2.0, start: 0.0 });
        let out = render(&glass, 240, 114, 1.0, [0, 0, 0, 255]);
        let sum = |t: f32| px(&out, on_outline(&PILL, t, 1.0)).iter().take(3).map(|&c| c as u32).sum::<u32>();
        assert!(sum(0.495) > sum(0.25) + 30, "head {} vs tail {}", sum(0.495), sum(0.25));
    }

    #[test]
    fn contains_agrees_with_what_is_drawn() {
        let blobs = [PILL, Blob { rect: rect(206.0, 40.0, 34.0, 34.0), radius: 17.0 }];
        let glass = Glass::new(&blobs);
        let out = render(&glass, 280, 114, 1.0, [0, 0, 0, 255]);
        let mut mismatches = 0;
        for y in 0..114 {
            for x in 0..280 {
                let a = out.pixel(x, y)[3];
                let hit = glass.contains(vec2(x as f32 + 0.5, y as f32 + 0.5));
                // only judge pixels that are clearly in or clearly out (the shadow is translucent but never opaque)
                if (a == 255 && !hit) || (a < 100 && hit) {
                    mismatches += 1;
                }
            }
        }
        assert_eq!(mismatches, 0);
        assert!(glass.contains(vec2(120.0, 57.0)) && !glass.contains(vec2(5.0, 5.0)));
    }

    #[test]
    fn close_blobs_grow_a_neck_and_distant_or_unmerged_ones_do_not() {
        let pair = |gap: f32| [PILL, Blob { rect: rect(200.0 + gap, 40.0, 34.0, 34.0), radius: 17.0 }];
        let mid = |gap: f32| vec2(200.0 + gap / 2.0, 57.0);

        let close = pair(8.0);
        let mut glass = Glass::new(&close);
        glass.merge = 28.0;
        assert!(glass.contains(mid(8.0)), "an 8 px gap is bridged");
        let out = render(&glass, 300, 114, 1.0, [0, 0, 0, 255]);
        assert_eq!(px(&out, mid(8.0))[3], 255, "and the bridge is drawn");
        assert!(!glass.contains(vec2(204.0, 42.0)), "the neck is narrower than the blobs");

        glass.merge = 0.0;
        assert!(!glass.contains(mid(8.0)), "no merge, no bridge");

        let far = pair(40.0);
        glass = Glass::new(&far);
        glass.merge = 28.0;
        assert!(!glass.contains(mid(40.0)), "a 40 px gap stays open");
    }

    #[test]
    fn a_blob_inside_another_changes_nothing_and_merges_more_as_it_leaves() {
        let alone = [PILL];
        let reference = render(&Glass::new(&alone), 240, 114, 1.0, [0, 0, 0, 255]);
        // one exactly on the pill's right cap (where a bubble starts out), one in its middle
        for inner in [rect(166.0, 40.0, 34.0, 34.0), rect(100.0, 42.0, 30.0, 30.0)] {
            let both = [PILL, Blob { rect: inner, radius: 17.0 }];
            let out = render(&Glass::new(&both), 240, 114, 1.0, [0, 0, 0, 255]);
            let worst = out.data().iter().zip(reference.data()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 1, "a blob at {inner:?} inside the pill changed the picture by {worst}");
        }
        // 2 px out, the end of the pill has barely begun to swell
        let leaving = [PILL, Blob { rect: rect(168.0, 40.0, 34.0, 34.0), radius: 17.0 }];
        assert!(!Glass::new(&leaving).contains(vec2(183.0, 36.5)), "no sudden bulge");
        // most of the way out, the crease between the two is filled in
        let out_there = [PILL, Blob { rect: rect(190.0, 40.0, 34.0, 34.0), radius: 17.0 }];
        assert!(Glass::new(&out_there).contains(vec2(195.0, 43.0)), "liquid fillet in the crease");
        let mut hard = Glass::new(&out_there);
        hard.merge = 0.0;
        assert!(!hard.contains(vec2(195.0, 43.0)), "(which is there because of the merge)");
    }

    #[test]
    fn a_bubble_leaving_the_pill_never_makes_it_taller() {
        // (a plain smooth minimum swells where two shapes overlap)
        let mut gap = -34.0;
        while gap <= 30.0 {
            let blobs = [PILL, Blob { rect: rect(200.0 + gap, 40.0, 34.0, 34.0), radius: 17.0 }];
            let glass = Glass::new(&blobs);
            let mut x = 30.0;
            while x < 280.0 {
                assert!(!glass.contains(vec2(x, 39.0)) && !glass.contains(vec2(x, 75.0)), "gap {gap}: bulge at x {x}");
                x += 1.0;
            }
            // and the liquid is still there: once the two have parted a little a neck joins
            // them, and it has a waist once they are 6 px apart
            if (2.0..=10.0).contains(&gap) {
                assert!(glass.contains(vec2(200.0 + gap / 2.0, 57.0)), "gap {gap}: neck");
                assert!(gap < 6.0 || !glass.contains(vec2(200.0 + gap / 2.0, 43.0)), "gap {gap}: with a waist");
            }
            gap += 2.0;
        }
    }

    #[test]
    fn degenerate_input_is_harmless() {
        let mut out = Surface::default();
        composite(&Surface::new(20, 20), &Glass::new(&[]), &mut out, 1.0);
        assert!(out.data().iter().all(|&b| b == 0));
        let weird = [
            Blob { rect: rect(5.0, 5.0, 0.0, 0.0), radius: 10.0 },
            Blob { rect: rect(5.0, 5.0, -4.0, 8.0), radius: f32::NAN },
            Blob { rect: rect(2.0, 2.0, 10.0, 10.0), radius: 500.0 },
        ];
        let mut glass = Glass::new(&weird);
        glass.edge = Some(EdgeProgress { fraction: 7.0, color: look::MINT, width: 0.0, start: 0.0 });
        composite(&Surface::new(20, 20), &glass, &mut out, 1.5);
        composite(&Surface::new(0, 0), &glass, &mut out, 1.0);
        composite(&Surface::new(20, 20), &glass, &mut out, 0.0);
        let vast = [Blob { rect: rect(-1e30, -1e30, 2e30, 2e30), radius: 5.0 }];
        let frame = Glass::new(&vast).frame(2.0).unwrap();
        assert!(frame.w > 0 && frame.h > 0, "{frame:?}");
        assert!(Glass::new(&vast).contains(vec2(0.0, 0.0)));
        composite(&Surface::new(20, 20), &Glass::new(&vast), &mut out, 1.0);
        assert_eq!(out.pixel(10, 10), [0, 0, 0, 255], "inside a vast blob everything is glass");
    }

    #[test]
    fn split_layers_stack_to_the_single_picture() {
        // a pill with a bubble on a neck and a lit edge: every kind of pixel there is
        let blobs = [PILL, Blob { rect: rect(206.0, 40.0, 34.0, 34.0), radius: 17.0 }];
        let mut glass = Glass::new(&blobs);
        glass.edge = Some(EdgeProgress { fraction: 0.7, color: look::SKY, width: 2.0, start: 0.0 });
        for scale in [1.0f32, 1.5] {
            let (w, h) = ((280.0 * scale) as u32, (114.0 * scale) as u32);
            let whole = render(&glass, w, h, scale, [40, 80, 120, 255]);
            let (top, under) = render_split(&glass, w, h, scale, [40, 80, 120, 255]);
            let mut worst = 0;
            for ((t, u), one) in top.data().chunks_exact(4).zip(under.data().chunks_exact(4)).zip(whole.data().chunks_exact(4)) {
                for i in 0..4 {
                    // the glass layer over the layer under it
                    let stacked = t[i] as u32 + (u[i] as u32 * (255 - t[3] as u32) + 127) / 255;
                    worst = worst.max(stacked.abs_diff(one[i] as u32));
                }
            }
            assert!(worst <= 2, "scale {scale}: the stacked layers differ from the single picture by {worst}");
        }
    }

    #[test]
    fn split_keeps_the_glass_layer_to_the_glass() {
        let blobs = [PILL];
        let mut glass = Glass::new(&blobs);
        glass.edge = Some(EdgeProgress { fraction: 1.0, color: look::SKY, width: 2.0, start: 0.0 });
        let (top, under) = render_split(&glass, 240, 114, 1.0, [10, 20, 30, 255]);
        assert_eq!(top.pixel(120, 57), [10, 20, 30, 255], "the content is on the glass layer");
        assert_eq!(top.pixel(120, 78), [0; 4], "4 px below the glass: no shadow on the glass layer");
        assert!(under.pixel(120, 78)[3] > 0, "it is on the layer under it");
        // A window takes the mouse wherever it has any alpha: the glass layer must have
        // none beyond the antialiased edge of the glass.
        let near = [vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(-1.0, 0.0), vec2(0.0, 1.0), vec2(0.0, -1.0)];
        let mut stray = 0;
        for y in 0..114u32 {
            for x in 0..240u32 {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
                if top.pixel(x, y)[3] > 0 && !near.iter().any(|&d| glass.contains(p + d)) {
                    stray += 1;
                }
            }
        }
        assert_eq!(stray, 0, "glass layer pixels away from the glass");
        // the glow that the lit edge throws outward is light on the desktop: it goes under
        let above = under.pixel(120, 38); // 1.5 px above the top edge
        assert!(above[3] > 0 && above[2] > above[0] + 8, "sky glow just outside the glass, got {above:?}");
        let premultiplied = |s: &Surface| s.data().chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        assert!(premultiplied(&top) && premultiplied(&under));
    }

    #[test]
    fn split_shadow_is_whole_beneath_the_glass() {
        // The two pictures go to two windows, which are not updated in the same instant:
        // where the glass is not yet (or no longer), there must be shadow, not a hole.
        let blobs = [PILL];
        let glass = Glass::new(&blobs);
        let (_, under) = render_split(&glass, 240, 114, 1.0, [10, 20, 30, 255]);
        let center = under.pixel(120, 60); // the middle of the shadow, 3 px below the pill's
        assert!((126..=129).contains(&center[3]) && center[..3] == [0, 0, 0], "full strength (black at 50%) in the middle, got {center:?}");
        for y in 0..114u32 {
            for x in 0..240u32 {
                let a = under.pixel(x, y)[3];
                assert!(a >= 30 || !glass.contains(vec2(x as f32 + 0.5, y as f32 + 0.5)), "hole in the shadow at {x},{y}: alpha {a}");
            }
        }
        // and it is one soft shape: no step where the glass begins
        let column: Vec<i32> = (20..=60).map(|y| under.pixel(120, y)[3] as i32).collect();
        let steps = column.windows(2).map(|w| w[1] - w[0]);
        assert!(steps.clone().all(|d| (-1..=9).contains(&d)), "alpha down the middle: {column:?}");
    }

    /// Blobs come from springs and layout math: whatever they are, the glass must not panic.
    #[test]
    fn any_glass_is_survivable() {
        const VALUES: [f32; 16] = [0.0, 0.4, -0.4, 1.0, 9.5, 17.0, 34.0, -34.0, 60.0, 700.0, -3e9, 1e30, -1e30, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        let mut seed = 0x9e37_79b9u32;
        let mut v = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            VALUES[(seed >> 24) as usize % VALUES.len()]
        };
        let content = filled(64, 48, [30, 30, 30, 255]);
        let (mut out, mut under) = (Surface::default(), Surface::default());
        for round in 0..6000 {
            let blobs: Vec<Blob> = (0..round % 4).map(|_| Blob { rect: rect(v(), v(), v(), v()), radius: v() }).collect();
            let glass = Glass {
                blobs: &blobs,
                origin: vec2(v(), v()),
                merge: v(),
                shadow: Shadow { color: Color::rgba(v(), v(), v(), v()), blur: v(), offset: vec2(v(), v()) },
                hairline: Color::rgba(v(), v(), v(), v()),
                edge: (round % 3 > 0).then(|| EdgeProgress { fraction: v(), color: Color::rgba(v(), v(), v(), v()), width: v(), start: v() }),
            };
            let scale = if round % 5 == 0 { v() } else { 1.25 };
            composite(&content, &glass, &mut out, scale);
            assert!(out.data().chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "round {round}: not premultiplied");
            if round % 2 == 0 {
                composite_split(&content, &glass, &mut out, &mut under, scale);
                let both = out.data().chunks_exact(4).chain(under.data().chunks_exact(4));
                assert!(both.into_iter().all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "round {round}: split not premultiplied");
            }
            glass.contains(vec2(v(), v()));
            glass.bounds();
            glass.frame(v());
        }
    }

    /// The budget: a 400x200 panel at scale 1 in under 2 ms. Only meaningful optimized.
    #[test]
    #[cfg(not(debug_assertions))]
    fn panel_composites_in_under_2ms() {
        let blobs = [Blob { rect: rect(20.0, 20.0, 400.0, 200.0), radius: 30.0 }];
        let mut glass = Glass::new(&blobs);
        glass.edge = Some(EdgeProgress { fraction: 0.6, color: look::SKY, width: 2.0, start: 0.0 });
        let content = filled(440, 240, [20, 20, 20, 255]);
        let mut out = Surface::default();
        let best = (0..40)
            .map(|_| {
                let t = std::time::Instant::now();
                composite(&content, &glass, &mut out, 1.0);
                t.elapsed()
            })
            .min()
            .unwrap();
        assert!(best.as_micros() < 2000, "composite took {best:?}");
    }
}

//! Drawing: canvas, text, icons, and the distance-field glass compositor.
//!
//! Everything the island shows is drawn with this module, in two steps per frame:
//!
//! 1. Draw the **content** (text, icons, images, shapes) flat into a [`Surface`] with a
//!    [`Canvas`]. Nothing here knows about the island's shape.
//! 2. [`composite`] shapes it: content shows inside the [`Glass`] (one or more rounded
//!    [`Blob`]s, joined by liquid necks when they are close), on true black; the edge is
//!    antialiased and gets the hairline and, if asked, edge progress; the shadow goes
//!    around it.
//!
//! # Units
//!
//! - Positions and sizes are **logical pixels**: `f32`, y grows downward. One logical
//!   pixel is `scale` physical pixels (1.0 on a 100% display). Font sizes, line widths
//!   and radii are logical too.
//! - A canvas and a glass share one logical space. `origin` (on both) is the logical
//!   point at the top-left corner of the surface, so the surface can be a window onto
//!   any part of that space.
//! - Colors are [`Color`]: straight alpha, 0..=1. Surfaces hold premultiplied RGBA8,
//!   like [`Image`] and `app::Frame`.
//! - Shapes are drawn exactly where asked. Use whole logical pixels for edges that should
//!   be sharp at 1x. Text baselines, icons and clip edges are snapped to whole physical
//!   pixels for you.
//!
//! # One frame, start to finish
//!
//! ```
//! use isle_core::geom::{rect, vec2};
//! use isle_core::gfx::{composite, look, Align, Blob, Canvas, EdgeProgress, Gfx, Glass, Icon, Surface, TextStyle, Weight};
//!
//! let mut gfx = Gfx::new(); // once, at startup
//! let (mut content, mut out) = (Surface::default(), Surface::default()); // kept between frames
//! let scale = 1.0;
//!
//! // The collapsed pill, anywhere in logical space, 60% through a download.
//! let pill = rect(1200.0, 7.0, 160.0, look::PILL_HEIGHT);
//! let blobs = [Blob { rect: pill, radius: pill.h / 2.0 }];
//! let mut glass = Glass::new(&blobs);
//! glass.edge = Some(EdgeProgress { fraction: 0.6, color: look::SKY, width: 2.0, start: 0.0 });
//!
//! // The frame is the physical-pixel box that holds the glass and its shadow.
//! let frame = glass.frame(scale).unwrap();
//! glass.origin = vec2(frame.x as f32 / scale, frame.y as f32 / scale);
//! content.resize(frame.w as u32, frame.h as u32);
//! content.clear();
//!
//! // 1. Content, in the same coordinates as the blobs.
//! let mut c = Canvas::new(&mut gfx, &mut content, scale).with_origin(glass.origin);
//! c.icon(Icon::Download, rect(pill.x + 10.0, pill.y + 9.0, 16.0, 16.0), look::SKY);
//! let label = TextStyle::new(13.5, Weight::Semibold, look::INK);
//! c.text_in("60%", pill.inset_xy(12.0, 0.0), Align::Right, &label);
//!
//! // 2. Glass. `out.data()` is now the frame; its top-left corner belongs at physical
//! //    (frame.x, frame.y), counted from wherever logical (0, 0) is on the monitor.
//! composite(&content, &glass, &mut out, scale);
//! assert_eq!((out.width(), out.height()), (frame.w as u32, frame.h as u32));
//! assert!(glass.contains(pill.center())); // hit-testing, in logical pixels
//! ```
//!
//! # What there is
//!
//! | For | Use |
//! |---|---|
//! | Long-lived resources (fonts, caches). One per app, `Send`. | [`Gfx::new`] |
//! | A pixel buffer. Keep and `resize` it; shrinking does not reallocate. | [`Surface`] |
//! | Rectangles, rounded rectangles, pills, circles | [`Canvas::fill_rect`], [`fill_rrect`](Canvas::fill_rrect), [`stroke_rrect`](Canvas::stroke_rrect), [`fill_circle`](Canvas::fill_circle) |
//! | Progress rings, lines, any path | [`Canvas::ring`], [`line`](Canvas::line), [`fill_path`](Canvas::fill_path), [`stroke_path`](Canvas::stroke_path) with [`PathBuilder`] |
//! | A gradient instead of a color | [`Brush::Vertical`], [`Brush::Horizontal`] wherever a fill takes a color |
//! | Cover art and other bitmaps (cover-fit, rounded, faded) | [`Canvas::image`]; its tint: [`accent_from_image`] |
//! | Icons | [`Canvas::icon`] with an [`Icon`]; [`Icon::from_name`] for names from outside |
//! | Text | [`Canvas::text_in`] (one line in a box, ellipsis), [`text_wrapped`](Canvas::text_wrapped), [`text`](Canvas::text) (at a baseline); sizes from [`Gfx::measure`], [`measure_wrapped`](Gfx::measure_wrapped) |
//! | Cutting drawing to a box (scroll areas, marquees) | [`Canvas::push_clip`], [`pop_clip`](Canvas::pop_clip) |
//! | Cross-fades: a group drawn as one, faded and scaled about its center | [`Canvas::layer`] |
//! | The island's shape, shadow, hairline, edge progress, hit test, frame size | [`Glass`], [`composite`], [`Glass::contains`], [`Glass::frame`] |
//! | The same as two pictures, so that the shadow can sit in a window of its own | [`composite_split`] |
//! | The design's colors, sizes and radii | [`look`] |
//! | Looking at output | [`Gfx::contact_sheet`], [`Surface::save_png`] |
//!
//! # Text
//!
//! The UI font is the first of Segoe UI Variable, Segoe UI, Inter, then a common sans
//! ([`Gfx::family`] tells which). Characters it lacks (CJK, emoji, Arabic, Hebrew..) come
//! from other system fonts. A [`Weight`] the family does not have falls to its nearest.
//! Chinese characters get the font of the system's language if that is Chinese, Japanese
//! or Korean, and the Japanese font otherwise, as Windows does.
//!
//! - A [`TextStyle`] is size, weight, color and `tabular` (digits of equal width, on by
//!   default). The line box is [`TextStyle::line_height`] tall: 1.3 x size, rounded.
//! - Measuring does not depend on the scale and is in logical pixels.
//! - [`Canvas::text_in`] centers the capitals vertically in its box, so text, numbers and
//!   icons in a row line up when their boxes share a center.
//! - All text is one paragraph: line breaks and tabs in the string count as spaces.
//! - Shaped text is cached by (string, size, weight, tabular, width limit), so drawing
//!   the same strings every frame costs only the glyph blits. Color is not part of the
//!   key: fading text is free.
//! - Glyph coverage is strengthened to match how Windows draws light text on dark, so
//!   text is meant for dark glass. Glyphs are rasterized per physical size: to scale text
//!   smoothly for a moment, scale a [`Canvas::layer`] rather than the font size.
//!
//! # Glass
//!
//! [`Glass::new`] gives the design's look; set fields to change it. The order of the blobs
//! matters: edge progress lights the first one's outline (clockwise from top center), and
//! each later blob merges into the ones before it.
//!
//! `merge` is the reach of the liquid join: two blobs closer than half of it are bridged
//! by a neck, which thins and breaks as they part. A blob lying inside an earlier one
//! changes nothing, and the join never swells past the rounded box around the blobs it
//! joins. So a bubble can start inside the pill's end and slide out: the pill stretches,
//! grows a waist, and lets go.
//!
//! Inside the glass `composite` copies whole runs of pixels; only the band around the
//! outline is computed per pixel, so its cost follows the perimeter, not the area.
//!
//! A window takes the mouse wherever its picture has any alpha, and the shadow reaches
//! well past the glass. [`composite_split`] therefore writes two pictures of the same
//! size and origin: the glass alone (nothing beyond its antialiased edge) for the window
//! that takes input, and the rest (the whole shadow, and the glow edge progress throws
//! outward) for a click-through window beneath. Shown one over the other they are the
//! picture `composite` makes.
//!
//! # Cost
//!
//! Optimized build on two slow cores (the reference PC is faster): compositing a
//! 400 x 200 panel takes about 0.7 ms (1.1 ms with edge progress, 1.4 ms with that as two
//! pictures: the shadow is then also drawn beneath the glass) and drawing a media
//! panel's content about 0.25 ms once caches are warm. A faded [`Canvas::layer`] costs
//! about 5 ns per pixel of its bounds and a scaled one about 12, on top of what is drawn
//! in it (it is painted separately, then blended): keep layer bounds tight. A fully
//! opaque, unscaled layer is free. The first time an image is drawn at a much smaller
//! size it is filtered down once (about 2 ns per source pixel), so hand over covers
//! already scaled to a few hundred pixels.

mod canvas;
mod glass;
mod icons;
mod surface;
mod text;

pub use canvas::{Align, Brush, Canvas};
pub use glass::{composite, composite_split, Blob, EdgeProgress, Glass, Shadow};
pub use icons::Icon;
pub use surface::Surface;
pub use text::{TextStyle, Weight};
pub use tiny_skia::{Path, PathBuilder};

use crate::color::Color;
use crate::geom::{rect, vec2, Size};
use crate::image::Image;

/// The values of "Look" in `docs/DESIGN.md`, verbatim.
pub mod look {
    use crate::color::Color;

    pub const GLASS: Color = Color::BLACK;
    /// Primary text.
    pub const INK: Color = Color::hex(0xF5F5F7);
    /// Secondary text.
    pub const MUTE: Color = Color::hex(0x9A9AA2);
    /// Signal: time.
    pub const AMBER: Color = Color::hex(0xFFB020);
    /// Signal: live sensor, success.
    pub const MINT: Color = Color::hex(0x3DDC97);
    /// Signal: progress.
    pub const SKY: Color = Color::hex(0x4CC2FF);
    /// Signal: muted, failed.
    pub const CORAL: Color = Color::hex(0xFF5A5F);
    /// Signal: media when the cover gives no color.
    pub const VIOLET: Color = Color::hex(0xB18CFF);
    /// The one-pixel inner edge of the glass: white at 12%.
    pub const HAIRLINE: Color = Color::WHITE.with_alpha(0.12);
    /// Fill of interactive tiles: white at 7%.
    pub const TILE: Color = Color::WHITE.with_alpha(0.07);
    /// Type sizes at 1x.
    pub const SIZES: [f32; 6] = [11.0, 12.5, 13.5, 15.0, 20.0, 34.0];
    /// Height of the collapsed pill.
    pub const PILL_HEIGHT: f32 = 34.0;
    /// Corner radius of panels, and of the controls inside them (large, small).
    pub const PANEL_RADIUS: f32 = 30.0;
    pub const CONTROL_RADIUS: f32 = 16.0;
    pub const CONTROL_RADIUS_SMALL: f32 = 10.0;
}

/// Long-lived drawing resources: fonts, shaped text, glyphs, icons, scaled images.
/// Create one and keep it for the life of the app. It is `Send`, so it can be made on
/// one thread and used on another.
pub struct Gfx {
    pub(crate) text: text::TextSystem,
    pub(crate) icons: icons::IconCache,
    pub(crate) mips: canvas::Mips,
    /// Surfaces that layers draw into, kept so that a fade does not allocate every frame.
    pub(crate) spare: Vec<Surface>,
    /// A layer was drawn since the last [`end_frame`](Self::end_frame).
    pub(crate) layered: bool,
}

impl Gfx {
    /// Reads the list of system fonts and picks the UI family. On the reference PC this took
    /// 79 ms the first time and 6 ms after that; fonts themselves load when first used.
    pub fn new() -> Gfx {
        Gfx { text: text::TextSystem::new(), icons: icons::IconCache::default(), mips: canvas::Mips::default(), spare: Vec::new(), layered: false }
    }

    /// Once a frame needed no layer, the fade that did is over, and what it drew into goes.
    pub(crate) fn end_frame(&mut self) {
        if !std::mem::take(&mut self.layered) {
            self.spare = Vec::new();
        }
    }

    /// The UI font family in use.
    pub fn family(&self) -> &str {
        self.text.family()
    }

    /// Size of `text` on one line, in logical pixels: (advance width, line height).
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> Size {
        self.text.layout(text, style, None, 1).size
    }

    /// Size of `text` wrapped to `max_width` and cut to `max_lines` lines:
    /// (widest line, lines x line height).
    pub fn measure_wrapped(&mut self, text: &str, style: &TextStyle, max_width: f32, max_lines: usize) -> Size {
        self.text.fit(text, style, max_width, max_lines).size
    }

    /// Lays frames out in a grid to look at: each sits 1:1 on a mock desktop that is
    /// light on the left half and dark on the right, with its label underneath.
    pub fn contact_sheet(&mut self, frames: &[(String, &Surface)], columns: usize) -> Surface {
        const GAP: u32 = 8; // between cells
        const PAD: u32 = 16; // desktop around the largest frame
        const LABEL: u32 = 24;
        let columns = columns.clamp(1, frames.len().max(1)) as u32;
        let rows = (frames.len() as u32).div_ceil(columns);
        let wide = frames.iter().map(|(_, f)| f.width()).max().unwrap_or(0) + 2 * PAD;
        let tall = frames.iter().map(|(_, f)| f.height()).max().unwrap_or(0) + 2 * PAD;
        let mut sheet = Surface::default();
        if frames.is_empty() {
            return sheet;
        }
        sheet.resize(GAP + columns * (wide + GAP), GAP + rows * (tall + LABEL + GAP));
        let style = TextStyle::new(12.0, Weight::Regular, look::MUTE);
        let mut canvas = Canvas::new(self, &mut sheet, 1.0);
        canvas.fill_rect(rect(0.0, 0.0, 1e5, 1e5), Color::hex(0x0E0F11));
        for (i, (label, frame)) in frames.iter().enumerate() {
            let (col, row) = (i as u32 % columns, i as u32 / columns);
            let desk = rect((GAP + col * (wide + GAP)) as f32, (GAP + row * (tall + LABEL + GAP)) as f32, wide as f32, tall as f32);
            let (light, dark) = desk.split_left((wide / 2) as f32);
            canvas.fill_rect(light, Color::hex(0xE6E9EE));
            canvas.fill_rect(dark, Color::hex(0x202020));
            let at = desk.center() - vec2((frame.width() / 2) as f32, (frame.height() / 2) as f32);
            canvas.surface(frame, at);
            canvas.text_in(label, rect(desk.x + 2.0, desk.bottom(), desk.w - 4.0, LABEL as f32), Align::Left, &style);
        }
        sheet
    }
}

impl Default for Gfx {
    fn default() -> Gfx {
        Gfx::new()
    }
}

/// A vivid color that represents `image`, for tinting the island to cover art.
/// Never near-black or near-white; [`look::VIOLET`] when the image has no color to offer.
pub fn accent_from_image(image: &Image) -> Color {
    // Pixels vote for their hue, weighted by how colorful they are, so a small vivid
    // patch beats a large dull one and gray does not vote at all.
    const BINS: usize = 24;
    let mut bins = [[0.0f32; 4]; BINS]; // weight, then weighted r, g, b
    // about 4000 samples; an odd stride so they do not line up in columns
    let stride = (image.rgba.len() / 4 / 4096).max(1) | 1;
    let mut samples = 0.0;
    for px in image.rgba.chunks_exact(4).step_by(stride) {
        samples += 1.0;
        if px[3] < 128 {
            continue;
        }
        let rgb = [0, 1, 2].map(|i| (px[i] as f32 / px[3] as f32).min(1.0));
        let (hue, s, v) = to_hsv(rgb);
        if s < 0.2 || v < 0.15 {
            continue;
        }
        let (weight, bin) = (s * v, &mut bins[(hue / 6.0 * BINS as f32) as usize % BINS]);
        bin[0] += weight;
        for i in 0..3 {
            bin[i + 1] += rgb[i] * weight;
        }
    }
    // the winning bin together with its neighbors, so a hue on a bin border is not split
    let around = |i: usize| [(i + BINS - 1) % BINS, i, (i + 1) % BINS];
    let score = |i: usize| around(i).iter().map(|&j| bins[j][0]).sum::<f32>();
    let best = (0..BINS).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap_or(0);
    // less than 1% of the picture in color is not a color scheme
    if score(best) < samples * 0.01 {
        return look::VIOLET;
    }
    let mean = [1, 2, 3].map(|c| around(best).iter().map(|&j| bins[j][c]).sum::<f32>() / score(best));
    // Keep the hue; move saturation and brightness into the range of the design's signal
    // colors so it reads as a light on black glass.
    let (hue, s, v) = to_hsv(mean);
    let [r, g, b] = from_hsv(hue, s.clamp(0.45, 0.85), v.clamp(0.86, 1.0));
    Color::rgb(r, g, b)
}

/// RGB (0..=1) to hue (0..6), saturation and value.
fn to_hsv([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let hue = if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (hue, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn from_hsv(hue: f32, s: f32, v: f32) -> [f32; 3] {
    // each channel is a shifted copy of the same trapezoid wave over the hue circle
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + hue).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{rect, Rect};

    /// A cross-fade draws what goes and what comes one after the other, in every frame.
    #[test]
    fn a_fade_between_a_small_and_a_large_picture_reuses_one_buffer_and_then_lets_it_go() {
        let mut gfx = Gfx::new();
        let mut surface = Surface::new(800, 600);
        let mut frame = |gfx: &mut Gfx, fades: &[Rect]| {
            let mut canvas = Canvas::new(gfx, &mut surface, 1.0);
            for &area in fades {
                canvas.layer(area, 0.5, 1.0, |c| c.fill_rect(area, Color::WHITE));
            }
            gfx.end_frame();
        };
        let (small, large) = (rect(0.0, 0.0, 200.0, 36.0), rect(0.0, 0.0, 800.0, 600.0));
        frame(&mut gfx, &[small, large]);
        let buffer = |gfx: &Gfx| gfx.spare.iter().map(|s| (s.data().as_ptr(), s.held())).collect::<Vec<_>>();
        let first = buffer(&gfx);
        assert_eq!(first.len(), 1);
        for _ in 0..5 {
            frame(&mut gfx, &[small, large]);
            assert_eq!(buffer(&gfx), first, "no new buffer while it fades");
        }
        frame(&mut gfx, &[]);
        assert!(gfx.spare.is_empty(), "the fade is over");
    }

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> Image {
        let px = [rgb[0], rgb[1], rgb[2], 255];
        Image::new(w, h, px.iter().copied().cycle().take((w * h * 4) as usize).collect()).unwrap()
    }

    fn hsv(c: Color) -> (f32, f32, f32) {
        let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == c.r {
            60.0 * ((c.g - c.b) / d).rem_euclid(6.0)
        } else if max == c.g {
            60.0 * ((c.b - c.r) / d + 2.0)
        } else {
            60.0 * ((c.r - c.g) / d + 4.0)
        };
        (h, if max == 0.0 { 0.0 } else { d / max }, max)
    }

    fn hue_distance(a: f32, b: f32) -> f32 {
        let d = (a - b).abs() % 360.0;
        d.min(360.0 - d)
    }

    #[test]
    fn gfx_can_move_between_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<Gfx>();
    }

    #[test]
    fn accent_keeps_the_hue_and_is_always_vivid() {
        for (rgb, hue) in [([200u8, 20, 30], 357.0f32), ([20, 60, 200], 227.0), ([30, 160, 60], 134.0), ([230, 180, 20], 46.0)] {
            let c = accent_from_image(&solid(64, 64, rgb));
            let (h, s, v) = hsv(c);
            assert!(hue_distance(h, hue) < 12.0, "{rgb:?}: hue {h} vs {hue}");
            assert!(s >= 0.4 && v >= 0.8 && c.a == 1.0, "{rgb:?}: not vivid: {c:?}");
        }
    }

    #[test]
    fn accent_lifts_dark_and_tames_neon_colors() {
        let navy = accent_from_image(&solid(32, 32, [10, 14, 70]));
        let (h, s, v) = hsv(navy);
        assert!(hue_distance(h, 236.0) < 15.0 && v >= 0.8 && s >= 0.4, "navy became {navy:?}");
        let neon = accent_from_image(&solid(32, 32, [0, 255, 0]));
        let (_, s, _) = hsv(neon);
        assert!(s <= 0.9, "pure green is softened: {neon:?}");
    }

    #[test]
    fn accent_falls_back_to_violet_without_color() {
        for rgb in [[0u8, 0, 0], [255, 255, 255], [128, 128, 128], [40, 38, 39], [250, 248, 246]] {
            assert_eq!(accent_from_image(&solid(48, 48, rgb)), look::VIOLET, "{rgb:?}");
        }
        let clear = Image::new(8, 8, vec![0; 8 * 8 * 4]).unwrap();
        assert_eq!(accent_from_image(&clear), look::VIOLET);
    }

    #[test]
    fn accent_picks_the_dominant_color_not_the_average() {
        // three quarters teal, one quarter red: the average would be a muddy gray-brown
        let mut rgba = Vec::new();
        for y in 0..64 {
            for _ in 0..64 {
                rgba.extend_from_slice(if y < 48 { &[20, 150, 140, 255] } else { &[220, 30, 30, 255] });
            }
        }
        let c = accent_from_image(&Image::new(64, 64, rgba).unwrap());
        assert!(hue_distance(hsv(c).0, 175.0) < 15.0, "{c:?}");
        // a small vivid logo on a gray cover still wins over the gray
        let mut rgba = Vec::new();
        for y in 0..64 {
            for x in 0..64 {
                let logo = (24..40).contains(&x) && (24..40).contains(&y);
                rgba.extend_from_slice(if logo { &[240, 120, 10, 255] } else { &[90, 90, 92, 255] });
            }
        }
        let c = accent_from_image(&Image::new(64, 64, rgba).unwrap());
        assert!(hue_distance(hsv(c).0, 29.0) < 15.0, "{c:?}");
    }

    #[test]
    fn accent_handles_any_image_size() {
        accent_from_image(&solid(1, 1, [200, 10, 10]));
        accent_from_image(&solid(4000, 1, [200, 10, 10]));
        accent_from_image(&solid(3, 2000, [200, 10, 10]));
        let c = accent_from_image(&solid(1500, 1500, [200, 10, 10]));
        assert!(hue_distance(hsv(c).0, 0.0) < 12.0);
    }

    #[test]
    fn contact_sheet_lays_frames_out_on_a_light_and_a_dark_half() {
        let mut gfx = Gfx::new();
        let (a, b, c) = (Surface::new(100, 40), Surface::new(60, 80), Surface::new(10, 10));
        let frames = [("first".to_string(), &a), ("second frame".to_string(), &b), ("third".to_string(), &c)];
        let sheet = gfx.contact_sheet(&frames, 2);
        // two columns, two rows; every cell fits the largest frame
        assert!(sheet.width() >= 2 * 100 && sheet.height() >= 2 * 80, "{}x{}", sheet.width(), sheet.height());
        assert!(sheet.data().chunks_exact(4).all(|p| p[3] == 255), "a sheet is opaque");
        let lum = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
        let cell_w = sheet.width() / 2;
        let (left, right) = (sheet.pixel(cell_w / 4, 30), sheet.pixel(cell_w * 3 / 4, 30));
        assert!(lum(left) > 450 && lum(right) < 200, "light half {left:?}, dark half {right:?}");
        // labels are drawn: some bright text pixels below the first cell's desktop
        let one_row = gfx.contact_sheet(&frames, 3);
        assert!(one_row.width() > sheet.width() && one_row.height() < sheet.height());
        assert_eq!(gfx.contact_sheet(&[], 4).width(), 0);
        let zero_columns = gfx.contact_sheet(&frames, 0);
        assert!(zero_columns.width() > 0, "columns are clamped to at least one");
    }

    #[test]
    fn contact_sheet_shows_frames_unscaled_and_labels_them() {
        let mut gfx = Gfx::new();
        let mut red = Surface::new(40, 20);
        for p in red.data_mut().chunks_exact_mut(4) {
            p.copy_from_slice(&[255, 0, 0, 255]);
        }
        let labelled = gfx.contact_sheet(&[("a label".to_string(), &red)], 1);
        let unlabelled = gfx.contact_sheet(&[(String::new(), &red)], 1);
        let reds = |s: &Surface| s.data().chunks_exact(4).filter(|p| p[..] == [255, 0, 0, 255]).count();
        assert_eq!(reds(&labelled), 40 * 20, "the frame is copied pixel for pixel");
        assert_eq!((labelled.width(), labelled.height()), (unlabelled.width(), unlabelled.height()));
        assert_ne!(labelled.data(), unlabelled.data(), "the label is drawn");
    }
}

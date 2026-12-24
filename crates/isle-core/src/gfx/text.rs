//! Text: font selection, shaping (cached), glyph rasterization (cached).

use super::surface::Clip;
use super::Surface;
use crate::color::Color;
use crate::geom::Size;
use cosmic_text as ct;
use ct::fontdb;
use ct::skrifa::MetadataProvider;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Font weight: 400, 500, 600 and 700.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

/// How a piece of text looks. `size` is the font size in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: Weight,
    pub color: Color,
    /// Digits all take the same width, so changing numbers do not jitter.
    pub tabular: bool,
}

impl TextStyle {
    /// Tabular digits are on, as the design asks; set `tabular` to false for running prose.
    pub const fn new(size: f32, weight: Weight, color: Color) -> TextStyle {
        TextStyle { size, weight, color, tabular: true }
    }

    /// Height of one line box in logical pixels: 1.3 x size, rounded to a whole pixel.
    pub fn line_height(&self) -> f32 {
        (clean_size(self.size) * 1.3).round()
    }
}

/// Font sizes come from layout math, so they can be anything: keep them finite and sane.
fn clean_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(0.0, 1000.0)
    } else {
        0.0
    }
}

/// A shaped and positioned piece of text, in logical pixels. Every line starts at x = 0.
pub(crate) struct Layout {
    lines: Vec<ct::LayoutLine>,
    /// Widest line and total height of the line boxes.
    pub size: Size,
}

impl Layout {
    /// Advance width of each line.
    pub(crate) fn line_widths(&self) -> impl Iterator<Item = f32> + '_ {
        self.lines.iter().map(|l| l.w)
    }
}

/// UI families in order of preference: the design's, then common sans faces so that a
/// machine without them still gets something sensible.
const FAMILIES: [&str; 9] =
    ["Segoe UI Variable", "Segoe UI", "Inter", "Noto Sans", "Open Sans", "Roboto", "DejaVu Sans", "Liberation Sans", "Arial"];

/// Longest text that is shaped. A pill shows a hundred characters at most; this only
/// stops a pathological string from stalling a frame.
const MAX_CHARS: usize = 1024;

pub(crate) struct TextSystem {
    /// None on a machine without a single usable font: text then measures as empty and draws nothing.
    fonts: Option<ct::FontSystem>,
    swash: ct::SwashCache,
    scratch: ct::ShapeBuffer,
    family: String,
    /// The weight to ask the font for, per [`Weight`]: the family may not have all four.
    weights: [fontdb::Weight; 4],
    /// Height of capitals as a fraction of the font size.
    cap_height: f32,
    layouts: HashMap<u64, Arc<Layout>>,
}

impl TextSystem {
    pub(crate) fn new() -> TextSystem {
        let fonts = ct::FontSystem::new();
        let han = han_locale(fonts.locale());
        let mut fonts = if fonts.locale() == han {
            fonts
        } else {
            // (keeps the font list that was just read; only the locale changes)
            ct::FontSystem::new_with_locale_and_db(han.to_string(), fonts.into_locale_and_db().1)
        };
        let db = fonts.db();
        let has = |name: &str| db.faces().any(|f| f.families.iter().any(|(n, _)| n == name));
        let family = FAMILIES.iter().copied().find(|name| has(name)).map(String::from);
        let family = family.or_else(|| Some(db.faces().next()?.families.first()?.0.clone())).unwrap_or_default();
        let weights = [400, 500, 600, 700].map(|w| resolve_weight(db, &family, w));
        let regular = fontdb::Query { families: &[fontdb::Family::Name(&family)], ..Default::default() };
        let face = db.query(&regular);
        log::info!("gfx: {} font faces, UI family {family:?}, weights {:?}, Chinese characters as {han:?}", db.len(), weights.map(|w| w.0));
        let cap_height = face
            .and_then(|id| fonts.get_font(id, weights[0]))
            .and_then(|font| Some(font.metrics().cap_height? / font.metrics().units_per_em as f32))
            .filter(|c| (0.3..=1.0).contains(c))
            .unwrap_or(0.7);
        TextSystem {
            fonts: face.is_some().then_some(fonts),
            swash: ct::SwashCache::new(),
            scratch: ct::ShapeBuffer::default(),
            family,
            weights,
            cap_height,
            layouts: HashMap::new(),
        }
    }

    pub(crate) fn family(&self) -> &str {
        &self.family
    }

    /// Height of capital letters of the UI font at `size`, for vertical centering.
    pub(crate) fn cap_height(&self, size: f32) -> f32 {
        self.cap_height * clean_size(size)
    }

    /// `text` on one line if that fits in `max_width`; otherwise wrapped to `max_width`
    /// and cut with an ellipsis after `max_lines` lines.
    pub(crate) fn fit(&mut self, text: &str, style: &TextStyle, max_width: f32, max_lines: usize) -> Arc<Layout> {
        // Trying the free layout first means text that fits is shaped once, however
        // often the width around it changes (a pill that is animating, say).
        let free = self.layout(text, style, None, 1);
        if free.size.w <= max_width {
            return free;
        }
        self.layout(text, style, Some(if max_width > 0.0 { max_width } else { 0.0 }), max_lines.max(1))
    }

    /// Shapes `text` (or finds it in the cache). `max_width` limits each line: with one
    /// line the text is cut with an ellipsis, with more it wraps first.
    pub(crate) fn layout(&mut self, text: &str, style: &TextStyle, max_width: Option<f32>, max_lines: usize) -> Arc<Layout> {
        let text = match text.char_indices().nth(MAX_CHARS) {
            Some((end, _)) => &text[..end],
            None => text,
        };
        let size = clean_size(style.size);
        // A 64-bit hash stands in for the key: a collision is not a realistic event.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (text, size.to_bits(), style.weight, style.tabular, max_width.map(f32::to_bits), max_lines).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(layout) = self.layouts.get(&key) {
            return layout.clone();
        }
        // shortcut: a full cache is emptied rather than trimmed, which reshapes what is on
        // screen once; upgrade to least-recently-used if that ever shows up as a hitch.
        if self.layouts.len() >= 2048 {
            self.layouts.clear();
        }
        let layout = Arc::new(self.shape(text, size, style, max_width, max_lines));
        self.layouts.insert(key, layout.clone());
        layout
    }

    fn shape(&mut self, text: &str, size: f32, style: &TextStyle, max_width: Option<f32>, max_lines: usize) -> Layout {
        let line_height = (size * 1.3).round();
        let mut lines = Vec::new();
        if let (Some(fonts), true) = (self.fonts.as_mut(), size > 0.0 && !text.is_empty()) {
            // One paragraph only: line breaks and other controls become spaces. (The shaper
            // also panics on text whose paragraphs disagree on direction.)
            // shortcut: no hard line breaks in wrapped text; add them when a module needs paragraphs.
            let is_break = |c: char| c.is_control() || c == '\u{2028}' || c == '\u{2029}';
            let text = if text.contains(is_break) { Cow::Owned(text.replace(is_break, " ")) } else { Cow::Borrowed(text) };
            let mut attrs = ct::Attrs::new().family(ct::Family::Name(&self.family)).weight(self.weights[style.weight as usize]);
            if style.tabular {
                attrs.font_features.enable(ct::FeatureTag::new(b"tnum"));
            }
            let shaped = ct::ShapeLine::new(fonts, &text, &ct::AttrsList::new(&attrs), ct::Shaping::Advanced, 8);
            let limit = ct::Ellipsize::End(ct::EllipsizeHeightLimit::Lines(max_lines));
            let (wrap, ellipsize) = match max_width {
                None => (ct::Wrap::None, ct::Ellipsize::None),
                Some(_) if max_lines <= 1 => (ct::Wrap::None, limit),
                Some(_) => (ct::Wrap::WordOrGlyph, limit),
            };
            shaped.layout_to_buffer(
                &mut self.scratch,
                size,
                max_width,
                wrap,
                ellipsize,
                Some(ct::Align::Left),
                &mut lines,
                None,
                ct::Hinting::Disabled,
            );
            // Hold the limits whatever the library decided: no extra lines, and a line
            // that still does not fit (the ellipsis alone can be too wide) is not drawn.
            lines.truncate(max_lines.max(1));
            for (i, line) in lines.iter_mut().enumerate() {
                if max_width.is_some_and(|max| line.w > max + 0.01) {
                    line.glyphs.clear();
                    line.w = 0.0;
                }
                // The library starts an ellipsized last line with the space it broke at,
                // which shows as an indent: drop leading spaces of continuation lines.
                let is_space = |g: &ct::LayoutGlyph| text.get(g.start..g.end).is_some_and(|t| t.trim().is_empty());
                while let Some(indent) = line.glyphs.first().filter(|g| i > 0 && !shaped.rtl && is_space(g)).map(|g| g.w) {
                    line.glyphs.remove(0);
                    line.glyphs.iter_mut().for_each(|g| g.x -= indent);
                    line.w -= indent;
                }
            }
        }
        let width = lines.iter().map(|l| l.w).fold(0.0, f32::max);
        Layout { size: Size { w: width, h: lines.len().max(1) as f32 * line_height }, lines }
    }

    /// Draws line `line` of `layout` with its left end at physical `x` and its baseline at
    /// physical `baseline` (rounded to a whole pixel).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_line(
        &mut self,
        dst: &mut Surface,
        clip: Clip,
        layout: &Layout,
        line: usize,
        x: f32,
        baseline: f32,
        scale: f32,
        color: Color,
    ) {
        let (Some(fonts), Some(line)) = (self.fonts.as_mut(), layout.lines.get(line)) else {
            return;
        };
        // Far out of sight (or not a number): skip, also because the glyph math is 32-bit.
        // And no glyph is rasterized larger than any screen, whatever scale is asked for.
        let too_big = line.glyphs.first().is_some_and(|g| g.font_size * scale > 2048.0);
        if !(x.abs() < 1e6 && baseline.abs() < 1e6) || too_big {
            return;
        }
        // shortcut: same all-or-nothing eviction as the layout cache.
        if self.swash.image_cache.len() >= 8192 {
            self.swash.image_cache.clear();
        }
        let ink = super::surface::premultiply(color);
        // A whole-pixel baseline keeps horizontal strokes sharp; x keeps a quarter-pixel
        // position so spacing stays even.
        let baseline = baseline.round();
        for glyph in &line.glyphs {
            let at = glyph.physical((x, baseline), scale);
            if !self.swash.image_cache.contains_key(&at.cache_key) {
                let mut image = self.swash.get_image_uncached(fonts, at.cache_key);
                if let Some(mask) = image.as_mut().filter(|i| i.content == ct::SwashContent::Mask) {
                    mask.data.iter_mut().for_each(|a| *a = boost(*a));
                }
                self.swash.image_cache.insert(at.cache_key, image);
            }
            let Some(Some(image)) = self.swash.image_cache.get(&at.cache_key) else {
                continue;
            };
            let (gx, gy) = (at.x + image.placement.left, at.y - image.placement.top);
            let (w, h) = (image.placement.width, image.placement.height);
            match image.content {
                ct::SwashContent::Mask => dst.blit_mask(clip, gx, gy, w, h, &image.data, ink),
                ct::SwashContent::Color => dst.blit_color(clip, gx, gy, w, h, &image.data, color.a),
                ct::SwashContent::SubpixelMask => {}
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn cached_layouts(&self) -> usize {
        self.layouts.len()
    }
}

/// Glyph coverage to the alpha that is blended. Light text blended as-is onto dark glass
/// comes out thin and gray, so Windows strengthens it (DirectWrite's "enhanced contrast"),
/// and the island has to match the taskbar text it sits beside. The curve has that shape,
/// a(1+k)/(1+ak), with k fitted to the taskbar clock as captured on the reference PC: half coverage
/// there is drawn at 70% (measured levels 0.13, 0.24, 0.34, 0.44 .. 0.86, 0.93 per 1/16).
fn boost(coverage: u8) -> u8 {
    const K: f32 = 1.2;
    let a = coverage as f32 / 255.0;
    (a * (1.0 + K) / (1.0 + a * K) * 255.0 + 0.5) as u8
}

/// The weight to request so that `family` really has a face for it: `want` if a static
/// face or a variable weight axis covers it, otherwise the nearest weight the family has.
/// (The shaper silently leaves the family when asked for a weight it lacks.)
fn resolve_weight(db: &fontdb::Database, family: &str, want: u16) -> fontdb::Weight {
    let query = fontdb::Query { families: &[fontdb::Family::Name(family)], weight: fontdb::Weight(want), ..Default::default() };
    let Some(face) = db.query(&query).and_then(|id| db.face(id)) else {
        return fontdb::Weight(want);
    };
    let on_axis = db.with_face_data(face.id, |data, index| {
        let font = ct::skrifa::FontRef::from_index(data, index).ok()?;
        let axis = font.axes().get_by_tag(ct::skrifa::Tag::new(b"wght"))?;
        Some((axis.min_value()..=axis.max_value()).contains(&(want as f32)))
    });
    if on_axis == Some(Some(true)) {
        fontdb::Weight(want)
    } else {
        face.weight
    }
}

/// The locale to shape with, from the system's. The shaper uses it for one thing: which
/// font draws Chinese characters, which Japanese, Korean and the two Chinese scripts each
/// draw their own way. It knows only the names returned here, not "ja-JP" and the like.
/// Without a CJK locale it would take the Simplified Chinese font, where Windows takes its
/// Japanese one (seen on Windows 11, en-US): a Japanese title then got a Chinese font, and
/// its kana another. Do as Windows does.
fn han_locale(system: &str) -> &'static str {
    let tag = system.to_ascii_lowercase();
    let has = |part: &str| tag.split(['-', '_']).skip(1).any(|p| p == part);
    match tag.split(['-', '_']).next() {
        Some("ko") => "ko",
        Some("zh") if has("hk") || has("mo") => "zh-HK",
        Some("zh") if has("tw") || has("hant") => "zh-TW",
        Some("zh") => "zh-CN",
        _ => "ja",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{rect, vec2, Rect};
    use crate::gfx::{look, Align, Canvas, Gfx};

    const LONG: &str = "A very long title that just keeps going, well past any reasonable width for a pill";

    fn hostile() -> Vec<String> {
        let mut v: Vec<String> = [
            "",
            " ",
            "a",
            LONG,
            "夜に駆ける — YOASOBI (ライブ・バージョン)",
            "中文标题测试，全角标点。",
            "한국어 제목 테스트",
            "🎵🎶 Emoji title 👨‍👩‍👧‍👦 🏳️‍🌈 ✈️ 🇯🇵",
            "مرحبا بالعالم هذا عنوان طويل جدا",
            "שלום עולם זה כותרת ארוכה",
            "mixed العربية and English עברית 123",
            "e\u{301}\u{301}\u{301}\u{301} Z\u{351}\u{36b}\u{343}A\u{334}\u{335}L\u{320}\u{368}G\u{334}\u{33b}O\u{335}\u{339}",
            "line one\nline two\r\nline three\ttabbed",
            "\u{0}\u{1}\u{7f}\u{85}\u{2028}\u{2029}control",
            "\u{202e}rtl override\u{202c} \u{200b}\u{200d}\u{feff}",
            "\u{fffd}\u{fffd} \u{10ffff} \u{e000} \u{d7ff}",
            "ffi fl \u{fb01} \u{bd} \u{2122} \u{2026} \u{2014} \u{201c}quotes\u{201d}",
            "1234567890 12:34:56 100%",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.push("x".repeat(300));
        v.push("夜🎵ع".repeat(100));
        v.push("word ".repeat(800));
        v
    }

    fn style(size: f32) -> TextStyle {
        TextStyle::new(size, Weight::Regular, look::INK)
    }

    /// Bounding box `(x0, y0, x1, y1)` of every pixel with visible alpha, x1/y1 exclusive.
    fn ink(s: &Surface) -> Option<(u32, u32, u32, u32)> {
        let mut b: Option<(u32, u32, u32, u32)> = None;
        for y in 0..s.height() {
            for x in 0..s.width() {
                if s.pixel(x, y)[3] > 16 {
                    let (x0, y0, x1, y1) = b.unwrap_or((x, y, x + 1, y + 1));
                    b = Some((x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)));
                }
            }
        }
        b
    }

    fn total_alpha(s: &Surface) -> u64 {
        s.data().chunks_exact(4).map(|p| p[3] as u64).sum()
    }

    #[test]
    fn hostile_strings_measure_and_draw_without_panicking() {
        let mut gfx = Gfx::new();
        let mut surface = Surface::new(260, 120);
        for text in hostile() {
            for size in [0.0f32, 11.0, 13.5, 34.0, 400.0, f32::NAN, -5.0] {
                let st = style(size);
                let m = gfx.measure(&text, &st);
                assert!(m.w.is_finite() && m.h.is_finite() && m.w >= 0.0 && m.h >= 0.0, "{text:?} at {size}: {m:?}");
                let w = gfx.measure_wrapped(&text, &st, 120.0, 3);
                assert!(w.w.is_finite() && w.h.is_finite(), "{text:?} at {size}: {w:?}");
                let mut c = Canvas::new(&mut gfx, &mut surface, 1.25);
                c.text(&text, vec2(10.0, 30.0), &st);
                for width in [0.0f32, 3.0, 60.0, 200.0, -10.0, f32::INFINITY] {
                    c.text_in(&text, rect(10.0, 10.0, width, 34.0), Align::Center, &st);
                    c.text_wrapped(&text, rect(10.0, 10.0, width, 80.0), Align::Right, 3, &st);
                }
                c.text_wrapped(&text, rect(10.0, 10.0, 100.0, 80.0), Align::Left, 0, &st);
            }
        }
    }

    #[test]
    fn ellipsis_never_exceeds_max_width() {
        let mut gfx = Gfx::new();
        let mut surface = Surface::new(420, 60);
        let x0 = 40.0;
        for text in hostile() {
            for size in [11.0f32, 13.5, 20.0] {
                for max in [0.0f32, 5.0, 20.0, 37.5, 80.0, 150.0, 300.0] {
                    let st = style(size);
                    surface.clear();
                    let drawn = Canvas::new(&mut gfx, &mut surface, 1.0).text_in(&text, rect(x0, 10.0, max, 40.0), Align::Left, &st);
                    let what = format!("{:?} at {size} px into {max}", text.chars().take(24).collect::<String>());
                    assert!(drawn.w <= max + 0.01, "{what}: reported width {}", drawn.w);
                    if let Some((left, _, right, _)) = ink(&surface) {
                        // one pixel of slack for antialiasing and glyph overhang
                        assert!(right as f32 <= x0 + max + 1.0, "{what}: ink runs to {right}");
                        assert!(left as f32 >= x0 - 1.0, "{what}: ink starts at {left}");
                    }
                }
            }
        }
    }

    #[test]
    fn ellipsis_only_when_needed_and_keeps_as_much_as_fits() {
        let mut gfx = Gfx::new();
        let mut surface = Surface::new(700, 60);
        let st = style(13.5);
        let full = gfx.measure(LONG, &st);
        let mut c = Canvas::new(&mut gfx, &mut surface, 1.0);
        let roomy = c.text_in(LONG, rect(0.0, 0.0, full.w + 20.0, 40.0), Align::Left, &st);
        assert!((roomy.w - full.w).abs() < 0.01, "text that fits is not shortened: {} vs {}", roomy.w, full.w);
        let exact = c.text_in(LONG, rect(0.0, 0.0, full.w, 40.0), Align::Left, &st);
        assert!((exact.w - full.w).abs() < 0.01, "exactly enough room is still enough");
        let cut = c.text_in(LONG, rect(0.0, 0.0, 150.0, 40.0), Align::Left, &st);
        assert!(cut.w <= 150.0 && cut.w > 150.0 - 2.0 * st.size, "cut text fills the width: {}", cut.w);
        // the cut text ends in an ellipsis: it is not just a prefix of the full string
        let mut cut_px = Surface::new(700, 60);
        Canvas::new(&mut gfx, &mut cut_px, 1.0).text_in(LONG, rect(0.0, 0.0, 150.0, 40.0), Align::Left, &st);
        let mut full_px = Surface::new(700, 60);
        Canvas::new(&mut gfx, &mut full_px, 1.0).text_in(LONG, rect(0.0, 0.0, 690.0, 40.0), Align::Left, &st);
        let (_, _, cut_right, _) = ink(&cut_px).expect("cut text draws");
        let tail_differs = (0..60).any(|y| (cut_right - 6..cut_right).any(|x| cut_px.pixel(x, y) != full_px.pixel(x, y)));
        assert!(tail_differs, "the end of the cut text must be an ellipsis, not the original glyphs");
    }

    #[test]
    fn measure_matches_the_drawn_extent_within_a_pixel() {
        // T has almost no side bearing in the UI fonts, so the ink spans the advance width.
        let text = "The quick brown fox, 12:34 AT";
        let mut gfx = Gfx::new();
        for scale in [1.0f32, 1.5, 2.0] {
            for size in [11.0f32, 12.5, 13.5, 15.0, 20.0] {
                let st = style(size);
                let m = gfx.measure(text, &st);
                assert!(m.w > size * 8.0 && m.h == st.line_height(), "{m:?}");
                let mut surface = Surface::new(((m.w + 40.0) * scale) as u32, ((m.h + 40.0) * scale) as u32);
                let drawn = Canvas::new(&mut gfx, &mut surface, scale).text_in(text, rect(20.0, 20.0, m.w, m.h), Align::Left, &st);
                assert_eq!(drawn, m, "drawing reports what measuring reported");
                let (x0, y0, x1, y1) = ink(&surface).expect("text draws");
                let (left, right) = (x0 as f32 / scale, x1 as f32 / scale);
                let what = format!("size {size} scale {scale}: measured {m:?}, ink x {left}..{right}");
                assert!((left - 20.0).abs() <= 1.0, "{what}");
                assert!((right - (20.0 + m.w)).abs() <= 1.0, "{what}");
                let (top, bottom) = (y0 as f32 / scale, y1 as f32 / scale);
                assert!(top >= 20.0 - 1.0 && bottom <= 20.0 + m.h + 1.0, "{what}: ink y {top}..{bottom} leaves the line box");
            }
        }
    }

    #[test]
    fn text_in_aligns_horizontally_and_centers_capitals_vertically() {
        let mut gfx = Gfx::new();
        let st = style(15.0);
        let r = rect(30.0, 10.0, 200.0, 34.0);
        let draw = |gfx: &mut Gfx, align| {
            let mut s = Surface::new(260, 54);
            Canvas::new(gfx, &mut s, 1.0).text_in("THE HILT", r, align, &st);
            ink(&s).expect("text draws")
        };
        let (l0, top, l1, bottom) = draw(&mut gfx, Align::Left);
        let (c0, _, c1, _) = draw(&mut gfx, Align::Center);
        let (r0, _, r1, _) = draw(&mut gfx, Align::Right);
        assert!((l0 as f32 - r.x).abs() <= 1.5, "left: {l0}");
        assert!((r1 as f32 - r.right()).abs() <= 1.5, "right: {r1}");
        assert!(((c0 + c1) as f32 / 2.0 - r.center().x).abs() <= 1.0, "center: {c0}..{c1}");
        // (subpixel positioning may move an antialiased edge by a pixel)
        assert!((l1 - l0).abs_diff(c1 - c0) <= 1 && (l1 - l0).abs_diff(r1 - r0) <= 1, "same ink width however it is aligned");
        let mid = (top + bottom) as f32 / 2.0;
        assert!((mid - r.center().y).abs() <= 1.0, "capitals {top}..{bottom} are centered in {r:?}");
    }

    #[test]
    fn baseline_snaps_to_whole_pixels_and_x_does_not() {
        let mut gfx = Gfx::new();
        let st = style(13.5);
        let mut draw = |pos| {
            let mut s = Surface::new(120, 40);
            Canvas::new(&mut gfx, &mut s, 1.0).text("Hxgl", pos, &st);
            s
        };
        let base = draw(vec2(10.0, 20.0));
        assert!(ink(&base).is_some());
        assert_eq!(draw(vec2(10.0, 20.3)).data(), base.data(), "a fractional baseline renders like the nearest whole one");
        assert_ne!(draw(vec2(10.5, 20.0)).data(), base.data(), "horizontal position keeps its subpixel part");
        let (_, _, _, bottom) = ink(&draw(vec2(10.0, 20.0))).unwrap();
        let (_, _, _, lower) = ink(&draw(vec2(10.0, 23.0))).unwrap();
        assert_eq!(lower, bottom + 3, "the position is the baseline");
    }

    #[test]
    fn wrapping_respects_width_and_line_count() {
        let mut gfx = Gfx::new();
        let st = style(12.5);
        let lh = st.line_height();
        assert_eq!(lh, 16.0);
        let one = gfx.measure_wrapped(LONG, &st, 120.0, 1);
        let two = gfx.measure_wrapped(LONG, &st, 120.0, 2);
        let many = gfx.measure_wrapped(LONG, &st, 120.0, 50);
        assert_eq!((one.h, two.h), (lh, 2.0 * lh));
        assert!(many.h > 2.0 * lh && many.h < 50.0 * lh, "{many:?}");
        assert!(one.w <= 120.0 && two.w <= 120.0 && many.w <= 120.0);
        assert_eq!(gfx.measure_wrapped("Short", &st, 120.0, 3).h, lh, "short text stays on one line");

        let mut s = Surface::new(200, 120);
        let drawn = Canvas::new(&mut gfx, &mut s, 1.0).text_wrapped(LONG, rect(20.0, 10.0, 120.0, 100.0), Align::Left, 2, &st);
        assert_eq!(drawn, two);
        let (x0, y0, x1, y1) = ink(&s).expect("text draws");
        assert!(x0 >= 19 && x1 <= 141, "ink x {x0}..{x1}");
        assert!(y0 >= 10 && y1 as f32 <= 10.0 + 2.0 * lh + 1.0, "ink y {y0}..{y1}");
        assert!(y1 as f32 > 10.0 + lh + 4.0, "the second line is drawn");
    }

    #[test]
    fn wrapped_lines_all_start_at_the_left_edge() {
        // (the shaping library indents an ellipsized last line by the space it broke at)
        let text = "Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua ut enim ad minim veniam";
        let mut gfx = Gfx::new();
        let st = style(12.5);
        let lh = st.line_height() as u32;
        let mut s = Surface::new(360, 80);
        let drawn = Canvas::new(&mut gfx, &mut s, 1.0).text_wrapped(text, rect(20.0, 10.0, 316.0, 60.0), Align::Left, 3, &st);
        assert_eq!(drawn.h, 3.0 * lh as f32, "the text needs all three lines");
        let left_of_line = |i: u32| (0..360).find(|&x| (10 + i * lh..10 + (i + 1) * lh).any(|y| s.pixel(x, y)[3] > 64)).unwrap();
        let lefts = [0, 1, 2].map(left_of_line);
        assert!(lefts.iter().all(|&x| x.abs_diff(lefts[0]) <= 1), "lines start at {lefts:?}");
    }

    #[test]
    fn tabular_digits_share_one_width() {
        let mut gfx = Gfx::new();
        let st = style(20.0);
        let w = |gfx: &mut Gfx, s: &str| gfx.measure(s, &st).w;
        let ones = w(&mut gfx, "1111");
        assert!(ones > 20.0);
        for digits in ["0000", "4444", "7777", "8888"] {
            assert!((w(&mut gfx, digits) - ones).abs() < 0.01, "{digits} vs 1111");
        }
    }

    #[test]
    fn heavier_weights_put_down_more_ink() {
        let mut gfx = Gfx::new();
        let mut alpha = |weight| {
            let mut s = Surface::new(300, 60);
            let st = TextStyle::new(20.0, weight, look::INK);
            Canvas::new(&mut gfx, &mut s, 1.0).text("Weights 123", vec2(10.0, 40.0), &st);
            total_alpha(&s)
        };
        let (regular, semibold, bold) = (alpha(Weight::Regular), alpha(Weight::Semibold), alpha(Weight::Bold));
        assert!(regular > 0 && semibold > regular && bold > semibold, "{regular} {semibold} {bold}");
        assert!(alpha(Weight::Medium) >= regular);
    }

    #[test]
    fn color_and_alpha_tint_the_glyphs() {
        let mut gfx = Gfx::new();
        let mut draw = |color| {
            let mut s = Surface::new(100, 40);
            Canvas::new(&mut gfx, &mut s, 1.0).text("III", vec2(10.0, 28.0), &TextStyle::new(20.0, Weight::Bold, color));
            s
        };
        let solid = draw(look::CORAL);
        let (x0, y0, x1, y1) = ink(&solid).unwrap();
        let brightest = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| solid.pixel(x, y)).max_by_key(|p| p[3]).unwrap();
        assert_eq!(brightest[3], 255, "stems reach full coverage");
        assert!(brightest[0] > 240 && brightest[1] < 110 && brightest[2] < 110, "coral ink: {brightest:?}");
        let faded = draw(look::CORAL.with_alpha(0.5));
        let ratio = total_alpha(&faded) as f64 / total_alpha(&solid) as f64;
        assert!((ratio - 0.5).abs() < 0.03, "half alpha halves the ink: {ratio}");
        assert!(faded.data().chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "stays premultiplied");
    }

    #[test]
    fn layouts_are_cached_between_frames() {
        let mut gfx = Gfx::new();
        let st = style(13.5);
        let mut s = Surface::new(200, 60);
        let r: Rect = rect(0.0, 0.0, 90.0, 34.0);
        let frame = |gfx: &mut Gfx, s: &mut Surface| {
            gfx.measure("Now playing", &st);
            let mut c = Canvas::new(gfx, s, 1.0);
            c.text("Now playing", vec2(0.0, 20.0), &st);
            c.text_in(LONG, r, Align::Left, &st);
            c.text_wrapped(LONG, r, Align::Left, 2, &st);
        };
        frame(&mut gfx, &mut s);
        let after_first = gfx.text.cached_layouts();
        // "Now playing" once (measured and drawn), LONG free, LONG cut to one line, LONG wrapped
        assert_eq!(after_first, 4, "one layout per distinct (text, style, constraint)");
        frame(&mut gfx, &mut s);
        assert_eq!(gfx.text.cached_layouts(), after_first, "a second identical frame shapes nothing");
        gfx.measure("Now playing", &TextStyle::new(13.5, Weight::Bold, look::INK));
        gfx.measure("Now playing", &TextStyle { color: look::MUTE, ..st });
        assert_eq!(gfx.text.cached_layouts(), after_first + 1, "weight is part of the key, color is not");
        for i in 0..5000 {
            gfx.measure(&format!("tick {i}"), &st);
        }
        assert!(gfx.text.cached_layouts() <= 2048, "the cache is bounded");
    }

    #[test]
    fn picks_a_ui_family() {
        let gfx = Gfx::new();
        assert!(!gfx.family().is_empty(), "this system has fonts, so a family must be chosen");
    }

    #[test]
    fn system_locales_map_onto_the_names_the_shaper_knows() {
        let cases = [
            ("ja-JP", "ja"),
            ("ja", "ja"),
            ("ko-KR", "ko"),
            ("zh-CN", "zh-CN"),
            ("zh-Hans-CN", "zh-CN"),
            ("zh-SG", "zh-CN"),
            ("zh", "zh-CN"),
            ("zh-TW", "zh-TW"),
            ("zh-Hant", "zh-TW"),
            ("zh-HK", "zh-HK"),
            ("zh-Hant-HK", "zh-HK"),
            ("zh_MO", "zh-HK"),
            // no CJK locale: Japanese, as Windows does
            ("en-US", "ja"),
            ("de-DE", "ja"),
            ("C", "ja"),
            ("", "ja"),
        ];
        for (system, han) in cases {
            assert_eq!(han_locale(system), han, "{system:?}");
        }
    }

    #[test]
    fn kanji_and_kana_come_from_one_font_outside_chinese_and_korean_locales() {
        let mut gfx = Gfx::new();
        let locale = gfx.text.fonts.as_ref().map(|f| f.locale().to_ascii_lowercase()).unwrap_or_default();
        if locale.starts_with("zh") || locale.starts_with("ko") {
            return; // there, Chinese characters rightly get that language's font
        }
        let mut font_of = |text: &str| {
            let layout = gfx.text.layout(text, &style(15.0), None, 1);
            layout.lines.first().and_then(|l| l.glyphs.first()).map(|g| (g.font_id, g.glyph_id))
        };
        let (Some(kanji), Some(kana)) = (font_of("夜"), font_of("に")) else {
            panic!("a machine with fonts shapes something for every character");
        };
        if kanji.1 == 0 || kana.1 == 0 {
            return; // no font here has them
        }
        assert_eq!(kanji.0, kana.0, "a Japanese title must not get a Chinese font for its kanji");
    }

    /// Not a check: prints which font each weight gets for some CJK characters on this
    /// machine. `cargo test -p isle-core cjk_fonts -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cjk_fonts_on_this_machine() {
        let mut gfx = Gfx::new();
        println!("UI family {:?}, locale for Chinese characters {:?}", gfx.family(), gfx.text.fonts.as_ref().map(|f| f.locale().to_string()));
        for text in ["夜", "に", "ラ", "直", "中", "标", "这", "한"] {
            for weight in [Weight::Regular, Weight::Medium, Weight::Semibold, Weight::Bold] {
                let layout = gfx.text.layout(text, &TextStyle::new(15.0, weight, look::INK), None, 1);
                let Some(glyph) = layout.lines.first().and_then(|l| l.glyphs.first()) else { continue };
                let face = gfx.text.fonts.as_ref().and_then(|f| f.db().face(glyph.font_id));
                let family = face.and_then(|f| f.families.first()).map(|f| f.0.as_str());
                println!("{text} {weight:?}: {family:?} at weight {:?}, glyph {}", face.map(|f| f.weight.0), glyph.glyph_id);
            }
        }
    }
}

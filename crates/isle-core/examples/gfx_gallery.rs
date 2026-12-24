//! Renders contact sheets of everything `gfx` can draw, to be looked at:
//!
//!   cargo run -p isle-core --example gfx_gallery --release -- <output dir>
//!
//! Also prints timings (font loading, the glass compositor, a typical frame).

use isle_core::color::Color;
use isle_core::geom::{rect, vec2, Rect};
use isle_core::gfx::{
    accent_from_image, composite, composite_split, look, Align, Blob, Brush, Canvas, EdgeProgress, Gfx, Glass, Icon, PathBuilder,
    Surface, TextStyle, Weight,
};
use isle_core::image::Image;
use std::path::Path;
use std::time::{Duration, Instant};

const WEIGHTS: [(Weight, &str); 4] =
    [(Weight::Regular, "Regular"), (Weight::Medium, "Medium"), (Weight::Semibold, "Semibold"), (Weight::Bold, "Bold")];

fn ink(size: f32, weight: Weight) -> TextStyle {
    TextStyle::new(size, weight, look::INK)
}

fn mute(size: f32) -> TextStyle {
    TextStyle::new(size, Weight::Regular, look::MUTE)
}

/// Draws `draw` as content and shapes it into `glass`: what the island does every frame.
/// The blobs are in the same logical coordinates `draw` uses; the frame is cut to fit.
fn frame(gfx: &mut Gfx, scale: f32, glass: Glass, draw: impl FnOnce(&mut Canvas)) -> Surface {
    let (content, glass) = content(gfx, scale, glass, draw);
    let mut out = Surface::default();
    composite(&content, &glass, &mut out, scale);
    out
}

/// [`frame`] as two layers: the glass alone, and what goes under it.
fn frame_split(gfx: &mut Gfx, scale: f32, glass: Glass, draw: impl FnOnce(&mut Canvas)) -> (Surface, Surface) {
    let (content, glass) = content(gfx, scale, glass, draw);
    let (mut out, mut under) = (Surface::default(), Surface::default());
    composite_split(&content, &glass, &mut out, &mut under, scale);
    (out, under)
}

/// The content for a frame cut to fit `glass`, and the glass with its origin set to match.
fn content<'a>(gfx: &mut Gfx, scale: f32, glass: Glass<'a>, draw: impl FnOnce(&mut Canvas)) -> (Surface, Glass<'a>) {
    let frame = glass.frame(scale).expect("at least one blob");
    let origin = vec2(frame.x as f32 / scale, frame.y as f32 / scale);
    let mut content = Surface::new(frame.w as u32, frame.h as u32);
    draw(&mut Canvas::new(gfx, &mut content, scale).with_origin(origin));
    (content, Glass { origin, ..glass })
}

/// One glass panel of `w` x `h` logical pixels with `draw` inside it.
fn panel(gfx: &mut Gfx, scale: f32, w: f32, h: f32, draw: impl FnOnce(&mut Canvas, Rect)) -> Surface {
    let r = rect(0.0, 0.0, w, h);
    let blobs = [Blob { rect: r, radius: look::PANEL_RADIUS }];
    frame(gfx, scale, Glass::new(&blobs), |c| draw(c, r))
}

fn pill(w: f32) -> Blob {
    Blob { rect: rect(0.0, 0.0, w, look::PILL_HEIGHT), radius: look::PILL_HEIGHT / 2.0 }
}

fn save(gfx: &mut Gfx, dir: &Path, name: &str, frames: Vec<(String, Surface)>, columns: usize) {
    let refs: Vec<(String, &Surface)> = frames.iter().map(|(label, s)| (label.clone(), s)).collect();
    let sheet = gfx.contact_sheet(&refs, columns);
    let path = dir.join(name);
    sheet.save_png(&path).expect("write sheet");
    println!("  {} ({}x{})", path.display(), sheet.width(), sheet.height());
}

/// Nearest-neighbor enlargement, to inspect antialiasing pixel by pixel.
fn zoom(s: &Surface, k: u32) -> Surface {
    let mut out = Surface::new(s.width() * k, s.height() * k);
    let w = out.width() as usize;
    for (i, px) in out.data_mut().chunks_exact_mut(4).enumerate() {
        px.copy_from_slice(&s.pixel((i % w) as u32 / k, (i / w) as u32 / k));
    }
    out
}

fn crop(s: &Surface, x: u32, y: u32, w: u32, h: u32) -> Surface {
    let mut out = Surface::new(w, h);
    for (i, px) in out.data_mut().chunks_exact_mut(4).enumerate() {
        px.copy_from_slice(&s.pixel(x + i as u32 % w, y + i as u32 / w));
    }
    out
}

fn shapes(gfx: &mut Gfx, scale: f32) -> Vec<(String, Surface)> {
    let mut out = Vec::new();
    out.push((
        "tiles (7% white, radius 16 and 10), inside strokes 1 and 2 px".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            c.fill_rrect(rect(20.0, 20.0, 80.0, 50.0), look::CONTROL_RADIUS, look::TILE);
            c.fill_rrect(rect(110.0, 20.0, 80.0, 50.0), look::CONTROL_RADIUS_SMALL, look::TILE);
            c.fill_rect(rect(200.0, 20.0, 80.0, 50.0), look::TILE);
            c.stroke_rrect(rect(20.0, 80.0, 80.0, 50.0), look::CONTROL_RADIUS, 1.0, look::MUTE);
            c.stroke_rrect(rect(110.0, 80.0, 80.0, 50.0), look::CONTROL_RADIUS_SMALL, 2.0, look::SKY);
            c.stroke_rrect(rect(200.0, 80.0, 80.0, 50.0), 0.0, 1.0, look::INK);
            c.fill_rrect(rect(215.0, 95.0, 50.0, 20.0), 99.0, look::MINT);
        }),
    ));
    out.push((
        "circles; rings at 0, 10, 50, 90, 100% over a track".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            for (i, r) in [2.0, 3.0, 4.5, 6.0, 9.0, 13.0].into_iter().enumerate() {
                c.fill_circle(vec2(32.0 + i as f32 * 44.0, 40.0), r, [look::INK, look::AMBER, look::MINT, look::SKY, look::CORAL, look::VIOLET][i]);
            }
            for (i, p) in [0.0, 0.1, 0.5, 0.9, 1.0].into_iter().enumerate() {
                let center = vec2(40.0 + i as f32 * 55.0, 100.0);
                c.ring(center, 16.0, 3.0, 0.0, 1.0, Color::WHITE.with_alpha(0.12));
                c.ring(center, 16.0, 3.0, 0.0, p, look::SKY);
            }
        }),
    ));
    out.push((
        "lines 1, 1.5, 2, 3 px; stroked and filled paths".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            for (i, w) in [1.0, 1.5, 2.0, 3.0].into_iter().enumerate() {
                let y = 26.0 + i as f32 * 12.0;
                c.line(vec2(24.0, y), vec2(120.0, y), w, look::INK);
                c.line(vec2(140.0 + i as f32 * 14.0, 24.0), vec2(160.0 + i as f32 * 14.0, 64.0), w, look::MUTE);
            }
            let mut spark = PathBuilder::new();
            let mut area = PathBuilder::new();
            area.move_to(24.0, 130.0);
            for i in 0..=40 {
                let (x, t) = (24.0 + i as f32 * 4.0, i as f32 * 0.37);
                let y = 105.0 - 14.0 * (t.sin() * 0.6 + (t * 2.3).sin() * 0.4);
                if i == 0 {
                    spark.move_to(x, y);
                } else {
                    spark.line_to(x, y);
                }
                area.line_to(x, y);
            }
            area.line_to(184.0, 130.0);
            area.close();
            c.fill_path(&area.finish().unwrap(), Brush::Vertical(look::MINT.with_alpha(0.35), look::MINT.with_alpha(0.0)));
            c.stroke_path(&spark.finish().unwrap(), 1.5, look::MINT);
            let mut play = PathBuilder::new();
            play.move_to(220.0, 84.0);
            play.line_to(256.0, 106.0);
            play.line_to(220.0, 128.0);
            play.close();
            c.fill_path(&play.finish().unwrap(), look::INK);
        }),
    ));
    out.push((
        "gradients: vertical, horizontal, to transparent".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            c.fill_rrect(rect(20.0, 20.0, 120.0, 50.0), 16.0, Brush::Vertical(look::SKY, look::VIOLET));
            c.fill_rrect(rect(160.0, 20.0, 120.0, 50.0), 16.0, Brush::Horizontal(look::AMBER, look::CORAL));
            c.fill_rrect(rect(20.0, 84.0, 260.0, 14.0), 7.0, Brush::Horizontal(Color::WHITE.with_alpha(0.0), Color::WHITE.with_alpha(0.3)));
            c.fill_rect(rect(20.0, 108.0, 260.0, 24.0), Brush::Vertical(Color::hex(0x101010), Color::hex(0x202020)));
        }),
    ));
    out.push((
        "clip: the same drawing, cut to the tile".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            let tile = rect(60.0, 30.0, 180.0, 90.0);
            c.fill_rrect(tile, 10.0, look::TILE);
            c.push_clip(tile);
            c.fill_circle(vec2(60.0, 30.0), 40.0, look::CORAL);
            c.icon(Icon::Sparkles, rect(200.0, 80.0, 60.0, 60.0), look::AMBER);
            c.text("Clipped at the tile edge, mid-glyph", vec2(110.0, 80.0), &ink(15.0, Weight::Semibold));
            c.pop_clip();
        }),
    ));
    out.push((
        "layers: opacity 1, 0.66, 0.33 (top); scale 1, 0.9, 0.75 (bottom)".to_string(),
        panel(gfx, scale, 300.0, 150.0, |c, _| {
            let group = |c: &mut Canvas, r: Rect| {
                c.fill_rrect(r, 10.0, look::TILE);
                c.icon(Icon::Music, rect(r.x + 8.0, r.y + 12.0, 18.0, 18.0), look::VIOLET);
                c.text_in("Layer", rect(r.x + 32.0, r.y, r.w - 36.0, r.h), Align::Left, &ink(13.5, Weight::Semibold));
            };
            for (i, opacity) in [1.0, 0.66, 0.33].into_iter().enumerate() {
                let r = rect(16.0 + i as f32 * 92.0, 22.0, 84.0, 42.0);
                c.layer(r, opacity, 1.0, |c| group(c, r));
            }
            for (i, s) in [1.0, 0.9, 0.75].into_iter().enumerate() {
                let r = rect(16.0 + i as f32 * 92.0, 84.0, 84.0, 42.0);
                c.layer(r, 1.0, s, |c| group(c, r));
            }
        }),
    ));
    out
}

const HOSTILE: [(&str, &str); 12] = [
    ("empty", ""),
    ("long", "A very long title that just keeps going, well past any reasonable width for a pill, and then some more"),
    ("300 chars", "Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua ut enim ad minim veniam quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla"),
    ("Japanese", "夜に駆ける — YOASOBI (ライブ・バージョン) 東京国際フォーラム"),
    ("Chinese", "中文标题测试，全角标点。这是一个很长的歌曲名称"),
    ("Korean", "한국어 제목 테스트 아주 긴 노래 제목입니다"),
    ("emoji", "🎵🎶 Emoji title 👨‍👩‍👧‍👦 🏳️‍🌈 ✈️ 🇯🇵 party 🎉🎉🎉"),
    ("Arabic", "مرحبا بالعالم هذا عنوان طويل جدا للأغنية"),
    ("Hebrew", "שלום עולם זה כותרת ארוכה מאוד של שיר"),
    ("mixed direction", "mixed العربية and English עברית 123 tail"),
    ("combining marks", "e\u{301}\u{301}\u{301} Z\u{351}\u{36b}\u{343}A\u{334}\u{335}L\u{320}\u{368}G\u{334}\u{33b}O\u{335}\u{339} cafe\u{301}"),
    ("controls", "line one\nline two\ttab \u{202e}override\u{202c} \u{fffd} \u{e000} end"),
];

/// Every size in every weight, one sample per line.
fn type_ramp(gfx: &mut Gfx, scale: f32) -> (String, Surface) {
    let label = format!("{} at {scale}x: sizes 11, 12.5, 13.5, 15, 20, 34 in four weights", gfx.family());
    let rows: f32 = look::SIZES.iter().map(|&s| (ink(s, Weight::Regular).line_height() + 3.0) * 4.0 + 8.0).sum();
    let surface = panel(gfx, scale, 520.0, rows + 30.0, |c, r| {
        let mut y = 18.0;
        for size in look::SIZES {
            let lh = ink(size, Weight::Regular).line_height();
            for (weight, name) in WEIGHTS {
                let sample = if size >= 20.0 { format!("{name} 12:34 Isle") } else { format!("{name} {size}: Sphinx of black quartz, judge my vow 0123456789") };
                c.text_in(&sample, rect(24.0, y, r.w - 48.0, lh), Align::Left, &ink(size, weight));
                y += lh + 3.0;
            }
            y += 8.0;
        }
    });
    (label, surface)
}

fn text(gfx: &mut Gfx, scale: f32) -> Vec<(String, Surface)> {
    let mut out = Vec::new();
    out.push((
        "the two text colors and the five signals; tabular digits line up".to_string(),
        panel(gfx, scale, 520.0, 150.0, |c, _| {
            c.text_in("Primary line in Ink, semibold", rect(22.0, 16.0, 300.0, 20.0), Align::Left, &ink(13.5, Weight::Semibold));
            c.text_in("Secondary line in Mute, regular", rect(22.0, 36.0, 300.0, 18.0), Align::Left, &mute(12.5));
            let signals = [("Amber 12:04", look::AMBER), ("Mint 41°C", look::MINT), ("Sky 60%", look::SKY), ("Coral muted", look::CORAL), ("Violet", look::VIOLET)];
            let mut x = 22.0;
            for (label, color) in signals {
                x += c.text(label, vec2(x, 78.0), &TextStyle::new(13.5, Weight::Semibold, color)).w + 16.0;
            }
            for (i, digits) in ["1:11:11", "0:00:00", "8:48:08", "7:14:47"].into_iter().enumerate() {
                c.text_in(digits, rect(22.0, 90.0 + i as f32 * 13.0, 80.0, 13.0), Align::Right, &TextStyle::new(11.0, Weight::Regular, look::MUTE));
            }
            c.text_in("12:34", rect(340.0, 10.0, 160.0, 50.0), Align::Right, &ink(34.0, Weight::Semibold));
            c.text_in("Left", rect(130.0, 96.0, 370.0, 16.0), Align::Left, &mute(12.5));
            c.text_in("Center", rect(130.0, 96.0, 370.0, 16.0), Align::Center, &mute(12.5));
            c.text_in("Right", rect(130.0, 96.0, 370.0, 16.0), Align::Right, &mute(12.5));
            c.fill_rect(rect(130.0, 116.0, 370.0, 1.0), look::HAIRLINE);
        }),
    ));
    for (name, string) in HOSTILE {
        out.push((
            format!("{name}: one line with ellipsis, then wrapped to three"),
            panel(gfx, scale, 360.0, 112.0, |c, _| {
                c.text_in(string, rect(22.0, 12.0, 316.0, 22.0), Align::Left, &ink(13.5, Weight::Semibold));
                c.fill_rect(rect(22.0, 38.0, 316.0, 1.0), look::HAIRLINE);
                c.text_wrapped(string, rect(22.0, 44.0, 316.0, 60.0), Align::Left, 3, &mute(12.5));
            }),
        ));
    }
    // The fonts for these come from the system, one face per weight: show that they agree.
    for (name, string) in &HOSTILE[3..6] {
        out.push((
            format!("{name} in the four weights"),
            panel(gfx, scale, 360.0, 112.0, |c, _| {
                for (i, (weight, _)) in WEIGHTS.into_iter().enumerate() {
                    c.text_in(string, rect(22.0, 12.0 + i as f32 * 22.0, 316.0, 22.0), Align::Left, &ink(13.5, weight));
                }
            }),
        ));
    }
    out
}

fn icons(gfx: &mut Gfx, scale: f32) -> Vec<(String, Surface)> {
    let mut out = Vec::new();
    for size in [16.0, 20.0, 24.0] {
        let cell = size + 14.0;
        let per_row = 24;
        let rows = Icon::ALL.len().div_ceil(per_row);
        out.push((
            format!("all {} icons at {size} px, {scale}x", Icon::ALL.len()),
            panel(gfx, scale, per_row as f32 * cell + 24.0, rows as f32 * cell + 24.0, |c, _| {
                for (i, &icon) in Icon::ALL.iter().enumerate() {
                    let at = vec2(12.0 + (i % per_row) as f32 * cell, 12.0 + (i / per_row) as f32 * cell);
                    c.icon(icon, rect(at.x, at.y, cell, cell).inset((cell - size) / 2.0), look::INK);
                }
            }),
        ));
    }
    out.push((
        "tinted with the signals; in 34 px round buttons".to_string(),
        panel(gfx, scale, 420.0, 74.0, |c, _| {
            let set = [
                (Icon::Timer, look::AMBER),
                (Icon::Activity, look::MINT),
                (Icon::Download, look::SKY),
                (Icon::MicOff, look::CORAL),
                (Icon::Music, look::VIOLET),
                (Icon::SkipBack, look::INK),
                (Icon::Pause, look::INK),
                (Icon::SkipForward, look::INK),
                (Icon::Settings, look::MUTE),
            ];
            for (i, (icon, color)) in set.into_iter().enumerate() {
                let r = rect(20.0 + i as f32 * 43.0, 20.0, 34.0, 34.0);
                c.fill_circle(r.center(), 17.0, look::TILE);
                c.icon(icon, r.inset(8.0), color);
            }
        }),
    ));
    out
}

/// Synthetic cover art, so the gallery needs no files.
fn cover(w: u32, h: u32, paint: impl Fn(f32, f32) -> [f32; 3]) -> Image {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = paint(x as f32 / w as f32, y as f32 / h as f32);
            rgba.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
            rgba.push(255);
        }
    }
    Image::new(w, h, rgba).expect("cover size")
}

fn covers() -> Vec<(&'static str, Image)> {
    let sunset = |x: f32, y: f32| {
        let sun = ((x - 0.5).hypot(y - 0.62) < 0.22) as u8 as f32;
        [0.95 - 0.5 * y + 0.05 * sun, 0.35 + 0.25 * (1.0 - y) * (1.0 - y) + 0.5 * sun, 0.25 + 0.45 * y - 0.2 * sun]
    };
    let teal = |x: f32, y: f32| {
        let wave = ((x * 9.0 + (y * 7.0).sin() * 1.5).sin() * 0.5 + 0.5) * 0.25;
        [0.05 + wave * 0.2, 0.45 + wave, 0.5 + wave * 0.8]
    };
    let gray = |x: f32, y: f32| {
        let v = 0.25 + 0.5 * ((x * 13.0).sin() * (y * 11.0).cos() * 0.5 + 0.5);
        [v, v, v * 1.02]
    };
    // fine detail everywhere: aliases badly unless it is filtered when scaled down
    let detail = |x: f32, y: f32| {
        let stripes = ((x * 4000.0) as u32 / 3 + (y * 4000.0) as u32 / 3) % 2;
        let v = 0.35 + 0.5 * stripes as f32;
        [v * (0.6 + 0.4 * x), v * 0.35, v * (1.0 - 0.5 * y)]
    };
    vec![
        ("sunset 600", cover(600, 600, sunset)),
        ("teal 300", cover(300, 300, teal)),
        ("gray 300", cover(300, 300, gray)),
        ("4000 px detail", cover(4000, 4000, detail)),
        ("wide 640x200", cover(640, 200, sunset)),
        ("tall 200x640", cover(200, 640, teal)),
        ("tiny 3x3", cover(3, 3, |x, y| [x * 1.5, 0.3, y * 1.5])),
    ]
}

fn images(gfx: &mut Gfx, scale: f32) -> Vec<(String, Surface)> {
    let mut out = Vec::new();
    for (name, image) in covers() {
        let accent = accent_from_image(&image);
        out.push((
            format!("{name}: 22, 34, 48, 96 px, cover-fit; half opacity; accent"),
            panel(gfx, scale, 392.0, 136.0, |c, _| {
                let mut x = 20.0;
                for (side, radius) in [(22.0, 6.0), (34.0, 17.0), (48.0, 10.0), (96.0, 16.0)] {
                    c.image(&image, rect(x, 20.0, side, side), radius, 1.0);
                    x += side + 12.0;
                }
                c.image(&image, rect(x, 20.0, 60.0, 96.0), 10.0, 0.5);
                c.fill_rrect(rect(x + 72.0, 20.0, 48.0, 20.0), 10.0, accent);
                c.text_in("accent", rect(x + 72.0, 44.0, 60.0, 16.0), Align::Left, &TextStyle::new(11.0, Weight::Regular, accent));
            }),
        ));
    }
    out
}

fn glass(gfx: &mut Gfx, scale: f32) -> Vec<(String, Surface)> {
    let mut out = Vec::new();
    let clock = |c: &mut Canvas, r: Rect| {
        c.text_in("9:41", r, Align::Center, &ink(13.5, Weight::Semibold));
    };
    let blobs = [pill(160.0)];
    out.push((format!("collapsed pill 160x34 at {scale}x"), frame(gfx, scale, Glass::new(&blobs), |c| clock(c, blobs[0].rect))));
    out.push((
        "panel 360x150, radius 30".to_string(),
        panel(gfx, scale, 360.0, 150.0, |c, r| {
            c.text_in("Panel", r, Align::Center, &ink(20.0, Weight::Semibold));
        }),
    ));

    // The bubble leaves the pill: 8 steps from fully merged to free.
    for (step, gap) in [-34.0, -14.0, -4.0, 2.0, 6.0, 10.0, 14.0, 22.0].into_iter().enumerate() {
        let blobs = [pill(160.0), Blob { rect: rect(160.0 + gap, 0.0, 34.0, 34.0), radius: 17.0 }];
        out.push((
            format!("split step {}: gap {gap} px", step + 1),
            frame(gfx, scale, Glass::new(&blobs), |c| {
                clock(c, blobs[0].rect);
                c.icon(Icon::Timer, blobs[1].rect.inset(9.0), look::AMBER);
            }),
        ));
    }

    for fraction in [0.0, 0.1, 0.5, 0.9, 1.0] {
        let blobs = [pill(160.0)];
        let edge = Some(EdgeProgress { fraction, color: look::SKY, width: 2.0, start: 0.0 });
        out.push((
            format!("edge progress {:.0}%", fraction * 100.0),
            frame(gfx, scale, Glass { edge, ..Glass::new(&blobs) }, |c| {
                c.icon(Icon::Download, rect(10.0, 9.0, 16.0, 16.0), look::SKY);
                c.text_in(&format!("{:.0}%", fraction * 100.0), rect(0.0, 0.0, 150.0, 34.0), Align::Right, &ink(13.5, Weight::Semibold));
            }),
        ));
    }
    for (color, name) in [(look::AMBER, "amber"), (look::MINT, "mint"), (look::CORAL, "coral"), (look::VIOLET, "violet")] {
        let blobs = [pill(160.0)];
        let edge = Some(EdgeProgress { fraction: 0.62, color, width: 2.0, start: 0.0 });
        out.push((format!("edge progress 62% in {name}"), frame(gfx, scale, Glass { edge, ..Glass::new(&blobs) }, |_| {})));
    }
    let blobs = [Blob { rect: rect(0.0, 0.0, 300.0, 120.0), radius: look::PANEL_RADIUS }];
    let edge = Some(EdgeProgress { fraction: 0.35, color: look::MINT, width: 2.0, start: 0.0 });
    out.push((
        "edge progress 35% on a panel".to_string(),
        frame(gfx, scale, Glass { edge, ..Glass::new(&blobs) }, |c| {
            c.text_in("Building isle", rect(24.0, 20.0, 250.0, 22.0), Align::Left, &ink(15.0, Weight::Semibold));
            c.text_in("cargo build --release", rect(24.0, 44.0, 250.0, 18.0), Align::Left, &mute(12.5));
        }),
    ));
    let blobs = [pill(160.0), Blob { rect: rect(166.0, 0.0, 34.0, 34.0), radius: 17.0 }];
    let edge = Some(EdgeProgress { fraction: 0.4, color: look::SKY, width: 2.0, start: 0.0 });
    out.push(("edge progress 40% with a merged bubble".to_string(), frame(gfx, scale, Glass { edge, ..Glass::new(&blobs) }, |_| {})));

    // The same frame as two layers, for a shadow that must not take the mouse.
    let blobs = [pill(160.0)];
    let edge = Some(EdgeProgress { fraction: 0.5, color: look::SKY, width: 2.0, start: 0.0 });
    let (top, under) = frame_split(gfx, scale, Glass { edge, ..Glass::new(&blobs) }, |c| clock(c, blobs[0].rect));
    out.push(("two layers: the glass alone (edge progress 50%)".to_string(), top));
    out.push(("two layers: what goes under it, the shadow and the outer glow".to_string(), under));
    out
}

/// Best and median of `runs` timings of `f`.
fn time(runs: usize, mut f: impl FnMut()) -> (Duration, Duration) {
    let mut all: Vec<Duration> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    all.sort();
    (all[0], all[runs / 2])
}

fn timings(gfx: &mut Gfx) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!("timings ({} build):", if cfg!(debug_assertions) { "dev" } else { "release" });

    let blobs = [Blob { rect: rect(20.0, 20.0, 400.0, 200.0), radius: look::PANEL_RADIUS }];
    let mut content = Surface::new(440, 240);
    Canvas::new(gfx, &mut content, 1.0).fill_rect(rect(0.0, 0.0, 440.0, 240.0), Color::hex(0x141414));
    let mut out = Surface::default();
    let plain = Glass::new(&blobs);
    let (best, median) = time(200, || composite(&content, &plain, &mut out, 1.0));
    println!("  composite 400x200 panel at 1x:            best {:.3} ms, median {:.3} ms (budget 2 ms)", ms(best), ms(median));
    let lit = Glass { edge: Some(EdgeProgress { fraction: 0.6, color: look::SKY, width: 2.0, start: 0.0 }), ..plain };
    let (best, median) = time(200, || composite(&content, &lit, &mut out, 1.0));
    println!("  the same with edge progress:              best {:.3} ms, median {:.3} ms", ms(best), ms(median));
    let mut under = Surface::default();
    let (best, median) = time(200, || composite_split(&content, &lit, &mut out, &mut under, 1.0));
    println!("  the same as two layers:                   best {:.3} ms, median {:.3} ms", ms(best), ms(median));
    let pair = [pill(160.0), Blob { rect: rect(168.0, 0.0, 34.0, 34.0), radius: 17.0 }];
    let pair: Vec<Blob> = pair.iter().map(|b| Blob { rect: b.rect.translate(vec2(20.0, 20.0)), ..*b }).collect();
    let small = Surface::new(244, 74);
    let (best, median) = time(200, || composite(&small, &Glass::new(&pair), &mut out, 1.0));
    println!("  composite pill + merging bubble at 1x:    best {:.3} ms, median {:.3} ms", ms(best), ms(median));
    let big = [Blob { rect: rect(40.0, 40.0, 800.0, 400.0), radius: 60.0 }];
    let big_content = Surface::new(880, 480);
    let (best, median) = time(100, || composite(&big_content, &Glass::new(&big), &mut out, 2.0));
    println!("  composite 400x200 panel at 2x:            best {:.3} ms, median {:.3} ms", ms(best), ms(median));

    // a typical expanded frame: tiles, icons, a cover, a few lines of text
    let image = cover(600, 600, |x, y| [x, 0.4, y]);
    let draw = |gfx: &mut Gfx, content: &mut Surface| {
        content.clear();
        let mut c = Canvas::new(gfx, content, 1.0);
        c.image(&image, rect(36.0, 36.0, 96.0, 96.0), 16.0, 1.0);
        c.text_in("Song title that is rather long for its box", rect(146.0, 40.0, 250.0, 22.0), Align::Left, &ink(15.0, Weight::Semibold));
        c.text_in("Artist name", rect(146.0, 62.0, 250.0, 18.0), Align::Left, &mute(12.5));
        for (i, icon) in [Icon::SkipBack, Icon::Pause, Icon::SkipForward, Icon::Volume2].into_iter().enumerate() {
            let r = rect(146.0 + i as f32 * 44.0, 96.0, 36.0, 36.0);
            c.fill_circle(r.center(), 18.0, look::TILE);
            c.icon(icon, r.inset(9.0), look::INK);
        }
        c.fill_rrect(rect(36.0, 150.0, 368.0, 4.0), 2.0, look::TILE);
        c.fill_rrect(rect(36.0, 150.0, 150.0, 4.0), 2.0, look::INK);
        c.text_in("1:23", rect(36.0, 160.0, 60.0, 16.0), Align::Left, &mute(11.0));
        c.text_in("3:45", rect(344.0, 160.0, 60.0, 16.0), Align::Right, &mute(11.0));
    };
    let huge = cover(4000, 4000, |x, y| [x, y, 0.5]);
    let first = Instant::now();
    Canvas::new(gfx, &mut content, 1.0).image(&huge, rect(36.0, 36.0, 96.0, 96.0), 16.0, 1.0);
    let first = first.elapsed();
    let (best, median) = time(50, || Canvas::new(gfx, &mut content, 1.0).image(&huge, rect(36.0, 36.0, 96.0, 96.0), 16.0, 1.0));
    println!("  a 4000 px cover at 96 px (first {:.1} ms):     best {:.3} ms, median {:.3} ms", ms(first), ms(best), ms(median));

    let cold = Instant::now();
    draw(gfx, &mut content);
    let cold = cold.elapsed();
    let (best, median) = time(200, || draw(gfx, &mut content));
    println!("  draw a media panel (first frame {:.2} ms): best {:.3} ms, median {:.3} ms", ms(cold), ms(best), ms(median));
    let (best, median) = time(200, || {
        content.clear();
        let mut c = Canvas::new(gfx, &mut content, 1.0);
        let r = rect(20.0, 20.0, 400.0, 200.0);
        c.layer(r, 0.5, 0.96, |c| c.text_in("Fading out", r, Align::Center, &ink(20.0, Weight::Semibold)));
        c.layer(r, 0.5, 1.04, |c| c.text_in("Fading in", r, Align::Center, &ink(20.0, Weight::Semibold)));
    });
    println!("  cross-fade two 400x200 layers (scaled):   best {:.3} ms, median {:.3} ms", ms(best), ms(median));
    let (best, median) = time(200, || {
        content.clear();
        let mut c = Canvas::new(gfx, &mut content, 1.0);
        let r = rect(20.0, 20.0, 400.0, 200.0);
        c.layer(r, 0.5, 1.0, |c| c.text_in("Fading out", r, Align::Center, &ink(20.0, Weight::Semibold)));
        c.layer(r, 0.5, 1.0, |c| c.text_in("Fading in", r, Align::Center, &ink(20.0, Weight::Semibold)));
    });
    println!("  cross-fade two 400x200 layers (unscaled): best {:.3} ms, median {:.3} ms", ms(best), ms(median));
}

fn main() {
    let dir = std::env::args().nth(1).expect("usage: gfx_gallery <output dir>");
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir).expect("create output dir");

    let started = Instant::now();
    let mut gfx = Gfx::new();
    println!("Gfx::new() took {:.1} ms; UI family: {:?}", started.elapsed().as_secs_f64() * 1000.0, gfx.family());
    // the first use of a font costs: the UI font, then the fallbacks other scripts need
    for (what, string) in [("Latin", "First text 12:34"), ("Japanese", "夜に駆ける"), ("Korean", "한국어 제목"), ("emoji", "🎵 party 🎉"), ("Arabic", "مرحبا بالعالم")] {
        let first = Instant::now();
        let m = gfx.measure(string, &ink(13.5, Weight::Semibold));
        println!("  first {what} text shaped in {:.1} ms ({:.1} x {:.0})", first.elapsed().as_secs_f64() * 1000.0, m.w, m.h);
    }

    println!("sheets:");
    let started = Instant::now();
    let frames = shapes(&mut gfx, 1.0);
    save(&mut gfx, dir, "shapes.png", frames, 3);

    let ramp = type_ramp(&mut gfx, 1.0);
    let close_up = zoom(&crop(&ramp.1, 30, 104, 300, 168), 3);
    save(&mut gfx, dir, "type.png", vec![ramp], 1);
    save(&mut gfx, dir, "type_zoom.png", vec![("sizes 12.5 and 13.5, 3x enlarged".to_string(), close_up)], 1);
    for scale in [1.5, 2.0] {
        let ramp = type_ramp(&mut gfx, scale);
        save(&mut gfx, dir, &format!("type_{scale}x.png"), vec![ramp], 1);
    }
    let frames = text(&mut gfx, 1.0);
    save(&mut gfx, dir, "text.png", frames, 2);

    let frames = icons(&mut gfx, 1.0);
    save(&mut gfx, dir, "icons.png", frames, 1);
    let frames = icons(&mut gfx, 2.0).split_off(3);
    save(&mut gfx, dir, "icons_2x.png", frames, 1);
    let frames = images(&mut gfx, 1.0);
    save(&mut gfx, dir, "images.png", frames, 2);

    let frames = glass(&mut gfx, 1.0);
    let wanted = ["collapsed pill", "gap 6 ", "gap 10 ", "progress 10%", "progress 90%", "merged bubble"];
    let picked = frames.iter().filter(|(label, _)| wanted.iter().any(|w| label.contains(w)));
    let zooms: Vec<(String, Surface)> = picked.map(|(label, s)| (format!("{label}, 4x enlarged"), zoom(s, 4))).collect();
    save(&mut gfx, dir, "glass.png", frames, 3);
    save(&mut gfx, dir, "glass_zoom.png", zooms, 1);
    let wanted = ["collapsed pill", "gap 6 ", "progress 50%", "on a panel"];
    let frames: Vec<_> = glass(&mut gfx, 2.0).into_iter().filter(|(label, _)| wanted.iter().any(|w| label.contains(w))).collect();
    save(&mut gfx, dir, "glass_2x.png", frames, 1);
    println!("all sheets took {:.0} ms", started.elapsed().as_secs_f64() * 1000.0);

    timings(&mut gfx);
}

//! Colors are straight-alpha sRGB in 0..=1. The renderer premultiplies when it draws.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Color = Color::rgb(1.0, 1.0, 1.0);
    pub const BLACK: Color = Color::rgb(0.0, 0.0, 0.0);
    pub const TRANSPARENT: Color = Color::rgba(0.0, 0.0, 0.0, 0.0);

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }
    pub const fn rgb(r: f32, g: f32, b: f32) -> Color {
        Color { r, g, b, a: 1.0 }
    }
    /// `0xRRGGBB`, opaque.
    pub const fn hex(rgb: u32) -> Color {
        Color::rgb(
            ((rgb >> 16) & 0xff) as f32 / 255.0,
            ((rgb >> 8) & 0xff) as f32 / 255.0,
            (rgb & 0xff) as f32 / 255.0,
        )
    }
    pub const fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    /// Multiplies the existing alpha (for fading something that is already translucent).
    pub fn fade(self, k: f32) -> Color {
        Color { a: self.a * k, ..self }
    }
    pub fn lerp(self, o: Color, t: f32) -> Color {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Color::rgba(l(self.r, o.r), l(self.g, o.g), l(self.b, o.b), l(self.a, o.a))
    }
    /// Parses `#RGB`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional). Used for colors arriving over IPC.
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        if !h.is_ascii() {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        let nib = |i: usize| u8::from_str_radix(h.get(i..i + 1)?, 16).ok().map(|n| n * 17);
        let (r, g, b, a) = match h.len() {
            3 => (nib(0)?, nib(1)?, nib(2)?, 255),
            6 => (byte(0)?, byte(2)?, byte(4)?, 255),
            8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
            _ => return None,
        };
        Some(Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_the_three_hex_forms() {
        assert_eq!(Color::parse("#fff"), Some(Color::WHITE));
        assert_eq!(Color::parse("000000"), Some(Color::BLACK));
        assert_eq!(Color::parse("#4CC2FF"), Some(Color::hex(0x4CC2FF)));
        assert_eq!(Color::parse("#00000000"), Some(Color::TRANSPARENT));
    }

    #[test]
    fn parse_rejects_garbage() {
        for bad in ["", "#12", "#12345", "red", "#gggggg", "#ééé"] {
            assert_eq!(Color::parse(bad), None, "{bad:?}");
        }
    }
}

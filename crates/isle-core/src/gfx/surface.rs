//! The pixel buffer everything is drawn into.

use crate::color::Color;
use crate::image::Image;
use std::path::Path;

/// An owned premultiplied-RGBA8 buffer, row-major, no padding: `width * height * 4` bytes.
#[derive(Clone, Default)]
pub struct Surface {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

/// A buffer up to this many bytes is never worth giving back.
const KEPT: usize = 256 << 10;

impl Surface {
    /// A transparent surface of `width` x `height` physical pixels.
    pub fn new(width: u32, height: u32) -> Surface {
        let mut s = Surface::default();
        s.resize(width, height);
        s
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Changes the size. If the size really changes the pixels become transparent;
    /// otherwise they are left alone. Shrinking never reallocates; [`trim`](Self::trim) does.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.width, self.height) {
            return;
        }
        (self.width, self.height) = (width, height);
        self.data.clear();
        self.data.resize(width as usize * height as usize * 4, 0);
    }

    /// Gives back what the pixels no longer need, once that is most of the buffer: a spring
    /// changes the size on every frame, and what a view needed is not kept for the pill.
    pub(crate) fn trim(&mut self) {
        if self.data.capacity() > KEPT.max(self.data.len() * 4) {
            self.data.shrink_to_fit();
        }
    }

    /// Bytes of memory behind it.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.data.capacity()
    }

    /// Makes every pixel transparent.
    pub fn clear(&mut self) {
        self.data.fill(0);
    }

    /// The pixels: premultiplied RGBA8, `width * height * 4` bytes.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// One pixel as premultiplied `[r, g, b, a]`. Transparent outside the surface.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }

    /// A copy of the pixels as an [`Image`]. None while the surface is empty.
    pub fn as_image(&self) -> Option<Image> {
        Image::new(self.width, self.height, self.data.clone())
    }

    pub fn save_png(&self, path: &Path) -> std::io::Result<()> {
        let pixmap = tiny_skia::PixmapRef::from_bytes(&self.data, self.width, self.height);
        let pixmap = pixmap.ok_or_else(|| std::io::Error::other("empty surface"))?;
        pixmap.save_png(path).map_err(std::io::Error::other)
    }
}

/// Integer pixel rectangle `[x0, x1) x [y0, y1)` that drawing is limited to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clip {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Straight-alpha color to premultiplied bytes. Out-of-range and NaN channels are clamped.
pub(crate) fn premultiply(c: Color) -> [u8; 4] {
    let unit = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let a = unit(c.a);
    let byte = |v: f32| (unit(v) * a * 255.0 + 0.5) as u8;
    [byte(c.r), byte(c.g), byte(c.b), (a * 255.0 + 0.5) as u8]
}

/// `a * b / 255`, rounded.
#[inline]
fn mul(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

impl Surface {
    /// Clipped rows of a `w` x `h` block placed at (`x`, `y`): for each visible row, the
    /// index of its first visible source pixel and the destination pixels it lands on.
    fn rows(&mut self, clip: Clip, x: i32, y: i32, w: u32, h: u32) -> impl Iterator<Item = (usize, &mut [u8])> {
        // (64-bit so that a block placed absurdly far away cannot overflow)
        let (x, y, w, h) = (x as i64, y as i64, w as i64, h as i64);
        let (x0, x1) = (x.max(clip.x0 as i64).max(0), (x + w).min(clip.x1 as i64).min(self.width as i64));
        let (y0, y1) = (y.max(clip.y0 as i64).max(0), (y + h).min(clip.y1 as i64).min(self.height as i64));
        let (stride, span) = (self.width as usize * 4, (x1 - x0).max(0) as usize * 4);
        let count = if span == 0 { 0 } else { (y1 - y0).max(0) as usize };
        let first = (y0 as usize).saturating_mul(stride).saturating_add(x0 as usize * 4);
        let rows = self.data.get_mut(first..).unwrap_or_default().chunks_mut(stride.max(1)).take(count);
        rows.enumerate().map(move |(i, row)| (((y0 - y) as usize + i) * w as usize + (x0 - x) as usize, &mut row[..span]))
    }

    /// Paints premultiplied `color` through an 8-bit coverage `mask` of `w` x `h` at (`x`, `y`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn blit_mask(&mut self, clip: Clip, x: i32, y: i32, w: u32, h: u32, mask: &[u8], color: [u8; 4]) {
        if mask.len() < w as usize * h as usize {
            return;
        }
        let c = color.map(u32::from);
        for (src, row) in self.rows(clip, x, y, w, h) {
            for (px, &m) in row.chunks_exact_mut(4).zip(&mask[src..]) {
                if m == 0 {
                    continue;
                }
                let keep = 255 - mul(c[3], m as u32);
                for (d, s) in px.iter_mut().zip(c) {
                    *d = (mul(s, m as u32) + mul(*d as u32, keep)) as u8;
                }
            }
        }
    }

    /// Paints a premultiplied RGBA block (another surface) at (`x`, `y`).
    pub(crate) fn blit_premultiplied(&mut self, clip: Clip, x: i32, y: i32, w: u32, h: u32, rgba: &[u8]) {
        if rgba.len() < w as usize * h as usize * 4 {
            return;
        }
        for (src, row) in self.rows(clip, x, y, w, h) {
            for (px, s) in row.chunks_exact_mut(4).zip(rgba[src * 4..].chunks_exact(4)) {
                let keep = 255 - s[3] as u32;
                for i in 0..4 {
                    px[i] = (s[i] as u32 + mul(px[i] as u32, keep)).min(255) as u8;
                }
            }
        }
    }

    /// Paints a straight-alpha RGBA block (a color glyph) at (`x`, `y`), faded by `opacity`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn blit_color(&mut self, clip: Clip, x: i32, y: i32, w: u32, h: u32, rgba: &[u8], opacity: f32) {
        if rgba.len() < w as usize * h as usize * 4 {
            return;
        }
        let opacity = (opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        for (src, row) in self.rows(clip, x, y, w, h) {
            for (px, s) in row.chunks_exact_mut(4).zip(rgba[src * 4..].chunks_exact(4)) {
                let a = mul(s[3] as u32, opacity);
                let keep = 255 - a;
                for i in 0..3 {
                    px[i] = (mul(s[i] as u32, a) + mul(px[i] as u32, keep)) as u8;
                }
                px[3] = (a + mul(px[3] as u32, keep)) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_that_is_far_too_large_is_given_back_in_a_few_steps() {
        let mut s = Surface::new(1000, 1000);
        let (mut buffers, mut held) = (0, s.held());
        for side in (50..1000).rev() {
            s.resize(side, side);
            s.data_mut()[0] = 7;
            s.trim();
            assert_eq!(std::mem::take(&mut s.data_mut()[0]), 7, "the picture stays");
            assert!(s.data().len() == (side * side * 4) as usize && s.data().iter().all(|&b| b == 0));
            assert!(s.held() <= KEPT.max(s.data().len() * 4), "{} bytes held at {side}", s.held());
            if s.held() != held {
                (buffers, held) = (buffers + 1, s.held());
            }
        }
        assert!((1..=3).contains(&buffers), "{buffers} new buffers on the way down");
    }

    #[test]
    fn resize_clears_and_never_reallocates_when_shrinking() {
        let mut s = Surface::new(40, 30);
        assert_eq!((s.width(), s.height(), s.data().len()), (40, 30, 40 * 30 * 4));
        s.data_mut().fill(255);
        let (ptr, cap) = (s.data.as_ptr(), s.data.capacity());
        s.resize(10, 5);
        assert_eq!((s.width(), s.height(), s.data().len()), (10, 5, 200));
        assert_eq!((s.data.as_ptr(), s.data.capacity()), (ptr, cap), "shrinking must reuse the buffer");
        assert!(s.data().iter().all(|&b| b == 0), "a resized surface starts transparent");
        s.resize(40, 30);
        assert_eq!(s.data.as_ptr(), ptr, "growing back within capacity must not reallocate either");
    }

    #[test]
    fn same_size_resize_keeps_pixels_and_clear_wipes_them() {
        let mut s = Surface::new(4, 4);
        s.data_mut()[..4].copy_from_slice(&[1, 2, 3, 4]);
        s.resize(4, 4);
        assert_eq!(s.pixel(0, 0), [1, 2, 3, 4]);
        assert_eq!(s.pixel(9, 9), [0; 4], "outside reads as transparent");
        s.clear();
        assert_eq!(s.pixel(0, 0), [0; 4]);
    }

    #[test]
    fn as_image_copies_and_png_round_trips() {
        let mut s = Surface::new(3, 2);
        s.data_mut()[4..8].copy_from_slice(&[10, 20, 30, 255]);
        let img = s.as_image().expect("non-empty surface");
        assert_eq!((img.width, img.height), (3, 2));
        assert_eq!(img.rgba, s.data());
        assert!(Surface::new(0, 7).as_image().is_none());

        let path = std::env::temp_dir().join(format!("isle-gfx-surface-{}.png", std::process::id()));
        s.save_png(&path).unwrap();
        let back = tiny_skia::Pixmap::load_png(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!((back.width(), back.height()), (3, 2));
        assert_eq!(back.data(), s.data());
    }
}

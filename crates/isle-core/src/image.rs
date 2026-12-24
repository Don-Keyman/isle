//! Decoded bitmaps that travel inside events (album art, app icons, thumbnails).

use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// Premultiplied RGBA8, row-major, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub type SharedImage = Arc<Image>;

impl Image {
    /// `rgba` must already be premultiplied. None if the size does not match the buffer or is empty.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        let ok = width > 0 && height > 0 && rgba.len() == width as usize * height as usize * 4;
        ok.then_some(Image { width, height, rgba })
    }

    /// From straight (non-premultiplied) RGBA, which is what most decoders give.
    pub fn from_straight(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Image> {
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        Image::new(width, height, rgba)
    }

    /// Cheap content fingerprint, for "did the album art change" checks.
    pub fn key(&self) -> u64 {
        // FNV-1a over a sparse sample: enough to tell two covers apart without touching every pixel.
        let step = (self.rgba.len() / 4096).max(1);
        let mut h = 0xcbf29ce484222325u64 ^ ((self.width as u64) << 32 | self.height as u64);
        for b in self.rgba.iter().step_by(step) {
            h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
        }
        h
    }

    /// Writes a PNG (used by screenshots and the simulator).
    pub fn save_png(&self, path: &Path) -> std::io::Result<()> {
        let size = tiny_skia::IntSize::from_wh(self.width, self.height);
        let pixmap = size.and_then(|s| tiny_skia::Pixmap::from_vec(self.rgba.clone(), s));
        let pixmap = pixmap.ok_or_else(|| std::io::Error::other("bad image size"))?;
        pixmap.save_png(path).map_err(std::io::Error::other)
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image({}x{})", self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_mismatched_buffers() {
        assert!(Image::new(2, 2, vec![0; 16]).is_some());
        assert!(Image::new(2, 2, vec![0; 15]).is_none());
        assert!(Image::new(0, 2, vec![]).is_none());
    }

    #[test]
    fn premultiplies_straight_alpha() {
        let img = Image::from_straight(1, 2, vec![255, 128, 0, 128, 10, 20, 30, 0]).unwrap();
        assert_eq!(img.rgba, vec![128, 64, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn key_changes_with_content() {
        let a = Image::new(1, 1, vec![1, 2, 3, 255]).unwrap();
        let b = Image::new(1, 1, vec![1, 2, 4, 255]).unwrap();
        assert_ne!(a.key(), b.key());
    }
}

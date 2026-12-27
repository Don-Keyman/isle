//! Puts a picture on screen: a 32-bit bitmap handed to a layered window in one atomic update.

use std::ptr::null_mut;
use windows::core::Result;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    /// What the DC held before our bitmap; goes back in before the DC is deleted.
    original: HGDIOBJ,
    /// Top-down BGRA, premultiplied; `size.0` pixels per row.
    bits: *mut u32,
    size: (u32, u32),
    failing: bool,
}

/// The constant alpha that shows a picture at this opacity.
pub fn alpha(opacity: f32) -> u8 {
    (opacity * 255.0).round() as u8
}

/// The size of a new bitmap for a picture of `need`, or None if the one of size `has` will do.
/// In steps, and smaller only once it is far too large: a spring changes the frame size on
/// every frame, and what a view needed is not kept for the pill.
fn fitting(has: (u32, u32), need: (u32, u32)) -> Option<(u32, u32)> {
    let area = |(w, h): (u32, u32)| w as u64 * h as u64;
    let step = (need.0.next_multiple_of(256), need.1.next_multiple_of(256));
    if area(has) > 4 * area(step) {
        return Some(step);
    }
    (need.0 > has.0 || need.1 > has.1).then(|| (has.0.max(step.0), has.1.max(step.1)))
}

impl Surface {
    pub fn new() -> Surface {
        let dc = unsafe { CreateCompatibleDC(None) };
        Surface {
            dc,
            bitmap: HBITMAP::default(),
            original: HGDIOBJ::default(),
            bits: null_mut(),
            size: (0, 0),
            failing: false,
        }
    }

    /// Shows `rgba` (premultiplied, `width` x `height`) in `hwnd` with its top-left at `at` on
    /// the screen, moving and resizing the window to exactly the picture. `alpha` is applied to
    /// all of it, on top of its own. False if nothing was shown.
    pub fn present(&mut self, hwnd: HWND, rgba: &[u8], width: u32, height: u32, at: (i32, i32), alpha: u8) -> bool {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || rgba.len() != w * h * 4 {
            return false; // nothing to show is said with `Update::visible`, not with an empty frame
        }
        let shown = self.reserve(width, height).and_then(|()| unsafe {
            for (y, row) in rgba.chunks_exact(w * 4).enumerate() {
                let line = std::slice::from_raw_parts_mut(self.bits.add(y * self.size.0 as usize), w);
                for (pixel, rgba) in line.iter_mut().zip(row.chunks_exact(4)) {
                    *pixel = u32::from_le_bytes([rgba[2], rgba[1], rgba[0], rgba[3]]);
                }
            }
            let position = POINT { x: at.0, y: at.1 };
            let size = SIZE { cx: w as i32, cy: h as i32 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let from = POINT::default();
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&position),
                Some(&size),
                Some(self.dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        });
        match &shown {
            // Once per streak: this can fail every frame while the desktop is unavailable.
            Err(e) if !self.failing => log::warn!("cannot present a {w}x{h} frame: {e}"),
            _ => {}
        }
        self.failing = shown.is_err();
        shown.is_ok()
    }

    /// Makes sure the bitmap holds at least `w` x `h` pixels.
    fn reserve(&mut self, w: u32, h: u32) -> Result<()> {
        let Some(size) = fitting(self.size, (w, h)) else {
            return Ok(());
        };
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size.0 as i32,
            biHeight: -(size.1 as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = null_mut();
        unsafe {
            let bitmap = match CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Err(_) if w <= self.size.0 && h <= self.size.1 => return Ok(()), // the larger one will do
                made => made?,
            };
            let previous = SelectObject(self.dc, bitmap.into());
            if self.bitmap.is_invalid() {
                self.original = previous;
            } else {
                let _ = DeleteObject(self.bitmap.into());
            }
            self.bitmap = bitmap;
        }
        self.bits = bits.cast();
        self.size = size;
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.bitmap.is_invalid() {
                SelectObject(self.dc, self.original);
                let _ = DeleteObject(self.bitmap.into());
            }
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{alpha, fitting};

    #[test]
    fn a_bitmap_grows_in_steps_and_is_given_back_once_far_too_large() {
        assert_eq!(fitting((0, 0), (200, 60)), Some((256, 256)));
        assert_eq!(fitting((256, 256), (256, 256)), None);
        assert_eq!(fitting((256, 256), (257, 10)), Some((512, 256)));
        assert_eq!(fitting((256, 1024), (600, 100)), Some((768, 1024)), "what it has in the other direction stays");
        assert_eq!(fitting((512, 512), (200, 60)), None, "four times is not yet far too large");
        assert_eq!(fitting((768, 1024), (200, 60)), Some((256, 256)));
        // A view that closes: few new bitmaps, and none of them has to grow again.
        let (mut size, mut made) = ((1024, 1280), 0);
        for h in (60..1280).rev() {
            if let Some(new) = fitting(size, (h * 4 / 5, h)) {
                (size, made) = (new, made + 1);
            }
            assert!(size.0 >= h * 4 / 5 && size.1 >= h);
        }
        assert!((1..=3).contains(&made), "{made} new bitmaps");
    }

    #[test]
    fn an_opacity_is_the_nearest_of_256_alphas() {
        assert_eq!([1.0, 0.75, 0.5, 0.4].map(alpha), [255, 191, 128, 102]);
    }
}

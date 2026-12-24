//! Screen capture of the island's surroundings, for verification.

use isle_core::geom::RectI;
use isle_core::image::Image;
use std::ptr::null_mut;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Captures real screen pixels (layered windows included) in virtual-screen coordinates.
/// The image covers only the part of `rect` that is on the desktop: there are no pixels elsewhere.
pub fn capture_screen(rect: RectI) -> Option<Image> {
    unsafe {
        let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (right, bottom) = (left + GetSystemMetrics(SM_CXVIRTUALSCREEN), top + GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let (x, y) = (rect.x.max(left), rect.y.max(top));
        let (w, h) = ((rect.x + rect.w).min(right) - x, (rect.y + rect.h).min(bottom) - y);
        if w <= 0 || h <= 0 {
            return None;
        }

        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = null_mut();
        let image = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok().and_then(|bitmap| {
            let previous = SelectObject(memory, bitmap.into());
            let copied = BitBlt(memory, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT).is_ok();
            let _ = GdiFlush();
            let image = copied.then(|| {
                let bgra = std::slice::from_raw_parts(bits as *const u8, w as usize * h as usize * 4);
                // The screen has no alpha: GDI leaves that byte 0.
                bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect()
            });
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            image.and_then(|rgba| Image::new(w as u32, h as u32, rgba))
        });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        image
    }
}

/// The island window's rectangle in virtual-screen coordinates.
pub fn island_rect(hwnd: HWND) -> RectI {
    let mut r = RECT::default();
    // A window that is gone leaves the zero rectangle.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    RectI { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
}

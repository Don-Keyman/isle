//! The tray icon's picture: a black pill with a light rim, so it reads on a dark taskbar
//! and on a light one. Drawn here so the app ships no icon file.

/// `size` x `size` pixels, BGRA with straight alpha, top row first: what `CreateIcon` takes.
pub fn pill_bgra(size: usize) -> Vec<u8> {
    let s = size as f32;
    let (half_w, half_h) = (s * 0.4375, s * 0.25); // 14 x 8 at 16 px
    let rim = (s / 16.0 * 1.25).max(1.0);
    let ink = [0xF7, 0xF5, 0xF5]; // Ink #F5F5F7 as B, G, R
    let mut pixels = vec![0u8; size * size * 4];
    for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
        let x = (i % size) as f32 + 0.5 - s / 2.0;
        let y = (i / size) as f32 + 0.5 - s / 2.0;
        // signed distance to the pill's outline, negative inside
        let d = (x.abs() - (half_w - half_h)).max(0.0).hypot(y) - half_h;
        let in_rim = (d + rim + 0.5).clamp(0.0, 1.0); // 0 in the black middle, 1 in the rim
        for (channel, ink) in px[..3].iter_mut().zip(ink) {
            *channel = (ink as f32 * in_rim) as u8;
        }
        px[3] = ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_is_black_inside_light_at_the_rim_and_clear_outside() {
        for size in [16, 20, 24, 32] {
            let px = pill_bgra(size);
            let at = |x: usize, y: usize| &px[(y * size + x) * 4..][..4];
            assert_eq!(px.len(), size * size * 4);
            assert_eq!(at(size / 2, size / 2), [0, 0, 0, 255], "middle at {size}");
            assert_eq!(at(0, 0)[3], 0, "corner at {size}");
            assert_eq!(at(size / 2, 0)[3], 0, "above the pill at {size}");
            // top edge of the pill, on the vertical center line
            let rim = at(size / 2, size / 4);
            assert!(rim[3] > 200 && rim[2] > 200, "rim at {size}: {rim:?}");
        }
    }
}

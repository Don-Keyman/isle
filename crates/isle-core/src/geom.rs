//! Plain geometry. Layout works in logical pixels (f32, Y grows downward);
//! `RectI` is for physical screen pixels at the platform boundary.

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        vec2(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        vec2(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, s: f32) -> Vec2 {
        vec2(self.x * s, self.y * s)
    }
}

impl Vec2 {
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

pub const fn size(w: f32, h: f32) -> Size {
    Size { w, h }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

/// As much of `wanted` as there is, never less than nothing. (Not `clamp`, which panics
/// when `have` is negative or NaN.)
fn part(wanted: f32, have: f32) -> f32 {
    wanted.max(0.0).min(have.max(0.0))
}

impl Rect {
    pub fn from_center(c: Vec2, s: Size) -> Rect {
        rect(c.x - s.w / 2.0, c.y - s.h / 2.0, s.w, s.h)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> Vec2 {
        vec2(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn size(&self) -> Size {
        size(self.w, self.h)
    }
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }
    /// Shrinks by `d` on every side (grows if negative). Never goes below zero size.
    pub fn inset(&self, d: f32) -> Rect {
        self.inset_xy(d, d)
    }
    pub fn inset_xy(&self, dx: f32, dy: f32) -> Rect {
        let w = (self.w - 2.0 * dx).max(0.0);
        let h = (self.h - 2.0 * dy).max(0.0);
        rect(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }
    pub fn translate(&self, d: Vec2) -> Rect {
        rect(self.x + d.x, self.y + d.y, self.w, self.h)
    }
    pub fn scale(&self, s: f32) -> Rect {
        rect(self.x * s, self.y * s, self.w * s, self.h * s)
    }
    pub fn union(&self, o: Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        rect(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn intersect(&self, o: Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        (r > x && b > y).then(|| rect(x, y, r - x, b - y))
    }
    /// Cuts `w` off the left edge: (left piece, remainder).
    pub fn split_left(&self, w: f32) -> (Rect, Rect) {
        let w = part(w, self.w);
        (rect(self.x, self.y, w, self.h), rect(self.x + w, self.y, self.w - w, self.h))
    }
    /// Cuts `w` off the right edge: (remainder, right piece).
    pub fn split_right(&self, w: f32) -> (Rect, Rect) {
        let w = part(w, self.w);
        (rect(self.x, self.y, self.w - w, self.h), rect(self.right() - w, self.y, w, self.h))
    }
    /// Cuts `h` off the top edge: (top piece, remainder).
    pub fn split_top(&self, h: f32) -> (Rect, Rect) {
        let h = part(h, self.h);
        (rect(self.x, self.y, self.w, h), rect(self.x, self.y + h, self.w, self.h - h))
    }
    /// Cuts `h` off the bottom edge: (remainder, bottom piece).
    pub fn split_bottom(&self, h: f32) -> (Rect, Rect) {
        let h = part(h, self.h);
        (rect(self.x, self.y, self.w, self.h - h), rect(self.x, self.bottom() - h, self.w, h))
    }
    pub fn lerp(a: Rect, b: Rect, t: f32) -> Rect {
        rect(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.w, b.w, t), lerp(a.h, b.h, t))
    }
}

/// Integer rectangle in physical pixels (screen space at the platform boundary).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_partition_the_rect() {
        let r = rect(10.0, 20.0, 100.0, 50.0);
        let (l, rest) = r.split_left(30.0);
        assert_eq!(l, rect(10.0, 20.0, 30.0, 50.0));
        assert_eq!(rest, rect(40.0, 20.0, 70.0, 50.0));
        let (rest, b) = r.split_bottom(10.0);
        assert_eq!(b, rect(10.0, 60.0, 100.0, 10.0));
        assert_eq!(rest.h, 40.0);
        // asking for more than there is gives everything, never a negative remainder
        let (all, none) = r.split_left(500.0);
        assert_eq!((all.w, none.w), (100.0, 0.0));
    }

    /// On a panel cut to a tiny screen the arithmetic of a layout can go below zero.
    #[test]
    fn a_split_of_or_by_a_size_that_is_none_does_not_panic() {
        for (w, h) in [(-5.0, -1.0), (f32::NAN, f32::NAN), (0.0, 0.0)] {
            for by in [10.0, -10.0, f32::NAN, f32::INFINITY] {
                let r = rect(1.0, 2.0, w, h);
                assert_eq!((r.split_left(by).0.w, r.split_right(by).1.w), (0.0, 0.0), "{w} by {by}");
                assert_eq!((r.split_top(by).0.h, r.split_bottom(by).1.h), (0.0, 0.0), "{h} by {by}");
            }
        }
        let r = rect(0.0, 0.0, 10.0, 10.0);
        assert_eq!((r.split_left(-3.0).0.w, r.split_right(f32::NAN).1.w, r.split_top(f32::INFINITY).0.h), (0.0, 0.0, 10.0));
    }

    #[test]
    fn inset_keeps_center_and_never_inverts() {
        let r = rect(0.0, 0.0, 10.0, 4.0);
        assert_eq!(r.inset(1.0), rect(1.0, 1.0, 8.0, 2.0));
        let gone = r.inset(50.0);
        assert_eq!((gone.w, gone.h), (0.0, 0.0));
        assert_eq!(gone.center(), r.center());
    }

    #[test]
    fn intersect_and_union() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        let b = rect(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersect(b), Some(rect(5.0, 5.0, 5.0, 5.0)));
        assert_eq!(a.union(b), rect(0.0, 0.0, 15.0, 15.0));
        assert_eq!(a.intersect(rect(20.0, 0.0, 1.0, 1.0)), None);
    }
}

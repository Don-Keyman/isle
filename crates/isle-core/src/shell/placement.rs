//! Where the island sits on the monitor. Pure logic over the display and the settings.
//! Everything here is in logical pixels relative to the monitor's top-left corner.

use crate::config::{Config, HAlign, TaskbarMode, VEdge};
use crate::geom::{rect, size, Rect, Size, Vec2};
use crate::gfx::look::PILL_HEIGHT;
use crate::sys::{DisplayInfo, Edge};

/// Gap between the island and the screen edge or taskbar it hangs from.
const GAP: f32 = 6.0;
/// Gap to the side of the screen when aligned left or right.
const SIDE: f32 = 8.0;
/// A drag that lets go this near a place Settings offers has let go at that place.
const SNAP: f32 = 12.0;

/// Physical pixels per logical pixel: the monitor's scale times the user's size setting.
pub fn scale(display: &DisplayInfo, cfg: &Config) -> f32 {
    let clean = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 1.0 };
    clean(display.scale, 0.5, 8.0) * clean(cfg.appearance.scale, 0.5, 3.0)
}

/// The lines the glass is pinned to. It grows away from them, so they never move while it
/// changes size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// The glass's center, left edge or right edge, depending on `align`.
    pub x: f32,
    pub align: HAlign,
    /// The glass's top edge (it grows downward), or its bottom edge on the bottom of the screen.
    pub y: f32,
    pub edge: VEdge,
    /// The largest glass that still fits on the monitor from here.
    pub room: Size,
    /// How wide the monitor is: `place` keeps the glass on it, whatever the offset.
    wide: f32,
}

impl Anchor {
    pub fn of(display: &DisplayInfo, cfg: &Config) -> Anchor {
        let s = scale(display, cfg);
        let (monitor, work, place) = (display.monitor, display.work, &cfg.placement);
        let (wide, tall) = (monitor.w as f32 / s, monitor.h as f32 / s);
        // the work area's edges, relative to the monitor
        let work_left = (work.x - monitor.x) as f32 / s;
        let work_top = (work.y - monitor.y) as f32 / s;
        let (work_right, work_bottom) = (work_left + work.w as f32 / s, work_top + work.h as f32 / s);

        // A taskbar on the island's edge: sit centered in its strip, or keep clear of it.
        let wanted = if place.edge == VEdge::Top { Edge::Top } else { Edge::Bottom };
        let bar = display.taskbar.filter(|bar| bar.edge == wanted && !bar.auto_hide);
        let over = match place.taskbar {
            TaskbarMode::Over => true,
            TaskbarMode::Avoid => false,
            TaskbarMode::Auto => bar.is_some_and(|bar| !bar.centered),
        };
        let in_strip = bar.filter(|_| over).map(|bar| ((bar.rect.h as f32 / s - PILL_HEIGHT) / 2.0).max(2.0));
        let y = match place.edge {
            VEdge::Top => in_strip.unwrap_or(work_top + GAP),
            VEdge::Bottom => in_strip.map_or(work_bottom - GAP, |inset| tall - inset),
        } + place.offset_y;
        let x = match place.align {
            HAlign::Left => work_left + SIDE,
            HAlign::Center => wide / 2.0,
            HAlign::Right => work_right - SIDE,
        } + place.offset_x;
        // An offset that suits one display can be past the end of another: whatever it is, at
        // least the pill fits between here and the far edge.
        let far = (tall - SIDE - PILL_HEIGHT).max(0.0);
        let y = if place.edge == VEdge::Top { y.min(far).max(0.0) } else { y.max(tall - far).min(tall) };
        let down = if place.edge == VEdge::Top { tall - y } else { y };
        let room = size((wide - 2.0 * SIDE).max(PILL_HEIGHT), (down - SIDE).max(PILL_HEIGHT));
        Anchor { x, align: place.align, y, edge: place.edge, room, wide }
    }

    /// The rectangle of a glass of this size. `beside` is the room to keep for the bubble
    /// when the island is aligned right (the bubble sits to the right of the pill).
    pub fn place(&self, size: Size, beside: f32) -> Rect {
        let x = match self.align {
            HAlign::Left => self.x,
            HAlign::Center => self.x - size.w / 2.0,
            HAlign::Right => self.x - size.w - beside,
        };
        let x = x.min(self.wide - size.w).max(0.0);
        let y = if self.edge == VEdge::Top { self.y } else { self.y - size.h };
        rect(x, y, size.w, size.h)
    }
}

/// Changes the placement so that a pill of this size has its top-left corner at `to`, or as
/// near to it as the monitor allows. The island hangs from the nearer edge and aligns to the
/// nearer side, so that what opens from it has room, and close to a place that Settings
/// offers it is at that place.
pub fn move_to(display: &DisplayInfo, cfg: &mut Config, pill: Size, beside: f32, to: Vec2) {
    let tall = display.monitor.h as f32 / scale(display, cfg);
    (cfg.placement.offset_x, cfg.placement.offset_y) = (0.0, 0.0);
    cfg.placement.edge = if to.y + pill.h / 2.0 < tall / 2.0 { VEdge::Top } else { VEdge::Bottom };
    let homes = [HAlign::Left, HAlign::Center, HAlign::Right].map(|align| {
        cfg.placement.align = align;
        (align, Anchor::of(display, cfg).place(pill, beside))
    });
    let [first, rest @ ..] = homes;
    let (align, home) = rest.into_iter().fold(first, |a, b| if (b.1.x - to.x).abs() < (a.1.x - to.x).abs() { b } else { a });
    let snap = |d: f32| if d.abs() <= SNAP { 0.0 } else { d };
    cfg.placement.align = align;
    (cfg.placement.offset_x, cfg.placement.offset_y) = (snap(to.x - home.x), snap(to.y - home.y));
    // What the monitor did not allow is not kept: the next drag starts from where the island is.
    let at = Anchor::of(display, cfg).place(pill, beside);
    (cfg.placement.offset_x, cfg.placement.offset_y) = (at.x - home.x, at.y - home.y);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::RectI;
    use crate::sys::Taskbar;

    const PILL: Size = size(160.0, 34.0);
    const PANEL: Size = size(400.0, 300.0);

    /// A monitor with a 48 px taskbar (at 1x) on `edge`.
    fn display(w: i32, h: i32, scale: f32, edge: Option<Edge>, centered: bool) -> DisplayInfo {
        let monitor = RectI { x: 0, y: 0, w, h };
        let bar = (48.0 * scale) as i32;
        let (work, taskbar) = match edge {
            Some(Edge::Top) => (RectI { y: bar, h: h - bar, ..monitor }, RectI { h: bar, ..monitor }),
            Some(_) => (RectI { h: h - bar, ..monitor }, RectI { y: h - bar, h: bar, ..monitor }),
            None => (monitor, monitor),
        };
        let taskbar = edge.map(|edge| Taskbar { edge, rect: taskbar, centered, auto_hide: false });
        DisplayInfo { scale, monitor, work, taskbar, refresh_hz: 60.0 }
    }

    fn config(set: &[(&str, serde_json::Value)]) -> Config {
        let mut config = Config::default();
        for (path, value) in set {
            config.set_path(path, value.clone()).unwrap();
        }
        config
    }

    #[test]
    fn on_a_top_taskbar_with_icons_at_the_left_it_sits_in_the_strip() {
        // the reference PC: 2560x1440, taskbar on top, icons left-aligned
        let anchor = Anchor::of(&display(2560, 1440, 1.0, Some(Edge::Top), false), &Config::default());
        assert_eq!(anchor.place(PILL, 0.0), rect(1200.0, 7.0, 160.0, 34.0), "centered in the 48 px strip");
        assert_eq!(anchor.place(PANEL, 0.0), rect(1080.0, 7.0, 400.0, 300.0), "a panel grows down from the same top");
        assert_eq!(anchor.room, size(2544.0, 1425.0));
    }

    #[test]
    fn under_a_centered_taskbar_and_with_none_it_hangs_from_the_edge() {
        let centered = Anchor::of(&display(1920, 1080, 1.0, Some(Edge::Top), true), &Config::default());
        assert_eq!(centered.place(PILL, 0.0), rect(880.0, 54.0, 160.0, 34.0), "just below the bar: its middle is taken");
        let none = Anchor::of(&display(1920, 1080, 1.0, None, false), &Config::default());
        assert_eq!(none.place(PILL, 0.0), rect(880.0, 6.0, 160.0, 34.0));
        // a taskbar on the other edge, or one that hides itself, is no taskbar here
        let bottom_bar = Anchor::of(&display(1920, 1080, 1.0, Some(Edge::Bottom), false), &Config::default());
        assert_eq!(bottom_bar.place(PILL, 0.0).y, 6.0);
        let mut hiding = display(1920, 1080, 1.0, Some(Edge::Top), false);
        hiding.taskbar.as_mut().unwrap().auto_hide = true;
        hiding.work = hiding.monitor;
        assert_eq!(Anchor::of(&hiding, &Config::default()).place(PILL, 0.0).y, 6.0);
    }

    #[test]
    fn the_taskbar_setting_overrides_what_the_icons_suggest() {
        let (left, centered) = (display(1920, 1080, 1.0, Some(Edge::Top), false), display(1920, 1080, 1.0, Some(Edge::Top), true));
        let avoid = config(&[("placement.taskbar", "avoid".into())]);
        let over = config(&[("placement.taskbar", "over".into())]);
        assert_eq!(Anchor::of(&left, &avoid).place(PILL, 0.0).y, 54.0);
        assert_eq!(Anchor::of(&centered, &over).place(PILL, 0.0).y, 7.0);
        assert_eq!(Anchor::of(&display(1920, 1080, 1.0, None, false), &over).place(PILL, 0.0).y, 6.0, "no bar to sit on");
    }

    #[test]
    fn on_the_bottom_edge_it_grows_upward() {
        let bottom = config(&[("placement.edge", "bottom".into())]);
        // the Windows 11 default: a centered taskbar at the bottom
        let anchor = Anchor::of(&display(1920, 1080, 1.0, Some(Edge::Bottom), true), &bottom);
        assert_eq!(anchor.place(PILL, 0.0), rect(880.0, 1080.0 - 48.0 - 6.0 - 34.0, 160.0, 34.0));
        let panel = anchor.place(PANEL, 0.0);
        assert_eq!((panel.bottom(), panel.y), (1026.0, 726.0), "the bottom edge stays, the top rises");
        assert_eq!(anchor.room.h, 1018.0);
        // icons at the left: in the strip, 7 px from the screen's bottom
        let strip = Anchor::of(&display(1920, 1080, 1.0, Some(Edge::Bottom), false), &bottom);
        assert_eq!(strip.place(PILL, 0.0).bottom(), 1073.0);
        let bare = Anchor::of(&display(1920, 1080, 1.0, None, false), &bottom);
        assert_eq!(bare.place(PILL, 0.0).bottom(), 1074.0);
    }

    #[test]
    fn scale_multiplies_out_and_alignment_and_offsets_apply() {
        // 150% on a 4K monitor: the same logical layout as the reference PC's, with a 72 px taskbar
        let hidpi = display(3840, 2160, 1.5, Some(Edge::Top), false);
        assert_eq!(scale(&hidpi, &Config::default()), 1.5);
        assert_eq!(Anchor::of(&hidpi, &Config::default()).place(PILL, 0.0), rect(1200.0, 7.0, 160.0, 34.0));
        // the user's own size setting on top of that; the pill no longer fits the strip and keeps 2 px
        let big = config(&[("appearance.scale", 1.5.into())]);
        assert_eq!(scale(&hidpi, &big), 2.25);
        let anchor = Anchor::of(&hidpi, &big);
        assert_eq!(anchor.place(PILL, 0.0).y, 2.0);
        assert!((anchor.place(PILL, 0.0).center().x - 3840.0 / 2.25 / 2.0).abs() < 1e-3);
        // nonsense scales do not get through
        assert_eq!(scale(&hidpi, &config(&[("appearance.scale", 900.into())])), 4.5);
        let mut broken = hidpi;
        broken.scale = f32::NAN;
        assert_eq!(scale(&broken, &Config::default()), 1.0);

        let plain = display(1920, 1080, 1.0, None, false);
        let left = config(&[("placement.align", "left".into()), ("placement.offset_x", 10.into()), ("placement.offset_y", 4.into())]);
        assert_eq!(Anchor::of(&plain, &left).place(PILL, 40.0), rect(18.0, 10.0, 160.0, 34.0));
        let right = config(&[("placement.align", "right".into())]);
        assert_eq!(Anchor::of(&plain, &right).place(PILL, 0.0).right(), 1912.0);
        assert_eq!(Anchor::of(&plain, &right).place(PILL, 40.0).right(), 1872.0, "room for the bubble at its right");
    }

    /// An offset that suits one display is too far for a smaller one, such as a stream's.
    #[test]
    fn an_offset_never_takes_the_island_off_the_monitor() {
        let small = display(1280, 720, 1.0, None, false);
        for edge in ["top", "bottom"] {
            for align in ["left", "center", "right"] {
                for (x, y) in [(1500.0, 900.0), (-1500.0, -900.0), (3e38, -3e38)] {
                    let far = config(&[("placement.edge", edge.into()), ("placement.align", align.into()), ("placement.offset_x", x.into()), ("placement.offset_y", y.into())]);
                    let anchor = Anchor::of(&small, &far);
                    for (glass, beside) in [(PILL, 40.0), (PANEL, 0.0)] {
                        let glass = size(glass.w.min(anchor.room.w), glass.h.min(anchor.room.h));
                        let at = anchor.place(glass, beside);
                        let inside = at.x >= 0.0 && at.right() <= 1280.0 && at.y >= 0.0 && at.bottom() <= 720.0;
                        assert!(inside && at.h >= PILL_HEIGHT, "{edge} {align} {x} {y}: {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_second_monitor_is_placed_in_its_own_coordinates() {
        // left of the primary: virtual-screen x is negative, the island's coordinates are not
        let mut second = display(1920, 1080, 1.0, Some(Edge::Top), true);
        for r in [&mut second.monitor, &mut second.work] {
            r.x -= 1920;
        }
        assert_eq!(Anchor::of(&second, &Config::default()).place(PILL, 0.0), rect(880.0, 54.0, 160.0, 34.0));
    }

    #[test]
    fn a_move_puts_the_pill_there_and_hangs_it_from_the_nearer_edge_and_side() {
        let display = display(2560, 1440, 1.0, Some(Edge::Top), false);
        let mut cfg = Config::default();
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 2000.0, y: 1000.0 });
        assert_eq!((cfg.placement.edge, cfg.placement.align), (VEdge::Bottom, HAlign::Right));
        let anchor = Anchor::of(&display, &cfg);
        assert_eq!(anchor.place(PILL, 0.0), rect(2000.0, 1000.0, 160.0, 34.0));
        assert_eq!(anchor.room.h, 1026.0, "what opens from it grows upward, where the room is");
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 300.0, y: 200.0 });
        assert_eq!((cfg.placement.edge, cfg.placement.align), (VEdge::Top, HAlign::Left));
        assert_eq!(Anchor::of(&display, &cfg).place(PILL, 0.0), rect(300.0, 200.0, 160.0, 34.0));
    }

    #[test]
    fn close_to_a_place_that_settings_offers_it_is_at_that_place() {
        // the reference PC again: at home the pill is at 1200, 7, in the taskbar's strip
        let display = display(2560, 1440, 1.0, Some(Edge::Top), false);
        let mut cfg = config(&[("placement.offset_x", 300.0.into()), ("placement.offset_y", 90.0.into())]);
        let offsets = |cfg: &Config| (cfg.placement.offset_x, cfg.placement.offset_y);
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 1210.0, y: 15.0 });
        assert_eq!((offsets(&cfg), cfg.placement.edge, cfg.placement.align), ((0.0, 0.0), VEdge::Top, HAlign::Center));
        // each way by itself: taken along the strip it stays in the middle of the strip
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 1500.0, y: 3.0 });
        assert_eq!(offsets(&cfg), (300.0, 0.0));
        // and farther off than that it is where it was put
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 1200.0, y: 27.0 });
        assert_eq!(offsets(&cfg), (0.0, 20.0));
    }

    #[test]
    fn a_move_off_the_monitor_ends_at_its_edge_and_nothing_of_the_rest_is_kept() {
        let display = display(1920, 1080, 1.0, None, false);
        let mut cfg = Config::default();
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 5000.0, y: -300.0 });
        assert_eq!(Anchor::of(&display, &cfg).place(PILL, 0.0), rect(1760.0, 0.0, 160.0, 34.0), "the monitor's corner");
        assert_eq!((cfg.placement.offset_x, cfg.placement.offset_y), (8.0, -6.0), "from the right side's place to that corner");
        // so a step back from there is a step back at once
        move_to(&display, &mut cfg, PILL, 0.0, Vec2 { x: 1660.0, y: 100.0 });
        assert_eq!(Anchor::of(&display, &cfg).place(PILL, 0.0), rect(1660.0, 100.0, 160.0, 34.0));
    }
}

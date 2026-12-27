//! The headless application. The platform shell drives it in this order:
//!
//!   handle(event)*  ->  update(now)  ->  needs()  ->  [render()]  ->  take_commands()
//!
//! This file is the contract with the platform layer. The island itself (which activity
//! shows, in which shape, how it moves) is `shell::Island`.

use crate::config::Config;
use crate::geom::Vec2;
use crate::shell::Island;
use crate::sys::*;
use std::path::PathBuf;

/// Wall-clock time as the platform knows it. The core never asks the OS about time
/// zones itself: local time is `unix_secs + utc_offset_secs`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallClock {
    /// Seconds since the Unix epoch (UTC).
    pub unix_secs: f64,
    /// Local time minus UTC, in seconds, daylight saving included.
    pub utc_offset_secs: i32,
}

/// A wall-clock time taken apart, in local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1 = January.
    pub month: u8,
    pub day: u8,
    /// 0 = Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl WallClock {
    /// Seconds since 1970-01-01 00:00 local time.
    pub fn local_secs(&self) -> f64 {
        self.unix_secs + self.utc_offset_secs as f64
    }

    /// The local date and time of day.
    pub fn local(&self) -> LocalTime {
        let secs = self.local_secs().floor() as i64;
        let (days, of_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // Days to a date: Howard Hinnant's civil_from_days, on years that start in March.
        let z = days + 719_468;
        let (era, day_of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let m = (5 * day_of_year + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        LocalTime {
            year: (year_of_era + era * 400 + (month <= 2) as i64) as i32,
            month: month as u8,
            day: (day_of_year - (153 * m + 2) / 5 + 1) as u8,
            weekday: (days + 4).rem_euclid(7) as u8, // 1970-01-01 was a Thursday
            hour: (of_day / 3600) as u8,
            minute: (of_day / 60 % 60) as u8,
            second: (of_day % 60) as u8,
        }
    }
}

/// System time with offset 0 (UTC). The Windows host passes a function that knows the
/// local offset; the simulator passes a clock it moves itself.
pub fn system_wall() -> WallClock {
    let unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    WallClock { unix_secs, utc_offset_secs: 0 }
}

#[derive(Clone, Debug)]
pub struct Env {
    /// Where config.json lives. None = in-memory only (tests, simulator).
    pub config_path: Option<PathBuf>,
    /// Writable directory for state that outlives a run. None = in-memory only.
    pub data_dir: Option<PathBuf>,
    /// A name for this login that no other login has. What scripts posted is kept for the
    /// island that starts next in the same login, and for none after it: the scripts end
    /// with theirs. None = it is not kept.
    pub session: Option<String>,
    /// The current wall-clock time (clock, timers). Default: `system_wall`.
    pub wall: fn() -> WallClock,
}

impl Default for Env {
    fn default() -> Self {
        Env { config_path: None, data_dir: None, session: None, wall: system_wall }
    }
}

/// What the shell should do after an `update()`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Update {
    /// False while the island must not be on screen at all (fullscreen game, locked, hidden).
    pub visible: bool,
    /// The picture changed: call `render()` and present it.
    pub redraw: bool,
    /// Something is in motion: call `update()` again on the next vsync.
    pub animating: bool,
    /// Otherwise call `update()` again after this many seconds even if no event arrives.
    pub next_wake: Option<f64>,
    /// The island is open for interaction and wants keyboard focus; losing focus closes it.
    pub wants_focus: bool,
}

/// One rendered frame: premultiplied RGBA8, `width * height * 4` bytes, row-major.
pub struct Frame<'a> {
    /// The glass alone: nothing visible beyond its antialiased edge.
    pub rgba: &'a [u8],
    pub width: u32,
    pub height: u32,
    /// Top-left of the frame in physical pixels relative to the monitor's top-left.
    pub origin: (i32, i32),
    /// The soft shadow, as a second image of the same size and origin, to be shown beneath
    /// `rgba` in a window that never takes clicks. It is separate because any visible pixel
    /// of the main window swallows clicks meant for whatever is under it. None = no shadow.
    pub shadow: Option<&'a [u8]>,
}

impl Frame<'_> {
    /// The glass over its shadow as one picture, premultiplied RGBA8 like `rgba`: what the
    /// two windows show together. For screenshots and the simulator.
    pub fn stacked(&self) -> Vec<u8> {
        let mut picture = self.rgba.to_vec();
        for (top, under) in picture.chunks_exact_mut(4).zip(self.shadow.unwrap_or_default().chunks_exact(4)) {
            let keep = 255 - top[3] as u32;
            for (over, under) in top.iter_mut().zip(under) {
                *over = (*over as u32 + (*under as u32 * keep + 127) / 255).min(255) as u8;
            }
        }
        picture
    }
}

pub struct App {
    island: Island,
}

impl App {
    /// Bytes of memory behind the pictures it draws into.
    #[cfg(test)]
    pub(crate) fn pixels_held(&self) -> usize {
        self.island.pixels_held()
    }

    pub fn new(cfg: Config, env: Env) -> App {
        App { island: Island::new(cfg, env) }
    }

    /// The app with these modules instead of the whole registry: for tests of one module
    /// that should not depend on what the others do.
    pub fn with_modules(cfg: Config, env: Env, modules: &[fn() -> Box<dyn crate::modules::Module>]) -> App {
        App { island: Island::with_modules(cfg, env, modules) }
    }

    pub fn config(&self) -> &Config {
        self.island.config()
    }

    /// Providers the platform should be running right now. Changes only in `update()`. To be
    /// read after every one, and acted on before the commands are run: a command to a
    /// provider that has just come to be needed does nothing until it runs, and a provider
    /// that is left out for one update is to be started afresh.
    pub fn needs(&self) -> Vec<Capability> {
        self.island.needs()
    }

    /// Takes an event in. It is acted on in the next `update()`, which knows what time it is.
    pub fn handle(&mut self, ev: SysEvent) {
        self.island.handle(ev);
    }

    /// `now` is monotonic seconds from any fixed origin.
    pub fn update(&mut self, now: f64) -> Update {
        self.island.update(now)
    }

    /// True if this point (physical pixels, monitor-relative) is on the glass.
    /// Everything else in the window must let clicks through.
    pub fn hit_test(&self, pos: Vec2) -> bool {
        self.island.hit_test(pos)
    }

    /// Draws the island as of the last `update()`. Widgets act on input while they are drawn,
    /// so this can queue commands too.
    pub fn render(&mut self) -> Frame<'_> {
        self.island.render()
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        self.island.take_commands()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_knows_dates_weekdays_and_offsets() {
        let at = |unix_secs: f64, utc_offset_secs: i32| WallClock { unix_secs, utc_offset_secs }.local();
        let epoch = at(0.0, 0);
        assert_eq!((epoch.year, epoch.month, epoch.day, epoch.weekday), (1970, 1, 1, 4));
        assert_eq!((epoch.hour, epoch.minute, epoch.second), (0, 0, 0));
        // 2026-12-24 15:41:07 UTC is 09:41:07 on a Thursday at UTC-6
        let t = at(1_798_126_867.0, -6 * 3600);
        assert_eq!((t.year, t.month, t.day, t.weekday), (2026, 12, 24, 4));
        assert_eq!((t.hour, t.minute, t.second), (9, 41, 7));
        // an offset can move the date: one second before local midnight, and a leap day
        let eve = at(1_798_126_867.0 + 8.0 * 3600.0 + 18.0 * 60.0 + 52.0, 0);
        assert_eq!((eve.day, eve.hour, eve.minute, eve.second), (24, 23, 59, 59));
        let leap = at(1_709_164_800.0, 0); // 2024-02-29 00:00 UTC
        assert_eq!((leap.year, leap.month, leap.day, leap.weekday), (2024, 2, 29, 4));
        let before_epoch = at(-1.0, 0);
        assert_eq!((before_epoch.year, before_epoch.month, before_epoch.day, before_epoch.second), (1969, 12, 31, 59));
    }
}

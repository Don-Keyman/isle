//! How the loop sleeps when nothing is in motion: until a time, or until a message comes.

use windows::core::{Owned, PCWSTR};
use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, QS_ALLINPUT};

/// A timeout ends on a tick of the system timer, up to 15.6 ms late. That shows only in wakes that are this near.
const NEAR_SECS: f64 = 0.05;

pub struct Sleeper {
    /// Keeps time to about a millisecond without `timeBeginPeriod`, which would raise the
    /// timer rate for the whole PC. None if Windows cannot make one (before Windows 10 1803).
    timer: Option<Owned<HANDLE>>,
}

impl Sleeper {
    pub fn new() -> Sleeper {
        let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION; // and not manual-reset: a wait that sees it ring resets it
        let timer = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0) };
        if let Err(e) = &timer {
            log::warn!("no precise timer, short waits will be up to 16 ms late: {e}");
        }
        Sleeper { timer: timer.ok().map(|timer| unsafe { Owned::new(timer) }) }
    }

    /// Sleeps this long, or until a message arrives. At least a millisecond without one, so a
    /// time that has already passed cannot turn the loop into a spin.
    pub fn sleep(&self, secs: f64) {
        let secs = secs.max(0.001);
        let waited = match self.set_timer(secs) {
            Some(timer) => unsafe {
                MsgWaitForMultipleObjectsEx(Some(&[timer]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            },
            None => {
                let ms = (secs * 1000.0).ceil() as u32;
                unsafe { MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            }
        };
        if waited == WAIT_FAILED {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    /// The timer, set to ring in this many seconds. None if a plain timeout has to do, or will do.
    fn set_timer(&self, secs: f64) -> Option<HANDLE> {
        let timer = **self.timer.as_ref().filter(|_| secs < NEAR_SECS)?;
        let due = -(secs * 1e7) as i64; // negative: from now, in units of 100 ns
        unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) }.is_ok().then_some(timer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PostThreadMessageW, MSG, PM_REMOVE, WM_APP};

    #[test]
    fn near_wakes_get_the_precise_timer_and_far_ones_a_plain_timeout() {
        let sleeper = Sleeper::new();
        assert!(sleeper.timer.is_some(), "this Windows has high-resolution timers");
        for near in [0.001, 1.0 / 60.0, 0.049] {
            assert!(sleeper.set_timer(near).is_some(), "{near} s");
        }
        for far in [0.05, 0.5, 2.0] {
            assert!(sleeper.set_timer(far).is_none(), "{far} s");
        }
    }

    #[test]
    fn without_a_timer_every_wake_is_a_plain_timeout() {
        let sleeper = Sleeper { timer: None };
        assert!(sleeper.set_timer(1.0 / 60.0).is_none());
        let began = Instant::now();
        sleeper.sleep(1.0 / 60.0);
        let slept = began.elapsed();
        assert!(slept > Duration::from_millis(14) && slept < Duration::from_millis(500), "{slept:?}");
    }

    #[test]
    fn sixty_short_sleeps_take_a_second() {
        let sleeper = Sleeper::new();
        let began = Instant::now();
        (0..60).for_each(|_| sleeper.sleep(1.0 / 60.0));
        let took = began.elapsed().as_secs_f64();
        println!("60 sleeps of 1/60 s took {took:.3} s");
        assert!((0.99..1.3).contains(&took), "{took} s; rounded to system ticks it would be 1.9");
    }

    #[test]
    fn a_message_ends_a_precise_sleep_and_the_next_one_is_not_cut_short() {
        let sleeper = Sleeper::new();
        let mut msg = MSG::default();
        // The first peek gives this thread its message queue.
        let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
        unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0)) }.unwrap();
        let began = Instant::now();
        sleeper.sleep(0.04);
        assert!(began.elapsed() < Duration::from_millis(30), "{:?}", began.elapsed());
        assert!(unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool());
        // The timer of the sleep above rings now, while nobody waits for it.
        std::thread::sleep(Duration::from_millis(60));
        let began = Instant::now();
        sleeper.sleep(0.04);
        assert!(began.elapsed() > Duration::from_millis(35), "{:?}", began.elapsed());
    }
}

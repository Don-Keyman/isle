//! A damped spring solved in closed form, so it is stable for any frame time
//! (a dropped frame or a 165 Hz display gives the same motion).

use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    /// Natural angular frequency (rad/s). Higher = faster.
    omega: f32,
    /// Damping ratio. 1 = no overshoot, below 1 = bouncy.
    zeta: f32,
}

impl Spring {
    /// At rest at `value`, with the default feel (0.38 s response, slight overshoot).
    pub fn new(value: f32) -> Spring {
        Spring { value, velocity: 0.0, target: value, omega: TAU / 0.38, zeta: 0.82 }
    }

    /// `response` is roughly the time to reach the target in seconds; `damping` is the damping ratio.
    pub fn tuned(mut self, response: f32, damping: f32) -> Spring {
        self.omega = TAU / response.max(0.01);
        self.zeta = damping.clamp(0.05, 1.0);
        self
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    /// Jumps to `value` and stops there.
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    /// Advances by `dt` seconds. Returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.settled() {
            return false;
        }
        let (x0, v0, w, z) = (self.value - self.target, self.velocity, self.omega, self.zeta);
        let (x, v) = if z < 1.0 {
            let wd = w * (1.0 - z * z).sqrt();
            let e = (-z * w * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let b = (v0 + z * w * x0) / wd;
            (e * (x0 * c + b * s), e * ((b * wd - x0 * z * w) * c - (x0 * wd + b * z * w) * s))
        } else {
            let e = (-w * dt).exp();
            let b = v0 + w * x0;
            (e * (x0 + b * dt), e * (b - w * (x0 + b * dt)))
        };
        // Close enough that nobody can see the difference: stop, so the app can go idle.
        if x.abs() < 0.01 && v.abs() < 0.1 {
            self.snap(self.target);
            return false;
        }
        self.value = self.target + x;
        self.velocity = v;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut s: Spring, dt: f32, secs: f32) -> Spring {
        let mut t = 0.0;
        while t < secs && s.step(dt) {
            t += dt;
        }
        s
    }

    #[test]
    fn reaches_target_and_goes_idle() {
        let mut s = Spring::new(0.0);
        s.set(100.0);
        let s = run(s, 1.0 / 60.0, 3.0);
        assert!(s.settled());
        assert_eq!(s.value, 100.0);
    }

    #[test]
    fn same_motion_at_any_frame_rate() {
        let mut a = Spring::new(0.0);
        a.set(100.0);
        let mut b = a;
        for _ in 0..12 {
            a.step(1.0 / 60.0);
        }
        for _ in 0..33 {
            b.step(0.2 / 33.0);
        }
        assert!((a.value - b.value).abs() < 0.05, "{} vs {}", a.value, b.value);
    }

    #[test]
    fn underdamped_overshoots_critical_does_not() {
        let peak = |damping: f32| {
            let mut s = Spring::new(0.0).tuned(0.4, damping);
            s.set(1.0);
            let mut max = 0.0f32;
            for _ in 0..600 {
                s.step(1.0 / 240.0);
                max = max.max(s.value);
            }
            max
        };
        assert!(peak(0.5) > 1.05);
        assert!(peak(1.0) <= 1.0);
    }

    #[test]
    fn huge_dt_does_not_explode() {
        let mut s = Spring::new(0.0);
        s.set(10.0);
        s.step(5.0);
        assert!(s.value.is_finite() && (s.value - 10.0).abs() < 0.1);
    }
}

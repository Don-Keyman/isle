//! Audio analysis for the spectrum bars: FFT and banding. Pure math, no OS.

use crate::sys::Spectrum;
use std::f32::consts::{PI, TAU};
use std::ops::Range;

const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16_000.0;
/// This many dB below full scale maps to 0; full scale maps to 1.
const RANGE_DB: f32 = 60.0;
/// Seconds for a bar to cover about two thirds of the way up to a louder value.
const ATTACK: f32 = 0.025;
/// How far a bar drops per second once its sound is gone.
const FALL: f32 = 2.0;

/// Turns a stream of mono samples into smoothed spectrum frames.
pub struct Analyzer {
    sample_rate: f32,
    /// The newest samples, oldest first; as long as the FFT.
    history: Vec<f32>,
    window: Vec<f32>,
    /// FFT bins of each band. Empty when the band lies above what this sample rate can carry.
    bins: Vec<Range<usize>>,
    /// Samples pushed since the last frame, so the smoothing follows time and not frame count.
    fresh: usize,
    bands: Vec<f32>,
    level: f32,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Analyzer {
        let sample_rate = sample_rate.max(1) as f32;
        // About 40 ms or a little more: long enough to tell the lowest bands apart, short enough to feel live.
        let n = ((sample_rate * 0.04) as usize).next_power_of_two().max(256);
        let bin_hz = sample_rate / n as f32;
        let bins = band_edges()
            .windows(2)
            .map(|e| {
                let (lo, hi) = ((e[0] / bin_hz).ceil() as usize, (e[1] / bin_hz).ceil() as usize);
                // A band narrower than the bin spacing can miss every bin; give it the nearest one.
                let lo = if lo == hi { ((e[0] + e[1]) / 2.0 / bin_hz).round() as usize } else { lo };
                lo.min(n / 2)..hi.max(lo + 1).min(n / 2)
            })
            .collect();
        Analyzer {
            sample_rate,
            history: vec![0.0; n],
            window: (0..n).map(|i| 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos()).collect(),
            bins,
            fresh: 0,
            bands: vec![0.0; Spectrum::BANDS],
            level: 0.0,
        }
    }

    pub fn push(&mut self, mono: &[f32]) {
        self.fresh += mono.len();
        let n = self.history.len();
        let mono = &mono[mono.len().saturating_sub(n)..];
        self.history.drain(..mono.len());
        // One NaN from a misbehaving app would otherwise stick in the smoothing.
        self.history.extend(mono.iter().map(|s| if s.is_finite() { *s } else { 0.0 }));
    }

    /// Analyzes the newest samples. Call it about 30 times a second.
    pub fn frame(&mut self) -> Spectrum {
        let n = self.history.len() as f32;
        let dt = std::mem::take(&mut self.fresh) as f32 / self.sample_rate;
        let mut re: Vec<f32> = self.history.iter().zip(&self.window).map(|(s, w)| s * w).collect();
        let mut im = vec![0.0; re.len()];
        fft(&mut re, &mut im);

        // Scaled so a full-scale sine sums to 1 across the bins it falls in: a bin's amplitude is
        // 4|X|/n under a Hann window, which also spreads the energy over 1.5 bins.
        let scale = 16.0 / (n * n * 1.5);
        for (band, bins) in self.bands.iter_mut().zip(&self.bins) {
            let power: f32 = bins.clone().map(|k| re[k] * re[k] + im[k] * im[k]).sum();
            *band = smooth(*band, unit(power * scale), dt);
        }
        let power = self.history.iter().map(|s| s * s).sum::<f32>() / n;
        self.level = smooth(self.level, unit(power), dt);
        Spectrum {
            bands: self.bands.clone(),
            level: self.level,
            silent: self.level == 0.0 && self.bands.iter().all(|b| *b == 0.0),
        }
    }
}

/// Power to 0..=1 over the display range.
fn unit(power: f32) -> f32 {
    (1.0 + 10.0 * power.max(1e-20).log10() / RANGE_DB).clamp(0.0, 1.0)
}

fn smooth(from: f32, to: f32, dt: f32) -> f32 {
    if to > from {
        from + (to - from) * (1.0 - (-dt / ATTACK).exp())
    } else {
        (from - FALL * dt).max(to)
    }
}

/// Edges of the log-spaced bands, 40 Hz to 16 kHz.
pub fn band_edges() -> [f32; Spectrum::BANDS + 1] {
    std::array::from_fn(|i| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / Spectrum::BANDS as f32))
}

/// In-place radix-2 FFT. The length must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let shift = usize::BITS - n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> shift;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        for k in 0..half {
            let (sin, cos) = (-PI * k as f32 / half as f32).sin_cos();
            for a in (k..n).step_by(half * 2) {
                let b = a + half;
                let (tr, ti) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32, amplitude: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| amplitude * (TAU * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    fn band_of(hz: f32) -> usize {
        band_edges().windows(2).position(|e| e[0] <= hz && hz < e[1]).expect("inside the range")
    }

    /// Plays `samples` in 1/30 s chunks, one frame each, and returns the last frame.
    fn play(a: &mut Analyzer, rate: u32, samples: &[f32]) -> Spectrum {
        let mut last = Spectrum::default();
        for chunk in samples.chunks(rate as usize / 30) {
            a.push(chunk);
            last = a.frame();
        }
        last
    }

    #[test]
    fn dsp_fft_matches_a_direct_transform() {
        let input: Vec<f32> = (0..16).map(|i| ((i * 7 + 3) % 11) as f32 - 5.0).collect();
        let (mut re, mut im) = (input.clone(), vec![0.0; 16]);
        fft(&mut re, &mut im);
        for k in 0..16 {
            let angle = |i: usize| -TAU * (k * i) as f32 / 16.0;
            let want_re: f32 = input.iter().enumerate().map(|(i, x)| x * angle(i).cos()).sum();
            let want_im: f32 = input.iter().enumerate().map(|(i, x)| x * angle(i).sin()).sum();
            assert!((re[k] - want_re).abs() < 1e-3, "re[{k}] = {}, want {want_re}", re[k]);
            assert!((im[k] - want_im).abs() < 1e-3, "im[{k}] = {}, want {want_im}", im[k]);
        }
    }

    #[test]
    fn dsp_band_edges_are_monotonic_from_40_hz_to_16_khz() {
        let edges = band_edges();
        assert!(edges.windows(2).all(|e| e[0] < e[1]), "{edges:?}");
        assert!((edges[0] - 40.0).abs() < 0.01 && (edges[Spectrum::BANDS] - 16000.0).abs() < 1.0, "{edges:?}");
    }

    #[test]
    fn dsp_sine_lights_only_its_own_band() {
        for rate in [44100, 48000, 96000, 192000] {
            let s = play(&mut Analyzer::new(rate), rate, &sine(1000.0, rate, 1.0, 0.5));
            assert_eq!(s.bands.len(), Spectrum::BANDS);
            let hot = band_of(1000.0);
            assert!(s.bands[hot] > 0.95 && s.bands[hot] <= 1.0, "{rate}: {:?}", s.bands);
            assert!(!s.silent && s.level > 0.9, "{rate}: level {}", s.level);
            for (i, b) in s.bands.iter().enumerate().filter(|(i, _)| i.abs_diff(hot) >= 2) {
                assert_eq!(*b, 0.0, "{rate}: band {i} of {:?}", s.bands);
            }
        }
    }

    #[test]
    fn dsp_every_band_can_light() {
        for rate in [44100, 48000, 96000, 192000] {
            for (i, e) in band_edges().windows(2).enumerate() {
                let hz = (e[0] * e[1]).sqrt();
                let s = play(&mut Analyzer::new(rate), rate, &sine(hz, rate, 1.0, 0.5));
                assert!(s.bands[i] > 0.9, "{rate}: {hz} Hz in band {i}: {:?}", s.bands);
            }
        }
    }

    #[test]
    fn dsp_level_follows_decibels() {
        let s = play(&mut Analyzer::new(48000), 48000, &sine(1000.0, 48000, 0.0316228, 0.5));
        assert!((s.bands[band_of(1000.0)] - 0.5).abs() < 0.02, "-30 dB is halfway: {:?}", s.bands);
    }

    #[test]
    fn dsp_silence_is_zero_and_silent() {
        let s = play(&mut Analyzer::new(48000), 48000, &[0.0; 9600]);
        assert_eq!(s, Spectrum { bands: vec![0.0; Spectrum::BANDS], level: 0.0, silent: true });
        // A frame before any audio has arrived is the same.
        assert!(Analyzer::new(48000).frame().silent);
    }

    #[test]
    fn dsp_rises_fast_falls_slowly_and_settles_to_silence() {
        let (mut a, hot) = (Analyzer::new(48000), band_of(1000.0));
        let up = play(&mut a, 48000, &sine(1000.0, 48000, 1.0, 0.1)).bands[hot];
        assert!(up > 0.8, "after 100 ms: {up}");
        play(&mut a, 48000, &sine(1000.0, 48000, 1.0, 0.4));
        let falling = play(&mut a, 48000, &[0.0; 4800]);
        assert!(falling.bands[hot] > 0.3 && falling.bands[hot] < 0.9 && !falling.silent, "{falling:?}");
        let settled = play(&mut a, 48000, &[0.0; 96000]);
        assert!(settled.silent && settled.level == 0.0 && settled.bands.iter().all(|b| *b == 0.0), "{settled:?}");
    }

    #[test]
    fn dsp_survives_bad_samples_and_low_rates() {
        let mut a = Analyzer::new(48000);
        a.push(&[f32::NAN, f32::INFINITY, 1.0]);
        a.frame();
        let s = play(&mut a, 48000, &sine(1000.0, 48000, 1.0, 0.5));
        assert!(s.bands[band_of(1000.0)] > 0.95 && s.bands.iter().all(|b| b.is_finite()), "{s:?}");
        // A Bluetooth headset in call mode: nothing exists above 4 kHz, and nothing panics.
        let s = play(&mut Analyzer::new(8000), 8000, &sine(1000.0, 8000, 1.0, 0.5));
        assert!(s.bands[band_of(1000.0)] > 0.9 && s.bands[15] == 0.0, "{s:?}");
    }
}

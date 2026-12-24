//! Loopback capture of the default output, FFT, 16 smoothed bands at about 30 Hz. Emits SysEvent::Spectrum.

use super::audio::{default_device, device_id, enumerator, spawn, DeviceWatch, Msg};
use crate::provider::{Provider, Sink};
use crate::util::worker::WorkerSink;
use isle_core::dsp::Analyzer;
use isle_core::sys::{Spectrum, SysEvent};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::{Error, Result};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};

const FRAME: Duration = Duration::from_micros(33_333);
const QUIET_POLL: Duration = Duration::from_millis(50);
/// A driver may hand over packets further apart than our frames; a longer gap means nothing plays.
const PACKET_GAP: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(1);
/// 200 ms in 100 ns units; far more than one quiet poll.
const BUFFER: i64 = 2_000_000;

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    spawn("spectrum", sink, |_| false, run)
}

fn run(sink: WorkerSink, tx: Sender<Msg>, rx: Receiver<Msg>) -> Result<()> {
    let devices = enumerator()?;
    let _watch = DeviceWatch::new(&devices, tx)?;
    let mut tap = Tap { devices, capture: None, retry_at: Instant::now(), warned: false };
    let mut was_silent = None;
    let mut next = Instant::now();
    loop {
        let frame = tap.frame();
        let silent = frame.silent;
        if !(silent && was_silent == Some(true)) {
            sink.send(SysEvent::Spectrum(frame));
        }
        was_silent = Some(silent);

        // `max` drops frames missed in a stall instead of catching up in a burst. A single wait can be
        // late by one tick of the system clock, but `next` does not move with it, so 30 Hz holds on average.
        next = if silent { Instant::now() + QUIET_POLL } else { (next + FRAME).max(Instant::now()) };
        let first = rx.recv_timeout(next.saturating_duration_since(Instant::now())).ok();
        for msg in first.into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Stop => return Ok(()),
                Msg::Devices if tap.default_moved() => tap.rebind(),
                _ => {}
            }
        }
    }
}

fn silence() -> Spectrum {
    Spectrum { bands: vec![0.0; Spectrum::BANDS], level: 0.0, silent: true }
}

/// The capture, and what it takes to get it back when the device goes away.
struct Tap {
    devices: IMMDeviceEnumerator,
    capture: Option<Capture>,
    retry_at: Instant,
    /// The unsupported-format warning has been logged; binding is retried every second.
    warned: bool,
}

impl Tap {
    fn frame(&mut self) -> Spectrum {
        if self.capture.is_none() && Instant::now() >= self.retry_at {
            self.rebind();
        }
        match self.capture.as_mut().map(Capture::frame) {
            Some(Ok(frame)) => return frame,
            Some(Err(e)) => self.lost(e),
            None => {}
        }
        silence()
    }

    /// Any read error: AUDCLNT_E_DEVICE_INVALIDATED (unplugged, or its format changed), or the
    /// audio service restarting. The next frame binds again; `retry_at` still stands, so a device
    /// that opens but keeps failing is tried once a second at most.
    fn lost(&mut self, e: Error) {
        log::info!("spectrum: lost the output device: {e}");
        self.capture = None;
    }

    fn default_moved(&self) -> bool {
        let default = default_device(&self.devices, eRender).and_then(|d| device_id(&d)).ok();
        default.as_ref() != self.capture.as_ref().map(|c| &c.id)
    }

    /// Drops the current capture and taps whatever is the default output now.
    fn rebind(&mut self) {
        self.capture = None; // releases the old device before opening the new one
        self.retry_at = Instant::now() + RETRY;
        match default_device(&self.devices, eRender).and_then(|d| Capture::open(&d)) {
            Ok(c) => self.capture = Some(c),
            Err(e) if e.code() == AUDCLNT_E_UNSUPPORTED_FORMAT && !self.warned => {
                self.warned = true;
                log::warn!("spectrum: the default output does not mix in 32-bit float, so there are no bars: {e}");
            }
            Err(e) => log::debug!("spectrum: no output to listen to: {e}"),
        }
    }
}

struct Capture {
    id: String,
    client: IAudioClient,
    packets: IAudioCaptureClient,
    channels: usize,
    analyzer: Analyzer,
    /// The last frame was silent, and only silence has come in since.
    silent: bool,
    mono: Vec<f32>,
    /// When a packet last arrived, and up to when the analyzer has been given audio or silence.
    packet_at: Instant,
    fed_at: Instant,
    sample_rate: u32,
}

impl Capture {
    fn open(device: &IMMDevice) -> Result<Capture> {
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let (channels, sample_rate, float) = ((*format).nChannels, (*format).nSamplesPerSec, is_f32(format));
            let ready = if float && channels > 0 {
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, BUFFER, 0, format, None)
            } else {
                // The shared-mode engine always mixes in 32-bit float, so this is not expected.
                Err(Error::from_hresult(AUDCLNT_E_UNSUPPORTED_FORMAT))
            };
            CoTaskMemFree(Some(format as _));
            ready?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Capture {
                id: device_id(device)?,
                client,
                packets,
                channels: channels as usize,
                analyzer: Analyzer::new(sample_rate),
                silent: false,
                mono: Vec::new(),
                packet_at: Instant::now(),
                fed_at: Instant::now(),
                sample_rate,
            })
        }
    }

    fn frame(&mut self) -> Result<Spectrum> {
        self.mono.clear();
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.mono.resize(self.mono.len() + frames as usize, 0.0);
                } else {
                    let samples = std::slice::from_raw_parts(data as *const f32, frames as usize * self.channels);
                    mix_down(samples, self.channels, &mut self.mono);
                }
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        let now = Instant::now();
        if self.mono.is_empty() {
            let gap = silence_due(now - self.packet_at, now - self.fed_at);
            self.mono.resize((gap.as_secs_f32() * self.sample_rate as f32) as usize, 0.0);
        } else {
            self.packet_at = now;
        }
        if !self.mono.is_empty() {
            self.fed_at = now;
        }
        self.silent &= self.mono.iter().all(|sample| *sample == 0.0);
        if self.silent {
            return Ok(silence()); // no transform needed to know what comes of it
        }
        self.analyzer.push(&self.mono);
        let frame = self.analyzer.frame();
        self.silent = frame.silent;
        Ok(frame)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Loopback delivers nothing at all while nothing plays, yet time still passes for the bars: how
/// much silence to stand in for an empty read. Capped, because a PC can sleep for hours in between.
fn silence_due(since_packet: Duration, since_fed: Duration) -> Duration {
    if since_packet < PACKET_GAP {
        Duration::ZERO
    } else {
        since_fed.min(PACKET_GAP * 2)
    }
}

/// From the front left and right, the first two channels of every layout: music sent to a 5.1 or 7.1
/// device is in those alone, and an average over all of them would make it look quiet.
fn mix_down(interleaved: &[f32], channels: usize, mono: &mut Vec<f32>) {
    let front = channels.min(2);
    mono.extend(interleaved.chunks_exact(channels).map(|f| f[..front].iter().sum::<f32>() / front as f32));
}

/// `format` must point at a complete format, including the extension its tag promises.
unsafe fn is_f32(format: *const WAVEFORMATEX) -> bool {
    let (tag, bits) = ((*format).wFormatTag as u32, (*format).wBitsPerSample);
    let float = match tag {
        WAVE_FORMAT_EXTENSIBLE => {
            let sub = (*(format as *const WAVEFORMATEXTENSIBLE)).SubFormat;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        }
        _ => tag == WAVE_FORMAT_IEEE_FLOAT,
    };
    float && bits == 32
}

#[cfg(test)]
mod tests {
    use super::super::audio::with_com;
    use super::*;

    #[test]
    fn mixes_the_front_channels_down_evenly() {
        let mut mono = vec![9.0];
        mix_down(&[1.0, 0.0, -0.5, 0.5], 2, &mut mono);
        assert_eq!(mono, [9.0, 0.5, 0.0]);
        mono.clear();
        mix_down(&[1.0, 0.5, 0.0, 0.0, 0.0, 0.0], 6, &mut mono);
        mix_down(&[0.25], 1, &mut mono);
        assert_eq!(mono, [0.75, 0.25], "5.1, then mono");
    }

    #[test]
    fn a_short_gap_between_packets_is_not_silence() {
        let ms = Duration::from_millis;
        assert_eq!(silence_due(ms(66), ms(66)), ms(0));
        assert_eq!(silence_due(ms(100), ms(100)), ms(100));
        assert_eq!(silence_due(ms(133), ms(33)), ms(33));
        assert_eq!(silence_due(ms(3_600_000), ms(3_600_000)), ms(200));
    }

    /// Needs an output device. Losing the device mid-capture must end in a working capture again.
    #[test]
    #[ignore = "opens this machine's default output"]
    fn rebinds_after_losing_the_device() {
        with_com(|| {
            let mut tap = Tap { devices: enumerator().unwrap(), capture: None, retry_at: Instant::now(), warned: false };
            tap.frame();
            let id = tap.capture.as_ref().expect("first bind").id.clone();
            assert!(!tap.default_moved());

            for _ in 0..5 {
                tap.rebind();
                tap.capture.as_mut().expect("direct rebind").frame().expect("reads after a rebind");
            }

            tap.lost(AUDCLNT_E_DEVICE_INVALIDATED.into());
            assert!(tap.capture.is_none() && tap.default_moved());
            let start = Instant::now();
            while tap.capture.is_none() && start.elapsed() < Duration::from_secs(2) {
                tap.frame();
                std::thread::sleep(QUIET_POLL);
            }
            println!("back on {id} after {:?}", start.elapsed());
            assert_eq!(tap.capture.as_ref().expect("bound again").id, id);
        });
    }
}

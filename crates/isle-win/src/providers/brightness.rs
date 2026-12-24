//! Monitor brightness over DDC/CI. Emits SysEvent::Brightness; executes SetBrightness.
//!
//! DDC traffic makes some monitors flicker, so levels are read only at start, after a set,
//! and when the set of monitors changes. The 2 s check for that change never talks DDC.

use crate::provider::{Provider, Sink};
use crate::util::strings::from_wide;
use crate::util::worker::{Worker, WorkerSink};
use isle_core::sys::{BrightnessState, Command, MonitorBrightness, SysEvent};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{Result, BOOL, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;

const SET_INTERVAL: Duration = Duration::from_millis(100);
const DISPLAY_CHECK: Duration = Duration::from_secs(2);
/// A monitor needs a moment before it reports a level it was just given.
const READ_BACK: Duration = Duration::from_millis(50);
const MAX_WAIT: Duration = Duration::from_secs(60);

struct Brightness {
    /// Dropped first: silent before the lost sender wakes the thread.
    worker: Worker,
    tx: Sender<(String, f32)>,
}

/// One conversation with the monitors at a time: a new thread waits for the last one to finish its own.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

impl Provider for Brightness {
    fn command(&mut self, cmd: &Command) {
        if let Command::SetBrightness { monitor, level } = cmd {
            let _ = self.tx.send((monitor.clone(), *level));
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn("brightness", sink, move |sink| run(&sink, rx))?;
    Ok(Box::new(Brightness { worker, tx }))
}

/// Keeps only the newest level per monitor and spaces the sets out.
#[derive(Default)]
struct Coalescer {
    pending: HashMap<String, f32>,
    last: Option<Instant>,
}

impl Coalescer {
    fn push(&mut self, monitor: String, level: f32) {
        if level.is_finite() {
            self.pending.insert(monitor, level.clamp(0.0, 1.0));
        }
    }

    /// When the next set may go out; None if nothing is waiting.
    fn wait(&self, now: Instant) -> Option<Duration> {
        let due = self.last.map_or(now, |last| last + SET_INTERVAL);
        (!self.pending.is_empty()).then(|| due.saturating_duration_since(now))
    }

    fn take(&mut self, now: Instant) -> Option<(String, f32)> {
        if self.wait(now)? > Duration::ZERO {
            return None;
        }
        let monitor = self.pending.keys().next()?.clone();
        self.pending.remove_entry(&monitor)
    }

    /// Carries out the next set, if one is due. Returns its monitor and whether a newer level
    /// for it came in meanwhile (DDC is slow, sliders are not).
    fn run_next(&mut self, rx: &Receiver<(String, f32)>, set: impl FnOnce(&str, f32)) -> Option<(String, bool)> {
        self.drain(rx);
        let (monitor, level) = self.take(Instant::now())?;
        set(&monitor, level);
        self.last = Some(Instant::now());
        self.drain(rx);
        let superseded = self.pending.contains_key(&monitor);
        Some((monitor, superseded))
    }

    fn drain(&mut self, rx: &Receiver<(String, f32)>) {
        for (monitor, level) in rx.try_iter() {
            self.push(monitor, level);
        }
    }
}

/// When to ask a silent monitor again: after 2 s, 4 s and so on, up to once a minute.
struct Backoff {
    wait: Duration,
    at: Instant,
}

impl Backoff {
    fn new(now: Instant) -> Backoff {
        Backoff { wait: DISPLAY_CHECK, at: now + DISPLAY_CHECK }
    }

    /// Whether it is time. If so, the next time is set.
    fn due(&mut self, now: Instant) -> bool {
        let due = now >= self.at;
        if due {
            self.wait = (self.wait * 2).min(MAX_WAIT);
            self.at = now + self.wait;
        }
        due
    }
}

fn to_level(min: u32, current: u32, max: u32) -> f32 {
    (current.saturating_sub(min) as f32 / max.saturating_sub(min).max(1) as f32).min(1.0)
}

fn to_raw(min: u32, level: f32, max: u32) -> u32 {
    min + (level * max.saturating_sub(min) as f32).round() as u32
}

struct PhysicalMonitor {
    handle: HANDLE,
    range: (u32, u32),
    state: MonitorBrightness,
}

impl PhysicalMonitor {
    fn read(&mut self, stopped: &AtomicBool) -> bool {
        // DDC/CI replies get lost now and then, so one failure means little.
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(50));
            }
            if stopped.load(Ordering::Relaxed) {
                return false;
            }
            let (mut min, mut current, mut max) = (0, 0, 0);
            if unsafe { GetMonitorBrightness(self.handle, &mut min, &mut current, &mut max) } != 0 && max > min {
                log::debug!("brightness: {} reads {current} in {min}..={max}", self.state.name);
                self.range = (min, max);
                self.state.level = to_level(min, current, max);
                return true;
            }
        }
        false
    }

    fn set(&self, level: f32, stopped: &AtomicBool) -> bool {
        let raw = to_raw(self.range.0, level, self.range.1);
        log::debug!("brightness: setting {} to {raw}", self.state.name);
        !stopped.load(Ordering::Relaxed) && unsafe { SetMonitorBrightness(self.handle, raw) } != 0
    }
}

impl Drop for PhysicalMonitor {
    fn drop(&mut self) {
        let _ = unsafe { DestroyPhysicalMonitor(self.handle) };
    }
}

/// Each display with the monitors on it that answer DDC/CI.
type Slots<M> = Vec<(Display, Vec<M>)>;

/// Matches the slots to the displays there are now. Monitors that already answered are kept
/// open and not asked again; only displays without one go through `open`.
fn refresh<M>(slots: Slots<M>, displays: Vec<Display>, mut open: impl FnMut(&Display) -> Vec<M>) -> Slots<M> {
    let mut old = slots;
    displays
        .into_iter()
        .map(|display| {
            let kept = old.iter_mut().find(|(d, _)| *d == display).map(|(_, m)| std::mem::take(m)).unwrap_or_default();
            let monitors = if kept.is_empty() { open(&display) } else { kept };
            (display, monitors)
        })
        .collect()
}

fn run(sink: &WorkerSink, rx: Receiver<(String, f32)>) {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let stopped = sink.stop_flag();
    let open = |display: &Display| open_monitors(display, stopped);
    let mut slots = refresh(Vec::new(), active_displays(), open);
    let mut sent = None;
    let mut sets = Coalescer::default();
    // A monitor that is asleep or still waking up does not answer DDC, so a silent one is asked again.
    let mut again = Backoff::new(Instant::now());
    let mut next_check = Instant::now() + DISPLAY_CHECK;
    loop {
        let state = BrightnessState {
            monitors: slots.iter().flat_map(|(_, monitors)| monitors).map(|m| m.state.clone()).collect(),
        };
        if stopped.load(Ordering::Relaxed) {
            return;
        }
        if sent.as_ref() != Some(&state) {
            sink.send(SysEvent::Brightness(state.clone()));
            sent = Some(state);
        }

        let now = Instant::now();
        let wait = sets.wait(now).unwrap_or(DISPLAY_CHECK).min(next_check.saturating_duration_since(now));
        match rx.recv_timeout(wait) {
            Ok((monitor, level)) => sets.push(monitor, level),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        let mut accepted = false;
        let done = sets.run_next(&rx, |id, level| {
            if let Some(monitor) = slots.iter().flat_map(|(_, m)| m).find(|m| m.state.id == id) {
                accepted = monitor.set(level, stopped);
            }
        });
        if let Some((id, superseded)) = done {
            if !superseded {
                // Whatever came of it: the island has shown the new level already, and learns only from
                // a report that the monitor did not take it.
                sent = None;
                std::thread::sleep(READ_BACK);
            }
            for (display, monitors) in &mut slots {
                let Some(monitor) = monitors.iter_mut().find(|m| m.state.id == id) else { continue };
                // While a slider is moving, reading back would only report levels it already left.
                if !accepted || (!superseded && !monitor.read(stopped)) {
                    monitors.clear();
                    *monitors = open(display);
                    again = Backoff::new(Instant::now());
                }
            }
        }

        if Instant::now() >= next_check {
            next_check = Instant::now() + DISPLAY_CHECK;
            let displays = active_displays();
            if !slots.iter().map(|(d, _)| d).eq(&displays) {
                again = Backoff::new(Instant::now());
                slots = refresh(slots, displays, open);
            } else if slots.iter().any(|(_, m)| m.is_empty()) && again.due(Instant::now()) {
                slots = refresh(slots, displays, open);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Display {
    /// HMONITOR value.
    handle: isize,
    /// GDI name, `\\.\DISPLAY1`.
    device: String,
    /// The monitor's device path, which survives reboots, unlike the GDI name.
    path: String,
}

fn active_displays() -> Vec<Display> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the Vec below, which outlives the synchronous enumeration.
        let out = unsafe { &mut *(out.0 as *mut Vec<Display>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) }.as_bool() {
            let device = from_wide(&info.szDevice);
            out.push(Display { handle: monitor.0 as isize, path: interface_path(&device), device });
        }
        true.into()
    }
    let mut out: Vec<Display> = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut out as *mut _ as isize)) };
    out
}

/// The physical monitors behind a display that answer a brightness query.
fn open_monitors(display: &Display, stopped: &AtomicBool) -> Vec<PhysicalMonitor> {
    let Display { handle, device, path } = display;
    let handle = HMONITOR(*handle as *mut _);
    let mut count = 0;
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(handle, &mut count) }.is_err() || count == 0 {
        log::debug!("brightness: {device} has no physical monitor");
        return Vec::new();
    }
    let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
    if let Err(e) = unsafe { GetPhysicalMonitorsFromHMONITOR(handle, &mut physical) } {
        log::info!("brightness: {device}: {e}");
        return Vec::new();
    }
    let name = friendly_names().into_iter().find(|(known, _)| known.eq_ignore_ascii_case(path)).map(|(_, name)| name);
    let mut found = Vec::new();
    for (i, p) in physical.iter().enumerate() {
        let description = p.szPhysicalMonitorDescription; // copied out: the struct is packed
        let mut monitor = PhysicalMonitor {
            handle: p.hPhysicalMonitor,
            range: (0, 100),
            state: MonitorBrightness {
                id: if i == 0 { path.clone() } else { format!("{path}#{i}") },
                name: name.clone().unwrap_or_else(|| from_wide(&description)),
                level: 0.0,
            },
        };
        if monitor.read(stopped) {
            found.push(monitor);
        } else {
            log::debug!("brightness: {device} ({}) does not answer DDC/CI", monitor.state.name);
        }
    }
    found
}

fn interface_path(device: &str) -> String {
    let wide = crate::util::strings::wide(device);
    let mut info = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    let flags = EDD_GET_DEVICE_INTERFACE_NAME;
    match unsafe { EnumDisplayDevicesW(PCWSTR(wide.as_ptr()), 0, &mut info, flags) }.as_bool() {
        true => from_wide(&info.DeviceID),
        false => device.to_string(),
    }
}

/// (device path, model name from the EDID) of the active monitors.
fn friendly_names() -> Vec<(String, String)> {
    let (mut paths, mut modes) = (0, 0);
    let flags = QDC_ONLY_ACTIVE_PATHS;
    if unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    let (path_ptr, mode_ptr) = (path_info.as_mut_ptr(), mode_info.as_mut_ptr());
    if unsafe { QueryDisplayConfig(flags, &mut paths, path_ptr, &mut modes, mode_ptr, None) } != ERROR_SUCCESS {
        return Vec::new();
    }
    path_info.truncate(paths as usize);
    path_info
        .iter()
        .filter_map(|path| {
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target.header.adapterId = path.targetInfo.adapterId;
            target.header.id = path.targetInfo.id;
            let status = unsafe { DisplayConfigGetDeviceInfo(&mut target as *mut _ as *mut _) };
            let name = from_wide(&target.monitorFriendlyDeviceName);
            (status == 0 && !name.is_empty()).then(|| (from_wide(&target.monitorDevicePath), name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_coalesce_to_one_per_100_ms() {
        let (mut c, t0) = (Coalescer::default(), Instant::now());
        let ms = Duration::from_millis;
        assert_eq!(c.wait(t0), None);
        c.push("a".into(), 0.2);
        assert_eq!(c.wait(t0), Some(Duration::ZERO));
        assert_eq!(c.take(t0), Some(("a".into(), 0.2)));
        c.last = Some(t0);
        for level in [0.3, 0.4, 0.5] {
            c.push("a".into(), level);
        }
        assert_eq!(c.take(t0 + ms(99)), None);
        assert_eq!(c.wait(t0 + ms(40)), Some(ms(60)));
        assert_eq!(c.take(t0 + ms(100)), Some(("a".into(), 0.5)));
        assert_eq!(c.take(t0 + ms(500)), None);
        c.push("a".into(), f32::NAN);
        assert_eq!(c.wait(t0), None);
        c.push("a".into(), 7.0);
        assert_eq!(c.take(t0 + ms(500)), Some(("a".into(), 1.0)));
    }

    /// A slider that moves faster than DDC: only the newest position is ever sent.
    #[test]
    fn slow_sets_skip_the_positions_in_between() {
        let (tx, rx) = mpsc::channel();
        let queue = |levels: &[f32]| levels.iter().for_each(|l| tx.send(("a".to_string(), *l)).unwrap());
        let (mut c, mut done) = (Coalescer::default(), Vec::new());
        queue(&[0.1, 0.2, 0.3]);
        let first = c.run_next(&rx, |_, level| {
            done.push(level);
            queue(&[0.4, 0.5, 0.6]);
            std::thread::sleep(SET_INTERVAL + Duration::from_millis(20)); // slower than the interval
        });
        assert_eq!(first, Some(("a".into(), true)), "a newer level waits: do not read back");
        assert_eq!(c.run_next(&rx, |_, _| panic!("too soon after the last set")), None);
        std::thread::sleep(SET_INTERVAL);
        assert_eq!(c.run_next(&rx, |_, level| done.push(level)), Some(("a".into(), false)));
        assert_eq!(done, [0.3, 0.6]);
    }

    #[test]
    fn a_silent_monitor_is_asked_less_and_less_often_but_never_given_up() {
        let start = Instant::now();
        let mut again = Backoff::new(start);
        let asked: Vec<u64> = (0..300).filter(|s| again.due(start + Duration::from_secs(*s))).collect();
        assert_eq!(asked, [2, 6, 14, 30, 62, 122, 182, 242]);
    }

    #[test]
    fn only_silent_displays_are_asked_again() {
        let display = |n: isize| Display { handle: n, device: format!("D{n}"), path: format!("P{n}") };
        let asked = std::cell::RefCell::new(Vec::new());
        // Display 2 is virtual: it never answers.
        let open = |d: &Display| {
            asked.borrow_mut().push(d.handle);
            if d.handle == 2 { vec![] } else { vec![d.handle] }
        };
        let slots = refresh(Vec::new(), vec![display(1), display(2)], open);
        assert_eq!(asked.take(), [1, 2]);
        let slots = refresh(slots, vec![display(1), display(2)], open);
        assert_eq!(asked.take(), [2]);
        let slots = refresh(slots, vec![display(3), display(1)], open);
        assert_eq!(asked.take(), [3]);
        assert_eq!(slots, [(display(3), vec![3]), (display(1), vec![1])]);
    }

    /// Setting a monitor to the level it reported must not move it.
    #[test]
    fn level_round_trips_to_the_same_raw_value() {
        for (min, max) in [(0, 100), (10, 90), (0, 255), (0, 65535)] {
            for raw in min..=max {
                assert_eq!(to_raw(min, to_level(min, raw, max), max), raw);
            }
        }
    }

    /// Diagnostic for real hardware: writes each monitor's current value back to it.
    /// `cargo test -p isle-win same_value -- --ignored --nocapture`
    #[test]
    #[ignore = "talks to the connected monitors"]
    fn same_value() {
        let go = AtomicBool::new(false);
        for mut m in active_displays().iter().flat_map(|d| open_monitors(d, &go)) {
            let (min, max) = m.range;
            let (level, raw) = (m.state.level, to_raw(min, m.state.level, max));
            let set = unsafe { SetMonitorBrightness(m.handle, raw) };
            assert!(m.read(&go));
            println!("{}: {raw} in {min}..={max}, set returned {set}, then reads {}", m.state.name, m.state.level);
            assert_eq!(m.state.level, level);
        }
    }
}

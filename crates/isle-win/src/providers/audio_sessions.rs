//! Per-app mixer sessions on the default output. Emits SysEvent::AudioSessions; executes SetAppVolume/SetAppMute.

use super::audio::{default_device, enumerator, spawn, take_string, Msg};
use crate::provider::{Provider, Sink};
use crate::util::apps;
use crate::util::worker::WorkerSink;
use isle_core::image::SharedImage;
use isle_core::sys::{AppAudio, AudioSessions, Command, SysEvent};
use std::collections::HashMap;
use std::ptr::null;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;

const ICON_PX: u32 = 64;

/// How long an app counts as active after its last sound: spans one quiet snapshot.
const HOLD: Duration = Duration::from_millis(2500);

/// What is remembered about each process in the latest snapshot.
struct App {
    name: String,
    icon: Option<SharedImage>,
    heard: Option<Instant>,
}

type Apps = HashMap<u32, App>;

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    spawn("audio-sessions", sink, wants, |sink, _, rx| run(sink, rx))
}

fn wants(cmd: &Command) -> bool {
    matches!(cmd, Command::SetAppVolume { .. } | Command::SetAppMute { .. })
}

fn run(sink: WorkerSink, rx: Receiver<Msg>) -> Result<()> {
    let devices = enumerator()?;
    let mut apps = Apps::new();
    let mut last = None;
    let mut last_error = None;
    loop {
        let (found, error) = match snapshot(&devices, &mut apps) {
            Ok(found) => (found, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        // Having no output device is normal. Anything else is logged when it starts, not every second.
        let code = error.as_ref().map(|e| e.code()).filter(|c| *c != ERROR_NOT_FOUND.to_hresult());
        if let (Some(e), true) = (&error, code.is_some() && code != last_error) {
            log::warn!("reading the volume mixer: {e}");
        }
        last_error = code;
        let now = AudioSessions { apps: found };
        if last.as_ref() != Some(&now) {
            sink.send(SysEvent::AudioSessions(now.clone()));
            last = Some(now);
        }
        let first = rx.recv_timeout(Duration::from_secs(1));
        for msg in newest(first.into_iter().chain(rx.try_iter())) {
            let done = match msg {
                Msg::Stop => return Ok(()),
                Msg::Command(Command::SetAppVolume { pid, level }) => {
                    for_app(&devices, pid, |v| unsafe { v.SetMasterVolume(level.clamp(0.0, 1.0), null()) })
                }
                Msg::Command(Command::SetAppMute { pid, muted }) => {
                    for_app(&devices, pid, |v| unsafe { v.SetMute(muted, null()) })
                }
                _ => Ok(()),
            };
            if let Err(e) = done {
                log::warn!("app volume: {e}");
            }
        }
    }
}

/// Without the levels that a later one for the same app overtakes: a drag sends one per frame, and
/// each costs a walk over all sessions.
fn newest(msgs: impl Iterator<Item = Msg>) -> Vec<Msg> {
    let mut kept: Vec<Msg> = Vec::new();
    for msg in msgs {
        if let Msg::Command(Command::SetAppVolume { pid, .. }) = msg {
            kept.retain(|m| !matches!(m, Msg::Command(Command::SetAppVolume { pid: p, .. }) if *p == pid));
        }
        kept.push(msg);
    }
    kept
}

/// Every live session on the default output, with its process id (0 for system sounds).
fn sessions(devices: &IMMDeviceEnumerator) -> Result<Vec<(u32, IAudioSessionControl2)>> {
    unsafe {
        // A new manager each time follows the default device and sees sessions opened since.
        let manager: IAudioSessionManager2 = default_device(devices, eRender)?.Activate(CLSCTX_ALL, None)?;
        let list = manager.GetSessionEnumerator()?;
        let mut found = Vec::new();
        for i in 0..list.GetCount()? {
            let Ok(session) = list.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
            if session.GetState().is_ok_and(|s| s != AudioSessionStateExpired) {
                let system = session.IsSystemSoundsSession().0 == 0;
                let pid = if system { Ok(0) } else { session.GetProcessId() };
                match pid {
                    // Our own loopback capture is not an app the user wants in the mixer.
                    Ok(pid) if pid != std::process::id() => found.push((pid, session)),
                    Ok(_) => {}
                    Err(e) => log::debug!("audio session without a process: {e}"),
                }
            }
        }
        Ok(found)
    }
}

fn for_app(devices: &IMMDeviceEnumerator, pid: u32, set: impl Fn(&ISimpleAudioVolume) -> Result<()>) -> Result<()> {
    for (_, session) in sessions(devices)?.iter().filter(|(p, _)| *p == pid) {
        set(&session.cast()?)?;
    }
    Ok(())
}

/// One session's numbers.
struct Reading {
    pid: u32,
    level: f32,
    muted: bool,
    /// Loudest sample just now, 0..=1.
    peak: f32,
}

fn read(pid: u32, session: &IAudioSessionControl2) -> Result<Reading> {
    let volume: ISimpleAudioVolume = session.cast()?;
    let meter: IAudioMeterInformation = session.cast()?;
    unsafe {
        Ok(Reading {
            pid,
            level: volume.GetMasterVolume()?,
            muted: volume.GetMute()?.as_bool(),
            peak: meter.GetPeakValue()?,
        })
    }
}

fn snapshot(devices: &IMMDeviceEnumerator, known: &mut Apps) -> Result<Vec<AppAudio>> {
    let sessions = sessions(devices)?;
    for (pid, session) in &sessions {
        known.entry(*pid).or_insert_with(|| identify(*pid, session));
    }
    // Windows reuses process ids, so forget the ones that are gone.
    known.retain(|pid, _| sessions.iter().any(|(p, _)| p == pid));
    Ok(merge(sessions.iter().map(|(pid, s)| read(*pid, s)), known, Instant::now()))
}

/// One entry per process, since commands set all of an app's sessions together. A session that
/// cannot be read (it may have just closed) is left out without hiding the others.
fn merge(readings: impl Iterator<Item = Result<Reading>>, known: &mut Apps, now: Instant) -> Vec<AppAudio> {
    let mut out: Vec<AppAudio> = Vec::new();
    for reading in readings {
        let r = match reading {
            Ok(r) => r,
            Err(e) => {
                log::debug!("skipping an audio session: {e}");
                continue;
            }
        };
        let Some(app) = known.get_mut(&r.pid) else { continue };
        if r.peak > 0.0 {
            app.heard = Some(now);
        }
        let active = app.heard.is_some_and(|t| now - t < HOLD);
        if let Some(seen) = out.iter_mut().find(|a| a.pid == r.pid) {
            seen.active |= active;
            seen.muted &= r.muted;
            seen.level = seen.level.max(r.level);
        } else {
            let (app_name, icon) = (app.name.clone(), app.icon.clone());
            out.push(AppAudio { pid: r.pid, app_name, icon, level: r.level, muted: r.muted, active });
        }
    }
    // The session order is not stable, and a reordered list would look like a change.
    out.sort_by_key(|a| a.pid);
    out
}

fn identify(pid: u32, session: &IAudioSessionControl2) -> App {
    let (name, icon) = name_and_icon(pid, session);
    App { name, icon, heard: None }
}

fn name_and_icon(pid: u32, session: &IAudioSessionControl2) -> (String, Option<SharedImage>) {
    if pid == 0 {
        return ("System sounds".into(), None);
    }
    if let Some(exe) = apps::exe_for_pid(pid) {
        return (apps::name_for_exe(&exe), apps::icon_for_exe(&exe, ICON_PX));
    }
    let name = unsafe { session.GetDisplayName() }.map(take_string).unwrap_or_default();
    (if name.is_empty() { "Unknown app".into() } else { name }, None)
}

#[cfg(test)]
mod tests {
    use super::super::audio::with_com;
    use super::*;

    fn known(pids: &[u32]) -> Apps {
        pids.iter().map(|p| (*p, App { name: format!("app {p}"), icon: None, heard: None })).collect()
    }

    fn reading(pid: u32, level: f32, peak: f32) -> Result<Reading> {
        Ok(Reading { pid, level, muted: false, peak })
    }

    #[test]
    fn only_the_newest_level_of_each_app_is_set() {
        let level = |pid, level| Msg::Command(Command::SetAppVolume { pid, level });
        let mute = |pid| Msg::Command(Command::SetAppMute { pid, muted: true });
        let sent = [level(1, 0.1), level(2, 0.5), mute(1), level(1, 0.2), level(1, 0.3)];
        let left: Vec<_> = newest(sent.into_iter())
            .into_iter()
            .map(|msg| match msg {
                Msg::Command(Command::SetAppVolume { pid, level }) => (pid, Some(level)),
                Msg::Command(Command::SetAppMute { pid, .. }) => (pid, None),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(left, [(2, Some(0.5)), (1, None), (1, Some(0.3))]);
    }

    #[test]
    fn one_unreadable_session_does_not_hide_the_others() {
        let gone = Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
        let apps = merge([reading(1, 1.0, 0.0), gone, reading(2, 1.0, 0.0)].into_iter(), &mut known(&[1, 2]), Instant::now());
        assert_eq!(apps.iter().map(|a| a.pid).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn sessions_of_one_app_merge_the_same_way_in_any_order() {
        let now = Instant::now();
        let a = merge([reading(1, 0.2, 0.0), reading(1, 0.8, 0.5)].into_iter(), &mut known(&[1]), now);
        let b = merge([reading(1, 0.8, 0.5), reading(1, 0.2, 0.0)].into_iter(), &mut known(&[1]), now);
        assert_eq!(a, b);
        assert_eq!((a.len(), a[0].level, a[0].active), (1, 0.8, true));
    }

    #[test]
    fn active_means_heard_lately() {
        let (mut apps, start) = (known(&[1]), Instant::now());
        let mut active_at = |peak, ms| {
            merge([reading(1, 1.0, peak)].into_iter(), &mut apps, start + Duration::from_millis(ms))[0].active
        };
        assert!(!active_at(0.0, 0), "a running but silent stream");
        assert!(active_at(0.3, 1000));
        assert!(active_at(0.0, 3000), "one or two quiet snapshots");
        assert!(!active_at(0.0, 4000));
    }

    /// Writes one silent app's level and mute back unchanged, through the same path as the commands.
    #[test]
    #[ignore = "talks to this machine's mixer"]
    fn writes_an_app_volume_back_unchanged() {
        with_com(|| {
            let devices = enumerator().unwrap();
            let read = || snapshot(&devices, &mut Apps::new()).unwrap();
            // Several sessions under one pid may differ, and writing would level them.
            let pids: Vec<u32> = sessions(&devices).unwrap().iter().map(|s| s.0).collect();
            let single = |pid| pids.iter().filter(|p| **p == pid).count() == 1;
            let Some(app) = read().into_iter().find(|a| !a.active && single(a.pid)) else {
                println!("no idle app with one session; not touching any");
                return;
            };
            for_app(&devices, app.pid, |v| unsafe { v.SetMasterVolume(app.level, null()) }).unwrap();
            for_app(&devices, app.pid, |v| unsafe { v.SetMute(app.muted, null()) }).unwrap();
            let after = read().into_iter().find(|a| a.pid == app.pid).unwrap();
            println!("{app:?} -> {after:?}");
            assert_eq!((after.level, after.muted), (app.level, app.muted));
        });
    }
}

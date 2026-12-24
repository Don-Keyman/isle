//! System media transport sessions (GSMTC): metadata, cover art, timeline, status. Emits SysEvent::Media; executes Command::Media.
//!
//! Windows' change events only say that something changed. They land in one queue, and the
//! worker thread re-reads everything once a burst of them has settled.

use crate::provider::{Provider, Sink};
use crate::util::winrt_image::{try_decode, wait};
use crate::util::worker::{Worker, WorkerSink};
use isle_core::image::SharedImage;
use isle_core::sys::{
    Command, MediaAction, MediaCaps, MediaSession, MediaState, PlaybackStatus, SysEvent,
};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use windows::core::{Error, Result, RuntimeType, HRESULT, HSTRING};
use windows::Foundation::{DateTime, TypedEventHandler};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as WinStatus,
};
use windows::Win32::Foundation::{ERROR_TIMEOUT, RPC_E_DISCONNECTED, RPC_E_SERVER_DIED, RPC_E_SERVER_DIED_DNE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IShellItem, SHCreateItemInKnownFolder, KF_FLAG_DONT_VERIFY, SIGDN_NORMALDISPLAY,
};

const COALESCE: Duration = Duration::from_millis(80);
const ART_PX: u32 = 256;
const TICKS_PER_SEC: f64 = 1e7;
/// Timeline reports closer than this to what the core already extrapolates are not news.
const POSITION_TOLERANCE: f64 = 0.25;
/// Longer "tracks" are nonsense from the source, not media.
const MAX_SECS: f64 = 48.0 * 3600.0;
/// Failed reads in a row that schedule another try. After that, only events cause one.
const RETRIES: u32 = 5;
/// A session manager that no longer works is opened again at most this often.
const REOPEN: Duration = Duration::from_secs(1);

/// As a failed call reports it. (The windows crate has the plain number, under a feature of its own.)
const RPC_S_SERVER_UNAVAILABLE: HRESULT = HRESULT(0x800706BA_u32 as i32);

enum Msg {
    /// Timeline, playback status or the current session changed.
    Changed,
    SessionsChanged,
    /// Metadata or cover art of the session with this id changed.
    PropertiesChanged(String),
    Command(String, MediaAction),
    Stop,
}

struct Media {
    tx: Sender<Msg>,
    worker: Worker,
}

impl Provider for Media {
    fn command(&mut self, cmd: &Command) {
        if let Command::Media { session, action } = cmd {
            let _ = self.tx.send(Msg::Command(session.clone(), *action));
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.worker.signal();
        let _ = self.tx.send(Msg::Stop);
    }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    let worker = Worker::spawn("media", sink, move |sink| {
        if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            log::warn!("media: no WinRT: {e}");
            return;
        }
        run(sink, events, rx);
        unsafe { RoUninitialize() };
    })?;
    Ok(Box::new(Media { tx, worker }))
}

/// Keeps trying until the session manager opens. None: told to stop first.
/// While any media app is frozen, Windows makes each try take 10 s and then fail.
fn open_manager(tx: &Sender<Msg>, rx: &Receiver<Msg>) -> Option<Hub> {
    let mut retry = Retry::default();
    loop {
        match Hub::open(tx) {
            Ok(hub) => return Some(hub),
            Err(e) => log::warn!("media: session manager not available yet: {e}"),
        }
        let next = retry.failed(false);
        loop {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return None,
                Ok(_) => {} // nothing to command yet
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
    }
}

fn run(sink: WorkerSink, tx: Sender<Msg>, rx: Receiver<Msg>) {
    let Some(hub) = open_manager(&tx, &rx) else { return };
    let mut reader = Reader {
        hub,
        opened: Instant::now(),
        lost: false,
        tx,
        hooked: Vec::new(),
        rehook: true,
        rehook_retry: Retry::default(),
        tracks: Vec::new(),
        names: HashMap::new(),
    };
    let mut sent: Option<(Instant, MediaState)> = None;
    let mut due = Some(Instant::now());
    loop {
        if reader.lost {
            let again = reader.opened + REOPEN;
            if Instant::now() < again {
                due = Some(due.map_or(again, |t| t.max(again)));
            } else if let Err(e) = reader.reopen() {
                log::warn!("media: the session manager is gone: {e}");
                // Better nothing than a track that cannot be paused, for as long as this takes.
                sent = None;
                sink.send(SysEvent::Media(MediaState::default()));
                let Some(hub) = open_manager(&reader.tx, &rx) else { return };
                reader.use_hub(hub);
                due = Some(Instant::now());
            }
        }
        let msg = match due {
            Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match msg {
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Msg::Command(id, action)) => {
                if reader.execute(&id, action) {
                    continue;
                }
                // What the island shows is not what is there: look again.
            }
            Ok(Msg::Changed) => {}
            Ok(Msg::SessionsChanged) => {
                reader.rehook = true;
                reader.rehook_retry.renew();
            }
            Ok(Msg::PropertiesChanged(id)) => {
                for h in reader.hooked.iter_mut().filter(|h| h.id == id) {
                    h.stale = true;
                    h.retry.renew();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let first = reader.rehook;
                let Some((at, state)) = reader.read(&sink) else { break };
                due = if reader.lost { Some(Instant::now()) } else { reader.next_retry() };
                // A new manager is asked before anything is taken off the island. If that one has the
                // same trouble, it is a single session's, and the others are shown.
                if reader.lost && !first {
                    continue;
                }
                let news = sent
                    .as_ref()
                    .is_none_or(|(then, old)| is_news(old, at.duration_since(*then).as_secs_f64(), &state));
                if news {
                    sent = Some((at, state.clone()));
                    sink.send(SysEvent::Media(state));
                }
                continue;
            }
        }
        let settled = Instant::now() + COALESCE;
        due = Some(due.map_or(settled, |t| t.min(settled)));
    }
}

/// When to try again after something failed: 1, 2, 4, then every 8 seconds.
#[derive(Clone)]
struct Retry {
    failures: u32,
    left: u32,
    at: Option<Instant>,
    /// It timed out, so asking again before `at` would probably cost another 2 s.
    hung: bool,
}

impl Default for Retry {
    fn default() -> Retry {
        Retry { failures: 0, left: RETRIES, at: None, hung: false }
    }
}

impl Retry {
    fn failed(&mut self, hung: bool) -> Instant {
        let at = Instant::now() + Duration::from_secs(1 << self.failures.min(3));
        *self = Retry { failures: self.failures + 1, left: self.left.saturating_sub(1), at: Some(at), hung };
        at
    }

    /// There is something new to read, so it is worth trying again. The delay still holds.
    fn renew(&mut self) {
        self.left = RETRIES;
    }

    fn due(&self) -> Option<Instant> {
        self.at.filter(|_| self.left > 0)
    }

    fn must_wait(&self) -> bool {
        self.hung && self.at.is_some_and(|t| t > Instant::now())
    }
}

/// The process behind the session manager or one of its sessions is gone.
fn is_dead(e: &Error) -> bool {
    [RPC_E_DISCONNECTED, RPC_E_SERVER_DIED, RPC_E_SERVER_DIED_DNE, RPC_S_SERVER_UNAVAILABLE].contains(&e.code())
}

fn is_timeout(e: &Error) -> bool {
    e.code() == ERROR_TIMEOUT.to_hresult()
}

/// The session manager with our handlers on it.
struct Hub {
    manager: Manager,
    sessions: i64,
    current: i64,
}

impl Hub {
    fn open(tx: &Sender<Msg>) -> Result<Hub> {
        let manager = wait(&Manager::RequestAsync()?)?;
        Ok(Hub {
            sessions: manager.SessionsChanged(&notify(tx, || Msg::SessionsChanged))?,
            current: manager.CurrentSessionChanged(&notify(tx, || Msg::Changed))?,
            manager,
        })
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.manager.RemoveSessionsChanged(self.sessions);
        let _ = self.manager.RemoveCurrentSessionChanged(self.current);
    }
}

/// An event handler that only queues `msg`.
fn notify<S, A>(tx: &Sender<Msg>, msg: impl Fn() -> Msg + Send + Sync + 'static) -> TypedEventHandler<S, A>
where
    S: RuntimeType + 'static,
    A: RuntimeType + 'static,
{
    let tx = tx.clone();
    TypedEventHandler::new(move |_, _| {
        let _ = tx.send(msg());
        Ok(())
    })
}

/// A session we listen to. Dropping it removes the handlers.
struct Hooked {
    id: String,
    session: Session,
    timeline: i64,
    playback: i64,
    properties: i64,
    /// The metadata or the art may have changed since they were last read in full.
    stale: bool,
    retry: Retry,
}

impl Hooked {
    fn new(session: Session, tx: &Sender<Msg>) -> Result<Hooked> {
        let id = session.SourceAppUserModelId()?.to_string_lossy();
        let for_event = id.clone();
        Ok(Hooked {
            timeline: session.TimelinePropertiesChanged(&notify(tx, || Msg::Changed))?,
            playback: session.PlaybackInfoChanged(&notify(tx, || Msg::Changed))?,
            properties: session
                .MediaPropertiesChanged(&notify(tx, move || Msg::PropertiesChanged(for_event.clone())))?,
            id,
            session,
            stale: true,
            retry: Retry::default(),
        })
    }
}

impl Drop for Hooked {
    fn drop(&mut self) {
        // Failures mean the app is gone, and its events with it.
        let _ = self.session.RemoveTimelinePropertiesChanged(self.timeline);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        let _ = self.session.RemoveMediaPropertiesChanged(self.properties);
    }
}

/// What a session is playing. Kept between reads so covers are decoded once.
#[derive(Clone, Default)]
struct Track {
    id: String,
    title: String,
    artist: String,
    album: String,
    art: Option<SharedImage>,
}

/// What looking for a cover came to.
enum Cover {
    /// The source says it has none.
    Missing,
    /// There is one, but it could not be read.
    Unreadable,
    Found(SharedImage),
}

/// The art already known for exactly this track.
fn known_art(tracks: &[Track], track: &Track) -> Option<SharedImage> {
    let key = |t: &Track| (t.id.clone(), t.title.clone(), t.artist.clone(), t.album.clone());
    tracks.iter().find(|t| key(t) == key(track)).and_then(|t| t.art.clone())
}

/// Which art to keep once the track's cover has been looked at again. `known` can be the previous
/// track's cover, because a new track's first event may still carry it.
fn choose_art(known: Option<SharedImage>, cover: Cover) -> Option<SharedImage> {
    match cover {
        Cover::Missing => None,
        Cover::Unreadable => known,
        Cover::Found(new) => known.filter(|old| *old == new).or(Some(new)),
    }
}

/// Reads what the session is playing, and what went wrong if that did not fully work.
fn read_track(h: &Hooked, tracks: &[Track]) -> (Track, Option<Error>) {
    let props = match h.session.TryGetMediaPropertiesAsync().and_then(|op| wait(&op)) {
        Ok(p) => p,
        Err(e) => return (last_track(h, tracks), Some(e)),
    };
    let text = |s: Result<HSTRING>| s.map(|s| s.to_string_lossy()).unwrap_or_default();
    let mut track = Track {
        id: h.id.clone(),
        title: text(props.Title()),
        artist: text(props.Artist()),
        album: text(props.AlbumTitle()),
        art: None,
    };
    track.art = known_art(tracks, &track);
    let (cover, error) = match props.Thumbnail() {
        Ok(reference) => match try_decode(&reference, ART_PX) {
            Ok(image) => (Cover::Found(image), None),
            Err(e) => (Cover::Unreadable, Some(e)),
        },
        // A null thumbnail comes back as an error that carries a success code.
        Err(e) if e.code().is_ok() => (Cover::Missing, None),
        Err(e) => (Cover::Unreadable, Some(e)),
    };
    track.art = choose_art(track.art, cover);
    (track, error)
}

fn last_track(h: &Hooked, tracks: &[Track]) -> Track {
    let last = tracks.iter().find(|t| t.id == h.id).cloned();
    last.unwrap_or_else(|| Track { id: h.id.clone(), ..Track::default() })
}

struct Reader {
    hub: Hub,
    /// When `hub` was opened.
    opened: Instant,
    /// `hub` no longer works and has to be opened again.
    lost: bool,
    tx: Sender<Msg>,
    hooked: Vec<Hooked>,
    /// The session list changed, or could not be read.
    rehook: bool,
    rehook_retry: Retry,
    tracks: Vec<Track>,
    names: HashMap<String, String>,
}

impl Reader {
    fn reopen(&mut self) -> Result<()> {
        self.opened = Instant::now(); // also when it fails, so that it is not tried again at once
        self.use_hub(Hub::open(&self.tx)?);
        Ok(())
    }

    /// The tracks are kept, so no cover is decoded twice.
    fn use_hub(&mut self, hub: Hub) {
        self.hooked.clear();
        self.hub = hub;
        (self.opened, self.lost, self.rehook, self.rehook_retry) = (Instant::now(), false, true, Retry::default());
    }

    fn hook_sessions(&mut self) -> Result<()> {
        let mut result = Ok(());
        let mut hooked = Vec::new();
        for session in self.hub.manager.GetSessions()? {
            match Hooked::new(session, &self.tx) {
                Ok(mut h) => {
                    if let Some(old) = self.hooked.iter().find(|old| old.id == h.id) {
                        h.retry = old.retry.clone();
                    }
                    hooked.push(h);
                }
                Err(e) => result = Err(e),
            }
        }
        self.hooked = hooked;
        result
    }

    /// The whole state, and the moment its positions are for. None: told to stop.
    fn read(&mut self, sink: &WorkerSink) -> Option<(Instant, MediaState)> {
        if self.rehook {
            match self.hook_sessions() {
                Ok(()) => {
                    self.rehook = false;
                    self.rehook_retry = Retry::default();
                }
                Err(e) => {
                    log::debug!("media: session list incomplete: {e}");
                    self.rehook_retry.failed(false);
                    self.lost |= is_dead(&e) || self.rehook_retry.due().is_none();
                }
            }
        }

        // Slow part first: each of these can wait on another app.
        let mut read = Vec::new();
        for h in &mut self.hooked {
            if sink.stopped() {
                return None;
            }
            self.names.entry(h.id.clone()).or_insert_with(|| app_name(&h.id));
            // Asking is slow for some apps, and most wake-ups are about the position alone.
            let skipped = !h.stale || h.retry.must_wait();
            let (track, error) = if skipped { (last_track(h, &self.tracks), None) } else { read_track(h, &self.tracks) };
            read.push((track, error, skipped));
        }

        // Then every timeline in one go, so all positions are for the same moment.
        let at = Instant::now();
        let mut sessions = Vec::new();
        self.tracks.clear();
        for (h, (track, mut error, skipped)) in self.hooked.iter_mut().zip(read) {
            if !skipped && error.is_none() {
                h.stale = false;
            }
            match read_session(&h.session, &track, self.names[&h.id].clone()) {
                Ok(s) => sessions.push(s),
                Err(e) => error = error.or(Some(e)),
            }
            self.tracks.push(track);
            match error {
                Some(e) => {
                    log::debug!("media: {} not fully read: {e}", h.id);
                    self.lost |= is_dead(&e);
                    if !h.retry.must_wait() {
                        h.retry.failed(is_timeout(&e));
                    }
                }
                None if !h.stale => h.retry = Retry::default(),
                None => {}
            }
        }
        let current = self.hub.manager.GetCurrentSession().and_then(|s| s.SourceAppUserModelId()).ok();
        let current = current.and_then(|id| sessions.iter().position(|s| id == s.id.as_str()));
        Some((at, MediaState { sessions, current }))
    }

    fn next_retry(&self) -> Option<Instant> {
        self.hooked.iter().map(|h| &h.retry).chain([&self.rehook_retry]).filter_map(Retry::due).min()
    }

    /// False if the call failed.
    fn execute(&mut self, id: &str, action: MediaAction) -> bool {
        let Some(h) = self.hooked.iter().find(|h| h.id == id) else {
            log::debug!("media: {action:?} for {id}, which is gone");
            return true;
        };
        match execute(&h.session, action) {
            Ok(true) => {}
            Ok(false) => log::info!("media: {id} refused {action:?}"),
            Err(e) => {
                log::warn!("media: {action:?} for {id} failed: {e}");
                self.lost |= is_dead(&e);
                return false;
            }
        }
        true
    }
}

fn execute(session: &Session, action: MediaAction) -> Result<bool> {
    let op = match action {
        MediaAction::PlayPause => {
            let info = session.GetPlaybackInfo()?;
            if info.Controls()?.IsPlayPauseToggleEnabled()? {
                session.TryTogglePlayPauseAsync()
            } else if info.PlaybackStatus()? == WinStatus::Playing {
                session.TryPauseAsync()
            } else {
                session.TryPlayAsync()
            }
        }
        MediaAction::Play => session.TryPlayAsync(),
        MediaAction::Pause => session.TryPauseAsync(),
        MediaAction::Next => session.TrySkipNextAsync(),
        MediaAction::Previous => session.TrySkipPreviousAsync(),
        MediaAction::SeekTo(secs) => {
            let start = session.GetTimelineProperties()?.StartTime()?.duration;
            session.TryChangePlaybackPositionAsync(start.saturating_add((secs.max(0.0) * TICKS_PER_SEC) as i64))
        }
    }?;
    wait(&op)
}

fn read_session(session: &Session, track: &Track, app_name: String) -> Result<MediaSession> {
    let info = session.GetPlaybackInfo()?;
    let controls = info.Controls()?;
    let status = match info.PlaybackStatus()? {
        WinStatus::Playing => PlaybackStatus::Playing,
        WinStatus::Paused => PlaybackStatus::Paused,
        WinStatus::Changing => PlaybackStatus::Changing,
        _ => PlaybackStatus::Stopped,
    };
    // Absent for most apps, and some report 0 while playing.
    let rate = info.PlaybackRate().and_then(|r| r.Value()).ok().filter(|r| r.is_finite() && *r > 0.0).unwrap_or(1.0);

    let timeline = session.GetTimelineProperties()?;
    let start = timeline.StartTime()?.duration;
    let updated = timeline.LastUpdatedTime()?.universal_time;
    // A source that never set its timeline leaves the update time at (or near) the year 1601.
    let (position, duration) = if updated <= DateTime::UNIX_EPOCH.universal_time {
        (0.0, 0.0)
    } else {
        let duration = sane_secs(timeline.EndTime()?.duration, start);
        let reported = sane_secs(timeline.Position()?.duration, start);
        let age = DateTime::now().universal_time.saturating_sub(updated) as f64 / TICKS_PER_SEC;
        (position_after(reported, status, age, rate, duration), duration)
    };

    let can_toggle = if status == PlaybackStatus::Playing { controls.IsPauseEnabled()? } else { controls.IsPlayEnabled()? };
    Ok(MediaSession {
        id: track.id.clone(),
        app_name,
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        status,
        position,
        duration,
        rate,
        can: MediaCaps {
            play_pause: can_toggle || controls.IsPlayPauseToggleEnabled()?,
            next: controls.IsNextEnabled()?,
            previous: controls.IsPreviousEnabled()?,
            seek: controls.IsPlaybackPositionEnabled()?,
        },
        art: track.art.clone(),
    })
}

/// Seconds from `start` to `ticks`, or 0 (unknown) when that cannot be a place in real media.
fn sane_secs(ticks: i64, start: i64) -> f64 {
    let secs = ticks.saturating_sub(start) as f64 / TICKS_PER_SEC;
    if (0.0..=MAX_SECS).contains(&secs) { secs } else { 0.0 }
}

/// Where playback is `age` seconds after it was at `reported`.
fn position_after(reported: f64, status: PlaybackStatus, age: f64, rate: f64, duration: f64) -> f64 {
    let moved = if status == PlaybackStatus::Playing { age.max(0.0) * rate } else { 0.0 };
    let end = if duration > 0.0 { duration } else { f64::INFINITY };
    (reported + moved).clamp(0.0, end)
}

/// Whether `new` differs from what the core shows `age` seconds after being sent `old`.
fn is_news(old: &MediaState, age: f64, new: &MediaState) -> bool {
    let mut expected = old.clone();
    for (e, n) in expected.sessions.iter_mut().zip(&new.sessions) {
        let position = position_after(e.position, e.status, age, e.rate, e.duration);
        let no_timeline = e.duration == 0.0 && n.duration == 0.0;
        if no_timeline || (position - n.position).abs() < POSITION_TOLERANCE {
            e.position = n.position;
        }
    }
    expected != *new
}

fn app_name(id: &str) -> String {
    shell_name(id).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| fallback_name(id))
}

/// The Start menu's name for an AppUserModelId.
fn shell_name(id: &str) -> Result<String> {
    unsafe {
        let item: IShellItem = SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DONT_VERIFY, &HSTRING::from(id))?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY)?;
        let text = String::from_utf16_lossy(name.as_wide());
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(text)
    }
}

/// Apps without a Start menu entry use their executable's name (or path) as the id.
fn fallback_name(id: &str) -> String {
    let file = id.rsplit('\\').next().unwrap_or(id);
    let name = match file.len().checked_sub(4).and_then(|at| file.split_at_checked(at)) {
        Some((stem, ext)) if ext.eq_ignore_ascii_case(".exe") => stem,
        _ => file,
    };
    if name.is_empty() { id } else { name }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use PlaybackStatus::{Paused, Playing};

    #[test]
    fn position_advances_only_while_playing() {
        assert_eq!(position_after(10.0, Playing, 5.0, 1.0, 200.0), 15.0);
        assert_eq!(position_after(10.0, Playing, 5.0, 2.0, 200.0), 20.0);
        assert_eq!(position_after(10.0, Paused, 5.0, 1.0, 200.0), 10.0);
    }

    #[test]
    fn position_stays_inside_the_track() {
        assert_eq!(position_after(198.0, Playing, 5.0, 1.0, 200.0), 200.0);
        assert_eq!(position_after(-3.0, Paused, 0.0, 1.0, 200.0), 0.0);
        assert_eq!(position_after(10.0, Playing, -5.0, 1.0, 200.0), 10.0, "clock went backwards");
        assert_eq!(position_after(10.0, Playing, 5.0, 1.0, 0.0), 15.0, "unknown duration");
    }

    #[test]
    fn fallback_names() {
        assert_eq!(fallback_name("chrome.exe"), "chrome");
        assert_eq!(fallback_name("C:\\Apps\\Foo Player.EXE"), "Foo Player");
        assert_eq!(fallback_name("Vendor.App"), "Vendor.App");
        assert_eq!(fallback_name(".exe"), ".exe");
        assert_eq!(fallback_name("音楽"), "音楽");
        assert_eq!(fallback_name(""), "");
    }

    #[test]
    fn installed_apps_get_their_shell_name() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let settings = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        let name = shell_name(settings).unwrap(); // "Settings", in the system's language
        assert!(!name.is_empty() && !name.contains("immersive"), "{name}");
        assert_eq!(app_name("no-such-app.exe"), "no-such-app");
    }

    #[test]
    fn only_unexpected_positions_are_news() {
        let at = |position, status| MediaState {
            sessions: vec![MediaSession { position, status, rate: 1.0, duration: 100.0, ..Default::default() }],
            current: Some(0),
        };
        assert!(!is_news(&at(10.0, Playing), 5.0, &at(15.1, Playing)));
        assert!(is_news(&at(10.0, Playing), 5.0, &at(40.0, Playing)), "seek");
        assert!(is_news(&at(10.0, Playing), 5.0, &at(15.0, Paused)));
        assert!(!is_news(&at(10.0, Paused), 5.0, &at(10.0, Paused)));
        assert!(is_news(&at(10.0, Paused), 5.0, &MediaState::default()), "session closed");
    }

    #[test]
    fn positions_without_a_timeline_are_not_news() {
        let at = |title: &str| MediaState {
            sessions: vec![MediaSession { title: title.into(), status: Playing, rate: 1.0, ..Default::default() }],
            current: Some(0),
        };
        assert!(!is_news(&at("Radio"), 30.0, &at("Radio")));
        assert!(is_news(&at("Radio"), 30.0, &at("Next song")));
    }

    #[test]
    fn absurd_times_are_unknown() {
        let hour = 3600 * 10_000_000;
        assert_eq!(sane_secs(3 * hour, hour), 7200.0);
        assert_eq!(sane_secs(48 * hour, 0), MAX_SECS);
        assert_eq!(sane_secs(49 * hour, 0), 0.0);
        assert_eq!(sane_secs(0, hour), 0.0);
        assert_eq!(sane_secs(i64::MAX, i64::MIN), 0.0);
        assert_eq!(sane_secs(i64::MIN, i64::MAX), 0.0);
    }

    fn cover(shade: u8) -> SharedImage {
        Arc::new(isle_core::image::Image::new(1, 1, vec![shade, shade, shade, 255]).unwrap())
    }

    fn track(title: &str, art: Option<SharedImage>) -> Track {
        Track { id: "app".into(), title: title.into(), art, ..Track::default() }
    }

    #[test]
    fn new_track_takes_its_own_cover() {
        let tracks = [track("One", Some(cover(1)))];
        let known = known_art(&tracks, &track("Two", None));
        assert_eq!(known, None, "the previous track's art is not this one's");
        assert_eq!(choose_art(known, Cover::Found(cover(2))), Some(cover(2)));
    }

    #[test]
    fn leftover_cover_goes_when_the_new_track_has_none() {
        // First event of "Two" still carried the cover of "One"; the second has no thumbnail.
        let first = choose_art(None, Cover::Found(cover(1)));
        let known = known_art(&[track("Two", first)], &track("Two", None));
        assert_eq!(known, Some(cover(1)));
        assert_eq!(choose_art(known, Cover::Missing), None);
    }

    #[test]
    fn unreadable_cover_keeps_the_old_art() {
        assert_eq!(choose_art(Some(cover(1)), Cover::Unreadable), Some(cover(1)));
        assert_eq!(choose_art(None, Cover::Unreadable), None);
    }

    #[test]
    fn same_track_keeps_its_art() {
        let old = cover(1);
        let known = known_art(&[track("One", Some(old.clone()))], &track("One", None));
        let kept = choose_art(known, Cover::Found(cover(1))).unwrap();
        assert!(Arc::ptr_eq(&kept, &old), "equal pixels, same allocation");
    }

    #[test]
    fn retries_back_off_and_end() {
        let mut retry = Retry::default();
        assert!(retry.due().is_none() && !retry.must_wait());
        for secs in [1, 2, 4, 8] {
            let before = Instant::now();
            let at = retry.failed(true);
            assert!(at >= before + Duration::from_secs(secs) && at < before + Duration::from_secs(secs + 1));
            assert_eq!(retry.due(), Some(at));
        }
        retry.failed(true);
        assert_eq!(retry.due(), None, "given up");
        assert!(retry.must_wait(), "still not worth asking early");
        retry.renew();
        assert!(retry.due().is_some(), "an event makes it worth trying again");
        retry.failed(false);
        assert!(!retry.must_wait(), "quick failures do not hold up events");
    }

    #[test]
    fn a_lost_session_manager_is_opened_again() {
        use windows::Win32::Foundation::E_FAIL;
        for code in [RPC_E_DISCONNECTED, RPC_E_SERVER_DIED, RPC_S_SERVER_UNAVAILABLE] {
            assert!(is_dead(&code.into()), "{code:?}");
        }
        assert!(!is_dead(&E_FAIL.into()) && !is_dead(&ERROR_TIMEOUT.to_hresult().into()));

        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut reader = Reader {
            hub: Hub::open(&tx).unwrap(),
            opened: Instant::now(),
            lost: true,
            tx,
            hooked: Vec::new(),
            rehook: false,
            rehook_retry: Retry::default(),
            tracks: Vec::new(),
            names: HashMap::new(),
        };
        reader.reopen().unwrap();
        assert!(!reader.lost && reader.rehook, "the sessions are listed again, from the new manager");
        assert!(reader.hook_sessions().is_ok());
    }

    #[test]
    fn dropping_the_provider_ends_the_worker() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let (sink, events) = Sink::channel();
        let provider = start(sink).unwrap();
        assert!(events.recv_timeout(Duration::from_secs(5)).is_ok(), "initial state");
        drop(provider);
        let end = loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        assert_eq!(end, RecvTimeoutError::Disconnected, "the worker ended and let go of the sink");
    }
}

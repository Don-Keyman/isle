//! Which apps are using the microphone, camera and location right now. Emits SysEvent::Privacy.
//!
//! Windows records every use in the capability consent store: one key per app with a start
//! and a stop time, where a stop time of zero means "still going".

use crate::provider::{Provider, Sink};
use crate::util::strings::{from_wide, wide};
use crate::util::apps;
use crate::util::worker::{Worker, WorkerSink};
use isle_core::sys::{AppUse, PrivacyState, SysEvent};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use windows::core::{w, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, REG_VALUE_TYPE, RRF_RT_ANY,
    RRF_RT_REG_QWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::System::Threading::{
    CreateEventW, GetProcessTimes, OpenProcess, SetEvent, WaitForMultipleObjects, INFINITE,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
/// In the order of `PrivacyState`'s fields.
const SENSORS: [&str; 3] = ["microphone", "webcam", "location"];
const ICON_PX: u32 = 32;
/// An app that dies never gets a stop time, so while something is in use look again this often.
const RECHECK_MS: u32 = 5000;
/// Windows makes a sensor's key when an app first asks for it. Until then, look for it this often.
const MISSING_MS: u32 = 60_000;

struct Privacy {
    stop: Arc<OwnedHandle>,
    worker: Worker,
}

impl Provider for Privacy {
    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for Privacy {
    fn drop(&mut self) {
        self.worker.signal();
        let _ = unsafe { SetEvent(raw(&self.stop)) };
    }
}

fn raw(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

fn event() -> Result<OwnedHandle> {
    unsafe { Ok(OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0)) }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let stop = Arc::new(event()?);
    let changed = [event()?, event()?, event()?];
    let stopped = stop.clone();
    let worker = Worker::spawn("isle-privacy", sink, move |sink| run(&sink, &stopped, &changed))?;
    Ok(Box::new(Privacy { stop, worker }))
}

fn run(sink: &WorkerSink, stop: &OwnedHandle, changed: &[OwnedHandle; 3]) {
    let mut keys: [Option<Key>; 3] = [None, None, None];
    let events = [raw(stop), raw(&changed[0]), raw(&changed[1]), raw(&changed[2])];
    let mut last: Option<[Vec<App>; 3]> = None;
    loop {
        // Always armed before reading, so no change falls in between.
        for (i, key) in keys.iter_mut().enumerate().filter(|(_, key)| key.is_none()) {
            *key = Key::open(HKEY_CURRENT_USER, &format!(r"{STORE}\{}", SENSORS[i]));
            if let Some(key) = key {
                key.notify(raw(&changed[i]));
            }
        }
        let now = keys.each_ref().map(|key| key.as_ref().map(in_use).unwrap_or_default());
        if last.as_ref() != Some(&now) {
            sink.send(SysEvent::Privacy(describe(&now)));
        }
        let timeout = match () {
            _ if now.iter().any(|apps| !apps.is_empty()) => RECHECK_MS,
            _ if keys.iter().any(Option::is_none) => MISSING_MS,
            _ => INFINITE,
        };
        last = Some(now);
        let woke = unsafe { WaitForMultipleObjects(&events, false, timeout) };
        match woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize {
            0 => return,
            i @ 1..=3 => {
                if let Some(key) = &keys[i - 1] {
                    key.notify(raw(&changed[i - 1]));
                }
            }
            _ if woke == WAIT_TIMEOUT => {}
            _ => return log::warn!("privacy: wait failed: {woke:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum App {
    /// Package family name.
    Packaged(String),
    /// Full exe path.
    Exe(String),
}

fn describe(sensors: &[Vec<App>; 3]) -> PrivacyState {
    let [mic, camera, location] = sensors.each_ref().map(|apps| apps.iter().map(app_use).collect());
    PrivacyState { mic, camera, location }
}

fn app_use(app: &App) -> AppUse {
    match app {
        App::Exe(path) => AppUse {
            app_name: apps::name_for_exe(path),
            id: path.clone(),
            icon: apps::icon_for_exe(path, ICON_PX),
        },
        // shortcut: name guessed from the family name and no icon, use the package manager
        // API (Management_Deployment) if Store apps need their real ones
        App::Packaged(family) => {
            AppUse { app_name: package_name(family).to_string(), id: family.clone(), icon: None }
        }
    }
}

/// `SpotifyAB.SpotifyMusic_zpdnekdrzrea0` -> `SpotifyMusic`.
fn package_name(family: &str) -> &str {
    let name = family.split('_').next().unwrap_or(family);
    name.rsplit('.').next().unwrap_or(name)
}

/// Everyone using the sensor whose consent key this is.
fn in_use(sensor: &Key) -> Vec<App> {
    let mut uses = active(sensor, App::Packaged);
    if let Some(desktop) = Key::open(sensor.0, "NonPackaged") {
        uses.extend(active(&desktop, |name| App::Exe(exe_path(&name))));
    }
    if uses.is_empty() {
        return Vec::new();
    }
    let (processes, booted) = (processes(), boot_time());
    uses.retain(|(app, start)| {
        let instances = processes.as_ref().map(|all| all.iter().filter_map(|p| p.started_if(app)).collect::<Vec<_>>());
        still_used(*start, booted, instances.as_deref())
    });
    uses.into_iter().map(|(app, _)| app).collect()
}

/// The apps whose last use has started and not stopped, with when it started.
fn active(key: &Key, app: impl Fn(String) -> App) -> Vec<(App, u64)> {
    let use_of = |name: String| {
        let start = key.qword(&name, w!("LastUsedTimeStart"));
        let going = is_active(start, key.qword(&name, w!("LastUsedTimeStop")));
        start.filter(|_| going).map(|start| (app(name), start))
    };
    key.subkeys().into_iter().filter_map(use_of).collect()
}

/// When a running process of the app began, or None if Windows would not say.
type Began = Option<u64>;

/// Whether a use without a stop time is really still going. An app that dies in the middle of one
/// never gets its stop time, and it may be running again by now: then the use is older than every
/// process of it. `instances` is None if the processes could not be listed: better shown than hidden.
fn still_used(start: u64, booted: u64, instances: Option<&[Began]>) -> bool {
    start >= booted && instances.is_none_or(|all| all.iter().any(|began| began.is_none_or(|began| began <= start)))
}

fn is_active(start: Option<u64>, stop: Option<u64>) -> bool {
    start.is_some_and(|s| s != 0) && stop == Some(0)
}

/// Registry key names cannot hold backslashes, so Windows stores `C:\a\b.exe` as `C:#a#b.exe`.
/// (A real `#` in the path cannot be told apart.)
fn exe_path(key: &str) -> String {
    key.replace('#', "\\")
}

struct Process {
    pid: u32,
    /// The executable's name without its folder.
    file: String,
}

impl Process {
    /// When this process began, if it belongs to the app.
    fn started_if(&self, app: &App) -> Option<Began> {
        if let App::Exe(path) = app {
            // By name first: opening every process for every app would be a waste.
            if !same_file(path, &self.file) {
                return None;
            }
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.pid) };
        let handle = match (handle, app) {
            (Ok(handle), _) => unsafe { OwnedHandle::from_raw_handle(handle.0) },
            (Err(_), App::Exe(_)) => return Some(None), // the name fits, and there is no knowing more
            (Err(_), App::Packaged(_)) => return None,
        };
        let belongs = match app {
            App::Exe(path) => apps::exe_for_pid(self.pid).is_none_or(|exe| same_path(&exe, path)),
            App::Packaged(family) => package_family(raw(&handle)).is_some_and(|own| own.eq_ignore_ascii_case(family)),
        };
        belongs.then(|| started(raw(&handle)))
    }
}

fn same_file(path: &str, file: &str) -> bool {
    path.rsplit('\\').next().unwrap_or(path).to_lowercase() == file.to_lowercase()
}

/// `path` comes from a registry key, where every `#` was read as a backslash.
fn same_path(exe: &str, path: &str) -> bool {
    exe_path(exe).to_lowercase() == path.to_lowercase()
}

/// In the same units as the consent store: 100 ns since 1601.
fn started(process: HANDLE) -> Began {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe { GetProcessTimes(process, created, exited, kernel, user) }.ok()?;
    Some(ticks(times[0]))
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

fn boot_time() -> u64 {
    unsafe { ticks(GetSystemTimeAsFileTime()).saturating_sub(GetTickCount64() * 10_000) }
}

/// The package a process belongs to, by family name. None for an ordinary desktop program.
fn package_family(process: HANDLE) -> Option<String> {
    windows::core::link!("kernel32.dll" "system" fn GetPackageFamilyName(process: HANDLE, len: *mut u32, name: PWSTR) -> u32);
    let mut name = [0u16; 128]; // PACKAGE_FAMILY_NAME_MAX_LENGTH is 64
    let mut len = name.len() as u32;
    (unsafe { GetPackageFamilyName(process, &mut len, PWSTR(name.as_mut_ptr())) } == 0).then(|| from_wide(&name))
}

/// Every running process, or None if Windows would not list them.
fn processes() -> Option<Vec<Process>> {
    let mut all = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let snapshot = OwnedHandle::from_raw_handle(snapshot.0);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(raw(&snapshot), &mut entry);
        while more.is_ok() {
            all.push(Process { pid: entry.th32ProcessID, file: from_wide(&entry.szExeFile) });
            more = Process32NextW(raw(&snapshot), &mut entry);
        }
    }
    (!all.is_empty()).then_some(all)
}

pub(super) struct Key(HKEY);

impl Key {
    pub(super) fn open(parent: HKEY, path: &str) -> Option<Key> {
        let mut key = HKEY::default();
        let status = unsafe { RegOpenKeyExW(parent, PCWSTR(wide(path).as_ptr()), None, KEY_READ, &mut key) };
        (status.0 == 0).then_some(Key(key))
    }

    pub(super) fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for i in 0.. {
            let mut name = [0u16; 256]; // key names are at most 255 characters
            let mut len = name.len() as u32;
            let name_out = Some(PWSTR(name.as_mut_ptr()));
            if unsafe { RegEnumKeyExW(self.0, i, name_out, &mut len, None, None, None, None) }.0 != 0 {
                break;
            }
            names.push(from_wide(&name));
        }
        names
    }

    fn qword(&self, subkey: &str, value: PCWSTR) -> Option<u64> {
        let (mut data, mut len) = (0u64, 8);
        let subkey = wide(subkey);
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(subkey.as_ptr()),
                value,
                RRF_RT_REG_QWORD,
                None,
                Some((&raw mut data).cast()),
                Some(&mut len),
            )
        };
        (status.0 == 0).then_some(data)
    }

    /// Type and bytes of a value of at most 8 bytes.
    pub(super) fn raw(&self, subkey: &str, value: PCWSTR) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let (mut kind, mut data, mut len) = (REG_VALUE_TYPE::default(), [0u8; 8], 8);
        let subkey = wide(subkey);
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(subkey.as_ptr()),
                value,
                RRF_RT_ANY,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        (status.0 == 0).then(|| (kind, data[..len as usize].to_vec()))
    }

    pub(super) fn string(&self, subkey: &str, value: PCWSTR) -> Option<String> {
        let mut data = [0u16; 256];
        let mut len = size_of_val(&data) as u32;
        let subkey = wide(subkey);
        let out = Some(data.as_mut_ptr().cast());
        let status = unsafe { RegGetValueW(self.0, PCWSTR(subkey.as_ptr()), value, RRF_RT_REG_SZ, None, out, Some(&mut len)) };
        (status.0 == 0).then(|| from_wide(&data))
    }

    /// Signals `event` once, on the next change below this key.
    fn notify(&self, event: HANDLE) {
        let filter = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
        let status = unsafe { RegNotifyChangeKeyValue(self.0, true, filter, Some(event), true) };
        if status.0 != 0 {
            log::warn!("privacy: cannot watch the consent store: {status:?}");
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_use_means_started_and_not_stopped() {
        assert!(is_active(Some(134000000000000000), Some(0)));
        assert!(!is_active(Some(134000000000000000), Some(134000000010000000)));
        assert!(!is_active(Some(0), Some(0)));
        assert!(!is_active(None, None));
        assert!(!is_active(Some(1), None));
    }

    #[test]
    fn desktop_app_keys_are_paths() {
        assert_eq!(exe_path("C:#Program Files#Zoom#Zoom.exe"), r"C:\Program Files\Zoom\Zoom.exe");
    }

    #[test]
    fn crashed_apps_do_not_count() {
        let (booted, start) = (1000, 5000);
        assert!(still_used(start, booted, Some(&[Some(2000)])), "in use");
        assert!(!still_used(start, booted, Some(&[])), "not running");
        assert!(!still_used(start, booted, Some(&[Some(6000)])), "died in a call and was started again");
        assert!(still_used(start, booted, Some(&[Some(6000), Some(2000)])), "a second process of an app in use");
        assert!(!still_used(start, 5001, Some(&[None])), "the PC went down in the middle of it");
        assert!(still_used(start, booted, Some(&[None])), "Windows does not say when it began");
        assert!(still_used(start, booted, None), "the processes could not be listed");
    }

    #[test]
    fn processes_are_matched_by_their_full_path() {
        let own = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let me = processes().unwrap().into_iter().find(|p| p.pid == std::process::id()).unwrap();
        let began = me.started_if(&App::Exe(own.to_uppercase())).expect("our own path").expect("our own start");
        assert!(boot_time() < began && began < unsafe { ticks(GetSystemTimeAsFileTime()) });
        let elsewhere = format!(r"C:\elsewhere\{}", own.rsplit('\\').next().unwrap());
        assert_eq!(me.started_if(&App::Exe(elsewhere)), None, "another program of the same name");
        assert_eq!(me.started_if(&App::Packaged("Some.App_1234567890abc".into())), None);
        // `#` in a path cannot be told from a backslash in the store, so it matches as one.
        assert!(same_path(r"C:\C#\a.exe", &exe_path("C:#C##a.exe")));
    }

    #[test]
    fn package_names() {
        assert_eq!(package_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0"), "SpotifyMusic");
        assert_eq!(package_name("Contoso_8wekyb3d8bbwe"), "Contoso");
    }

    /// `cargo test -- --ignored --nocapture`: screen capture is used far more often than the
    /// microphone, so this shows the store being parsed even when no sensor is in use.
    #[test]
    #[ignore = "prints this machine's consent store"]
    fn print_screen_capture_use() {
        let sensor = Key::open(HKEY_CURRENT_USER, &format!(r"{STORE}\graphicsCaptureWithoutBorder")).expect("no key");
        println!("packaged: {:?}", sensor.subkeys());
        let desktop = Key::open(sensor.0, "NonPackaged").expect("no desktop apps");
        for n in desktop.subkeys() {
            let stamps = (desktop.qword(&n, w!("LastUsedTimeStart")), desktop.qword(&n, w!("LastUsedTimeStop")));
            println!("{} {stamps:?}", exe_path(&n));
        }
        println!("started, not stopped: {:?}", active(&desktop, App::Exe));
        println!("in use: {:?}", in_use(&sensor));
    }
}

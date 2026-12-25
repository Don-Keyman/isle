//! Devices arriving and leaving (USB, drives, Bluetooth, audio). Emits SysEvent::Device; executes EjectDrive.
//!
//! A hidden window and two Bluetooth watchers only forward raw notifications; one worker
//! thread does the slow part (names, volume labels, ejecting) and decides what to report.

use crate::provider::{Provider, Sink};
use crate::util::strings::{from_wide, wide};
use crate::util::worker::{Worker, WorkerSink};
use isle_core::sys::{Command, DeviceClass, DeviceEvent, DeviceInfo, SysEvent};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, Error, Owned, Result, GUID, PCWSTR};
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationUpdate, DeviceWatcher};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::*;
use windows::Win32::Devices::Usb::GUID_DEVINTERFACE_USB_DEVICE;
use windows::Win32::Foundation::{DEVPROPKEY, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS};
use windows::Win32::System::Ioctl::{GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::WindowsAndMessaging::*;

/// How long a new USB device may take to show what it is (its volume, its audio endpoint)
/// before it is reported. Turns a USB stick into one "drive" event instead of two.
const SETTLE: Duration = Duration::from_secs(2);
/// The same for a device with a disk in it, whose volume can take longer to mount.
const DISK_SETTLE: Duration = Duration::from_secs(6);
/// How long Windows may take to list the connected Bluetooth devices before the rest is reported without them.
const BT_LISTING: Duration = Duration::from_secs(2);

enum Msg {
    /// USB interface path; true = arrived.
    Usb(String, bool),
    /// Drive letter bit mask; true = arrived.
    Volumes(u32, bool),
    BtOn { id: String, name: String, initial: bool },
    BtOff(String),
    /// One Bluetooth watcher has listed everything that was connected when it started.
    BtListed,
    Eject(char),
    Stop,
}

struct Devices {
    tx: Sender<Msg>,
    hwnd: isize,
    window: JoinHandle<()>,
    worker: Worker,
}

impl Provider for Devices {
    fn command(&mut self, cmd: &Command) {
        if let Command::EjectDrive(letter) = cmd {
            let _ = self.tx.send(Msg::Eject(*letter));
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive() && !self.window.is_finished()
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // Both threads end on their own; not joined, because an eject may take seconds.
        self.worker.signal();
        let _ = self.tx.send(Msg::Stop);
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let window_tx = tx.clone();
    let window = std::thread::Builder::new()
        .name("isle-devices".into())
        .spawn(move || window_thread(window_tx, ready_tx))?;
    let hwnd = ready_rx.recv().unwrap_or_else(|_| Err(Error::from_thread()))?;
    let bt_tx = tx.clone();
    let worker = Worker::spawn("devices", sink, move |sink| run(&sink, rx, bt_tx)).inspect_err(|_| {
        // (the window's thread would stay for good, and the host tries the provider again every 30 seconds)
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    })?;
    Ok(Box::new(Devices { tx, hwnd, window, worker }))
}

// ---- what to report ----

/// Turns raw arrivals and removals into one event per physical device.
#[derive(Default)]
struct Tracker {
    known: HashMap<String, DeviceInfo>,
    settling: Vec<Settling>,
    /// Watcher ids of the connected Bluetooth halves (classic, LE) of every device.
    bt_links: HashSet<String>,
}

struct Settling {
    info: DeviceInfo,
    since: Instant,
    due: Instant,
}

impl Tracker {
    /// Repeats are swallowed, except that a known device may turn into a drive
    /// (a card put into a reader that was already plugged in).
    fn arrived(&mut self, info: DeviceInfo) -> Option<DeviceEvent> {
        self.settling.retain(|s| s.info.id != info.id);
        let is_drive = |d: &DeviceInfo| matches!(d.class, DeviceClass::Drive(_));
        if self.known.get(&info.id).is_some_and(|old| is_drive(old) || !is_drive(&info)) {
            return None;
        }
        self.known.insert(info.id.clone(), info.clone());
        Some(DeviceEvent::Connected(info))
    }

    fn settle(&mut self, info: DeviceInfo, now: Instant) {
        if !self.known.contains_key(&info.id) && !self.settling.iter().any(|s| s.info.id == info.id) {
            self.settling.push(Settling { info, since: now, due: now + SETTLE });
        }
    }

    fn next_due(&self) -> Option<Instant> {
        self.settling.iter().map(|s| s.due).min()
    }

    /// Devices that have settled. One with a disk is held back longer, for its volume to turn up.
    fn take_due(&mut self, now: Instant, has_disk: impl Fn(&DeviceInfo) -> bool) -> Vec<DeviceInfo> {
        for s in self.settling.iter_mut().filter(|s| s.due <= now && s.due < s.since + DISK_SETTLE) {
            if has_disk(&s.info) {
                s.due = s.since + DISK_SETTLE;
            }
        }
        let all = std::mem::take(&mut self.settling);
        let (due, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|s| s.due <= now);
        self.settling = rest;
        due.into_iter().map(|s| s.info).collect()
    }

    fn gone(&mut self, id: &str) -> Option<DeviceEvent> {
        self.settling.retain(|s| s.info.id != id);
        self.known.remove(id).map(DeviceEvent::Disconnected)
    }

    /// Everything known, drives first in letter order, then the rest by id.
    fn present(&self) -> Vec<DeviceEvent> {
        let mut all: Vec<_> = self.known.values().cloned().collect();
        all.sort_by_cached_key(|d| match d.class {
            DeviceClass::Drive(letter) => (false, letter.to_string()),
            _ => (true, d.id.clone()),
        });
        all.into_iter().map(DeviceEvent::Present).collect()
    }

    fn bt_on(&mut self, link: String, name: String) -> Option<DeviceEvent> {
        let id = bt_key(&link);
        self.bt_links.insert(link);
        let name = if name.is_empty() { "Bluetooth device".into() } else { name };
        self.arrived(DeviceInfo { id, name, class: DeviceClass::Bluetooth })
    }

    /// The device is gone only when its last half is.
    fn bt_off(&mut self, link: &str) -> Option<DeviceEvent> {
        self.bt_links.remove(link);
        let id = bt_key(link);
        if self.bt_links.iter().any(|other| bt_key(other) == id) {
            return None;
        }
        self.gone(&id)
    }

    fn volume_gone(&mut self, letter: char) -> Option<DeviceEvent> {
        let id = self.known.values().find(|d| d.class == DeviceClass::Drive(letter)).map(|d| d.id.clone());
        self.gone(&id.unwrap_or_else(|| volume_id(letter)))
    }
}

fn letters(mask: u32) -> impl Iterator<Item = char> {
    (0..26u8).filter(move |bit| mask & (1 << bit) != 0).map(|bit| (b'A' + bit) as char)
}

fn volume_id(letter: char) -> String {
    format!("volume:{letter}")
}

/// The Bluetooth address at the end of a watcher id, shared by a device's classic and LE halves.
fn bt_key(id: &str) -> String {
    format!("bluetooth:{}", id.rsplit('-').next().unwrap_or(id))
}

/// `\\?\USB#VID_1&PID_2#serial#{guid}` -> `USB\VID_1&PID_2\SERIAL`
pub(super) fn instance_id(interface_path: &str) -> String {
    let path = interface_path.strip_prefix(r"\\?\").unwrap_or(interface_path);
    path.rsplit_once("#{").map_or(path, |(id, _)| id).replace('#', "\\").to_uppercase()
}

/// Judges a USB device by the setup class and hardware ids of everything below it.
fn classify(nodes: &[(String, String)]) -> DeviceClass {
    let any = |classes: &[&str]| nodes.iter().any(|(c, _)| classes.iter().any(|k| c.eq_ignore_ascii_case(k)));
    if nodes.first().is_some_and(|(class, _)| class == "Bluetooth") {
        DeviceClass::Usb // a radio: what hangs below it are other devices
    } else if nodes.iter().any(|(_, ids)| ids.contains("HID_DEVICE_SYSTEM_GAME")) || any(&["XnaComposite", "XboxComposite"]) {
        DeviceClass::Controller
    } else if any(&["MEDIA", "AudioEndpoint"]) && !any(&["Camera", "Image"]) {
        DeviceClass::Audio
    } else {
        DeviceClass::Usb
    }
}

// ---- worker ----

fn run(sink: &WorkerSink, rx: mpsc::Receiver<Msg>, tx: Sender<Msg>) {
    let stopped = sink.stop_flag();
    // An empty card reader must give an error here, never a "no disk" dialog.
    let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, None) };
    let mut tracker = Tracker::default();
    // What is already here is reported as present, never as connected.
    remember_drives(&mut tracker, stopped);
    if stopped.load(Ordering::Relaxed) {
        return;
    }
    for path in interfaces(&GUID_DEVINTERFACE_USB_DEVICE) {
        tracker.arrived(usb_info(&path));
    }

    let watchers: Vec<DeviceWatcher> = [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected),
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected),
    ]
    .into_iter()
    .filter_map(|aqs| match aqs.and_then(|aqs| watch_bluetooth(&aqs, tx.clone())) {
        Ok(w) => Some(w),
        Err(e) => {
            log::info!("devices: no Bluetooth watcher: {e}");
            None
        }
    })
    .collect();

    let mut held = list_bluetooth(&rx, &mut tracker, watchers.len(), Instant::now() + BT_LISTING);
    // Again: a stick that mounted since the first look must be present as a drive, not connected as one.
    remember_drives(&mut tracker, stopped);
    let present = tracker.present();
    log::debug!("devices: {} present at start", present.len());
    for event in present {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        sink.send(SysEvent::Device(event));
    }

    loop {
        let msg = match (held.pop_front(), tracker.next_due()) {
            (Some(msg), _) => Ok(msg),
            (None, Some(due)) => rx.recv_timeout(due.saturating_duration_since(Instant::now())),
            (None, None) => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let mut events = Vec::new();
        match msg {
            Ok(Msg::Usb(path, true)) => tracker.settle(usb_info(&path), Instant::now()),
            Ok(Msg::Usb(path, false)) => events.extend(tracker.gone(&instance_id(&path))),
            Ok(Msg::Volumes(mask, true)) => {
                for letter in letters(mask) {
                    // Without a USB device behind it (an ISO, a VHD) there is nothing to eject.
                    let info = usb_drive_info(letter).unwrap_or_else(|| DeviceInfo {
                        id: volume_id(letter),
                        name: volume_label(letter).unwrap_or_else(|| format!("Drive {letter}:")),
                        class: DeviceClass::Other,
                    });
                    events.extend(tracker.arrived(info));
                }
            }
            Ok(Msg::Volumes(mask, false)) => events.extend(letters(mask).filter_map(|l| tracker.volume_gone(l))),
            // Still `initial` here: listed too late to be reported as present, so only remembered.
            Ok(Msg::BtOn { id, name, initial }) => {
                events.extend(tracker.bt_on(id, name).filter(|_| !initial));
            }
            Ok(Msg::BtOff(id)) => events.extend(tracker.bt_off(&id)),
            Ok(Msg::Eject(letter)) => match eject(letter) {
                Ok(()) => log::info!("devices: ejected {letter}:"),
                Err(why) => log::warn!("devices: could not eject {letter}: {why}"),
            },
            Ok(Msg::BtListed) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        }
        let has_disk = |info: &DeviceInfo| {
            locate(&info.id).is_some_and(|node| subtree(node).iter().any(|(class, _)| class == "DiskDrive"))
        };
        for mut info in tracker.take_due(Instant::now(), has_disk) {
            if let Some(node) = locate(&info.id) {
                info.class = classify(&subtree(node));
            }
            events.extend(tracker.arrived(info));
        }
        for event in events {
            if stopped.load(Ordering::Relaxed) {
                break;
            }
            sink.send(SysEvent::Device(event));
        }
    }
    for watcher in watchers {
        let _ = watcher.Stop();
    }
}

fn remember_drives(tracker: &mut Tracker, stopped: &AtomicBool) {
    for letter in letters(unsafe { GetLogicalDrives() }) {
        if stopped.load(Ordering::Relaxed) {
            return;
        }
        if let Some(info) = usb_drive_info(letter) {
            tracker.arrived(info);
        }
    }
}

/// Remembers the connected Bluetooth devices until all `listing` watchers are through, or the deadline.
/// Returns the other messages of that time, to be handled once all present devices are out.
fn list_bluetooth(
    rx: &mpsc::Receiver<Msg>,
    tracker: &mut Tracker,
    mut listing: usize,
    deadline: Instant,
) -> VecDeque<Msg> {
    let mut held = VecDeque::new();
    while listing > 0 {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Msg::BtListed) => listing -= 1,
            Ok(Msg::BtOn { id, name, initial: true }) => {
                tracker.bt_on(id, name);
            }
            Ok(Msg::Stop) => {
                held.push_back(Msg::Stop);
                break;
            }
            Ok(change) => held.push_back(change),
            Err(_) => {
                log::warn!("devices: Bluetooth devices not listed in time");
                break;
            }
        }
    }
    held
}

fn watch_bluetooth(aqs: &windows::core::HSTRING, tx: Sender<Msg>) -> Result<DeviceWatcher> {
    let watcher = DeviceInformation::CreateWatcherAqsFilter(aqs)?;
    let listed = Arc::new(AtomicBool::new(false));
    let (added_tx, added_listed, listed_tx) = (tx.clone(), listed.clone(), tx.clone());
    watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
        if let Some(info) = info.as_ref() {
            let _ = added_tx.send(Msg::BtOn {
                id: info.Id()?.to_string_lossy(),
                name: info.Name()?.to_string_lossy(),
                initial: !added_listed.load(Ordering::Relaxed),
            });
        }
        Ok(())
    }))?;
    watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, info| {
        if let Some(info) = info.as_ref() {
            let _ = tx.send(Msg::BtOff(info.Id()?.to_string_lossy()));
        }
        Ok(())
    }))?;
    // A watcher only keeps sending Added and Removed if Updated has a handler too.
    watcher.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, _| Ok(())))?;
    watcher.EnumerationCompleted(&TypedEventHandler::new(move |_, _| {
        listed.store(true, Ordering::Relaxed);
        let _ = listed_tx.send(Msg::BtListed);
        Ok(())
    }))?;
    watcher.Start()?;
    Ok(watcher)
}

fn usb_info(path: &str) -> DeviceInfo {
    let id = instance_id(path);
    let name = locate(&id).and_then(device_name).unwrap_or_else(|| "USB device".into());
    DeviceInfo { id, name, class: DeviceClass::Usb }
}

/// Describes a drive letter that lives on a USB device; None for every other drive.
fn usb_drive_info(letter: char) -> Option<DeviceInfo> {
    let (node, id) = usb_node_of_drive(letter)?;
    let name = volume_label(letter).or_else(|| device_name(node)).unwrap_or_else(|| "USB drive".into());
    Some(DeviceInfo { id, name, class: DeviceClass::Drive(letter) })
}

fn volume_label(letter: char) -> Option<String> {
    let mut buf = [0u16; 64];
    let root = wide(&format!("{letter}:\\"));
    unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), Some(&mut buf), None, None, None, None) }.ok()?;
    Some(from_wide(&buf)).filter(|s| !s.trim().is_empty())
}

/// Asks Windows to stop the whole USB device behind a drive, as the tray's "Eject" does.
fn eject(letter: char) -> std::result::Result<(), String> {
    // shortcut: USB only (no Thunderbolt disks or PCI card readers), extend when someone has one.
    let letter = letter.to_ascii_uppercase();
    if holds_windows(letter) {
        return Err("Windows runs from it".into());
    }
    let (node, _) = usb_node_of_drive(letter).ok_or("not a USB drive")?;
    let mut veto = PNP_VETO_TYPE::default();
    let mut who = [0u16; 260]; // asking for the name also keeps Windows from showing its own dialog
    match unsafe { CM_Request_Device_EjectW(node, Some(&mut veto), Some(&mut who), 0) } {
        CR_SUCCESS => Ok(()),
        err => Err(format!("refused, {err:?}, {veto:?}, {:?}", from_wide(&who))),
    }
}

/// Also true when Windows does not say where it is, so that nothing is ejected on a guess.
fn holds_windows(letter: char) -> bool {
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) };
    len == 0 || from_wide(&buf).chars().next().is_none_or(|c| c.eq_ignore_ascii_case(&letter))
}

// ---- device tree ----

/// Opens a device path; `access` 0 is enough for queries and works while others hold the device.
pub(super) fn open(path: &str, access: u32) -> Result<Owned<HANDLE>> {
    let path = wide(path);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    unsafe {
        CreateFileW(PCWSTR(path.as_ptr()), access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
            .map(|h| Owned::new(h))
    }
}

fn storage_number(path: &str) -> Option<(u32, u32)> {
    let handle = open(path, 0).ok()?;
    let mut out = STORAGE_DEVICE_NUMBER::default();
    let size = size_of::<STORAGE_DEVICE_NUMBER>() as u32;
    let ptr = &mut out as *mut _ as *mut _;
    unsafe { DeviceIoControl(*handle, IOCTL_STORAGE_GET_DEVICE_NUMBER, None, 0, Some(ptr), size, Some(&mut 0), None) }
        .ok()?;
    Some((out.DeviceType, out.DeviceNumber))
}

fn usb_node_of_drive(letter: char) -> Option<(u32, String)> {
    let number = storage_number(&format!(r"\\.\{letter}:"))?;
    let disk = interfaces(&GUID_DEVINTERFACE_DISK).into_iter().find(|p| storage_number(p) == Some(number))?;
    let mut node = locate(&instance_id(&disk))?;
    loop {
        let id = node_id(node)?;
        // `&MI_` nodes are single functions of a composite device; the device itself is above.
        if id.starts_with("USB\\") && !id.contains("&MI_") {
            return Some((node, id));
        }
        let mut parent = 0;
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
            return None;
        }
        node = parent;
    }
}

/// Paths of all present interfaces of a class.
pub(super) fn interfaces(class: &GUID) -> Vec<String> {
    let mut len = 0;
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, class, None, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize + 1024]; // room for devices that arrive in between
    match unsafe { CM_Get_Device_Interface_ListW(class, None, &mut buf, flags) } {
        CR_SUCCESS => multi_sz(&buf),
        _ => Vec::new(),
    }
}

pub(super) fn multi_sz(buf: &[u16]) -> Vec<String> {
    buf.split(|&c| c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

pub(super) fn locate(instance_id: &str) -> Option<u32> {
    let (mut node, id) = (0, wide(instance_id));
    let found = unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) };
    (found == CR_SUCCESS).then_some(node)
}

fn node_id(node: u32) -> Option<String> {
    let mut buf = [0u16; 201]; // MAX_DEVICE_ID_LEN plus the NUL
    let ok = unsafe { CM_Get_Device_IDW(node, &mut buf, 0) } == CR_SUCCESS;
    ok.then(|| from_wide(&buf).to_uppercase())
}

pub(super) fn property(node: u32, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let (mut kind, mut buf) = (DEVPROPTYPE::default(), vec![0u8; 4096]);
    let mut len = buf.len() as u32;
    let got = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(buf.as_mut_ptr()), &mut len, 0) };
    buf.truncate(len as usize);
    (got == CR_SUCCESS && !buf.is_empty()).then_some(buf)
}

fn property_wide(node: u32, key: &DEVPROPKEY) -> Option<Vec<u16>> {
    Some(property(node, key)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())
}

pub(super) fn device_name(node: u32) -> Option<String> {
    // The name the device itself gives comes first; Windows often only knows "USB Composite Device".
    [DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_FriendlyName, DEVPKEY_Device_DeviceDesc]
        .iter()
        .filter_map(|key| property_wide(node, key))
        .map(|name| from_wide(&name).trim().to_string())
        .find(|name| !name.is_empty())
}

/// (setup class, hardware ids) of a node and everything below it.
fn subtree(root: u32) -> Vec<(String, String)> {
    let (mut found, mut todo) = (Vec::new(), vec![root]);
    while let Some(node) = todo.pop() {
        let class = property_wide(node, &DEVPKEY_Device_Class).map(|c| from_wide(&c)).unwrap_or_default();
        let ids = property_wide(node, &DEVPKEY_Device_HardwareIds).map(|i| multi_sz(&i).join(" ")).unwrap_or_default();
        found.push((class, ids));
        let mut next = 0;
        let mut more = unsafe { CM_Get_Child(&mut next, node, 0) } == CR_SUCCESS;
        while more {
            todo.push(next);
            let previous = next;
            more = unsafe { CM_Get_Sibling(&mut next, previous, 0) } == CR_SUCCESS;
        }
    }
    found
}

// ---- window ----

thread_local! {
    static WINDOW_TX: OnceCell<Sender<Msg>> = const { OnceCell::new() };
}

fn window_thread(tx: Sender<Msg>, ready: Sender<Result<isize>>) {
    let _ = WINDOW_TX.with(|cell| cell.set(tx));
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        dbcc_classguid: GUID_DEVINTERFACE_USB_DEVICE,
        ..Default::default()
    };
    let filter = &filter as *const _ as *const _;
    let registration =
        unsafe { RegisterDeviceNotificationW(HANDLE(hwnd.0), filter, DEVICE_NOTIFY_WINDOW_HANDLE) };
    if let Err(e) = &registration {
        log::warn!("devices: no USB notifications: {e}");
    }
    let _ = ready.send(Ok(hwnd.0 as isize));
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&msg) };
    }
    if let Ok(handle) = registration {
        let _ = unsafe { UnregisterDeviceNotification(handle) };
    }
}

/// A never-shown top-level window: message-only windows do not get the volume broadcasts.
fn create_window() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("IsleDevices"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly when the provider is started a second time
        let (style, name) = (WS_EX_TOOLWINDOW, w!("IsleDevices"));
        CreateWindowExW(style, name, name, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_DEVICECHANGE => {
            let arrived = wparam.0 as u32 == DBT_DEVICEARRIVAL;
            if (arrived || wparam.0 as u32 == DBT_DEVICEREMOVECOMPLETE) && lparam.0 != 0 {
                if let Some(msg) = unsafe { read_broadcast(lparam.0 as *const DEV_BROADCAST_HDR, arrived) } {
                    WINDOW_TX.with(|tx| tx.get().map(|tx| tx.send(msg)));
                }
            }
            LRESULT(1)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// `header` must come from a WM_DEVICECHANGE arrival or removal message.
unsafe fn read_broadcast(header: *const DEV_BROADCAST_HDR, arrived: bool) -> Option<Msg> {
    unsafe {
        match (*header).dbch_devicetype {
            DBT_DEVTYP_VOLUME => {
                let volume = &*(header as *const DEV_BROADCAST_VOLUME);
                (volume.dbcv_flags.0 & DBTF_NET.0 == 0).then_some(Msg::Volumes(volume.dbcv_unitmask, arrived))
            }
            DBT_DEVTYP_DEVICEINTERFACE => {
                let offset = std::mem::offset_of!(DEV_BROADCAST_DEVICEINTERFACE_W, dbcc_name);
                let len = ((*header).dbch_size as usize).saturating_sub(offset) / 2;
                let name = std::slice::from_raw_parts((header as *const u8).add(offset) as *const u16, len);
                Some(Msg::Usb(from_wide(name), arrived))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, class: DeviceClass) -> DeviceInfo {
        DeviceInfo { id: id.into(), name: id.into(), class }
    }

    #[test]
    fn letters_from_unit_mask() {
        assert_eq!(letters(0).count(), 0);
        assert_eq!(letters(0b1_0100).collect::<String>(), "CE");
        assert_eq!(letters(1 << 25 | 1).collect::<String>(), "AZ");
        assert_eq!(letters(1 << 26).count(), 0);
    }

    #[test]
    fn ids_from_paths() {
        let path = r"\\?\USB#VID_1234&PID_5678#7&abc123&0&1#{a5dcbf10-6530-11d2-901f-00c04fb951ed}";
        assert_eq!(instance_id(path), r"USB\VID_1234&PID_5678\7&ABC123&0&1");
        assert_eq!(bt_key("Bluetooth#Bluetooth00:11-aa:bb"), bt_key("BluetoothLE#BluetoothLE00:11-aa:bb"));
    }

    #[test]
    fn usb_stick_is_one_drive_event_each_way() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        t.settle(device("stick", DeviceClass::Usb), now);
        t.settle(device("stick", DeviceClass::Usb), now);
        assert!(t.take_due(now, |_| true).is_empty());
        let drive = device("stick", DeviceClass::Drive('E'));
        assert_eq!(t.arrived(drive.clone()), Some(DeviceEvent::Connected(drive.clone())));
        assert_eq!(t.arrived(device("stick", DeviceClass::Drive('F'))), None);
        assert!(t.take_due(now + DISK_SETTLE, |_| true).is_empty());
        assert_eq!(t.volume_gone('F'), None);
        assert_eq!(t.volume_gone('E'), Some(DeviceEvent::Disconnected(drive)));
        assert_eq!(t.gone("stick"), None);
    }

    #[test]
    fn what_is_there_at_start_is_present_not_connected() {
        let mut t = Tracker::default();
        assert_eq!(t.present(), []);
        let (stick, disk) = (device("z", DeviceClass::Drive('E')), device("y", DeviceClass::Drive('F')));
        let (mouse, hub) = (device("b", DeviceClass::Usb), device("a", DeviceClass::Usb));
        for d in [&mouse, &disk, &hub, &stick] {
            t.arrived(d.clone());
        }
        t.bt_on("BluetoothLE#BluetoothLE00:11-aa:bb".into(), "Buds".into());
        t.bt_on("Bluetooth#Bluetooth00:11-aa:bb".into(), "Buds".into());
        let buds = DeviceInfo { id: "bluetooth:aa:bb".into(), name: "Buds".into(), class: DeviceClass::Bluetooth };
        let expected = [&stick, &disk, &hub, &mouse, &buds].map(|d| DeviceEvent::Present(d.clone()));
        assert_eq!(t.present(), expected);
        // Seen again: swallowed. Gone: once, with the same info. New: connected.
        assert_eq!(t.arrived(stick.clone()), None);
        assert_eq!(t.volume_gone('E'), Some(DeviceEvent::Disconnected(stick)));
        assert_eq!(t.volume_gone('E'), None);
        let new = device("new", DeviceClass::Usb);
        assert_eq!(t.arrived(new.clone()), Some(DeviceEvent::Connected(new)));
    }

    #[test]
    fn stick_that_mounts_during_start_is_present_as_a_drive() {
        let mut t = Tracker::default();
        t.arrived(device("stick", DeviceClass::Usb));
        let drive = device("stick", DeviceClass::Drive('E'));
        t.arrived(drive.clone());
        assert_eq!(t.present(), [DeviceEvent::Present(drive.clone())]);
        // Its held arrival is swallowed, a held removal reported once.
        assert_eq!(t.arrived(drive.clone()), None);
        assert_eq!(t.volume_gone('E'), Some(DeviceEvent::Disconnected(drive)));
        assert_eq!(t.gone("stick"), None);
    }

    fn buds_on() -> Msg {
        Msg::BtOn { id: "Bluetooth#Bluetooth00:11-aa:bb".into(), name: "Buds".into(), initial: true }
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    #[test]
    fn removal_during_the_bluetooth_listing_is_held() {
        let (tx, rx) = mpsc::channel();
        let mut t = Tracker::default();
        let drive = device("stick", DeviceClass::Drive('E'));
        t.arrived(drive.clone());
        for msg in [Msg::BtListed, Msg::Volumes(1 << 4, false), buds_on(), Msg::BtListed, Msg::Eject('F')] {
            tx.send(msg).unwrap();
        }
        let held = list_bluetooth(&rx, &mut t, 2, far());
        assert!(matches!(held.iter().collect::<Vec<_>>()[..], [Msg::Volumes(0b1_0000, false)]));
        // Both watchers are through: what follows is left for the main loop.
        assert!(matches!(rx.try_recv(), Ok(Msg::Eject('F'))));
        let present = t.present();
        assert_eq!(present.len(), 2);
        assert_eq!(present[0], DeviceEvent::Present(drive.clone()));
        assert!(matches!(&present[1], DeviceEvent::Present(d) if d.name == "Buds"));
        assert_eq!(t.volume_gone('E'), Some(DeviceEvent::Disconnected(drive)));
    }

    #[test]
    fn eject_during_the_bluetooth_listing_is_held() {
        let (tx, rx) = mpsc::channel();
        for msg in [Msg::Eject('E'), Msg::Volumes(1 << 4, false), Msg::BtListed] {
            tx.send(msg).unwrap();
        }
        let held = list_bluetooth(&rx, &mut Tracker::default(), 1, far());
        assert!(matches!(held.iter().collect::<Vec<_>>()[..], [Msg::Eject('E'), Msg::Volumes(_, false)]));
    }

    #[test]
    fn stop_ends_the_bluetooth_listing_and_reaches_the_main_loop() {
        let (tx, rx) = mpsc::channel();
        tx.send(Msg::Stop).unwrap();
        let begun = Instant::now();
        let held = list_bluetooth(&rx, &mut Tracker::default(), 2, begun + Duration::from_secs(60));
        assert!(begun.elapsed() < Duration::from_secs(30));
        assert!(matches!(held.iter().collect::<Vec<_>>()[..], [Msg::Stop]));
    }

    #[test]
    fn bluetooth_listing_gives_up_at_the_deadline() {
        let (tx, rx) = mpsc::channel(); // `tx` stays open, so only the deadline can end the wait
        for msg in [buds_on(), Msg::BtListed, Msg::Eject('E')] {
            tx.send(msg).unwrap();
        }
        let mut t = Tracker::default();
        let deadline = Instant::now() + Duration::from_millis(200);
        let held = list_bluetooth(&rx, &mut t, 2, deadline);
        assert!(Instant::now() >= deadline);
        assert!(matches!(held.iter().collect::<Vec<_>>()[..], [Msg::Eject('E')]));
        assert_eq!(t.present().len(), 1);
    }

    #[test]
    fn plain_usb_waits_then_reports_once() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        t.settle(device("mouse", DeviceClass::Usb), now);
        let due = t.take_due(now + SETTLE, |_| false);
        assert_eq!(due.len(), 1);
        assert!(t.arrived(due[0].clone()).is_some());
        t.settle(device("mouse", DeviceClass::Usb), now);
        assert_eq!(t.next_due(), None);
        assert!(t.gone("mouse").is_some());
        // Gone again before it settled: nobody needs to hear about it.
        t.settle(device("blip", DeviceClass::Usb), now);
        assert_eq!(t.gone("blip"), None);
        assert_eq!(t.next_due(), None);
    }

    #[test]
    fn a_disk_waits_longer_for_its_volume() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        t.settle(device("stick", DeviceClass::Usb), now);
        assert!(SETTLE >= Duration::from_secs(2));
        // Not mounted yet when the ordinary wait is over: still nothing to report.
        assert!(t.take_due(now + SETTLE, |_| true).is_empty());
        assert_eq!(t.next_due(), Some(now + DISK_SETTLE));
        assert!(t.arrived(device("stick", DeviceClass::Drive('E'))).is_some());
        assert!(t.take_due(now + DISK_SETTLE, |_| true).is_empty());
        // A disk that never mounts is reported as a plain device in the end.
        t.settle(device("blank", DeviceClass::Usb), now);
        assert!(t.take_due(now + SETTLE, |_| true).is_empty());
        assert_eq!(t.take_due(now + DISK_SETTLE, |_| true).len(), 1);
    }

    #[test]
    fn bluetooth_device_is_gone_with_its_last_half() {
        let (classic, le) = ("Bluetooth#Bluetooth00:11-aa:bb", "BluetoothLE#BluetoothLE00:11-aa:bb");
        let mut t = Tracker::default();
        assert!(matches!(t.bt_on(classic.into(), "Buds".into()), Some(DeviceEvent::Connected(_))));
        assert_eq!(t.bt_on(le.into(), "LE_Buds".into()), None);
        assert_eq!(t.bt_off(le), None);
        assert_eq!(t.bt_on(le.into(), "LE_Buds".into()), None);
        assert_eq!(t.bt_off(classic), None);
        assert!(matches!(t.bt_off(le), Some(DeviceEvent::Disconnected(d)) if d.name == "Buds"));
        assert_eq!(t.bt_off(le), None);
    }

    #[test]
    fn windows_drive_is_never_ejected() {
        let root = std::env::var("SystemRoot").unwrap();
        let letter = root.chars().next().unwrap();
        assert!(holds_windows(letter.to_ascii_uppercase()) && holds_windows(letter.to_ascii_lowercase()));
        assert!(!holds_windows(if letter.eq_ignore_ascii_case(&'Q') { 'R' } else { 'Q' }));
    }

    #[test]
    fn card_in_a_known_reader_is_a_new_drive() {
        let mut t = Tracker::default();
        t.arrived(device("reader", DeviceClass::Usb));
        assert!(t.arrived(device("reader", DeviceClass::Drive('G'))).is_some());
        assert!(t.volume_gone('G').is_some());
        assert!(t.arrived(device("reader", DeviceClass::Drive('G'))).is_some());
    }

    #[test]
    fn class_from_subtree() {
        let node = |c: &str, i: &str| (c.to_string(), i.to_string());
        assert_eq!(classify(&[node("USB", ""), node("HIDClass", "")]), DeviceClass::Usb);
        assert_eq!(classify(&[node("USB", ""), node("MEDIA", "")]), DeviceClass::Audio);
        assert_eq!(classify(&[node("MEDIA", ""), node("Camera", "")]), DeviceClass::Usb);
        assert_eq!(classify(&[node("Bluetooth", ""), node("MEDIA", "")]), DeviceClass::Usb);
        let pad = node("HIDClass", "HID\\X HID_DEVICE_SYSTEM_GAME");
        assert_eq!(classify(&[node("MEDIA", ""), pad]), DeviceClass::Controller);
    }

    /// Diagnostic for real hardware: what is plugged in, and that a dropped provider goes away.
    /// `cargo test -p isle-win present_devices -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the connected devices"]
    fn present_devices() {
        for letter in letters(unsafe { GetLogicalDrives() }) {
            let number = storage_number(&format!(r"\\.\{letter}:"));
            println!("{letter}: on disk {number:?}, label {:?}, {:?}", volume_label(letter), usb_drive_info(letter));
        }
        for disk in interfaces(&GUID_DEVINTERFACE_DISK) {
            println!("disk {:?} {}, node {:?}", storage_number(&disk), instance_id(&disk), locate(&instance_id(&disk)));
        }
        for path in interfaces(&GUID_DEVINTERFACE_USB_DEVICE) {
            let info = usb_info(&path);
            let class = locate(&info.id).map(|node| classify(&subtree(node)));
            println!("{class:?} {:?} {}", info.name, info.id);
        }
        let window = || unsafe { FindWindowW(w!("IsleDevices"), None) }.is_ok();
        let (sink, events) = Sink::channel();
        let provider = start(sink).unwrap();
        assert!(window());
        std::thread::sleep(Duration::from_secs(2));
        drop(provider);
        // Every sink is gone only once the worker thread has ended.
        let end = loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(event) => assert!(matches!(event, SysEvent::Device(DeviceEvent::Present(_))), "{event:?}"),
                Err(end) => break end,
            }
        };
        assert_eq!(end, RecvTimeoutError::Disconnected);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!window());
        println!("started and stopped: window gone, worker ended");
    }
}

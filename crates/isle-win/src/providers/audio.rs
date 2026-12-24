//! What the five audio providers share: a COM worker thread, device lookup, change
//! notifications, and following the volume of whichever device is the default.

use crate::provider::{Provider, Sink};
use crate::util::trouble::Trouble;
use crate::util::worker::{Worker, WorkerSink};
use isle_core::sys::{AudioDevice, AudioKind, Command, SysEvent};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use windows::core::{implement, Result, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_EnumeratorName, PKEY_Device_FriendlyName};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};

pub enum Msg {
    /// A device came, went, or became the default.
    Devices,
    /// The followed endpoint's level or mute changed.
    Level,
    Command(Command),
    Stop,
}

/// A provider that is one COM thread fed by a channel.
struct ComWorker {
    tx: Sender<Msg>,
    wants: fn(&Command) -> bool,
    worker: Worker,
}

impl Provider for ComWorker {
    fn command(&mut self, cmd: &Command) {
        // Every command reaches every provider, and waking one makes it look at the OS again.
        if (self.wants)(cmd) {
            let _ = self.tx.send(Msg::Command(cmd.clone()));
        }
    }

    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for ComWorker {
    fn drop(&mut self) {
        self.worker.signal();
        let _ = self.tx.send(Msg::Stop);
    }
}

/// Runs `body` on its own thread with COM initialized; `wants` picks the commands it gets. `body` returns when it receives
/// `Msg::Stop`; an error means audio cannot be watched now, and the host tries again later.
pub fn spawn(
    name: &'static str,
    sink: Sink,
    wants: fn(&Command) -> bool,
    body: impl FnOnce(WorkerSink, Sender<Msg>, Receiver<Msg>) -> Result<()> + Send + 'static,
) -> Result<Box<dyn Provider>> {
    let (tx, rx) = channel();
    let callbacks = tx.clone();
    let worker = Worker::spawn(&format!("isle-{name}"), sink, move |sink| with_com(|| {
        if let Err(e) = body(sink, callbacks, rx) {
            log::warn!("{name}: {e}");
        }
    }))?;
    Ok(Box::new(ComWorker { tx, wants, worker }))
}

/// Everything COM that `body` makes must be gone when it returns.
pub fn with_com(body: impl FnOnce()) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    body();
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
}

/// Takes ownership of a string COM allocated.
pub fn take_string(s: PWSTR) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe {
        let text = String::from_utf16_lossy(s.as_wide());
        CoTaskMemFree(Some(s.0 as _));
        text
    }
}

pub fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub fn default_device(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<IMMDevice> {
    default_for(devices, flow, eConsole)
}

fn default_for(devices: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Result<IMMDevice> {
    unsafe { devices.GetDefaultAudioEndpoint(flow, role) }
}

pub fn device_id(device: &IMMDevice) -> Result<String> {
    Ok(take_string(unsafe { device.GetId() }?))
}

/// Id, name and kind. `is_default` is left false: only a list needs it, and the caller knows.
pub fn describe(device: &IMMDevice) -> Result<AudioDevice> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }?;
    let text = |key: &PROPERTYKEY| unsafe { store.GetValue(key) }.map(|v| v.to_string()).unwrap_or_default();
    let form = unsafe { store.GetValue(&PKEY_AudioEndpoint_FormFactor) }.and_then(|v| u32::try_from(&v));
    Ok(AudioDevice {
        id: device_id(device)?,
        name: text(&PKEY_Device_FriendlyName),
        kind: kind_of(EndpointFormFactor(form.map_or(-1, |f| f as i32)), &text(&PKEY_Device_EnumeratorName)),
        is_default: false,
    })
}

/// `enumerator` is the bus that found the device: "HDAUDIO", "USB", "BTHENUM", "ROOT"...
/// It wins over the form factor, because software devices all claim to be speakers.
fn kind_of(form: EndpointFormFactor, enumerator: &str) -> AudioKind {
    let bus = enumerator.to_ascii_uppercase();
    if bus.starts_with("BTH") {
        AudioKind::Bluetooth
    } else if bus == "ROOT" {
        AudioKind::Virtual
    } else {
        #[allow(non_upper_case_globals)]
        match form {
            Speakers => AudioKind::Speakers,
            Headphones => AudioKind::Headphones,
            Headset => AudioKind::Headset,
            DigitalAudioDisplayDevice => AudioKind::Display,
            RemoteNetworkDevice => AudioKind::Virtual,
            _ => AudioKind::Other,
        }
    }
}

/// Sends `Msg::Devices` while it lives.
pub struct DeviceWatch {
    devices: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DeviceWatch {
    pub fn new(devices: &IMMDeviceEnumerator, tx: Sender<Msg>) -> Result<DeviceWatch> {
        let client: IMMNotificationClient = DeviceEvents(tx).into();
        unsafe { devices.RegisterEndpointNotificationCallback(&client) }?;
        Ok(DeviceWatch { devices: devices.clone(), client })
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        let _ = unsafe { self.devices.UnregisterEndpointNotificationCallback(&self.client) };
    }
}

#[implement(IMMNotificationClient)]
struct DeviceEvents(Sender<Msg>);

impl DeviceEvents {
    fn changed(&self) -> Result<()> {
        let _ = self.0.send(Msg::Devices);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for DeviceEvents_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.changed()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.changed()
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.changed()
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.changed()
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct LevelEvents(Sender<Msg>);

impl IAudioEndpointVolumeCallback_Impl for LevelEvents_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let _ = self.0.send(Msg::Level);
        Ok(())
    }
}

/// The volume control of one device, with its change callback registered.
struct Endpoint {
    device: AudioDevice,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Endpoint {
    fn bind(device: &IMMDevice, tx: &Sender<Msg>) -> Result<Endpoint> {
        let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }?;
        let callback: IAudioEndpointVolumeCallback = LevelEvents(tx.clone()).into();
        let device = describe(device)?;
        unsafe { volume.RegisterControlChangeNotify(&callback) }?;
        Ok(Endpoint { device, volume, callback })
    }

    fn read(&self) -> Result<Level> {
        unsafe {
            Ok(Level {
                device: self.device.clone(),
                level: self.volume.GetMasterVolumeLevelScalar()?,
                muted: self.volume.GetMute()?.as_bool(),
            })
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

pub struct Level {
    pub device: AudioDevice,
    pub level: f32,
    pub muted: bool,
}

/// The devices followed: whichever are the defaults for these roles at the moment, each once.
struct Defaults {
    devices: IMMDeviceEnumerator,
    flow: EDataFlow,
    roles: &'static [ERole],
    tx: Sender<Msg>,
    bound: Vec<Endpoint>,
    /// There is a default device that is not bound.
    partial: bool,
    trouble: Trouble,
}

impl Defaults {
    /// Binds what has become a default and lets go of what no longer is one.
    fn bind(&mut self) {
        let mut old = std::mem::take(&mut self.bound);
        let found = self.roles.iter().map(|role| {
            let device = default_for(&self.devices, self.flow, *role)?;
            Ok((device_id(&device)?, device))
        });
        let (bound, outcome) = open_each(found, |id, device| match old.iter().position(|e| e.device.id == id) {
            Some(i) => Ok(old.swap_remove(i)),
            None => Endpoint::bind(&device, &self.tx),
        });
        self.bound = bound;
        self.partial = outcome.is_err();
        self.trouble.check(outcome);
    }

    /// The level of each, in the order of the roles. Empty while there is no such device.
    fn read(&mut self) -> Vec<Level> {
        let mut levels = Vec::new();
        for _ in 0..2 {
            // Cheap enough to do on every wake-up, so a missed notification cannot strand us.
            self.bind();
            let count = self.bound.len();
            levels.clear();
            // unreadable means invalidated: let go of it and bind it afresh, once
            self.bound.retain(|endpoint| endpoint.read().map(|level| levels.push(level)).is_ok());
            if self.bound.len() == count {
                return levels;
            }
        }
        self.partial = true;
        levels
    }
}

/// Opens each device found, once. The error is that of a device which exists and could not be looked up or opened;
/// that there is none for a role is no error.
fn open_each<D, E>(found: impl Iterator<Item = Result<(String, D)>>, mut open: impl FnMut(&str, D) -> Result<E>) -> (Vec<E>, Result<()>) {
    let (mut seen, mut opened, mut outcome) = (Vec::new(), Vec::new(), Ok(()));
    for device in found {
        let result = match device {
            Ok((id, _)) if seen.contains(&id) => continue,
            Ok((id, device)) => {
                let result = open(&id, device);
                seen.push(id);
                result
            }
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => continue,
            Err(e) => Err(e),
        };
        match result {
            Ok(it) => opened.push(it),
            Err(e) => outcome = Err(e),
        }
    }
    (opened, outcome)
}

/// Follows the volume of the default `flow` devices for these roles, and carries out each command on all of them.
/// `state` gets one level for each device, in the order of the roles; none while there is no device.
/// It is also told whether a default device is missing there, because it could not be looked up, opened or read.
#[allow(clippy::too_many_arguments)]
pub fn follow_default<S: Clone + PartialEq>(
    flow: EDataFlow,
    roles: &'static [ERole],
    sink: WorkerSink,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    state: fn(Vec<Level>, bool) -> S,
    event: fn(S) -> SysEvent,
    execute: fn(&Command, &IAudioEndpointVolume) -> Result<()>,
) -> Result<()> {
    let devices = enumerator()?;
    let _watch = DeviceWatch::new(&devices, tx.clone())?;
    let trouble = Trouble::new("volume of the default device");
    let mut defaults = Defaults { devices, flow, roles, tx, bound: Vec::new(), partial: false, trouble };
    let mut last: Option<S> = None;
    loop {
        let levels = defaults.read();
        let now = state(levels, defaults.partial);
        if last.as_ref() != Some(&now) {
            sink.send(event(now.clone()));
            last = Some(now);
        }

        // Unbound means no device, or one that is still starting up: look again in a second.
        let settled = !defaults.partial && !defaults.bound.is_empty();
        let first = if settled { rx.recv().ok() } else { rx.recv_timeout(Duration::from_secs(1)).ok() };
        for msg in first.into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Stop => return Ok(()),
                Msg::Command(cmd) => {
                    // Its sender may show the wish already: it gets an answer, also when nothing has changed.
                    last = None;
                    for endpoint in &defaults.bound {
                        if let Err(e) = execute(&cmd, &endpoint.volume) {
                            log::warn!("{cmd:?}: {e}");
                        }
                    }
                }
                Msg::Devices | Msg::Level => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL};

    #[test]
    fn a_worker_only_wakes_for_its_own_commands() {
        let (tx, rx) = channel();
        let idle = Worker::spawn("test", Sink::channel().0, |_| ()).unwrap();
        let mut worker = ComWorker { tx, wants: |c| matches!(c, Command::SetVolume(_)), worker: idle };
        worker.command(&Command::SetMicMute(true));
        worker.command(&Command::SetVolume(0.5));
        let got: Vec<Msg> = rx.try_iter().collect();
        assert!(matches!(got[..], [Msg::Command(Command::SetVolume(_))]));
    }

    /// What `open_each` makes of these: what is open, and whether something is missing. "locked" cannot be opened.
    fn opened(found: Vec<Result<&str>>) -> (Vec<String>, bool) {
        let mut tried = Vec::new();
        let (open, outcome) = open_each(found.into_iter().map(|id| Ok((id?.to_string(), ()))), |id, ()| {
            assert!(!tried.contains(&id.to_string()), "{id} is opened once");
            tried.push(id.to_string());
            if id == "locked" { Err(E_ACCESSDENIED.into()) } else { Ok(id.to_string()) }
        });
        (open, outcome.is_err())
    }

    #[test]
    fn a_device_that_exists_and_is_not_open_is_missed() {
        let open = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let none = || Err(ERROR_NOT_FOUND.to_hresult().into());
        assert_eq!(opened(vec![Ok("a"), Ok("b")]), (open(&["a", "b"]), false));
        assert_eq!(opened(vec![Ok("a"), Ok("a")]), (open(&["a"]), false), "one device for both roles");
        assert_eq!(opened(vec![Ok("locked"), Ok("b")]), (open(&["b"]), true));
        assert_eq!(opened(vec![Ok("a"), Ok("locked")]), (open(&["a"]), true));
        assert_eq!(opened(vec![Ok("locked"), Ok("locked")]), (vec![], true));
        assert_eq!(opened(vec![Err(E_FAIL.into()), Ok("b")]), (open(&["b"]), true), "it could not be looked up");
        assert_eq!(opened(vec![Ok("a"), Err(E_FAIL.into())]), (open(&["a"]), true));
        assert_eq!(opened(vec![none(), Ok("b")]), (open(&["b"]), false), "there is none for that role");
        assert_eq!(opened(vec![none(), none()]), (vec![], false));
    }

    #[test]
    fn kind_prefers_the_bus_over_the_form_factor() {
        assert_eq!(kind_of(Speakers, "HDAUDIO"), AudioKind::Speakers);
        assert_eq!(kind_of(Speakers, "ROOT"), AudioKind::Virtual);
        assert_eq!(kind_of(Headphones, "BTHENUM"), AudioKind::Bluetooth);
        assert_eq!(kind_of(DigitalAudioDisplayDevice, "HDAUDIO"), AudioKind::Display);
        assert_eq!(kind_of(EndpointFormFactor(-1), ""), AudioKind::Other);
    }
}

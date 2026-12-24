//! Output and input device lists. Emits SysEvent::AudioDevices; executes SetDefaultOutput.

use super::audio::{default_device, describe, device_id, enumerator, spawn, DeviceWatch, Msg};
use crate::provider::{Provider, Sink};
use crate::util::strings::wide;
use crate::util::worker::WorkerSink;
use isle_core::sys::{AudioDevice, AudioDevices, Command, SysEvent};
use policy::{IPolicyConfig, POLICY_CONFIG_CLIENT};
use std::sync::mpsc::{Receiver, Sender};
use windows::core::{Result, PCWSTR};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    spawn("audio-devices", sink, wants, run)
}

fn wants(cmd: &Command) -> bool {
    matches!(cmd, Command::SetDefaultOutput(_))
}

fn run(sink: WorkerSink, tx: Sender<Msg>, rx: Receiver<Msg>) -> Result<()> {
    let devices = enumerator()?;
    let _watch = DeviceWatch::new(&devices, tx)?;
    let mut last = None;
    loop {
        match snapshot(&devices) {
            Ok(now) if last.as_ref() != Some(&now) => {
                sink.send(SysEvent::AudioDevices(now.clone()));
                last = Some(now);
            }
            Ok(_) => {}
            Err(e) => log::warn!("listing audio devices: {e}"),
        }
        // One device change arrives as a burst of notifications; take them all before listing again.
        for msg in rx.recv().into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Stop => return Ok(()),
                Msg::Command(Command::SetDefaultOutput(id)) => {
                    if let Err(e) = set_default(&id) {
                        log::warn!("switching the default output to {id}: {e}");
                    }
                }
                _ => {}
            }
        }
    }
}

fn snapshot(devices: &IMMDeviceEnumerator) -> Result<AudioDevices> {
    Ok(AudioDevices { outputs: list(devices, eRender)?, inputs: list(devices, eCapture)? })
}

fn list(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<Vec<AudioDevice>> {
    let default = default_device(devices, flow).and_then(|d| device_id(&d)).ok();
    unsafe {
        let all = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        // A device that vanishes while we list is simply left out.
        let described = (0..all.GetCount()?).filter_map(|i| all.Item(i).and_then(|d| describe(&d)).ok());
        Ok(described.map(|d| AudioDevice { is_default: Some(&d.id) == default.as_ref(), ..d }).collect())
    }
}

/// For all three roles, so calls and system sounds move along with everything else.
fn set_default(id: &str) -> Result<()> {
    let id = wide(id);
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia, eCommunications] {
            policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).ok()?;
        }
    }
    Ok(())
}

/// The undocumented interface behind the Windows sound settings. Only `SetDefaultEndpoint` is
/// called; the rest are here because a COM method is found by its position.
#[allow(dead_code, non_snake_case)]
mod policy {
    use std::ffi::c_void;
    use windows::core::{interface, IUnknown, GUID, HRESULT, PCWSTR};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{ERole, WAVEFORMATEX};

    pub const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut WAVEFORMATEX) -> HRESULT;
        fn GetDeviceFormat(&self, id: PCWSTR, default: i32, format: *mut *mut WAVEFORMATEX) -> HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, id: PCWSTR, endpoint: *mut WAVEFORMATEX, mix: *mut WAVEFORMATEX) -> HRESULT;
        fn GetProcessingPeriod(&self, id: PCWSTR, default: i32, period: *mut i64, minimum: *mut i64) -> HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(&self, id: PCWSTR, key: *const PROPERTYKEY, value: *mut c_void) -> HRESULT;
        fn SetPropertyValue(&self, id: PCWSTR, key: *const PROPERTYKEY, value: *mut c_void) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
    }
}

#[cfg(test)]
mod tests {
    use super::super::audio::with_com;
    use super::*;

    /// Sends the current default back to itself, which exercises the undocumented call without
    /// changing anything. That only holds while all three roles agree, so it checks first.
    #[test]
    #[ignore = "talks to this machine's audio settings"]
    fn sets_the_default_output_to_what_it_already_is() {
        with_com(|| {
            let devices = enumerator().unwrap();
            let roles = || {
                [eConsole, eMultimedia, eCommunications]
                    .map(|r| device_id(&unsafe { devices.GetDefaultAudioEndpoint(eRender, r) }.unwrap()).unwrap())
            };
            let before = roles();
            println!("console, multimedia, communications: {before:?}");
            if before.iter().any(|id| *id != before[0]) {
                println!("roles differ; not touching them");
                return;
            }
            set_default(&before[0]).unwrap();
            assert_eq!(roles(), before);
        });
    }
}

//! Battery levels of wireless peripherals (Bluetooth, and Razer over HID). Emits SysEvent::Peripherals.
//!
//! Razer devices are only ever sent the two reads in [`Query`]. Never add a command that
//! writes: the same channel carries DPI, lighting and firmware settings.

use super::devices::{device_name, instance_id, interfaces, locate, multi_sz, open, property};
use crate::provider::{Provider, Sink};
use crate::util::strings::from_wide;
use crate::util::worker::watch;
use isle_core::sys::{DeviceClass, PeripheralBattery, Peripherals, SysEvent};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{w, Error, Owned, Result, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Devices::Properties::DEVPKEY_Device_ContainerId;
use windows::Win32::Foundation::{DEVPROPKEY, GENERIC_READ, GENERIC_WRITE, HANDLE};

const INTERVAL: Duration = Duration::from_secs(60);
/// How long the last level of a device that no longer answers stays believable.
const KEEP: Duration = Duration::from_secs(30 * 60);

/// Two threads that ask the same mouse at once read each other's answers, so a new one waits for the last.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    watch("peripherals", sink, |sink, stopped| {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut razer, mut sent) = (Razer::default(), None);
        while !sink.stopped() {
            let mut devices = bluetooth();
            devices.extend(razer.poll(sink.stop_flag()));
            if sink.stopped() {
                return; // what was cut short must not look like devices that left
            }
            let state = Peripherals { devices };
            if sent.as_ref() != Some(&state) {
                sink.send(SysEvent::Peripherals(state.clone()));
                sent = Some(state);
            }
            if stopped.recv_timeout(INTERVAL) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    })
}

// ---- Bluetooth ----

/// Battery percentage (one byte), as shown in Settings. Not in the SDK headers.
const BT_BATTERY: DEVPROPKEY =
    DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };
/// Whether the device is connected. Not in the SDK headers.
const BT_CONNECTED: DEVPROPKEY =
    DEVPROPKEY { fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29), pid: 15 };

/// Paired devices keep their last battery level while away, so only connected ones count.
fn bluetooth() -> Vec<PeripheralBattery> {
    let nodes: Vec<(u32, String, Vec<u8>)> = [w!("BTHLE"), w!("BTHENUM"), w!("BTHHFENUM")]
        .into_iter()
        .flat_map(device_ids)
        .filter_map(|id| locate(&id).map(|node| (node, id)))
        .filter_map(|(node, id)| Some((node, id, property(node, &DEVPKEY_Device_ContainerId)?)))
        .collect();
    let mut found: Vec<PeripheralBattery> = Vec::new();
    // Classic headsets report the level on a service node; the device's own node, which knows
    // the name and whether it is connected, shares its container.
    for (device, id, container) in nodes.iter().filter(|(_, id, _)| id.contains("\\DEV_")) {
        let level = nodes
            .iter()
            .filter(|(_, _, c)| c == container)
            .find_map(|(node, _, _)| property(*node, &BT_BATTERY).map(|b| b[0]).filter(|&l| l <= 100));
        let connected = property(*device, &BT_CONNECTED).is_some_and(|b| b[0] != 0);
        log::debug!("peripherals: {id}: battery {level:?}, connected {connected}");
        if let (Some(level), true) = (level, connected) {
            found.push(PeripheralBattery {
                id: id.clone(),
                name: device_name(*device).unwrap_or_else(|| "Bluetooth device".into()),
                class: DeviceClass::Bluetooth,
                level: level as f32 / 100.0,
                charging: None,
            });
        }
    }
    found
}

/// Instance ids of the present devices of one bus enumerator.
fn device_ids(enumerator: PCWSTR) -> Vec<String> {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut len = 0;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, enumerator, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize + 1024]; // room for devices that arrive in between
    match unsafe { CM_Get_Device_ID_ListW(enumerator, &mut buf, flags) } {
        CR_SUCCESS => multi_sz(&buf),
        _ => Vec::new(),
    }
}

// ---- Razer ----

const RAZER_VENDOR: u16 = 0x1532;
const FEATURE_LEN: usize = 91;
/// Which one a device listens to depends on its generation.
const TRANSACTION_IDS: [u8; 3] = [0x1F, 0x3F, 0xFF];

/// The only two requests this program can build for a Razer device. Both only read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Query {
    Battery = 0x80,
    Charging = 0x84,
}

type Report = [u8; 90];

fn report(transaction: u8, query: Query) -> Report {
    let mut r = [0; 90];
    r[1] = transaction;
    r[5] = 2; // data size
    r[6] = 0x07; // command class: power
    r[7] = query as u8;
    r[88] = checksum(&r);
    r
}

fn checksum(r: &Report) -> u8 {
    r[2..88].iter().fold(0, |x, b| x ^ b)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Value(u8),
    /// The dongle is there but the mouse behind it is not talking.
    Asleep,
    Nothing,
}

/// False for a late reply to an earlier request.
fn answers(r: &Report, transaction: u8, query: Query) -> bool {
    r[1] == transaction && r[6] == 0x07 && r[7] == query as u8
}

fn parse(r: &Report, transaction: u8, query: Query) -> Answer {
    if !answers(r, transaction, query) {
        return Answer::Nothing;
    }
    match r[0] {
        2 if r[88] == checksum(r) => Answer::Value(r[9]),
        4 => Answer::Asleep,
        _ => Answer::Nothing,
    }
}

/// Sends one query and returns the last reply seen, which is still "new" or "busy" after 500 ms of silence.
fn ask(device: HANDLE, transaction: u8, query: Query) -> Result<Report> {
    let mut out = [0u8; FEATURE_LEN]; // report id 0, then the report
    out[1..].copy_from_slice(&report(transaction, query));
    if unsafe { HidD_SetFeature(device, out.as_ptr() as *const _, FEATURE_LEN as u32) } == 0 {
        return Err(Error::from_thread());
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let mut back = [0u8; FEATURE_LEN];
        if unsafe { HidD_GetFeature(device, back.as_mut_ptr() as *mut _, FEATURE_LEN as u32) } == 0 {
            return Err(Error::from_thread());
        }
        let mut reply = [0; 90];
        reply.copy_from_slice(&back[1..]);
        if (reply[0] > 1 && answers(&reply, transaction, query)) || Instant::now() >= deadline {
            return Ok(reply);
        }
    }
}

struct RazerInterface {
    path: String,
    device: Owned<HANDLE>,
    product: u16,
    feature_len: u16,
}

fn razer_interfaces() -> Vec<RazerInterface> {
    interfaces(&unsafe { HidD_GetHidGuid() })
        .into_iter()
        .filter(|path| path.to_ascii_lowercase().contains("vid_1532"))
        .filter_map(|path| {
            // Windows owns mice and keyboards, but feature reports work without any access rights.
            let device = open(&path, 0)
                .or_else(|_| open(&path, GENERIC_READ.0 | GENERIC_WRITE.0))
                .inspect_err(|e| log::debug!("peripherals: cannot open {path}: {e}"))
                .ok()?;
            let mut attributes = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
            if unsafe { HidD_GetAttributes(*device, &mut attributes) } == 0 || attributes.VendorID != RAZER_VENDOR {
                return None;
            }
            let feature_len = feature_len(*device)?;
            Some(RazerInterface { path, device, product: attributes.ProductID, feature_len })
        })
        .collect()
}

fn feature_len(device: HANDLE) -> Option<u16> {
    let mut data = PHIDP_PREPARSED_DATA::default();
    if unsafe { HidD_GetPreparsedData(device, &mut data) } == 0 {
        return None;
    }
    let mut caps = HIDP_CAPS::default();
    let status = unsafe { HidP_GetCaps(data, &mut caps) };
    unsafe { HidD_FreePreparsedData(data) };
    (status == HIDP_STATUS_SUCCESS).then_some(caps.FeatureReportByteLength)
}

fn product_name(device: HANDLE) -> Option<String> {
    let mut buf = [0u16; 127];
    let ok = unsafe { HidD_GetProductString(device, buf.as_mut_ptr() as *mut _, size_of_val(&buf) as u32) } != 0;
    Some(from_wide(&buf).trim().to_string()).filter(|name| ok && !name.is_empty())
}

/// The last level a device gave, and how.
struct Reading {
    transaction: u8,
    at: Instant,
    battery: PeripheralBattery,
}

/// A sleeping mouse still has about the battery it last reported, but not forever.
fn latest(fresh: Option<Reading>, known: Option<Reading>, now: Instant) -> Option<Reading> {
    fresh.or(known.filter(|k| now.duration_since(k.at) < KEEP))
}

#[derive(Default)]
struct Razer {
    /// By interface path.
    known: HashMap<String, Reading>,
}

impl Razer {
    fn poll(&mut self, stopped: &AtomicBool) -> Vec<PeripheralBattery> {
        let mut found: Vec<(u16, PeripheralBattery)> = Vec::new();
        for i in razer_interfaces().iter().filter(|i| i.feature_len as usize == FEATURE_LEN) {
            if found.iter().any(|(product, _)| *product == i.product) {
                continue; // another interface of the same device already answered
            }
            let known = self.known.remove(&i.path);
            let ids = known.as_ref().map_or(TRANSACTION_IDS.to_vec(), |k| vec![k.transaction]);
            let mut fresh = None;
            for id in ids {
                if stopped.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                match answer(*i.device, id, Query::Battery) {
                    // A mouse that is on never has 0 left; a dongle says 0 for one it cannot reach.
                    Answer::Value(0) | Answer::Asleep | Answer::Nothing => {}
                    Answer::Value(level) => {
                        if stopped.load(Ordering::Relaxed) {
                            return Vec::new();
                        }
                        let charging = match answer(*i.device, id, Query::Charging) {
                            Answer::Value(c) => Some(c != 0),
                            _ => None,
                        };
                        let battery = PeripheralBattery {
                            id: instance_id(&i.path),
                            name: product_name(*i.device).unwrap_or_else(|| "Razer device".into()),
                            class: DeviceClass::Usb,
                            level: level as f32 / 255.0,
                            charging,
                        };
                        fresh = Some(Reading { transaction: id, at: Instant::now(), battery });
                        break;
                    }
                }
            }
            if let Some(reading) = latest(fresh, known, Instant::now()) {
                found.push((i.product, reading.battery.clone()));
                self.known.insert(i.path.clone(), reading);
            }
        }
        found.into_iter().map(|(_, battery)| battery).collect()
    }
}

fn answer(device: HANDLE, transaction: u8, query: Query) -> Answer {
    let reply = ask(device, transaction, query);
    let answer = reply.as_ref().map_or(Answer::Nothing, |r| parse(r, transaction, query));
    log::debug!("peripherals: transaction {transaction:#04x} {query:?}: {answer:?}");
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_query_bytes() {
        let r = report(0x1F, Query::Battery);
        assert_eq!(r[..8], [0x00, 0x1f, 0x00, 0x00, 0x00, 0x02, 0x07, 0x80]);
        assert!(r[8..88].iter().all(|&b| b == 0));
        assert_eq!(r[88..], [0x85, 0x00]);
        assert_eq!(report(0xFF, Query::Charging)[7], 0x84);
        assert_eq!(report(0xFF, Query::Charging)[88], 0x81);
    }

    #[test]
    fn replies() {
        let mut r = report(0x1F, Query::Battery);
        r[0] = 2;
        r[9] = 200;
        assert_eq!(parse(&r, 0x1F, Query::Battery), Answer::Nothing, "stale checksum");
        r[88] = checksum(&r);
        assert_eq!(parse(&r, 0x1F, Query::Battery), Answer::Value(200));
        assert_eq!(parse(&r, 0x1F, Query::Charging), Answer::Nothing, "answer to another question");
        assert_eq!(parse(&r, 0x3F, Query::Battery), Answer::Nothing, "late answer to another id");
        for (status, answer) in [(0, Answer::Nothing), (1, Answer::Nothing), (3, Answer::Nothing), (4, Answer::Asleep), (5, Answer::Nothing)] {
            r[0] = status;
            assert_eq!(parse(&r, 0x1F, Query::Battery), answer);
        }
    }

    #[test]
    fn last_level_is_kept_for_half_an_hour() {
        let t0 = Instant::now();
        let reading = |transaction| Reading { transaction, at: t0, battery: PeripheralBattery::default() };
        let id = |r: Option<Reading>| r.map(|r| r.transaction);
        assert_eq!(id(latest(Some(reading(1)), Some(reading(2)), t0)), Some(1));
        assert_eq!(id(latest(None, Some(reading(2)), t0 + KEEP - INTERVAL)), Some(2));
        assert_eq!(id(latest(None, Some(reading(2)), t0 + KEEP)), None);
        assert_eq!(id(latest(None, None, t0)), None);
    }

    /// Once stopped, not even the first query goes out.
    #[test]
    fn stopped_poll_asks_nothing() {
        let started = Instant::now();
        assert!(Razer::default().poll(&AtomicBool::new(true)).is_empty());
        assert!(started.elapsed() < Duration::from_millis(20), "a query takes at least one 20 ms wait");
    }

    /// Diagnostic for real hardware: what every candidate returns.
    /// `cargo test -p isle-win razer_table -- --ignored --nocapture`
    #[test]
    #[ignore = "talks to the connected mouse"]
    fn razer_table() {
        for i in razer_interfaces() {
            println!("{} feature_len={} name={:?}", i.path, i.feature_len, product_name(*i.device));
            if i.feature_len as usize != FEATURE_LEN {
                continue;
            }
            for id in TRANSACTION_IDS {
                for query in [Query::Battery, Query::Charging] {
                    let started = Instant::now();
                    match ask(*i.device, id, query) {
                        Ok(r) => println!(
                            "  {id:#04x} {query:?}: status {} {:02x?} .. crc {:02x} {:02x}, {:?}, {} ms",
                            r[0], &r[..16], r[88], r[89], parse(&r, id, query), started.elapsed().as_millis()
                        ),
                        Err(e) => println!("  {id:#04x} {query:?}: {e}"),
                    }
                }
            }
        }
    }
}

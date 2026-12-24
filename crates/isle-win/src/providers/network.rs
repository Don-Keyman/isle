//! Connectivity: kind, network name, internet reachability, VPN. Emits SysEvent::Network.

use crate::provider::{Provider, Sink};
use crate::util::trouble::Trouble;
use crate::util::worker::{Worker, WorkerSink};
use isle_core::sys::{NetKind, NetState, SysEvent};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Networking::Connectivity::{
    ConnectionProfile, NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler,
};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IF_TYPE_PPP, IF_TYPE_PROP_VIRTUAL,
    IF_TYPE_TUNNEL, IF_TYPE_WWANPP, IF_TYPE_WWANPP2, MIB_IF_ROW2,
};
use windows::Win32::NetworkManagement::Ndis::{
    IfOperStatusUp, TUNNEL_TYPE, TUNNEL_TYPE_6TO4, TUNNEL_TYPE_IPHTTPS, TUNNEL_TYPE_ISATAP, TUNNEL_TYPE_TEREDO,
};

/// One reconnect fires a burst of notifications; read the state once, this long after the first.
const DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(PartialEq)]
enum Msg {
    Changed,
    Stop,
}

struct Network {
    tx: mpsc::Sender<Msg>,
    worker: Worker,
}

impl Provider for Network {
    fn alive(&self) -> bool {
        self.worker.alive()
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.worker.signal();
        let _ = self.tx.send(Msg::Stop);
    }
}

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    let (tx, rx) = mpsc::channel();
    let changed = tx.clone();
    let worker = Worker::spawn("isle-network", sink, move |sink| run(&sink, changed, &rx))?;
    Ok(Box::new(Network { tx, worker }))
}

fn run(sink: &WorkerSink, changed: mpsc::Sender<Msg>, rx: &mpsc::Receiver<Msg>) {
    let handler = NetworkStatusChangedEventHandler::new(move |_| {
        let _ = changed.send(Msg::Changed);
        Ok(())
    });
    let cookie = NetworkInformation::NetworkStatusChanged(&handler)
        .inspect_err(|e| log::warn!("network: no change notifications: {e}"));

    let mut last = read_state();
    sink.send(SysEvent::Network(last.clone()));
    while let Ok(Msg::Changed) = rx.recv() {
        if !settle(rx) {
            break;
        }
        let state = read_state();
        if state != last {
            sink.send(SysEvent::Network(state.clone()));
            last = state;
        }
    }

    if let Ok(cookie) = cookie {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(cookie);
    }
}

/// Swallows notifications for `DEBOUNCE`. False when asked to stop meanwhile.
fn settle(rx: &mpsc::Receiver<Msg>) -> bool {
    let until = Instant::now() + DEBOUNCE;
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Msg::Changed) => {}
            Ok(Msg::Stop) => return false,
            Err(_) => return true,
        }
    }
}

fn read_state() -> NetState {
    let vpn = interfaces(|rows| {
        rows.iter().any(|r| r.OperStatus == IfOperStatusUp && is_vpn(r.Type, r.TunnelType))
    });
    // Fails when there is no connection at all.
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else {
        return NetState { vpn, ..Default::default() };
    };
    NetState {
        kind: if_type(&profile).map_or(NetKind::Other, kind),
        name: profile.ProfileName().map(|n| n.to_string_lossy()).unwrap_or_default(),
        internet: profile.GetNetworkConnectivityLevel() == Ok(NetworkConnectivityLevel::InternetAccess),
        vpn,
    }
}

fn if_type(profile: &ConnectionProfile) -> Result<u32> {
    profile.NetworkAdapter()?.IanaInterfaceType()
}

fn kind(if_type: u32) -> NetKind {
    match if_type {
        IF_TYPE_ETHERNET_CSMACD => NetKind::Ethernet,
        IF_TYPE_IEEE80211 => NetKind::Wifi,
        IF_TYPE_WWANPP | IF_TYPE_WWANPP2 => NetKind::Cellular,
        _ => NetKind::Other,
    }
}

/// Windows' own VPNs are PPP, WireGuard-style ones (Tailscale) are "proprietary virtual".
/// Windows' IPv6 transition tunnels are always around and are not VPNs.
fn is_vpn(if_type: u32, tunnel: TUNNEL_TYPE) -> bool {
    let transition =
        [TUNNEL_TYPE_6TO4, TUNNEL_TYPE_ISATAP, TUNNEL_TYPE_TEREDO, TUNNEL_TYPE_IPHTTPS].contains(&tunnel);
    matches!(if_type, IF_TYPE_PPP | IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL) && !transition
}

/// Calls `f` with every network interface Windows knows (none if the query fails).
pub(super) fn interfaces<T>(f: impl FnOnce(&[MIB_IF_ROW2]) -> T) -> T {
    static TROUBLE: Trouble = Trouble::new("network: GetIfTable2");
    let mut table = std::ptr::null_mut();
    if TROUBLE.check(unsafe { GetIfTable2(&mut table) }.ok()).is_none() || table.is_null() {
        return f(&[]);
    }
    unsafe {
        let first = (&raw const (*table).Table).cast::<MIB_IF_ROW2>();
        let result = f(std::slice::from_raw_parts(first, (*table).NumEntries as usize));
        FreeMibTable(table.cast());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::NetworkManagement::Ndis::TUNNEL_TYPE_NONE;

    #[test]
    fn adapter_types_map_to_kinds() {
        assert_eq!(kind(6), NetKind::Ethernet);
        assert_eq!(kind(71), NetKind::Wifi);
        assert_eq!(kind(243), NetKind::Cellular);
        assert_eq!(kind(53), NetKind::Other);
    }

    #[test]
    fn vpn_adapters() {
        assert!(is_vpn(23, TUNNEL_TYPE_NONE)); // built-in VPN
        assert!(is_vpn(53, TUNNEL_TYPE_NONE)); // Tailscale, WireGuard
        assert!(!is_vpn(131, TUNNEL_TYPE_TEREDO));
        assert!(!is_vpn(6, TUNNEL_TYPE_NONE));
    }

    #[test]
    fn a_burst_settles_into_one_read_and_stop_wins() {
        let (tx, rx) = mpsc::channel();
        for _ in 0..5 {
            tx.send(Msg::Changed).unwrap();
        }
        assert!(settle(&rx));
        assert!(rx.try_recv().is_err());
        tx.send(Msg::Stop).unwrap();
        assert!(!settle(&rx));
    }
}

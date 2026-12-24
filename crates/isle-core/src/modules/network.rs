//! Network: connectivity changes.

use super::devices::Notice;
use super::{Activity, Cx, Module, ModuleMeta, Presentation};
use crate::geom::Size;
use crate::gfx::{Gfx, Icon};
use crate::sim::Sim;
use crate::sys::*;
use crate::ui::{Ui, THEME};

static META: ModuleMeta = ModuleMeta {
    id: "network",
    name: "Network",
    about: "Joining a network, losing the internet and getting it back.",
    icon: Icon::Wifi,
    default_enabled: true,
    hidden: false,
    options: &[],
};

pub fn new() -> Box<dyn Module> {
    Box::new(Network::default())
}

#[derive(Clone, Debug, PartialEq)]
enum News {
    Connected(String),
    Offline,
    Online,
}

impl News {
    fn text(&self) -> String {
        match self {
            News::Connected(name) if name.trim().is_empty() => "Connected".into(),
            News::Connected(name) => format!("Connected to {name}"),
            News::Offline => "No internet".into(),
            News::Online => "Back online".into(),
        }
    }
}

/// Isle starts with Windows, often before the network is ready. What happens this soon after
/// the start is not news.
const QUIET: f64 = 20.0;

#[derive(Default)]
struct Network {
    /// The network the user last heard of, or that was there at the start. None while only a
    /// VPN has been reported.
    network: Option<(NetKind, String)>,
    /// None until the first report.
    internet: Option<bool>,
    /// There was no internet at the start, or it was announced as lost: getting it back is news.
    out: bool,
    quiet_until: f64,
    news: Option<(News, f64)>,
}

impl Network {
    /// Takes a report in; what of it is worth telling, if anything. The first never is.
    fn change(&mut self, new: &NetState) -> Option<News> {
        let had_internet = self.internet.replace(new.internet);
        if had_internet.is_none() {
            self.out = !new.internet;
        }
        if had_internet == Some(true) && !new.internet {
            self.out = true;
            return Some(News::Offline);
        }
        // A VPN that takes all traffic reports itself as the connection. It is not a network
        // the user joined; only whether there is internet counts then.
        let tunnel = new.vpn && new.kind == NetKind::Other;
        // (no network at all is something to remember only at the start)
        let real = !tunnel && (new.kind != NetKind::None || had_internet.is_none());
        let network = Some((new.kind, new.name.clone()));
        if real && self.network != network {
            let known = std::mem::replace(&mut self.network, network);
            if known.is_some() {
                self.out = false;
                return Some(News::Connected(new.name.clone()));
            }
        }
        (new.internet && std::mem::take(&mut self.out)).then_some(News::Online)
    }

    /// Waves only where the connection is known to be one without a wire. (While only a VPN
    /// has been reported there is no telling, and a PC with a cable has no Wi-Fi to lose.)
    fn icon(&self, news: &News) -> Icon {
        let wireless = matches!(self.network, Some((NetKind::Wifi | NetKind::Cellular, _)));
        match (wireless, news) {
            (false, _) => Icon::EthernetPort,
            (true, News::Offline) => Icon::WifiOff,
            (true, _) => Icon::Wifi,
        }
    }

    /// Calls `f` with what the pill says.
    fn with_notice<R>(&self, f: impl FnOnce(Notice) -> R) -> Option<R> {
        let (news, _) = self.news.as_ref()?;
        let icon = self.icon(news);
        let color = match news {
            News::Connected(_) => THEME.ink,
            News::Offline => THEME.coral,
            News::Online => THEME.mint,
        };
        Some(f(Notice { icon, color, text: &news.text(), detail: String::new() }))
    }
}

impl Module for Network {
    fn meta(&self) -> &'static ModuleMeta {
        &META
    }

    fn start(&mut self, cx: &mut Cx) {
        self.quiet_until = cx.now + QUIET;
    }

    fn needs(&self, _cx: &Cx) -> Vec<Capability> {
        vec![Capability::Network]
    }

    fn event(&mut self, event: &SysEvent, cx: &mut Cx) {
        if let SysEvent::Network(state) = event {
            if cx.now < self.quiet_until {
                (self.network, self.internet) = (None, None); // each report is a first one
            }
            if let Some(news) = self.change(state) {
                self.news = Some((news, cx.now));
            }
        }
    }

    fn activities(&self, _cx: &Cx, out: &mut Vec<Activity>) {
        if let Some((_, at)) = self.news {
            out.push(Activity::transient("change", 100, at, at + 3.0));
        }
    }

    fn measure(&self, _key: &str, presentation: Presentation, _cx: &Cx, gfx: &mut Gfx) -> Size {
        self.with_notice(|notice| notice.measure(gfx)).unwrap_or(presentation.default_size())
    }

    fn draw(&mut self, _key: &str, _presentation: Presentation, ui: &mut Ui) {
        self.with_notice(|notice| notice.draw(ui));
    }

    fn scenarios(&self) -> Vec<(&'static str, fn(&mut Sim))> {
        vec![("changes", |sim| {
            sim.send(SysEvent::Network(NetState::default()));
            sim.run(5.0);
            sim.send(SysEvent::Network(NetState { kind: NetKind::Ethernet, name: "Network".into(), internet: true, vpn: true }));
            sim.run(0.8);
            sim.snap("online 5 s after the start: nothing");
            sim.run(QUIET);
            let mut show = |kind, name: &str, internet, label: &str| {
                sim.send(SysEvent::Network(NetState { kind, name: name.into(), internet, vpn: true }));
                sim.run(0.8);
                sim.snap(label);
                sim.run(3.0);
            };
            show(NetKind::Ethernet, "Network", false, "internet lost");
            show(NetKind::Ethernet, "Network", true, "and back");
            show(NetKind::Wifi, "Home 5 GHz", true, "another network");
            show(NetKind::None, "", false, "Wi-Fi lost");
            show(NetKind::Wifi, "Home 5 GHz", true, "Wi-Fi back");
            show(NetKind::Wifi, "", true, "a network without a name");
            for (label, title) in crate::sim::scenarios::HOSTILE.iter().skip(1) {
                show(NetKind::Wifi, title, true, label);
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn state(kind: NetKind, name: &str, internet: bool) -> NetState {
        NetState { kind, name: name.into(), internet, vpn: true }
    }

    /// Sends the first state, then each of the others; what each of those announced.
    fn told(states: &[NetState]) -> Vec<Option<String>> {
        let mut network = Network::default();
        states.iter().map(|state| network.change(state).map(|news| news.text())).collect()
    }

    const HOME: (NetKind, &str) = (NetKind::Ethernet, "Home");
    fn home(internet: bool) -> NetState {
        state(HOME.0, HOME.1, internet)
    }
    fn say(text: &str) -> Option<String> {
        Some(text.into())
    }

    /// The island with this module alone, past the quiet time after the start.
    fn island(first: NetState) -> Sim {
        let mut sim = Sim::new().with_modules(&[new]);
        sim.send(SysEvent::Network(first));
        sim.run(20.1);
        sim
    }

    #[test]
    fn the_first_seconds_after_the_start_are_silent() {
        let nothing = serde_json::json!([]);
        let mut at_5 = Sim::new().with_modules(&[new]);
        at_5.send(SysEvent::Network(NetState::default()));
        at_5.run(5.0);
        at_5.send(SysEvent::Network(home(true)));
        assert_eq!(at_5.state()["activities"], nothing, "Windows had only just started");
        at_5.run(20.0);
        assert_eq!(at_5.state()["activities"], nothing, "and it is not told later either");
        // what it knew at the end is what later changes are measured against
        at_5.send(SysEvent::Network(home(false)));
        assert_eq!(at_5.state()["owner"]["module"], "network");

        let mut at_25 = Sim::new().with_modules(&[new]);
        at_25.send(SysEvent::Network(NetState::default()));
        at_25.run(25.0);
        at_25.send(SysEvent::Network(home(true)));
        assert_eq!(at_25.state()["owner"]["module"], "network", "the same change, later");

        // moved to a network without internet while silent: that network is the baseline
        let mut moved = Sim::new().with_modules(&[new]);
        moved.send(SysEvent::Network(home(true)));
        moved.run(5.0);
        let cafe = state(NetKind::Wifi, "Cafe", false);
        moved.send(SysEvent::Network(cafe.clone()));
        moved.run(20.0);
        moved.send(SysEvent::Network(NetState { vpn: false, ..cafe }));
        assert_eq!(moved.state()["activities"], nothing);
    }

    #[test]
    fn an_outage_is_told_when_a_vpn_was_reported_first() {
        let tunnel = |internet| state(NetKind::Other, "Tailscale", internet);
        let outage = [None, say("No internet"), say("Back online")];
        assert_eq!(told(&[tunnel(true), tunnel(false), tunnel(true)]), outage);
        assert_eq!(told(&[tunnel(true), NetState::default(), home(true)]), outage);
        assert_eq!(told(&[tunnel(true), home(false), home(true)]), outage);
    }

    #[test]
    fn only_a_lost_wifi_is_shown_as_one() {
        let icon = |first: NetState| {
            let mut network = Network::default();
            network.change(&first);
            let news = network.change(&NetState { internet: false, ..first }).expect("an outage");
            network.icon(&news)
        };
        assert_eq!(icon(state(NetKind::Other, "Tailscale", true)), Icon::EthernetPort, "only a tunnel was reported");
        assert_eq!(icon(home(true)), Icon::EthernetPort);
        assert_eq!(icon(state(NetKind::Wifi, "Cafe", true)), Icon::WifiOff);
    }

    #[test]
    fn the_first_state_shows_nothing_and_a_change_does() {
        for first in [home(true), home(false), NetState::default()] {
            let mut sim = island(first.clone());
            sim.send(SysEvent::Network(first)); // a provider that was restarted repeats itself
            assert_eq!(sim.state()["activities"], serde_json::json!([]));
        }
        let mut sim = island(home(true));
        sim.send(SysEvent::Network(home(false)));
        assert_eq!(sim.state()["owner"]["module"], "network");
        sim.run(5.0);
        assert_eq!(sim.state()["owner"], Value::Null, "and it hands the pill back");
        assert!(!sim.update().animating);
    }

    #[test]
    fn an_outage_is_told_once_each_way() {
        assert_eq!(told(&[home(true), home(false), home(true)]), [None, say("No internet"), say("Back online")]);
        // the cable pulled and put back: the state in between has no network at all
        assert_eq!(
            told(&[home(true), NetState::default(), home(false), home(true)]),
            [None, say("No internet"), None, say("Back online")]
        );
    }

    #[test]
    fn a_new_network_is_named_once() {
        let cafe = |internet| state(NetKind::Wifi, "Cafe", internet);
        assert_eq!(told(&[home(true), cafe(true)]), [None, say("Connected to Cafe")]);
        // it often has no internet for its first second; getting it is not news of its own
        assert_eq!(
            told(&[home(true), NetState::default(), cafe(false), cafe(true)]),
            [None, say("No internet"), say("Connected to Cafe"), None]
        );
        assert_eq!(told(&[NetState::default(), state(NetKind::Wifi, "", true)]), [None, say("Connected")]);
    }

    #[test]
    fn a_vpn_is_not_news() {
        let with = |vpn| NetState { vpn, ..home(true) };
        assert_eq!(told(&[with(true), with(false), with(true)]), [None, None, None]);
        // one that takes all traffic shows up as the connection itself
        let tunnel = state(NetKind::Other, "Tailscale", true);
        assert_eq!(told(&[home(true), tunnel.clone(), home(true)]), [None, None, None]);
        assert_eq!(told(&[tunnel, home(true)]), [None, None], "nor is the network behind it");
    }
}

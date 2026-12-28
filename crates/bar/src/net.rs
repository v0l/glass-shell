use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use netdev::interface::types::InterfaceType;
use serde::Serialize;

use crate::state::{Hub, Reading};
use crate::system::push;

const EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Wired,
    Wifi,
    Vpn,
    Virtual,
    Loopback,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Interface {
    pub name: String,
    pub kind: Kind,
    pub up: bool,
    pub addresses: Vec<String>,
    pub down_per_s: u64,
    pub up_per_s: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Network {
    pub default: Option<String>,
    pub interfaces: Vec<Interface>,
    pub down_history: Vec<u32>,
    pub up_history: Vec<u32>,
}

impl Network {
    pub fn route(&self) -> Option<&Interface> {
        self.default
            .as_ref()
            .and_then(|name| self.interfaces.iter().find(|i| &i.name == name))
    }
}

#[derive(Default)]
pub struct Counters {
    seen: HashMap<String, (u64, u64)>,
    at: Option<Instant>,
}

impl Counters {
    pub fn rates(&mut self, name: &str, now: (u64, u64), seconds: f64) -> (u64, u64) {
        let before = self.seen.insert(name.into(), now);
        match before {
            Some((rx, tx)) if seconds > 0.0 => {
                let rate = |a: u64, b: u64| (a.saturating_sub(b) as f64 / seconds) as u64;
                (rate(now.0, rx), rate(now.1, tx))
            }
            _ => (0, 0),
        }
    }
}

pub fn kind_of(if_type: InterfaceType, loopback: bool, tunnel: bool, physical: bool) -> Kind {
    if loopback {
        Kind::Loopback
    } else if tunnel {
        Kind::Vpn
    } else if !physical {
        Kind::Virtual
    } else if if_type == InterfaceType::Wireless80211 {
        Kind::Wifi
    } else {
        Kind::Wired
    }
}

pub fn read(counters: &mut Counters) -> Result<Network> {
    let found = netdev::get_interfaces();
    if found.is_empty() {
        bail!("the kernel listed no network interfaces");
    }
    let now = Instant::now();
    let seconds = counters
        .at
        .replace(now)
        .map_or(0.0, |at| now.duration_since(at).as_secs_f64());
    let default = found.iter().find(|i| i.default).map(|i| i.name.clone());
    let mut interfaces: Vec<Interface> = found
        .iter()
        .map(|i| {
            let totals = i
                .stats
                .as_ref()
                .map_or((0, 0), |s| (s.rx_bytes, s.tx_bytes));
            let (down_per_s, up_per_s) = counters.rates(&i.name, totals, seconds);
            Interface {
                name: i.name.clone(),
                kind: kind_of(i.if_type, i.is_loopback(), i.is_tun(), i.is_physical()),
                up: i.is_oper_up(),
                addresses: i.ipv4.iter().map(|a| a.addr().to_string()).collect(),
                down_per_s,
                up_per_s,
            }
        })
        .collect();
    interfaces.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Network {
        default,
        interfaces,
        down_history: Vec::new(),
        up_history: Vec::new(),
    })
}

pub fn watch(hub: Arc<Hub>) {
    let mut counters = Counters::default();
    let mut route = None;
    let (mut down, mut up) = (Vec::new(), Vec::new());
    loop {
        let mut next = Reading::of(read(&mut counters));
        if let Reading::Ready(net) = &mut next {
            let (now_down, now_up) = net.route().map_or((0, 0), |r| (r.down_per_s, r.up_per_s));
            push(&mut down, u32::try_from(now_down).unwrap_or(u32::MAX));
            push(&mut up, u32::try_from(now_up).unwrap_or(u32::MAX));
            net.down_history.clone_from(&down);
            net.up_history.clone_from(&up);
        }
        let now = next.ready().and_then(|n| n.default.clone());
        if now != route {
            log::info!("default route on {now:?}");
            route = now;
        }
        hub.update(|s| s.network = next);
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_come_from_the_difference_between_two_reads() {
        let mut counters = Counters::default();
        assert_eq!(counters.rates("eth0", (1000, 500), 0.0), (0, 0));
        assert_eq!(counters.rates("eth0", (5000, 900), 2.0), (2000, 200));
        assert_eq!(counters.rates("eth0", (10, 10), 2.0), (0, 0));
    }

    #[test]
    fn every_interface_gets_a_kind() {
        use InterfaceType as T;
        let cases = [
            (T::Ethernet, true, false, false, Kind::Loopback),
            (T::Ethernet, false, true, false, Kind::Vpn),
            (T::Ethernet, false, false, false, Kind::Virtual),
            (T::Wireless80211, false, false, true, Kind::Wifi),
            (T::Ethernet, false, false, true, Kind::Wired),
            (T::Unknown, false, false, true, Kind::Wired),
        ];
        for (t, l, tun, phys, want) in cases {
            assert_eq!(kind_of(t, l, tun, phys), want, "{t:?} {l} {tun} {phys}");
        }
    }
}

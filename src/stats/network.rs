use std::collections::HashMap;
use std::time::Duration;

use super::Network;

pub(crate) const DEFAULT_MAX_NETWORK_GAP: Duration = Duration::from_secs(5);

// Flag and interface type constants matching Darwin <net/if.h> and <net/if_types.h>.
pub(crate) const IFF_UP: u32 = 0x1;
pub(crate) const IFF_LOOPBACK: u32 = 0x8;
pub(crate) const IFF_POINTOPOINT: u32 = 0x10;
pub(crate) const IFT_ETHER: u8 = 0x6;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NetworkInterface {
    pub name: String,
    pub if_type: u8,
    pub flags: u32,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Copy, Default)]
struct NetCounters {
    rx: u64,
    tx: u64,
}

pub(crate) fn is_physical_interface(iface: &NetworkInterface) -> bool {
    if iface.flags & IFF_UP == 0 || iface.flags & (IFF_LOOPBACK | IFF_POINTOPOINT) != 0 {
        return false;
    }
    iface.if_type == IFT_ETHER && has_digit_suffix(&iface.name, "en")
}

fn has_digit_suffix(name: &str, prefix: &str) -> bool {
    match name.strip_prefix(prefix) {
        Some(rest) if !rest.is_empty() => rest.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

pub(crate) struct NetworkTracker {
    max_gap: Duration,
    prev_at: u64,
    prev: Option<HashMap<String, NetCounters>>,
    spare: Option<HashMap<String, NetCounters>>,
}

impl NetworkTracker {
    pub fn new(max_gap: Duration) -> Self {
        NetworkTracker { max_gap, prev_at: 0, prev: None, spare: None }
    }

    pub fn sample(&mut self, ifaces: &[NetworkInterface], at_ns: u64) -> Network {
        let mut current = self.spare.take().unwrap_or_default();
        current.clear();
        for iface in ifaces.iter().filter(|i| is_physical_interface(i)) {
            let prev = current.get(&iface.name).copied().unwrap_or_default();
            current.insert(
                iface.name.clone(),
                NetCounters { rx: prev.rx.wrapping_add(iface.rx), tx: prev.tx.wrapping_add(iface.tx) },
            );
        }

        let last = self.prev_at;
        let previous = self.prev.replace(current);
        self.prev_at = at_ns;
        let dt = Duration::from_nanos(at_ns.wrapping_sub(last));
        let Some(previous) = previous else { return Network::default() };
        let gap_exceeded = !self.max_gap.is_zero() && dt > self.max_gap;
        if at_ns <= last || gap_exceeded {
            self.spare = Some(previous);
            return Network::default();
        }

        let (mut d_rx, mut d_tx) = (0u64, 0u64);
        for (name, cur) in self.prev.as_ref().unwrap() {
            let Some(prev) = previous.get(name) else { continue };
            if cur.rx >= prev.rx {
                d_rx += cur.rx - prev.rx;
            }
            if cur.tx >= prev.tx {
                d_tx += cur.tx - prev.tx;
            }
        }
        self.spare = Some(previous);
        let secs = dt.as_secs_f64();
        Network { down: d_rx as f64 / secs, up: d_tx as f64 / secs, history: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en(name: &str, rx: u64, tx: u64) -> NetworkInterface {
        NetworkInterface { name: name.into(), if_type: IFT_ETHER, flags: IFF_UP, rx, tx }
    }

    const S: u64 = 1_000_000_000;

    #[test]
    fn physical_interface_filter() {
        assert!(is_physical_interface(&en("en0", 0, 0)));
        assert!(is_physical_interface(&en("en12", 0, 0)));
        for name in ["en", "eno", "en0x", "bridge0", "utun0", "awdl0", "lo0"] {
            assert!(!is_physical_interface(&en(name, 0, 0)), "{name}");
        }
        let mut down = en("en0", 0, 0);
        down.flags = 0;
        assert!(!is_physical_interface(&down));
        let mut lo = en("en0", 0, 0);
        lo.flags |= IFF_LOOPBACK;
        assert!(!is_physical_interface(&lo));
        let mut p2p = en("en0", 0, 0);
        p2p.flags |= IFF_POINTOPOINT;
        assert!(!is_physical_interface(&p2p));
        let mut other = en("en0", 0, 0);
        other.if_type = 0x18;
        assert!(!is_physical_interface(&other));
    }

    #[test]
    fn rate_math_and_aggregation() {
        let mut t = NetworkTracker::new(DEFAULT_MAX_NETWORK_GAP);
        assert_eq!(t.sample(&[en("en0", 100, 50), en("en1", 10, 5)], S), Network::default());
        let n = t.sample(&[en("en0", 1100, 250), en("en1", 1010, 205), en("utun0", 1 << 40, 1 << 40)], 3 * S);
        assert_eq!((n.down, n.up), (1000.0, 200.0));
    }

    #[test]
    fn counter_reset_clamps_affected_direction() {
        let mut t = NetworkTracker::new(DEFAULT_MAX_NETWORK_GAP);
        t.sample(&[en("en0", 1000, 1000)], S);
        let n = t.sample(&[en("en0", 10, 1500)], 2 * S);
        assert_eq!((n.down, n.up), (0.0, 500.0));
    }

    #[test]
    fn hot_plug_and_removal() {
        let mut t = NetworkTracker::new(DEFAULT_MAX_NETWORK_GAP);
        t.sample(&[en("en0", 100, 100)], S);
        let n = t.sample(&[en("en0", 200, 200), en("en5", 1 << 30, 1 << 30)], 2 * S);
        assert_eq!((n.down, n.up), (100.0, 100.0));
        let n = t.sample(&[en("en5", (1 << 30) + 50, (1 << 30) + 10)], 3 * S);
        assert_eq!((n.down, n.up), (50.0, 10.0));
    }

    #[test]
    fn sleep_wake_and_clock_edge_cases() {
        let mut t = NetworkTracker::new(DEFAULT_MAX_NETWORK_GAP);
        t.sample(&[en("en0", 0, 0)], S);
        assert_eq!(t.sample(&[en("en0", 1000, 1000)], 10 * S), Network::default());
        let n = t.sample(&[en("en0", 2000, 1500)], 11 * S);
        assert_eq!((n.down, n.up), (1000.0, 500.0));
        assert_eq!(t.sample(&[en("en0", 3000, 3000)], 11 * S), Network::default());
        assert_eq!(t.sample(&[en("en0", 4000, 4000)], 10 * S), Network::default());
        let mut unlimited = NetworkTracker::new(Duration::ZERO);
        unlimited.sample(&[en("en0", 0, 0)], S);
        assert_eq!(unlimited.sample(&[en("en0", 100, 0)], 101 * S).down, 1.0);
    }
}

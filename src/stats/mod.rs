//! Samples system load and publishes snapshots with a short history.

mod diskio;
mod diskscan;
mod network;
mod processes;
mod sampler;
mod snapshot;

#[cfg(target_os = "macos")]
mod darwin;
#[cfg(target_os = "macos")]
use darwin as platform;
#[cfg(not(target_os = "macos"))]
mod other;
#[cfg(not(target_os = "macos"))]
use other as platform;

pub use diskio::{DiskActivity, IoRate};
#[allow(unused_imports)]
pub use diskscan::{
    DEFAULT_DISK_SCAN_LIMIT, DiskFile, DiskScanState, DiskScanStatus, DiskScanner, DiskScopePreset, ScanError,
    resolve_scan_root,
};
pub use processes::read_memory_detail;
pub use sampler::Sampler;
pub use snapshot::*;

pub(crate) use platform::continuous_now;
use platform::{new_gpu_reader, new_network_reader, read_disk, read_memory, read_ticks};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Ticks {
    pub user: u64,
    pub sys: u64,
    pub idle: u64,
}

/// The system reader owns the previous counters. The sampler only sees readings.
fn new_system_reader() -> impl FnMut() -> Snapshot + Send + 'static {
    let mut prev = read_ticks().unwrap_or_default();
    let mut read_network_interfaces = new_network_reader();
    let mut net_tracker = network::NetworkTracker::new(network::DEFAULT_MAX_NETWORK_GAP);
    let mut read_gpu = new_gpu_reader();
    move || {
        let mut cpu = Cpu { idle: 100.0, ..Default::default() };
        if let Some(now) = read_ticks() {
            cpu = cpu_between(prev, now);
            prev = now;
        }
        let mut net = Network::default();
        if let Some(ifaces) = read_network_interfaces() {
            net = net_tracker.sample(&ifaces, continuous_now());
        }
        Snapshot { cpu, gpu: read_gpu(), memory: read_memory(), disk: read_disk(), network: net, ..Default::default() }
    }
}

pub(crate) fn cpu_between(prev: Ticks, now: Ticks) -> Cpu {
    let mut cpu = Cpu { idle: 100.0, ..Default::default() };
    let du = now.user.wrapping_sub(prev.user);
    let ds = now.sys.wrapping_sub(prev.sys);
    let di = now.idle.wrapping_sub(prev.idle);
    let total = du.wrapping_add(ds).wrapping_add(di) as f64;
    if total > 0.0 {
        cpu.user = du as f64 / total * 100.0;
        cpu.system = ds as f64 / total * 100.0;
        cpu.idle = di as f64 / total * 100.0;
    }
    cpu.usage = cpu.user + cpu.system;
    cpu
}

pub(crate) fn unix_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_uses_counter_differences() {
        let cpu = cpu_between(Ticks { user: 100, sys: 200, idle: 300 }, Ticks { user: 120, sys: 210, idle: 370 });
        assert_eq!((cpu.user, cpu.system, cpu.idle, cpu.usage), (20.0, 10.0, 70.0, 30.0));
        let idle = cpu_between(Ticks::default(), Ticks::default());
        assert_eq!((idle.usage, idle.idle), (0.0, 100.0));
    }
}

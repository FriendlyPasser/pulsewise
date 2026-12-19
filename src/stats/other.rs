//! Stand-ins off macOS, so the core builds and its tests run anywhere. Every
//! reading reports "unavailable", as the panel already shows for a missing
//! value.

use super::diskio::IoCounter;
use super::diskscan::{DirReader, read_legacy_scan_directory};
use super::network::NetworkInterface;
use super::processes::RawProcess;
use super::{Disk, Gpu, Memory, Ticks};

pub(crate) fn continuous_now() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is a valid out-pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

pub(crate) fn read_ticks() -> Option<Ticks> {
    None
}

pub(crate) fn read_memory() -> Memory {
    Memory::default()
}

pub(crate) fn read_disk() -> Disk {
    Disk::default()
}

pub(crate) fn new_gpu_reader() -> impl FnMut() -> Gpu + Send + 'static {
    || Gpu { usage: -1.0, ..Default::default() }
}

pub(crate) fn new_network_reader() -> impl FnMut() -> Option<Vec<NetworkInterface>> + Send + 'static {
    || None
}

pub(crate) fn read_processes() -> Vec<RawProcess> {
    Vec::new()
}

pub(crate) fn new_identity_reader() -> impl FnMut(i32) -> RawProcess + Send + 'static {
    |pid| RawProcess { pid, ..Default::default() }
}

pub(crate) fn new_io_reader() -> impl FnMut() -> (Vec<IoCounter>, u64) + Send + 'static {
    || (Vec::new(), 0)
}

pub(crate) fn new_scan_dir_reader(_root: &str) -> DirReader {
    Box::new(read_legacy_scan_directory)
}

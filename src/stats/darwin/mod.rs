//! macOS readings: Mach host statistics, sysctl, statfs, IOKit and libproc.
#![allow(non_upper_case_globals, non_camel_case_types, deprecated)]

mod bulk;
mod procs;

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::{MaybeUninit, size_of};

use core_foundation_sys::base::{CFGetTypeID, CFRelease, CFTypeRef, kCFAllocatorDefault};
use core_foundation_sys::data::{CFDataGetBytePtr, CFDataGetLength, CFDataGetTypeID, CFDataRef};
use core_foundation_sys::dictionary::{CFDictionaryGetTypeID, CFDictionaryGetValue, CFDictionaryRef};
use core_foundation_sys::number::{CFNumberGetTypeID, CFNumberGetValue, CFNumberRef, kCFNumberLongLongType};
use core_foundation_sys::string::{
    CFStringCreateWithCString, CFStringGetCString, CFStringGetTypeID, CFStringRef, kCFStringEncodingUTF8,
};

pub(crate) use bulk::new_scan_dir_reader;
pub(crate) use procs::{new_identity_reader, new_io_reader, read_processes};

use super::network::NetworkInterface;
use super::{Disk, Gpu, Memory, Ticks};

/// Nanoseconds of CLOCK_MONOTONIC_RAW, which keeps counting through sleep.
pub(crate) fn continuous_now() -> u64 {
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
    }
    // SAFETY: a plain libSystem call.
    unsafe { clock_gettime_nsec_np(libc::CLOCK_MONOTONIC_RAW) }
}

const HOST_CPU_LOAD_INFO: c_int = 3;
const HOST_VM_INFO64: c_int = 4;
const CPU_STATE_USER: usize = 0;
const CPU_STATE_SYSTEM: usize = 1;
const CPU_STATE_IDLE: usize = 2;
const CPU_STATE_NICE: usize = 3;

unsafe extern "C" {
    fn host_page_size(host: libc::mach_port_t, size: *mut libc::vm_size_t) -> libc::kern_return_t;
}

/// The machine's CPU ticks since boot, summed over all cores.
pub(crate) fn read_ticks() -> Option<Ticks> {
    let mut info = [0u32; 4];
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: info holds HOST_CPU_LOAD_INFO_COUNT natural_t values.
    let kr = unsafe {
        libc::host_statistics(libc::mach_host_self(), HOST_CPU_LOAD_INFO, info.as_mut_ptr() as *mut _, &mut count)
    };
    if kr != libc::KERN_SUCCESS {
        return None;
    }
    Some(Ticks {
        user: info[CPU_STATE_USER] as u64 + info[CPU_STATE_NICE] as u64,
        sys: info[CPU_STATE_SYSTEM] as u64,
        idle: info[CPU_STATE_IDLE] as u64,
    })
}

fn sysctl_value<T: Copy>(name: &str) -> Option<T> {
    let name = CString::new(name).ok()?;
    let mut v = MaybeUninit::<T>::zeroed();
    let mut n = size_of::<T>();
    // SAFETY: v has room for n bytes.
    let rc =
        unsafe { libc::sysctlbyname(name.as_ptr(), v.as_mut_ptr() as *mut c_void, &mut n, std::ptr::null_mut(), 0) };
    // SAFETY: zeroed is a valid T for the plain-data types read here.
    (rc == 0).then(|| unsafe { v.assume_init() })
}

/// Memory split the way Activity Monitor's memory tab splits it.
pub(crate) fn read_memory() -> Memory {
    let mut m = Memory { total: sysctl_value::<u64>("hw.memsize").unwrap_or(0), ..Default::default() };
    let mut vm = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let mut ps: libc::vm_size_t = 0;
    // SAFETY: vm has room for HOST_VM_INFO64_COUNT integers.
    let ok = unsafe {
        let host = libc::mach_host_self();
        let kr = libc::host_statistics64(host, HOST_VM_INFO64, vm.as_mut_ptr() as *mut _, &mut count);
        host_page_size(host, &mut ps);
        kr == libc::KERN_SUCCESS
    };
    if ok {
        // SAFETY: filled by host_statistics64.
        let vm = unsafe { vm.assume_init() };
        let ps = ps as u64;
        let internal = vm.internal_page_count as u64;
        let app = internal - internal.min(vm.purgeable_count as u64);
        m.app = app * ps;
        m.wired = vm.wire_count as u64 * ps;
        m.compressed = vm.compressor_page_count as u64 * ps;
    }
    m.used = m.app + m.wired + m.compressed;
    m.swap = sysctl_value::<libc::xsw_usage>("vm.swapusage").map_or(0, |u| u.xsu_used);
    m
}

pub(crate) fn read_disk() -> Disk {
    // The sealed root volume only reports its own files as used on APFS.
    // Read the writable data volume and count all unavailable capacity instead.
    match statfs("/System/Volumes/Data") {
        Err(e) if e == libc::ENOENT => statfs("/"),
        r => r,
    }
    .map(|s| disk_from_statfs(s.f_bsize as u64, s.f_blocks, s.f_bavail))
    .unwrap_or_default()
}

pub(crate) fn statfs(path: &str) -> Result<libc::statfs, c_int> {
    let path = CString::new(path).map_err(|_| libc::EINVAL)?;
    let mut st = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: st has room for a statfs.
    if unsafe { libc::statfs(path.as_ptr(), st.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    // SAFETY: filled by statfs.
    Ok(unsafe { st.assume_init() })
}

pub(crate) fn disk_from_statfs(bsize: u64, blocks: u64, bavail: u64) -> Disk {
    if bsize == 0 || blocks == 0 {
        return Disk::default();
    }
    let total = blocks * bsize;
    let available = bavail.min(blocks) * bsize;
    Disk { total, used: total - available, available }
}

// --- GPU (IOKit) ---------------------------------------------------------

type io_object_t = libc::mach_port_t;
type io_iterator_t = io_object_t;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFDictionaryRef;
    fn IOServiceGetMatchingServices(
        port: libc::mach_port_t,
        matching: CFDictionaryRef,
        it: *mut io_iterator_t,
    ) -> libc::kern_return_t;
    fn IOIteratorNext(it: io_iterator_t) -> io_object_t;
    fn IOObjectRelease(obj: io_object_t) -> libc::kern_return_t;
    fn IORegistryEntryCreateCFProperty(
        entry: io_object_t,
        key: CFStringRef,
        alloc: *const c_void,
        options: u32,
    ) -> CFTypeRef;
}

/// A CFString that releases itself.
struct CfStr(CFStringRef);

impl CfStr {
    fn new(s: &CStr) -> CfStr {
        // SAFETY: s is NUL-terminated UTF-8.
        CfStr(unsafe { CFStringCreateWithCString(kCFAllocatorDefault, s.as_ptr(), kCFStringEncodingUTF8) })
    }
}

impl Drop for CfStr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: created by CFStringCreateWithCString.
            unsafe { CFRelease(self.0 as CFTypeRef) }
        }
    }
}

/// An owned CF object from a Create/Copy call.
struct Cf(CFTypeRef);

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe { CFRelease(self.0) }
        }
    }
}

fn cf_number(v: CFTypeRef) -> Option<i64> {
    // SAFETY: v is a live CF object; the type is checked before the cast.
    unsafe {
        if v.is_null() || CFGetTypeID(v) != CFNumberGetTypeID() {
            return None;
        }
        let mut out: i64 = -1;
        CFNumberGetValue(v as CFNumberRef, kCFNumberLongLongType, &mut out as *mut i64 as *mut c_void);
        Some(out)
    }
}

fn property(svc: io_object_t, key: &CStr) -> Cf {
    let k = CfStr::new(key);
    // SAFETY: svc is a live registry entry, k a live CFString.
    Cf(unsafe { IORegistryEntryCreateCFProperty(svc, k.0, kCFAllocatorDefault, 0) })
}

/// The first IOAccelerator whose driver publishes PerformanceStatistics (no
/// root needed), with that dictionary. It copies one property, not the whole
/// dictionary, as it runs every sample.
fn gpu_find() -> Option<(io_object_t, Cf)> {
    let mut it: io_iterator_t = 0;
    // SAFETY: IOServiceMatching's dictionary is consumed by the call.
    unsafe {
        if IOServiceGetMatchingServices(0, IOServiceMatching(c"IOAccelerator".as_ptr()), &mut it) != libc::KERN_SUCCESS
        {
            return None;
        }
        let mut found = None;
        loop {
            let svc = IOIteratorNext(it);
            if svc == 0 {
                break;
            }
            let p = property(svc, c"PerformanceStatistics");
            if !p.0.is_null() && CFGetTypeID(p.0) == CFDictionaryGetTypeID() {
                found = Some((svc, p));
                break;
            }
            drop(p);
            IOObjectRelease(svc);
        }
        IOObjectRelease(it);
        found
    }
}

fn gpu_util() -> Option<i64> {
    let (svc, perf) = gpu_find()?;
    let key = CfStr::new(c"Device Utilization %");
    // SAFETY: perf is a CFDictionary; the value is borrowed from it.
    let util = unsafe { cf_number(CFDictionaryGetValue(perf.0 as CFDictionaryRef, key.0 as *const c_void)) };
    drop(perf);
    // SAFETY: released once.
    unsafe { IOObjectRelease(svc) };
    Some(util.unwrap_or(-1))
}

/// The GPU's name and core count, which never change.
fn gpu_static() -> Option<(i64, String)> {
    let (svc, perf) = gpu_find()?;
    drop(perf);
    let cores = cf_number(property(svc, c"gpu-core-count").0).unwrap_or(-1);
    let m = property(svc, c"model");
    let mut model = String::new();
    // SAFETY: types are checked before each cast.
    unsafe {
        if !m.0.is_null() && CFGetTypeID(m.0) == CFStringGetTypeID() {
            let mut buf = [0 as c_char; 128];
            if CFStringGetCString(m.0 as CFStringRef, buf.as_mut_ptr(), buf.len() as _, kCFStringEncodingUTF8) != 0 {
                model = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            }
        } else if !m.0.is_null() && CFGetTypeID(m.0) == CFDataGetTypeID() {
            let len = (CFDataGetLength(m.0 as CFDataRef) as usize).min(127);
            let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(m.0 as CFDataRef), len);
            let end = bytes.iter().position(|b| *b == 0).unwrap_or(len);
            model = String::from_utf8_lossy(&bytes[..end]).into_owned();
        }
        IOObjectRelease(svc);
    }
    Some((cores, model))
}

/// Reads the GPU's name and core count once, then only its utilization.
pub(crate) fn new_gpu_reader() -> impl FnMut() -> Gpu + Send + 'static {
    let mut known: Option<(i64, String)> = None;
    move || {
        if known.is_none() {
            known = gpu_static();
        }
        let Some(util) = gpu_util() else {
            return Gpu { usage: -1.0, ..Default::default() };
        };
        let (cores, model) = known.clone().unwrap_or_default();
        Gpu { usage: util as f64, model, cores, history: Vec::new() }
    }
}

// --- Network (sysctl IFMIB_IFALLDATA) ------------------------------------

const CTL_NET: c_int = 4;
const PF_LINK: c_int = 18;
const NETLINK_GENERIC: c_int = 0;
const IFMIB_IFALLDATA: c_int = 3;
const IFDATA_GENERAL: c_int = 1;
const IFNAMSIZ: usize = 16;

/// struct ifmibdata: its if_data64 is packed to four bytes, so read fields
/// by offset rather than through a Rust struct.
pub(crate) const IFMIBDATA_SIZE: usize = 180;
const OFF_FLAGS: usize = 20;
const OFF_DATA: usize = 52;
const OFF_TYPE: usize = OFF_DATA;
const OFF_IBYTES: usize = OFF_DATA + 64;
const OFF_OBYTES: usize = OFF_DATA + 72;

pub(crate) fn decode_ifmibdata(row: &[u8]) -> NetworkInterface {
    let u32_at = |o: usize| u32::from_ne_bytes(row[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_ne_bytes(row[o..o + 8].try_into().unwrap());
    let name = &row[..IFNAMSIZ];
    let end = name.iter().position(|b| *b == 0).unwrap_or(IFNAMSIZ);
    NetworkInterface {
        name: String::from_utf8_lossy(&name[..end]).into_owned(),
        if_type: row[OFF_TYPE],
        flags: u32_at(OFF_FLAGS),
        rx: u64_at(OFF_IBYTES),
        tx: u64_at(OFF_OBYTES),
    }
}

/// Each sampler owns its scratch buffer. Grow on hot-plug and reuse every tick.
pub(crate) fn new_network_reader() -> impl FnMut() -> Option<Vec<NetworkInterface>> + Send + 'static {
    let mut raw = vec![0u8; 32 * IFMIBDATA_SIZE];
    move || {
        let mut mib = [CTL_NET, PF_LINK, NETLINK_GENERIC, IFMIB_IFALLDATA, 0, IFDATA_GENERAL];
        for _ in 0..3 {
            let mut bytes = raw.len();
            // SAFETY: raw has room for `bytes` bytes.
            let rc = unsafe {
                libc::sysctl(mib.as_mut_ptr(), 6, raw.as_mut_ptr() as *mut c_void, &mut bytes, std::ptr::null_mut(), 0)
            };
            if rc < 0 {
                let errno = std::io::Error::last_os_error().raw_os_error();
                let mut needed = 0usize;
                // SAFETY: a size query.
                let size_rc = unsafe {
                    libc::sysctl(mib.as_mut_ptr(), 6, std::ptr::null_mut(), &mut needed, std::ptr::null_mut(), 0)
                };
                if errno != Some(libc::ENOMEM) || size_rc < 0 {
                    return None;
                }
                let rows = needed / IFMIBDATA_SIZE + 4;
                if rows * IFMIBDATA_SIZE <= raw.len() {
                    return None;
                }
                raw = vec![0u8; rows * IFMIBDATA_SIZE];
                continue;
            }
            let n = bytes / IFMIBDATA_SIZE;
            return Some(raw.chunks_exact(IFMIBDATA_SIZE).take(n).map(decode_ifmibdata).collect());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_capacity_uses_available_blocks() {
        let d = disk_from_statfs(4096, 1000, 250);
        assert_eq!((d.total, d.available, d.used), (4096000, 1024000, 3072000));
        assert_eq!(disk_from_statfs(0, 1000, 10), Disk::default());
        assert_eq!(disk_from_statfs(4096, 0, 0), Disk::default());
        assert_eq!(disk_from_statfs(512, 10, 20).used, 0);
    }

    #[test]
    fn reads_live_system() {
        assert!(read_ticks().is_some());
        let m = read_memory();
        assert!(m.total > 0 && m.used > 0);
        assert!(read_disk().total > 0);
        let ifaces = new_network_reader()().expect("network interfaces");
        assert!(ifaces.iter().any(|i| i.name == "lo0"));
        let a = continuous_now();
        assert!(continuous_now() >= a && a > 0);
    }
}

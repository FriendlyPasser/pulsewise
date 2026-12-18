//! libproc readings for per-process memory and disk I/O.

use std::ffi::{c_int, c_void};
use std::mem::{MaybeUninit, size_of};
use std::sync::OnceLock;

use crate::stats::diskio::{IoBytes, IoCounter};
use crate::stats::processes::RawProcess;

const PROC_UID_ONLY: u32 = 4;

type ResponsibleFn = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

/// Apple's private responsibility API, looked up at run time like a weak
/// import, so XPC services launched by launchd resolve back to the app that
/// is responsible for them where the system provides it.
fn responsible_for() -> Option<ResponsibleFn> {
    static F: OnceLock<usize> = OnceLock::new();
    let addr = *F.get_or_init(|| {
        // SAFETY: dlsym with RTLD_DEFAULT and a NUL-terminated name.
        unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) as usize }
    });
    // SAFETY: the symbol has this C signature.
    (addr != 0).then(|| unsafe { std::mem::transmute::<usize, ResponsibleFn>(addr) })
}

fn c_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn rusage(pid: libc::pid_t) -> Option<libc::rusage_info_v4> {
    let mut ru = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: ru has room for a rusage_info_v4.
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, ru.as_mut_ptr() as *mut libc::rusage_info_t) };
    // SAFETY: filled by proc_pid_rusage.
    (rc == 0).then(|| unsafe { ru.assume_init() })
}

/// Reads pid's parent, responsible process, short name and executable path.
fn read_identity(pid: i32, path_buf: &mut [u8]) -> RawProcess {
    let mut p = RawProcess { pid, ..Default::default() };
    let mut sbsd = MaybeUninit::<libc::proc_bsdshortinfo>::zeroed();
    let size = size_of::<libc::proc_bsdshortinfo>() as c_int;
    // SAFETY: sbsd has room for `size` bytes.
    if unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, sbsd.as_mut_ptr() as *mut c_void, size) }
        == size
    {
        // SAFETY: filled by proc_pidinfo.
        let sbsd = unsafe { sbsd.assume_init() };
        p.ppid = sbsd.pbsi_ppid as i32;
        // SAFETY: pbsi_comm is a C char array; bound the read by its length.
        let comm = unsafe { std::slice::from_raw_parts(sbsd.pbsi_comm.as_ptr() as *const u8, sbsd.pbsi_comm.len()) };
        p.name = c_string(comm);
    }
    if let Some(f) = responsible_for() {
        // SAFETY: a plain call taking and returning a pid.
        let resp = unsafe { f(pid) };
        if resp > 0 {
            p.rpid = resp;
        }
    }
    path_buf[0] = 0;
    // SAFETY: path_buf has room for its length.
    if unsafe { libc::proc_pidpath(pid, path_buf.as_mut_ptr() as *mut c_void, path_buf.len() as u32) } > 0 {
        p.path = c_string(path_buf);
        if !p.path.is_empty() && !p.path.ends_with('/') {
            // The executable basename names the process instead.
            p.name.clear();
            return p;
        }
    } else {
        p.path.clear();
    }
    let mut procname = [0u8; 256];
    // SAFETY: procname has room for its length.
    if unsafe { libc::proc_name(pid, procname.as_mut_ptr() as *mut c_void, procname.len() as u32) } > 0
        && procname[0] != 0
    {
        p.name = c_string(&procname);
    }
    p
}

pub(crate) fn new_identity_reader() -> impl FnMut(i32) -> RawProcess + Send + 'static {
    let mut path_buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    move |pid| read_identity(pid, &mut path_buf)
}

/// Every process with a nonzero physical footprint and its identity.
pub(crate) fn read_processes() -> Vec<RawProcess> {
    // SAFETY: a size query.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return Vec::new();
    }
    let cap = (n as usize * 2).max(1024);
    let mut pids = vec![0 as libc::pid_t; cap];
    // proc_listallpids takes a buffer size in bytes and returns a PID count.
    // SAFETY: pids has room for cap pids.
    let count =
        unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, (cap * size_of::<libc::pid_t>()) as c_int) };
    if count <= 0 {
        return Vec::new();
    }
    let mut identity = new_identity_reader();
    pids.truncate((count as usize).min(cap));
    let mut out = Vec::with_capacity(pids.len());
    for pid in pids.into_iter().filter(|p| *p > 0) {
        let footprint = rusage(pid).map_or(0, |r| r.ri_phys_footprint);
        if footprint > 0 {
            let mut p = identity(pid);
            p.memory = footprint;
            out.push(p);
        }
    }
    out
}

/// Current-user process I/O counters, and mach_absolute_time, which shares
/// the time base of ri_proc_start_abstime. Reuses its buffer across polls.
pub(crate) fn new_io_reader() -> impl FnMut() -> (Vec<IoCounter>, u64) + Send + 'static {
    let mut pids = vec![0 as libc::pid_t; 512];
    move || loop {
        // SAFETY: pids has room for its length.
        let bytes = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                libc::geteuid(),
                pids.as_mut_ptr() as *mut c_void,
                (pids.len() * size_of::<libc::pid_t>()) as c_int,
            )
        };
        let mut rows = Vec::new();
        if bytes > 0 {
            let count = bytes as usize / size_of::<libc::pid_t>();
            if count >= pids.len() {
                pids = vec![0; pids.len() * 2];
                continue;
            }
            for &pid in &pids[..count] {
                if pid <= 0 {
                    continue;
                }
                if let Some(ru) = rusage(pid) {
                    rows.push(IoCounter {
                        pid,
                        start: ru.ri_proc_start_abstime,
                        bytes: IoBytes { read: ru.ri_diskio_bytesread, write: ru.ri_diskio_byteswritten },
                    });
                }
            }
        }
        // SAFETY: a plain libSystem call.
        return (rows, unsafe { libc::mach_absolute_time() });
    }
}

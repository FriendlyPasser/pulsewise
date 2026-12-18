//! getattrlistbulk directory reads: names, types and sizes in one call per
//! buffer, so most regular files need no lstat on APFS.

use std::ffi::{CString, c_void};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::statfs;
use crate::ctx::Context;
use crate::stats::diskscan::{DirReader, EntryKind, ScanEntry, read_legacy_scan_directory};

const ATTR_BIT_MAP_COUNT: u16 = 5;
const ATTR_CMN_NAME: u32 = 0x0000_0001;
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
const ATTR_CMN_FLAGS: u32 = 0x0004_0000;
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;
const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
const ATTR_FILE_DATAALLOCSIZE: u32 = 0x0000_0400;
const FSOPT_PACK_INVAL_ATTRS: u64 = 0x0000_0008;

const BULK_COMMON: u32 = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_ERROR | ATTR_CMN_NAME | ATTR_CMN_OBJTYPE | ATTR_CMN_FLAGS;
const BULK_FILE: u32 = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH | ATTR_FILE_DATAALLOCSIZE;

const VREG: u32 = 1;
const VDIR: u32 = 2;
const VBLK: u32 = 3;
const VCHR: u32 = 4;
const VLNK: u32 = 5;
const VSOCK: u32 = 6;
const VFIFO: u32 = 7;

const UF_COMPRESSED: u32 = 0x0000_0020;
const SF_FIRMLINK: u32 = 0x0080_0000;

const BULK_COMMON_SIZE: usize = 44;
const BULK_FILE_SIZE: usize = 72;

fn is_apfs(root: &str) -> bool {
    statfs(root).is_ok_and(|fs| {
        let name: Vec<u8> = fs.f_fstypename[..5].iter().map(|c| *c as u8).collect();
        name == b"apfs\0"
    })
}

pub(crate) fn new_scan_dir_reader(root: &str) -> DirReader {
    if !is_apfs(root) {
        return Box::new(read_legacy_scan_directory);
    }
    let mut buf: Vec<u8> = Vec::new();
    Box::new(move |ctx: &Context, dir: &Path| {
        if buf.is_empty() {
            buf = vec![0u8; 64 * 1024];
        }
        match read_bulk_scan_directory(ctx, dir, &mut buf) {
            Some(entries) => Ok(entries),
            None if ctx.is_cancelled() => Err(io::Error::other("context canceled")),
            None => read_legacy_scan_directory(ctx, dir),
        }
    })
}

fn read_bulk_scan_directory(ctx: &Context, dir: &Path, buf: &mut [u8]) -> Option<Vec<ScanEntry>> {
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain open of a NUL-terminated path.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    struct Fd(i32);
    impl Drop for Fd {
        fn drop(&mut self) {
            // SAFETY: closes the descriptor opened above once.
            unsafe { libc::close(self.0) };
        }
    }
    let _fd = Fd(fd);
    let mut attrs = libc::attrlist {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: BULK_COMMON,
        volattr: 0,
        dirattr: 0,
        fileattr: BULK_FILE,
        forkattr: 0,
    };
    let mut entries = Vec::new();
    while !ctx.is_cancelled() {
        // SAFETY: attrs and buf outlive the call; buf has room for its length.
        let n = unsafe {
            libc::getattrlistbulk(
                fd,
                &mut attrs as *mut _ as *mut c_void,
                buf.as_mut_ptr() as *mut c_void,
                buf.len(),
                FSOPT_PACK_INVAL_ATTRS,
            )
        };
        if n < 0 {
            return None;
        }
        if n == 0 {
            entries.sort_by(|a: &ScanEntry, b| a.name.cmp(&b.name));
            return Some(entries);
        }
        let mut records: &[u8] = buf;
        for _ in 0..n {
            if records.len() < 4 {
                return None;
            }
            let size = u32::from_ne_bytes(records[..4].try_into().unwrap()) as usize;
            if size < BULK_COMMON_SIZE || size > records.len() {
                return None;
            }
            entries.push(decode_bulk_scan_entry(&records[..size])?);
            records = &records[size..];
        }
    }
    None
}

pub(crate) fn decode_bulk_scan_entry(record: &[u8]) -> Option<ScanEntry> {
    // The packed ABI uses four-byte alignment even for its 64-bit fields.
    let u32_at = |o: usize| u32::from_ne_bytes(record[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_ne_bytes(record[o..o + 8].try_into().unwrap());
    let common = u32_at(4);
    let file = u32_at(16);
    if common & BULK_COMMON != BULK_COMMON || u32_at(24) != 0 {
        return None;
    }
    let name_at = 28 + u32_at(28) as i32 as isize;
    let name_len = u32_at(32) as usize;
    if name_at < BULK_COMMON_SIZE as isize
        || name_at > record.len() as isize
        || name_len < 2
        || name_len > record.len() - name_at as usize
    {
        return None;
    }
    let name_at = name_at as usize;
    let name = &record[name_at..name_at + name_len - 1];
    if record[name_at + name_len - 1] != 0 || name.contains(&0) || name.contains(&b'/') || name == b"." || name == b".."
    {
        return None;
    }
    let mut entry =
        ScanEntry { name: name.to_vec(), kind: EntryKind::Irregular, allocated: 0, logical: 0, single_link: false };
    match u32_at(36) {
        VDIR => entry.kind = EntryKind::Dir,
        VLNK => entry.kind = EntryKind::Symlink,
        VREG => {
            entry.kind = EntryKind::Regular;
            if name_at < BULK_FILE_SIZE || file & BULK_FILE != BULK_FILE {
                return Some(entry);
            }
            let allocated = u64_at(48);
            let logical = u64_at(56);
            let data_allocated = u64_at(64);
            // Keep lstat for hard links, special allocation semantics and files
            // whose filesystem didn't return every required attribute.
            if u32_at(44) == 1
                && u32_at(40) & (UF_COMPRESSED | SF_FIRMLINK) == 0
                && allocated == data_allocated
                && allocated % 512 == 0
                && (allocated as i64) >= 0
                && (logical as i64) >= 0
            {
                entry.single_link = true;
                entry.allocated = allocated;
                entry.logical = logical;
            }
        }
        VBLK | VCHR | VSOCK | VFIFO => entry.kind = EntryKind::Irregular,
        _ => return None,
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn bulk_matches_legacy() {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!("pulsewise-bulk-{}", std::process::id()));
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::write(base.join("a.bin"), vec![1u8; 40000]).unwrap();
        fs::write(base.join("empty"), b"").unwrap();
        fs::hard_link(base.join("a.bin"), base.join("link.bin")).unwrap();
        std::os::unix::fs::symlink("a.bin", base.join("sym")).unwrap();
        let root = base.to_str().unwrap();
        if is_apfs(root) {
            let ctx = Context::new();
            let mut buf = vec![0u8; 64 * 1024];
            let bulk = read_bulk_scan_directory(&ctx, &base, &mut buf).expect("bulk read");
            let legacy = read_legacy_scan_directory(&ctx, &base).unwrap();
            let names = |v: &[ScanEntry]| v.iter().map(|e| (e.name.clone(), e.kind)).collect::<Vec<_>>();
            assert_eq!(names(&bulk), names(&legacy));
            for e in &bulk {
                if e.single_link {
                    let m = fs::symlink_metadata(base.join(std::ffi::OsStr::from_bytes(&e.name))).unwrap();
                    use std::os::unix::fs::MetadataExt;
                    assert_eq!((e.allocated, e.logical), (m.blocks() * 512, m.size()));
                }
            }
            assert!(bulk.iter().any(|e| e.name == b"empty" && e.single_link));
            assert!(bulk.iter().all(|e| e.name != b"a.bin" || !e.single_link), "hard links need lstat");
        }
        fs::remove_dir_all(&base).unwrap();
    }
}

//! On-demand large-file scans of one directory tree.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{platform, unix_millis};
use crate::ctx::Context;
use crate::paths;

pub const DEFAULT_DISK_SCAN_LIMIT: usize = 100;
const MAX_SKIPPED_DIR_SAMPLES: usize = 5;
const PROGRESS_FLUSH_INTERVAL: Duration = Duration::from_millis(150);
const PROGRESS_FLUSH_BATCH_SIZE: usize = 512;

#[derive(Debug)]
pub enum ScanError {
    InvalidRoot,
    NotFound,
    NotDir,
    Io { message: String, permission: bool },
}

impl ScanError {
    fn io(op: &str, path: &str, err: &io::Error) -> ScanError {
        ScanError::Io {
            message: paths::os_error(op, path, err),
            permission: err.kind() == io::ErrorKind::PermissionDenied,
        }
    }

    /// The panel's error code for this failure.
    pub fn code(&self) -> &'static str {
        match self {
            ScanError::InvalidRoot => "invalid_root",
            ScanError::NotFound => "not_found",
            ScanError::NotDir => "not_dir",
            ScanError::Io { permission: true, .. } => "permission",
            ScanError::Io { .. } => "scan_failed",
        }
    }
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::InvalidRoot => f.write_str("invalid scan root"),
            ScanError::NotFound => f.write_str("scan root does not exist"),
            ScanError::NotDir => f.write_str("scan root is not a directory"),
            ScanError::Io { message, .. } => f.write_str(message),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskScanState {
    #[default]
    Idle,
    Scanning,
    Completed,
    Cancelled,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskFile {
    pub name: String,
    pub dir: String,
    pub path: String,
    /// Allocated on-disk bytes (st_blocks * 512).
    pub size: u64,
    /// Logical st_size bytes.
    pub logical_size: u64,
    /// See is_protected_path.
    pub protected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DiskScopePreset {
    /// "downloads", "desktop", "documents", "home"
    pub id: String,
    /// Cleaned absolute path.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskScanStatus {
    pub id: u64,
    pub state: DiskScanState,
    pub root: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub started_at: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub finished_at: i64,
    pub elapsed_ms: i64,
    pub scanned_files: i64,
    pub scanned_dirs: i64,
    pub scanned_bytes: u64,
    pub skipped_dirs: i64,
    pub skipped_samples: Vec<String>,
    pub incomplete: bool,
    pub truncated: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub files: Vec<DiskFile>,
    pub limit: usize,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

impl DiskScanStatus {
    pub fn idle(limit: usize) -> DiskScanStatus {
        DiskScanStatus { limit, ..Default::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    Dir,
    Regular,
    Symlink,
    Irregular,
}

/// One directory entry; `single_link` entries already carry their sizes.
#[derive(Clone, Debug)]
pub(crate) struct ScanEntry {
    pub name: Vec<u8>,
    pub kind: EntryKind,
    pub allocated: u64,
    pub logical: u64,
    pub single_link: bool,
}

pub(crate) type DirReader = Box<dyn FnMut(&Context, &Path) -> io::Result<Vec<ScanEntry>> + Send>;

pub(crate) fn read_legacy_scan_directory(_: &Context, dir: &Path) -> io::Result<Vec<ScanEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = match entry.file_type() {
            Ok(t) if t.is_dir() => EntryKind::Dir,
            Ok(t) if t.is_file() => EntryKind::Regular,
            Ok(t) if t.is_symlink() => EntryKind::Symlink,
            _ => EntryKind::Irregular,
        };
        entries.push(ScanEntry {
            name: entry.file_name().as_bytes().to_vec(),
            kind,
            allocated: 0,
            logical: 0,
            single_link: false,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn home_dir() -> Option<String> {
    std::env::var("HOME").ok().filter(|h| !h.is_empty())
}

/// The default starting folder (Downloads when available) and existing preset
/// scan directories under home.
pub fn default_disk_scopes(home: &str) -> (String, Vec<DiskScopePreset>) {
    let home = match home {
        "" => match home_dir() {
            Some(h) => h,
            None => return (String::new(), Vec::new()),
        },
        h => h.to_string(),
    };
    let home = paths::clean(&home);
    let candidates = [
        ("downloads", paths::join(&[&home, "Downloads"])),
        ("desktop", paths::join(&[&home, "Desktop"])),
        ("documents", paths::join(&[&home, "Documents"])),
        ("home", home.clone()),
    ];
    let presets: Vec<DiskScopePreset> = candidates
        .into_iter()
        .filter(|(_, p)| fs::metadata(p).is_ok_and(|m| m.is_dir()))
        .map(|(id, path)| DiskScopePreset { id: id.into(), path })
        .collect();
    match presets.first() {
        Some(p) => (p.path.clone(), presets),
        None => (home, presets),
    }
}

/// Normalizes and validates a user-chosen scan directory.
pub fn resolve_scan_root(raw: &str, default_root: &str, home: &str) -> Result<String, ScanError> {
    let mut p = raw.trim().to_string();
    if p.is_empty() {
        p = default_root.trim().to_string();
    }
    if p.is_empty() || p.contains('\0') {
        return Err(ScanError::InvalidRoot);
    }
    if p == "~" || p.starts_with("~/") {
        let home = match home {
            "" => home_dir().ok_or(ScanError::InvalidRoot)?,
            h => h.to_string(),
        };
        p = paths::join(&[&home, &p[1..]]);
    }
    if !paths::is_abs(&p) {
        return Err(ScanError::InvalidRoot);
    }
    let clean = paths::clean(&p);
    match fs::metadata(&clean) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(ScanError::NotFound),
        Err(e) => Err(ScanError::io("stat", &clean, &e)),
        Ok(m) if !m.is_dir() => Err(ScanError::NotDir),
        Ok(_) => Ok(clean),
    }
}

/// Whether path lies under the system-owned /System or /Library trees, or
/// inside an application bundle, where removing a single file can break macOS
/// or the app.
pub fn is_protected_path(path: &str) -> bool {
    // APFS volumes are case-insensitive by default, and a scan root typed as
    // "/library" yields child paths in that spelling.
    let clean = paths::clean(path).to_lowercase();
    for root in ["/system", "/library"] {
        if clean == root || clean.starts_with(&format!("{root}/")) {
            return true;
        }
    }
    clean.contains(".app/")
}

/// Runs one on-demand large-file directory scan at a time and keeps bounded
/// top-N results plus live progress snapshots.
pub struct DiskScanner {
    app_ctx: Context,
    limit: usize,
    home: String,
    inner: Mutex<ScannerState>,
}

struct ScannerState {
    cancel: Option<Context>,
    status: DiskScanStatus,
    started: Option<Instant>,
}

impl DiskScanner {
    pub fn new(ctx: &Context) -> Arc<DiskScanner> {
        DiskScanner::with_options(ctx, DEFAULT_DISK_SCAN_LIMIT, "")
    }

    pub(crate) fn with_options(ctx: &Context, limit: usize, home: &str) -> Arc<DiskScanner> {
        let limit = if limit == 0 { DEFAULT_DISK_SCAN_LIMIT } else { limit };
        Arc::new(DiskScanner {
            app_ctx: ctx.clone(),
            limit,
            home: home.to_string(),
            inner: Mutex::new(ScannerState { cancel: None, status: DiskScanStatus::idle(limit), started: None }),
        })
    }

    pub fn default_scopes(&self) -> (String, Vec<DiskScopePreset>) {
        default_disk_scopes(&self.home)
    }

    pub fn status(&self) -> DiskScanStatus {
        cloned_status(&self.inner.lock().unwrap())
    }

    /// Validates root, supersedes any active scan, and scans asynchronously.
    /// Validation failures preserve the previous scan status.
    pub fn start(self: &Arc<Self>, root: &str) -> Result<DiskScanStatus, ScanError> {
        let default_root = if root.trim().is_empty() { self.default_scopes().0 } else { String::new() };
        let clean_root = resolve_scan_root(root, &default_root, &self.home)?;
        let mut st = self.inner.lock().unwrap();
        if let Some(c) = st.cancel.take() {
            c.cancel();
        }
        let generation = st.status.id + 1;
        let scan_ctx = self.app_ctx.child();
        st.cancel = Some(scan_ctx.clone());
        st.started = Some(Instant::now());
        st.status = DiskScanStatus {
            id: generation,
            state: DiskScanState::Scanning,
            root: clean_root.clone(),
            started_at: unix_millis(),
            limit: self.limit,
            ..Default::default()
        };
        let out = cloned_status(&st);
        drop(st);
        let me = self.clone();
        std::thread::spawn(move || {
            let reader = platform::new_scan_dir_reader(&clean_root);
            me.run_scan(&scan_ctx, generation, &clean_root, reader);
        });
        Ok(out)
    }

    /// Stops the active scan, if any, preserving partial progress.
    pub fn cancel(&self) -> DiskScanStatus {
        let mut st = self.inner.lock().unwrap();
        if st.status.state == DiskScanState::Scanning {
            if let Some(c) = &st.cancel {
                c.cancel();
            }
            finish(&mut st, DiskScanState::Cancelled);
        }
        cloned_status(&st)
    }

    /// Drops path from a finished scan's results after the file left the disk,
    /// so totals keep matching the list without a rescan. Refuses while a scan
    /// runs because the next progress flush would bring the file back.
    pub fn remove(&self, path: &str) -> (DiskScanStatus, bool) {
        let mut st = self.inner.lock().unwrap();
        if st.status.state == DiskScanState::Scanning {
            return (cloned_status(&st), false);
        }
        let Some(i) = st.status.files.iter().position(|f| f.path == path) else {
            return (cloned_status(&st), false);
        };
        let size = st.status.files.remove(i).size;
        if st.status.scanned_files > 0 {
            st.status.scanned_files -= 1;
        }
        st.status.scanned_bytes -= size.min(st.status.scanned_bytes);
        (cloned_status(&st), true)
    }

    #[cfg(test)]
    pub(crate) fn force_state(&self, state: DiskScanState) {
        self.inner.lock().unwrap().status.state = state;
    }

    pub(crate) fn run_scan(&self, ctx: &Context, generation: u64, root: &str, mut read_dir: DirReader) {
        let mut run = ScanRun {
            scanner: self,
            ctx,
            generation,
            top: BinaryHeap::with_capacity(self.limit),
            progress: DiskScanStatus {
                id: generation,
                root: root.to_string(),
                limit: self.limit,
                ..Default::default()
            },
            changed: false,
        };
        run.scan(root, &mut read_dir);
        ctx.cancel();
    }
}

fn cloned_status(st: &ScannerState) -> DiskScanStatus {
    let mut s = st.status.clone();
    if s.state == DiskScanState::Scanning {
        if let Some(started) = st.started {
            s.elapsed_ms = started.elapsed().as_millis() as i64;
        }
    }
    s
}

fn finish(st: &mut ScannerState, state: DiskScanState) {
    st.cancel = None;
    st.status.state = state;
    st.status.finished_at = unix_millis();
    st.status.elapsed_ms = st.started.map_or(0, |s| s.elapsed().as_millis() as i64);
    st.status.incomplete = state != DiskScanState::Completed || st.status.skipped_dirs > 0;
}

/// Sorts largest first; ties by logical size, then path.
pub(crate) fn compare_files(a: &DiskFile, b: &DiskFile) -> Ordering {
    b.size.cmp(&a.size).then(b.logical_size.cmp(&a.logical_size)).then_with(|| a.path.cmp(&b.path))
}

/// Orders the heap so its top is the file that sorts last: the first to drop.
struct Ranked(DiskFile);

impl PartialEq for Ranked {
    fn eq(&self, o: &Self) -> bool {
        compare_files(&self.0, &o.0) == Ordering::Equal
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Ranked {
    fn cmp(&self, o: &Self) -> Ordering {
        compare_files(&self.0, &o.0)
    }
}

struct ScanRun<'a> {
    scanner: &'a DiskScanner,
    ctx: &'a Context,
    generation: u64,
    top: BinaryHeap<Ranked>,
    progress: DiskScanStatus,
    changed: bool,
}

impl ScanRun<'_> {
    fn publish(&mut self, state: DiskScanState, err: Option<String>) {
        if self.changed {
            let mut files: Vec<DiskFile> = self.top.iter().map(|r| r.0.clone()).collect();
            files.sort_by(compare_files);
            self.progress.files = files;
            self.changed = false;
        }
        let mut st = self.scanner.inner.lock().unwrap();
        if st.status.id != self.generation || st.status.state != DiskScanState::Scanning {
            return;
        }
        let started_at = st.status.started_at;
        st.status = self.progress.clone();
        st.status.started_at = started_at;
        st.status.state = state;
        if let Some(e) = err {
            st.status.error = e;
        }
        if state != DiskScanState::Scanning {
            finish(&mut st, state);
        }
    }

    fn skip(&mut self, dir: String) {
        self.progress.incomplete = true;
        self.progress.skipped_dirs += 1;
        if self.progress.skipped_samples.len() < MAX_SKIPPED_DIR_SAMPLES {
            self.progress.skipped_samples.push(dir);
        }
    }

    fn fail(&mut self, root: &str, err: String) {
        if self.ctx.is_cancelled() {
            self.publish(DiskScanState::Cancelled, None);
            return;
        }
        self.skip(root.to_string());
        self.publish(DiskScanState::Error, Some(err));
    }

    fn scan(&mut self, root: &str, read_dir: &mut DirReader) {
        let root_info = match fs::metadata(root) {
            Ok(m) => m,
            Err(e) => return self.fail(root, paths::os_error("stat", root, &e)),
        };
        let root_dev = root_info.dev();
        let limit = self.scanner.limit;
        let mut dirs: Vec<PathBuf> = vec![PathBuf::from(root)];
        let mut seen: HashSet<(u64, u64)> = HashSet::new();
        let mut last_flush = Instant::now();
        let mut pending = 0usize;
        let mut checkpoint = |run: &mut ScanRun| -> bool {
            if run.ctx.is_cancelled() {
                return false;
            }
            pending += 1;
            if pending >= PROGRESS_FLUSH_BATCH_SIZE || last_flush.elapsed() >= PROGRESS_FLUSH_INTERVAL {
                run.publish(DiskScanState::Scanning, None);
                pending = 0;
                last_flush = Instant::now();
            }
            true
        };

        while !dirs.is_empty() && checkpoint(self) {
            let dir = dirs.pop().unwrap();
            let dir_str = dir.to_string_lossy().into_owned();
            let entries = match read_dir(self.ctx, &dir) {
                Ok(e) => e,
                Err(e) => {
                    if dir_str == root || self.ctx.is_cancelled() {
                        return self.fail(root, paths::os_error("open", &dir_str, &e));
                    }
                    self.skip(dir_str);
                    continue;
                }
            };
            self.progress.scanned_dirs += 1;
            // Directory paths are clean and both readers supply a single basename.
            let prefix = format!("{}/", dir_str.trim_end_matches('/'));
            let dir_bytes = dir.as_os_str().as_bytes();
            let mut child = Vec::with_capacity(dir_bytes.len() + 64);
            for entry in &entries {
                if !checkpoint(self) {
                    self.publish(DiskScanState::Cancelled, None);
                    return;
                }
                if entry.kind != EntryKind::Dir && entry.kind != EntryKind::Regular {
                    continue;
                }
                child.clear();
                child.extend_from_slice(dir_bytes);
                if !child.ends_with(b"/") {
                    child.push(b'/');
                }
                child.extend_from_slice(&entry.name);
                let child_path = Path::new(OsStr::from_bytes(&child));

                let (mut allocated, mut logical, mut nlink, mut dev, mut ino) =
                    (entry.allocated, entry.logical, 1u64, 0u64, 0u64);
                if !entry.single_link {
                    let info = match fs::symlink_metadata(child_path) {
                        Ok(i) => i,
                        Err(e) => {
                            if entry.kind == EntryKind::Dir && e.kind() != io::ErrorKind::NotFound {
                                self.skip(format!("{prefix}{}", String::from_utf8_lossy(&entry.name)));
                            }
                            continue;
                        }
                    };
                    if info.is_dir() {
                        // Do not traverse the firmlinked Data volume twice or cross mounts.
                        let is_data = root == "/" && child_path == Path::new("/System/Volumes/Data");
                        if is_data || info.dev() != root_dev {
                            continue;
                        }
                        dirs.push(child_path.to_path_buf());
                        continue;
                    }
                    if !info.file_type().is_file() {
                        continue;
                    }
                    allocated = info.blocks() * 512;
                    logical = info.size();
                    nlink = info.nlink();
                    dev = info.dev();
                    ino = info.ino();
                }

                self.progress.scanned_files += 1;
                if allocated == 0 {
                    continue;
                }
                if nlink > 1 && !seen.insert((dev, ino)) {
                    continue;
                }
                self.progress.scanned_bytes += allocated;
                let name = String::from_utf8_lossy(&entry.name);
                if self.top.len() == limit {
                    self.progress.truncated = true;
                    // Compare size first to avoid building paths for discarded files.
                    let worst = &self.top.peek().unwrap().0;
                    if allocated < worst.size || allocated == worst.size && logical < worst.logical_size {
                        continue;
                    }
                    if allocated == worst.size && logical == worst.logical_size {
                        let shared = worst.path.strip_prefix(prefix.as_str());
                        match shared {
                            Some(tail) if *name >= *tail => continue,
                            None if prefix.as_str() > worst.path.as_str() => continue,
                            _ => {}
                        }
                    }
                }
                let path = format!("{prefix}{name}");
                let protected = is_protected_path(&path);
                let file = DiskFile {
                    name: name.into_owned(),
                    dir: dir_str.clone(),
                    path,
                    size: allocated,
                    logical_size: logical,
                    protected,
                };
                if self.top.len() < limit {
                    self.top.push(Ranked(file));
                } else {
                    *self.top.peek_mut().unwrap() = Ranked(file);
                }
                self.changed = true;
            }
        }
        if self.ctx.is_cancelled() {
            self.publish(DiskScanState::Cancelled, None);
        } else {
            self.publish(DiskScanState::Completed, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> TempDir {
            use std::sync::atomic::{AtomicU64, Ordering};
            static N: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().canonicalize().unwrap();
            let p = base.join(format!("pulsewise-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
        fn join(&self, rel: &str) -> String {
            format!("{}/{rel}", self.path())
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::process::Command::new("chmod").args(["-R", "u+rwx"]).arg(&self.0).status();
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_real_file(path: &str, size: usize) {
        fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; size]).unwrap();
    }

    fn wait(scanner: &DiskScanner) -> DiskScanStatus {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let st = scanner.status();
            if st.state != DiskScanState::Scanning {
                return st;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("scan did not finish: {:?}", scanner.status());
    }

    fn ctx() -> Context {
        Context::new()
    }

    #[test]
    fn top_n_ranking_and_tie_breaking() {
        let root = TempDir::new();
        write_real_file(&root.join("a.bin"), 16 * 1024);
        write_real_file(&root.join("sub/b.bin"), 64 * 1024);
        write_real_file(&root.join("sub/c.bin"), 32 * 1024);
        write_real_file(&root.join("sub/z-tie.bin"), 48 * 1024);
        write_real_file(&root.join("a-tie.bin"), 48 * 1024);
        write_real_file(&root.join("empty.bin"), 0);
        let scanner = DiskScanner::with_options(&ctx(), 3, root.path());
        let started = scanner.start(root.path()).unwrap();
        assert_eq!((started.state, started.id), (DiskScanState::Scanning, 1));
        let got = wait(&scanner);
        assert_eq!(got.state, DiskScanState::Completed, "{}", got.error);
        assert_eq!(got.root, root.path());
        assert!(!got.incomplete && got.truncated);
        assert_eq!(got.scanned_files, 6);
        let names: Vec<&str> = got.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["b.bin", "a-tie.bin", "z-tie.bin"]);
        assert!(got.files.iter().all(|f| f.size > 0 && !f.dir.is_empty() && !f.path.is_empty()));
        assert_eq!(got.files[0].dir, root.join("sub"));
    }

    #[test]
    fn skips_symlinks_and_dedups_hard_links() {
        let root = TempDir::new();
        let target = root.join("real.bin");
        write_real_file(&target, 32 * 1024);
        fs::hard_link(&target, root.join("hardlink.bin")).unwrap();
        std::os::unix::fs::symlink(&target, root.join("symfile.bin")).unwrap();
        std::os::unix::fs::symlink(root.path(), root.join("loopdir")).unwrap();
        let scanner = DiskScanner::with_options(&ctx(), 10, root.path());
        scanner.start(root.path()).unwrap();
        let got = wait(&scanner);
        assert_eq!(got.state, DiskScanState::Completed);
        assert_eq!(got.scanned_files, 2);
        assert_eq!(got.files.len(), 1);
        assert_eq!(got.scanned_bytes, got.files[0].size);
    }

    #[test]
    fn skipped_dirs_and_unreadable_root() {
        if unsafe { libc::geteuid() } == 0 {
            return; // chmod 000 does not restrict root
        }
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new();
        let locked = root.join("locked");
        write_real_file(&format!("{locked}/secret.bin"), 64 * 1024);
        write_real_file(&root.join("visible.bin"), 16 * 1024);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let scanner = DiskScanner::with_options(&ctx(), 10, root.path());
        scanner.start(root.path()).unwrap();
        let got = wait(&scanner);
        assert_eq!(got.state, DiskScanState::Completed);
        assert!(got.incomplete && got.skipped_dirs == 1);
        assert_eq!(got.skipped_samples, std::slice::from_ref(&locked));
        assert_eq!(got.files.len(), 1);
        assert_eq!(got.files[0].name, "visible.bin");

        let bad = TempDir::new();
        fs::set_permissions(bad.path(), fs::Permissions::from_mode(0o000)).unwrap();
        scanner.start(bad.path()).unwrap();
        let st = wait(&scanner);
        assert_eq!(st.state, DiskScanState::Error);
        assert!(st.incomplete && !st.error.is_empty());
    }

    #[test]
    fn cancel_and_supersede() {
        let root = TempDir::new();
        for i in 0..60u8 {
            write_real_file(&root.join(&format!("d/{}/f-{}.bin", (b'a' + i % 26) as char, i % 10)), 8 * 1024);
        }
        let app = ctx();
        let scanner = DiskScanner::with_options(&app, 10, root.path());
        scanner.start(root.path()).unwrap();
        let cancelled = scanner.cancel();
        assert!(matches!(cancelled.state, DiskScanState::Cancelled | DiskScanState::Completed));
        if cancelled.state == DiskScanState::Cancelled {
            assert!(cancelled.incomplete);
        }

        let dead = ctx();
        dead.cancel();
        let dead_scanner = DiskScanner::with_options(&dead, 10, root.path());
        dead_scanner.start(root.path()).unwrap();
        let st = wait(&dead_scanner);
        assert_eq!(st.state, DiskScanState::Cancelled);
        assert!(st.incomplete);

        let other = TempDir::new();
        write_real_file(&other.join("winner.bin"), 32 * 1024);
        scanner.start(root.path()).unwrap();
        let second = scanner.start(other.path()).unwrap();
        let fin = wait(&scanner);
        assert_eq!((fin.id, fin.root.as_str(), fin.state), (second.id, other.path(), DiskScanState::Completed));
        assert_eq!(fin.files.len(), 1);
        assert_eq!(fin.files[0].name, "winner.bin");
    }

    #[test]
    fn resolve_scan_root_and_default_scopes() {
        let home = TempDir::new();
        let downloads = home.join("Downloads");
        let documents = home.join("Documents");
        let file = home.join("note.txt");
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&documents).unwrap();
        fs::write(&file, "hi").unwrap();
        let (def, presets) = default_disk_scopes(home.path());
        assert_eq!(def, downloads);
        let ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["downloads", "documents", "home"]);

        let no_downloads = TempDir::new();
        fs::create_dir_all(no_downloads.join("Desktop")).unwrap();
        assert_eq!(default_disk_scopes(no_downloads.path()).0, no_downloads.join("Desktop"));

        assert_eq!(resolve_scan_root("~/Documents", &downloads, home.path()).unwrap(), documents);
        assert_eq!(resolve_scan_root("", &downloads, home.path()).unwrap(), downloads);
        assert!(matches!(resolve_scan_root("Downloads", &downloads, home.path()), Err(ScanError::InvalidRoot)));
        let nul = format!("{}\0bad", home.path());
        assert!(matches!(resolve_scan_root(&nul, &downloads, home.path()), Err(ScanError::InvalidRoot)));
        assert!(matches!(resolve_scan_root(&home.join("missing"), &downloads, home.path()), Err(ScanError::NotFound)));
        assert!(matches!(resolve_scan_root(&file, &downloads, home.path()), Err(ScanError::NotDir)));
    }

    #[test]
    fn protected_paths() {
        for (path, want) in [
            ("/System", true),
            ("/System/Library/Kernels/kernel", true),
            ("/Library/Caches/big.bin", true),
            ("/library/Caches/big.bin", true),
            ("/Applications/Foo.app/Contents/MacOS/Foo", true),
            ("/Users/demo/Downloads/Old.APP/Contents/Resources/x.dat", true),
            ("/Users/demo/Library/Caches/big.bin", false),
            ("/Users/demo/Downloads/archive.dmg", false),
            ("/Users/demo/Downloads/Installer.app", false),
            ("/Users/demo/Downloads/app/x.bin", false),
            ("/Systematic/x.bin", false),
            ("/Library2/x.bin", false),
            ("/Users/demo/../../Library/x.bin", true),
        ] {
            assert_eq!(is_protected_path(path), want, "{path}");
        }
    }

    #[test]
    fn marks_files_inside_app_bundles_protected() {
        let root = TempDir::new();
        write_real_file(&root.join("Tool.app/Contents/payload.bin"), 32 * 1024);
        write_real_file(&root.join("loose.bin"), 16 * 1024);
        let scanner = DiskScanner::with_options(&ctx(), 10, root.path());
        scanner.start(root.path()).unwrap();
        let got = wait(&scanner);
        let flags: std::collections::HashMap<_, _> = got.files.iter().map(|f| (f.name.as_str(), f.protected)).collect();
        assert_eq!(flags.len(), 2);
        assert!(flags["payload.bin"] && !flags["loose.bin"]);
    }

    #[test]
    fn remove() {
        let root = TempDir::new();
        write_real_file(&root.join("big.bin"), 64 * 1024);
        write_real_file(&root.join("small.bin"), 16 * 1024);
        let scanner = DiskScanner::with_options(&ctx(), 10, root.path());
        scanner.start(root.path()).unwrap();
        let before = wait(&scanner);
        assert_eq!(before.files.len(), 2);
        let big = before.files[0].clone();
        let (after, ok) = scanner.remove(&big.path);
        assert!(ok);
        assert_eq!(after.files.len(), 1);
        assert_eq!(after.files[0].name, "small.bin");
        assert_eq!(after.scanned_files, before.scanned_files - 1);
        assert_eq!(after.scanned_bytes, before.scanned_bytes - big.size);
        assert_eq!(scanner.status().files.len(), 1);
        assert!(!scanner.remove(&big.path).1);
        scanner.force_state(DiskScanState::Scanning);
        let (st, ok) = scanner.remove(&after.files[0].path);
        assert!(!ok && st.files.len() == 1);
    }

    #[test]
    fn equal_size_across_directories() {
        let root = TempDir::new();
        // The scan visits root files first, then child directories in reverse
        // order. The lexical cut can fall on either side of a slash.
        for name in ["a0", "a/z", "a/child/b", "a-/first", "a-0", "a/x", "b/y"] {
            write_real_file(&root.join(name), 16384);
        }
        let scanner = DiskScanner::with_options(&ctx(), 4, root.path());
        scanner.start(root.path()).unwrap();
        let got = wait(&scanner);
        assert!(got.files.len() == 4 && got.truncated, "{got:?}");
        let paths: Vec<String> = got.files.iter().map(|f| f.path.clone()).collect();
        let want: Vec<String> = ["a-/first", "a-0", "a/child/b", "a/x"].iter().map(|n| root.join(n)).collect();
        assert_eq!(paths, want);
    }

    #[test]
    fn status_json_omits_empty_fields() {
        let v = serde_json::to_value(DiskScanStatus::idle(100)).unwrap();
        assert_eq!(v["state"], "idle");
        assert!(v.get("startedAt").is_none() && v.get("error").is_none());
        assert_eq!(v["files"], serde_json::json!([]));
        assert_eq!(v["skippedSamples"], serde_json::json!([]));
    }
}

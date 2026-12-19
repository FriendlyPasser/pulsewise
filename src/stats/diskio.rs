//! Per-application disk I/O history, sampled from process rusage counters.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use serde::{Serialize, Serializer};

use super::platform;
use super::processes::{ProcessLink, RawProcess, executable_name, resolve_app};

/// Nanoseconds on the sampler's monotonic clock, like Go's time.Duration.
pub(crate) type Nanos = i64;

const SECOND: Nanos = 1_000_000_000;
const MILLI: Nanos = 1_000_000;
const MINUTE: Nanos = 60 * SECOND;
const HOUR: Nanos = 60 * MINUTE;

/// Built only for the detail page. Rates are bytes per second across readable
/// processes, not device throughput or a specific volume.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DiskActivity {
    pub available: bool,
    pub seconds: i64,
    pub at: i64,
    pub history: Vec<IoRate>,
    pub apps: Vec<AppIo>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct IoRate {
    pub age: f64,
    pub read: f64,
    pub write: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IoUsage {
    pub read: u64,
    pub write: u64,
    pub read_rate: f64,
    pub write_rate: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AppIo {
    pub name: String,
    /// The unnamed "Other" group has no processes and encodes them as null.
    #[serde(serialize_with = "null_if_empty")]
    pub processes: Vec<ProcessIo>,
    #[serde(flatten)]
    pub usage: IoUsage,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProcessIo {
    pub name: String,
    pub pid: i32,
    #[serde(flatten)]
    pub usage: IoUsage,
}

fn null_if_empty<S: Serializer>(v: &[ProcessIo], s: S) -> Result<S::Ok, S::Error> {
    if v.is_empty() { s.serialize_none() } else { v.serialize(s) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IoBytes {
    pub read: u64,
    pub write: u64,
}

impl IoBytes {
    fn plus(self, d: IoBytes) -> IoBytes {
        IoBytes { read: self.read.wrapping_add(d.read), write: self.write.wrapping_add(d.write) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct IoCounter {
    pub pid: i32,
    pub start: u64,
    pub bytes: IoBytes,
}

/// History shares immutable labels. Neither full executable paths nor the
/// live PID cache need to survive a process exit.
#[derive(Debug)]
pub(crate) struct IoOwner {
    pid: i32,
    name: String,
    app: OnceLock<String>,
}

/// An owner compared by identity; None is the unnamed "Other" group.
#[derive(Clone, Debug)]
pub(crate) struct OwnerKey(Option<Arc<IoOwner>>);

impl PartialEq for OwnerKey {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Eq for OwnerKey {}
impl Hash for OwnerKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.0.as_ref().map_or(std::ptr::null(), Arc::as_ptr).hash(h)
    }
}

const OTHER: OwnerKey = OwnerKey(None);

struct IoProcess {
    start: u64,
    seen: Nanos,
    previous: IoBytes,
    owner: Arc<IoOwner>,
}

pub(crate) const MAX_BUCKET_PROCESSES: usize = 256;
const MAX_IO_GAP: Nanos = 10 * SECOND;
const BACKGROUND_POLL: Nanos = 5 * SECOND;

#[derive(Default)]
struct IoBucket {
    at: Nanos,
    total: IoBytes,
    changes: Vec<(OwnerKey, IoBytes)>,
}

pub(crate) struct IoRing {
    buckets: Vec<IoBucket>,
    /// Zero keeps individual samples.
    width: Nanos,
    head: usize,
    active: HashMap<OwnerKey, IoBytes>,
    /// Built on demand for a whole-bucket window.
    ranking: Option<IoRanking>,
}

impl IoRing {
    pub fn new(length: usize, width: Nanos) -> IoRing {
        IoRing {
            buckets: (0..length).map(|_| IoBucket::default()).collect(),
            width,
            head: 0,
            active: HashMap::new(),
            ranking: None,
        }
    }

    fn advance(&mut self, at: Nanos) {
        let b = &mut self.buckets[self.head];
        if self.width == 0 || at / self.width != b.at / self.width {
            // Only the open bucket needs random access. Store finished buckets
            // as dense lists and reuse their space on the next lap.
            b.changes.reserve(self.active.len());
            b.changes.extend(self.active.drain());
            self.ranking = None;
            self.head = (self.head + 1) % self.buckets.len();
            let b = &mut self.buckets[self.head];
            b.changes.clear();
            b.total = IoBytes::default();
        }
        self.buckets[self.head].at = at;
    }

    fn add(&mut self, owner: &OwnerKey, delta: IoBytes) {
        // A fork-heavy workload must not grow history without bound. Preserve
        // bytes from additional processes in the unnamed "Other" group.
        let owner =
            if self.active.len() >= MAX_BUCKET_PROCESSES && !self.active.contains_key(owner) { &OTHER } else { owner };
        let v = self.active.entry(owner.clone()).or_default();
        *v = v.plus(delta);
        let b = &mut self.buckets[self.head];
        b.total = b.total.plus(delta);
        if let Some(r) = &mut self.ranking {
            r.add(owner, delta);
        }
    }

    fn rank(&mut self, mut cutoff: Nanos) -> IoRanking {
        if let Some(r) = &self.ranking {
            return r.clone();
        }
        let mut result = IoRanking::default();
        // For 1h and 24h the cutoff moves only when advance opens a new
        // bucket. Until then, add just the incoming deltas. The two short
        // windows share one ring and have independent, moving cutoffs.
        if self.width != 0 && cutoff >= 0 {
            cutoff = cutoff - cutoff % self.width + self.width - 1;
        }
        for (owner, v) in &self.active {
            result.add(owner, *v);
        }
        for b in &self.buckets {
            if b.at <= cutoff {
                continue;
            }
            for (owner, v) in &b.changes {
                result.add(owner, *v);
            }
        }
        if self.width != 0 {
            self.ranking = Some(result.clone());
        }
        result
    }
}

/// Accumulates directly into the output layout. Positions use process
/// identity, not PID, since a PID can recur in the same window.
#[derive(Clone, Default)]
struct IoRanking {
    apps: Vec<AppIo>,
    by_app: HashMap<String, usize>,
    by_owner: HashMap<OwnerKey, (usize, usize)>,
}

impl IoRanking {
    fn add(&mut self, owner: &OwnerKey, delta: IoBytes) {
        let pos = match self.by_owner.get(owner) {
            Some(p) => *p,
            None => {
                let name = owner.0.as_ref().map(|o| o.app.get().cloned().unwrap_or_default()).unwrap_or_default();
                let idx = match self.by_app.get(&name) {
                    Some(i) => *i,
                    None => {
                        self.by_app.insert(name.clone(), self.apps.len());
                        self.apps.push(AppIo { name, ..Default::default() });
                        self.apps.len() - 1
                    }
                };
                let app = &mut self.apps[idx];
                let pos = (idx, app.processes.len());
                self.by_owner.insert(owner.clone(), pos);
                if let Some(o) = &owner.0 {
                    app.processes.push(ProcessIo { name: o.name.clone(), pid: o.pid, ..Default::default() });
                }
                pos
            }
        };
        let app = &mut self.apps[pos.0];
        app.usage.read += delta.read;
        app.usage.write += delta.write;
        if owner.0.is_some() {
            let p = &mut app.processes[pos.1];
            p.usage.read += delta.read;
            p.usage.write += delta.write;
        }
    }
}

type IoReader = Box<dyn FnMut() -> (Vec<IoCounter>, u64) + Send>;
type IdentityReader = Box<dyn FnMut(i32) -> RawProcess + Send>;

pub(crate) struct DiskTracker {
    read: IoReader,
    identity: IdentityReader,
    live: HashMap<i32, IoProcess>,
    links: HashMap<i32, ProcessLink>,
    samples: IoRing,
    minutes: IoRing,
    five_minutes: IoRing,
    first: Nanos,
    pub(crate) last: Nanos,
    elapsed: Nanos,
    last_mach: u64,
    available: bool,
    fast_until: Nanos,
    last_tick: Nanos,
}

impl DiskTracker {
    pub fn new() -> DiskTracker {
        DiskTracker {
            read: Box::new(platform::new_io_reader()),
            identity: Box::new(platform::new_identity_reader()),
            live: HashMap::new(),
            links: HashMap::new(),
            samples: IoRing::new(302, 0),
            minutes: IoRing::new(60, MINUTE),
            five_minutes: IoRing::new(288, 5 * MINUTE),
            first: 0,
            last: 0,
            elapsed: 0,
            last_mach: 0,
            available: false,
            fast_until: 0,
            last_tick: 0,
        }
    }

    /// Shares the one-second system tick. A short lease expires even if a
    /// webview is destroyed without sending a visibility event.
    pub fn tick(&mut self, at: Nanos) {
        self.last_tick = at;
        // Allow half a tick of jitter so a slightly early timer does not skip a poll.
        if self.last != 0 && at > self.fast_until && at - self.last < BACKGROUND_POLL - 500 * MILLI {
            return;
        }
        let (rows, mach) = (self.read)();
        self.record(at, mach, &rows);
    }

    pub(crate) fn record(&mut self, at: Nanos, mach: u64, rows: &[IoCounter]) {
        let dt = at - self.last;
        let valid = self.available && dt > 0 && dt <= MAX_IO_GAP;
        self.available = !rows.is_empty();
        if self.first == 0 && self.available {
            self.first = at;
        }
        self.elapsed = if valid && self.available { dt } else { 0 };
        self.samples.advance(at);
        self.minutes.advance(at);
        self.five_minutes.advance(at);

        // Populate links before resolving newly observed helpers, independent
        // of the order in which the kernel returns PIDs.
        for row in rows {
            let fresh = self.live.get(&row.pid).is_none_or(|p| p.start != row.start);
            if fresh {
                let raw = (self.identity)(row.pid);
                self.links.insert(row.pid, raw.link());
                let name = executable_name(&raw.path, &raw.name).to_string();
                let mut p = IoProcess {
                    start: row.start,
                    seen: at,
                    previous: IoBytes::default(),
                    owner: Arc::new(IoOwner { pid: row.pid, name, app: OnceLock::new() }),
                };
                // Only count initial bytes if this instance was born after the
                // previous poll. Never import pre-launch lifetime totals.
                if row.start <= self.last_mach {
                    p.previous = row.bytes;
                }
                self.live.insert(row.pid, p);
            }
            self.live.get_mut(&row.pid).unwrap().seen = at;
        }
        let links = &mut self.links;
        self.live.retain(|pid, p| {
            let keep = p.seen == at;
            if !keep {
                links.remove(pid);
            }
            keep
        });
        for row in rows {
            let p = self.live.get_mut(&row.pid).unwrap();
            let (prev, cur) = (p.previous, row.bytes);
            p.previous = cur;
            if !valid || prev == cur {
                continue;
            }
            let delta =
                IoBytes { read: cur.read.saturating_sub(prev.read), write: cur.write.saturating_sub(prev.write) };
            if delta == IoBytes::default() {
                continue;
            }
            let owner = p.owner.clone();
            owner.app.get_or_init(|| {
                let app = resolve_app(row.pid, &self.links);
                if app.is_empty() { owner.name.clone() } else { app }
            });
            let key = OwnerKey(Some(owner));
            self.samples.add(&key, delta);
            self.minutes.add(&key, delta);
            self.five_minutes.add(&key, delta);
        }
        self.last = at;
        self.last_mach = mach;
    }

    /// The short, newest-first trace for the visible overview. Never builds a
    /// process ranking.
    pub fn rates(&mut self, now: Nanos) -> Vec<IoRate> {
        self.fast_until = now + 2500 * MILLI;
        if !self.available {
            return Vec::new();
        }
        // Background samples are five seconds apart. Anchor the first frame to
        // the most recent system tick so old points don't jump on opening.
        self.chart(self.last_tick, 25 * SECOND)
    }

    pub fn detail(&mut self, window: Nanos, now: Nanos) -> DiskActivity {
        self.fast_until = now + 2500 * MILLI;
        let mut d = DiskActivity { available: self.available, ..Default::default() };
        if self.first == 0 {
            return d;
        }
        d.seconds = window.min(self.last - self.first) / SECOND;
        d.apps = self.group_activity(window);
        d.at = self.last / MILLI;
        // The page scrolls a few seconds behind the newest sample, so it needs
        // a little history beyond the minute it shows.
        d.history = self.chart(self.last, MINUTE + 5 * SECOND);
        d
    }

    fn group_activity(&mut self, window: Nanos) -> Vec<AppIo> {
        let cutoff = self.last - window;
        // Keep rates and caller mutations out of retained totals.
        let rank = match window {
            HOUR => self.minutes.rank(cutoff),
            w if w == 24 * HOUR => self.five_minutes.rank(cutoff),
            _ => self.samples.rank(cutoff),
        };
        let ring_active = match window {
            HOUR => Some(&self.minutes.active),
            w if w == 24 * HOUR => Some(&self.five_minutes.active),
            _ => None,
        };
        let mut apps = rank.apps;
        if self.elapsed > 0 {
            let secs = self.elapsed as f64 / SECOND as f64;
            for (owner, v) in &self.samples.active {
                // A coarse bucket can overflow before the newest sample.
                let owner = match ring_active {
                    Some(active) if !active.contains_key(owner) => &OTHER,
                    _ => owner,
                };
                let pos = rank.by_owner.get(owner).copied().unwrap_or((0, 0));
                let Some(app) = apps.get_mut(pos.0) else { continue };
                let (read, write) = (v.read as f64 / secs, v.write as f64 / secs);
                app.usage.read_rate += read;
                app.usage.write_rate += write;
                if owner.0.is_some() {
                    if let Some(p) = app.processes.get_mut(pos.1) {
                        p.usage.read_rate = read;
                        p.usage.write_rate = write;
                    }
                }
            }
        }
        apps
    }

    fn chart(&self, end: Nanos, span: Nanos) -> Vec<IoRate> {
        let buckets = &self.samples.buckets;
        let mut points = Vec::with_capacity((span / SECOND) as usize + 1);
        // Chart points use real spacing when the page switches between
        // background and foreground sampling. Never draw across sleep.
        let mut i = self.samples.head;
        loop {
            let b = &buckets[i];
            i = (i + buckets.len() - 1) % buckets.len();
            let prev = buckets[i].at;
            if prev == 0 || b.at <= end - span || b.at <= prev || b.at - prev > MAX_IO_GAP {
                break;
            }
            let secs = (b.at - prev) as f64 / SECOND as f64;
            points.push(IoRate {
                age: (end - b.at) as f64 / SECOND as f64,
                read: b.total.read as f64 / secs,
                write: b.total.write as f64 / secs,
            });
        }
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_io() -> DiskTracker {
        let mut d = DiskTracker::new();
        d.identity = Box::new(|pid| {
            if pid == 10 {
                return RawProcess {
                    pid,
                    path: "/Applications/Editor.app/Contents/MacOS/editor".into(),
                    ..Default::default()
                };
            }
            RawProcess { pid, ppid: 10, name: format!("helper{pid}"), ..Default::default() }
        });
        d
    }

    fn c(pid: i32, start: u64, read: u64, write: u64) -> IoCounter {
        IoCounter { pid, start, bytes: IoBytes { read, write } }
    }

    #[test]
    fn process_lifetime() {
        let mut d = fake_io();
        let start = HOUR;
        let mut rows = vec![c(11, 2, 1, 100), c(10, 1, 100, 500)];
        d.record(start, 10, &rows);
        let a = d.detail(MINUTE, start);
        assert!(a.apps.is_empty() && a.history.is_empty());
        rows[0].bytes = IoBytes { read: 51, write: 200 };
        rows[1].bytes = IoBytes { read: 50, write: 550 }; // read counter went backwards
        d.record(start + 5 * SECOND, 20, &rows);
        let a = d.detail(MINUTE, start + 5 * SECOND);
        assert_eq!(a.apps.len(), 1);
        let app = &a.apps[0];
        assert_eq!((app.name.as_str(), app.processes.len()), ("Editor", 2));
        assert_eq!((app.usage.write, app.usage.read, app.usage.write_rate), (150, 50, 30.0));
        assert_eq!(a.history.len(), 1);
        assert_eq!(a.history[0].read, 10.0);
        // A process born during the interval reuses the helper's PID. Keep the
        // old helper's history but do not subtract its lifetime counters.
        rows[0] = c(11, 21, 0, 250);
        d.record(start + 6 * SECOND, 30, &rows);
        let a = d.detail(MINUTE, start + 6 * SECOND);
        assert_eq!(a.apps.len(), 1);
        assert_eq!((a.apps[0].processes.len(), a.apps[0].usage.write, a.apps[0].usage.write_rate), (3, 400, 250.0));
        d.record(start + 7 * SECOND, 40, &rows[1..]);
        assert_eq!((d.live.len(), d.links.len()), (1, 1), "retained dead process");
        let a = d.detail(MINUTE, start + 7 * SECOND);
        assert_eq!((a.apps[0].usage.write, a.apps[0].usage.write_rate), (400, 0.0));
        d.record(start + 8 * SECOND, 50, &[]);
        rows[1].bytes.write += 1 << 30;
        d.record(start + 9 * SECOND, 60, &rows);
        rows[1].bytes.write += 1 << 30;
        d.record(start + 30 * SECOND, 70, &rows);
        let a = d.detail(MINUTE, start + 30 * SECOND);
        assert_eq!((a.apps[0].usage.write, a.history.len()), (400, 0));
        d.record(start + HOUR * 25, 80, &rows);
        assert!(d.detail(24 * HOUR, start + HOUR * 25).apps.is_empty());
    }

    #[test]
    fn history_windows() {
        let mut d = fake_io();
        let mut rows = vec![c(10, 1, 0, 0)];
        let start = HOUR;
        // Fill and wrap all rings. Long windows have minute / five-minute
        // resolution; these samples end on the final second of a bucket.
        for i in 0..=90000i64 {
            rows[0].bytes.write = i as u64;
            d.record(start + i * SECOND - SECOND, (i + 1) as u64, &rows);
        }
        for w in [MINUTE, 5 * MINUTE, HOUR, 24 * HOUR] {
            let last = d.last;
            let a = d.detail(w, last);
            assert_eq!(a.apps.len(), 1, "{w}");
            assert_eq!(a.apps[0].usage.write, (w / SECOND) as u64, "{w}");
            assert_eq!(a.seconds, w / SECOND);
            assert_eq!(a.history.len(), 65);
            assert_eq!(a.history[0].write, 1.0);
            assert_eq!(a.history[64].age, 64.0);
        }
    }

    #[test]
    fn bucket_bound() {
        let mut b = IoRing::new(2, 0);
        for i in 0..2 * MAX_BUCKET_PROCESSES {
            let owner = OwnerKey(Some(Arc::new(IoOwner { pid: i as i32, name: String::new(), app: OnceLock::new() })));
            b.add(&owner, IoBytes { read: 1, write: 2 });
        }
        assert_eq!(b.active.len(), MAX_BUCKET_PROCESSES + 1);
        assert_eq!(b.buckets[b.head].total.read, 2 * MAX_BUCKET_PROCESSES as u64);
        assert_eq!(b.active[&OTHER].write, 2 * MAX_BUCKET_PROCESSES as u64);
    }

    #[test]
    fn poll_frequency() {
        let mut d = fake_io();
        let n = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counter = n.clone();
        d.read = Box::new(move || {
            let v = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            (vec![c(10, 1, 0, 0)], v)
        });
        let polls = || n.load(std::sync::atomic::Ordering::SeqCst);
        for i in 1..=11 {
            d.tick(i * SECOND);
        }
        assert_eq!(polls(), 3, "background polls");
        d.detail(MINUTE, 11 * SECOND);
        for i in 12..=18 {
            d.tick(i * SECOND);
        }
        assert_eq!(polls(), 6, "two fast samples then background at 18s");
    }

    #[test]
    fn coarse_bucket_overflow_preserves_rate() {
        let mut d = fake_io();
        let mut rows: Vec<IoCounter> = (0..MAX_BUCKET_PROCESSES).map(|i| c(10 + i as i32, 1, 0, 0)).collect();
        d.record(HOUR, 1, &rows);
        for r in &mut rows {
            r.bytes.write = 1;
        }
        d.record(HOUR + SECOND, 2, &rows);
        rows.push(c(999, 3, 0, 4096));
        d.record(HOUR + 2 * SECOND, 4, &rows);
        for w in [HOUR, 24 * HOUR, MINUTE] {
            let last = d.last;
            let a = d.detail(w, last);
            let total: u64 = a.apps.iter().map(|a| a.usage.write).sum();
            let rate: f64 = a.apps.iter().map(|a| a.usage.write_rate).sum();
            assert_eq!((total, rate), (MAX_BUCKET_PROCESSES as u64 + 4096, 4096.0), "{w}");
        }
    }

    #[test]
    fn overview_disk_rates() {
        let mut d = fake_io();
        let polls = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let p = polls.clone();
        let mut counter = c(10, 1, 0, 0);
        d.read = Box::new(move || {
            let n = p.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            counter.bytes.write += 5000;
            (vec![counter], n)
        });
        let polls = || polls.load(std::sync::atomic::Ordering::SeqCst);
        let at = 1000 * HOUR;
        for i in 0..35 {
            d.tick(at - (34 - i) * SECOND);
        }
        let mut got = d.rates(at);
        assert_eq!(polls(), 7);
        assert_eq!(got.len(), 5);
        assert_eq!((got[0].age, got[0].write, got[4].age), (4.0, 1000.0, 24.0));
        got[0].write = 0.0;
        assert_eq!(d.rates(at)[0].write, 1000.0);
        assert_eq!(polls(), 7, "overview must read a copy without polling");
        d.tick(at + SECOND);
        d.tick(at + 2 * SECOND);
        let got = d.rates(at + 2 * SECOND);
        assert_eq!(polls(), 9);
        assert_eq!((got[0].age, got[0].write, got[1].age, got[2].age), (0.0, 5000.0, 1.0, 6.0));
        d.tick(at + 20 * SECOND);
        assert!(d.rates(at + 20 * SECOND).is_empty(), "must not connect a trace across sleep");
    }

    #[test]
    fn ranking_tracks_new_samples() {
        for w in [HOUR, 24 * HOUR] {
            let mut d = fake_io();
            let start = HOUR;
            let mut rows = vec![c(10, 1, 0, 0)];
            d.record(start, 1, &rows);
            let mut instances = 1;
            for i in 1..=305u64 {
                if i == 3 {
                    // The old instance stays in the history.
                    instances += 1;
                    rows[0] = c(10, 4, 0, 0);
                }
                rows[0].bytes.write += i;
                d.record(start + i as i64 * SECOND, i + 1, &rows);
                let last = d.last;
                let mut a = d.detail(w, last);
                assert_eq!(a.apps.len(), 1);
                let app = &a.apps[0];
                assert_eq!(app.usage.write, i * (i + 1) / 2, "window {w} sample {i}");
                assert_eq!(app.usage.write_rate, i as f64);
                assert_eq!(app.processes.len(), instances);
                let total: u64 = app.processes.iter().map(|p| p.usage.write).sum();
                assert_eq!(total, app.usage.write);
                a.apps[0].usage.write = 0;
                a.apps[0].processes[0].usage.write = 0;
            }
            let next = d.last + w;
            d.record(next, 400, &rows);
            let last = d.last;
            assert!(d.detail(w, last).apps.is_empty(), "expired history");
        }
    }

    #[test]
    fn other_group_encodes_null_processes() {
        let app = AppIo { name: String::new(), ..Default::default() };
        let v = serde_json::to_value(&app).unwrap();
        assert_eq!(v["processes"], serde_json::Value::Null);
        assert_eq!(v["readRate"], 0.0);
    }
}

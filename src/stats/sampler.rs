use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use super::diskio::{DiskActivity, DiskTracker, IoRate};
use super::{MemPoint, MemoryDetail, NetPoint, Snapshot, continuous_now, unix_millis};
use crate::ctx::Context;

/// How many samples a sparkline draws.
pub const HISTORY_LEN: usize = 17;

/// Keep samples outside the 16-second viewport for the display delay and interpolation.
pub(crate) const LOAD_HISTORY_LEN: usize = HISTORY_LEN + 4;

type Reader = Box<dyn FnMut() -> Snapshot + Send>;
type DetailReader = Box<dyn Fn() -> MemoryDetail + Send + Sync>;

/// Sampler owns the latest snapshot and history. `run` has one caller;
/// `latest` and `subscribe` are safe from any thread and return independently
/// owned values.
pub struct Sampler {
    pub(crate) io: Option<Mutex<DiskTracker>>,
    interval: Duration,
    read: Mutex<Reader>,
    pub(crate) read_detail: DetailReader,
    state: RwLock<State>,
}

struct State {
    snap: Snapshot,
    next_id: u64,
    subs: HashMap<u64, Arc<Slot>>,
}

/// A subscriber's one-snapshot mailbox.
struct Slot {
    value: Mutex<(Option<Snapshot>, bool)>,
    cv: Condvar,
}

impl Slot {
    fn put(&self, snap: Snapshot) {
        // Replace an unread snapshot: a slow consumer never blocks sampling.
        self.value.lock().unwrap().0 = Some(snap);
        self.cv.notify_all();
    }

    fn close(&self) {
        self.value.lock().unwrap().1 = true;
        self.cv.notify_all();
    }
}

/// Receives the newest snapshot. `recv` returns None once the subscription's
/// context is canceled.
pub struct Subscription {
    slot: Arc<Slot>,
}

impl Subscription {
    pub fn recv(&self) -> Option<Snapshot> {
        let mut value = self.slot.value.lock().unwrap();
        loop {
            if let Some(s) = value.0.take() {
                return Some(s);
            }
            if value.1 {
                return None;
            }
            value = self.slot.cv.wait(value).unwrap();
        }
    }

    #[cfg(test)]
    pub(crate) fn try_recv(&self) -> Option<Snapshot> {
        self.slot.value.lock().unwrap().0.take()
    }
}

impl Iterator for Subscription {
    type Item = Snapshot;
    fn next(&mut self) -> Option<Snapshot> {
        self.recv()
    }
}

impl Sampler {
    pub fn new(interval: Duration) -> Arc<Sampler> {
        let mut s = Sampler::with_reader(interval, super::new_system_reader());
        s.read_detail = Box::new(super::read_memory_detail);
        let tracker = DiskTracker::new();
        s.io = Some(Mutex::new(tracker));
        if let Some(io) = &s.io {
            io.lock().unwrap().tick(continuous_now() as i64);
        }
        Arc::new(s)
    }

    pub(crate) fn with_reader(interval: Duration, read: impl FnMut() -> Snapshot + Send + 'static) -> Sampler {
        let s = Sampler {
            io: None,
            interval,
            read: Mutex::new(Box::new(read)),
            read_detail: Box::new(MemoryDetail::default),
            state: RwLock::new(State { snap: Snapshot::default(), next_id: 0, subs: HashMap::new() }),
        };
        s.sample();
        s
    }

    /// Immediately delivers the current snapshot, then keeps only the newest
    /// unread snapshot. Canceling ctx removes the subscription and ends it.
    pub fn subscribe(self: &Arc<Self>, ctx: &Context) -> Subscription {
        let slot = Arc::new(Slot { value: Mutex::new((None, false)), cv: Condvar::new() });
        if ctx.is_cancelled() {
            slot.close();
            return Subscription { slot };
        }
        let id = {
            let mut state = self.state.write().unwrap();
            let id = state.next_id;
            state.next_id += 1;
            slot.put(state.snap.clone());
            state.subs.insert(id, slot.clone());
            id
        };
        let me = Arc::downgrade(self);
        let ctx = ctx.clone();
        let closing = slot.clone();
        std::thread::spawn(move || {
            ctx.wait();
            if let Some(s) = me.upgrade() {
                s.state.write().unwrap().subs.remove(&id);
            }
            closing.close();
        });
        Subscription { slot }
    }

    pub fn run(&self, ctx: &Context) {
        let mut next = Instant::now() + self.interval;
        loop {
            if ctx.sleep_until(next) {
                return;
            }
            self.sample();
            if let Some(io) = &self.io {
                io.lock().unwrap().tick(continuous_now() as i64);
            }
            next += self.interval;
            let now = Instant::now();
            if next < now {
                // A ticker drops the ticks a slow receiver missed.
                next = now + self.interval;
            }
        }
    }

    pub fn latest(&self) -> Snapshot {
        self.state.read().unwrap().snap.clone()
    }

    pub fn memory_detail(&self) -> MemoryDetail {
        let mut d = (self.read_detail)();
        let hist = self.state.read().unwrap().snap.memory.history.clone();
        if d.memory.total > 0 && !hist.is_empty() {
            d.memory.history = hist;
        }
        d
    }

    /// The short, newest-first trace for the visible overview.
    pub fn disk_rates(&self) -> Vec<IoRate> {
        match &self.io {
            Some(io) => io.lock().unwrap().rates(continuous_now() as i64),
            None => Vec::new(),
        }
    }

    pub fn disk_activity(&self, window: Duration) -> DiskActivity {
        match &self.io {
            Some(io) => io.lock().unwrap().detail(window.as_nanos() as i64, continuous_now() as i64),
            None => DiskActivity::default(),
        }
    }

    pub(crate) fn sample(&self) {
        let mut snap = (self.read.lock().unwrap())();
        snap.at = unix_millis();
        let mut state = self.state.write().unwrap();
        let prev = &state.snap;
        snap.cpu.history = push(&prev.cpu.history, snap.cpu.usage, LOAD_HISTORY_LEN);
        snap.gpu.history = push(&prev.gpu.history, snap.gpu.usage.max(0.0), LOAD_HISTORY_LEN);
        snap.load_history_at = push(&prev.load_history_at, snap.at, LOAD_HISTORY_LEN);
        let point = MemPoint { app: snap.memory.app, wired: snap.memory.wired, compressed: snap.memory.compressed };
        snap.memory.history = push(&prev.memory.history, point, HISTORY_LEN);
        let net = NetPoint { down: snap.network.down, up: snap.network.up };
        snap.network.history = push(&prev.network.history, net, LOAD_HISTORY_LEN);
        state.snap = snap;
        for slot in state.subs.values() {
            slot.put(state.snap.clone());
        }
    }
}

fn push<T: Clone>(h: &[T], v: T, limit: usize) -> Vec<T> {
    let start = (h.len() + 1).saturating_sub(limit);
    let mut out = Vec::with_capacity(limit.min(h.len() + 1));
    out.extend_from_slice(&h[start.min(h.len())..]);
    out.push(v);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{Cpu, Gpu, Memory, Network};

    fn counting_sampler(interval: Duration) -> Arc<Sampler> {
        let mut n = 0.0;
        Arc::new(Sampler::with_reader(interval, move || {
            n += 1.0;
            Snapshot {
                cpu: Cpu { usage: n, ..Default::default() },
                gpu: Gpu { usage: -1.0, ..Default::default() },
                memory: Memory { total: 1024, app: n as u64, wired: 2, compressed: 3, ..Default::default() },
                network: Network { down: n * 10.0, up: n * 5.0, ..Default::default() },
                ..Default::default()
            }
        }))
    }

    #[test]
    fn history_retains_newest_samples() {
        let s = counting_sampler(Duration::from_secs(3600));
        for _ in 0..HISTORY_LEN + 4 {
            s.sample();
        }
        let snap = s.latest();
        assert_eq!(snap.cpu.history.len(), LOAD_HISTORY_LEN);
        assert_eq!(snap.gpu.history.len(), LOAD_HISTORY_LEN);
        assert_eq!(snap.memory.history.len(), HISTORY_LEN);
        assert_eq!(snap.network.history.len(), LOAD_HISTORY_LEN);
        assert_eq!(snap.load_history_at.len(), LOAD_HISTORY_LEN);
        assert_eq!(*snap.load_history_at.last().unwrap(), snap.at);
        assert!(snap.load_history_at[0] > 0);
        for (i, usage) in snap.cpu.history.iter().enumerate() {
            assert_eq!(*usage, (i + 2) as f64);
            assert_eq!(snap.gpu.history[i], 0.0);
            let p = snap.network.history[i];
            assert_eq!((p.down, p.up), (usage * 10.0, usage * 5.0));
        }
        for i in 0..HISTORY_LEN {
            assert_eq!(snap.memory.history[i].app, (i + 6) as u64);
        }
        assert_eq!(snap.gpu.usage, -1.0);
        assert_ne!(snap.at, 0);
    }

    #[test]
    fn snapshots_do_not_share_history() {
        let s = counting_sampler(Duration::from_secs(3600));
        let ctx = Context::new();
        let (first, second) = (s.subscribe(&ctx), s.subscribe(&ctx));
        let (mut a, b) = (first.recv().unwrap(), second.recv().unwrap());
        a.cpu.history[0] = 999.0;
        let mut latest = s.latest();
        latest.memory.history[0].app = 888;
        assert_eq!(b, s.latest());
        ctx.cancel();
    }

    #[test]
    fn slow_subscriber_gets_latest_without_blocking_sampling() {
        let s = counting_sampler(Duration::from_secs(3600));
        let ctx = Context::new();
        let sub = s.subscribe(&ctx);
        for _ in 0..5 {
            s.sample();
        }
        let got = sub.recv().unwrap();
        assert_eq!(got.cpu.usage, 6.0);
        assert!(sub.try_recv().is_none());
        ctx.cancel();
    }

    #[test]
    fn run_publishes_and_stops_on_cancellation() {
        let s = counting_sampler(Duration::from_millis(5));
        let ctx = Context::new();
        let sub = s.subscribe(&ctx);
        assert_eq!(sub.recv().unwrap().cpu.usage, 1.0);
        let runner = {
            let (s, ctx) = (s.clone(), ctx.clone());
            std::thread::spawn(move || s.run(&ctx))
        };
        let next = sub.recv().unwrap();
        assert!(next.cpu.usage >= 2.0);
        ctx.cancel();
        runner.join().unwrap();
        while sub.recv().is_some() {}
        let late = s.subscribe(&ctx);
        assert!(late.recv().is_none());
    }

    #[test]
    fn memory_detail_attaches_cloned_history() {
        let mut s = Sampler::with_reader(Duration::from_secs(3600), || Snapshot {
            memory: Memory { total: 1, app: 7, ..Default::default() },
            ..Default::default()
        });
        s.read_detail = Box::new(|| MemoryDetail {
            memory: Memory { total: 10, history: vec![MemPoint::default()], ..Default::default() },
            ..Default::default()
        });
        s.sample();
        let d = s.memory_detail();
        assert_eq!(d.memory.history.len(), 2);
        assert_eq!(d.memory.history[1].app, 7);
    }
}

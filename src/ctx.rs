//! A small cancellation context, the counterpart of Go's context.Context:
//! canceling a parent cancels every child, and waits wake at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Context(Arc<Inner>);

struct Inner {
    done: AtomicBool,
    state: Mutex<State>,
    cv: Condvar,
}

#[derive(Default)]
struct State {
    cancelled: bool,
    children: Vec<Weak<Inner>>,
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Context {
    /// A root context, canceled only by `cancel`.
    pub fn new() -> Self {
        Context(Arc::new(Inner {
            done: AtomicBool::new(false),
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
        }))
    }

    /// A context canceled by `cancel` on it or on any ancestor.
    pub fn child(&self) -> Self {
        let child = Context::new();
        let mut state = self.0.state.lock().unwrap();
        if state.cancelled {
            drop(state);
            child.cancel();
            return child;
        }
        state.children.retain(|c| c.strong_count() > 0);
        state.children.push(Arc::downgrade(&child.0));
        child
    }

    pub fn cancel(&self) {
        let children = {
            let mut state = self.0.state.lock().unwrap();
            if state.cancelled {
                return;
            }
            state.cancelled = true;
            self.0.done.store(true, Ordering::Release);
            std::mem::take(&mut state.children)
        };
        self.0.cv.notify_all();
        for c in children.iter().filter_map(Weak::upgrade) {
            Context(c).cancel();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.done.load(Ordering::Acquire)
    }

    /// Sleeps for `d` or until canceled. Returns true if canceled.
    pub fn sleep(&self, d: Duration) -> bool {
        self.sleep_until(Instant::now() + d)
    }

    /// Sleeps until `deadline` or until canceled. Returns true if canceled.
    pub fn sleep_until(&self, deadline: Instant) -> bool {
        let mut state = self.0.state.lock().unwrap();
        loop {
            if state.cancelled {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self.0.cv.wait_timeout(state, deadline - now).unwrap().0;
        }
    }

    /// Blocks until canceled.
    pub fn wait(&self) {
        let mut state = self.0.state.lock().unwrap();
        while !state.cancelled {
            state = self.0.cv.wait(state).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_propagates_to_children() {
        let root = Context::new();
        let child = root.child();
        let grandchild = child.child();
        assert!(!grandchild.is_cancelled());
        root.cancel();
        assert!(child.is_cancelled() && grandchild.is_cancelled());
        assert!(root.child().is_cancelled());
    }

    #[test]
    fn sleep_wakes_on_cancel() {
        let ctx = Context::new();
        let c = ctx.clone();
        let t = std::thread::spawn(move || c.sleep(Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(20));
        ctx.cancel();
        assert!(t.join().unwrap());
        assert!(!Context::new().sleep(Duration::from_millis(1)));
    }
}

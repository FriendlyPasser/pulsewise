use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::bundle::{bundle, stuck, team, version};
use super::download::stage;
use super::install::{CANCELED, DEFAULT_ADMIN_PROMPT, install, install_as_admin, needs_admin};
use super::relaunch::relaunch;
use super::release::{Release, latest, newer, parse};
use crate::ctx::Context;

/// The interval between automatic update checks. PULSEWISE_UPDATE_EVERY
/// overrides it at run time (Go duration syntax, such as 10m).
pub const EVERY: Duration = Duration::from_secs(6 * 3600);

/// Where an update stands, as the panel shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Not a release: never checks.
    #[default]
    Off,
    /// Not checked yet.
    Idle,
    Checking,
    /// The latest is the one running.
    Current,
    Downloading,
    /// Downloaded: a restart puts it in.
    Ready,
    /// Newer, but this app can't replace itself (stuck).
    Available,
    #[serde(rename = "error")]
    Failed,
}

/// The updater's state, for the panel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub latest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stuck: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub done: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub total: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// Keeps the app at bundle current: asks the feed at start-up and then every
/// few hours (run), downloads a newer release straight away, and leaves it
/// staged for restart, or for quit to put in.
pub struct Updater {
    ctx: Context,
    bundle: String,
    current: String,
    stuck: String,
    admin_prompt: String,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    state: State,
    latest: Option<Release>,
    err: String,
    staged: String,
    done: i64,
    total: i64,
}

impl Updater {
    /// Ties checks and downloads to the application's context. The updater is
    /// Off outside a bundle, or when the app has no version or signing team.
    pub fn new(ctx: &Context, admin_prompt: &str) -> Arc<Updater> {
        let mut u = Updater::bare(ctx, State::Off);
        if !admin_prompt.is_empty() {
            u.admin_prompt = admin_prompt.to_string();
        }
        let b = bundle();
        if b.is_empty() {
            return Arc::new(u);
        }
        let v = version(&b);
        if parse(&v).is_none() || team(ctx, &b).is_empty() {
            return Arc::new(u);
        }
        u.stuck = stuck(&b);
        u.bundle = b;
        u.current = v;
        u.inner.get_mut().unwrap().state = State::Idle;
        Arc::new(u)
    }

    pub(crate) fn bare(ctx: &Context, state: State) -> Updater {
        Updater {
            ctx: ctx.clone(),
            bundle: String::new(),
            current: String::new(),
            stuck: String::new(),
            admin_prompt: DEFAULT_ADMIN_PROMPT.into(),
            inner: Mutex::new(Inner { state, ..Default::default() }),
        }
    }

    /// Checks after five seconds and then every EVERY, until the application's
    /// context is canceled. A Mac's sleep can stall monotonic timers, so the
    /// next check is due by the wall clock, polled each minute: checks missed
    /// during sleep collapse into one within a minute of waking.
    pub fn run(self: &Arc<Self>) {
        let every = std::env::var("PULSEWISE_UPDATE_EVERY")
            .ok()
            .and_then(|v| crate::paths::parse_duration(&v))
            .filter(|d| !d.is_zero())
            .unwrap_or(EVERY);
        self.run_with(Duration::from_secs(5), Duration::from_secs(60), every);
    }

    pub(crate) fn run_with(self: &Arc<Self>, first: Duration, poll: Duration, every: Duration) {
        if self.status().state == State::Off || self.ctx.sleep(first) {
            return;
        }
        let mut due = SystemTime::now();
        loop {
            let now = SystemTime::now();
            if now >= due {
                self.check();
                due = now + every;
            }
            if self.ctx.sleep(poll) {
                return;
            }
        }
    }

    /// Asks the feed now, unless a check or a download is under way, and
    /// downloads what is newer. Returns at once.
    pub fn check(self: &Arc<Self>) {
        {
            let mut i = self.inner.lock().unwrap();
            if matches!(i.state, State::Off | State::Checking | State::Downloading) || self.ctx.is_cancelled() {
                return;
            }
            i.state = State::Checking;
            i.err.clear();
        }
        let me = self.clone();
        std::thread::spawn(move || me.check_now());
    }

    fn check_now(self: &Arc<Self>) {
        let ctx = self.ctx.child();
        let timeout = {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                ctx.sleep(Duration::from_secs(600));
                ctx.cancel();
            })
        };
        self.check_with(&ctx);
        ctx.cancel();
        let _ = timeout.join();
    }

    fn check_with(&self, ctx: &Context) {
        let rel = latest(ctx);
        let mut i = self.inner.lock().unwrap();
        let rel = match rel {
            Err(_) if !i.staged.is_empty() => {
                i.state = State::Ready; // what was downloaded is still there to put in
                return;
            }
            Err(e) => {
                i.state = State::Failed;
                i.err = e;
                return;
            }
            Ok(r) => r,
        };
        if !newer(&rel.version, &self.current) {
            i.state = State::Current;
            i.latest = Some(rel);
            return;
        }
        if !i.staged.is_empty()
            && !newer(&rel.version, &i.latest.as_ref().map(|l| l.version.clone()).unwrap_or_default())
        {
            i.state = State::Ready;
            return;
        }
        if !self.stuck.is_empty() {
            i.state = State::Available;
            i.latest = Some(rel);
            return;
        }
        i.latest = Some(rel.clone());
        i.staged.clear();
        i.done = 0;
        i.total = 0;
        i.state = State::Downloading;
        drop(i);
        let progress = |done: i64, total: i64| {
            let mut i = self.inner.lock().unwrap();
            i.done = done;
            i.total = total;
        };
        let staged = stage(ctx, &rel, &self.bundle, Some(&progress));
        let mut i = self.inner.lock().unwrap();
        match staged {
            Err(e) => {
                eprintln!("pulsewise: update: {e}");
                i.state = State::Failed;
                i.err = e;
            }
            Ok(s) => {
                i.state = State::Ready;
                i.staged = s;
            }
        }
    }

    /// Where the updater stands.
    pub fn status(&self) -> Status {
        let i = self.inner.lock().unwrap();
        let mut s = Status {
            state: i.state,
            current: self.current.clone(),
            stuck: self.stuck.clone(),
            error: i.err.clone(),
            done: i.done,
            total: i.total,
            ..Default::default()
        };
        if let Some(l) = &i.latest {
            s.latest = l.version.clone();
            s.notes = l.notes.clone();
            s.url = l.url.clone();
        }
        s
    }

    /// Puts the staged version in; ask lets it put up the password prompt.
    /// A failure keeps the stage, for another try.
    fn install(&self, ask: bool) -> Result<(), String> {
        let mut i = self.inner.lock().unwrap();
        if i.staged.is_empty() {
            return Err("no update is ready".into());
        }
        let result = match install(&i.staged, &self.bundle) {
            Ok(()) => Ok(()),
            Err(e) if ask && needs_admin(&e) => install_as_admin(&i.staged, &self.bundle, &self.admin_prompt),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = &result {
            if e != CANCELED {
                eprintln!("pulsewise: update: {e}");
                i.err = e.clone();
            }
            return result;
        }
        i.staged.clear();
        i.state = State::Current;
        Ok(())
    }

    /// Puts the staged version in and has it opened once this process has
    /// exited; the caller quits next. When it can't, it says why and the app
    /// runs on.
    pub fn restart(&self) -> Result<(), String> {
        self.install(true)?;
        relaunch(&self.bundle).map_err(|e| e.to_string())
    }

    /// Puts a staged version in on the way out, without the password prompt,
    /// so the next launch is the new one.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn quitting(&self) {
        let ready = !self.inner.lock().unwrap().staged.is_empty();
        if ready {
            let _ = self.install(false);
        }
    }

    /// Opens the latest release's page, for an app that can't replace itself.
    pub fn open_page(&self) -> Result<(), String> {
        let url = self.inner.lock().unwrap().latest.as_ref().map(|l| l.url.clone()).unwrap_or_default();
        // The feed's word: open is only given a web page.
        if !url.starts_with("https://") {
            return Err("no release page".into());
        }
        std::process::Command::new("open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    pub(crate) fn admin_prompt(&self) -> &str {
        &self.admin_prompt
    }

    #[cfg(test)]
    pub(crate) fn set_current(&mut self, v: &str) {
        self.current = v.into();
    }

    #[cfg(test)]
    pub(crate) fn set_latest(&self, r: Release) {
        self.inner.lock().unwrap().latest = Some(r);
    }
}

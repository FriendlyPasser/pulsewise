//! Keeps Pulsewise current: a feed (latest.json, written by the release
//! script next to each release's zip) names the newest version and its zip
//! with the zip's SHA-256. A newer one is downloaded, checked against that
//! hash, unpacked beside the installed bundle, and accepted only if it is
//! signed by the same team as the app already installed. Restarting swaps it
//! in (two renames) and opens it once this process has exited; quitting swaps
//! it in too.
//!
//! Only a release updates itself: an app run from its bundle, with a version
//! in its Info.plist and a team in its signature. `cargo run` and the -web
//! mode have neither and never ask the feed.

mod bundle;
mod download;
mod install;
mod relaunch;
mod release;
mod updater;

#[allow(unused_imports)]
pub use bundle::version;
#[allow(unused_imports)]
pub use release::{Asset, Release, latest};
pub use updater::{State, Status, Updater};

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::ctx::Context;

/// Runs cmd to completion and returns its exit success and combined output,
/// killing it if ctx is canceled first (Go's exec.CommandContext).
pub(crate) fn combined_output(ctx: &Context, cmd: &mut Command) -> std::io::Result<(bool, String)> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let stdout = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if ctx.is_cancelled() {
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut bytes = stdout.join().unwrap_or_default();
    bytes.extend(reader.join().unwrap_or_default());
    Ok((status.success(), String::from_utf8_lossy(&bytes).into_owned()))
}

/// Puts the command in a session of its own, like Go's Setsid.
pub(crate) fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The value of `<key>KEY</key> <string>VALUE</string>` in an Info.plist.
pub(crate) fn plist_string(plist: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let mut from = 0;
    while let Some(i) = plist[from..].find(&needle) {
        let rest = plist[from + i + needle.len()..].trim_start();
        from += i + needle.len();
        let Some(rest) = rest.strip_prefix("<string>") else { continue };
        let Some(end) = rest.find('<') else { continue };
        if end > 0 && rest[end..].starts_with("</string>") {
            return Some(rest[..end].to_string());
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use super::*;

    pub(crate) fn temp_dir() -> String {
        use std::sync::atomic::AtomicU64;
        static N: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().canonicalize().unwrap();
        let p = base.join(format!("pulsewise-update-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    pub(crate) fn fake_app(dir: &str, version: &str) -> String {
        let app = format!("{dir}/Pulsewise.app");
        std::fs::create_dir_all(format!("{app}/Contents/MacOS")).unwrap();
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\t<key>CFBundleExecutable</key>\n\t<string>pulsewise</string>\n\t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n</dict></plist>\n"
        );
        std::fs::write(format!("{app}/Contents/Info.plist"), plist).unwrap();
        std::fs::write(format!("{app}/Contents/MacOS/pulsewise"), "#!/bin/sh\n").unwrap();
        app
    }

    /// A local HTTP server answering each request with handler's (status, body).
    fn serve(handler: impl Fn(&str) -> (u16, Vec<u8>) + Send + 'static) -> String {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        std::thread::spawn(move || {
            for req in server.incoming_requests() {
                let (status, body) = handler(req.url());
                let _ = req.respond(tiny_http::Response::from_data(body).with_status_code(status));
            }
        });
        format!("http://{addr}")
    }

    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_feed<T>(url: &str, f: impl FnOnce() -> T) -> T {
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: tests that touch the environment hold ENV.
        unsafe { std::env::set_var("PULSEWISE_UPDATE_FEED", url) };
        let out = f();
        unsafe { std::env::remove_var("PULSEWISE_UPDATE_FEED") };
        out
    }

    #[test]
    fn version_and_executable() {
        let app = fake_app(&temp_dir(), "0.3.1");
        assert_eq!(version(&app), "0.3.1");
        assert_eq!(relaunch::executable_of(&app), "pulsewise");
        assert_eq!(version(&temp_dir()), "");
    }

    #[test]
    fn latest_release() {
        let base = serve(|path| {
            match path {
            "/latest.json" => (200, br#"{"version":"0.2.0","notes":"n","url":"https://x/r","zip":{"url":"https://x/z.zip","size":5,"sha256":"ab"}}"#.to_vec()),
            "/bad.json" => (200, br#"{"version":"next"}"#.to_vec()),
            _ => (404, b"404 page not found\n".to_vec()),
        }
        });
        let ctx = Context::new();
        let r = with_feed(&format!("{base}/latest.json"), || latest(&ctx)).unwrap();
        assert_eq!((r.version.as_str(), r.zip.sha256.as_str(), r.zip.size), ("0.2.0", "ab", 5));
        for path in ["/bad.json", "/missing.json"] {
            assert!(with_feed(&format!("{base}{path}"), || latest(&ctx)).is_err(), "{path}");
        }
    }

    #[test]
    fn download_checks_hash() {
        use sha2::Digest;
        let body = b"the new app".to_vec();
        let served = body.clone();
        let base = serve(move |_| (200, served.clone()));
        let good = hex::encode(sha2::Sha256::digest(&body));
        let path = format!("{}/update.zip", temp_dir());
        let ctx = Context::new();
        let seen = std::sync::Mutex::new((0i64, 0i64));
        let record = |d: i64, n: i64| *seen.lock().unwrap() = (d, n);
        let asset = Asset { url: format!("{base}/z.zip"), sha256: good.to_uppercase(), size: 0 };
        download::download(&ctx, &asset, &path, Some(&record)).unwrap();
        assert_eq!(*seen.lock().unwrap(), (body.len() as i64, body.len() as i64));
        let wrong = Asset { sha256: "0".repeat(64), ..asset.clone() };
        let err = download::fetch(&ctx, &wrong, &path, None).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        assert!(!std::path::Path::new(&path).exists(), "a download that failed its hash was kept");
        assert!(download::download(&ctx, &Asset { url: base, ..Default::default() }, &path, None).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn same_signer_refuses_no_team() {
        let dir = temp_dir();
        let (a, b) = (fake_app(&format!("{dir}/a"), "0.1.0"), fake_app(&format!("{dir}/b"), "0.2.0"));
        for app in [&a, &b] {
            let ok = Command::new("codesign").args(["--force", "--sign", "-", app]).status().is_ok_and(|s| s.success());
            if !ok {
                return;
            }
        }
        // Two ad hoc signatures match in having no team, which proves nothing.
        assert!(bundle::same_signer(&Context::new(), &a, &b).is_err());
    }

    #[test]
    fn updater_off_outside_bundle() {
        let u = Updater::new(&Context::new(), "");
        assert_eq!(u.status().state, State::Off);
        assert_eq!(u.admin_prompt(), install::DEFAULT_ADMIN_PROMPT);
        u.check();
        u.run();
        assert_eq!(u.status().state, State::Off);
        assert_eq!(Updater::new(&Context::new(), "Pulsewise 正在更新。").admin_prompt(), "Pulsewise 正在更新。");
    }

    #[test]
    fn open_page_only_web() {
        let u = Updater::bare(&Context::new(), State::Idle);
        u.set_latest(Release { url: "file:///Applications/Calculator.app".into(), ..Default::default() });
        assert!(u.open_page().is_err());
    }

    #[test]
    fn status_json() {
        assert_eq!(serde_json::to_string(&Status::default()).unwrap(), r#"{"state":"off"}"#);
        let s = Status { state: State::Failed, error: "x".into(), done: 1, ..Default::default() };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"state":"error","error":"x","done":1}"#);
    }

    fn counting_feed() -> (String, Arc<AtomicU32>) {
        let checks = Arc::new(AtomicU32::new(0));
        let c = checks.clone();
        let base = serve(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            (200, br#"{"version":"0.1.0"}"#.to_vec())
        });
        (base, checks)
    }

    #[test]
    fn automatic_checks_every_interval() {
        let (base, checks) = counting_feed();
        with_feed(&base, || {
            let ctx = Context::new();
            let mut u = Updater::bare(&ctx, State::Idle);
            u.set_current("0.1.0");
            let u = Arc::new(u);
            let runner = {
                let u = u.clone();
                std::thread::spawn(move || {
                    u.run_with(Duration::from_millis(100), Duration::from_millis(20), Duration::from_millis(400))
                })
            };
            std::thread::sleep(Duration::from_millis(60));
            assert_eq!(checks.load(Ordering::SeqCst), 0);
            std::thread::sleep(Duration::from_millis(140));
            assert_eq!(checks.load(Ordering::SeqCst), 1);
            std::thread::sleep(Duration::from_millis(400));
            assert_eq!(checks.load(Ordering::SeqCst), 2);
            ctx.cancel();
            runner.join().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(checks.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn run_stops_before_initial_check() {
        let ctx = Context::new();
        let u = Arc::new(Updater::bare(&ctx, State::Idle));
        let runner = {
            let u = u.clone();
            std::thread::spawn(move || u.run())
        };
        ctx.cancel();
        runner.join().unwrap();
        u.check();
        assert_eq!(u.status().state, State::Idle, "a check started after shutdown");
    }

    #[test]
    fn application_shutdown_cancels_feed_request() {
        let base = serve(|_| {
            std::thread::sleep(Duration::from_secs(5));
            (200, Vec::new())
        });
        with_feed(&base, || {
            let ctx = Context::new();
            let mut u = Updater::bare(&ctx, State::Idle);
            u.set_current("0.1.0");
            let u = Arc::new(u);
            u.check();
            std::thread::sleep(Duration::from_millis(100));
            ctx.cancel();
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while std::time::Instant::now() < deadline {
                let s = u.status();
                if s.state == State::Failed {
                    assert!(s.error.contains("context canceled"), "{}", s.error);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the canceled check did not finish");
        });
    }
}

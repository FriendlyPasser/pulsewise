use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use ureq::tls::{TlsConfig, TlsProvider};

use crate::ctx::Context;

/// Where the newest release is described. A build can bake another in with
/// PULSEWISE_FEED_URL at compile time; PULSEWISE_UPDATE_FEED points it
/// elsewhere at run time, for trying an update against a local server.
const FEED_URL: &str = match option_env!("PULSEWISE_FEED_URL") {
    Some(u) => u,
    None => "https://github.com/FriendlyPasser/pulsewise/releases/latest/download/latest.json",
};

/// The feed's URL.
pub fn feed() -> String {
    match std::env::var("PULSEWISE_UPDATE_FEED") {
        Ok(f) if !f.is_empty() => f,
        _ => FEED_URL.to_string(),
    }
}

/// One published version, as latest.json describes it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Release {
    /// "0.2.0", no v
    pub version: String,
    pub notes: String,
    /// The release page.
    pub url: String,
    pub zip: Asset,
}

/// A downloadable file of a release.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Asset {
    pub url: String,
    pub size: i64,
    pub sha256: String,
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // ureq defaults to Rustls even when only native-tls is compiled in.
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .user_agent("pulsewise")
        .build()
        .into()
}

pub(crate) fn status_text(code: ureq::http::StatusCode) -> String {
    format!("{} {}", code.as_u16(), code.canonical_reason().unwrap_or(""))
}

/// Runs a blocking request on its own thread and gives up when ctx is
/// canceled, as Go's request contexts do.
pub(crate) fn cancellable<T: Send + 'static>(
    ctx: &Context,
    url: &str,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    loop {
        if ctx.is_cancelled() {
            return Err(format!("Get \"{url}\": context canceled"));
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(r) => return r,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return Err(format!("Get \"{url}\": request failed")),
        }
    }
}

/// Asks the feed for the newest release.
pub fn latest(ctx: &Context) -> Result<Release, String> {
    let url = feed();
    let u = url.clone();
    let body = cancellable(ctx, &url, move || {
        let mut res = agent().get(&u).call().map_err(|e| format!("Get \"{u}\": {e}"))?;
        if res.status() != 200 {
            return Err(format!("update feed: {}", status_text(res.status())));
        }
        let mut body = Vec::new();
        res.body_mut().as_reader().take(1 << 20).read_to_end(&mut body).map_err(|e| format!("update feed: {e}"))?;
        Ok(body)
    })?;
    let r: Release = serde_json::Deserializer::from_slice(&body)
        .into_iter::<Release>()
        .next()
        .unwrap_or_else(|| Err(serde::de::Error::custom("EOF")))
        .map_err(|e| format!("update feed: {e}"))?;
    if parse(&r.version).is_none() {
        return Err(format!("update feed: bad version {:?}", r.version));
    }
    Ok(r)
}

/// Whether version a comes after b. Versions are the release script's: one
/// to three numbers, a leading v allowed.
pub fn newer(a: &str, b: &str) -> bool {
    match (parse(a), parse(b)) {
        (Some(x), Some(y)) => x > y,
        _ => false,
    }
}

pub(crate) fn parse(v: &str) -> Option<[u64; 3]> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let parts: Vec<&str> = v.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut n = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        let digits = p.strip_prefix('+').unwrap_or(p);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        n[i] = digits.parse().ok()?;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_updates_use_the_compiled_tls_provider() {
        assert_eq!(agent().config().tls_config().provider(), TlsProvider::NativeTls);
    }

    #[test]
    fn newer_versions() {
        for (a, b, want) in [
            ("0.1.2", "0.1.1", true),
            ("0.2", "0.1.9", true),
            ("v1.0.0", "0.9.9", true),
            ("0.1.10", "0.1.9", true),
            ("0.1.1", "0.1.1", false),
            ("0.1", "0.1.0", false),
            ("0.1.0", "0.1.1", false),
            ("dev", "0.1.0", false),
            ("0.1.1-3-gabc", "0.1.0", false),
            ("1.2.3.4", "0.1.0", false),
        ] {
            assert_eq!(newer(a, b), want, "{a} {b}");
        }
    }
}

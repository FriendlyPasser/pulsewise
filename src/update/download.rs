use std::fs;
use std::io::{Read, Write};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::bundle::{same_signer, stage_dir};
use super::combined_output;
use super::release::{Asset, Release, agent, cancellable, status_text};
use crate::ctx::Context;
use crate::paths;

/// Downloads rel's zip, checks it, and unpacks it beside bundle, ready for
/// install. Returns the unpacked app. progress, when set, is told the bytes
/// so far and the total (0 while unknown).
pub(crate) fn stage(
    ctx: &Context,
    rel: &Release,
    bundle: &str,
    progress: Option<&(dyn Fn(i64, i64) + Sync)>,
) -> Result<String, String> {
    let dir = stage_dir(bundle);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| paths::os_error("mkdir", &dir, &e))?;
    let zip = paths::join(&[&dir, "update.zip"]);
    if let Err(e) = download(ctx, &rel.zip, &zip, progress) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    let out = paths::join(&[&dir, "app"]);
    match combined_output(ctx, Command::new("ditto").args(["-x", "-k", &zip, &out])) {
        Ok((true, _)) => {}
        Ok((false, b)) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(format!("unzip: exit status 1: {b}"));
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(format!("unzip: {e}: "));
        }
    }
    let _ = fs::remove_file(&zip);
    let app = paths::join(&[&out, &paths::base(bundle)]);
    if let Err(e) = same_signer(ctx, bundle, &app) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(app)
}

/// Fetches a to path and checks its hash. A connection that drops part way
/// gets two more tries.
pub(crate) fn download(
    ctx: &Context,
    a: &Asset,
    path: &str,
    progress: Option<&(dyn Fn(i64, i64) + Sync)>,
) -> Result<(), String> {
    if a.url.is_empty() {
        return Err("the release names no zip".into());
    }
    if a.sha256.is_empty() {
        return Err("the release lists no checksum for its zip".into());
    }
    let mut err = String::new();
    for attempt in 0..3u64 {
        if attempt > 0 && ctx.sleep(Duration::from_secs(attempt * 2)) {
            return Err(err);
        }
        match fetch(ctx, a, path, progress) {
            Ok(()) => return Ok(()),
            Err(e) => err = e,
        }
        if ctx.is_cancelled() {
            break;
        }
    }
    Err(err)
}

pub(crate) fn fetch(
    ctx: &Context,
    a: &Asset,
    path: &str,
    progress: Option<&(dyn Fn(i64, i64) + Sync)>,
) -> Result<(), String> {
    let url = a.url.clone();
    let res = cancellable(ctx, &a.url, move || agent().get(&url).call().map_err(|e| format!("Get \"{url}\": {e}")))?;
    let base = paths::base(&a.url);
    if res.status() != 200 {
        return Err(format!("download {base}: {}", status_text(res.status())));
    }
    let length = res.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<i64>().ok()).unwrap_or(-1);
    let total = if length <= 0 { a.size } else { length }.max(0);
    let mut file = fs::File::create(path).map_err(|e| paths::os_error("open", path, &e))?;
    let mut hash = Sha256::new();
    let result = (|| {
        let mut body = res.into_body();
        let mut reader = body.as_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0i64;
        if let Some(p) = progress {
            p(0, total);
        }
        loop {
            if ctx.is_cancelled() {
                return Err(format!("Get \"{}\": context canceled", a.url));
            }
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            done += n as i64;
            if let Some(p) = progress {
                p(done, total);
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| paths::os_error("write", path, &e))?;
        }
        file.flush().map_err(|e| e.to_string())?;
        if !hex::encode(hash.finalize()).eq_ignore_ascii_case(&a.sha256) {
            return Err(format!("{base} does not match its checksum"));
        }
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

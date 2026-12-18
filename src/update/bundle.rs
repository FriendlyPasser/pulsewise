use std::fs;
use std::process::Command;

use super::{combined_output, plist_string};
use crate::ctx::Context;
use crate::paths;

/// The .app the running binary lives in, or "" when it is not in one.
pub fn bundle() -> String {
    std::env::current_exe().and_then(fs::canonicalize).map(|exe| bundle_of(&exe.to_string_lossy())).unwrap_or_default()
}

/// The .app of …/Name.app/Contents/MacOS/exe, or "".
pub(crate) fn bundle_of(exe: &str) -> String {
    let macos = paths::dir(exe);
    let app = paths::dir(&paths::dir(&macos));
    if paths::base(&macos) != "MacOS" || paths::ext(&app) != ".app" {
        return String::new();
    }
    app
}

/// The version in bundle's Info.plist, or "".
pub fn version(bundle: &str) -> String {
    fs::read_to_string(paths::join(&[bundle, "Contents", "Info.plist"]))
        .ok()
        .and_then(|p| plist_string(&p, "CFBundleShortVersionString"))
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Why the app at bundle can't be replaced where it is, or "" when it can:
/// run from its disk image, or moved aside by macOS (App Translocation)
/// because it was opened before being moved out of Downloads.
pub fn stuck(bundle: &str) -> String {
    if bundle.contains("/AppTranslocation/") {
        return "translocated".into();
    }
    if read_only(bundle) {
        return "read-only".into();
    }
    String::new()
}

/// Whether path is on a read-only volume, as a mounted disk image is.
fn read_only(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else { return false };
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: st has room for a statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: filled by statvfs.
    let st = unsafe { st.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    let ro = st.f_flag as u64 & libc::ST_RDONLY as u64 != 0; // MNT_RDONLY
    ro
}

/// Where an update is unpacked: beside the bundle, so putting it in is a
/// rename on one volume. Where that folder isn't Pulsewise's to write, the
/// user's cache, to be moved in with the administrator's password.
pub(crate) fn stage_dir(bundle: &str) -> String {
    let parent = paths::dir(bundle);
    if writable(&parent) {
        return paths::join(&[&parent, ".pulsewise-update"]);
    }
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => paths::join(&[&home, "Library", "Caches", "Pulsewise", "update"]),
        _ => paths::join(&[&std::env::temp_dir().to_string_lossy(), "pulsewise-update"]),
    }
}

fn writable(dir: &str) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let probe = format!("{dir}/.pulsewise-update-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Accepts app only if its signature is intact and made by the team that
/// signed bundle. A bundle with no team (ad hoc, or unsigned) accepts
/// nothing: anyone can make an ad hoc signature.
pub(crate) fn same_signer(ctx: &Context, bundle: &str, app: &str) -> Result<(), String> {
    let (ok, out) = combined_output(ctx, Command::new("codesign").args(["--verify", "--deep", "--strict", app]))
        .unwrap_or((false, String::new()));
    if !ok {
        return Err(format!("the downloaded app's signature is broken: {}", out.trim()));
    }
    let (want, got) = (team(ctx, bundle), team(ctx, app));
    if want.is_empty() {
        return Err("the installed app has no signing team to check the download against".into());
    }
    if want != got {
        return Err(format!("the downloaded app is signed by {got:?}, not {want:?}"));
    }
    Ok(())
}

/// The TeamIdentifier of app's signature, or "".
pub fn team(ctx: &Context, app: &str) -> String {
    combined_output(ctx, Command::new("codesign").args(["-dv", app])).map(|(_, out)| team_of(&out)).unwrap_or_default()
}

pub(crate) fn team_of(codesign_out: &str) -> String {
    for l in codesign_out.split('\n') {
        if let Some(v) = l.trim().strip_prefix("TeamIdentifier=") {
            if v != "not set" {
                return v.to_string();
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_paths() {
        assert_eq!(bundle_of("/Applications/Pulsewise.app/Contents/MacOS/pulsewise"), "/Applications/Pulsewise.app");
        for exe in ["/usr/local/bin/pulsewise", "/tmp/go-build/exe/pulsewise", "/x/MacOS/pulsewise"] {
            assert_eq!(bundle_of(exe), "", "{exe}");
        }
    }

    #[test]
    fn stuck_reasons() {
        assert_eq!(stuck("/private/var/folders/x/AppTranslocation/ABC/d/Pulsewise.app"), "translocated");
        assert_eq!(stuck(&std::env::temp_dir().to_string_lossy()), "");
    }

    #[test]
    fn team_identifier() {
        assert_eq!(
            team_of("Executable=/x\nIdentifier=io.github.friendlypasser.pulsewise\nTeamIdentifier=AB12CD34EF\n"),
            "AB12CD34EF"
        );
        assert_eq!(team_of("Signature=adhoc\nTeamIdentifier=not set\n"), "");
    }
}

use std::fs;
use std::io;
use std::process::Command;

use super::shell_quote;
use crate::paths;

/// Swaps the staged app in for bundle: the bundle moved aside, the new one
/// renamed into its place, the old one removed. The running copy keeps going
/// until it exits. Where the folder isn't Pulsewise's to change the error is a
/// permission one (needs_admin), and install_as_admin can do it instead.
pub fn install(staged: &str, bundle: &str) -> io::Result<()> {
    let old = paths::join(&[&paths::dir(staged), "old.app"]);
    let _ = fs::remove_dir_all(&old);
    fs::rename(bundle, &old)?;
    if let Err(e) = fs::rename(staged, bundle) {
        let _ = fs::rename(&old, bundle); // put it back
        return Err(e);
    }
    let _ = fs::remove_dir_all(paths::dir(&paths::dir(staged))); // the stage dir, old.app with it
    Ok(())
}

/// Whether err is a swap the user may not make: a folder that is root's, or a
/// stage on another volume than the bundle.
pub fn needs_admin(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::PermissionDenied
        || err.raw_os_error() == Some(libc::EXDEV)
        || err.raw_os_error() == Some(libc::EPERM)
}

pub(crate) const DEFAULT_ADMIN_PROMPT: &str = "Pulsewise is updating.";

/// The password prompt was dismissed.
pub(crate) const CANCELED: &str = "canceled";

/// install with the administrator's password, asked for by the system.
pub fn install_as_admin(staged: &str, bundle: &str, prompt: &str) -> Result<(), String> {
    let prompt = if prompt.is_empty() { DEFAULT_ADMIN_PROMPT } else { prompt };
    let old = paths::join(&[&paths::dir(staged), "old.app"]);
    as_admin(&swap_script(staged, bundle, &old), prompt)?;
    let _ = fs::remove_dir_all(paths::dir(&paths::dir(staged)));
    Ok(())
}

pub(crate) fn swap_script(staged: &str, bundle: &str, old: &str) -> String {
    let (s, b, o) = (shell_quote(staged), shell_quote(bundle), shell_quote(old));
    format!("rm -rf {o} && mv {b} {o} && if mv {s} {b}; then rm -rf {o}; else mv {o} {b}; exit 1; fi")
}

/// Runs a shell script as root, after the system's password prompt.
fn as_admin(script: &str, prompt: &str) -> Result<(), String> {
    let source = format!(
        "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
        apple_string(script),
        apple_string(prompt)
    );
    let out = Command::new("osascript").args(["-e", &source]).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    if text.contains("(-128)") {
        return Err(CANCELED.into());
    }
    let msg = text.trim();
    Err(if msg.is_empty() { format!("exit status {}", out.status.code().unwrap_or(-1)) } else { msg.to_string() })
}

fn apple_string(s: &str) -> String {
    s.replace('\\', r"\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::super::tests::fake_app;
    use super::super::version;
    use super::*;

    #[test]
    fn install_swaps_bundle() {
        let dir = super::super::tests::temp_dir();
        let bundle = fake_app(&dir, "0.1.0");
        let staged = fake_app(&format!("{dir}/.pulsewise-update/app"), "0.2.0");
        install(&staged, &bundle).unwrap();
        assert_eq!(version(&bundle), "0.2.0");
        assert!(!std::path::Path::new(&format!("{dir}/.pulsewise-update")).exists(), "the stage was left behind");
    }

    #[test]
    fn install_puts_back_on_failure() {
        let dir = super::super::tests::temp_dir();
        let bundle = fake_app(&dir, "0.1.0");
        let missing = format!("{dir}/.pulsewise-update/app/Pulsewise.app");
        fs::create_dir_all(paths::dir(&missing)).unwrap();
        assert!(install(&missing, &bundle).is_err());
        assert_eq!(version(&bundle), "0.1.0", "the old app wasn't put back");
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(apple_string(r#"a"b\c"#), r#"a\"b\\c"#);
        assert!(swap_script("/s", "/b", "/o").starts_with("rm -rf '/o' && mv '/b' '/o'"));
    }
}

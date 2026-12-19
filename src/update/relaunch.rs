use std::fs;
use std::process::{Command, Stdio};

use super::{detach, plist_string, shell_quote};
use crate::paths;

/// The pauses, in seconds, between tries of the relaunch's open. Just after a
/// process exits LaunchServices can still hold it as running, and open fails
/// (-600); with the screen locked it can go on refusing, so after the last
/// try the bundle's executable is run straight.
const OPEN_WAITS: &[&str] = &["0.5", "1", "1", "2", "2", "3", "4"];

/// Opens bundle again once this process has exited. Call it, then quit.
pub(crate) fn relaunch(bundle: &str) -> std::io::Result<()> {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", &relaunch_script(std::process::id(), bundle, OPEN_WAITS)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A session of its own: launchd ends the process group of a job whose
    // process exits, which would take this shell with it.
    detach(&mut cmd);
    cmd.spawn().map(|_| ())
}

/// Waits for pid to exit, then opens bundle as a new instance (-n: without it
/// open may send a reopen event to the process that just went), tried again
/// while it fails, and at last runs the bundle's executable by its path.
pub(crate) fn relaunch_script(pid: u32, bundle: &str, waits: &[&str]) -> String {
    let exe = paths::join(&[bundle, "Contents", "MacOS", &executable_of(bundle)]);
    let open = format!("open -n {}", shell_quote(bundle));
    format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.2; done; for w in {}; do {open} && exit 0; sleep $w; done; {open} && exit 0; exec {} </dev/null >/dev/null 2>&1",
        waits.join(" "),
        shell_quote(&exe)
    )
}

/// The program bundle's Info.plist names, else pulsewise.
pub(crate) fn executable_of(bundle: &str) -> String {
    fs::read_to_string(paths::join(&[bundle, "Contents", "Info.plist"]))
        .ok()
        .and_then(|p| plist_string(&p, "CFBundleExecutable"))
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && !n.contains('/'))
        .unwrap_or_else(|| "pulsewise".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script() {
        let s = relaunch_script(42, "/Applications/Pulse wise.app", &["0.5", "1"]);
        for want in [
            "while kill -0 42",
            "for w in 0.5 1; do open -n '/Applications/Pulse wise.app' && exit 0; sleep $w; done",
            "exec '/Applications/Pulse wise.app/Contents/MacOS/pulsewise'",
        ] {
            assert!(s.contains(want), "no {want:?} in\n{s}");
        }
    }

    #[test]
    fn script_runs() {
        // A stand-in bundle whose open fails and whose executable writes a
        // file: the script falls back to it once the pid is gone.
        let dir = super::super::tests::temp_dir();
        let app = format!("{dir}/Nothing.app");
        let mark = format!("{dir}/ran");
        let exe = format!("{app}/Contents/MacOS/pulsewise");
        fs::create_dir_all(paths::dir(&exe)).unwrap();
        fs::write(&exe, format!("#!/bin/sh\ntouch {}\n", shell_quote(&mark))).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let mut gone = Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let bin = format!("{dir}/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(format!("{bin}/open"), "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(format!("{bin}/open"), fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new("/bin/sh")
            .args(["-c", &relaunch_script(pid, &app, &["0"])])
            .env("PATH", format!("{bin}:/usr/bin:/bin"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if std::path::Path::new(&mark).exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the bundle's executable was never run");
    }
}

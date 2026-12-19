//! Hosts the native menu bar, panel window, and application lifecycle.
//!
//! The platform-neutral parts (tray presentation, preferences, login item
//! logic) are here so they are tested everywhere; `native` drives AppKit.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod loginitem;
mod messages;
mod preferences;
mod trayicon;

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub use native::run;

use preferences::{TRAY_OPTIONS, TrayMetrics};

pub const PANEL_WIDTH: f64 = 340.0;
pub const DETAIL_WINDOW_NAME: &str = "details";

/// A tray metric's menu checkbox.
pub trait MetricItem {
    fn set_checked(&mut self, checked: bool);
    fn set_enabled(&mut self, enabled: bool);
}

/// Checks the selected metrics and disables the last one left, so the
/// menu bar entry never disappears.
pub fn sync_tray_menu<I: MetricItem>(items: &mut [I], selected: TrayMetrics) {
    for (option, item) in TRAY_OPTIONS.iter().zip(items) {
        item.set_checked(selected.has(option.metric));
        item.set_enabled(selected != option.metric);
    }
}

/// The folder a scan dialog opens in, or "" when the path names none.
pub fn resolve_existing_dir(raw: &str) -> String {
    crate::stats::resolve_scan_root(raw, "", "").unwrap_or_default()
}

/// Finder and the Trash take only absolute paths free of NULs.
pub fn check_path(path: &str) -> Result<(), String> {
    if !crate::paths::is_abs(path) || path.contains('\0') {
        return Err("invalid path".into());
    }
    Ok(())
}

pub fn reveal_in_finder(path: &str) -> Result<(), String> {
    check_path(path)?;
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()
        .map_err(|e| format!("fork/exec /usr/bin/open: {}", crate::paths::errno_text(&e)))?;
    if status.success() {
        return Ok(());
    }
    Err(match status.code() {
        Some(code) => format!("exit status {code}"),
        None => "signal: killed".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::preferences::*;
    use super::*;

    #[derive(Default)]
    struct Item {
        checked: bool,
        enabled: bool,
    }

    impl MetricItem for Item {
        fn set_checked(&mut self, checked: bool) {
            self.checked = checked;
        }
        fn set_enabled(&mut self, enabled: bool) {
            self.enabled = enabled;
        }
    }

    #[test]
    fn tray_menu_reflects_selection_and_protects_last_item() {
        let mut items: Vec<Item> = (0..4).map(|_| Item::default()).collect();
        for bits in 1..=ALL_TRAY_METRICS.0 {
            let selected = TrayMetrics(bits);
            sync_tray_menu(&mut items, selected);
            for (option, item) in TRAY_OPTIONS.iter().zip(&items) {
                assert_eq!(item.checked, selected.has(option.metric));
                assert_eq!(item.enabled, selected != option.metric);
            }
        }
    }

    #[test]
    fn existing_dir() {
        let dir = std::env::temp_dir().join(format!("pulsewise-gui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = crate::paths::clean(&dir.to_string_lossy());
        let file = crate::paths::join(&[&dir, "file.txt"]);
        std::fs::write(&file, "x").unwrap();
        assert_eq!(resolve_existing_dir(&dir), dir);
        assert_eq!(resolve_existing_dir(&file), "");
        assert_eq!(resolve_existing_dir("relative/path"), "");
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                assert_eq!(resolve_existing_dir("~"), crate::paths::clean(&home));
            }
        }
    }

    #[test]
    fn paths_for_finder() {
        assert!(check_path("/tmp").is_ok());
        assert!(check_path("tmp").is_err());
        assert!(check_path("/tmp/\0x").is_err());
    }
}

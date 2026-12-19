//! Which metrics the menu bar icon shows, and where that choice is kept.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::panel::Locale;
use crate::paths;
use crate::stats::Snapshot;

use super::messages::messages_for_locale;

/// A set of tray metrics, one bit each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayMetrics(pub u8);

pub const SHOW_CPU: TrayMetrics = TrayMetrics(1);
pub const SHOW_GPU: TrayMetrics = TrayMetrics(2);
pub const SHOW_MEMORY: TrayMetrics = TrayMetrics(4);
pub const SHOW_DISK: TrayMetrics = TrayMetrics(8);
pub const DEFAULT_TRAY_METRICS: TrayMetrics = TrayMetrics(1 | 2 | 4);
#[cfg(test)]
pub const ALL_TRAY_METRICS: TrayMetrics = TrayMetrics(15);

impl TrayMetrics {
    pub fn has(self, metric: TrayMetrics) -> bool {
        self.0 & metric.0 != 0
    }

    pub fn toggle(self, metric: TrayMetrics) -> TrayMetrics {
        let next = self.0 ^ metric.0;
        if next != 0 { TrayMetrics(next) } else { self } // Keep the menu bar entry visible and useful.
    }
}

pub struct TrayOption {
    pub metric: TrayMetrics,
    pub key: &'static str,
    label: fn(Locale) -> &'static str,
    read: fn(&Snapshot) -> (f64, bool),
}

impl TrayOption {
    pub fn label(&self, loc: Locale) -> &'static str {
        (self.label)(loc)
    }

    pub fn read(&self, s: &Snapshot) -> (f64, bool) {
        (self.read)(s)
    }
}

/// This order is shared by the menu, saved preferences, bars and tooltip.
pub static TRAY_OPTIONS: [TrayOption; 4] = [
    TrayOption { metric: SHOW_CPU, key: "cpu", label: |_| "CPU", read: |s| (s.cpu.usage, true) },
    TrayOption { metric: SHOW_GPU, key: "gpu", label: |_| "GPU", read: |s| (s.gpu.usage, s.gpu.usage >= 0.0) },
    TrayOption {
        metric: SHOW_MEMORY,
        key: "memory",
        label: |loc| messages_for_locale(loc).metric_memory,
        read: |s| (s.memory.usage(), s.memory.total > 0),
    },
    TrayOption {
        metric: SHOW_DISK,
        key: "disk",
        label: |loc| messages_for_locale(loc).metric_disk,
        read: |s| (s.disk.usage(), s.disk.total > 0),
    },
];

/// `~/Library/Application Support/Pulsewise/tray.json`, where Go's
/// os.UserConfigDir put it.
pub fn tray_preferences_path() -> Result<String, String> {
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return Err("$HOME is not defined".into());
    }
    #[cfg(target_os = "macos")]
    let dir = paths::join(&[&home, "Library/Application Support"]);
    #[cfg(not(target_os = "macos"))]
    let dir = match std::env::var("XDG_CONFIG_HOME") {
        Ok(d) if !d.is_empty() => d,
        _ => paths::join(&[&home, ".config"]),
    };
    Ok(paths::join(&[&dir, "Pulsewise", "tray.json"]))
}

pub fn load_tray_metrics(path: &str) -> Result<TrayMetrics, (TrayMetrics, String)> {
    let fail = |e: String| Err((DEFAULT_TRAY_METRICS, e));
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DEFAULT_TRAY_METRICS),
        Err(e) => {
            let op = if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) { "read" } else { "open" };
            return fail(paths::os_error(op, path, &e));
        }
    };
    let value: serde_json::Value = match serde_json::from_slice(&data) {
        Ok(v) => v,
        Err(e) => return fail(e.to_string()),
    };
    let metrics = match &value {
        serde_json::Value::Null => None,
        serde_json::Value::Object(map) => {
            // encoding/json matches field names without regard to case
            map.get("metrics").or_else(|| map.iter().find(|(k, _)| k.eq_ignore_ascii_case("metrics")).map(|(_, v)| v))
        }
        other => {
            return fail(format!("json: cannot unmarshal {} into Go value of type gui.trayPreferences", kind(other)));
        }
    };
    let keys = match metrics {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(items)) => {
            let mut keys = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::String(s) => keys.push(s.as_str()),
                    other => {
                        return fail(format!(
                            "json: cannot unmarshal {} into Go struct field trayPreferences.metrics of type string",
                            kind(other)
                        ));
                    }
                }
            }
            keys
        }
        Some(other) => {
            return fail(format!(
                "json: cannot unmarshal {} into Go struct field trayPreferences.metrics of type []string",
                kind(other)
            ));
        }
    };
    let mut selected = 0u8;
    for key in keys {
        let metric = TRAY_OPTIONS.iter().find(|o| o.key == key).map_or(0, |o| o.metric.0);
        if metric == 0 || selected & metric != 0 {
            return fail(format!("unknown or duplicate tray metric {key:?}"));
        }
        selected |= metric;
    }
    if selected == 0 {
        return fail("select at least one tray metric".into());
    }
    Ok(TrayMetrics(selected))
}

fn kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Saves in the same directory and renames, so an interrupted write leaves
/// the previous selection intact. Only the native UI thread writes.
pub fn save_tray_metrics(path: &str, selected: TrayMetrics) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if path.is_empty() {
        return Err("configuration directory is unavailable".into());
    }
    let keys: Vec<&str> = TRAY_OPTIONS.iter().filter(|o| selected.has(o.metric)).map(|o| o.key).collect();
    let mut data = serde_json::to_vec_pretty(&serde_json::json!({ "metrics": keys })).map_err(|e| e.to_string())?;
    data.push(b'\n');
    let dir = paths::dir(path);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| paths::os_error("mkdir", &dir, &e))?;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let (tmp, mut file) = loop {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let n =
            (u64::from(nanos) ^ u64::from(std::process::id()) << 20).wrapping_add(SEQ.fetch_add(1, Ordering::Relaxed));
        let tmp = paths::join(&[&dir, &format!(".tray-{}.json", n % 10_000_000_000)]);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(paths::os_error("open", &tmp, &e)),
        }
    };
    let result = file.write_all(&data).map_err(|e| paths::os_error("write", &tmp, &e)).and_then(|()| {
        drop(file);
        std::fs::rename(&tmp, path).map_err(|e| format!("rename {tmp} {path}: {}", paths::errno_text(&e)))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::Locale;

    fn temp_dir() -> String {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "pulsewise-prefs-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn default_and_invalid_files() {
        let path = paths::join(&[&temp_dir(), "tray.json"]);
        assert_eq!(load_tray_metrics(&path), Ok(DEFAULT_TRAY_METRICS));
        for data in [
            "broken",
            "null",
            "{}",
            r#"{"metrics":[]}"#,
            r#"{"metrics":["cpu","cpu"]}"#,
            r#"{"metrics":["cpu","network"]}"#,
        ] {
            std::fs::write(&path, data).unwrap();
            match load_tray_metrics(&path) {
                Err((got, _)) => assert_eq!(got, DEFAULT_TRAY_METRICS, "{data}"),
                Ok(got) => panic!("{data}: loaded {got:?}"),
            }
        }
        let (got, _) = load_tray_metrics(&paths::dir(&path)).unwrap_err();
        assert_eq!(got, DEFAULT_TRAY_METRICS);
    }

    #[test]
    fn remember_all_nonempty_selections() {
        let path = paths::join(&[&temp_dir(), "Pulsewise", "tray.json"]);
        for bits in 1..=ALL_TRAY_METRICS.0 {
            let selected = TrayMetrics(bits);
            save_tray_metrics(&path, selected).unwrap();
            assert_eq!(load_tray_metrics(&path), Ok(selected));
        }
        save_tray_metrics(&path, TrayMetrics(SHOW_DISK.0 | SHOW_CPU.0)).unwrap();
        let data = std::fs::read_to_string(&path).unwrap();
        assert_eq!(data, "{\n  \"metrics\": [\n    \"cpu\",\n    \"disk\"\n  ]\n}\n");
        let files: Vec<_> = std::fs::read_dir(paths::dir(&path)).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(files, vec![std::ffi::OsString::from("tray.json")]);
    }

    #[test]
    fn save_reports_failure() {
        assert!(save_tray_metrics("", DEFAULT_TRAY_METRICS).is_err());
        let path = paths::join(&[&temp_dir(), "not-a-directory"]);
        std::fs::write(&path, "original").unwrap();
        assert!(save_tray_metrics(&paths::join(&[&path, "tray.json"]), SHOW_DISK).is_err());
    }

    #[test]
    fn always_retain_one_selection() {
        for bits in 1..=ALL_TRAY_METRICS.0 {
            let selected = TrayMetrics(bits);
            for option in &TRAY_OPTIONS {
                let next = selected.toggle(option.metric);
                assert!(next.0 != 0 && next.0 & !option.metric.0 == selected.0 & !option.metric.0);
            }
        }
    }

    #[test]
    fn option_labels() {
        let labels: Vec<_> = TRAY_OPTIONS.iter().map(|o| o.label(Locale::ZhCn)).collect();
        assert_eq!(labels, ["CPU", "GPU", "内存", "硬盘"]);
        let labels: Vec<_> = TRAY_OPTIONS.iter().map(|o| o.label(Locale::En)).collect();
        assert_eq!(labels, ["CPU", "GPU", "Memory", "Disk"]);
    }
}

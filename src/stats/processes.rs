use std::collections::HashMap;

use super::{AppMemory, MemPoint, MemoryDetail, ProcessMemory, platform, unix_millis};

#[derive(Clone, Debug, Default)]
pub(crate) struct RawProcess {
    pub pid: i32,
    pub ppid: i32,
    pub rpid: i32,
    pub name: String,
    pub path: String,
    pub memory: u64,
}

/// Captures current-user process memory footprints grouped by owning
/// application alongside system memory totals.
pub fn read_memory_detail() -> MemoryDetail {
    let mut d = group_processes(&platform::read_processes());
    let mut m = platform::read_memory();
    if m.total > 0 {
        m.history = vec![MemPoint { app: m.app, wired: m.wired, compressed: m.compressed }];
    }
    d.memory = m;
    d.at = unix_millis();
    d
}

pub(crate) fn group_processes(procs: &[RawProcess]) -> MemoryDetail {
    let mut detail = MemoryDetail::default();
    let live = || procs.iter().filter(|p| p.pid > 0 && p.memory > 0);
    let links: HashMap<i32, ProcessLink> = live().map(|p| (p.pid, p.link())).collect();

    let mut app_index: HashMap<String, usize> = HashMap::new();
    for p in live() {
        let proc = ProcessMemory { pid: p.pid, name: executable_name(&p.path, &p.name).to_string(), memory: p.memory };
        let app = resolve_app(p.pid, &links);
        if app.is_empty() {
            detail.unattributed_memory += proc.memory;
            detail.unattributed.push(proc);
            continue;
        }
        let idx = *app_index.entry(app.clone()).or_insert_with(|| {
            detail.apps.push(AppMemory { name: app.clone(), ..Default::default() });
            detail.apps.len() - 1
        });
        detail.apps[idx].memory += proc.memory;
        detail.apps[idx].processes.push(proc);
    }

    for app in &mut detail.apps {
        app.processes.sort_by(compare_process_memory);
    }
    detail.apps.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.name.cmp(&b.name)));
    detail.unattributed.sort_by(compare_process_memory);
    detail
}

fn compare_process_memory(a: &ProcessMemory, b: &ProcessMemory) -> std::cmp::Ordering {
    b.memory.cmp(&a.memory).then(a.pid.cmp(&b.pid))
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ProcessLink {
    pub ppid: i32,
    pub rpid: i32,
    pub app: String,
}

impl RawProcess {
    pub fn link(&self) -> ProcessLink {
        ProcessLink { ppid: self.ppid, rpid: self.rpid, app: outermost_app_name(&self.path).to_string() }
    }
}

pub(crate) fn resolve_app(mut pid: i32, links: &HashMap<i32, ProcessLink>) -> String {
    let mut seen = [0i32; 32];
    for i in 0..seen.len() {
        if pid <= 1 || seen[..i].contains(&pid) {
            return String::new();
        }
        seen[i] = pid;
        let empty = ProcessLink::default();
        let p = links.get(&pid).unwrap_or(&empty);
        if !p.app.is_empty() {
            return p.app.clone();
        }
        if p.rpid > 1 && p.rpid != pid {
            if let Some(l) = links.get(&p.rpid) {
                if !l.app.is_empty() {
                    return l.app.clone();
                }
            }
        }
        pid = if p.ppid > 1 && p.ppid != pid { p.ppid } else { p.rpid };
    }
    String::new()
}

/// Extracts the outermost .app or .app.bundle directory name so nested helper
/// bundles and Chromium code_sign_clone bundles collapse into their owning
/// application.
pub(crate) fn outermost_app_name(path: &str) -> &str {
    let app = path.find(".app/Contents/");
    let bundle = path.find(".app.bundle/Contents/");
    if let Some(b) = bundle {
        if app.is_none_or(|a| b < a) {
            let name = executable_name(&path[..b], "");
            return name.strip_suffix(".app").unwrap_or(name);
        }
    }
    match app {
        Some(a) => executable_name(&path[..a], ""),
        None => "",
    }
}

pub(crate) fn executable_name<'a>(path: &'a str, fallback: &'a str) -> &'a str {
    let name = match path.rfind('/') {
        Some(i) => &path[i + 1..],
        None => path,
    };
    if name.is_empty() { fallback } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outermost_app_names() {
        let cases = [
            ("/Applications/WeChat.app/Contents/MacOS/WeChat", "WeChat"),
            (
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)",
                "Visual Studio Code",
            ),
            ("/private/var/folders/x/Google Chrome.app.bundle/Contents/MacOS/Google Chrome", "Google Chrome"),
            (
                "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/157/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
                "Google Chrome",
            ),
            ("/Applications/Foo.app.bundle/Contents/Frameworks/Bar.app/Contents/MacOS/Bar", "Foo"),
            ("/opt/homebrew/bin/node", ""),
            ("/.app/Contents/MacOS/Bad", ""),
        ];
        for (path, want) in cases {
            assert_eq!(outermost_app_name(path), want, "{path}");
        }
    }

    fn p(pid: i32, ppid: i32, rpid: i32, name: &str, path: &str, memory: u64) -> RawProcess {
        RawProcess { pid, ppid, rpid, name: name.into(), path: path.into(), memory }
    }

    fn pm(pid: i32, name: &str, memory: u64) -> ProcessMemory {
        ProcessMemory { pid, name: name.into(), memory }
    }

    #[test]
    fn group_processes_attribution_and_sorting() {
        let procs = [
            p(0, 1, 0, "kernel", "", 100),
            p(99, 1, 0, "zombie", "", 0),
            p(10, 1, 10, "Code", "/Applications/Visual Studio Code.app/Contents/MacOS/Electron", 200),
            p(
                11,
                10,
                10,
                "Code Helper (Plugin",
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)",
                500,
            ),
            p(12, 10, 10, "zsh", "/bin/zsh", 20),
            p(13, 12, 10, "gopls", "/Users/dev/go/bin/gopls", 300),
            p(
                20,
                1,
                20,
                "Google Chrome",
                "/private/var/folders/x/Google Chrome.app.bundle/Contents/MacOS/Google Chrome",
                600,
            ),
            p(
                21,
                20,
                20,
                "Google Chrome Helper (Aperitif",
                "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
                700,
            ),
            p(30, 1, 30, "Outlook", "/Applications/Microsoft Outlook.app/Contents/MacOS/Microsoft Outlook", 150),
            p(
                31,
                1,
                30,
                "com.apple.WebKi",
                "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent",
                250,
            ),
            p(40, 41, 41, "cycle-a", "/usr/local/bin/cycle-a", 80),
            p(41, 40, 40, "cycle-b", "", 80),
            p(50, 1, 50, "sharingd", "/usr/libexec/sharingd", 120),
        ];
        let want = MemoryDetail {
            apps: vec![
                AppMemory {
                    name: "Google Chrome".into(),
                    memory: 1300,
                    processes: vec![pm(21, "Google Chrome Helper (Renderer)", 700), pm(20, "Google Chrome", 600)],
                },
                AppMemory {
                    name: "Visual Studio Code".into(),
                    memory: 1020,
                    processes: vec![
                        pm(11, "Code Helper (Plugin)", 500),
                        pm(13, "gopls", 300),
                        pm(10, "Electron", 200),
                        pm(12, "zsh", 20),
                    ],
                },
                AppMemory {
                    name: "Microsoft Outlook".into(),
                    memory: 400,
                    processes: vec![pm(31, "com.apple.WebKit.WebContent", 250), pm(30, "Microsoft Outlook", 150)],
                },
            ],
            unattributed: vec![pm(50, "sharingd", 120), pm(40, "cycle-a", 80), pm(41, "cycle-b", 80)],
            unattributed_memory: 280,
            ..Default::default()
        };
        assert_eq!(group_processes(&procs), want);
    }

    #[test]
    fn group_processes_empty_initializes_lists() {
        let got = serde_json::to_value(group_processes(&[])).unwrap();
        assert_eq!(got["apps"], serde_json::json!([]));
        assert_eq!(got["unattributed"], serde_json::json!([]));
        assert_eq!(got["unattributedMemory"], 0);
    }

    #[test]
    fn follows_responsibility_chain_beyond_direct_parent() {
        let procs = [
            p(100, 1, 100, "App", "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT", 200),
            p(101, 100, 100, "codex", "/usr/local/bin/codex", 50),
            p(102, 1, 101, "xpc-worker", "/System/Library/PrivateFrameworks/XPCService", 90),
        ];
        let got = group_processes(&procs);
        assert_eq!(got.apps.len(), 1);
        assert_eq!((got.apps[0].name.as_str(), got.apps[0].memory), ("ChatGPT", 340));
        assert!(got.unattributed.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn read_memory_detail_live() {
        let seeded = read_memory_detail();
        assert!(seeded.memory.total > 0 && !seeded.memory.history.is_empty());
        let detail = crate::stats::Sampler::new(std::time::Duration::from_secs(3600)).memory_detail();
        assert!(detail.at != 0 && detail.memory.total > 0 && !detail.memory.history.is_empty());
        let me = std::process::id() as i32;
        let mut found = false;
        for app in &detail.apps {
            let sum: u64 = app.processes.iter().map(|p| p.memory).sum();
            assert_eq!(sum, app.memory, "{}", app.name);
            found |= app.processes.iter().any(|p| p.pid == me && p.memory > 0);
        }
        let sum: u64 = detail.unattributed.iter().map(|p| p.memory).sum();
        assert_eq!(sum, detail.unattributed_memory);
        found |= detail.unattributed.iter().any(|p| p.pid == me && p.memory > 0);
        assert!(found, "current process {me} missing");
    }
}

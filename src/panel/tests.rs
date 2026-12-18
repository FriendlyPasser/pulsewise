use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::stats::{AppMemory, Cpu, Disk, DiskFile, Gpu, MemPoint, Memory, NetPoint, Network, ProcessMemory};

pub(crate) static ENV: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct Fixed {
    snapshot: Snapshot,
    detail: MemoryDetail,
}

impl SnapshotSource for Fixed {
    fn latest(&self) -> Snapshot {
        self.snapshot.clone()
    }
    fn memory_detail(&self) -> MemoryDetail {
        self.detail.clone()
    }
    fn disk_activity(&self, window: Duration) -> DiskActivity {
        DiskActivity { seconds: window.as_secs() as i64, ..Default::default() }
    }
    fn disk_rates(&self) -> Vec<IoRate> {
        vec![IoRate { age: 0.0, read: 1000.0, write: 2000.0 }]
    }
}

#[derive(Default)]
struct TestHost {
    height: AtomicI64,
    open_memory: AtomicUsize,
    open_disk: AtomicUsize,
    quits: AtomicUsize,
    native: Option<NativeUi>,
}

#[derive(Default)]
struct NativeUi {
    choose: Mutex<(String, String, bool)>,
    revealed: Mutex<Vec<String>>,
    trashed: Mutex<Vec<String>>,
    trash_err: Mutex<Option<String>>,
}

impl Host for TestHost {
    fn fit_panel(&self, height: i64) {
        self.height.store(height, Ordering::SeqCst);
    }
    fn open_memory(&self) {
        self.open_memory.fetch_add(1, Ordering::SeqCst);
    }
    fn open_disk(&self) {
        self.open_disk.fetch_add(1, Ordering::SeqCst);
    }
    fn quit(&self) {
        self.quits.fetch_add(1, Ordering::SeqCst);
    }
    fn disk_ui(&self) -> Option<&dyn DiskUi> {
        self.native.as_ref().map(|n| n as &dyn DiskUi)
    }
}

impl DiskUi for NativeUi {
    fn choose_disk_directory(&self, initial: &str) -> Result<(String, bool), String> {
        let mut c = self.choose.lock().unwrap();
        c.0 = initial.to_string();
        Ok((c.1.clone(), c.2))
    }
    fn reveal_in_finder(&self, path: &str) -> Result<(), String> {
        self.revealed.lock().unwrap().push(path.to_string());
        Ok(())
    }
    fn move_to_trash(&self, path: &str) -> Result<(), String> {
        self.trashed.lock().unwrap().push(path.to_string());
        match &*self.trash_err.lock().unwrap() {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
}

#[derive(Default)]
struct TestScanner {
    default_root: String,
    presets: Vec<DiskScopePreset>,
    status: Mutex<DiskScanStatus>,
    start_root: Mutex<String>,
    start_err: Mutex<bool>,
    cancels: AtomicUsize,
}

impl DiskScannerApi for TestScanner {
    fn default_scopes(&self) -> (String, Vec<DiskScopePreset>) {
        (self.default_root.clone(), self.presets.clone())
    }
    fn status(&self) -> DiskScanStatus {
        self.status.lock().unwrap().clone()
    }
    fn start(&self, root: &str) -> Result<DiskScanStatus, ScanError> {
        *self.start_root.lock().unwrap() = root.to_string();
        if *self.start_err.lock().unwrap() {
            return Err(ScanError::InvalidRoot);
        }
        Ok(self.status())
    }
    fn cancel(&self) -> DiskScanStatus {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.status()
    }
    fn remove(&self, path: &str) -> (DiskScanStatus, bool) {
        let mut st = self.status.lock().unwrap();
        let Some(i) = st.files.iter().position(|f| f.path == path) else { return (st.clone(), false) };
        let f = st.files.remove(i);
        st.scanned_files -= 1;
        st.scanned_bytes -= f.size;
        (st.clone(), true)
    }
}

use crate::stats::{DiskScanState, DiskScanStatus, DiskScopePreset, ScanError};

#[derive(Default)]
struct TestUpdates {
    status: update::Status,
    checks: AtomicUsize,
    restarts: AtomicUsize,
    pages: AtomicUsize,
    fail: bool,
}

impl Updates for TestUpdates {
    fn status(&self) -> update::Status {
        self.status.clone()
    }
    fn check(&self) {
        self.checks.fetch_add(1, Ordering::SeqCst);
    }
    fn restart(&self) -> Result<(), String> {
        self.restarts.fetch_add(1, Ordering::SeqCst);
        if self.fail { Err("install failed".into()) } else { Ok(()) }
    }
    fn open_page(&self) -> Result<(), String> {
        self.pages.fetch_add(1, Ordering::SeqCst);
        if self.fail { Err("no release page".into()) } else { Ok(()) }
    }
}

fn handler(host: Arc<TestHost>, source: Fixed, loc: Locale) -> Handler {
    Handler::new(host, Arc::new(source), None, None, loc)
}

/// Serves a request and runs its after-response action, as a server does.
fn request(h: &Handler, method: &str, path: &str, body: &str) -> Response {
    let mut r = h.serve(&Request::new(method, path, body.as_bytes().to_vec()));
    if let Some(after) = r.after.take() {
        after();
    }
    r
}

fn json(r: &Response) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&r.body)))
}

fn text(r: &Response) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

#[test]
fn disk_activity_windows() {
    let h = handler(Default::default(), Fixed::default(), Locale::ZhCn);
    for (window, seconds) in
        [("1m", 60), ("5m", 300), ("1h", 3600), ("24h", 86400), ("60s", 60), ("", 0), ("yesterday", 0), ("30m", 0)]
    {
        let r = request(&h, "GET", &format!("/api/disk/activity?window={window}"), "");
        if seconds == 0 {
            assert_eq!(r.status, 400, "accepted window {window:?}");
            continue;
        }
        assert_eq!(r.status, 200);
        assert_eq!(r.header_value("Cache-Control"), Some("no-store"));
        assert_eq!(json(&r)["seconds"], seconds);
    }
}

#[test]
fn state_contract() {
    let want = Snapshot {
        cpu: Cpu { usage: 32.0, history: vec![21.0, 32.0], ..Default::default() },
        gpu: Gpu { usage: -1.0, ..Default::default() },
        memory: Memory { total: 1024, used: 512, ..Default::default() },
        at: 1234,
        disk: Disk { total: 1000, used: 750, available: 250 },
        network: Network { down: 1250000.0, up: 42000.0, history: vec![NetPoint { down: 1250000.0, up: 42000.0 }] },
        ..Default::default()
    };
    let h = handler(Default::default(), Fixed { snapshot: want.clone(), ..Default::default() }, Locale::ZhCn);
    let r = request(&h, "GET", "/api/state", "");
    assert_eq!(r.status, 200);
    assert_eq!(r.header_value("Content-Type"), Some("application/json"));
    assert_eq!(r.header_value("Cache-Control"), Some("no-store"));
    let got = json(&r);
    let mut expect: serde_json::Value = serde_json::from_slice(&http::encode_json(&want)).unwrap();
    expect["diskIO"] = serde_json::json!([{"age": 0, "read": 1000, "write": 2000}]);
    assert_eq!(got, expect);
    assert_eq!(got["gpu"]["model"], "");
    assert_eq!(got["loadHistoryAt"], serde_json::json!([]));
}

#[test]
fn memory_detail_contract_and_open() {
    let want = MemoryDetail {
        memory: Memory {
            total: 16 << 30,
            used: 8 << 30,
            app: 4 << 30,
            wired: 2 << 30,
            compressed: 2 << 30,
            history: vec![MemPoint { app: 4 << 30, wired: 2 << 30, compressed: 2 << 30 }],
            ..Default::default()
        },
        apps: vec![AppMemory {
            name: "Google Chrome".into(),
            memory: 3 << 30,
            processes: vec![
                ProcessMemory { pid: 10, name: "Google Chrome".into(), memory: 1 << 30 },
                ProcessMemory { pid: 11, name: "Google Chrome Helper".into(), memory: 2 << 30 },
            ],
        }],
        unattributed: vec![ProcessMemory { pid: 20, name: "sharingd".into(), memory: 64 << 20 }],
        unattributed_memory: 64 << 20,
        at: 5678,
    };
    let host = Arc::new(TestHost::default());
    let h = handler(host.clone(), Fixed { detail: want.clone(), ..Default::default() }, Locale::En);
    let r = request(&h, "GET", "/api/memory", "");
    assert_eq!(r.status, 200);
    assert_eq!(json(&r), serde_json::to_value(&want).unwrap());
    assert_eq!(json(&r)["unattributedMemory"], 64 << 20);
    let r = request(&h, "POST", "/api/memory/open", "");
    assert_eq!((r.status, host.open_memory.load(Ordering::SeqCst)), (204, 1));
}

#[test]
fn fit_validates_at_http_boundary() {
    for body in ["", "{}", r#"{"height":0}"#, r#"{"height":-1}"#, r#"{"height":"440"}"#, "broken", "[440]"] {
        let host = Arc::new(TestHost::default());
        let r = request(&handler(host.clone(), Fixed::default(), Locale::En), "POST", "/api/fit", body);
        assert_eq!((r.status, host.height.load(Ordering::SeqCst)), (400, 0), "{body}");
        assert_eq!(text(&r), "height\n");
    }
    let host = Arc::new(TestHost::default());
    let r = request(&handler(host.clone(), Fixed::default(), Locale::En), "POST", "/api/fit", r#"{"height":440}"#);
    assert_eq!((r.status, host.height.load(Ordering::SeqCst)), (204, 440));
}

#[test]
fn embedded_assets() {
    let h = handler(Default::default(), Fixed::default(), Locale::ZhCn);
    for (path, needle) in [
        ("/", "memMetric"),
        ("/index.html", "cpuValue"),
        ("/memory", "appList"),
        ("/memory.html", "unattributedList"),
        ("/disk", "fileList"),
        ("/disk.html", "scanRootInput"),
        ("/app.js", "/api/state"),
        ("/memory.js", "/api/memory"),
        ("/disk.js", "/api/disk"),
        ("/app.css", "--panel"),
    ] {
        let r = request(&h, "GET", path, "");
        assert_eq!(r.status, 200, "{path}");
        assert!(text(&r).contains(needle), "{path}");
    }
    assert!(text(&request(&h, "GET", "/", "")).contains("netDown"));
    assert_eq!(request(&h, "GET", "/app.js", "").header_value("Content-Type"), Some("text/javascript; charset=utf-8"));
    let missing = request(&h, "GET", "/nope.js", "");
    assert_eq!((missing.status, text(&missing).as_str()), (404, "404 page not found\n"));
    assert!(!text(&request(&h, "GET", "/memory", "")).contains("{{"), "templates are rendered");
    assert!(text(&request(&h, "GET", "/memory", "")).contains("detail-titlebar"), "partial included");
    assert_eq!(request(&h, "GET", "//app.js", "").status, 301);
}

#[test]
fn assets_list_matches_directory() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/panel/assets");
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let listed: Vec<String> = ASSETS.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(names, listed);
}

fn check_page(loc: Locale, paths: &[&str], want: &[&str], not_want: &[&str]) {
    let h = handler(Default::default(), Fixed::default(), loc);
    for path in paths {
        let r = request(&h, "GET", path, "");
        assert_eq!(r.status, 200);
        assert!(r.header_value("Content-Type").unwrap().starts_with("text/html"));
        let body = text(&r);
        for s in want {
            assert!(body.contains(s), "{path}: missing {s:?}");
        }
        for s in not_want {
            assert!(!body.contains(s), "{path}: unexpected {s:?}");
        }
    }
}

#[test]
fn localized_memory_html() {
    let paths = ["/memory", "/memory.html"];
    check_page(
        Locale::ZhCn,
        &paths,
        &[r#"<html lang="zh-CN">"#, "应用内存详情", "应用占用", "未归属应用的进程", "phys_footprint", "detailMemArea"],
        &[r#"<html lang="en">"#, "App Memory Details", "Unattributed Processes"],
    );
    check_page(
        Locale::En,
        &paths,
        &[
            r#"<html lang="en">"#,
            "App Memory Details",
            "Applications",
            "Unattributed Processes",
            "phys_footprint",
            "detailMemArea",
        ],
        &[r#"<html lang="zh-CN">"#, "应用内存详情", "未归属应用的进程"],
    );
}

#[test]
fn localized_panel_html() {
    let paths = ["/", "/index.html"];
    check_page(
        Locale::ZhCn,
        &paths,
        &[
            r#"<html lang="zh-CN">"#,
            "用户",
            "系统",
            "内存",
            "硬盘",
            "系统磁盘",
            "容量暂不可用",
            "网络",
            "下行",
            "上行",
            "峰值",
            "退出",
            r#"title="检查更新""#,
            r#"title="打开详情""#,
        ],
        &[
            r#"<html lang="en">"#,
            "空闲",
            "Memory",
            "System Disk",
            "Capacity unavailable",
            ">Network<",
            r#"title="Down""#,
            r#"title="Up""#,
            "<span>Peak ",
            "Quit",
        ],
    );
    check_page(
        Locale::En,
        &paths,
        &[
            r#"<html lang="en">"#,
            "User",
            "Sys",
            "Memory",
            "Disk",
            "System Disk",
            "Capacity unavailable",
            "Network",
            "Down",
            "Up",
            "Peak",
            "Quit",
            r#"title="Check for Updates""#,
            r#"title="Open Details""#,
        ],
        &[
            r#"<html lang="zh-CN">"#,
            "Idle",
            "内存",
            "硬盘",
            "系统磁盘",
            "容量暂不可用",
            "网络",
            "下行",
            "上行",
            "峰值",
            "退出",
        ],
    );
}

#[test]
fn localized_disk_html() {
    let paths = ["/disk", "/disk.html"];
    check_page(
        Locale::ZhCn,
        &paths,
        &[r#"<html lang="zh-CN">"#, "读写活动", "大文件", "扫描目录", "选择目录…", "开始扫描", "大文件列表", "APFS"],
        &[r#"<html lang="en">"#, "Disk Activity", "Large Files", "Choose Folder…"],
    );
    check_page(
        Locale::En,
        &paths,
        &[
            r#"<html lang="en">"#,
            "Disk Activity",
            "Large Files",
            "Scan Folder",
            "Choose Folder…",
            "Largest Files",
            "APFS",
        ],
        &[r#"<html lang="zh-CN">"#, "读写活动", "大文件", "选择目录…"],
    );
}

#[test]
fn browser_has_no_update_commands() {
    let h = handler(Default::default(), Fixed::default(), Locale::En);
    let r = request(&h, "GET", "/api/update", "");
    assert_eq!(text(&r), "{\"state\":\"off\"}\n");
    for action in ["check", "restart", "page"] {
        assert_eq!(request(&h, "POST", &format!("/api/update/{action}"), "").status, 404, "{action}");
    }
}

#[test]
fn update_commands() {
    let u = Arc::new(TestUpdates {
        status: update::Status { state: update::State::Ready, latest: "0.2.0".into(), ..Default::default() },
        ..Default::default()
    });
    let host = Arc::new(TestHost::default());
    let h = Handler::new(host.clone(), Arc::new(Fixed::default()), None, Some(u.clone()), Locale::En);
    assert_eq!(json(&request(&h, "GET", "/api/update", "")), serde_json::json!({"state": "ready", "latest": "0.2.0"}));
    for path in ["check", "page", "restart"] {
        assert_eq!(request(&h, "POST", &format!("/api/update/{path}"), "").status, 204, "{path}");
    }
    assert_eq!(host.quits.load(Ordering::SeqCst), 1, "a successful restart quits the host");
    assert_eq!(
        (u.checks.load(Ordering::SeqCst), u.pages.load(Ordering::SeqCst), u.restarts.load(Ordering::SeqCst)),
        (1, 1, 1)
    );
}

#[test]
fn restart_failure_keeps_host_running() {
    let host = Arc::new(TestHost::default());
    let u = Arc::new(TestUpdates { fail: true, ..Default::default() });
    let h = Handler::new(host.clone(), Arc::new(Fixed::default()), None, Some(u), Locale::En);
    for action in ["restart", "page"] {
        assert_eq!(request(&h, "POST", &format!("/api/update/{action}"), "").status, 409, "{action}");
    }
    assert_eq!(host.quits.load(Ordering::SeqCst), 0);
}

#[test]
fn quit() {
    let host = Arc::new(TestHost::default());
    let h = handler(host.clone(), Fixed::default(), Locale::En);
    let mut r = h.serve(&Request::new("POST", "/api/quit", Vec::new()));
    assert_eq!(r.status, 204);
    assert_eq!(host.quits.load(Ordering::SeqCst), 0, "quit waits for the response");
    (r.after.take().unwrap())();
    assert_eq!(host.quits.load(Ordering::SeqCst), 1);
}

fn temp_dir() -> String {
    crate::update::tests::temp_dir()
}

#[test]
fn disk_detail_api_and_native_capabilities() {
    let root = temp_dir();
    let file_path = format!("{root}/big.bin");
    std::fs::write(&file_path, "hello").unwrap();
    let outside = format!("{}/other.bin", temp_dir());
    std::fs::write(&outside, "outside").unwrap();
    let snap = Snapshot { disk: Disk { total: 1000, used: 400, available: 600 }, ..Default::default() };
    let scanner = Arc::new(TestScanner {
        default_root: root.clone(),
        presets: vec![DiskScopePreset { id: "downloads".into(), path: root.clone() }],
        status: Mutex::new(DiskScanStatus {
            id: 2,
            state: DiskScanState::Completed,
            root: root.clone(),
            scanned_files: 1,
            scanned_dirs: 1,
            scanned_bytes: 5,
            files: vec![DiskFile {
                name: "big.bin".into(),
                dir: root.clone(),
                path: file_path.clone(),
                size: 5,
                logical_size: 5,
                protected: false,
            }],
            limit: 100,
            ..Default::default()
        }),
        ..Default::default()
    });

    let browser_host = Arc::new(TestHost::default());
    let bh = Handler::new(
        browser_host.clone(),
        Arc::new(Fixed { snapshot: snap.clone(), ..Default::default() }),
        Some(scanner.clone()),
        None,
        Locale::En,
    );
    let r = request(&bh, "POST", "/api/disk/open", "");
    assert_eq!((r.status, browser_host.open_disk.load(Ordering::SeqCst)), (204, 1));
    let r = request(&bh, "GET", "/api/disk", "");
    assert_eq!((r.status, r.header_value("Cache-Control")), (200, Some("no-store")));
    let got = json(&r);
    assert_eq!(got["defaultRoot"], root.as_str());
    assert_eq!(got["capabilities"], serde_json::json!({"chooseDir": false, "reveal": false, "trash": false}));
    assert_eq!(got["presets"].as_array().unwrap().len(), 1);
    assert_eq!(got["scan"]["id"], 2);
    assert_eq!(got["disk"]["available"], 600);
    assert_eq!(request(&bh, "POST", "/api/disk/choose", "{}").status, 501);
    let reveal_body = serde_json::json!({ "path": file_path }).to_string();
    assert_eq!(request(&bh, "POST", "/api/disk/reveal", &reveal_body).status, 501);

    let native = Arc::new(TestHost { native: Some(NativeUi::default()), ..Default::default() });
    native.native.as_ref().unwrap().choose.lock().unwrap().1 = root.clone();
    let nh = Handler::new(
        native.clone(),
        Arc::new(Fixed { snapshot: snap, ..Default::default() }),
        Some(scanner.clone()),
        None,
        Locale::ZhCn,
    );
    let got = json(&request(&nh, "GET", "/api/disk", ""));
    assert_eq!(got["capabilities"], serde_json::json!({"chooseDir": true, "reveal": true, "trash": true}));

    let scan_body = serde_json::json!({ "root": root }).to_string();
    let r = request(&nh, "POST", "/api/disk/scan", &scan_body);
    assert_eq!((r.status, scanner.start_root.lock().unwrap().clone()), (200, root.clone()));
    assert_eq!(request(&nh, "POST", "/api/disk/scan", "{broken").status, 400);
    *scanner.start_err.lock().unwrap() = true;
    let r = request(&nh, "POST", "/api/disk/scan", r#"{"root":"rel"}"#);
    assert_eq!(r.status, 400);
    assert_eq!(json(&r), serde_json::json!({"code": "invalid_root", "error": "invalid scan root"}));
    *scanner.start_err.lock().unwrap() = false;

    let r = request(&nh, "POST", "/api/disk/cancel", "");
    assert_eq!((r.status, scanner.cancels.load(Ordering::SeqCst)), (200, 1));

    let ui = native.native.as_ref().unwrap();
    let choose_body = serde_json::json!({ "initial": root }).to_string();
    let r = request(&nh, "POST", "/api/disk/choose", &choose_body);
    assert_eq!((r.status, ui.choose.lock().unwrap().0.clone()), (200, root.clone()));
    assert_eq!(json(&r), serde_json::json!({"path": root, "cancelled": false}));
    *ui.choose.lock().unwrap() = (String::new(), String::new(), true);
    assert_eq!(json(&request(&nh, "POST", "/api/disk/choose", ""))["cancelled"], true);

    assert_eq!(request(&nh, "POST", "/api/disk/reveal", &reveal_body).status, 204);
    assert_eq!(*ui.revealed.lock().unwrap(), std::slice::from_ref(&file_path));
    assert_eq!(request(&nh, "POST", "/api/disk/reveal", r#"{"path":"relative.bin"}"#).status, 400);
    let outside_body = serde_json::json!({ "path": outside }).to_string();
    assert_eq!(request(&nh, "POST", "/api/disk/reveal", &outside_body).status, 400);
    let missing_body = serde_json::json!({ "path": format!("{root}/missing.bin") }).to_string();
    assert_eq!(request(&nh, "POST", "/api/disk/reveal", &missing_body).status, 404);
}

#[test]
fn disk_trash() {
    let root = "/Users/demo/Downloads";
    let file = |name: &str, dir: &str, size: u64, protected: bool| DiskFile {
        name: name.into(),
        dir: dir.into(),
        path: format!("{dir}/{name}"),
        size,
        logical_size: size,
        protected,
    };
    let big = file("big.dmg", root, 800, false);
    let small = file("small.zip", root, 100, false);
    let bundled = file("Payload", &format!("{root}/Tool.app/Contents"), 50, true);
    let new_scanner = || {
        Arc::new(TestScanner {
            status: Mutex::new(DiskScanStatus {
                id: 1,
                state: DiskScanState::Completed,
                root: root.into(),
                scanned_files: 10,
                scanned_bytes: 1000,
                files: vec![big.clone(), small.clone(), bundled.clone()],
                limit: 100,
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    let trash = |h: &Handler, path: &str| {
        request(h, "POST", "/api/disk/trash", &serde_json::json!({ "path": path }).to_string())
    };

    let browser =
        Handler::new(Arc::new(TestHost::default()), Arc::new(Fixed::default()), Some(new_scanner()), None, Locale::En);
    assert_eq!(trash(&browser, &big.path).status, 501);

    let scanner = new_scanner();
    let native = Arc::new(TestHost { native: Some(NativeUi::default()), ..Default::default() });
    let h = Handler::new(native.clone(), Arc::new(Fixed::default()), Some(scanner.clone()), None, Locale::En);
    for body in ["{broken", r#"{"path":""}"#, r#"{"path":"big.dmg"}"#, r#"{"path":"/Users/demo/a\u0000b"}"#] {
        assert_eq!(request(&h, "POST", "/api/disk/trash", body).status, 400, "{body}");
    }
    assert_eq!(trash(&h, &format!("{root}/unlisted.bin")).status, 404);
    assert_eq!(trash(&h, &bundled.path).status, 403);
    scanner.status.lock().unwrap().state = DiskScanState::Scanning;
    assert_eq!(trash(&h, &big.path).status, 409);
    scanner.status.lock().unwrap().state = DiskScanState::Completed;
    let ui = native.native.as_ref().unwrap();
    assert!(ui.trashed.lock().unwrap().is_empty(), "rejected requests reached the host");

    *ui.trash_err.lock().unwrap() = Some("permission denied".into());
    let r = trash(&h, &big.path);
    assert_eq!(r.status, 500);
    assert_eq!(json(&r), serde_json::json!({"code": "trash_failed", "error": "permission denied"}));
    assert_eq!(scanner.status().files.len(), 3, "a failed trash must keep the file listed");

    *ui.trash_err.lock().unwrap() = None;
    let r = trash(&h, &format!("{root}/./big.dmg"));
    assert_eq!(r.status, 200);
    let got = json(&r);
    assert_eq!(got["files"].as_array().unwrap().len(), 2);
    assert_eq!(got["files"][0]["path"], small.path.as_str());
    assert_eq!((got["scannedFiles"].as_i64(), got["scannedBytes"].as_u64()), (Some(9), Some(200)));
    assert_eq!(ui.trashed.lock().unwrap().last().unwrap(), &big.path);
    assert_eq!(trash(&h, &big.path).status, 404);
}

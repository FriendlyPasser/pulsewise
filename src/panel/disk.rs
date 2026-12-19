use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use super::Handler;
use super::http::{Body, Request, Response, decode_object};
use crate::paths;
use crate::stats::{
    DEFAULT_DISK_SCAN_LIMIT, Disk, DiskScanState, DiskScanStatus, DiskScanner, DiskScopePreset, ScanError,
};

/// On-demand directory large-file scans.
pub trait DiskScannerApi: Send + Sync {
    fn default_scopes(&self) -> (String, Vec<DiskScopePreset>);
    fn status(&self) -> DiskScanStatus;
    fn start(&self, root: &str) -> Result<DiskScanStatus, ScanError>;
    fn cancel(&self) -> DiskScanStatus;
    fn remove(&self, path: &str) -> (DiskScanStatus, bool);
}

impl DiskScannerApi for Arc<DiskScanner> {
    fn default_scopes(&self) -> (String, Vec<DiskScopePreset>) {
        DiskScanner::default_scopes(self)
    }
    fn status(&self) -> DiskScanStatus {
        DiskScanner::status(self)
    }
    fn start(&self, root: &str) -> Result<DiskScanStatus, ScanError> {
        DiskScanner::start(self, root)
    }
    fn cancel(&self) -> DiskScanStatus {
        DiskScanner::cancel(self)
    }
    fn remove(&self, path: &str) -> (DiskScanStatus, bool) {
        DiskScanner::remove(self, path)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    choose_dir: bool,
    reveal: bool,
    trash: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiskDetail {
    disk: Disk,
    default_root: String,
    presets: Vec<DiskScopePreset>,
    capabilities: Capabilities,
    scan: DiskScanStatus,
}

#[derive(Serialize)]
struct JsonError<'a> {
    code: &'a str,
    error: &'a str,
}

fn json_error(status: u16, code: &str, err: &str) -> Response {
    Response::json_status(status, &JsonError { code, error: err })
}

const MINUTE: Duration = Duration::from_secs(60);

/// The disk routes, or None when the request is not one of them.
pub(super) fn serve(h: &Handler, r: &Request, path: &str) -> Option<Response> {
    let get = r.method == "GET" || r.method == "HEAD";
    let post = r.method == "POST";
    let ui = h.host.disk_ui();
    let d = h.disk.as_deref();
    Some(match path {
        "/api/disk/activity" if get => {
            let window = paths::parse_duration_nanos(&r.query_value("window"));
            let allowed = [MINUTE, 5 * MINUTE, 60 * MINUTE, 24 * 60 * MINUTE];
            match window.and_then(|w| allowed.into_iter().find(|a| a.as_nanos() as i128 == w)) {
                Some(w) => Response::json(&h.source.disk_activity(w)),
                None => Response::error(400, "window"),
            }
        }
        "/api/disk" if get => {
            let (default_root, presets, scan) = match d {
                Some(d) => {
                    let (root, presets) = d.default_scopes();
                    (root, presets, d.status())
                }
                None => (String::new(), Vec::new(), DiskScanStatus::idle(DEFAULT_DISK_SCAN_LIMIT)),
            };
            let has_ui = ui.is_some();
            Response::json(&DiskDetail {
                disk: h.source.latest().disk,
                default_root,
                presets,
                capabilities: Capabilities { choose_dir: has_ui, reveal: has_ui, trash: has_ui },
                scan,
            })
        }
        "/api/disk/scan" if post => {
            let Some(d) = d else { return Some(Response::error(503, "disk scanner unavailable")) };
            let Ok(root) = decode_object(&r.body).and_then(|b| b.string("root")) else {
                return Some(Response::error(400, "invalid request body"));
            };
            match d.start(&root) {
                Ok(status) => Response::json(&status),
                Err(e) => json_error(400, e.code(), &e.to_string()),
            }
        }
        "/api/disk/cancel" if post => match d {
            None => Response::error(503, "disk scanner unavailable"),
            Some(d) => Response::json(&d.cancel()),
        },
        "/api/disk/choose" if post => {
            let Some(ui) = ui else { return Some(Response::error(501, "directory picker unavailable")) };
            let Ok(initial) = decode_object(&r.body).and_then(|b| b.string("initial")) else {
                return Some(Response::error(400, "invalid request body"));
            };
            match ui.choose_disk_directory(&initial) {
                Err(e) => Response::error(500, &e),
                Ok((path, cancelled)) => {
                    #[derive(Serialize)]
                    struct Chosen {
                        path: String,
                        cancelled: bool,
                    }
                    Response::json(&Chosen { path, cancelled })
                }
            }
        }
        "/api/disk/reveal" if post => {
            let target = match required_path(&r.body) {
                Ok(t) => t,
                Err(resp) => return Some(resp),
            };
            if !d.is_some_and(|d| paths::is_within_root(&d.status().root, &target)) {
                return Some(Response::error(400, "path outside active scan scope"));
            }
            if let Err(e) = std::fs::symlink_metadata(&target) {
                if e.kind() == std::io::ErrorKind::NotFound {
                    return Some(Response::error(404, "file not found"));
                }
                return Some(Response::error(400, &paths::os_error("lstat", &target, &e)));
            }
            let Some(ui) = ui else { return Some(Response::error(501, "reveal unavailable")) };
            match ui.reveal_in_finder(&target) {
                Err(e) => Response::error(500, &e),
                Ok(()) => Response::no_content(),
            }
        }
        "/api/disk/trash" if post => {
            let target = match required_path(&r.body) {
                Ok(t) => t,
                Err(resp) => return Some(resp),
            };
            let (Some(ui), Some(d)) = (ui, d) else {
                return Some(Response::error(501, "move to trash unavailable"));
            };
            let status = d.status();
            match status.files.iter().find(|f| f.path == target) {
                None => return Some(Response::error(404, "file not in scan results")),
                Some(_) if status.state == DiskScanState::Scanning => {
                    return Some(Response::error(409, "scan in progress"));
                }
                Some(f) if f.protected => return Some(Response::error(403, "protected path")),
                Some(_) => {}
            }
            if let Err(e) = ui.move_to_trash(&target) {
                return Some(json_error(500, "trash_failed", &e));
            }
            Response::json(&d.remove(&target).0)
        }
        _ => return None,
    })
}

/// The cleaned absolute {"path"} of a reveal or trash request.
fn required_path(body: &[u8]) -> Result<String, Response> {
    let path = match decode_object(body) {
        Ok(b @ Body::Object(_)) => b.string("path").map_err(|_| Response::error(400, "invalid request body"))?,
        _ => return Err(Response::error(400, "invalid request body")),
    };
    if path.is_empty() || path.contains('\0') || !paths::is_abs(&path) {
        return Err(Response::error(400, "invalid path"));
    }
    Ok(paths::clean(&path))
}

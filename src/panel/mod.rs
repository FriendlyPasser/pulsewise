//! Serves the shared pages and their HTTP API without a native UI dependency.

mod disk;
pub mod http;
mod locale;
mod messages;

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

pub use disk::DiskScannerApi;
pub use http::{Request, Response};
pub use locale::{Locale, system_locale};
use messages::{PanelMessages, messages_for_locale};

use crate::paths;
use crate::stats::{DiskActivity, IoRate, MemoryDetail, Snapshot};
use crate::update;

/// The window and application control needed by the panel.
pub trait Host: Send + Sync {
    fn fit_panel(&self, height: i64);
    fn open_memory(&self);
    fn open_disk(&self);
    fn quit(&self);
    /// Directory selection, reveal in Finder and Trash, for native hosts only.
    fn disk_ui(&self) -> Option<&dyn DiskUi> {
        None
    }
}

/// Implemented by native hosts that support directory selection dialogs,
/// revealing files in Finder, and moving files to the Trash.
pub trait DiskUi: Send + Sync {
    /// The chosen path, and whether the dialog was cancelled.
    fn choose_disk_directory(&self, initial: &str) -> Result<(String, bool), String>;
    fn reveal_in_finder(&self, path: &str) -> Result<(), String>;
    fn move_to_trash(&self, path: &str) -> Result<(), String>;
}

pub trait SnapshotSource: Send + Sync {
    fn latest(&self) -> Snapshot;
    fn memory_detail(&self) -> MemoryDetail;
    fn disk_activity(&self, window: Duration) -> DiskActivity;
    fn disk_rates(&self) -> Vec<IoRate>;
}

impl SnapshotSource for crate::stats::Sampler {
    fn latest(&self) -> Snapshot {
        crate::stats::Sampler::latest(self)
    }
    fn memory_detail(&self) -> MemoryDetail {
        crate::stats::Sampler::memory_detail(self)
    }
    fn disk_activity(&self, window: Duration) -> DiskActivity {
        crate::stats::Sampler::disk_activity(self, window)
    }
    fn disk_rates(&self) -> Vec<IoRate> {
        crate::stats::Sampler::disk_rates(self)
    }
}

/// The update capability consumed by the panel. restart installs and
/// schedules a relaunch; the handler quits the host only after it succeeds.
pub trait Updates: Send + Sync {
    fn status(&self) -> update::Status;
    fn check(&self);
    fn restart(&self) -> Result<(), String>;
    fn open_page(&self) -> Result<(), String>;
}

impl Updates for Arc<update::Updater> {
    fn status(&self) -> update::Status {
        update::Updater::status(self)
    }
    fn check(&self) {
        update::Updater::check(self)
    }
    fn restart(&self) -> Result<(), String> {
        update::Updater::restart(self)
    }
    fn open_page(&self) -> Result<(), String> {
        update::Updater::open_page(self)
    }
}

const ASSETS: &[(&str, &[u8])] = &[
    ("activity.js", include_bytes!("assets/activity.js")),
    ("app.css", include_bytes!("assets/app.css")),
    ("app.js", include_bytes!("assets/app.js")),
    ("detail-titlebar.html", include_bytes!("assets/detail-titlebar.html")),
    ("disk.html", include_bytes!("assets/disk.html")),
    ("disk.js", include_bytes!("assets/disk.js")),
    ("index.html", include_bytes!("assets/index.html")),
    ("memory.html", include_bytes!("assets/memory.html")),
    ("memory.js", include_bytes!("assets/memory.js")),
    ("shared.js", include_bytes!("assets/shared.js")),
];

fn asset(name: &str) -> Option<&'static [u8]> {
    ASSETS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// Serves the panel, memory detail, and disk detail pages from embedded
/// assets and their JSON API:
///
/// ```text
/// GET  /api/state        the latest sample
/// GET  /api/memory       per-application memory breakdown
/// POST /api/memory/open  opens the application memory detail window
/// GET  /api/disk         system disk capacity, presets, and latest large-file scan
/// GET  /api/disk/activity?window=5m   recent per-application disk I/O
/// POST /api/disk/open    opens the disk detail window
/// POST /api/disk/scan    starts an on-demand large-file scan
/// POST /api/disk/cancel  cancels the running large-file scan
/// POST /api/disk/choose  opens a native directory picker (native host only)
/// POST /api/disk/reveal  reveals a scanned file in Finder (native host only)
/// POST /api/disk/trash   moves a listed, unprotected file to the Trash (native host only)
/// POST /api/fit          {height}: the panel is sized to the page
/// POST /api/quit         quits the app
/// GET  /api/update       update status; POST /api/update/{check,restart,page}
/// ```
///
/// Updates and the disk scanner are optional; DiskUi comes from the host.
pub struct Handler {
    host: Arc<dyn Host>,
    source: Arc<dyn SnapshotSource>,
    disk: Option<Arc<dyn DiskScannerApi>>,
    updates: Option<Arc<dyn Updates>>,
    index_html: Vec<u8>,
    memory_html: Vec<u8>,
    disk_html: Vec<u8>,
}

impl Handler {
    pub fn new(
        host: Arc<dyn Host>,
        source: Arc<dyn SnapshotSource>,
        disk: Option<Arc<dyn DiskScannerApi>>,
        updates: Option<Arc<dyn Updates>>,
        loc: Locale,
    ) -> Handler {
        let msg = messages_for_locale(loc);
        Handler {
            host,
            source,
            disk,
            updates,
            index_html: render_html("index.html", msg),
            memory_html: render_html("memory.html", msg),
            disk_html: render_html("disk.html", msg),
        }
    }

    pub fn serve(&self, r: &Request) -> Response {
        let get = r.method == "GET" || r.method == "HEAD";
        let post = r.method == "POST";
        // Like Go's ServeMux, redirect to the cleaned path.
        let mut clean = paths::clean(&r.path);
        if r.path.ends_with('/') && clean != "/" {
            clean.push('/');
        }
        if !r.path.is_empty() && clean != r.path {
            let location = if r.query.is_empty() { clean } else { format!("{clean}?{}", r.query) };
            return Response::new(301).header("Location", &location);
        }
        match r.path.as_str() {
            "/" | "/index.html" if get => Response::html(&self.index_html),
            "/memory" | "/memory.html" if get => Response::html(&self.memory_html),
            "/disk" | "/disk.html" if get => Response::html(&self.disk_html),
            "/api/state" if get => {
                #[derive(Serialize)]
                struct State {
                    #[serde(flatten)]
                    snapshot: Snapshot,
                    #[serde(rename = "diskIO")]
                    disk_io: Vec<IoRate>,
                }
                Response::json(&State { snapshot: self.source.latest(), disk_io: self.source.disk_rates() })
            }
            "/api/memory" if get => Response::json(&self.source.memory_detail()),
            "/api/memory/open" if post => {
                self.host.open_memory();
                Response::no_content()
            }
            "/api/disk/open" if post => {
                self.host.open_disk();
                Response::no_content()
            }
            "/api/fit" if post => match http::decode_object(&r.body) {
                Ok(b @ http::Body::Object(_)) => match b.int("height") {
                    Ok(h) if h > 0 => {
                        self.host.fit_panel(h);
                        Response::no_content()
                    }
                    _ => Response::error(400, "height"),
                },
                _ => Response::error(400, "height"),
            },
            "/api/quit" if post => {
                let host = self.host.clone();
                Response::no_content().then(move || host.quit())
            }
            "/api/update" if get => match &self.updates {
                None => Response::json(&update::Status { state: update::State::Off, ..Default::default() }),
                Some(u) => Response::json(&u.status()),
            },
            "/api/update/check" if post && self.updates.is_some() => {
                self.updates.as_ref().unwrap().check();
                Response::no_content()
            }
            "/api/update/restart" if post && self.updates.is_some() => match self.updates.as_ref().unwrap().restart() {
                Err(e) => Response::error(409, &e),
                Ok(()) => {
                    let host = self.host.clone();
                    Response::no_content().then(move || host.quit())
                }
            },
            "/api/update/page" if post && self.updates.is_some() => match self.updates.as_ref().unwrap().open_page() {
                Err(e) => Response::error(409, &e),
                Ok(()) => Response::no_content(),
            },
            path => match disk::serve(self, r, path) {
                Some(resp) => resp,
                None => serve_file(path),
            },
        }
    }
}

/// Go's http.FileServer over the embedded assets directory.
fn serve_file(path: &str) -> Response {
    let name = path.trim_start_matches('/');
    match asset(name) {
        Some(body) if !name.is_empty() => {
            let ct = match paths::ext(name) {
                ".css" => "text/css; charset=utf-8",
                ".js" => "text/javascript; charset=utf-8",
                ".html" => "text/html; charset=utf-8",
                _ => "application/octet-stream",
            };
            let mut r = Response::new(200).header("Accept-Ranges", "bytes").header("Content-Type", ct);
            r.body = body.to_vec();
            r
        }
        _ => Response::error(404, "404 page not found"),
    }
}

/// Renders a page template: {{.Field}} becomes the escaped message and
/// {{template "name" .}} the rendered partial, as Go's html/template does.
fn render_html(name: &str, msg: &PanelMessages) -> Vec<u8> {
    let src = std::str::from_utf8(asset(name).expect("embedded template")).expect("UTF-8 template");
    let mut out = String::with_capacity(src.len() + 1024);
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("}}").expect("unterminated action") + start;
        let action = rest[start + 2..end].trim();
        if let Some(field) = action.strip_prefix('.') {
            let value = msg.get(field).unwrap_or_else(|| panic!("{name}: unknown field {field}"));
            out.push_str(&escape_html(value));
        } else if let Some(partial) = action.strip_prefix("template ") {
            let partial = partial.trim().trim_end_matches('.').trim().trim_matches('"');
            out.push_str(std::str::from_utf8(&render_html(partial, msg)).unwrap());
        } else {
            panic!("{name}: unsupported action {action}");
        }
        rest = &rest[end + 2..];
    }
    out.push_str(rest);
    out.into_bytes()
}

/// html/template's escaper for text and quoted attribute values.
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '"' => out.push_str("&#34;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '+' => out.push_str("&#43;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;

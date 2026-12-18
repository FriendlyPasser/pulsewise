//! Runs the panel in a browser without loading a native UI host.

use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;

use crate::ctx::Context;
use crate::log::logf;
use crate::panel::{self, Handler, Host, Request, Response};
use crate::stats::{DiskScanner, Sampler};

struct BrowserHost {
    quit: Context,
}

impl Host for BrowserHost {
    fn fit_panel(&self, _: i64) {} // A browser has no native panel to resize.
    fn open_memory(&self) {} // The browser user can open /memory directly.
    fn open_disk(&self) {} // The browser user can open /disk directly.
    fn quit(&self) {
        self.quit.cancel();
    }
}

/// Runs until the panel requests a quit or the server fails.
pub fn serve(addr: &str) -> Result<(), String> {
    let sock = addr
        .to_socket_addrs()
        .map_err(|e| format!("listen tcp {addr}: {e}"))?
        .next()
        .ok_or_else(|| format!("listen tcp {addr}: no address"))?;
    let server = Arc::new(tiny_http::Server::http(sock).map_err(|e| format!("listen tcp {addr}: {e}"))?);
    let ctx = Context::new();
    let sampler = Sampler::new(Duration::from_secs(1));
    {
        let (sampler, ctx) = (sampler.clone(), ctx.clone());
        std::thread::spawn(move || sampler.run(&ctx));
    }
    let disk_scanner = DiskScanner::new(&ctx);
    let host = Arc::new(BrowserHost { quit: ctx.clone() });
    let handler = Arc::new(Handler::new(host, sampler, Some(Arc::new(disk_scanner)), None, panel::system_locale()));
    {
        let (server, ctx) = (server.clone(), ctx.clone());
        std::thread::spawn(move || {
            ctx.wait();
            // Let the quit response finish before closing the listener.
            std::thread::sleep(Duration::from_millis(50));
            server.unblock();
        });
    }
    let local = server.server_addr().to_ip().map(|a| a.to_string()).unwrap_or_else(|| addr.to_string());
    logf!("pulsewise: serving the panel at http://{local}");
    for req in server.incoming_requests() {
        let handler = handler.clone();
        std::thread::spawn(move || respond(&handler, req));
    }
    ctx.cancel();
    Ok(())
}

fn respond(handler: &Handler, mut req: tiny_http::Request) {
    let mut body = Vec::new();
    let _ = req.as_reader().read_to_end(&mut body);
    let method = req.method().as_str().to_string();
    let mut resp = handler.serve(&Request::new(&method, req.url(), body));
    let after = resp.after.take();
    let _ = req.respond(to_tiny(resp, method == "HEAD"));
    if let Some(after) = after {
        after();
    }
}

fn to_tiny(resp: Response, head: bool) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let len = resp.body.len();
    let body = if head || resp.status == 204 { Vec::new() } else { resp.body };
    let mut out = tiny_http::Response::new(
        tiny_http::StatusCode(resp.status),
        Vec::new(),
        std::io::Cursor::new(body),
        Some(if head {
            len
        } else if resp.status == 204 {
            0
        } else {
            len
        }),
        None,
    );
    for (k, v) in resp.headers {
        if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            out.add_header(h);
        }
    }
    out
}

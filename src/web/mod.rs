//! Runs the panel in a browser without loading a native UI host.

use std::convert::Infallible;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;
use tokio::sync::Notify;

use crate::ctx::Context;
use crate::log::logf;
use crate::panel::http::MAX_BODY_BYTES;
use crate::panel::{self, Handler, Host, Request, Response};
use crate::stats::{DiskScanner, Sampler};

struct BrowserHost {
    quit: Notify,
}

impl Host for BrowserHost {
    fn fit_panel(&self, _: i64) {} // A browser has no native panel to resize.
    fn open_memory(&self) {} // The browser user can open /memory directly.
    fn open_disk(&self) {} // The browser user can open /disk directly.
    fn quit(&self) {
        self.quit.notify_one();
    }
}

// Go's net.Listen accepts ":port" for all interfaces. Prefer a dual-stack
// listener and fall back to IPv4 on hosts without IPv6.
fn listen_addresses(addr: &str) -> std::io::Result<Vec<SocketAddr>> {
    if let Some(port) = addr.strip_prefix(':').and_then(|s| s.parse::<u16>().ok()) {
        return Ok(vec![SocketAddr::from(([0u16; 8], port)), SocketAddr::from(([0; 4], port))]);
    }
    addr.to_socket_addrs().map(Iterator::collect)
}

/// Runs until the panel requests a quit or the server fails.
#[tokio::main(flavor = "current_thread")]
pub async fn serve(addr: &str) -> Result<(), String> {
    let listen_error = |e| format!("listen tcp {addr}: {e}");
    let addresses = listen_addresses(addr).map_err(listen_error)?;
    let listener = TcpListener::bind(&addresses[..]).await.map_err(listen_error)?;
    let local = listener.local_addr().map_err(listen_error)?;
    let ctx = Context::new();
    let sampler = Sampler::new(Duration::from_secs(1));
    {
        let (sampler, ctx) = (sampler.clone(), ctx.clone());
        std::thread::spawn(move || sampler.run(&ctx));
    }
    let disk_scanner = DiskScanner::new(&ctx);
    let host = Arc::new(BrowserHost { quit: Notify::new() });
    let handler =
        Arc::new(Handler::new(host.clone(), sampler, Some(Arc::new(disk_scanner)), None, panel::system_locale()));
    let graceful = GracefulShutdown::new();
    logf!("pulsewise: serving the panel at http://{local}");
    let result = loop {
        tokio::select! {
            _ = host.quit.notified() => break Ok(()),
            accepted = listener.accept() => {
                let (stream, _) = match accepted {
                    Ok(pair) => pair,
                    Err(e) => break Err(format!("accept tcp {local}: {e}")),
                };
                let handler = handler.clone();
                let service = service_fn(move |req| respond(handler.clone(), req));
                let conn = http1::Builder::new().serve_connection(TokioIo::new(stream), service);
                tokio::spawn(graceful.watch(conn));
            }
        }
    };
    drop(listener);
    ctx.cancel();
    // Flush the quit response without waiting forever on an idle client.
    let _ = tokio::time::timeout(Duration::from_secs(1), graceful.shutdown()).await;
    result
}

async fn read_request(req: hyper::Request<Incoming>) -> Result<Request, Response> {
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let mut request = Request::new(req.method().as_str(), target, Vec::new());
    let mut body = req.into_body();
    let too_large = || Response::error(413, "request body too large");
    if body.size_hint().lower() > MAX_BODY_BYTES as u64 {
        return Err(too_large());
    }
    if !request.reads_json() {
        return Ok(request);
    }
    // Also enforce the limit for chunked requests without Content-Length.
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| Response::error(400, "invalid request body"))?;
        if let Some(data) = frame.data_ref() {
            if data.len() > MAX_BODY_BYTES - request.body.len() {
                return Err(too_large());
            }
            request.body.extend_from_slice(data);
        }
    }
    Ok(request)
}

async fn respond(
    handler: Arc<Handler>,
    req: hyper::Request<Incoming>,
) -> Result<hyper::Response<Full<Bytes>>, Infallible> {
    let mut resp = match read_request(req).await {
        // Sampling processes and inspecting directories can block.
        Ok(request) => tokio::task::spawn_blocking(move || handler.serve(&request))
            .await
            .unwrap_or_else(|_| Response::error(500, "request failed")),
        Err(e) => e,
    };
    let mut out = hyper::Response::new(Full::new(Bytes::from(resp.body)));
    *out.status_mut() = hyper::StatusCode::from_u16(resp.status).expect("valid panel status");
    for (name, value) in resp.headers {
        if let (Ok(k), Ok(v)) = (name.parse::<hyper::header::HeaderName>(), value.parse()) {
            out.headers_mut().insert(k, v);
        }
    }
    if let Some(after) = resp.after.take() {
        after();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_host_listens_on_all_interfaces() {
        for port in [0, 8765] {
            let addresses = listen_addresses(&format!(":{port}")).unwrap();
            assert!(addresses.iter().any(SocketAddr::is_ipv4));
            assert!(addresses.iter().any(SocketAddr::is_ipv6));
            assert!(addresses.iter().all(|a| a.ip().is_unspecified() && a.port() == port));
        }
        for addr in ["127.0.0.1:8765", "[::1]:8765"] {
            assert_eq!(listen_addresses(addr).unwrap(), vec![addr.parse::<SocketAddr>().unwrap()]);
        }
        assert!(listen_addresses(":65536").is_err());
    }
}

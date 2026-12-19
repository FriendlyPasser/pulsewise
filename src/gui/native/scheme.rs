//! pulsewise://localhost/ serves the panel's pages and API to the web views.
//!
//! WebKit calls in on the main thread. Each request is served on its own
//! thread, as Go served each in a goroutine, and answered back on the main
//! thread unless WebKit stopped the task first.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, MainThreadMarker, Message};
use objc2_foundation::{NSData, NSDictionary, NSHTTPURLResponse, NSInputStream, NSString};
use objc2_web_kit::WKURLSchemeTask;

use crate::panel::{Handler, Request, Response};

pub const SCHEME: &str = "pulsewise";
pub const ORIGIN: &str = "pulsewise://localhost";

static HANDLER: OnceLock<Arc<Handler>> = OnceLock::new();

pub fn set_handler(handler: Arc<Handler>) {
    let _ = HANDLER.set(handler);
}

type Task = Retained<ProtocolObject<dyn WKURLSchemeTask>>;

// WebKit may reuse a stopped task's address while its worker is still running.
// Only the matching generation can take a task out of the main-thread map.
struct TaskId {
    address: usize,
    generation: u64,
}

struct PendingTasks<T> {
    generation: u64,
    active: HashMap<usize, (u64, T)>,
}

impl<T> PendingTasks<T> {
    fn new() -> Self {
        Self { generation: 0, active: HashMap::new() }
    }

    fn start(&mut self, address: usize, task: T) -> TaskId {
        self.generation = self.generation.wrapping_add(1);
        self.active.insert(address, (self.generation, task));
        TaskId { address, generation: self.generation }
    }

    fn stop(&mut self, address: usize) {
        self.active.remove(&address);
    }

    fn finish(&mut self, id: TaskId) -> Option<T> {
        if self.active.get(&id.address)?.0 != id.generation {
            return None;
        }
        self.active.remove(&id.address).map(|(_, task)| task)
    }
}

thread_local! {
    static TASKS: RefCell<PendingTasks<Task>> = RefCell::new(PendingTasks::new());
}

fn key(task: &ProtocolObject<dyn WKURLSchemeTask>) -> usize {
    task as *const ProtocolObject<dyn WKURLSchemeTask> as *const () as usize
}

pub fn start(task: &ProtocolObject<dyn WKURLSchemeTask>) {
    let Some(handler) = HANDLER.get().cloned() else { return };
    let request = unsafe { task.request() };
    let method = request.HTTPMethod().map_or_else(|| "GET".to_string(), |m| m.to_string());
    let target =
        request.URL().and_then(|u| u.absoluteString()).map(|s| target_of(&s.to_string())).unwrap_or_else(|| "/".into());
    let body = match request.HTTPBody() {
        Some(data) => data.to_vec(),
        None => request.HTTPBodyStream().map(|s| read_stream(&s)).unwrap_or_default(),
    };
    let id = TASKS.with(|t| t.borrow_mut().start(key(task), task.retain()));
    std::thread::spawn(move || {
        let response = handler.serve(&Request::new(&method, &target, body));
        dispatch2::DispatchQueue::main().exec_async(move || respond(id, &target, response));
    });
}

pub fn stop(task: &ProtocolObject<dyn WKURLSchemeTask>) {
    TASKS.with(|t| t.borrow_mut().stop(key(task)));
}

/// The path and query of a pulsewise:// URL, as an HTTP request target.
fn target_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split_once('#').map_or(rest, |(r, _)| r);
    match rest.find('/') {
        Some(i) => rest[i..].to_string(),
        None => match rest.find('?') {
            Some(i) => format!("/{}", &rest[i..]),
            None => "/".into(),
        },
    }
}

fn read_stream(stream: &NSInputStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    unsafe {
        stream.open();
        loop {
            let n = stream.read_maxLength(std::ptr::NonNull::new_unchecked(buf.as_mut_ptr()), buf.len());
            if n <= 0 || out.len() > 1 << 21 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
        stream.close();
    }
    out
}

fn respond(id: TaskId, target: &str, mut response: Response) {
    let _mtm = MainThreadMarker::new().expect("main thread");
    let task = TASKS.with(|t| t.borrow_mut().finish(id));
    if let Some(task) = task {
        let url = objc2_foundation::NSURL::URLWithString(&NSString::from_str(&format!("{ORIGIN}{target}")));
        let mut names = Vec::new();
        let mut values = Vec::new();
        for (k, v) in &response.headers {
            names.push(NSString::from_str(k));
            values.push(NSString::from_str(v));
        }
        let names_ref: Vec<&NSString> = names.iter().map(|n| &**n).collect();
        let values_ref: Vec<&NSString> = values.iter().map(|v| &**v).collect();
        let headers = NSDictionary::from_slices(&names_ref, &values_ref);
        if let Some(url) = url {
            let http = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                NSHTTPURLResponse::alloc(),
                &url,
                response.status as isize,
                Some(&NSString::from_str("HTTP/1.1")),
                Some(&headers),
            );
            if let Some(http) = http {
                unsafe {
                    task.didReceiveResponse(&http);
                    task.didReceiveData(&NSData::with_bytes(&response.body));
                    task.didFinish();
                }
            }
        }
    }
    // Go ran this after the reply was written, on its own goroutine.
    if let Some(after) = response.after.take() {
        std::thread::spawn(after);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn late_response_cannot_take_a_reused_task_address() {
        let mut tasks = super::PendingTasks::new();
        let old = tasks.start(1, "/api/memory");
        tasks.stop(1);
        let new = tasks.start(1, "/api/state");
        let other = tasks.start(2, "/api/update");
        assert_eq!(tasks.finish(old), None);
        assert_eq!(tasks.finish(new), Some("/api/state"));
        assert_eq!(tasks.finish(other), Some("/api/update"));
    }

    #[test]
    fn targets() {
        use super::target_of;
        assert_eq!(target_of("pulsewise://localhost/"), "/");
        assert_eq!(target_of("pulsewise://localhost"), "/");
        assert_eq!(target_of("pulsewise://localhost/api/disk?x=1#top"), "/api/disk?x=1");
        assert_eq!(target_of("pulsewise://localhost?x=1"), "/?x=1");
    }
}

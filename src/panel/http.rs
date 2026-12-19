//! The panel's transport-neutral HTTP model, shared by the browser server and
//! the native webview's URL scheme handler, with Go net/http's wire details.

use serde::Serialize;
use serde_json::Value;

pub const MAX_BODY_BYTES: usize = 1 << 20;

pub struct Request {
    pub method: String,
    /// The path without its query, percent-decoded.
    pub path: String,
    pub query: String,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, target: &str, body: Vec<u8>) -> Request {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Request { method: method.to_string(), path: percent_decode(path, false), query: query.to_string(), body }
    }

    pub fn reads_json(&self) -> bool {
        self.method == "POST"
            && matches!(
                self.path.as_str(),
                "/api/fit" | "/api/disk/scan" | "/api/disk/choose" | "/api/disk/reveal" | "/api/disk/trash"
            )
    }

    /// The first value of a query parameter, like Go's URL.Query().Get.
    pub fn query_value(&self, key: &str) -> String {
        for pair in self.query.split(['&', ';']) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            if percent_decode(k, true) == key {
                return percent_decode(v, true);
            }
        }
        String::new()
    }
}

pub fn percent_decode(s: &str, plus_is_space: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match (hex(b[i + 1]), hex(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' if plus_is_space => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

pub type After = Box<dyn FnOnce() + Send>;

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Runs once the response has been sent, like a goroutine started by the
    /// handler after it wrote its reply.
    pub after: Option<After>,
}

impl Response {
    pub fn new(status: u16) -> Response {
        Response { status, headers: Vec::new(), body: Vec::new(), after: None }
    }

    pub fn header(mut self, k: &str, v: &str) -> Response {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    pub fn no_content() -> Response {
        Response::new(204)
    }

    /// Go's http.Error.
    pub fn error(status: u16, msg: &str) -> Response {
        let mut r = Response::new(status)
            .header("Content-Type", "text/plain; charset=utf-8")
            .header("X-Content-Type-Options", "nosniff");
        r.body = format!("{msg}\n").into_bytes();
        r
    }

    pub fn json<T: Serialize>(v: &T) -> Response {
        Response::json_status(200, v)
    }

    pub fn json_status<T: Serialize>(status: u16, v: &T) -> Response {
        let mut r =
            Response::new(status).header("Content-Type", "application/json").header("Cache-Control", "no-store");
        r.body = encode_json(v);
        r
    }

    pub fn html(body: &[u8]) -> Response {
        let mut r = Response::new(200).header("Content-Type", "text/html; charset=utf-8");
        r.body = body.to_vec();
        r
    }

    pub fn then(mut self, f: impl FnOnce() + Send + 'static) -> Response {
        self.after = Some(Box::new(f));
        self
    }

    #[cfg(test)]
    pub fn header_value(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
}

/// JSON as Go's json.Encoder writes it: floats in Go's shortest form, <, >, &,
/// U+2028 and U+2029 escaped, and a trailing newline.
pub fn encode_json<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, GoFormatter);
    if v.serialize(&mut ser).is_err() {
        return Vec::new();
    }
    let s = String::from_utf8(out).unwrap_or_default();
    let mut escaped = String::with_capacity(s.len() + 1);
    for c in s.chars() {
        match c {
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            c => escaped.push(c),
        }
    }
    escaped.push('\n');
    escaped.into_bytes()
}

struct GoFormatter;

impl serde_json::ser::Formatter for GoFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f64) -> std::io::Result<()> {
        w.write_all(go_float(v).as_bytes())
    }

    fn write_f32<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f32) -> std::io::Result<()> {
        w.write_all(go_float(v as f64).as_bytes())
    }
}

/// Go encoding/json's float64 text.
pub(crate) fn go_float(v: f64) -> String {
    if !v.is_finite() {
        return "null".into();
    }
    let abs = v.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let s = format!("{v:e}");
        return match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        };
    }
    format!("{v}")
}

/// A request body decoded the way Go's json.Decoder fills a struct: the first
/// JSON value, which must be an object or null; trailing data is ignored.
pub enum Body {
    Empty,
    Object(serde_json::Map<String, Value>),
}

pub fn decode_object(body: &[u8]) -> Result<Body, ()> {
    let body = &body[..body.len().min(MAX_BODY_BYTES)];
    let mut values = serde_json::Deserializer::from_slice(body).into_iter::<Value>();
    match values.next() {
        None => Ok(Body::Empty),
        Some(Ok(Value::Object(m))) => Ok(Body::Object(m)),
        Some(Ok(Value::Null)) => Ok(Body::Object(Default::default())),
        _ => Err(()),
    }
}

impl Body {
    /// A field by Go's matching rule: exact name first, then case-insensitive.
    fn field(&self, name: &str) -> Option<&Value> {
        let Body::Object(m) = self else { return None };
        m.get(name).or_else(|| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
    }

    /// A string field; null and absence are "". Other types are an error.
    pub fn string(&self, name: &str) -> Result<String, ()> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.clone()),
            _ => Err(()),
        }
    }

    /// An int field; null and absence are 0. Fractions and other types are errors.
    pub fn int(&self, name: &str) -> Result<i64, ()> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Number(n)) => n.as_i64().ok_or(()),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_floats() {
        for (v, want) in [
            (100.0, "100"),
            (0.5, "0.5"),
            (-0.0, "-0"),
            (1e-7, "1e-7"),
            (1.5e-10, "1.5e-10"),
            (1e21, "1e+21"),
            (123456789.125, "123456789.125"),
            (1e20, "100000000000000000000"),
        ] {
            assert_eq!(go_float(v), want);
        }
    }

    #[test]
    fn json_is_html_safe() {
        assert_eq!(encode_json(&"<a&b>\u{2028}"), b"\"\\u003ca\\u0026b\\u003e\\u2028\"\n");
        assert_eq!(encode_json(&serde_json::json!({"x": 2.0, "y": [1.5]})), b"{\"x\":2,\"y\":[1.5]}\n");
    }

    #[test]
    fn decode_bodies() {
        assert!(matches!(decode_object(b""), Ok(Body::Empty)));
        assert!(matches!(decode_object(b"  \n"), Ok(Body::Empty)));
        assert!(decode_object(b"{broken").is_err());
        assert!(decode_object(b"[1]").is_err());
        let b = decode_object(br#"{"Height": 440} trailing"#).unwrap();
        assert_eq!(b.int("height"), Ok(440));
        let b = decode_object(br#"{"height":"440"}"#).unwrap();
        assert!(b.int("height").is_err());
        assert!(decode_object(br#"{"height":4.5}"#).unwrap().int("height").is_err());
        assert_eq!(decode_object(b"null").unwrap().string("root"), Ok(String::new()));
    }

    #[test]
    fn queries() {
        let r = Request::new("GET", "/api/disk/activity?window=5m&x=1", Vec::new());
        assert_eq!((r.path.as_str(), r.query_value("window").as_str()), ("/api/disk/activity", "5m"));
        assert_eq!(Request::new("GET", "/a%20b?q=a+b%21", Vec::new()).query_value("q"), "a b!");
        assert_eq!(percent_decode("/a%20b", false), "/a b");
    }
}

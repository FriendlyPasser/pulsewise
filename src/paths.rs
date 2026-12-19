//! Lexical path helpers with Go's path/filepath semantics, so scan roots,
//! reveal and trash checks normalize paths exactly as before.

/// Go's filepath.Clean for Unix paths.
pub fn clean(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let rooted = path.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !rooted {
                    out.push("..");
                }
            }
            p => out.push(p),
        }
    }
    let joined = out.join("/");
    match (rooted, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        (false, false) => joined,
    }
}

pub fn is_abs(path: &str) -> bool {
    path.starts_with('/')
}

/// Go's filepath.Join: joins non-empty elements and cleans the result.
pub fn join(parts: &[&str]) -> String {
    let joined: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if joined.is_empty() {
        return String::new();
    }
    clean(&joined.join("/"))
}

/// Go's filepath.Dir.
pub fn dir(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => clean(&path[..=i]),
        None => ".".into(),
    }
}

/// Go's filepath.Base.
pub fn base(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".into();
    }
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].into(),
        None => trimmed.into(),
    }
}

/// Go's filepath.Ext.
pub fn ext(path: &str) -> &str {
    let b = path.rfind('/').map_or(0, |i| i + 1);
    match path[b..].rfind('.') {
        Some(i) => &path[b + i..],
        None => "",
    }
}

/// Whether target is root or inside it, after cleaning both (Go's filepath.Rel
/// check for absolute paths).
pub fn is_within_root(root: &str, target: &str) -> bool {
    if root.is_empty() || target.is_empty() {
        return false;
    }
    let (root, target) = (clean(root), clean(target));
    if is_abs(&root) != is_abs(&target) {
        return false;
    }
    root == "/" || target == root || target.starts_with(&format!("{root}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_matches_go() {
        for (input, want) in [
            ("", "."),
            ("/", "/"),
            ("//a//b/", "/a/b"),
            ("/Users/demo/../../Library/x.bin", "/Library/x.bin"),
            ("/../a", "/a"),
            ("a/../..", ".."),
            ("./a/./b", "a/b"),
            ("/a/b/..", "/a"),
        ] {
            assert_eq!(clean(input), want, "{input}");
        }
        assert_eq!(join(&["/home", "~/x"[1..].as_ref()]), "/home/x");
        assert_eq!(dir("/a/b/c"), "/a/b");
        assert_eq!(dir("/a"), "/");
        assert_eq!(base("/a/b.app/"), "b.app");
        assert_eq!(ext("/a/b.app"), ".app");
        assert!(is_within_root("/a", "/a/b"));
        assert!(is_within_root("/a", "/a"));
        assert!(!is_within_root("/a", "/ab"));
        assert!(!is_within_root("/a/b", "/a/b/../c"));
        assert!(is_within_root("/", "/x"));
        assert!(!is_within_root("", "/x"));
    }
}

/// Formats an OS error the way Go's *PathError prints: "op path: message",
/// with the system's lower-case errno text.
pub fn os_error(op: &str, path: &str, err: &std::io::Error) -> String {
    format!("{op} {path}: {}", errno_text(err))
}

pub fn errno_text(err: &std::io::Error) -> String {
    match err.raw_os_error() {
        Some(code) => {
            // SAFETY: strerror returns a static, NUL-terminated string.
            let msg = unsafe { std::ffi::CStr::from_ptr(libc::strerror(code)) }.to_string_lossy().into_owned();
            let mut chars = msg.chars();
            match chars.next() {
                Some(first) => first.to_lowercase().chain(chars).collect(),
                None => msg,
            }
        }
        None => err.to_string(),
    }
}

/// Go's time.ParseDuration, in nanoseconds: "300ms", "1.5h", "2h45m".
pub fn parse_duration_nanos(s: &str) -> Option<i128> {
    let (neg, mut rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if rest == "0" {
        return Some(0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut total: f64 = 0.0;
    let mut exact: i128 = 0;
    while !rest.is_empty() {
        let num_end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        let num = &rest[..num_end];
        if num.is_empty() || num == "." || num.matches('.').count() > 1 {
            return None;
        }
        rest = &rest[num_end..];
        let unit_end = rest.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(rest.len());
        let unit: i128 = match &rest[..unit_end] {
            "ns" => 1,
            "us" | "µs" | "μs" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => return None,
        };
        rest = &rest[unit_end..];
        match num.split_once('.') {
            None => exact += num.parse::<i128>().ok()? * unit,
            Some((whole, frac)) => {
                let w: i128 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
                exact += w * unit;
                if !frac.is_empty() {
                    total += format!("0.{frac}").parse::<f64>().ok()? * unit as f64;
                }
            }
        }
    }
    let v = exact + total as i128;
    if v > i64::MAX as i128 {
        return None;
    }
    Some(if neg { -v } else { v })
}

/// A positive Go duration string as a Duration.
pub fn parse_duration(s: &str) -> Option<std::time::Duration> {
    parse_duration_nanos(s).filter(|n| *n >= 0).map(|n| std::time::Duration::from_nanos(n as u64))
}

#[cfg(test)]
mod duration_tests {
    use super::*;

    #[test]
    fn go_durations() {
        let m = 60_000_000_000i128;
        assert_eq!(parse_duration_nanos("1m"), Some(m));
        assert_eq!(parse_duration_nanos("60s"), Some(m));
        assert_eq!(parse_duration_nanos("24h"), Some(1440 * m));
        assert_eq!(parse_duration_nanos("1h30m"), Some(90 * m));
        assert_eq!(parse_duration_nanos("1.5m"), Some(90_000_000_000));
        assert_eq!(parse_duration_nanos("0"), Some(0));
        for bad in ["", "yesterday", "1", "m", "1x", ".m", "1..2s"] {
            assert_eq!(parse_duration_nanos(bad), None, "{bad}");
        }
    }
}

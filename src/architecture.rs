//! Keeps the dependency rules executable: neither core module may use a host,
//! and the browser and API code stay testable without the native shell.

#[test]
fn module_boundaries() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let allowed: &[(&str, &[&str])] = &[
        ("stats", &[]),
        ("update", &[]),
        ("panel", &["stats", "update"]),
        ("web", &["panel", "stats"]),
        ("gui", &["panel", "stats", "update"]),
    ];
    let shared = ["ctx", "paths", "log"];
    for (module, deps) in allowed {
        let mut stack = vec![std::path::PathBuf::from(format!("{root}/{module}"))];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                for (i, line) in src.lines().enumerate() {
                    let mut rest = line;
                    while let Some(at) = rest.find("crate::") {
                        let tail = &rest[at + 7..];
                        let name: String = tail.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                        rest = &tail[name.len()..];
                        if name == *module || shared.contains(&name.as_str()) {
                            continue;
                        }
                        assert!(
                            deps.contains(&name.as_str()),
                            "{}:{}: {module} uses crate::{name}",
                            path.display(),
                            i + 1
                        );
                    }
                    for native in ["objc2", "block2", "dispatch2"] {
                        if *module != "gui"
                            && (line.contains(&format!("use {native}")) || line.contains(&format!("{native}::")))
                        {
                            panic!("{}:{}: only gui may use {native}", path.display(), i + 1);
                        }
                    }
                }
            }
        }
    }
}

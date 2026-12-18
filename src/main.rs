//! Pulsewise shows the Mac's CPU, GPU, memory, disk and network in the menu bar.
// The menu bar app, and much of what it alone uses, is macOS only.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

mod ctx;
mod gui;
mod log;
mod panel;
mod paths;
mod stats;
pub(crate) mod update;
mod web;

#[cfg(test)]
mod architecture;

const WEB_USAGE: &str = "serve the panel to a browser at this address (e.g. 127.0.0.1:8765) instead of the menu bar";

fn usage(program: &str) -> String {
    format!("Usage of {program}:\n  -web string\n    \t{WEB_USAGE}\n")
}

/// Parses the command line the way Go's flag package did: -web addr,
/// --web addr, -web=addr, and -h or -help for usage.
fn parse_args(args: &[String]) -> Result<Option<String>, (i32, String)> {
    let program = args.first().map(String::as_str).unwrap_or("pulsewise");
    let mut web = None;
    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" || !arg.starts_with('-') || arg == "-" {
            break;
        }
        let name = arg.trim_start_matches('-');
        let (name, value) = match name.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (name, None),
        };
        match name {
            "h" | "help" => return Err((0, usage(program))),
            "web" => {
                let v = match value {
                    Some(v) => v,
                    None => {
                        i += 1;
                        match args.get(i) {
                            Some(v) => v.clone(),
                            None => return Err((2, format!("flag needs an argument: -web\n{}", usage(program)))),
                        }
                    }
                };
                web = Some(v);
            }
            _ => return Err((2, format!("flag provided but not defined: -{name}\n{}", usage(program)))),
        }
        i += 1;
    }
    Ok(web.filter(|w| !w.is_empty()))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let web = match parse_args(&args) {
        Ok(w) => w,
        Err((code, text)) => {
            eprint!("{text}");
            std::process::exit(code);
        }
    };
    let result = match web {
        Some(addr) => web::serve(&addr),
        None => run_gui(),
    };
    if let Err(e) = result {
        log::logf!("{e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
fn run_gui() -> Result<(), String> {
    gui::run()
}

#[cfg(not(target_os = "macos"))]
fn run_gui() -> Result<(), String> {
    Err("the menu bar app runs only on macOS; use -web to serve the panel to a browser".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flags() {
        assert_eq!(parse_args(&args(&["p"])), Ok(None));
        assert_eq!(parse_args(&args(&["p", "-web", "127.0.0.1:0"])), Ok(Some("127.0.0.1:0".into())));
        assert_eq!(parse_args(&args(&["p", "--web=127.0.0.1:1"])), Ok(Some("127.0.0.1:1".into())));
        assert_eq!(parse_args(&args(&["p", "-h"])).unwrap_err().0, 0);
        assert_eq!(parse_args(&args(&["p", "-x"])).unwrap_err().0, 2);
        assert_eq!(parse_args(&args(&["p", "-web"])).unwrap_err().0, 2);
    }
}

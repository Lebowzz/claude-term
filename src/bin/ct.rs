//! `ct` — helper CLI shipped with claude-term.
//!
//!   ct hook                      (internal) reads a Claude Code hook payload on stdin, forwards it to the terminal
//!   ct ctl split [h|v] [CMD...]  open a new pane beside this one (optionally running CMD)
//!   ct ctl run [--name N] CMD... open a side pane running CMD (dev server, tests, logs…)
//!   ct ctl notify MESSAGE        raise a notification in the terminal's overview
//!   ct ctl title TEXT            rename this pane
//!   ct ctl focus                 focus this pane
//!   ct info                      show whether we are inside claude-term

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::PathBuf;

fn dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_TERM_DIR").map(PathBuf::from)
}

fn pane() -> u64 {
    std::env::var("CLAUDE_TERM_PANE").ok().and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn append(file: PathBuf, line: String) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file) {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(d) = dir() else {
        if args.first().map(|s| s.as_str()) == Some("info") {
            println!("not running inside claude-term");
        } else if args.first().map(|s| s.as_str()) != Some("hook") {
            eprintln!("ct: not running inside claude-term (CLAUDE_TERM_DIR unset)");
            std::process::exit(1);
        }
        return;
    };
    match args.first().map(|s| s.as_str()) {
        Some("hook") => {
            let mut s = String::new();
            let _ = std::io::stdin().read_to_string(&mut s);
            let payload: serde_json::Value = serde_json::from_str(&s).unwrap_or(serde_json::Value::Null);
            let line = serde_json::json!({ "pane": pane(), "p": payload }).to_string();
            append(d.join("events").join(format!("{}.jsonl", pane())), line);
        }
        Some("ctl") => {
            let rest = &args[1..];
            if rest.is_empty() {
                eprintln!("usage: ct ctl <split|run|notify|title|focus> ...");
                std::process::exit(2);
            }
            let line = serde_json::json!({ "pane": pane(), "cmd": rest[0], "args": &rest[1..] }).to_string();
            append(d.join("ctl.jsonl"), line);
            println!("ok");
        }
        Some("info") => {
            println!("inside claude-term, pane {}", pane());
        }
        _ => {
            eprintln!("usage: ct <hook|ctl|info>");
            std::process::exit(2);
        }
    }
}

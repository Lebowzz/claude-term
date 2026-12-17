//! `scut` — helper CLI shipped with scuttle.
//!
//!   scut hook                      (internal) reads a Claude Code hook payload on stdin, forwards it to the terminal
//!   scut ctl split [h|v] [CMD...]  open a new pane beside this one (optionally running CMD)
//!   scut ctl run [--name N] CMD... open a side pane running CMD (dev server, tests, logs…)
//!   scut ctl notify MESSAGE        raise a notification in the terminal's overview
//!   scut ctl title TEXT            rename this pane
//!   scut ctl focus                 focus this pane
//!   scut open FILE...              view .md / .html files in a pane beside this one (detachable to a window)
//!   scut info                      show whether we are inside scuttle
//!   scut help                      list these commands

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::PathBuf;

const HELP: &str = "\
usage: scut <command> [args]

  scut open FILE...               view .md / .html files in a pane beside this one
  scut ctl run [--name N] CMD...  open a side pane running CMD (dev server, tests, logs...)
  scut ctl split [h|v] [CMD...]   open a new pane beside this one (optionally running CMD)
  scut ctl notify MESSAGE         raise a notification in scuttle's overview
  scut ctl title TEXT             rename this pane
  scut ctl focus                  focus this pane
  scut info                       show whether we are inside scuttle
  scut help                       show this help";

fn dir() -> Option<PathBuf> {
    std::env::var_os("SCUTTLE_DIR").map(PathBuf::from)
}

fn pane() -> u64 {
    std::env::var("SCUTTLE_PANE").ok().and_then(|s| s.parse().ok()).unwrap_or(0)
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
    if matches!(args.first().map(|s| s.as_str()), Some("help" | "-h" | "--help" | "/?")) {
        println!("{HELP}");
        return;
    }
    let Some(d) = dir() else {
        if args.first().map(|s| s.as_str()) == Some("info") {
            println!("not running inside scuttle");
        } else if args.first().map(|s| s.as_str()) != Some("hook") {
            eprintln!("scut: not running inside scuttle (SCUTTLE_DIR unset)");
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
                eprintln!("usage: scut ctl <run|split|notify|title|focus> ...  (see `scut help`)");
                std::process::exit(2);
            }
            let line = serde_json::json!({ "pane": pane(), "cmd": rest[0], "args": &rest[1..] }).to_string();
            append(d.join("ctl.jsonl"), line);
            println!("ok");
        }
        Some("open") => {
            let files = &args[1..];
            if files.is_empty() {
                eprintln!("usage: scut open <file.md|file.html>...");
                std::process::exit(2);
            }
            let mut paths = Vec::new();
            for f in files {
                let p = std::path::absolute(f).unwrap_or_else(|_| PathBuf::from(f));
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if !p.is_file() {
                    eprintln!("scut: {f}: no such file");
                    std::process::exit(1);
                }
                if !matches!(ext.as_str(), "md" | "markdown" | "mdown" | "mkd" | "html" | "htm" | "xhtml") {
                    eprintln!("scut: {f}: only .md and .html files can be opened");
                    std::process::exit(1);
                }
                paths.push(p.to_string_lossy().into_owned());
            }
            let line = serde_json::json!({ "pane": pane(), "cmd": "open", "args": paths }).to_string();
            append(d.join("ctl.jsonl"), line);
        }
        Some("info") => {
            println!("inside scuttle, pane {}", pane());
        }
        _ => {
            eprintln!("{HELP}");
            std::process::exit(2);
        }
    }
}

//! Glue that makes Claude Code aware of scuttle and feeds its hook events back to us.
//!
//! The daemon creates a per-run directory (under the scuttle home) containing:
//!   settings.json  – hooks (passed to `claude --settings`), each forwards its payload to `scut hook`
//!   prompt.md      – appended system prompt telling Claude how it can use the terminal
//!   init.ps1       – defines a `claude` function in our PowerShell panes that adds the flags above
//!   events/<pane>.jsonl, ctl.jsonl – written by `scut`; the window tails them (and replays events on attach)

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub struct Integration {
    pub dir: PathBuf,
    pub ct_available: bool,
    offsets: HashMap<PathBuf, u64>,
    /// The daemon owns (and deletes) the directory; a window only reads it.
    owner: bool,
}

const HOOK_EVENTS: [&str; 12] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "SubagentStart",
    "SubagentStop",
    "Notification",
    "Stop",
    "SessionEnd",
    "Interrupt",
    "PermissionDenied",
];

const PROMPT: &str = r#"# You are running inside scuttle

You are in a terminal ("scuttle") built for Claude Code. The user sees a live overview of you and every
subagent you spawn: an animated card per agent with a one-line brief, current tool and status.

How to work well here:
- When you call the Agent (Task) tool, always give a short, specific `description` (under ~8 words). It is shown
  verbatim as that subagent's brief on its card, and each subagent also gets its own live feed window beside this pane.
- Prefer launching independent subagents in parallel for independent work; the user can watch them all at once.
- The `scut` command is on your PATH inside this terminal. Via Bash you can:
    scut ctl run --name <label> <command...>   open a side pane running a long-lived command (dev server, tests --watch, log tail)
    scut ctl split [h|v] [command...]          open another pane next to this one
    scut ctl notify "<message>"                raise a notification in the user's overview (use when you finish long work or need a decision)
    scut ctl title "<text>"                    rename this pane
    scut open <file.md|file.html>              show a rendered markdown / HTML file in a pane beside you (the user can pop it out)
  Prefer `scut ctl run` over backgrounding processes inside Bash when the user would want to watch the output.
- Keep the chat output concise; the overview already shows what each agent is doing.
"#;

impl Integration {
    /// `bin_dir` holds `scut.exe`.
    pub fn setup(bin_dir: PathBuf) -> Self {
        let root = crate::proto::base_dir().join("run");
        // Sweep run directories left behind by crashed or killed instances (older than a day).
        if let Ok(rd) = fs::read_dir(&root) {
            for e in rd.flatten() {
                let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(false, |d| d.as_secs() > 86_400);
                if old {
                    let _ = fs::remove_dir_all(e.path());
                }
            }
        }
        let dir = root.join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(dir.join("events"));
        let _ = fs::create_dir_all(dir.join("cwd"));

        let ct = bin_dir.join("scut.exe");
        let ct_available = ct.is_file();
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");

        let hook_cmd = format!("\"{}\" hook", fwd(&ct));
        let mut hooks = serde_json::Map::new();
        for ev in HOOK_EVENTS {
            hooks.insert(
                ev.to_string(),
                serde_json::json!([{ "hooks": [{ "type": "command", "command": hook_cmd, "async": true, "timeout": 10 }] }]),
            );
        }
        let settings = serde_json::json!({ "hooks": hooks });
        let _ = fs::write(dir.join("settings.json"), serde_json::to_string_pretty(&settings).unwrap());
        let _ = fs::write(dir.join("prompt.md"), PROMPT);

        let ct_dir = ct.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let init = format!(
            r#"$env:PATH = '{ct_dir};' + $env:PATH
function claude {{
  $real = (Get-Command claude -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
  if (-not $real) {{ Write-Error 'claude executable not found on PATH'; return }}
  $subs = 'accept-program','agents','attach','auth','auto-mode','doctor','gateway','import','install','logs','mcp','plugin','plugins','purge','respawn','rm','setup-token','stop','kill','ultrareview','update','upgrade'
  if ($args.Count -gt 0 -and $subs -contains $args[0]) {{ & $real @args; return }}
  & $real --settings '{settings}' --append-system-prompt-file '{prompt}' @args
}}
# Report the working directory at every prompt, so the overview can show the git tree of wherever you are.
if (-not $global:__ct_prompt) {{
  $global:__ct_prompt = $function:prompt
  function global:prompt {{
    try {{ if ((Get-Location).Provider.Name -eq 'FileSystem') {{ [IO.File]::WriteAllText('{cwd}\' + $env:SCUTTLE_PANE + '.txt', (Get-Location).ProviderPath) }} }} catch {{}}
    if ($global:__ct_prompt) {{ & $global:__ct_prompt }} else {{ 'PS ' + (Get-Location) + '> ' }}
  }}
}}
"#,
            settings = dir.join("settings.json").display(),
            prompt = dir.join("prompt.md").display(),
            cwd = dir.join("cwd").display(),
        );
        let _ = fs::write(dir.join("init.ps1"), init);

        Self { dir, ct_available, offsets: HashMap::new(), owner: true }
    }

    /// Attach to a daemon-owned directory. Hook events are replayed from the start (to rebuild agent state);
    /// old `scut ctl` commands are skipped so that past splits are not re-executed.
    pub fn attach(dir: PathBuf) -> Self {
        let mut offsets = HashMap::new();
        let ctl = dir.join("ctl.jsonl");
        if let Ok(m) = fs::metadata(&ctl) {
            offsets.insert(ctl, m.len());
        }
        Self { dir, ct_available: true, offsets, owner: false }
    }

    pub fn env_for(&self, pane: u64) -> Vec<(String, String)> {
        vec![
            ("SCUTTLE".into(), "1".into()),
            ("SCUTTLE_PANE".into(), pane.to_string()),
            ("SCUTTLE_DIR".into(), self.dir.to_string_lossy().to_string()),
        ]
    }

    pub fn init_stmt(&self) -> String {
        format!(". '{}'", self.dir.join("init.ps1").display())
    }

    fn read_new_lines(&mut self, path: &Path) -> Vec<String> {
        let Ok(mut f) = fs::File::open(path) else { return vec![] };
        let off = self.offsets.entry(path.to_path_buf()).or_insert(0);
        if f.seek(SeekFrom::Start(*off)).is_err() {
            return vec![];
        }
        let mut buf = Vec::new();
        let _ = f.read_to_end(&mut buf);
        let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else { return vec![] };
        *off += last_nl as u64 + 1;
        String::from_utf8_lossy(&buf[..last_nl])
            .lines()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
            .collect()
    }

    /// Returns (hook events, control commands) as (pane id, json).
    pub fn poll(&mut self) -> (Vec<(u64, Value)>, Vec<(u64, Value)>) {
        let mut events = Vec::new();
        if let Ok(rd) = fs::read_dir(self.dir.join("events")) {
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for f in files {
                for line in self.read_new_lines(&f) {
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        let pane = v["pane"].as_u64().unwrap_or(0);
                        events.push((pane, v["p"].clone()));
                    }
                }
            }
        }
        let mut ctl = Vec::new();
        for line in self.read_new_lines(&self.dir.join("ctl.jsonl")) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                ctl.push((v["pane"].as_u64().unwrap_or(0), v));
            }
        }
        (events, ctl)
    }
}

impl Integration {
    pub fn cleanup(&self) {
        if self.owner {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

impl Drop for Integration {
    fn drop(&mut self) {
        self.cleanup();
    }
}

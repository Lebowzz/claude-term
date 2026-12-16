//! Self-update. Checks the latest GitHub release (only releases tagged on master) rarely (at start, then every 6 hours) by running Windows'
//! own `curl.exe` on a short-lived thread, so the app carries no HTTP/TLS stack and costs nothing between checks.
//!
//! Applying an update runs the release's installer with `/S /update`: it swaps the files in place (renaming
//! ones in use) and never stops the session daemon. The window then restarts into the new version and
//! re-attaches, so shells and Claude sessions keep running. Only when the new version speaks a different
//! daemon protocol (`restart`) do sessions end: the layout is saved to disk and Claude chats are resumed
//! with `claude --resume` in a fresh daemon.
//!
//! Testing: a file `<state dir>/update-test` makes an update show as available. Its first line may name a
//! local installer to use instead of downloading; a line `restart` forces the restart path.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

const REPO: &str = "Lebowzz/scuttle";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Local checks (test marker, version already installed on disk) are a file read or two.
const LOCAL_EVERY: Duration = Duration::from_secs(30);
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone)]
pub enum Source {
    Url(String),
    File(PathBuf),
    /// Already on disk (installed by another window or by hand): only the window needs to restart.
    Installed,
}

#[derive(Clone)]
pub struct Release {
    pub version: String,
    pub source: Source,
    /// The new version can't talk to the running daemon: sessions restart (Claude chats are resumed).
    pub restart: bool,
}

#[derive(Clone)]
pub enum Status {
    UpToDate,
    Available(Release),
    Installing(Release),
    /// Installed; the window should restart into it.
    Installed(Release),
    Failed(Release, String),
}

pub struct Updater {
    status: Arc<Mutex<Status>>,
    busy: Arc<Mutex<bool>>,
    last_check: Option<Instant>,
    last_local: Option<Instant>,
    started: Instant,
    pub enabled: bool,
}

impl Updater {
    pub fn new(enabled: bool) -> Self {
        Self { status: Arc::new(Mutex::new(Status::UpToDate)), busy: Arc::new(Mutex::new(false)), last_check: None, last_local: None, started: Instant::now(), enabled }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Call every frame; starts a background check when one is due (cheap otherwise).
    pub fn tick(&mut self) {
        if !self.enabled || self.started.elapsed() < Duration::from_secs(5) {
            return;
        }
        if !matches!(self.status(), Status::UpToDate | Status::Available(_)) || *self.busy.lock().unwrap() {
            return;
        }
        if self.last_local.is_none_or(|t| t.elapsed() >= LOCAL_EVERY) {
            self.last_local = Some(Instant::now());
            if let Some(r) = check_local() {
                *self.status.lock().unwrap() = Status::Available(r);
                return;
            }
        }
        if self.last_check.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return;
        }
        self.last_check = Some(Instant::now());
        let (status, busy) = (self.status.clone(), self.busy.clone());
        *busy.lock().unwrap() = true;
        std::thread::spawn(move || {
            if let Some(r) = check_github() {
                let mut st = status.lock().unwrap();
                if matches!(*st, Status::UpToDate) {
                    *st = Status::Available(r);
                }
            }
            *busy.lock().unwrap() = false;
        });
    }

    /// Download (if needed) and run the installer in the background.
    pub fn apply(&mut self) {
        let release = match self.status() {
            Status::Available(r) | Status::Failed(r, _) => r,
            _ => return,
        };
        *self.status.lock().unwrap() = Status::Installing(release.clone());
        let status = self.status.clone();
        std::thread::spawn(move || {
            let result = install(&release);
            *status.lock().unwrap() = match result {
                Ok(()) => Status::Installed(release),
                Err(e) => Status::Failed(release, e),
            };
        });
    }
}

fn test_marker() -> PathBuf {
    crate::proto::base_dir().join("update-test")
}

pub fn clear_test_marker() {
    let _ = std::fs::remove_file(test_marker());
}

/// Marker the old window leaves for the new one: restart the daemon and restore from the saved layout.
pub fn resume_marker() -> PathBuf {
    crate::proto::base_dir().join("resume-pending")
}

/// Layout + what ran in each pane, written before a restarting update.
pub fn saved_workspace() -> PathBuf {
    crate::proto::base_dir().join("workspace.json")
}

fn curl(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("curl.exe")
        .args(["-fsSL", "--max-time", "120", "-H", "User-Agent: scuttle-updater"])
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// What the installer last put on disk (`version.json` next to scuttle.exe): (version, daemon protocol).
fn installed_version() -> Option<(String, u64)> {
    let exe = installed_exe()?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(exe.with_file_name("version.json")).ok()?).ok()?;
    Some((v["version"].as_str()?.to_string(), v["proto"].as_u64()?))
}

/// No network: the test marker, or a newer version that is already installed but not running yet.
fn check_local() -> Option<Release> {
    if let Ok(t) = std::fs::read_to_string(test_marker()) {
        let first = t.lines().next().unwrap_or("").trim();
        let file = PathBuf::from(first);
        let source = if !first.is_empty() && file.is_file() { Source::File(file) } else { Source::Url(format!("https://github.com/{REPO}/releases/latest/download/Scuttle-Setup.exe")) };
        return Some(Release { version: "test".into(), source, restart: t.lines().any(|l| l.trim() == "restart") });
    }
    let (version, proto) = installed_version()?;
    newer(&version, env!("CARGO_PKG_VERSION")).then(|| Release { version, source: Source::Installed, restart: proto != crate::proto::VERSION as u64 })
}

fn check_github() -> Option<Release> {
    let body = curl(&["-H", "Accept: application/vnd.github+json", &format!("https://api.github.com/repos/{REPO}/releases/latest")])?;
    let v: Value = serde_json::from_slice(&body).ok()?;
    let tag = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    // Nothing to do if this window or what is already installed is at least that version.
    let installed = installed_version().map(|v| v.0).unwrap_or_default();
    if !newer(&tag, env!("CARGO_PKG_VERSION")) || !newer(&tag, &installed) {
        return None;
    }
    // Only releases cut from master count: the tag's commit must be on master (equal to or behind its tip).
    // Pre-releases (e.g. builds from the `sit` branch) are never "latest", so they are skipped too.
    let cmp = curl(&["-H", "Accept: application/vnd.github+json", &format!("https://api.github.com/repos/{REPO}/compare/master...v{tag}")])?;
    let on_master = serde_json::from_slice::<Value>(&cmp).ok().and_then(|c| c["status"].as_str().map(|s| s == "behind" || s == "identical"));
    if on_master != Some(true) {
        return None;
    }
    let assets = v["assets"].as_array()?;
    let asset = |name: &str| assets.iter().find(|a| a["name"].as_str() == Some(name)).and_then(|a| a["browser_download_url"].as_str()).map(String::from);
    let installer = asset("Scuttle-Setup.exe")?;
    // update.json (written by tools/release.ps1) says which daemon protocol the release speaks. Without it
    // we can't tell, so take the safe path: restart sessions and resume Claude chats.
    let proto = asset("update.json").and_then(|u| curl(&[&u])).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|j| j["proto"].as_u64());
    Some(Release { version: tag, source: Source::Url(installer), restart: proto != Some(crate::proto::VERSION as u64) })
}

/// Is `a` a newer dotted version than `b`?
fn newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| s.split(['.', '-']).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn install(r: &Release) -> Result<(), String> {
    let setup = match &r.source {
        Source::Installed => return Ok(()),
        Source::File(p) => p.clone(),
        Source::Url(u) => {
            let dir = std::env::temp_dir().join("scuttle-update");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dst = dir.join("Scuttle-Setup.exe");
            let _ = std::fs::remove_file(&dst);
            curl(&["-o", &dst.to_string_lossy(), u]).ok_or("download failed")?;
            dst
        }
    };
    let out = Command::new(&setup).args(["/S", "/update"]).creation_flags(NO_WINDOW).output().map_err(|e| format!("could not run the installer: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("installer failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Where the installer puts scuttle.exe (the window restarts into this one).
pub fn installed_exe() -> Option<PathBuf> {
    let dir = match std::env::var_os("SCUTTLE_INSTALL_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Scuttle"),
    };
    Some(dir.join("scuttle.exe")).filter(|p| p.is_file())
}

/// Start the new window; it waits for this process to exit before attaching.
pub fn relaunch() -> Result<(), String> {
    let exe = installed_exe().or_else(|| std::env::current_exe().ok()).ok_or("no scuttle.exe to start")?;
    Command::new(exe)
        .args(["--after", &std::process::id().to_string()])
        .current_dir(std::env::var_os("USERPROFILE").unwrap_or_else(|| ".".into()))
        .creation_flags(0x0000_0008) // DETACHED_PROCESS
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `--after <pid>`: wait (at most 15 s) for the previous window to finish saving and exit.
pub fn wait_for_pid(pid: u32) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn WaitForSingleObject(h: isize, ms: u32) -> u32;
        fn CloseHandle(h: isize) -> i32;
    }
    // SAFETY: plain handle open / wait / close on a pid we were given.
    unsafe {
        let h = OpenProcess(0x0010_0000, 0, pid); // SYNCHRONIZE
        if h != 0 {
            WaitForSingleObject(h, 15_000);
            CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn version_order() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.1.9", "0.2.0"));
    }
}

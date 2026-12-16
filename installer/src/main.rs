//! Scuttle installer: one self-contained exe, per-user, no admin rights.
//!
//!   scuttle-setup.exe              ask, install, offer to launch
//!   scuttle-setup.exe /S           silent install (no dialogs, does not launch)
//!   scuttle-setup.exe /S /update   in-place update from a running Scuttle: never stops the session
//!                                  daemon or the window (files in use are renamed aside, then replaced)
//!   scuttle-setup.exe /uninstall   remove (also what Settings > Apps runs; use /S for silent)
//!
//! Installs to %LOCALAPPDATA%\Programs\Scuttle, adds a Start Menu shortcut and an "Apps & features" entry.
#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_EXE: &[u8] = include_bytes!("../../target/release/scuttle.exe");
const HELPER_EXE: &[u8] = include_bytes!("../../target/release/scut.exe");
const ICON_ICO: &[u8] = include_bytes!("../../assets/icon.ico");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Scuttle";
const NO_WINDOW: u32 = 0x0800_0000;
const DETACHED: u32 = 0x0000_0008;

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Returns true for "Yes"/"OK".
fn ask(silent: bool, text: &str, yes_no: bool) -> bool {
    if silent {
        return true;
    }
    let flags = if yes_no { 0x4 | 0x20 } else { 0x40 };
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("Scuttle").as_ptr(), flags) == 6 || !yes_no }
}

fn error(silent: bool, text: &str) {
    if !silent {
        // SAFETY: as above.
        unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("Scuttle setup").as_ptr(), 0x10) };
    }
}

fn run(cmd: &mut Command) -> bool {
    cmd.creation_flags(NO_WINDOW).status().map(|s| s.success()).unwrap_or(false)
}

/// The app's daemon protocol version (`pub const VERSION` in src/proto.rs), read from the source it was built from.
fn daemon_protocol() -> u32 {
    const PROTO_RS: &str = include_str!("../../src/proto.rs");
    PROTO_RS
        .lines()
        .find_map(|l| l.trim().strip_prefix("pub const VERSION: u32 = "))
        .and_then(|v| v.trim_end_matches(';').trim().parse().ok())
        .unwrap_or(0)
}

fn install_dir() -> PathBuf {
    // Tests install somewhere else (never over the user's copy).
    if let Some(d) = std::env::var_os("SCUTTLE_INSTALL_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"));
    base.join("Programs").join("Scuttle")
}

fn shortcut_path() -> PathBuf {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    appdata.join(r"Microsoft\Windows\Start Menu\Programs\Scuttle.lnk")
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    pri: i32,
    flags: u32,
    exe: [u16; 260],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(snap: isize, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(snap: isize, e: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn TerminateProcess(h: isize, code: u32) -> i32;
    fn CloseHandle(h: isize) -> i32;
}

/// Pids of running processes with this image name. (Done with a Toolhelp snapshot: `tasklist` can take
/// 10+ seconds on managed machines.)
fn pids_named(name: &str) -> Vec<u32> {
    let mut out = Vec::new();
    // SAFETY: standard Toolhelp enumeration; the entry is zero-initialised with its size field set.
    unsafe {
        let snap = CreateToolhelp32Snapshot(0x2, 0); // TH32CS_SNAPPROCESS
        if snap == -1 {
            return out;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e.exe.iter().position(|&c| c == 0).unwrap_or(260);
            if String::from_utf16_lossy(&e.exe[..len]).eq_ignore_ascii_case(name) {
                out.push(e.pid);
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

fn kill_pid(pid: u32) {
    // SAFETY: plain handle open / terminate / close.
    unsafe {
        let h = OpenProcess(0x0001, 0, pid); // PROCESS_TERMINATE
        if h != 0 {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

fn is_running() -> bool {
    !pids_named("scuttle.exe").is_empty()
}

/// Ends the session daemon and any open window so files can be replaced.
fn stop_scuttle(dir: &Path) {
    let exe = dir.join("scuttle.exe");
    if exe.is_file() {
        run(Command::new(&exe).arg("--kill-daemon"));
    }
    for _ in 0..10 {
        if !is_running() {
            return;
        }
        pids_named("scuttle.exe").into_iter().for_each(kill_pid);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn make_shortcut(target: &Path, lnk: &Path) -> bool {
    if let Some(p) = lnk.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let script = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:SC_LNK);$s.TargetPath=$env:SC_EXE;\
                  $s.WorkingDirectory=$env:USERPROFILE;$s.IconLocation=$env:SC_EXE+',0';\
                  $s.Description='Scuttle: a terminal for Claude Code';$s.Save()";
    run(Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("SC_LNK", lnk)
        .env("SC_EXE", target))
}

fn reg_add(name: &str, kind: &str, value: &str) {
    run(Command::new("reg").args(["add", UNINSTALL_KEY, "/v", name, "/t", kind, "/d", value, "/f"]));
}

/// Write `bytes` to `dir/name`. When the file is in use (a running window), Windows still lets us rename
/// it: move it aside and write the new one in its place. Leftovers are cleaned up on the next update.
fn replace_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(name);
    if std::fs::write(&path, bytes).is_ok() {
        return Ok(());
    }
    let aside = (0..100).map(|i| dir.join(format!("{name}.old{i}"))).find(|p| !p.exists()).ok_or("too many old copies")?;
    std::fs::rename(&path, &aside).map_err(|e| format!("Could not move {name} aside: {e}"))?;
    std::fs::write(&path, bytes).map_err(|e| format!("Could not write {name}: {e}"))
}

fn remove_leftovers(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().contains(".exe.old") {
            let _ = std::fs::remove_file(e.path()); // still in use: try again next time
        }
    }
}

fn install(silent: bool, update: bool) -> Result<PathBuf, String> {
    let dir = install_dir();
    if update {
        remove_leftovers(&dir);
    } else {
        stop_scuttle(&dir);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let write = |name: &str, bytes: &[u8]| replace_file(&dir, name, bytes);
    write("scuttle.exe", APP_EXE)?;
    write("scut.exe", HELPER_EXE)?;
    write("icon.ico", ICON_ICO)?;
    // What is on disk, so a running (older) window offers "restart to update" instead of installing again.
    write("version.json", format!("{{\"version\":\"{VERSION}\",\"proto\":{}}}", daemon_protocol()).as_bytes())?;
    // The installer doubles as the uninstaller.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != dir.join("uninstall.exe") {
        let bytes = std::fs::read(&me).map_err(|e| format!("Could not read the installer: {e}"))?;
        write("uninstall.exe", &bytes)?;
    }
    if !make_shortcut(&dir.join("scuttle.exe"), &shortcut_path()) {
        error(silent, "Scuttle was installed, but the Start Menu shortcut could not be created.");
    }
    let d = dir.to_string_lossy().to_string();
    reg_add("DisplayName", "REG_SZ", "Scuttle");
    reg_add("DisplayVersion", "REG_SZ", VERSION);
    reg_add("Publisher", "REG_SZ", "Lebowzz");
    reg_add("DisplayIcon", "REG_SZ", &format!("{d}\\scuttle.exe"));
    reg_add("InstallLocation", "REG_SZ", &d);
    reg_add("UninstallString", "REG_SZ", &format!("\"{d}\\uninstall.exe\" /uninstall"));
    reg_add("QuietUninstallString", "REG_SZ", &format!("\"{d}\\uninstall.exe\" /uninstall /S"));
    reg_add("NoModify", "REG_DWORD", "1");
    reg_add("NoRepair", "REG_DWORD", "1");
    reg_add("EstimatedSize", "REG_DWORD", &(((APP_EXE.len() + HELPER_EXE.len() + 8 * 1024 * 1024) / 1024).to_string()));
    Ok(dir)
}

fn uninstall(silent: bool) {
    let dir = install_dir();
    stop_scuttle(&dir);
    let _ = std::fs::remove_file(shortcut_path());
    run(Command::new("reg").args(["delete", UNINSTALL_KEY, "/f"]));
    for f in ["scuttle.exe", "scut.exe", "icon.ico", "version.json"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    // Session state (saved layout, logs, staged copies) lives next to nothing else of value.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let _ = std::fs::remove_dir_all(PathBuf::from(local).join("scuttle"));
    }
    // We are uninstall.exe: remove ourselves and the folder after we exit.
    let d = dir.to_string_lossy().to_string();
    // raw_arg: Rust would otherwise escape the quotes in a way cmd.exe does not understand.
    let _ = Command::new("cmd")
        .raw_arg(format!("/c ping -n 4 127.0.0.1 >nul & del /f /q \"{d}\\uninstall.exe\" & rmdir \"{d}\""))
        .creation_flags(NO_WINDOW | DETACHED)
        .spawn();
    ask(silent, "Scuttle has been removed.", false);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("/s"));
    let update = args.iter().any(|a| a.eq_ignore_ascii_case("/update"));
    if update {
        // Started by a running Scuttle's update button: no questions, sessions keep running, exit code says how it went.
        match install(true, true) {
            Ok(_) => std::process::exit(0),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    if args.iter().any(|a| a.eq_ignore_ascii_case("/uninstall")) {
        if ask(silent, "Remove Scuttle?\n\nThis closes any open Scuttle sessions.", true) {
            uninstall(silent);
        }
        return;
    }
    if !ask(
        silent,
        &format!(
            "Install Scuttle {VERSION}?\n\nA terminal for Claude Code with a live agents overview.\nInstalls for your user only (no admin needed) to:\n{}{}",
            install_dir().display(),
            if is_running() { "\n\nScuttle is running: installing will close its sessions." } else { "" }
        ),
        true,
    ) {
        return;
    }
    match install(silent, false) {
        Ok(dir) => {
            if ask(silent, "Scuttle is installed.\n\nOpen it now?\n(Find it later in the Start Menu; right-click it to pin to the taskbar.)", true) && !silent {
                let _ = Command::new(dir.join("scuttle.exe")).current_dir(std::env::var_os("USERPROFILE").unwrap_or_default()).creation_flags(DETACHED).spawn();
            }
        }
        Err(e) => error(silent, &format!("Install failed:\n{e}")),
    }
}

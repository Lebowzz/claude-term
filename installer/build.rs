//! Embeds the app icon into the installer exe, and tells cargo to rebuild when the payload changes.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    for f in ["scuttle.exe", "scut.exe"] {
        println!("cargo:rerun-if-changed=../target/release/{f}");
    }
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon_res.o");
    let ok = Command::new("windres")
        .current_dir("../assets")
        .args(["-i", "icon.rc", "-O", "coff", "-o"])
        .arg(&out)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=windres not found: installer will have no icon");
    }
}

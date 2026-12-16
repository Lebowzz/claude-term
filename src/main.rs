#![windows_subsystem = "windows"]

mod agents;
mod app;
mod claude;
mod client;
mod daemon;
mod events;
mod gitview;
mod glyphs;
mod integration;
mod layout;
mod mascot;
mod proto;
mod snapshot;
mod sysstats;
mod terminal;
mod view;

fn main() -> eframe::Result {
    let dev = std::env::var_os("CLAUDE_TERM_DEV").is_some();
    // Test runs get their own daemon + state directory so they can never touch the user's real sessions.
    if dev && std::env::var_os("CLAUDE_TERM_HOME").is_none() {
        // SAFETY: single-threaded at this point.
        unsafe { std::env::set_var("CLAUDE_TERM_HOME", std::env::temp_dir().join(format!("ct-dev-home-{}", std::process::id()))) };
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--daemon") {
        let bin_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
        daemon::run(bin_dir);
        return Ok(());
    }
    if args.iter().any(|a| a == "--kill-daemon") {
        client::shutdown_daemon();
        return Ok(());
    }
    // Test automation (CLAUDE_TERM_DEV): never steal focus or appear on screen.
    let mut vp = egui::ViewportBuilder::default()
        .with_title("claude-term")
        .with_icon(window_icon())
        .with_inner_size([1280.0, 800.0]);
    if dev {
        vp = vp.with_active(false).with_position([-3000.0, 100.0]).with_taskbar(false);
    }
    // We pace frames ourselves (request_repaint_after); vsync would make the GL swap busy-wait on some drivers.
    let mut options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    options.glow_options.vsync = false;
    eframe::run_native("claude-term", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// The critter icon (also embedded in the .exe by build.rs for the taskbar / pinned shortcut).
fn window_icon() -> egui::IconData {
    match image::load_from_memory(include_bytes!("../assets/icon.png")) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            egui::IconData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }
        }
        Err(_) => egui::IconData::default(),
    }
}

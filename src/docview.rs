//! Document viewer panes: rendered markdown, and a readable preview of HTML (converted to markdown).
//!
//! A doc lives either in a tab's layout like any pane, or detached in its own native window. It reloads
//! itself when the file changes on disk, so a file Claude keeps editing stays current.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use egui::{Color32, RichText, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkScrollOptions, CommonMarkViewer};

/// File extensions the viewer opens.
pub fn is_doc(path: &Path) -> bool {
    matches!(ext(path).as_str(), "md" | "markdown" | "mdown" | "mkd" | "html" | "htm" | "xhtml")
}

fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn is_html(path: &Path) -> bool {
    matches!(ext(path).as_str(), "html" | "htm" | "xhtml")
}

/// What the user asked for from a doc's toolbar.
#[derive(PartialEq, Eq)]
pub enum DocAction {
    None,
    Detach,
    Dock,
    Close,
}

pub struct Doc {
    pub path: PathBuf,
    pub detached: bool,
    /// Markdown to render (HTML files are converted).
    text: String,
    error: Option<String>,
    modified: Option<SystemTime>,
    last_check: Instant,
    cache: CommonMarkCache,
    /// Previously shown files, for Back after following a link.
    history: Vec<PathBuf>,
}

impl Doc {
    pub fn open(path: PathBuf, detached: bool) -> Self {
        let mut d = Self {
            path,
            detached,
            text: String::new(),
            error: None,
            modified: None,
            last_check: Instant::now(),
            cache: CommonMarkCache::default(),
            history: Vec::new(),
        };
        d.load();
        d
    }

    pub fn title(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.display().to_string())
    }

    fn load(&mut self) {
        self.modified = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                self.error = None;
                self.text = if is_html(&self.path) { crate::html2md::convert(&s) } else { s };
            }
            Err(e) => self.error = Some(format!("{}: {e}", self.path.display())),
        }
        self.cache = CommonMarkCache::default();
    }

    /// Re-read the file if it changed on disk (one stat, at most about once a second). True if it reloaded.
    pub fn refresh(&mut self) -> bool {
        if self.last_check.elapsed() < Duration::from_millis(900) {
            return false;
        }
        self.last_check = Instant::now();
        let m = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if m == self.modified {
            return false;
        }
        self.load();
        true
    }

    fn navigate(&mut self, path: PathBuf) {
        let old = std::mem::replace(&mut self.path, path);
        self.history.push(old);
        self.load();
    }

    fn back(&mut self) {
        if let Some(p) = self.history.pop() {
            self.path = p;
            self.load();
        }
    }

    /// Toolbar and rendered document, filling `ui`. `key` must be stable and unique per doc.
    pub fn show(&mut self, ui: &mut Ui, key: u64, focused: bool) -> DocAction {
        self.refresh();
        let mut action = DocAction::None;
        let frame_col = if focused { Color32::from_rgb(110, 130, 200) } else { Color32::from_gray(50) };
        egui::Frame::new().fill(Color32::from_rgb(0x1a, 0x1c, 0x24)).stroke(egui::Stroke::new(1.0, frame_col)).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let html = is_html(&self.path);
            let title = self.title();
            let full = self.path.display().to_string();
            let path = &self.path.clone();
            let has_history = !self.history.is_empty();
            let (mut back, mut reload) = (false, false);
            // Buttons are laid out first and keep their place; the title truncates when the pane is narrow.
            egui::Sides::new().shrink_left().truncate().show(
                ui,
                |ui| {
                    if has_history && ui.small_button("◀").on_hover_text("Back").clicked() {
                        back = true;
                    }
                    let icon = ui.label(RichText::new(if html { "🌐" } else { "📄" }).size(14.0));
                    if html {
                        icon.on_hover_text("HTML is shown as readable text. ↗ opens the full page in your browser.");
                    }
                    ui.label(RichText::new(title).strong().color(Color32::from_gray(230))).on_hover_text(full);
                },
                |ui| {
                    if ui.small_button("✕").on_hover_text("Close").clicked() {
                        action = DocAction::Close;
                    }
                    if self.detached {
                        if ui.small_button("⇲ Dock").on_hover_text("Put back into the terminal window").clicked() {
                            action = DocAction::Dock;
                        }
                    } else if ui.small_button("⧉").on_hover_text("Open in its own window").clicked() {
                        action = DocAction::Detach;
                    }
                    if ui.small_button("↗").on_hover_text(if html { "Open in browser" } else { "Open with the default app" }).clicked() {
                        open_external(path);
                    }
                    if ui.small_button("⟳").on_hover_text("Reload").clicked() {
                        reload = true;
                    }
                },
            );
            if back {
                self.back();
            } else if reload {
                self.load();
            }
            ui.separator();
            if let Some(e) = &self.error {
                ui.colored_label(Color32::LIGHT_RED, e);
                return;
            }
            let id = egui::Id::new(("doc", key));
            let before = ui.ctx().output(|o| o.commands.len());
            // Viewport cache: only the visible slice is parsed and laid out each frame, however long the file.
            let scroll = CommonMarkScrollOptions::default().viewport_cache(true).horizontal_scrolling(true);
            CommonMarkViewer::new().show_scrollable(id, ui, &mut self.cache, &scroll, &self.text);
            self.take_local_links(ui, before);
        });
        action
    }

    /// Relative links (to other files next to this one) can't go to a browser: follow .md/.html links
    /// in place and hand other local files to their default app.
    fn take_local_links(&mut self, ui: &Ui, before: usize) {
        let base = self.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut follow = None;
        ui.ctx().output_mut(|o| {
            let mut i = before.min(o.commands.len());
            while i < o.commands.len() {
                if let egui::OutputCommand::OpenUrl(u) = &o.commands[i] {
                    if let Some(p) = local_target(&base, &u.url) {
                        o.commands.remove(i);
                        follow = Some(p);
                        continue;
                    }
                }
                i += 1;
            }
        });
        if let Some(p) = follow {
            if is_doc(&p) && p.is_file() {
                self.navigate(p);
            } else {
                open_external(&p);
            }
        }
    }
}

/// A link that points at a local file (relative path or file:// URL), resolved against `base`.
fn local_target(base: &Path, url: &str) -> Option<PathBuf> {
    let url = url.split('#').next().unwrap_or("");
    if url.is_empty() {
        return None;
    }
    let path = if let Some(rest) = url.strip_prefix("file:///").or_else(|| url.strip_prefix("file://")) {
        PathBuf::from(percent_decode(rest))
    } else if url.contains("://") || url.starts_with("mailto:") {
        return None;
    } else {
        base.join(percent_decode(url))
    };
    Some(path)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Hand a file to its default Windows app (the browser for HTML). Explorer is a GUI app: no console flash.
pub fn open_external(path: &Path) {
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_doc_files() {
        assert!(is_doc(Path::new("README.md")));
        assert!(is_doc(Path::new("x/page.HTML")));
        assert!(!is_doc(Path::new("main.rs")));
        assert!(!is_doc(Path::new("Makefile")));
    }

    #[test]
    fn local_links_resolve_against_the_doc() {
        let base = Path::new("C:/docs");
        assert_eq!(local_target(base, "guide.md#intro"), Some(PathBuf::from("C:/docs/guide.md")));
        assert_eq!(local_target(base, "my%20notes.md"), Some(PathBuf::from("C:/docs/my notes.md")));
        assert_eq!(local_target(base, "file:///C:/x/y.html"), Some(PathBuf::from("C:/x/y.html")));
        assert_eq!(local_target(base, "https://example.com/a.md"), None);
        assert_eq!(local_target(base, "#section"), None);
        assert_eq!(local_target(base, "mailto:a@b.c"), None);
    }
}

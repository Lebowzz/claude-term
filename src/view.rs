//! Rendering of a terminal grid and translation of egui input into PTY bytes.

use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use alacritty_terminal::grid::Scroll;
use egui::{Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::terminal::Pane;

pub const FONT_SIZE: f32 = 15.0;

pub fn cell_size(ui: &Ui) -> (f32, f32) {
    let font = FontId::monospace(FONT_SIZE);
    ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)))
}

const ANSI: [[u8; 3]; 16] = [
    [0x1d, 0x1f, 0x21], [0xcc, 0x66, 0x66], [0xb5, 0xbd, 0x68], [0xf0, 0xc6, 0x74],
    [0x81, 0xa2, 0xbe], [0xb2, 0x94, 0xbb], [0x8a, 0xbe, 0xb7], [0xc5, 0xc8, 0xc6],
    [0x66, 0x69, 0x6d], [0xd5, 0x4e, 0x53], [0xb9, 0xca, 0x4a], [0xe7, 0xc5, 0x47],
    [0x7a, 0xa6, 0xda], [0xc3, 0x97, 0xd8], [0x70, 0xc0, 0xb1], [0xea, 0xea, 0xea],
];
pub const BG: Color32 = Color32::from_rgb(0x16, 0x17, 0x1a);
const FG: Color32 = Color32::from_rgb(0xd8, 0xda, 0xdc);

fn indexed(i: u8) -> Color32 {
    let i = i as usize;
    if i < 16 {
        let c = ANSI[i];
        Color32::from_rgb(c[0], c[1], c[2])
    } else if i < 232 {
        let n = i - 16;
        let f = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
        Color32::from_rgb(f(n / 36), f((n / 6) % 6), f(n % 6))
    } else {
        let v = (8 + (i - 232) * 10) as u8;
        Color32::from_rgb(v, v, v)
    }
}

fn resolve(c: Color, is_fg: bool, bold: bool) -> Color32 {
    match c {
        Color::Spec(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => indexed(if bold && is_fg && i < 8 { i + 8 } else { i }),
        Color::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground => FG,
            NamedColor::DimForeground => Color32::from_gray(150),
            NamedColor::Background => BG,
            NamedColor::Cursor => FG,
            other => {
                let i = other as usize;
                if i < 16 {
                    indexed(if bold && is_fg && i < 8 { (i + 8) as u8 } else { i as u8 })
                } else if (261..=268).contains(&i) {
                    // Dim variants
                    let c = indexed((i - 261) as u8);
                    Color32::from_rgb(c.r() / 2 + 10, c.g() / 2 + 10, c.b() / 2 + 10)
                } else {
                    FG
                }
            }
        },
    }
}

/// Returns the left edge of what occupies the pane's top-right corner (the name tag, else the pane's right edge),
/// so the caller can put more there.
pub fn paint(ui: &mut Ui, pane: &Pane, rect: Rect, focused: bool, show_tag: bool, attention: bool) -> f32 {
    let (cw, ch) = cell_size(ui);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, BG);
    let origin = rect.min + vec2(4.0, 2.0);
    let font = FontId::monospace(FONT_SIZE);
    // Pixel-snapped cell edges so backgrounds and lines never show seams.
    let snap_x = |col: usize| (origin.x + col as f32 * cw).round();
    let snap_y = |row: i32| (origin.y + row as f32 * ch).round();

    struct Run {
        row: i32,
        start: usize,
        next: usize,
        text: String,
        fg: Color32,
    }
    let flush = |run: &mut Option<Run>| {
        if let Some(r) = run.take() {
            let t = r.text.trim_end();
            if !t.is_empty() {
                painter.text(pos2(snap_x(r.start), snap_y(r.row)), Align2::LEFT_TOP, t, font.clone(), r.fg);
            }
        }
    };

    let term = pane.term.lock().unwrap();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let sel = content.selection;
    let mut run: Option<Run> = None;

    for item in content.display_iter {
        let cell = item.cell;
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let row = item.point.line.0 + offset;
        if row < 0 {
            continue;
        }
        let col = item.point.column.0;
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        let ncols = if wide { 2 } else { 1 };
        let r = Rect::from_min_max(pos2(snap_x(col), snap_y(row)), pos2(snap_x(col + ncols), snap_y(row + 1)));
        let bold = cell.flags.contains(Flags::BOLD);

        let mut fg = resolve(cell.fg, true, bold);
        let mut bg = resolve(cell.bg, false, false);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::DIM) {
            fg = fg.gamma_multiply(0.6);
        }
        if sel.map_or(false, |s| s.contains(item.point)) {
            bg = Color32::from_rgb(60, 90, 160);
        }
        if bg != BG {
            painter.rect_filled(r, 0.0, bg);
        }

        let c = cell.c;
        let visible = c != ' ' && c != '\0' && !cell.flags.contains(Flags::HIDDEN);
        if !visible {
            // A blank cell continues the current run (keeps alignment) if contiguous.
            if let Some(ru) = run.as_mut() {
                if ru.row == row && ru.next == col {
                    ru.text.push(' ');
                    ru.next += 1;
                } else {
                    flush(&mut run);
                }
            }
        } else if crate::glyphs::draw(&painter, c, r, fg, bg) {
            flush(&mut run);
        } else if c.is_ascii() && !wide {
            match run.as_mut() {
                Some(ru) if ru.row == row && ru.next == col && ru.fg == fg => {
                    ru.text.push(c);
                    ru.next += 1;
                }
                _ => {
                    flush(&mut run);
                    run = Some(Run { row, start: col, next: col + 1, text: c.to_string(), fg });
                }
            }
        } else {
            // Non-ASCII glyph: draw alone, centred in its cell(s) so wide/fallback fonts don't drift.
            flush(&mut run);
            painter.text(r.center(), Align2::CENTER_CENTER, c, font.clone(), fg);
        }

        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            painter.line_segment([pos2(r.left(), r.bottom() - 1.5), pos2(r.right(), r.bottom() - 1.5)], Stroke::new(1.0, fg));
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            painter.line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], Stroke::new(1.0, fg));
        }
    }
    flush(&mut run);

    if content.mode.contains(TermMode::SHOW_CURSOR) && content.display_offset == 0 {
        let p = content.cursor.point;
        let r = Rect::from_min_max(
            pos2(snap_x(p.column.0), snap_y(p.line.0 + offset)),
            pos2(snap_x(p.column.0 + 1), snap_y(p.line.0 + offset + 1)),
        );
        if focused {
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(220, 220, 220, 150));
        } else {
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_gray(150)), StrokeKind::Inside);
        }
    }
    let scrolled = content.display_offset;
    // Top-right corner of the selection's last cell, if on screen: where the "Copied" pill goes after Ctrl+C.
    let sel_end = sel.map(|s| s.end).map(|e| (e.column.0, e.line.0 + offset)).filter(|&(_, row)| row >= 0 && row < pane.rows as i32);
    let sel_end = sel_end.map(|(col, row)| pos2(snap_x(col + 1), snap_y(row)));
    drop(term);

    // "Scrolled back" pill: shows how far up we are; click to return to the live screen.
    if scrolled > 0 {
        let text = format!("↓  {scrolled} lines up  ·  click for live");
        let g = ui.painter().layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
        let size = g.size() + vec2(18.0, 8.0);
        let pill = Rect::from_min_size(pos2(rect.center().x - size.x / 2.0, rect.bottom() - size.y - 10.0), size);
        let resp = ui.interact(pill, egui::Id::new(("scrollpill", pane.cols, pane.rows, rect.min.x as i32, rect.min.y as i32)), egui::Sense::click());
        ui.painter().rect_filled(pill, 10.0, if resp.hovered() { Color32::from_rgb(80, 105, 190) } else { Color32::from_rgb(60, 80, 150) });
        ui.painter().galley(pill.min + vec2(9.0, 4.0), g, Color32::WHITE);
        if resp.clicked() {
            pane.term.lock().unwrap().scroll_display(Scroll::Bottom);
        }
    }

    let (border, width) = if attention {
        (Color32::from_rgb(245, 175, 65), 2.0)
    } else if focused {
        (Color32::from_rgb(110, 130, 200), 1.0)
    } else {
        (Color32::from_gray(40), 1.0)
    };
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(width, border), StrokeKind::Inside);

    // Small name tag in the corner when several panes share the tab. Returns its left edge (or the pane's right
    // edge without a tag) so other corner chips can sit beside it.
    let mut tag_left = rect.right();
    if show_tag && !pane.label.is_empty() {
        let g = ui.painter().layout_no_wrap(pane.label.clone(), FontId::proportional(11.0), Color32::from_gray(200));
        let size = g.size() + vec2(12.0, 4.0);
        let tag = Rect::from_min_size(pos2(rect.right() - size.x - 6.0, rect.top() + 4.0), size);
        let fill = if focused { Color32::from_rgba_unmultiplied(70, 90, 160, 200) } else { Color32::from_rgba_unmultiplied(50, 52, 60, 190) };
        ui.painter().rect_filled(tag, 6.0, fill);
        ui.painter().galley(tag.min + vec2(6.0, 2.0), g, Color32::WHITE);
        tag_left = tag.left();
    }
    paint_copied(ui, pane, rect, sel_end);
    tag_left
}

/// "Copied" pill after a selection is copied: solid for a moment, then fades out. While it shows it asks for
/// one repaint at the end of the solid phase and ~30 fps during the short fade; nothing at all afterwards.
const COPIED_SOLID: f64 = 0.7;
const COPIED_FADE: f64 = 0.35;

#[derive(Clone, Copy)]
struct Copied {
    pane: u64,
    at: f64,
    /// Pointer position for mouse copies; keyboard copies use the end of the selection.
    pos: Option<Pos2>,
}

fn copied_id() -> egui::Id {
    egui::Id::unique("scuttle-copied")
}

/// Put `text` on the clipboard and flash the "Copied" pill in this pane.
fn copy_with_feedback(ui: &Ui, pane: &Pane, text: String, pos: Option<Pos2>) {
    ui.ctx().copy_text(text);
    let at = ui.input(|i| i.time);
    ui.data_mut(|d| d.insert_temp(copied_id(), Copied { pane: pane.id, at, pos }));
    ui.ctx().request_repaint();
}

/// (opacity, seconds until the next repaint is needed) for a pill `age` seconds old; None once it is gone.
fn copied_phase(age: f64) -> Option<(f32, f64)> {
    if !(0.0..COPIED_SOLID + COPIED_FADE).contains(&age) {
        None
    } else if age < COPIED_SOLID {
        Some((1.0, COPIED_SOLID - age))
    } else {
        Some(((1.0 - (age - COPIED_SOLID) / COPIED_FADE) as f32, 1.0 / 30.0))
    }
}

fn paint_copied(ui: &Ui, pane: &Pane, rect: Rect, sel_end: Option<Pos2>) {
    let Some(c) = ui.data(|d| d.get_temp::<Copied>(copied_id())) else { return };
    if c.pane != pane.id {
        return;
    }
    let Some((alpha, next)) = copied_phase(ui.input(|i| i.time) - c.at) else {
        ui.data_mut(|d| d.remove::<Copied>(copied_id()));
        return;
    };
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(next));

    let g = ui.painter().layout_no_wrap("✓ Copied".into(), FontId::proportional(12.0), Color32::WHITE.gamma_multiply(alpha));
    let size = g.size() + vec2(16.0, 6.0);
    // Just above and right of the anchor, kept inside the pane; below it when there is no room above.
    let anchor = c.pos.or(sel_end).unwrap_or(pos2(rect.right(), rect.top()));
    let mut min = anchor + vec2(8.0, -size.y - 6.0);
    if min.y < rect.top() + 4.0 {
        min.y = anchor.y + 20.0;
    }
    min.x = min.x.min(rect.right() - size.x - 6.0).max(rect.left() + 6.0);
    min.y = min.y.min(rect.bottom() - size.y - 6.0).max(rect.top() + 4.0);
    let pill = Rect::from_min_size(min, size);
    ui.painter().rect_filled(pill, 9.0, Color32::from_rgb(60, 80, 150).gamma_multiply(alpha));
    ui.painter().galley(pill.min + vec2(8.0, 3.0), g, Color32::WHITE);
}

fn key_bytes(key: Key, m: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |c: char| -> Vec<u8> {
        let modn = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
        if modn > 1 {
            format!("\x1b[1;{modn}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| format!("\x1b[{n}~").into_bytes();
    Some(match key {
        Key::Enter => if m.shift { b"\x1b\r".to_vec() } else { b"\r".to_vec() },
        Key::Backspace => if m.ctrl { vec![0x08] } else { vec![0x7f] },
        Key::Tab => if m.shift { b"\x1b[Z".to_vec() } else { b"\t".to_vec() },
        Key::Escape => vec![0x1b],
        Key::ArrowUp => csi('A'),
        Key::ArrowDown => csi('B'),
        Key::ArrowRight => csi('C'),
        Key::ArrowLeft => csi('D'),
        Key::Home => csi('H'),
        Key::End => csi('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        k if m.ctrl && !m.alt => {
            let name = k.name();
            let c = name.chars().next().filter(|_| name.len() == 1)?;
            match c.to_ascii_lowercase() {
                'a'..='z' => vec![c.to_ascii_lowercase() as u8 - b'a' + 1],
                '[' => vec![0x1b],
                '\\' => vec![0x1c],
                ']' => vec![0x1d],
                '2' | ' ' => vec![0],
                _ => return None,
            }
        }
        Key::Space if m.ctrl => vec![0],
        _ => return None,
    })
}

/// Handle keyboard input for the focused pane.
pub fn handle_keyboard(ui: &Ui, pane: &Pane) {
    let app_cursor = pane.term.lock().unwrap().mode().contains(TermMode::APP_CURSOR);
    let bracketed = pane.term.lock().unwrap().mode().contains(TermMode::BRACKETED_PASTE);
    let events = ui.input(|i| i.events.clone());
    // Alt+key arrives as both a Key and a Text event; we send ESC+key from the Key event only.
    // (AltGr = Ctrl+Alt is the opposite: the Text event carries the character, the Key event is ignored.)
    let alt_key = events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, modifiers, .. } if modifiers.alt && !modifiers.ctrl));
    for ev in events {
        match ev {
            egui::Event::Text(t) => {
                if !alt_key && !t.chars().all(|c| c.is_control()) {
                    pane.write(t.as_bytes());
                }
            }
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                // Ctrl+Shift+* are app shortcuts; Ctrl+C/V arrive as Copy/Paste events.
                if modifiers.ctrl && modifiers.shift {
                    continue;
                }
                if modifiers.ctrl && modifiers.alt {
                    continue; // AltGr: handled via Text
                }
                if modifiers.ctrl && matches!(key, Key::C | Key::V | Key::X) {
                    continue;
                }
                if let Some(mut b) = key_bytes(key, modifiers, app_cursor) {
                    if modifiers.alt && !matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown) {
                        b.insert(0, 0x1b);
                    }
                    pane.write(&b);
                } else if modifiers.alt {
                    // Alt+<char> → ESC <char>
                    let n = key.name();
                    if n.len() == 1 {
                        let mut c = n.to_lowercase();
                        if modifiers.shift {
                            c = c.to_uppercase();
                        }
                        let mut b = vec![0x1b];
                        b.extend_from_slice(c.as_bytes());
                        pane.write(&b);
                    }
                }
            }
            egui::Event::Copy => {
                let sel = pane.term.lock().unwrap().selection_to_string();
                match sel {
                    Some(s) if !s.is_empty() => copy_with_feedback(ui, pane, s, None),
                    _ => pane.write(&[0x03]),
                }
            }
            egui::Event::Paste(text) => paste(pane, &text, bracketed),
            _ => {}
        }
    }
}

/// Send `text` to the pane as a paste (bracketed if the program asked for it).
fn paste(pane: &Pane, text: &str, bracketed: bool) {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        pane.write(b"\x1b[200~");
        pane.write(text.as_bytes());
        pane.write(b"\x1b[201~");
    } else {
        pane.write(text.as_bytes());
    }
}

/// Read text from the system clipboard (egui only lets us write it).
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok().filter(|t| !t.is_empty())
}

/// Mouse selection and scrolling. Finishing a selection copies it; right-click pastes. `resp` is the interaction response for the pane rect.
pub fn handle_mouse(ui: &Ui, pane: &Pane, rect: Rect, resp: &egui::Response) {
    let (cw, ch) = cell_size(ui);
    let origin = rect.min + vec2(4.0, 2.0);
    let point_at = |p: egui::Pos2, display_offset: usize| -> (Point, Side) {
        let fx = ((p.x - origin.x) / cw).max(0.0);
        let col = (fx as usize).min(pane.cols.saturating_sub(1));
        let row = (((p.y - origin.y) / ch).max(0.0) as i32).min(pane.rows as i32 - 1);
        let side = if fx.fract() < 0.5 { Side::Left } else { Side::Right };
        (Point::new(Line(row - display_offset as i32), Column(col)), side)
    };

    let mut term = pane.term.lock().unwrap();
    let off = term.grid().display_offset();
    if resp.triple_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let (pt, side) = point_at(p, off);
            term.selection = Some(Selection::new(SelectionType::Lines, pt, side));
        }
    } else if resp.double_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let (pt, side) = point_at(p, off);
            term.selection = Some(Selection::new(SelectionType::Semantic, pt, side));
        }
    } else if resp.drag_started_by(PointerButton::Primary) {
        // Anchor where the button went down: egui reports a drag only after the pointer has moved a few pixels,
        // so a quick drag would otherwise miss the first character.
        if let Some(p) = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos()) {
            let (pt, side) = point_at(p, off);
            term.selection = Some(Selection::new(SelectionType::Simple, pt, side));
        }
    } else if resp.dragged_by(PointerButton::Primary) {
        if let (Some(p), Some(sel)) = (resp.interact_pointer_pos(), term.selection.as_mut()) {
            let (pt, side) = point_at(p, off);
            sel.update(pt, side);
        }
    } else if resp.clicked() {
        term.selection = None;
    }

    // Copy on select: when a drag ends, or a word/line is picked by double/triple click.
    if resp.drag_stopped_by(PointerButton::Primary) || resp.double_clicked() || resp.triple_clicked() {
        if let Some(s) = term.selection_to_string().filter(|s| !s.is_empty()) {
            let pos = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
            copy_with_feedback(ui, pane, s, pos);
        }
    }

    // Right-click pastes the clipboard (and drops the selection, like Windows Terminal).
    if resp.secondary_clicked() {
        let bracketed = term.mode().contains(TermMode::BRACKETED_PASTE);
        term.selection = None;
        drop(term);
        if let Some(text) = clipboard_text() {
            paste(pane, &text, bracketed);
        }
        return;
    }

    if !resp.hovered() {
        return;
    }
    // Whole lines from the wheel; the remainder carries over so small touchpad deltas still add up.
    let acc_id = resp.id.with("scroll_acc");
    // Raw wheel events (egui's smoothed delta trickles in over frames). A notch is one Line unit;
    // three terminal lines per notch, like Windows' default.
    let rows = pane.rows as f32;
    let delta: f32 = ui.input(|i| {
        i.events.iter().map(|e| match e {
            egui::Event::MouseWheel { unit, delta, .. } => match unit {
                egui::MouseWheelUnit::Point => delta.y / ch,
                egui::MouseWheelUnit::Line => delta.y * 3.0,
                egui::MouseWheelUnit::Page => delta.y * rows,
            },
            _ => 0.0,
        }).sum()
    });
    let acc = ui.data(|d| d.get_temp::<f32>(acc_id).unwrap_or(0.0)) + delta;
    let lines = acc.trunc() as i32;
    ui.data_mut(|d| d.insert_temp(acc_id, acc - lines as f32));
    if lines == 0 {
        return;
    }
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
    let bytes = wheel_bytes(*term.mode(), lines, point_at(pos, 0).0);
    if bytes.is_empty() {
        term.scroll_display(Scroll::Delta(lines));
    } else {
        drop(term);
        pane.write(&bytes);
    }
}

/// What a wheel turn of `lines` (positive = up) sends to the program, if anything.
/// Full-screen programs like Claude Code run on the alternate screen, which has no scrollback:
/// with mouse reporting on they get wheel events, otherwise (alternate scroll mode) arrow keys,
/// like other terminals. Empty means: scroll our own scrollback instead.
fn wheel_bytes(mode: TermMode, lines: i32, at: Point) -> Vec<u8> {
    let n = lines.unsigned_abs().min(30) as usize;
    if mode.intersects(TermMode::MOUSE_MODE) {
        let button = if lines > 0 { 64 } else { 65 };
        let (col, row) = (at.column.0 + 1, at.line.0.max(0) as usize + 1);
        let one = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{button};{col};{row}M").into_bytes()
        } else {
            let enc = |v: usize| (32 + v).min(255) as u8;
            vec![0x1b, b'[', b'M', enc(button), enc(col), enc(row)]
        };
        one.repeat(n)
    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        key.repeat(n)
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_pill_is_solid_then_fades_then_stops_repainting() {
        // Solid: one repaint scheduled for the end of the solid phase, not every frame.
        assert_eq!(copied_phase(0.2), Some((1.0, COPIED_SOLID - 0.2)));
        let (alpha, next) = copied_phase(COPIED_SOLID + COPIED_FADE / 2.0).unwrap();
        assert!((alpha - 0.5).abs() < 1e-3 && next < 0.05);
        assert_eq!(copied_phase(COPIED_SOLID + COPIED_FADE), None);
        assert_eq!(copied_phase(-1.0), None);
    }

    #[test]
    fn wheel_goes_where_the_program_wants_it() {
        let at = Point::new(Line(4), Column(9));
        // Plain shell: scroll our own scrollback.
        assert!(wheel_bytes(TermMode::default(), 3, at).is_empty());
        // Full-screen app without mouse reporting: arrow keys (alternate scroll).
        let alt = TermMode::default() | TermMode::ALT_SCREEN;
        assert_eq!(wheel_bytes(alt, 2, at), b"\x1b[A\x1b[A");
        assert_eq!(wheel_bytes(alt | TermMode::APP_CURSOR, -1, at), b"\x1bOB");
        // Mouse reporting: wheel events at the pointer cell (1-based), SGR or legacy encoding.
        let sgr = alt | TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(wheel_bytes(sgr, 1, at), b"\x1b[<64;10;5M");
        assert_eq!(wheel_bytes(sgr, -2, at), b"\x1b[<65;10;5M\x1b[<65;10;5M");
        assert_eq!(wheel_bytes(TermMode::MOUSE_DRAG, 1, at), vec![0x1b, b'[', b'M', 96, 42, 37]);
    }
}

//! Serialize an emulator's scrollback + screen into VT bytes, so a freshly attached window can rebuild
//! exactly what the daemon's emulator currently shows by feeding it to an empty terminal of the same size.
//!
//! Known limits (the snapshot is a screen image, not a replay of history):
//!  * line-wrap flags of scrollback lines are not restored, so old lines don't reflow when resized later;
//!  * while a full-screen app (alt screen) is active, only the alt screen is restored, not the screen under it;
//!  * scroll regions, saved cursor and the deferred-wrap state of the cursor are not restored.

use std::fmt::Write;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor};

fn significant(c: &Cell) -> bool {
    (c.c != ' ' && c.c != '\0')
        || c.bg != Color::Named(NamedColor::Background)
        || c.flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

fn color_codes(out: &mut String, c: Color, fg: bool) {
    let (base, bright, ext) = if fg { (30, 90, 38) } else { (40, 100, 48) };
    match c {
        Color::Named(n) => {
            let i = n as usize;
            match i {
                0..=7 => {
                    let _ = write!(out, ";{}", base + i);
                }
                8..=15 => {
                    let _ = write!(out, ";{}", bright + i - 8);
                }
                259..=266 => {
                    let _ = write!(out, ";{}", base + i - 259);
                }
                _ => {} // default foreground/background/cursor
            }
        }
        Color::Indexed(i) => {
            let _ = write!(out, ";{ext};5;{i}");
        }
        Color::Spec(rgb) => {
            let _ = write!(out, ";{ext};2;{};{};{}", rgb.r, rgb.g, rgb.b);
        }
    }
}

fn sgr(out: &mut String, fg: Color, bg: Color, flags: Flags) {
    out.push_str("\x1b[0");
    if flags.contains(Flags::BOLD) {
        out.push_str(";1");
    }
    if flags.contains(Flags::DIM) {
        out.push_str(";2");
    }
    if flags.contains(Flags::ITALIC) {
        out.push_str(";3");
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        out.push_str(";4");
    }
    if flags.contains(Flags::INVERSE) {
        out.push_str(";7");
    }
    if flags.contains(Flags::HIDDEN) {
        out.push_str(";8");
    }
    if flags.contains(Flags::STRIKEOUT) {
        out.push_str(";9");
    }
    color_codes(out, fg, true);
    color_codes(out, bg, false);
    out.push('m');
}

const STYLE_FLAGS: Flags = Flags::BOLD
    .union(Flags::DIM)
    .union(Flags::ITALIC)
    .union(Flags::ALL_UNDERLINES)
    .union(Flags::INVERSE)
    .union(Flags::HIDDEN)
    .union(Flags::STRIKEOUT);

pub fn snapshot<L: EventListener>(term: &Term<L>, title: &str) -> Vec<u8> {
    let grid = term.grid();
    let cols = grid.columns();
    let rows = grid.screen_lines();
    let hist = grid.total_lines().saturating_sub(rows);
    let mode = *term.mode();

    let mut out = String::with_capacity((hist + rows) * 24);
    out.push_str("\x1b[0m");
    if !title.is_empty() {
        let clean: String = title.chars().filter(|c| !c.is_control()).collect();
        let _ = write!(out, "\x1b]2;{clean}\x07");
    }
    if mode.contains(TermMode::ALT_SCREEN) {
        out.push_str("\x1b[?1049h");
    }

    let default = (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background), Flags::empty());
    let mut cur = default;
    for line in -(hist as i32)..rows as i32 {
        let mut end = 0;
        for c in 0..cols {
            if significant(&grid[Point::new(Line(line), Column(c))]) {
                end = c + 1;
            }
        }
        let mut c = 0;
        while c < end {
            let cell = &grid[Point::new(Line(line), Column(c))];
            c += 1;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let want = (cell.fg, cell.bg, cell.flags & STYLE_FLAGS);
            if want != cur {
                sgr(&mut out, want.0, want.1, want.2);
                cur = want;
            }
            let ch = if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) || cell.c == '\0' { ' ' } else { cell.c };
            out.push(ch);
            if let Some(z) = cell.zerowidth() {
                out.extend(z.iter());
            }
        }
        if cur != default {
            out.push_str("\x1b[0m");
            cur = default;
        }
        if line < rows as i32 - 1 {
            out.push_str("\r\n");
        }
    }

    let p = grid.cursor.point;
    let _ = write!(out, "\x1b[{};{}H", p.line.0.max(0) + 1, p.column.0 + 1);
    let flag = |m: TermMode, n: u32, out: &mut String| {
        let _ = write!(out, "\x1b[?{n}{}", if mode.contains(m) { 'h' } else { 'l' });
    };
    flag(TermMode::SHOW_CURSOR, 25, &mut out);
    flag(TermMode::APP_CURSOR, 1, &mut out);
    flag(TermMode::BRACKETED_PASTE, 2004, &mut out);
    flag(TermMode::MOUSE_REPORT_CLICK, 1000, &mut out);
    flag(TermMode::MOUSE_DRAG, 1002, &mut out);
    flag(TermMode::MOUSE_MOTION, 1003, &mut out);
    flag(TermMode::SGR_MOUSE, 1006, &mut out);
    flag(TermMode::FOCUS_IN_OUT, 1004, &mut out);
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{new_term, Listener};
    use alacritty_terminal::vte::ansi::Processor;
    use std::sync::{Arc, Mutex};

    fn term(cols: usize, rows: usize) -> Term<Listener> {
        new_term(cols, rows, Listener { writer: None, title: Arc::new(Mutex::new(String::new())), ctx: None })
    }

    fn feed(t: &mut Term<Listener>, bytes: &[u8]) {
        let mut p: Processor = Processor::new();
        p.advance(t, bytes);
    }

    fn assert_same(a: &Term<Listener>, b: &Term<Listener>) {
        let (ga, gb) = (a.grid(), b.grid());
        assert_eq!(ga.total_lines(), gb.total_lines(), "scrollback length");
        assert_eq!(ga.cursor.point, gb.cursor.point, "cursor");
        let hist = ga.total_lines() - ga.screen_lines();
        for line in -(hist as i32)..ga.screen_lines() as i32 {
            for col in 0..ga.columns() {
                let (x, y) = (&ga[Point::new(Line(line), Column(col))], &gb[Point::new(Line(line), Column(col))]);
                let ctx = format!("line {line} col {col}");
                assert_eq!(x.c, y.c, "char at {ctx}");
                assert_eq!(x.fg, y.fg, "fg at {ctx}");
                assert_eq!(x.bg, y.bg, "bg at {ctx}");
                assert_eq!(x.flags & !Flags::WRAPLINE, y.flags & !Flags::WRAPLINE, "flags at {ctx}");
            }
        }
        assert_eq!(a.mode(), b.mode(), "modes");
    }

    #[test]
    fn round_trips_screen_colors_wide_chars_scrollback_and_modes() {
        let mut a = term(40, 10);
        let mut s = String::from("\x1b[1;31mred bold\x1b[0m plain\r\n\x1b[48;2;1;2;3mbg\x1b[0m \x1b[4;38;5;200munder\x1b[0m\r\n日本語 wide\r\n");
        for i in 0..30 {
            s.push_str(&format!("line {i}\r\n"));
        }
        s.push_str("\x1b[7minverse\x1b[0m end\x1b[3;5H\x1b[?2004h\x1b[?25l");
        feed(&mut a, s.as_bytes());

        let snap = snapshot(&a, "my title");
        let mut b = term(40, 10);
        feed(&mut b, &snap);
        assert_same(&a, &b);
    }

    #[test]
    fn round_trips_alt_screen_app() {
        let mut a = term(30, 8);
        feed(&mut a, b"\x1b[?1049h\x1b[2J\x1b[1;1Hhello alt\x1b[5;3H\x1b[42mgreen\x1b[0m\x1b[?1000h\x1b[?1006h");
        let mut b = term(30, 8);
        feed(&mut b, &snapshot(&a, ""));
        assert!(b.mode().contains(TermMode::ALT_SCREEN));
        assert_same(&a, &b);
    }

    #[test]
    fn empty_terminal_snapshot_is_harmless() {
        let a = term(20, 5);
        let mut b = term(20, 5);
        feed(&mut b, &snapshot(&a, ""));
        assert_same(&a, &b);
    }
}

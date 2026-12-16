//! A pixel-art critter that shows an agent's state. Everything is drawn from whole-pixel blocks on a 15x14 grid
//! (no smooth shapes), so it stays crisp at any size.
//!
//! Working: legs scurry, arms type, eyes dart, sparks orbit.   Idle: asleep, breathing, floating Zs.
//! Waiting: hops, waves one arm, "!" bubble.   Done: grey, arms up, happy ^ ^ eyes, twinkle.
//! The orchestrator wears a pixel crown.

use egui::{Color32, Painter, Pos2, Rect, pos2, vec2};

use crate::agents::AgentState;

pub fn state_color(s: AgentState) -> Color32 {
    match s {
        AgentState::Idle => Color32::from_rgb(120, 190, 140),
        AgentState::Working => Color32::from_rgb(120, 165, 245),
        AgentState::Waiting => Color32::from_rgb(245, 175, 65),
        AgentState::Done => Color32::from_gray(130),
    }
}

pub fn state_label(s: AgentState) -> &'static str {
    match s {
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Waiting => "needs you",
        AgentState::Done => "done",
    }
}

struct Grid<'a> {
    p: &'a Painter,
    ox: f32,
    oy: f32,
    u: f32,
}

impl Grid<'_> {
    fn r(&self, x: i32, y: i32, w: i32, h: i32, c: Color32) {
        if w > 0 && h > 0 {
            let min = pos2(self.ox + x as f32 * self.u, self.oy + y as f32 * self.u);
            self.p.rect_filled(Rect::from_min_size(min, vec2(w as f32 * self.u, h as f32 * self.u)), 0.0, c);
        }
    }
    fn dot(&self, x: i32, y: i32, c: Color32) {
        self.r(x, y, 1, 1, c);
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Draw the critter centred at `c`, roughly `size` px wide. `t` is time in seconds.
pub fn draw(p: &Painter, c: Pos2, size: f32, state: AgentState, t: f64, crown: bool) {
    let t = t as f32;
    let u = (size / 15.0).floor().max(2.0);
    let g = Grid { p, ox: (c.x - 7.5 * u).round(), oy: (c.y - 7.0 * u).round(), u };

    let main = if state == AgentState::Done { Color32::from_gray(112) } else { state_color(state) };
    let hi = mix(main, Color32::WHITE, 0.28);
    let lo = mix(main, Color32::BLACK, 0.38);
    let ink = Color32::from_rgb(22, 22, 28);
    let frame = ((t * 8.0) as i64).rem_euclid(2) as i32;

    // Hop height (grid rows) when waiting for the user.
    let lift = if state == AgentState::Waiting { ((t * 5.0).sin().abs() * 2.0).round() as i32 } else { 0 };
    let top = 4 - lift;
    // Breathing while asleep.
    let breath = (state == AgentState::Idle && (t * 0.7).sin() > 0.35) as i32;

    // Ground shadow (shrinks while hopping).
    let sw = if lift > 0 { 5 } else { 7 };
    g.r(7 - sw / 2, 12, sw, 1, Color32::from_black_alpha(90));

    // Sparks orbiting behind the body while working.
    if state == AgentState::Working {
        for i in 0..3 {
            let a = t * 3.0 + i as f32 * std::f32::consts::TAU / 3.0;
            let x = (7.0 + a.cos() * 6.5).round() as i32;
            let y = (6.5 + a.sin() * 4.5).round() as i32;
            g.dot(x, y, mix(main, Color32::WHITE, 0.5));
        }
    }

    // Legs (four).
    for i in 0..4 {
        let h = if state == AgentState::Working && (i + frame) % 2 == 0 { 1 } else { 2 };
        g.r(4 + 2 * i, top + 6, 1, h, lo);
    }

    // Arms.
    let (ly, ry) = match state {
        AgentState::Working => (top + 2 + frame, top + 3 - frame),
        AgentState::Done => (top, top),
        AgentState::Waiting => (top + 2, if frame == 0 { top - 1 } else { top }),
        AgentState::Idle => (top + 2 + breath, top + 2 + breath),
    };
    g.r(1, ly, 2, 2, main);
    let rx = if state == AgentState::Waiting && frame == 1 { 13 } else { 12 };
    g.r(rx, ry, 2, 2, main);

    // Body: a block with its corners cut, lighter on top and darker underneath.
    let y0 = top + breath;
    let h = 6 - breath;
    g.r(4, y0, 7, 1, hi);
    g.r(3, y0 + 1, 9, h - 2, main);
    g.r(4, top + 5, 7, 1, lo);

    // Eyes.
    match state {
        AgentState::Working => {
            let look = [0, 1, 2, 1][((t * 1.5) as usize) % 4] - 1;
            g.r(5 + look, top + 2, 1, 2, ink);
            g.r(9 + look, top + 2, 1, 2, ink);
        }
        AgentState::Waiting => {
            for x in [4, 9] {
                g.r(x, top + 1, 2, 3, Color32::WHITE);
            }
            g.r(5, top + 2, 1, 2, ink);
            g.r(9, top + 2, 1, 2, ink);
        }
        AgentState::Idle => {
            // asleep: flat closed eyes
            g.r(4, top + 3 + breath, 2, 1, ink);
            g.r(9, top + 3 + breath, 2, 1, ink);
        }
        AgentState::Done => {
            // happy ^ ^
            for x0 in [4, 8] {
                g.dot(x0, top + 3, Color32::from_gray(225));
                g.dot(x0 + 1, top + 2, Color32::from_gray(225));
                g.dot(x0 + 2, top + 3, Color32::from_gray(225));
            }
        }
    }

    // Crown for the orchestrator.
    if crown {
        let gold = Color32::from_rgb(240, 200, 80);
        for x in [5, 7, 9] {
            g.dot(x, top - 2, gold);
        }
        g.r(5, top - 1, 5, 1, gold);
    }

    // Decorations.
    match state {
        AgentState::Idle => {
            for i in 0..3 {
                let ph = (t * 0.5 + i as f32 / 3.0).fract();
                let (x, y) = (11 + (ph * 3.0) as i32, 3 - (ph * 3.0) as i32);
                let zc = main.gamma_multiply(1.0 - ph);
                g.r(x, y, 3, 1, zc);
                g.dot(x + 1, y + 1, zc);
                g.r(x, y + 2, 3, 1, zc);
            }
        }
        AgentState::Waiting => {
            // "!" speech bubble, top-left (the waving arm is on the right)
            g.r(1, 0, 3, 5, Color32::WHITE);
            g.r(0, 1, 5, 3, Color32::WHITE);
            let bang = Color32::from_rgb(200, 110, 20);
            g.r(2, 1, 1, 2, bang);
            g.dot(2, 3, bang);
        }
        AgentState::Done => {
            if (t * 0.4).fract() < 0.5 {
                let s = Color32::from_gray(210);
                g.dot(12, 1, s);
                g.r(11, 2, 3, 1, s);
                g.dot(12, 3, s);
            }
        }
        AgentState::Working => {}
    }
}

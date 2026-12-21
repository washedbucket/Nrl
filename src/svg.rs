//! SVG path data (`d="M10 5a2 2 0 1 1 4 0…"`) to a [`Path`]: every command, absolute and relative, with arcs turned
//! into cubic curves. Enough for icon sets such as the one the Cascade interface draws with.

use crate::path::Path;
use std::f32::consts::PI;

/// Parses SVG path data. Anything it cannot read ends the path there, as browsers do.
pub fn parse(d: &str) -> Path {
    let mut path = Path::new();
    let mut tokens = Tokens { s: d.as_bytes(), i: 0 };
    let (mut cx, mut cy, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    // Last control point, for the smooth S and T commands.
    let (mut lx, mut ly) = (0.0f32, 0.0f32);
    let mut last = b' ';
    let mut cmd = b' ';
    loop {
        tokens.skip();
        let Some(&c) = tokens.s.get(tokens.i) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            tokens.i += 1;
        } else if cmd == b' ' {
            break;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        macro_rules! num {
            () => {
                match tokens.number() {
                    Some(v) => v,
                    None => break,
                }
            };
        }
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (x, y) = (num!() + ox, num!() + oy);
                path.move_to(x, y);
                (cx, cy, sx, sy) = (x, y, x, y);
                // Further pairs after a move are lines.
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let (x, y) = (num!() + ox, num!() + oy);
                path.line_to(x, y);
                (cx, cy) = (x, y);
            }
            b'H' => {
                cx = num!() + ox;
                path.line_to(cx, cy);
            }
            b'V' => {
                cy = num!() + oy;
                path.line_to(cx, cy);
            }
            b'C' => {
                let (x1, y1, x2, y2, x, y) =
                    (num!() + ox, num!() + oy, num!() + ox, num!() + oy, num!() + ox, num!() + oy);
                path.cubic_to(x1, y1, x2, y2, x, y);
                (lx, ly, cx, cy) = (x2, y2, x, y);
            }
            b'S' => {
                let (x1, y1) = if matches!(last, b'C' | b'S') { (2.0 * cx - lx, 2.0 * cy - ly) } else { (cx, cy) };
                let (x2, y2, x, y) = (num!() + ox, num!() + oy, num!() + ox, num!() + oy);
                path.cubic_to(x1, y1, x2, y2, x, y);
                (lx, ly, cx, cy) = (x2, y2, x, y);
            }
            b'Q' => {
                let (x1, y1, x, y) = (num!() + ox, num!() + oy, num!() + ox, num!() + oy);
                path.quad_to(x1, y1, x, y);
                (lx, ly, cx, cy) = (x1, y1, x, y);
            }
            b'T' => {
                let (x1, y1) = if matches!(last, b'Q' | b'T') { (2.0 * cx - lx, 2.0 * cy - ly) } else { (cx, cy) };
                let (x, y) = (num!() + ox, num!() + oy);
                path.quad_to(x1, y1, x, y);
                (lx, ly, cx, cy) = (x1, y1, x, y);
            }
            b'A' => {
                let (rx, ry, rot) = (num!(), num!(), num!());
                let (Some(large), Some(sweep)) = (tokens.flag(), tokens.flag()) else { break };
                let (x, y) = (num!() + ox, num!() + oy);
                arc(&mut path, (cx, cy), rx, ry, rot, large, sweep, (x, y));
                (cx, cy) = (x, y);
            }
            b'Z' => {
                path.close();
                (cx, cy) = (sx, sy);
            }
            _ => break,
        }
        last = cmd.to_ascii_uppercase();
    }
    path
}

struct Tokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl Tokens<'_> {
    fn skip(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace() || *c == b',') {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let at = |i: usize| self.s.get(i).copied().unwrap_or(0);
        let mut i = self.i;
        if matches!(at(i), b'+' | b'-') {
            i += 1;
        }
        let mut dot = false;
        while at(i).is_ascii_digit() || (at(i) == b'.' && !dot) {
            dot |= at(i) == b'.';
            i += 1;
        }
        if matches!(at(i), b'e' | b'E')
            && (at(i + 1).is_ascii_digit() || (matches!(at(i + 1), b'+' | b'-') && at(i + 2).is_ascii_digit()))
        {
            i += 2;
            while at(i).is_ascii_digit() {
                i += 1;
            }
        }
        self.i = i;
        std::str::from_utf8(&self.s[start..i]).ok()?.parse().ok()
    }

    /// Arc flags may be written without separators (`a1 1 0 01 2 2`).
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}

/// An elliptical arc from `from` to `to`, as cubic curves (SVG 1.1 appendix F.6).
#[allow(clippy::too_many_arguments)]
fn arc(path: &mut Path, from: (f32, f32), rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool, to: (f32, f32)) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        path.line_to(to.0, to.1);
        return;
    }
    let (sin, cos) = (rotation * PI / 180.0).sin_cos();
    let (dx, dy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = if den > 0.0 { (num / den).sqrt() } else { 0.0 };
    if large == sweep {
        k = -k;
    }
    let (cxp, cyp) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let (cx, cy) = (cos * cxp - sin * cyp + (from.0 + to.0) / 2.0, sin * cxp + cos * cyp + (from.1 + to.1) / 2.0);
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let start = angle(1.0, 0.0, (x1 - cxp) / rx, (y1 - cyp) / ry);
    let mut delta = angle((x1 - cxp) / rx, (y1 - cyp) / ry, (-x1 - cxp) / rx, (-y1 - cyp) / ry);
    if !sweep && delta > 0.0 {
        delta -= 2.0 * PI;
    } else if sweep && delta < 0.0 {
        delta += 2.0 * PI;
    }
    let segments = (delta.abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let step = delta / segments as f32;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |a: f32| {
        let (s, c) = a.sin_cos();
        (cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos)
    };
    let tangent = |a: f32| {
        let (s, c) = a.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    let mut a = start;
    for i in 0..segments {
        let b = a + step;
        let (p0, p3) = (point(a), if i + 1 == segments { to } else { point(b) });
        let (d0, d3) = (tangent(a), tangent(b));
        path.cubic_to(p0.0 + t * d0.0, p0.1 + t * d0.1, p3.0 - t * d3.0, p3.1 - t * d3.1, p3.0, p3.1);
        a = b;
    }
}

//! Vector paths: lines and quadratic and cubic Bézier curves, shapes built from them, flattening to line segments
//! under a transform, and strokes turned into fillable outlines.

use crate::geometry::{Point, Rect, Transform, point};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub segments: Vec<Segment>,
}

/// The cubic control-point distance that draws a quarter circle (4/3 tan(pi/8)).
const KAPPA: f32 = 0.552_284_8;

impl Path {
    pub fn new() -> Path {
        Path::default()
    }

    pub fn move_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.segments.push(Segment::Move(point(x, y)));
        self
    }

    pub fn line_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.segments.push(Segment::Line(point(x, y)));
        self
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) -> &mut Self {
        self.segments.push(Segment::Quad(point(cx, cy), point(x, y)));
        self
    }

    pub fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) -> &mut Self {
        self.segments.push(Segment::Cubic(point(c1x, c1y), point(c2x, c2y), point(x, y)));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.segments.push(Segment::Close);
        self
    }

    pub fn rect(r: Rect) -> Path {
        let mut p = Path::new();
        p.move_to(r.x, r.y).line_to(r.right(), r.y).line_to(r.right(), r.bottom()).line_to(r.x, r.bottom()).close();
        p
    }

    /// A rectangle with each corner rounded by up to `radius` (clamped to half the shorter side).
    pub fn rounded_rect(r: Rect, radius: f32) -> Path {
        let radius = radius.min(r.width / 2.0).min(r.height / 2.0).max(0.0);
        if radius <= 0.0 {
            return Path::rect(r);
        }
        let k = radius * (1.0 - KAPPA);
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let mut p = Path::new();
        p.move_to(x0 + radius, y0)
            .line_to(x1 - radius, y0)
            .cubic_to(x1 - k, y0, x1, y0 + k, x1, y0 + radius)
            .line_to(x1, y1 - radius)
            .cubic_to(x1, y1 - k, x1 - k, y1, x1 - radius, y1)
            .line_to(x0 + radius, y1)
            .cubic_to(x0 + k, y1, x0, y1 - k, x0, y1 - radius)
            .line_to(x0, y0 + radius)
            .cubic_to(x0, y0 + k, x0 + k, y0, x0 + radius, y0)
            .close();
        p
    }

    pub fn ellipse(center: Point, rx: f32, ry: f32) -> Path {
        let (kx, ky) = (rx * KAPPA, ry * KAPPA);
        let (cx, cy) = (center.x, center.y);
        let mut p = Path::new();
        p.move_to(cx + rx, cy)
            .cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry)
            .cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy)
            .cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry)
            .cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy)
            .close();
        p
    }

    pub fn circle(center: Point, radius: f32) -> Path {
        Path::ellipse(center, radius, radius)
    }

    /// The path as closed polylines in device space; curves are split until they stay within `tolerance` pixels.
    pub fn flatten(&self, transform: &Transform, tolerance: f32) -> Vec<Vec<Point>> {
        let tolerance = (tolerance / transform.scale_factor().max(1e-6)).max(1e-4);
        let mut out: Vec<Vec<Point>> = Vec::new();
        let mut current: Vec<Point> = Vec::new();
        let (mut start, mut last) = (point(0.0, 0.0), point(0.0, 0.0));
        let finish = |current: &mut Vec<Point>, out: &mut Vec<Vec<Point>>| {
            if current.len() > 1 {
                out.push(std::mem::take(current).into_iter().map(|p| transform.apply(p)).collect());
            } else {
                current.clear();
            }
        };
        for segment in &self.segments {
            match *segment {
                Segment::Move(p) => {
                    finish(&mut current, &mut out);
                    current.push(p);
                    (start, last) = (p, p);
                }
                Segment::Line(p) => {
                    if current.is_empty() {
                        current.push(last);
                    }
                    current.push(p);
                    last = p;
                }
                Segment::Quad(c, p) => {
                    if current.is_empty() {
                        current.push(last);
                    }
                    let steps = curve_steps((last - c * 2.0 + p).length(), tolerance);
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        current.push(last.lerp(c, t).lerp(c.lerp(p, t), t));
                    }
                    last = p;
                }
                Segment::Cubic(c1, c2, p) => {
                    if current.is_empty() {
                        current.push(last);
                    }
                    let dd = (last - c1 * 2.0 + c2).length().max((c1 - c2 * 2.0 + p).length());
                    let steps = curve_steps(dd * 1.5, tolerance);
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let (a, b, c) = (last.lerp(c1, t), c1.lerp(c2, t), c2.lerp(p, t));
                        current.push(a.lerp(b, t).lerp(b.lerp(c, t), t));
                    }
                    last = p;
                }
                Segment::Close => {
                    finish(&mut current, &mut out);
                    last = start;
                }
            }
        }
        finish(&mut current, &mut out);
        out
    }

    /// The outline a stroke of `width` covers, as a fillable path: each segment a quad and each joint a round cap,
    /// all wound the same way so overlaps add up instead of cancelling.
    pub fn stroke(&self, width: f32, transform: &Transform, tolerance: f32) -> Vec<Vec<Point>> {
        let half = width * transform.scale_factor() / 2.0;
        let mut out = Vec::new();
        let round = |c: Point| -> Vec<Point> {
            let n = ((half * std::f32::consts::PI / tolerance.max(0.1)).sqrt() as usize).clamp(6, 64);
            (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    point(c.x + half * a.cos(), c.y + half * a.sin())
                })
                .collect()
        };
        let open = self.open_polylines(transform, tolerance);
        for line in &open {
            for pair in line.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let d = b - a;
                let len = d.length();
                if len < 1e-6 {
                    continue;
                }
                let n = point(-d.y / len * half, d.x / len * half);
                out.push(vec![a + n, b + n, b - n, a - n]);
            }
            if half > 0.75 {
                for p in line {
                    out.push(round(*p));
                }
            }
        }
        for poly in &mut out {
            if signed_area(poly) < 0.0 {
                poly.reverse();
            }
        }
        out
    }

    /// Like `flatten`, but closed subpaths repeat their first point so the stroke closes.
    fn open_polylines(&self, transform: &Transform, tolerance: f32) -> Vec<Vec<Point>> {
        let mut closes = Vec::new();
        let mut open = false;
        for s in &self.segments {
            match s {
                Segment::Move(_) => {
                    if open {
                        closes.push(false);
                    }
                    open = true;
                }
                Segment::Close => {
                    closes.push(true);
                    open = false;
                }
                _ => {}
            }
        }
        if open {
            closes.push(false);
        }
        self.flatten(transform, tolerance)
            .into_iter()
            .zip(closes.into_iter().chain(std::iter::repeat(false)))
            .map(|(mut line, closed)| {
                if closed {
                    line.push(line[0]);
                }
                line
            })
            .collect()
    }

    pub fn bounds(&self) -> Rect {
        let mut b: Option<(Point, Point)> = None;
        let mut add = |p: Point| {
            b = Some(match b {
                None => (p, p),
                Some((lo, hi)) => (point(lo.x.min(p.x), lo.y.min(p.y)), point(hi.x.max(p.x), hi.y.max(p.y))),
            })
        };
        for s in &self.segments {
            match *s {
                Segment::Move(p) | Segment::Line(p) => add(p),
                Segment::Quad(c, p) => {
                    add(c);
                    add(p)
                }
                Segment::Cubic(c1, c2, p) => {
                    add(c1);
                    add(c2);
                    add(p)
                }
                Segment::Close => {}
            }
        }
        b.map_or(Rect::default(), |(lo, hi)| crate::geometry::rect(lo.x, lo.y, hi.x - lo.x, hi.y - lo.y))
    }
}

fn curve_steps(second_difference: f32, tolerance: f32) -> usize {
    ((second_difference / (8.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 256)
}

pub fn signed_area(poly: &[Point]) -> f32 {
    let mut sum = 0.0;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        sum += a.x * b.y - b.x * a.y;
    }
    sum / 2.0
}

impl Path {
    pub fn from_svg(d: &str) -> Option<Path> {
        let b = d.as_bytes();
        let mut pos = 0;
        let mut path = Path::new();
        let (mut cx, mut cy, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut cmd = b' ';
        let mut prev_cubic: Option<(f32, f32)> = None;
        let mut prev_quad: Option<(f32, f32)> = None;
        loop {
            while pos < b.len() && (b[pos].is_ascii_whitespace() || b[pos] == b',') {
                pos += 1;
            }
            if pos >= b.len() {
                break;
            }
            if b[pos].is_ascii_alphabetic() {
                cmd = b[pos];
                pos += 1;
                if cmd == b'Z' || cmd == b'z' {
                    path.close();
                    cx = sx;
                    cy = sy;
                    prev_cubic = None;
                    prev_quad = None;
                    continue;
                }
            } else if cmd == b' ' {
                return None;
            }
            let rel = cmd.is_ascii_lowercase();
            let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
            match cmd.to_ascii_uppercase() {
                b'M' => {
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.move_to(x, y);
                    (cx, cy, sx, sy) = (x, y, x, y);
                    cmd = if rel { b'l' } else { b'L' };
                    prev_cubic = None;
                    prev_quad = None;
                }
                b'L' => {
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.line_to(x, y);
                    (cx, cy) = (x, y);
                    prev_cubic = None;
                    prev_quad = None;
                }
                b'H' => {
                    let x = scan_num(d, &mut pos)? + ox;
                    path.line_to(x, cy);
                    cx = x;
                    prev_cubic = None;
                    prev_quad = None;
                }
                b'V' => {
                    let y = scan_num(d, &mut pos)? + oy;
                    path.line_to(cx, y);
                    cy = y;
                    prev_cubic = None;
                    prev_quad = None;
                }
                b'C' => {
                    let (x1, y1) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    let (x2, y2) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.cubic_to(x1, y1, x2, y2, x, y);
                    prev_cubic = Some((x2, y2));
                    prev_quad = None;
                    (cx, cy) = (x, y);
                }
                b'S' => {
                    let (c1x, c1y) = match prev_cubic {
                        Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                        None => (cx, cy),
                    };
                    let (x2, y2) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.cubic_to(c1x, c1y, x2, y2, x, y);
                    prev_cubic = Some((x2, y2));
                    prev_quad = None;
                    (cx, cy) = (x, y);
                }
                b'Q' => {
                    let (qx, qy) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.quad_to(qx, qy, x, y);
                    prev_quad = Some((qx, qy));
                    prev_cubic = None;
                    (cx, cy) = (x, y);
                }
                b'T' => {
                    let (qx, qy) = match prev_quad {
                        Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                        None => (cx, cy),
                    };
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    path.quad_to(qx, qy, x, y);
                    prev_quad = Some((qx, qy));
                    prev_cubic = None;
                    (cx, cy) = (x, y);
                }
                b'A' => {
                    let (rx, ry, phi) = (scan_num(d, &mut pos)?, scan_num(d, &mut pos)?, scan_num(d, &mut pos)?);
                    let large = scan_flag(b, &mut pos)?;
                    let sweep = scan_flag(b, &mut pos)?;
                    let (x, y) = (scan_num(d, &mut pos)? + ox, scan_num(d, &mut pos)? + oy);
                    arc(&mut path, (cx, cy), rx, ry, phi, large, sweep, (x, y));
                    (cx, cy) = (x, y);
                    prev_cubic = None;
                    prev_quad = None;
                }
                _ => return None,
            }
        }
        Some(path)
    }
}

fn skip_separators(b: &[u8], pos: &mut usize) {
    while *pos < b.len() && (b[*pos].is_ascii_whitespace() || b[*pos] == b',') {
        *pos += 1;
    }
}

fn scan_num(d: &str, pos: &mut usize) -> Option<f32> {
    let b = d.as_bytes();
    skip_separators(b, pos);
    let start = *pos;
    if *pos < b.len() && (b[*pos] == b'+' || b[*pos] == b'-') {
        *pos += 1;
    }
    while *pos < b.len() && (b[*pos].is_ascii_digit() || b[*pos] == b'.') {
        *pos += 1;
    }
    if *pos < b.len() && (b[*pos] == b'e' || b[*pos] == b'E') {
        *pos += 1;
        if *pos < b.len() && (b[*pos] == b'+' || b[*pos] == b'-') {
            *pos += 1;
        }
        while *pos < b.len() && b[*pos].is_ascii_digit() {
            *pos += 1;
        }
    }
    d.get(start..*pos)?.parse::<f32>().ok()
}

fn scan_flag(b: &[u8], pos: &mut usize) -> Option<bool> {
    skip_separators(b, pos);
    let v = *b.get(*pos)?;
    *pos += 1;
    match v {
        b'0' => Some(false),
        b'1' => Some(true),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn arc(path: &mut Path, from: (f32, f32), rx: f32, ry: f32, phi_deg: f32, large: bool, sweep: bool, to: (f32, f32)) {
    let (x1, y1) = from;
    let (x2, y2) = to;
    if x1 == x2 && y1 == y2 {
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 {
        path.line_to(x2, y2);
        return;
    }
    let (sp, cp) = phi_deg.to_radians().sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cp * dx + sp * dy, -sp * dx + cp * dy);
    let lambda = x1p * x1p / (rx * rx) + y1p * y1p / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = (num.max(0.0) / den).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let (cx, cy) = (cp * cxp - sp * cyp + (x1 + x2) / 2.0, sp * cxp + cp * cyp + (y1 + y2) / 2.0);
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }
    let segments = (dtheta.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = dtheta / segments as f32;
    let alpha = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |t: f32| {
        let (ex, ey) = (rx * t.cos(), ry * t.sin());
        (cp * ex - sp * ey + cx, sp * ex + cp * ey + cy)
    };
    let tangent = |t: f32| {
        let (ex, ey) = (-rx * t.sin(), ry * t.cos());
        (cp * ex - sp * ey, sp * ex + cp * ey)
    };
    let mut t = theta1;
    for _ in 0..segments {
        let p0 = point(t);
        let d0 = tangent(t);
        let t2 = t + step;
        let p3 = point(t2);
        let d3 = tangent(t2);
        path.cubic_to(p0.0 + alpha * d0.0, p0.1 + alpha * d0.1, p3.0 - alpha * d3.0, p3.1 - alpha * d3.1, p3.0, p3.1);
        t = t2;
    }
}

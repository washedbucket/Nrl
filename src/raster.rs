//! The rasterizer: polygons in, anti-aliased coverage out. Each edge adds the area it covers to an accumulation
//! buffer, and a running sum along each row turns those areas into coverage (the method of font-rs and
//! stb_truetype). Exact for non-overlapping shapes; overlapping parts wound the same way add up to full coverage
//! (non-zero rule), which is what text and strokes need.

use crate::geometry::{Point, Rect};

/// Coverage of polygons over a pixel box.
pub struct Mask {
    /// Where the mask sits on the target, in whole pixels.
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    /// One byte of coverage per pixel.
    pub coverage: Vec<u8>,
}

/// Rasterizes `polygons` (device space) inside `clip`; `None` when nothing is covered.
pub fn rasterize(polygons: &[Vec<Point>], clip: Rect) -> Option<Mask> {
    let mut lo = Point { x: f32::MAX, y: f32::MAX };
    let mut hi = Point { x: f32::MIN, y: f32::MIN };
    for p in polygons.iter().flatten() {
        lo = Point { x: lo.x.min(p.x), y: lo.y.min(p.y) };
        hi = Point { x: hi.x.max(p.x), y: hi.y.max(p.y) };
    }
    let x0 = lo.x.floor().max(clip.x.floor()) as i32;
    let y0 = lo.y.floor().max(clip.y.floor()) as i32;
    let x1 = hi.x.ceil().min(clip.right().ceil()) as i32;
    let y1 = hi.y.ceil().min(clip.bottom().ceil()) as i32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let stride = width + 2;
    let mut acc = vec![0f32; stride * height];
    for poly in polygons {
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            line(
                &mut acc,
                stride,
                width,
                height,
                Point { x: a.x - x0 as f32, y: a.y - y0 as f32 },
                Point { x: b.x - x0 as f32, y: b.y - y0 as f32 },
            );
        }
    }
    let mut coverage = vec![0u8; width * height];
    let mut any = false;
    for row in 0..height {
        let mut sum = 0.0f32;
        for col in 0..width {
            sum += acc[row * stride + col];
            let c = (sum.abs().min(1.0) * 255.0 + 0.5) as u8;
            any |= c != 0;
            coverage[row * width + col] = c;
        }
    }
    any.then_some(Mask { x: x0, y: y0, width, height, coverage })
}

fn line(acc: &mut [f32], stride: usize, width: usize, height: usize, p0: Point, p1: Point) {
    if (p0.y - p1.y).abs() <= f32::EPSILON {
        return;
    }
    let (dir, mut p0, mut p1) = if p0.y < p1.y { (1.0, p0, p1) } else { (-1.0, p1, p0) };
    // Left of the box counts as the left edge (the same coverage reaches every pixel to its right); right of it
    // counts as just past the last column.
    let limit = width as f32;
    p0.x = p0.x.clamp(0.0, limit);
    p1.x = p1.x.clamp(0.0, limit);
    let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
    let mut x = p0.x;
    if p0.y < 0.0 {
        x -= p0.y * dxdy;
    }
    let first = p0.y.max(0.0) as usize;
    let last = (p1.y.ceil().max(0.0) as usize).min(height);
    for y in first..last {
        let start = y * stride;
        let dy = ((y + 1) as f32).min(p1.y) - (y as f32).max(p0.y);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let (xa, xb) = (xa.clamp(0.0, limit), xb.clamp(0.0, limit));
        let xa_floor = xa.floor();
        let xa_i = xa_floor as usize;
        let xb_ceil = xb.ceil();
        let xb_i = xb_ceil as usize;
        if xb_i <= xa_i + 1 {
            let mid = 0.5 * (xa + xb) - xa_floor;
            acc[start + xa_i] += d - d * mid;
            acc[start + xa_i + 1] += d * mid;
        } else {
            let s = 1.0 / (xb - xa);
            let fa = xa - xa_floor;
            let a0 = 0.5 * s * (1.0 - fa) * (1.0 - fa);
            let fb = xb - xb_ceil + 1.0;
            let am = 0.5 * s * fb * fb;
            acc[start + xa_i] += d * a0;
            if xb_i == xa_i + 2 {
                acc[start + xa_i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - fa);
                acc[start + xa_i + 1] += d * (a1 - a0);
                for xi in xa_i + 2..xb_i - 1 {
                    acc[start + xi] += d * s;
                }
                let a2 = a1 + (xb_i - xa_i - 3) as f32 * s;
                acc[start + xb_i - 1] += d * (1.0 - a2 - am);
            }
            acc[start + xb_i] += d * am;
        }
        x = xnext;
    }
}

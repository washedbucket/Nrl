//! GPU rendering of a recorded [`Scene`]: the CPU rasterizer's method run in shaders.
//!
//! Each polygon edge becomes a quad reaching from the edge to the right side of its shape; its fragments add the
//! exact signed area the edge covers in each pixel (the integral of `clamp(pixel_right - x(y), 0, 1)` over the
//! pixel's rows) into a half-float accumulation target. A cover pass then turns `min(|sum|, 1)` into coverage,
//! evaluates the paint (solid, linear or radial gradient, image) and blends it over the frame, and a clear pass
//! zeroes the accumulation again. Shapes whose boxes do not overlap share one accumulation pass, so a line of glyphs
//! is three draw calls. The result matches the CPU canvas to within a unit of rounding.
//!
//! Backends: Direct3D 11 on Windows ([`d3d11`]), OpenGL 3.3 elsewhere on desktop ([`gl`]) and Metal on macOS
//! ([`metal`]); all compile their shaders from source at run time.

use crate::canvas::{Fill, Paint, Scene, gradient};
use crate::geometry::Point;
use crate::pixmap::Pixmap;
use std::ops::Range;

#[cfg(windows)]
pub mod d3d11;
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
pub mod gl;
#[cfg(target_os = "macos")]
pub mod metal;

/// Floats per edge vertex: position, then the edge's two end points.
pub const EDGE_FLOATS: usize = 6;
/// Floats per cover vertex: position, premultiplied color, device-to-paint transform (a b c d, e f), kind, ramp
/// row, and paint geometry (gradient start and end, radial center and radius, or image size).
pub const COVER_FLOATS: usize = 18;
/// Texels per gradient ramp row.
pub const RAMP_WIDTH: usize = 256;

pub const KIND_SOLID: f32 = 0.0;
pub const KIND_LINEAR: f32 = 1.0;
pub const KIND_RADIAL: f32 = 2.0;
pub const KIND_IMAGE: f32 = 3.0;

/// Shapes drawn with one accumulation pass: vertex ranges into [`Prepared::edges`] and [`Prepared::covers`].
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub edges: Range<u32>,
    pub covers: Range<u32>,
    /// The scene item whose image the cover pass samples.
    pub image: Option<usize>,
}

/// A scene turned into vertex data, ready for any backend.
#[derive(Default)]
pub struct Prepared {
    pub edges: Vec<f32>,
    pub covers: Vec<f32>,
    pub batches: Vec<Batch>,
    /// Premultiplied RGBA gradient ramps, `RAMP_WIDTH` texels per row; at least one row so the texture exists.
    pub ramps: Vec<u8>,
    pub ramp_rows: u32,
    /// Premultiplied clear color.
    pub clear: [f32; 4],
}

/// A GPU that draws scenes.
pub trait Renderer {
    /// Draws `scene` and reads the frame back.
    fn render(&mut self, scene: &Scene) -> Result<Pixmap, String>;
    fn name(&self) -> String;
}

/// The best renderer this machine offers.
pub fn open() -> Result<Box<dyn Renderer>, String> {
    #[cfg(windows)]
    return d3d11::D3d11::new(false)
        .map(|r| Box::new(r) as Box<dyn Renderer>)
        .or_else(|e| gl::Gl::new().map(|r| Box::new(r) as Box<dyn Renderer>).map_err(|g| format!("{e}; {g}")));
    #[cfg(all(unix, not(target_os = "macos")))]
    return gl::Gl::new().map(|r| Box::new(r) as Box<dyn Renderer>);
    #[cfg(target_os = "macos")]
    return metal::Metal::new().map(|r| Box::new(r) as Box<dyn Renderer>);
    #[allow(unreachable_code)]
    Err("no GPU backend for this platform".into())
}

/// The integer pixel box an item covers: its polygons' bounds inside its clip and the frame (as the CPU rasterizer
/// and painter take them).
fn region(polygons: &[Vec<Point>], clip: crate::geometry::Rect, width: u32, height: u32) -> Option<[f32; 4]> {
    let (mut lx, mut ly, mut hx, mut hy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in polygons.iter().flatten() {
        (lx, ly, hx, hy) = (lx.min(p.x), ly.min(p.y), hx.max(p.x), hy.max(p.y));
    }
    let x0 = lx.floor().max(clip.x.floor()).max(0.0);
    let y0 = ly.floor().max(clip.y.floor()).max(0.0);
    let x1 = hx.ceil().min(clip.right().ceil()).min(width as f32);
    let y1 = hy.ceil().min(clip.bottom().ceil()).min(height as f32);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

fn quad(out: &mut Vec<f32>, [x0, y0, x1, y1]: [f32; 4], rest: &[f32]) {
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y0), (x1, y1), (x0, y1)] {
        out.extend_from_slice(&[x, y]);
        out.extend_from_slice(rest);
    }
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Builds the vertex data and batches for `scene`.
pub fn prepare(scene: &Scene) -> Prepared {
    let mut out = Prepared {
        clear: scene.clear.map_or([0.0; 4], |c| c.premultiplied().map(|v| v as f32 / 255.0)),
        ..Default::default()
    };
    // Regions in the open batch, and their union for a quick miss.
    let mut open: Vec<[f32; 4]> = Vec::new();
    let mut union = [0.0f32; 4];
    for (index, item) in scene.items.iter().enumerate() {
        let Some(r) = region(&item.polygons, item.clip, scene.width, scene.height) else { continue };
        let image = matches!(item.fill, Fill::Image(..));
        let joins = match out.batches.last() {
            Some(b) => b.image.is_none() && !image && !(overlaps(&union, &r) && open.iter().any(|o| overlaps(o, &r))),
            None => false,
        };
        if !joins {
            let (e, c) = ((out.edges.len() / EDGE_FLOATS) as u32, (out.covers.len() / COVER_FLOATS) as u32);
            out.batches.push(Batch { edges: e..e, covers: c..c, image: image.then_some(index) });
            open.clear();
            union = r;
        }
        open.push(r);
        union = [union[0].min(r[0]), union[1].min(r[1]), union[2].max(r[2]), union[3].max(r[3])];
        // Edge quads: from the edge's left end to the region's right side, over the rows it spans.
        for poly in &item.polygons {
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                if (a.y - b.y).abs() <= f32::EPSILON {
                    continue;
                }
                let qy0 = a.y.min(b.y).floor().max(r[1]);
                let qy1 = a.y.max(b.y).ceil().min(r[3]);
                let qx0 = a.x.min(b.x).floor().max(r[0]);
                if qy1 <= qy0 || r[2] <= qx0 {
                    continue;
                }
                quad(&mut out.edges, [qx0, qy0, r[2], qy1], &[a.x, a.y, b.x, b.y]);
            }
        }
        // The cover quad and its paint.
        let (color, kind, inv, geo, row) = match &item.fill {
            Fill::Paint(Paint::Solid(c), t) => (c.premultiplied(), KIND_SOLID, t, [0.0; 4], 0.0),
            Fill::Paint(Paint::Linear { start, end, stops }, t) => {
                ([0; 4], KIND_LINEAR, t, [start.x, start.y, end.x, end.y], ramp(&mut out, stops))
            }
            Fill::Paint(Paint::Radial { center, radius, stops }, t) => {
                ([0; 4], KIND_RADIAL, t, [center.x, center.y, *radius, 0.0], ramp(&mut out, stops))
            }
            Fill::Image(p, t) => ([0; 4], KIND_IMAGE, t, [0.0, 0.0, p.width as f32, p.height as f32], 0.0),
        };
        let c = color.map(|v| v as f32 / 255.0);
        quad(
            &mut out.covers,
            r,
            &[
                c[0], c[1], c[2], c[3], inv.a, inv.b, inv.c, inv.d, inv.e, inv.f, kind, row, geo[0], geo[1], geo[2],
                geo[3],
            ],
        );
        let b = out.batches.last_mut().expect("a batch is open");
        b.edges.end = (out.edges.len() / EDGE_FLOATS) as u32;
        b.covers.end = (out.covers.len() / COVER_FLOATS) as u32;
    }
    if out.ramp_rows == 0 {
        out.ramps = vec![0; RAMP_WIDTH * 4];
        out.ramp_rows = 1;
    }
    out
}

/// Adds a gradient ramp row; returns its index.
fn ramp(out: &mut Prepared, stops: &[(f32, crate::geometry::Color)]) -> f32 {
    for i in 0..RAMP_WIDTH {
        out.ramps.extend_from_slice(&gradient(stops, i as f32 / (RAMP_WIDTH - 1) as f32).premultiplied());
    }
    out.ramp_rows += 1;
    (out.ramp_rows - 1) as f32
}

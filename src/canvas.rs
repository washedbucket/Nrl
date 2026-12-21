//! Drawing onto a pixmap: fills and strokes of paths with solid colors or gradients, images, and text, under a
//! stack of transforms and clip rectangles. The same calls can instead be recorded into a [`Scene`] that the GPU
//! renderer ([`crate::gpu`]) draws.

use crate::font::Font;
use crate::geometry::{Color, Point, Rect, Transform, point, rect};
use crate::path::Path;
use crate::pixmap::Pixmap;
use crate::raster::{Mask, rasterize};

/// How far a flattened curve may stray from the true one, in pixels.
const TOLERANCE: f32 = 0.2;

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Color),
    /// From `start` to `end`, with (offset 0 to 1, color) stops in order.
    Linear {
        start: Point,
        end: Point,
        stops: Vec<(f32, Color)>,
    },
    Radial {
        center: Point,
        radius: f32,
        stops: Vec<(f32, Color)>,
    },
}

impl From<Color> for Paint {
    fn from(c: Color) -> Paint {
        Paint::Solid(c)
    }
}

pub(crate) fn gradient(stops: &[(f32, Color)], t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    match stops {
        [] => Color::TRANSPARENT,
        [only] => only.1,
        _ => {
            for pair in stops.windows(2) {
                let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
                if t <= t1 {
                    return if t1 > t0 { c0.lerp(c1, ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)) } else { c1 };
                }
            }
            stops[stops.len() - 1].1
        }
    }
}

#[derive(Clone, Copy)]
struct State {
    transform: Transform,
    clip: Rect,
}

/// Device-space shapes to cover, in drawing order: what a canvas recorded for the GPU.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    /// Fill with this color before the items.
    pub clear: Option<Color>,
    pub items: Vec<Item>,
}

/// One shape: polygons (non-zero, as the CPU rasterizer covers them) inside a clip rectangle.
#[derive(Clone, Debug)]
pub struct Item {
    pub polygons: Vec<Vec<Point>>,
    pub clip: Rect,
    pub fill: Fill,
}

#[derive(Clone, Debug)]
pub enum Fill {
    /// The paint and the device-to-paint transform its gradients are evaluated through.
    Paint(Paint, Transform),
    /// An image and the device-to-image-pixel transform.
    Image(Pixmap, Transform),
}

impl Scene {
    pub fn new(width: u32, height: u32) -> Scene {
        Scene { width, height, ..Default::default() }
    }
}

enum Sink<'a> {
    Pixmap(&'a mut Pixmap),
    Scene(&'a mut Scene),
}

pub struct Canvas<'a> {
    sink: Sink<'a>,
    state: State,
    saved: Vec<State>,
}

impl<'a> Canvas<'a> {
    pub fn new(target: &'a mut Pixmap) -> Canvas<'a> {
        let clip = rect(0.0, 0.0, target.width as f32, target.height as f32);
        Canvas { sink: Sink::Pixmap(target), state: State { transform: Transform::IDENTITY, clip }, saved: Vec::new() }
    }

    /// A canvas that records into `scene` instead of drawing.
    pub fn record(scene: &'a mut Scene) -> Canvas<'a> {
        let clip = rect(0.0, 0.0, scene.width as f32, scene.height as f32);
        Canvas { sink: Sink::Scene(scene), state: State { transform: Transform::IDENTITY, clip }, saved: Vec::new() }
    }

    pub fn save(&mut self) {
        self.saved.push(self.state);
    }

    pub fn restore(&mut self) {
        if let Some(state) = self.saved.pop() {
            self.state = state;
        }
    }

    pub fn transform(&mut self, t: Transform) {
        self.state.transform = t.then(&self.state.transform);
    }

    pub fn translate(&mut self, x: f32, y: f32) {
        self.transform(Transform::translate(x, y));
    }

    /// Narrows drawing to `r` (in current coordinates; with rotation, to its bounding box).
    pub fn clip(&mut self, r: Rect) {
        let t = &self.state.transform;
        let corners = [
            t.apply(point(r.x, r.y)),
            t.apply(point(r.right(), r.y)),
            t.apply(point(r.x, r.bottom())),
            t.apply(point(r.right(), r.bottom())),
        ];
        let (mut lo, mut hi) = (corners[0], corners[0]);
        for c in corners {
            lo = point(lo.x.min(c.x), lo.y.min(c.y));
            hi = point(hi.x.max(c.x), hi.y.max(c.y));
        }
        self.state.clip = self.state.clip.intersect(&rect(lo.x, lo.y, hi.x - lo.x, hi.y - lo.y));
    }

    pub fn clear(&mut self, color: Color) {
        match &mut self.sink {
            Sink::Pixmap(p) => p.fill(color),
            Sink::Scene(s) => {
                s.items.clear();
                s.clear = Some(color);
            }
        }
    }

    pub fn fill_path(&mut self, path: &Path, paint: &Paint) {
        let polygons = path.flatten(&self.state.transform, TOLERANCE);
        self.cover(polygons, paint);
    }

    pub fn stroke_path(&mut self, path: &Path, width: f32, paint: &Paint) {
        let polygons = path.stroke(width, &self.state.transform, TOLERANCE);
        self.cover(polygons, paint);
    }

    fn cover(&mut self, polygons: Vec<Vec<Point>>, paint: &Paint) {
        let inverse = self.state.transform.invert().unwrap_or(Transform::IDENTITY);
        match &mut self.sink {
            Sink::Pixmap(target) => {
                if let Some(mask) = rasterize(&polygons, self.state.clip) {
                    paint_mask(target, &mask, paint, &inverse);
                }
            }
            Sink::Scene(s) => {
                s.items.push(Item { polygons, clip: self.state.clip, fill: Fill::Paint(paint.clone(), inverse) })
            }
        }
    }

    pub fn fill_rect(&mut self, r: Rect, paint: &Paint) {
        self.fill_path(&Path::rect(r), paint);
    }

    pub fn fill_rounded_rect(&mut self, r: Rect, radius: f32, paint: &Paint) {
        self.fill_path(&Path::rounded_rect(r, radius), paint);
    }

    /// A soft shadow under a rounded rectangle: layered fills fading outward, cheap and good enough for UI.
    pub fn shadow(&mut self, r: Rect, radius: f32, blur: f32, color: Color) {
        let steps = (blur.ceil() as usize).clamp(1, 12);
        for i in (1..=steps).rev() {
            let grow = blur * i as f32 / steps as f32;
            let alpha = color.a / steps as f32 * 0.6;
            self.fill_rounded_rect(
                rect(r.x - grow, r.y - grow, r.width + 2.0 * grow, r.height + 2.0 * grow),
                radius + grow,
                &Paint::Solid(color.with_alpha(alpha / color.a.max(1e-6))),
            );
        }
    }

    /// Draws `image` scaled into `dest`, sampled bilinearly through the inverse transform.
    pub fn draw_image(&mut self, image: &Pixmap, dest: Rect) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let polygons = Path::rect(dest).flatten(&self.state.transform, TOLERANCE);
        let to_image = Transform::scale(dest.width / image.width as f32, dest.height / image.height as f32)
            .then(&Transform::translate(dest.x, dest.y))
            .then(&self.state.transform)
            .invert();
        let Some(inverse) = to_image else { return };
        let target = match &mut self.sink {
            Sink::Pixmap(target) => target,
            Sink::Scene(s) => {
                s.items.push(Item { polygons, clip: self.state.clip, fill: Fill::Image(image.clone(), inverse) });
                return;
            }
        };
        let Some(mask) = rasterize(&polygons, self.state.clip) else { return };
        let width = target.width as usize;
        for row in 0..mask.height {
            for col in 0..mask.width {
                let cover = mask.coverage[row * mask.width + col] as u32;
                if cover == 0 {
                    continue;
                }
                let (dx, dy) = (mask.x + col as i32, mask.y + row as i32);
                if dx < 0 || dy < 0 || dx as u32 >= target.width || dy as u32 >= target.height {
                    continue;
                }
                let p = inverse.apply(point(dx as f32 + 0.5, dy as f32 + 0.5));
                let px = bilinear(image, p.x - 0.5, p.y - 0.5);
                target.blend((dy as usize * width + dx as usize) * 4, px, cover);
            }
        }
    }

    /// Draws one line of text with its baseline starting at `origin`; returns the advance. Characters the font
    /// lacks come from its fallbacks; color glyphs (layered or bitmap emoji) keep their own colors.
    pub fn draw_text(&mut self, font: &Font, size: f32, origin: Point, text: &str, color: Color) -> f32 {
        self.draw_text_slanted(font, size, origin, text, color, 0.0)
    }

    pub fn draw_text_slanted(
        &mut self,
        font: &Font,
        size: f32,
        origin: Point,
        text: &str,
        color: Color,
        slant: f32,
    ) -> f32 {
        let mut pen = Vec::new();
        let advance = font.layout(text, size, |face, glyph, x, _| pen.push((face.clone(), glyph, x)));
        for (face, glyph, x) in pen {
            let scale = size / face.units_per_em() as f32;
            let skew = Transform { c: slant, ..Transform::IDENTITY };
            let at = skew.then(&Transform::scale(scale, -scale)).then(&Transform::translate(origin.x + x, origin.y));
            if let Some(layers) = face.color_layers(glyph) {
                for (layer, c) in layers {
                    if let Some(outline) = face.outline(layer) {
                        let c = c.map_or(color, |c| c.with_alpha(color.a));
                        self.save();
                        self.transform(at);
                        self.fill_path(&outline, &Paint::Solid(c));
                        self.restore();
                    }
                }
                continue;
            }
            if let Some(bitmap) = face.bitmap(glyph).filter(|_| slant == 0.0) {
                let k = size / bitmap.ppem.max(1.0);
                let dest = crate::geometry::rect(
                    origin.x + x + bitmap.left * k,
                    origin.y - bitmap.top * k,
                    bitmap.image.width as f32 * k,
                    bitmap.image.height as f32 * k,
                );
                self.draw_image(&bitmap.image, dest);
                continue;
            }
            if let Some(outline) = face.outline(glyph) {
                self.save();
                self.transform(at);
                self.fill_path(&outline, &Paint::Solid(color));
                self.restore();
            }
        }
        advance
    }
}

fn paint_mask(target: &mut Pixmap, mask: &Mask, paint: &Paint, inverse: &Transform) {
    let width = target.width as usize;
    let solid = if let Paint::Solid(c) = paint { Some(c.premultiplied()) } else { None };
    for row in 0..mask.height {
        let dy = mask.y + row as i32;
        if dy < 0 || dy as u32 >= target.height {
            continue;
        }
        for col in 0..mask.width {
            let cover = mask.coverage[row * mask.width + col] as u32;
            if cover == 0 {
                continue;
            }
            let dx = mask.x + col as i32;
            if dx < 0 || dx as u32 >= target.width {
                continue;
            }
            let px = match (solid, paint) {
                (Some(px), _) => px,
                (None, Paint::Linear { start, end, stops }) => {
                    let p = inverse.apply(point(dx as f32 + 0.5, dy as f32 + 0.5));
                    let d = *end - *start;
                    let t = ((p.x - start.x) * d.x + (p.y - start.y) * d.y) / (d.x * d.x + d.y * d.y).max(1e-6);
                    gradient(stops, t).premultiplied()
                }
                (None, Paint::Radial { center, radius, stops }) => {
                    let p = inverse.apply(point(dx as f32 + 0.5, dy as f32 + 0.5));
                    gradient(stops, (p - *center).length() / radius.max(1e-6)).premultiplied()
                }
                (None, Paint::Solid(c)) => c.premultiplied(),
            };
            target.blend((dy as usize * width + dx as usize) * 4, px, cover);
        }
    }
}

fn bilinear(image: &Pixmap, x: f32, y: f32) -> [u8; 4] {
    let (w, h) = (image.width as i32, image.height as i32);
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let get = |x: i32, y: i32| image.pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
    let (a, b, c, d) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
    let mut out = [0u8; 4];
    for i in 0..4 {
        let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
        let bottom = c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx;
        out[i] = (top * (1.0 - fy) + bottom * fy + 0.5) as u8;
    }
    out
}

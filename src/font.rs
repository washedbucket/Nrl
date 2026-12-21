//! TrueType fonts read here: character to glyph (cmap formats 4 and 12), glyph outlines (simple and composite
//! glyphs from `glyf`), advances (`hmtx`), vertical metrics (`hhea`) and pair kerning (`kern` format 0). Every read
//! is bounds-checked, so a broken font draws nothing instead of crashing.
//!
//! Color glyphs are read too: layered outlines (`COLR` version 0 with `CPAL`, as Segoe UI Emoji has), and PNG
//! bitmaps (`CBDT`/`CBLC` as in Noto Color Emoji, `sbix` as in Apple Color Emoji). A font can carry a fallback
//! chain ([`Font::with_fallbacks`]): characters it lacks are drawn and measured with the first fallback that has them.
//! Current limit: no CFF outlines (most .otf files), no GSUB/GPOS, so no ligatures, emoji ZWJ sequences or mark
//! positioning; CBLC index formats 4 and 5 are skipped. Add a CFF reader before shipping CJK .otf fonts.

use crate::geometry::{Point, point};
use crate::path::Path;

#[derive(Clone)]
pub struct Font {
    data: std::sync::Arc<Vec<u8>>,
    units_per_em: u16,
    long_loca: bool,
    glyphs: u16,
    ascender: i16,
    descender: i16,
    line_gap: i16,
    metrics: u16,
    cmap: usize,
    loca: usize,
    glyf: usize,
    hmtx: usize,
    kern: Option<usize>,
    /// Extra space after each character, in ems (CSS `letter-spacing`).
    tracking: f32,
    colr: Option<usize>,
    cpal: Option<usize>,
    cblc: Option<usize>,
    cbdt: Option<usize>,
    sbix: Option<usize>,
    /// Decoded color bitmaps by glyph (`None` once a glyph is known to have none).
    bitmaps: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u16, Option<std::sync::Arc<GlyphBitmap>>>>>,
    fallbacks: std::sync::Arc<Vec<Font>>,
    system: bool,
}

/// A color bitmap glyph: the image, where its top left sits relative to the glyph origin (pixels at `ppem`,
/// y up), and the size it was drawn for.
pub struct GlyphBitmap {
    pub image: crate::pixmap::Pixmap,
    pub left: f32,
    pub top: f32,
    pub ppem: f32,
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    u16_at(d, at).map(|v| v as i16)
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

impl Font {
    /// A TrueType font (or the first font of a collection). `None` for files without TrueType outlines.
    pub fn parse(data: Vec<u8>) -> Option<Font> {
        let mut base = 0usize;
        if data.get(..4)? == b"ttcf" {
            base = u32_at(&data, 12)? as usize;
        }
        let tables = u16_at(&data, base + 4)? as usize;
        let find = |tag: &[u8; 4]| -> Option<usize> {
            (0..tables).find_map(|i| {
                let at = base + 12 + 16 * i;
                (data.get(at..at + 4)? == tag).then(|| u32_at(&data, at + 8).map(|o| o as usize)).flatten()
            })
        };
        let head = find(b"head")?;
        let hhea = find(b"hhea")?;
        let maxp = find(b"maxp")?;
        Some(Font {
            units_per_em: u16_at(&data, head + 18)?.max(1),
            long_loca: i16_at(&data, head + 50)? == 1,
            glyphs: u16_at(&data, maxp + 4)?,
            ascender: i16_at(&data, hhea + 4)?,
            descender: i16_at(&data, hhea + 6)?,
            line_gap: i16_at(&data, hhea + 8)?,
            metrics: u16_at(&data, hhea + 34)?,
            cmap: find(b"cmap")?,
            // Bitmap-only color fonts have no outlines at all.
            loca: find(b"loca").unwrap_or(0),
            glyf: find(b"glyf").unwrap_or(0),
            hmtx: find(b"hmtx")?,
            kern: find(b"kern"),
            tracking: 0.0,
            colr: find(b"COLR"),
            cpal: find(b"CPAL"),
            cblc: find(b"CBLC"),
            cbdt: find(b"CBDT"),
            sbix: find(b"sbix"),
            bitmaps: Default::default(),
            fallbacks: Default::default(),
            system: false,
            data: std::sync::Arc::new(data),
        })
    }

    /// This font with `em` of extra space after each character (CSS `letter-spacing`, such as -0.02).
    pub fn tracked(&self, em: f32) -> Font {
        Font { tracking: em, ..self.clone() }
    }

    pub fn tracking(&self) -> f32 {
        self.tracking
    }

    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    pub fn ascender(&self) -> i16 {
        self.ascender
    }

    pub fn descender(&self) -> i16 {
        self.descender
    }

    /// Distance between baselines in font units.
    pub fn line_height(&self) -> i32 {
        self.ascender as i32 - self.descender as i32 + self.line_gap as i32
    }

    /// The glyph for a character; 0 (the missing-glyph box) when the font has none.
    pub fn glyph_index(&self, ch: char) -> u16 {
        self.lookup(ch as u32).unwrap_or(0)
    }

    fn lookup(&self, code: u32) -> Option<u16> {
        let d = &self.data;
        let count = u16_at(d, self.cmap + 2)? as usize;
        // Unicode subtables, full repertoire (format 12) before the basic plane (format 4).
        let mut best: Option<(u16, usize)> = None;
        for i in 0..count {
            let at = self.cmap + 4 + 8 * i;
            let (platform, encoding) = (u16_at(d, at)?, u16_at(d, at + 2)?);
            let offset = self.cmap + u32_at(d, at + 4)? as usize;
            let format = u16_at(d, offset)?;
            let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
            if unicode && (format == 12 || (format == 4 && best.is_none_or(|(f, _)| f != 12))) {
                best = Some((format, offset));
            }
        }
        let (format, t) = best?;
        if format == 12 {
            let groups = u32_at(d, t + 12)? as usize;
            let (mut lo, mut hi) = (0, groups);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let g = t + 16 + 12 * mid;
                let (start, end) = (u32_at(d, g)?, u32_at(d, g + 4)?);
                if code < start {
                    hi = mid;
                } else if code > end {
                    lo = mid + 1;
                } else {
                    return u16::try_from(u32_at(d, g + 8)?.checked_add(code - start)?).ok();
                }
            }
            return None;
        }
        if code > 0xffff {
            return None;
        }
        let segments = u16_at(d, t + 6)? as usize / 2;
        let ends = t + 14;
        let starts = ends + 2 * segments + 2;
        let deltas = starts + 2 * segments;
        let ranges = deltas + 2 * segments;
        for i in 0..segments {
            if code as u16 <= u16_at(d, ends + 2 * i)? {
                let start = u16_at(d, starts + 2 * i)?;
                if (code as u16) < start {
                    return None;
                }
                let delta = u16_at(d, deltas + 2 * i)?;
                let range = u16_at(d, ranges + 2 * i)? as usize;
                if range == 0 {
                    return Some((code as u16).wrapping_add(delta));
                }
                let glyph = u16_at(d, ranges + 2 * i + range + 2 * (code as usize - start as usize))?;
                return (glyph != 0).then(|| glyph.wrapping_add(delta));
            }
        }
        None
    }

    pub fn advance(&self, glyph: u16) -> u16 {
        let index = glyph.min(self.metrics.saturating_sub(1)) as usize;
        u16_at(&self.data, self.hmtx + 4 * index).unwrap_or(0)
    }

    /// Pair kerning in font units (negative brings glyphs closer).
    pub fn kerning(&self, left: u16, right: u16) -> i16 {
        self.kern
            .and_then(|k| {
                let d = &self.data;
                let coverage = u16_at(d, k + 8)?;
                // Format 0 in the high byte; bit 0 says horizontal.
                if u16_at(d, k)? != 0 || u16_at(d, k + 2)? == 0 || coverage >> 8 != 0 || coverage & 1 == 0 {
                    return None;
                }
                let pairs = u16_at(d, k + 10)? as usize;
                let key = (left as u32) << 16 | right as u32;
                let (mut lo, mut hi) = (0, pairs);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let at = k + 18 + 6 * mid;
                    let found = u32_at(d, at)?;
                    match found.cmp(&key) {
                        std::cmp::Ordering::Less => lo = mid + 1,
                        std::cmp::Ordering::Greater => hi = mid,
                        std::cmp::Ordering::Equal => return i16_at(d, at + 4),
                    }
                }
                None
            })
            .unwrap_or(0)
    }

    fn glyph_range(&self, glyph: u16) -> Option<(usize, usize)> {
        if glyph >= self.glyphs || self.glyf == 0 || self.loca == 0 {
            return None;
        }
        let (start, end) = if self.long_loca {
            (
                u32_at(&self.data, self.loca + 4 * glyph as usize)? as usize,
                u32_at(&self.data, self.loca + 4 * glyph as usize + 4)? as usize,
            )
        } else {
            (
                u16_at(&self.data, self.loca + 2 * glyph as usize)? as usize * 2,
                u16_at(&self.data, self.loca + 2 * glyph as usize + 2)? as usize * 2,
            )
        };
        (end > start).then_some((self.glyf + start, self.glyf + end))
    }

    /// The glyph's outline in font units, y up; `None` for empty glyphs such as the space.
    pub fn outline(&self, glyph: u16) -> Option<Path> {
        let mut path = Path::new();
        let mut budget = 256;
        self.add_outline(glyph, &mut path, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut budget)?;
        (!path.segments.is_empty()).then_some(path)
    }

    fn add_outline(&self, glyph: u16, path: &mut Path, m: [f32; 6], depth: u8, budget: &mut u32) -> Option<()> {
        let Some((start, end)) = self.glyph_range(glyph) else { return Some(()) };
        let d = self.data.get(start..end)?;
        let contours = i16_at(d, 0)?;
        let apply = |x: f32, y: f32| point(m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        if contours < 0 {
            if depth > 8 {
                return None;
            }
            let mut at = 10;
            loop {
                *budget = budget.checked_sub(1)?;
                // Components across all levels share one budget, so a glyph that nests itself stays cheap.
                let flags = u16_at(d, at)?;
                let component = u16_at(d, at + 2)?;
                at += 4;
                let (dx, dy) = if flags & 1 != 0 {
                    at += 4;
                    (i16_at(d, at - 4)? as f32, i16_at(d, at - 2)? as f32)
                } else {
                    at += 2;
                    (*d.get(at - 2)? as i8 as f32, *d.get(at - 1)? as i8 as f32)
                };
                let f2dot14 = |at: usize| i16_at(d, at).map(|v| v as f32 / 16384.0);
                let (mut a, mut b, mut c, mut e) = (1.0, 0.0, 0.0, 1.0);
                if flags & 8 != 0 {
                    a = f2dot14(at)?;
                    e = a;
                    at += 2;
                } else if flags & 0x40 != 0 {
                    (a, e) = (f2dot14(at)?, f2dot14(at + 2)?);
                    at += 4;
                } else if flags & 0x80 != 0 {
                    (a, b, c, e) = (f2dot14(at)?, f2dot14(at + 2)?, f2dot14(at + 4)?, f2dot14(at + 6)?);
                    at += 8;
                }
                // The component's matrix, then its offset, then the parent's matrix.
                let inner = [a, b, c, e, dx, dy];
                let combined = [
                    m[0] * inner[0] + m[2] * inner[1],
                    m[1] * inner[0] + m[3] * inner[1],
                    m[0] * inner[2] + m[2] * inner[3],
                    m[1] * inner[2] + m[3] * inner[3],
                    m[0] * inner[4] + m[2] * inner[5] + m[4],
                    m[1] * inner[4] + m[3] * inner[5] + m[5],
                ];
                self.add_outline(component, path, combined, depth + 1, budget)?;
                if flags & 0x20 == 0 {
                    return Some(());
                }
            }
        }
        let contours = contours as usize;
        let mut ends = Vec::with_capacity(contours);
        for i in 0..contours {
            ends.push(u16_at(d, 10 + 2 * i)? as usize);
        }
        let points = ends.last().map_or(0, |e| e + 1);
        let instructions = u16_at(d, 10 + 2 * contours)? as usize;
        let mut at = 12 + 2 * contours + instructions;
        let mut flags = Vec::with_capacity(points);
        while flags.len() < points {
            let f = *d.get(at)?;
            at += 1;
            flags.push(f);
            if f & 8 != 0 {
                let repeat = *d.get(at)?;
                at += 1;
                for _ in 0..repeat {
                    flags.push(f);
                }
            }
        }
        flags.truncate(points);
        let mut read = |short: u8, same: u8| -> Option<Vec<f32>> {
            let mut v = 0i32;
            let mut out = Vec::with_capacity(points);
            for &f in &flags {
                if f & short != 0 {
                    let delta = *d.get(at)? as i32;
                    at += 1;
                    v += if f & same != 0 { delta } else { -delta };
                } else if f & same == 0 {
                    v += i16_at(d, at)? as i32;
                    at += 2;
                }
                out.push(v as f32);
            }
            Some(out)
        };
        let xs = read(2, 16)?;
        let ys = read(4, 32)?;
        let mut first = 0;
        for &end in &ends {
            if end < first || end >= points {
                return None;
            }
            let pts: Vec<(Point, bool)> = (first..=end).map(|i| (apply(xs[i], ys[i]), flags[i] & 1 != 0)).collect();
            first = end + 1;
            let n = pts.len();
            if n == 0 {
                continue;
            }
            // Start on an on-curve point, or between two off-curve ones.
            let start_index = pts.iter().position(|p| p.1);
            let start = match start_index {
                Some(i) => pts[i].0,
                None => pts[0].0.lerp(pts[1 % n].0, 0.5),
            };
            let begin = start_index.unwrap_or(0);
            path.segments.push(crate::path::Segment::Move(start));
            let mut control: Option<Point> = None;
            for k in 1..=n {
                let (p, on) = pts[(begin + k) % n];
                let p = if k == n && start_index.is_none() { start } else { p };
                let on = on || (k == n && start_index.is_none());
                match (on, control) {
                    (true, None) => {
                        path.segments.push(crate::path::Segment::Line(p));
                    }
                    (true, Some(c)) => {
                        path.segments.push(crate::path::Segment::Quad(c, p));
                        control = None;
                    }
                    (false, None) => control = Some(p),
                    (false, Some(c)) => {
                        let mid = c.lerp(p, 0.5);
                        path.segments.push(crate::path::Segment::Quad(c, mid));
                        control = Some(p);
                    }
                }
            }
            if let Some(c) = control {
                path.segments.push(crate::path::Segment::Quad(c, start));
            }
            path.segments.push(crate::path::Segment::Close);
        }
        Some(())
    }

    /// The width of `text` at `size` pixels, kerning included.
    pub fn measure(&self, text: &str, size: f32) -> f32 {
        self.layout(text, size, |_, _, _, _| {})
    }

    /// The x before each char of `text` and after the last (`chars + 1` values), as `measure` places them.
    pub fn offsets(&self, text: &str, size: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(text.len() + 1);
        let end = self.layout(text, size, |_, _, x, _| out.push(x));
        out.push(end);
        out
    }

    /// Walks `text` glyph by glyph with fallback and kerning: calls `f(face, glyph, x, char)` with each glyph's
    /// pen position; returns the total advance.
    pub fn layout(&self, text: &str, size: f32, mut f: impl FnMut(&Font, u16, f32, char)) -> f32 {
        let mut x = 0.0;
        let mut previous: Option<(*const Font, u16)> = None;
        for ch in text.chars() {
            let (face, glyph) = self.resolve(ch);
            let scale = size / face.units_per_em as f32;
            if let Some((pf, pg)) = previous
                && std::ptr::eq(pf, face)
            {
                x += face.kerning(pg, glyph) as f32 * scale;
            }
            f(face, glyph, x, ch);
            x += face.advance(glyph) as f32 * scale + self.tracking * size;
            previous = Some((face as *const Font, glyph));
        }
        x
    }

    /// This font with `fallbacks` tried, in order, for characters it has no glyph for.
    pub fn with_fallbacks(&self, fallbacks: Vec<Font>) -> Font {
        Font { fallbacks: std::sync::Arc::new(fallbacks), ..self.clone() }
    }

    /// Tries the system's fonts after this one, reading them only when a character first needs them.
    pub fn with_system_fallbacks(&self) -> Font {
        Font { system: true, ..self.clone() }
    }

    pub fn fallbacks(&self) -> &[Font] {
        static SYSTEM: std::sync::OnceLock<Vec<Font>> = std::sync::OnceLock::new();
        if self.system && self.fallbacks.is_empty() {
            return SYSTEM.get_or_init(system_fallbacks);
        }
        &self.fallbacks
    }

    pub(crate) fn has_fallbacks(&self) -> bool {
        self.system || !self.fallbacks.is_empty()
    }

    /// The face and glyph that draw `ch`: this font when it has it, else the first fallback that does.
    pub fn resolve(&self, ch: char) -> (&Font, u16) {
        let glyph = self.glyph_index(ch);
        // Joiners and variation selectors draw nothing and need no fallback.
        if glyph != 0 || ch == '\u{200d}' || ('\u{fe00}'..='\u{fe0f}').contains(&ch) {
            return (self, glyph);
        }
        for f in self.fallbacks() {
            let g = f.glyph_index(ch);
            if g != 0 {
                return (f, g);
            }
        }
        (self, 0)
    }

    /// A `COLR` v0 glyph's layers: (outline glyph, color); `None` (palette index 0xFFFF) means the text color.
    pub fn color_layers(&self, glyph: u16) -> Option<Vec<(u16, Option<crate::geometry::Color>)>> {
        let (colr, cpal) = (self.colr?, self.cpal?);
        let d = &self.data;
        if u16_at(d, colr)? != 0 {
            return None;
        }
        let bases = u16_at(d, colr + 2)? as usize;
        let base_at = colr + u32_at(d, colr + 4)? as usize;
        let layers_at = colr + u32_at(d, colr + 8)? as usize;
        let (mut lo, mut hi) = (0, bases);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let rec = base_at + 6 * mid;
            let g = u16_at(d, rec)?;
            if g < glyph {
                lo = mid + 1;
            } else if g > glyph {
                hi = mid;
            } else {
                let (first, count) = (u16_at(d, rec + 2)? as usize, u16_at(d, rec + 4)? as usize);
                let records = cpal + u32_at(d, cpal + 8)? as usize;
                let palette0 = u16_at(d, cpal + 12)? as usize;
                let entries = u16_at(d, cpal + 2)? as usize;
                return (first..first + count)
                    .map(|i| {
                        let at = layers_at + 4 * i;
                        let (g, index) = (u16_at(d, at)?, u16_at(d, at + 2)?);
                        let color = if index == 0xFFFF || index as usize >= entries {
                            None
                        } else {
                            let c = records + 4 * (palette0 + index as usize);
                            let bgra = d.get(c..c + 4)?;
                            Some(crate::geometry::Color::rgba(
                                bgra[2] as f32 / 255.0,
                                bgra[1] as f32 / 255.0,
                                bgra[0] as f32 / 255.0,
                                bgra[3] as f32 / 255.0,
                            ))
                        };
                        Some((g, color))
                    })
                    .collect();
            }
        }
        None
    }

    /// A color bitmap for `glyph` (`CBDT` or `sbix`), decoded once and kept.
    pub fn bitmap(&self, glyph: u16) -> Option<std::sync::Arc<GlyphBitmap>> {
        if self.cbdt.is_none() && self.sbix.is_none() {
            return None;
        }
        let mut cache = self.bitmaps.lock().ok()?;
        cache
            .entry(glyph)
            .or_insert_with(|| self.cbdt_bitmap(glyph).or_else(|| self.sbix_bitmap(glyph)).map(std::sync::Arc::new))
            .clone()
    }

    fn cbdt_bitmap(&self, glyph: u16) -> Option<GlyphBitmap> {
        let (cblc, cbdt) = (self.cblc?, self.cbdt?);
        let d = &self.data;
        let sizes = u32_at(d, cblc + 4)? as usize;
        // The largest strike that covers the glyph.
        let mut best: Option<(u8, usize)> = None;
        for i in 0..sizes {
            let rec = cblc + 8 + 48 * i;
            let (start, end, ppem) = (u16_at(d, rec + 40)?, u16_at(d, rec + 42)?, *d.get(rec + 44)?);
            if (start..=end).contains(&glyph) && best.is_none_or(|(p, _)| ppem > p) {
                best = Some((ppem, rec));
            }
        }
        let (ppem, rec) = best?;
        let array = cblc + u32_at(d, rec)? as usize;
        let tables = u32_at(d, rec + 8)? as usize;
        for t in 0..tables {
            let at = array + 8 * t;
            let (first, last) = (u16_at(d, at)?, u16_at(d, at + 2)?);
            if !(first..=last).contains(&glyph) {
                continue;
            }
            let sub = array + u32_at(d, at + 4)? as usize;
            let (index_format, image_format, data_at) =
                (u16_at(d, sub)?, u16_at(d, sub + 2)?, cbdt + u32_at(d, sub + 4)? as usize);
            let i = (glyph - first) as usize;
            let (offset, big) = match index_format {
                1 => (u32_at(d, sub + 8 + 4 * i)? as usize, None),
                3 => (u16_at(d, sub + 8 + 2 * i)? as usize, None),
                2 => (u32_at(d, sub + 8)? as usize * i, Some(sub + 12)),
                _ => return None,
            };
            let at = data_at + offset;
            let (metrics, png_at) = match image_format {
                17 => (at, at + 5),
                18 => (at, at + 8),
                19 => (big?, at),
                _ => return None,
            };
            let len = u32_at(d, png_at)? as usize;
            let image = crate::pixmap::Pixmap::decode_png(d.get(png_at + 4..png_at + 4 + len)?)?;
            let (bx, by) = (*d.get(metrics + 2)? as i8, *d.get(metrics + 3)? as i8);
            return Some(GlyphBitmap { image, left: bx as f32, top: by as f32, ppem: ppem as f32 });
        }
        None
    }

    fn sbix_bitmap(&self, glyph: u16) -> Option<GlyphBitmap> {
        let sbix = self.sbix?;
        let d = &self.data;
        let strikes = u32_at(d, sbix + 4)? as usize;
        let strike = (0..strikes)
            .map_while(|i| Some(sbix + u32_at(d, sbix + 8 + 4 * i)? as usize))
            .max_by_key(|&s| u16_at(d, s).unwrap_or(0))?;
        let ppem = u16_at(d, strike)? as f32;
        let (start, end) = (
            u32_at(d, strike + 4 + 4 * glyph as usize)? as usize,
            u32_at(d, strike + 8 + 4 * glyph as usize)? as usize,
        );
        if end <= start + 8 || d.get(strike + start + 4..strike + start + 8)? != b"png " {
            return None;
        }
        let at = strike + start;
        let image = crate::pixmap::Pixmap::decode_png(d.get(at + 8..strike + end)?)?;
        let (ox, oy) = (i16_at(d, at)? as f32, i16_at(d, at + 2)? as f32);
        let top = oy + image.height as f32;
        Some(GlyphBitmap { image, left: ox, top, ppem })
    }

    /// `text` broken into lines no wider than `max_width` at `size`, at spaces where it can, mid-word where a word
    /// alone is too long; existing line breaks are kept.
    pub fn wrap(&self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split(' ') {
                let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                if self.measure(&candidate, size) <= max_width
                    || line.is_empty() && self.measure(word, size) <= max_width
                {
                    line = candidate;
                    continue;
                }
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                let mut piece = String::new();
                for ch in word.chars() {
                    piece.push(ch);
                    if self.measure(&piece, size) > max_width && piece.chars().count() > 1 {
                        piece.pop();
                        lines.push(std::mem::take(&mut piece));
                        piece.push(ch);
                    }
                }
                line = piece;
            }
            lines.push(line);
        }
        lines
    }
}

/// The fonts a system usually has, for when an app ships none. The first that reads wins.
pub fn system_font() -> Option<Font> {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        // FreeBSD, DragonFly and OpenBSD packages, then OpenBSD's and NetBSD's own X11 and pkgsrc
        "/usr/local/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/local/share/fonts/Liberation/LiberationSans-Regular.ttf",
        "/usr/local/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/X11R6/lib/X11/fonts/TTF/DejaVuSans.ttf",
        "/usr/X11R7/lib/X11/fonts/TTF/DejaVuSans.ttf",
        "/usr/pkg/share/fonts/X11/TTF/DejaVuSans.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ];
    candidates.iter().find_map(|path| std::fs::read(path).ok().and_then(Font::parse))
}

/// Fonts the system has for scripts and symbols the main font lacks (CJK, Arabic, Hebrew, Indic, emoji), in the
/// order to try them; pass them to [`Font::with_fallbacks`].
pub fn system_fallbacks() -> Vec<Font> {
    let candidates = [
        // Windows
        "C:\\Windows\\Fonts\\seguiemj.ttf",
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\tahoma.ttf",
        "C:\\Windows\\Fonts\\Nirmala.ttf",
        // macOS
        "/System/Library/Fonts/Apple Color Emoji.ttc",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/Supplemental/GeezaPro.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        // Linux
        "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        // BSD
        "/usr/local/share/fonts/noto/NotoColorEmoji.ttf",
        "/usr/local/share/fonts/noto/NotoSansArabic-Regular.ttf",
        "/usr/local/share/fonts/noto/NotoSansHebrew-Regular.ttf",
        "/usr/local/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/X11R6/lib/X11/fonts/TTF/DejaVuSans.ttf",
        "/usr/X11R7/lib/X11/fonts/TTF/DejaVuSans.ttf",
        "/usr/pkg/share/fonts/X11/TTF/DejaVuSans.ttf",
        // Android
        "/system/fonts/NotoColorEmoji.ttf",
        "/system/fonts/NotoSansArabic-Regular.ttf",
        "/system/fonts/DroidSansFallback.ttf",
    ];
    candidates.iter().filter_map(|path| std::fs::read(path).ok().and_then(Font::parse)).collect()
}

/// The semibold (else bold) face of the system font, for CSS weights 500-700.
pub fn system_bold() -> Option<Font> {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/local/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        "/usr/local/share/fonts/Liberation/LiberationSans-Bold.ttf",
        "/usr/X11R6/lib/X11/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/X11R7/lib/X11/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/pkg/share/fonts/X11/TTF/DejaVuSans-Bold.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "C:\\Windows\\Fonts\\seguisb.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
    ];
    candidates.iter().find_map(|path| std::fs::read(path).ok().and_then(Font::parse))
}

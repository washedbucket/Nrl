//! An RGBA image in memory (premultiplied alpha), source-over blending, and PNG writing and reading (stored and
//! deflated, the decoder written here as well).
//! PNG: written with stored deflate blocks (fast, larger), read with a full inflate.
//! Inflate (RFC 1951) and the zlib wrapper (RFC 1950), with an output limit.

use crate::geometry::Color;

#[derive(Clone, Debug, PartialEq)]
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA, row after row.
    pub data: Vec<u8>,
}

impl Pixmap {
    pub fn new(width: u32, height: u32) -> Pixmap {
        Pixmap { width, height, data: vec![0; width as usize * height as usize * 4] }
    }

    pub fn fill(&mut self, color: Color) {
        let px = color.premultiplied();
        for chunk in self.data.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&px);
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.data[i..i + 4].try_into().expect("4 bytes")
    }

    /// Blends premultiplied `src` over the pixel at `index` with coverage `cover` (0 to 255).
    #[inline]
    pub fn blend(&mut self, index: usize, src: [u8; 4], cover: u32) {
        let alpha = src[3] as u32 * cover / 255;
        if alpha == 0 {
            return;
        }
        let dst = &mut self.data[index..index + 4];
        if alpha == 255 {
            dst.copy_from_slice(&src);
            return;
        }
        let keep = 255 - alpha;
        for i in 0..4 {
            let s = src[i] as u32 * cover / 255;
            dst[i] = (s + (dst[i] as u32 * keep + 127) / 255).min(255) as u8;
        }
    }

    /// Draws `src` with its top left at (x, y), blended.
    pub fn draw(&mut self, src: &Pixmap, x: i32, y: i32) {
        for sy in 0..src.height as i32 {
            let dy = y + sy;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for sx in 0..src.width as i32 {
                let dx = x + sx;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let p = src.pixel(sx as u32, sy as u32);
                self.blend((dy as usize * self.width as usize + dx as usize) * 4, p, 255);
            }
        }
    }

    /// Straight-alpha RGBA, as PNG and most screens want.
    pub fn unpremultiplied(&self) -> Vec<u8> {
        let mut out = self.data.clone();
        for px in out.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            if a != 0 && a != 255 {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        out
    }

    /// BGRA with premultiplied alpha, as X11, Windows and Wayland surfaces take it.
    pub fn bgra(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.bgra_into(&mut out);
        out
    }

    /// Like `bgra`, into `out`, which keeps its allocation across frames.
    pub fn bgra_into(&self, out: &mut Vec<u8>) {
        out.clear();
        out.extend_from_slice(&self.data);
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }

    pub fn encode_png(&self) -> Vec<u8> {
        png::encode(self.width, self.height, &self.unpremultiplied())
    }

    pub fn decode_png(bytes: &[u8]) -> Option<Pixmap> {
        let (width, height, mut rgba) = png::decode(bytes)?;
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        Some(Pixmap { width, height, data: rgba })
    }
}

pub mod png {
    pub fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in data {
            crc ^= *byte as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for chunk in data.chunks(5552) {
            for byte in chunk {
                a += *byte as u32;
                b += a;
            }
            a %= 65521;
            b %= 65521;
        }
        (b << 16) | a
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    /// Bits written least significant first, as DEFLATE packs them.
    struct BitWriter {
        out: Vec<u8>,
        acc: u64,
        n: u32,
    }

    impl BitWriter {
        fn put(&mut self, value: u32, bits: u32) {
            self.acc |= (value as u64) << self.n;
            self.n += bits;
            while self.n >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.n -= 8;
            }
        }

        /// A Huffman code, which DEFLATE stores most significant bit first.
        fn code(&mut self, code: u32, bits: u32) {
            self.put(code.reverse_bits() >> (32 - bits), bits);
        }

        fn literal(&mut self, v: u32) {
            match v {
                0..=143 => self.code(0x30 + v, 8),
                144..=255 => self.code(0x190 + v - 144, 9),
                256..=279 => self.code(v - 256, 7),
                _ => self.code(0xc0 + v - 280, 8),
            }
        }
    }

    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227,
        258,
    ];
    const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
        6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] =
        [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

    /// DEFLATE with LZ77 matches over a 32 KB window and the fixed Huffman codes: one block, quick, and small
    /// for flat-colored images.
    /// Current limit: fixed codes only; dynamic Huffman tables would shrink photos further, add them if that matters.
    pub fn compress(data: &[u8]) -> Vec<u8> {
        const WINDOW: usize = 32768;
        const CHAIN: usize = 32;
        let mut w = BitWriter { out: Vec::with_capacity(data.len() / 4 + 16), acc: 0, n: 0 };
        w.put(1, 1);
        w.put(1, 2);
        let mut head = vec![usize::MAX; 1 << 15];
        let mut prev = vec![usize::MAX; WINDOW];
        let hash = |i: usize| ((data[i] as usize) << 10 ^ (data[i + 1] as usize) << 5 ^ data[i + 2] as usize) & 0x7fff;
        let insert = |i: usize, head: &mut Vec<usize>, prev: &mut Vec<usize>| {
            if i + 2 < data.len() {
                let h = hash(i);
                prev[i % WINDOW] = head[h];
                head[h] = i;
            }
        };
        let mut i = 0;
        while i < data.len() {
            let (mut best, mut at) = (0, 0);
            if i + 2 < data.len() {
                let mut j = head[hash(i)];
                let max = (data.len() - i).min(258);
                for _ in 0..CHAIN {
                    if j == usize::MAX || j >= i || i - j >= WINDOW {
                        break;
                    }
                    let l = data[j..].iter().zip(&data[i..i + max]).take_while(|(a, b)| a == b).count();
                    if l > best {
                        (best, at) = (l, i - j);
                        if l == max {
                            break;
                        }
                    }
                    j = prev[j % WINDOW];
                }
            }
            if best >= 3 {
                let c = LEN_BASE.iter().rposition(|&b| b as usize <= best).unwrap_or(0);
                w.literal(257 + c as u32);
                w.put((best - LEN_BASE[c] as usize) as u32, LEN_EXTRA[c] as u32);
                let d = DIST_BASE.iter().rposition(|&b| b as usize <= at).unwrap_or(0);
                w.code(d as u32, 5);
                w.put((at - DIST_BASE[d] as usize) as u32, DIST_EXTRA[d] as u32);
                for k in i..i + best {
                    insert(k, &mut head, &mut prev);
                }
                i += best;
            } else {
                w.literal(data[i] as u32);
                insert(i, &mut head, &mut prev);
                i += 1;
            }
        }
        w.literal(256);
        if w.n > 0 {
            w.out.push(w.acc as u8);
        }
        w.out
    }

    /// RGBA8 rows into a PNG file.
    pub fn encode(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
        for row in rgba.chunks_exact(width as usize * 4) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut z = vec![0x78, 0x01];
        z.extend_from_slice(&compress(&raw));
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = Vec::with_capacity(13);
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &header);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// A PNG file into (width, height, RGBA8). Gray, gray-alpha, RGB, RGBA and palette images, 8 bits per
    /// channel (palette also 1, 2 and 4), not interlaced.
    pub fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
        let mut at = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n".as_slice())?;
        let (mut width, mut height, mut depth, mut kind) = (0u32, 0u32, 0u8, 0u8);
        let (mut z, mut palette, mut trns) = (Vec::new(), Vec::new(), Vec::new());
        while at.len() >= 12 {
            let length = u32::from_be_bytes(at[..4].try_into().ok()?) as usize;
            let name = &at[4..8];
            let body = at.get(8..8 + length)?;
            match name {
                b"IHDR" => {
                    width = u32::from_be_bytes(body.get(..4)?.try_into().ok()?);
                    height = u32::from_be_bytes(body.get(4..8)?.try_into().ok()?);
                    (depth, kind) = (*body.get(8)?, *body.get(9)?);
                    if *body.get(12)? != 0 || width == 0 || height == 0 || width as u64 * height as u64 > 1 << 26 {
                        return None;
                    }
                }
                b"PLTE" => palette = body.to_vec(),
                b"tRNS" => trns = body.to_vec(),
                b"IDAT" => z.extend_from_slice(body),
                b"IEND" => break,
                _ => {}
            }
            at = at.get(12 + length..)?;
        }
        let channels = match kind {
            0 => 1,
            2 => 3,
            3 => 1,
            4 => 2,
            6 => 4,
            _ => return None,
        };
        if depth != 8 && !(kind == 3 && matches!(depth, 1 | 2 | 4)) {
            return None;
        }
        let raw = crate::pixmap::inflate::zlib(
            &z,
            (width as usize * channels * depth as usize).div_ceil(8) * height as usize + height as usize,
        )?;
        let stride = (width as usize * channels * depth as usize).div_ceil(8);
        let bpp = (channels * depth as usize).div_ceil(8);
        let mut prev = vec![0u8; stride];
        // Grows row by row: memory follows the data that decodes, not the size the header claims.
        let mut out = Vec::new();
        for row in raw.chunks_exact(stride + 1).take(height as usize) {
            let mut line = row[1..].to_vec();
            for i in 0..stride {
                let left = if i >= bpp { line[i - bpp] as i32 } else { 0 };
                let up = prev[i] as i32;
                let corner = if i >= bpp { prev[i - bpp] as i32 } else { 0 };
                let add = match row[0] {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => (left + up) / 2,
                    4 => {
                        let p = left + up - corner;
                        let (pa, pb, pc) = ((p - left).abs(), (p - up).abs(), (p - corner).abs());
                        if pa <= pb && pa <= pc {
                            left
                        } else if pb <= pc {
                            up
                        } else {
                            corner
                        }
                    }
                    _ => return None,
                };
                line[i] = line[i].wrapping_add(add as u8);
            }
            for x in 0..width as usize {
                let px = match kind {
                    0 => [line[x], line[x], line[x], 255],
                    2 => [line[3 * x], line[3 * x + 1], line[3 * x + 2], 255],
                    4 => [line[2 * x], line[2 * x], line[2 * x], line[2 * x + 1]],
                    6 => [line[4 * x], line[4 * x + 1], line[4 * x + 2], line[4 * x + 3]],
                    _ => {
                        let per = 8 / depth as usize;
                        let byte = line[x / per];
                        let shift = 8 - depth as usize * (x % per + 1);
                        let index = ((byte >> shift) & ((1u16 << depth) - 1) as u8) as usize;
                        let c = palette.get(3 * index..3 * index + 3)?;
                        [c[0], c[1], c[2], *trns.get(index).unwrap_or(&255)]
                    }
                };
                out.extend_from_slice(&px);
            }
            prev = line;
        }
        (out.len() == width as usize * height as usize * 4).then_some((width, height, out))
    }
}

pub mod inflate {
    struct Bits<'a> {
        data: &'a [u8],
        at: usize,
        bit: u32,
        held: u32,
    }

    impl Bits<'_> {
        fn need(&mut self, n: u32) -> Option<()> {
            while self.bit < n {
                self.held |= (*self.data.get(self.at)? as u32) << self.bit;
                self.at += 1;
                self.bit += 8;
            }
            Some(())
        }

        fn take(&mut self, n: u32) -> Option<u32> {
            if n == 0 {
                return Some(0);
            }
            self.need(n)?;
            let v = self.held & ((1 << n) - 1);
            self.held >>= n;
            self.bit -= n;
            Some(v)
        }
    }

    /// Canonical Huffman codes: counts per length and symbols in code order.
    struct Huffman {
        counts: [u16; 16],
        symbols: Vec<u16>,
    }

    impl Huffman {
        fn new(lengths: &[u8]) -> Huffman {
            let mut counts = [0u16; 16];
            for &l in lengths {
                counts[l as usize] += 1;
            }
            counts[0] = 0;
            let mut offsets = [0u16; 16];
            for i in 1..16 {
                offsets[i] = offsets[i - 1] + counts[i - 1];
            }
            let mut symbols = vec![0u16; lengths.len()];
            for (symbol, &l) in lengths.iter().enumerate() {
                if l != 0 {
                    symbols[offsets[l as usize] as usize] = symbol as u16;
                    offsets[l as usize] += 1;
                }
            }
            Huffman { counts, symbols }
        }

        fn decode(&self, bits: &mut Bits) -> Option<u16> {
            let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
            for len in 1..16 {
                code |= bits.take(1)? as i32;
                let count = self.counts[len] as i32;
                if code - count < first {
                    return self.symbols.get((index + code - first) as usize).copied();
                }
                index += count;
                first = (first + count) << 1;
                code <<= 1;
            }
            None
        }
    }

    const LENGTH_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227,
        258,
    ];
    const LENGTH_EXTRA: [u8; 29] =
        [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
        6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] =
        [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

    /// Raw deflate data, refusing to produce more than `limit` bytes.
    pub fn deflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
        let mut bits = Bits { data, at: 0, bit: 0, held: 0 };
        let mut out = Vec::new();
        loop {
            let last = bits.take(1)?;
            match bits.take(2)? {
                0 => {
                    bits.held = 0;
                    bits.bit = 0;
                    let len = u16::from_le_bytes([*data.get(bits.at)?, *data.get(bits.at + 1)?]) as usize;
                    bits.at += 4;
                    if out.len() + len > limit {
                        return None;
                    }
                    out.extend_from_slice(data.get(bits.at..bits.at + len)?);
                    bits.at += len;
                }
                kind @ (1 | 2) => {
                    let (lit, dist) = if kind == 1 {
                        let mut l = [8u8; 288];
                        l[144..256].fill(9);
                        l[256..280].fill(7);
                        (Huffman::new(&l), Huffman::new(&[5u8; 30]))
                    } else {
                        let hlit = bits.take(5)? as usize + 257;
                        let hdist = bits.take(5)? as usize + 1;
                        let hclen = bits.take(4)? as usize + 4;
                        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                        let mut code_lengths = [0u8; 19];
                        for &i in ORDER.iter().take(hclen) {
                            code_lengths[i] = bits.take(3)? as u8;
                        }
                        let codes = Huffman::new(&code_lengths);
                        let mut lengths = Vec::with_capacity(hlit + hdist);
                        while lengths.len() < hlit + hdist {
                            match codes.decode(&mut bits)? {
                                s @ 0..=15 => lengths.push(s as u8),
                                16 => {
                                    let prev = *lengths.last()?;
                                    for _ in 0..3 + bits.take(2)? {
                                        lengths.push(prev);
                                    }
                                }
                                17 => lengths.resize(lengths.len() + 3 + bits.take(3)? as usize, 0),
                                _ => lengths.resize(lengths.len() + 11 + bits.take(7)? as usize, 0),
                            }
                        }
                        if lengths.len() != hlit + hdist {
                            return None;
                        }
                        (Huffman::new(&lengths[..hlit]), Huffman::new(&lengths[hlit..]))
                    };
                    loop {
                        let symbol = lit.decode(&mut bits)? as usize;
                        if symbol < 256 {
                            if out.len() >= limit {
                                return None;
                            }
                            out.push(symbol as u8);
                        } else if symbol == 256 {
                            break;
                        } else {
                            let i = symbol - 257;
                            let len = *LENGTH_BASE.get(i)? as usize + bits.take(*LENGTH_EXTRA.get(i)? as u32)? as usize;
                            let d = dist.decode(&mut bits)? as usize;
                            let distance =
                                *DIST_BASE.get(d)? as usize + bits.take(*DIST_EXTRA.get(d)? as u32)? as usize;
                            if distance > out.len() || out.len() + len > limit {
                                return None;
                            }
                            let start = out.len() - distance;
                            for k in 0..len {
                                out.push(out[start + k]);
                            }
                        }
                    }
                }
                _ => return None,
            }
            if last == 1 {
                return Some(out);
            }
        }
    }

    /// zlib-wrapped deflate data.
    pub fn zlib(data: &[u8], limit: usize) -> Option<Vec<u8>> {
        let (cmf, flg) = (*data.first()?, *data.get(1)?);
        if cmf & 15 != 8 || !(cmf as u16 * 256 + flg as u16).is_multiple_of(31) || flg & 0x20 != 0 {
            return None;
        }
        deflate(&data[2..], limit)
    }
}

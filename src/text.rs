//! Text beyond glyphs: bidirectional reordering (a compact form of the Unicode Bidirectional Algorithm, UAX #9),
//! Arabic joining through the presentation forms, bracket mirroring, word boundaries for editing, line wrapping
//! by character ranges, and the caret and hit-testing math the text fields use.
//! Current limit: no explicit embeddings or isolates (LRE/RLE/LRI/...) and no bracket-pair rule N0; enough for mixed
//! Latin, Hebrew, Arabic and numbers in one paragraph. Add them when documents with embeddings show up.
//! Current limit: Arabic is joined through the Unicode presentation forms (U+FE70-FEFF) instead of a GSUB shaper, so
//! fonts without those forms, and scripts that need real shaping (Devanagari, Thai), draw unjoined glyphs.

use crate::font::Font;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    L,
    R,
    Al,
    En,
    An,
    Es,
    Et,
    Cs,
    Nsm,
    Ws,
    On,
}

fn class(c: char) -> Class {
    let u = c as u32;
    match u {
        0x30..=0x39 | 0xB2 | 0xB3 | 0xB9 | 0x6F0..=0x6F9 | 0xFF10..=0xFF19 => Class::En,
        0x660..=0x669 | 0x66B | 0x66C => Class::An,
        0x2B | 0x2D | 0x207A | 0x207B => Class::Es,
        0x23..=0x25 | 0xA2..=0xA5 | 0xB0 | 0xB1 | 0x20A0..=0x20CF | 0x2030..=0x2034 => Class::Et,
        0x2C | 0x2E | 0x2F | 0x3A | 0xA0 => Class::Cs,
        0x09 | 0x0B | 0x0C | 0x20 | 0x2000..=0x200A => Class::Ws,
        0x300..=0x36F
        | 0x483..=0x489
        | 0x591..=0x5BD
        | 0x5BF
        | 0x5C1
        | 0x5C2
        | 0x5C4
        | 0x5C5
        | 0x5C7
        | 0x610..=0x61A
        | 0x64B..=0x65F
        | 0x670
        | 0x6D6..=0x6DC
        | 0x6DF..=0x6E4
        | 0x6E7
        | 0x6E8
        | 0x6EA..=0x6ED
        | 0x200C
        | 0x200D
        | 0xFE00..=0xFE0F => Class::Nsm,
        0x590..=0x5FF | 0x7C0..=0x85F | 0xFB1D..=0xFB4F | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF => Class::R,
        0x600..=0x6EF | 0x6FA..=0x7BF | 0x860..=0x8FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => Class::Al,
        0x200F => Class::R,
        0x200E => Class::L,
        _ if c.is_alphabetic() => Class::L,
        // Emoji, symbols and pictographs are neutral, so they follow the text around them.
        _ => Class::On,
    }
}

/// True when a string holds anything right-to-left or joining, so plain text can skip the work.
pub fn needs_bidi(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{590}'..='\u{8ff}').contains(&c)
            || ('\u{fb1d}'..='\u{fefc}').contains(&c)
            || ('\u{10800}'..='\u{10fff}').contains(&c)
            || c == '\u{200f}'
    })
}

/// One line in display order: `logical[i]` is the logical index of the char shown at visual position `i`,
/// `rtl[i]` whether it sits in a right-to-left run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Visual {
    pub text: Vec<char>,
    pub logical: Vec<usize>,
    pub rtl: Vec<bool>,
    pub base_rtl: bool,
}

impl Visual {
    pub fn string(&self) -> String {
        self.text.iter().collect()
    }
}

/// Embedding levels for one paragraph (rules P2-P3, W1-W7, N1-N2, I1-I2, L1).
fn levels(chars: &[char]) -> (Vec<u8>, bool) {
    let mut types: Vec<Class> = chars.iter().map(|&c| class(c)).collect();
    let base_rtl = types
        .iter()
        .find_map(|t| match t {
            Class::L => Some(false),
            Class::R | Class::Al => Some(true),
            _ => None,
        })
        .unwrap_or(false);
    let sor = if base_rtl { Class::R } else { Class::L };
    let n = types.len();
    // W1: marks take the type before them.
    for i in 0..n {
        if types[i] == Class::Nsm {
            types[i] = if i == 0 { sor } else { types[i - 1] };
        }
    }
    // W2: numbers after Arabic letters are Arabic numbers; W3: AL is R.
    let mut last_strong = sor;
    for t in types.iter_mut() {
        match *t {
            Class::L | Class::R | Class::Al => last_strong = *t,
            Class::En if last_strong == Class::Al => *t = Class::An,
            _ => {}
        }
        if *t == Class::Al {
            *t = Class::R;
        }
    }
    // W4: a single separator between two numbers of one kind joins them.
    for i in 1..n.saturating_sub(1) {
        let (a, b) = (types[i - 1], types[i + 1]);
        if (types[i] == Class::Es || types[i] == Class::Cs) && a == Class::En && b == Class::En {
            types[i] = Class::En;
        } else if types[i] == Class::Cs && a == Class::An && b == Class::An {
            types[i] = Class::An;
        }
    }
    // W5: terminators next to European numbers become numbers.
    for i in 0..n {
        if types[i] == Class::Et {
            let mut j = i;
            while j < n && types[j] == Class::Et {
                j += 1;
            }
            let touches = (i > 0 && types[i - 1] == Class::En) || (j < n && types[j] == Class::En);
            for t in types.iter_mut().take(j).skip(i) {
                *t = if touches { Class::En } else { Class::On };
            }
        }
    }
    // W6: remaining separators are neutral; W7: European numbers after L are L.
    let mut last_strong = sor;
    for t in types.iter_mut() {
        match *t {
            Class::Es | Class::Et | Class::Cs => *t = Class::On,
            Class::L | Class::R => last_strong = *t,
            Class::En if last_strong == Class::L => *t = Class::L,
            _ => {}
        }
    }
    // N1-N2: neutrals between two strong types of one direction take it; others the paragraph's.
    let strong = |t: Class| match t {
        Class::L => Some(false),
        Class::R | Class::En | Class::An => Some(true),
        _ => None,
    };
    let mut i = 0;
    while i < n {
        if strong(types[i]).is_some() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && strong(types[j]).is_none() {
            j += 1;
        }
        let before = if i == 0 { base_rtl } else { strong(types[i - 1]).unwrap_or(base_rtl) };
        let after = if j == n { base_rtl } else { strong(types[j]).unwrap_or(base_rtl) };
        let dir = if before == after { before } else { base_rtl };
        for t in types.iter_mut().take(j).skip(i) {
            *t = if dir { Class::R } else { Class::L };
        }
        i = j;
    }
    // I1-I2.
    let base = base_rtl as u8;
    let mut out: Vec<u8> = types
        .iter()
        .map(|t| match (base % 2, t) {
            (0, Class::R) => base + 1,
            (0, Class::An | Class::En) => base + 2,
            (1, Class::L | Class::En | Class::An) => base + 1,
            _ => base,
        })
        .collect();
    // L1: trailing whitespace goes back to the paragraph level.
    for i in (0..n).rev() {
        if class(chars[i]) == Class::Ws {
            out[i] = base;
        } else {
            break;
        }
    }
    (out, base_rtl)
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        '‹' => '›',
        '›' => '‹',
        _ => c,
    }
}

/// Arabic letters U+0621-U+064A and how many presentation forms each has (isolated, final, initial, medial);
/// the forms follow one another from U+FE80 in this order.
fn arabic_forms(c: char) -> Option<(u32, u8)> {
    let u = c as u32;
    if !(0x621..=0x64A).contains(&u) || (0x63B..=0x640).contains(&u) {
        return None;
    }
    let count = |u: u32| -> u32 {
        match u {
            0x621 => 1,
            0x622..=0x625 | 0x627 | 0x629 | 0x62F..=0x632 | 0x648 | 0x649 => 2,
            0x63B..=0x640 => 0,
            _ => 4,
        }
    };
    let first: u32 = (0x621..u).map(count).sum();
    Some((0xFE80 + first, count(u) as u8))
}

fn transparent(c: char) -> bool {
    class(c) == Class::Nsm
}

/// Joins Arabic letters through their presentation forms; returns the shaped chars and, for each, the logical
/// index of the char it came from (lam-alef ligatures take two).
fn shape_arabic(chars: &[char]) -> (Vec<char>, Vec<usize>) {
    let joins_next = |c: char| c == '\u{640}' || arabic_forms(c).is_some_and(|(_, n)| n == 4);
    let joins_prev = |c: char| c == '\u{640}' || arabic_forms(c).is_some_and(|(_, n)| n >= 2);
    let neighbor = |from: usize, step: isize| -> Option<char> {
        let mut i = from as isize + step;
        while i >= 0 && (i as usize) < chars.len() {
            let c = chars[i as usize];
            if !transparent(c) {
                return Some(c);
            }
            i += step;
        }
        None
    };
    let mut out = Vec::with_capacity(chars.len());
    let mut map = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let Some((base, count)) = arabic_forms(c) else {
            out.push(c);
            map.push(i);
            i += 1;
            continue;
        };
        let prev = neighbor(i, -1).is_some_and(joins_next);
        // Lam followed by an alef becomes one ligature glyph.
        if c == '\u{644}' {
            let next_at = (i + 1..chars.len()).find(|&j| !transparent(chars[j]));
            if let Some(j) = next_at {
                let lig = match chars[j] {
                    '\u{622}' => Some(0xFEF5),
                    '\u{623}' => Some(0xFEF7),
                    '\u{625}' => Some(0xFEF9),
                    '\u{627}' => Some(0xFEFB),
                    _ => None,
                };
                if let Some(l) = lig {
                    out.push(char::from_u32(l + prev as u32).unwrap_or(c));
                    map.push(i);
                    for (k, &ch) in chars.iter().enumerate().take(j + 1).skip(i + 1) {
                        if transparent(ch) {
                            out.push(ch);
                            map.push(k);
                        }
                    }
                    i = j + 1;
                    continue;
                }
            }
        }
        let next = count == 4 && neighbor(i, 1).is_some_and(joins_prev);
        let form = match (prev && count >= 2, next) {
            (true, true) => 3,
            (true, false) => 1,
            (false, true) => 2,
            _ => 0,
        };
        out.push(char::from_u32(base + form.min(count as u32 - 1)).unwrap_or(c));
        map.push(i);
        i += 1;
    }
    (out, map)
}

/// One line of logical text in display order, Arabic joined and brackets mirrored in right-to-left runs.
pub fn visual(chars: &[char]) -> Visual {
    let text: String = chars.iter().collect();
    if !needs_bidi(&text) {
        return Visual {
            text: chars.to_vec(),
            logical: (0..chars.len()).collect(),
            rtl: vec![false; chars.len()],
            base_rtl: false,
        };
    }
    let (shaped, map) = shape_arabic(chars);
    let (lv, base_rtl) = levels(&shaped);
    let mut order: Vec<usize> = (0..shaped.len()).collect();
    // L2: from the highest level down to the lowest odd one, reverse every run at that level or above.
    let max = lv.iter().copied().max().unwrap_or(0);
    let min_odd = lv.iter().copied().filter(|l| l % 2 == 1).min().unwrap_or(max + 1);
    let mut level = max;
    while level >= min_odd && level > 0 {
        let mut i = 0;
        while i < order.len() {
            if lv[order[i]] >= level {
                let mut j = i;
                while j < order.len() && lv[order[j]] >= level {
                    j += 1;
                }
                order[i..j].reverse();
                i = j;
            } else {
                i += 1;
            }
        }
        level -= 1;
    }
    Visual {
        text: order.iter().map(|&k| if lv[k] % 2 == 1 { mirror(shaped[k]) } else { shaped[k] }).collect(),
        logical: order.iter().map(|&k| map[k]).collect(),
        rtl: order.iter().map(|&k| lv[k] % 2 == 1).collect(),
        base_rtl,
    }
}

/// A line of text ready to draw: in display order when it needs reordering, as it is otherwise.
pub fn display(line: &str) -> std::borrow::Cow<'_, str> {
    if needs_bidi(line) {
        let chars: Vec<char> = line.chars().collect();
        std::borrow::Cow::Owned(visual(&chars).string())
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

/// The caret's x for logical index `caret` in a line laid out as `v`, with `offsets` the x before each visual char
/// (and after the last).
pub fn caret_x(v: &Visual, offsets: &[f32], caret: usize) -> f32 {
    if let Some(j) = v.logical.iter().position(|&l| l == caret) {
        return if v.rtl[j] { offsets[j + 1] } else { offsets[j] };
    }
    if caret > 0
        && let Some(j) = v.logical.iter().position(|&l| l == caret - 1)
    {
        return if v.rtl[j] { offsets[j] } else { offsets[j + 1] };
    }
    if v.base_rtl { 0.0 } else { offsets.last().copied().unwrap_or(0.0) }
}

/// The logical caret index nearest to `x` in a line laid out as `v`.
pub fn hit(v: &Visual, offsets: &[f32], x: f32) -> usize {
    let n = v.text.len();
    if n == 0 {
        return 0;
    }
    let j = (0..n).find(|&j| x < offsets[j + 1]).unwrap_or(n - 1);
    let left_half = x < (offsets[j] + offsets[j + 1]) / 2.0;
    let l = v.logical[j];
    if left_half != v.rtl[j] { l } else { l + 1 }
}

/// Lines of `chars` no wider than `max_width`, as logical char ranges (the newline itself is in neither line).
pub fn wrap(font: &Font, chars: &[char], size: f32, max_width: f32) -> Vec<std::ops::Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (i, &c) in chars.iter().chain(std::iter::once(&'\n')).enumerate() {
        if c != '\n' {
            continue;
        }
        let end = i.min(chars.len());
        // Break the paragraph start..end at spaces (else anywhere) to fit.
        let mut line_start = start;
        while line_start < end {
            let mut width = 0.0;
            let mut last_space = None;
            let mut j = line_start;
            while j < end {
                width += font.measure(&chars[j].to_string(), size);
                if width > max_width && j > line_start {
                    break;
                }
                if chars[j] == ' ' {
                    last_space = Some(j);
                }
                j += 1;
            }
            if j < end
                && let Some(s) = last_space.filter(|&s| s > line_start)
            {
                j = s + 1;
            }
            lines.push(line_start..j);
            line_start = j;
        }
        if start == end {
            lines.push(start..end);
        }
        start = end + 1;
    }
    lines
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The start of the word before `at` (Ctrl+Left).
pub fn word_left(chars: &[char], at: usize) -> usize {
    let mut i = at.min(chars.len());
    while i > 0 && !word_char(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && word_char(chars[i - 1]) {
        i -= 1;
    }
    i
}

/// The end of the word after `at` (Ctrl+Right).
pub fn word_right(chars: &[char], at: usize) -> usize {
    let mut i = at.min(chars.len());
    while i < chars.len() && !word_char(chars[i]) {
        i += 1;
    }
    while i < chars.len() && word_char(chars[i]) {
        i += 1;
    }
    i
}

/// The word around `at` (double click).
pub fn word_at(chars: &[char], at: usize) -> (usize, usize) {
    let at = at.min(chars.len());
    let inside = |i: usize| i < chars.len() && word_char(chars[i]);
    if !inside(at) && !(at > 0 && inside(at - 1)) {
        return (at, (at + 1).min(chars.len()));
    }
    let mut s = at;
    while s > 0 && word_char(chars[s - 1]) {
        s -= 1;
    }
    let mut e = at;
    while e < chars.len() && word_char(chars[e]) {
        e += 1;
    }
    (s, e)
}

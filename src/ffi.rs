//! The C interface (`include/nrl.h`), so C, C++, C# and anything with a C FFI can draw with Nrl and open its
//! windows. Handles are opaque pointers; each `_new`/`_open` has a `_free`/`_close`. Colors are 0xRRGGBBAA. Null
//! handles and invalid UTF-8 are refused with a 0 / null / -1 answer, never a crash.

// The C ABI takes raw pointers from the caller; every one is checked for null before use.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::canvas::{Canvas, Paint};
use crate::font::Font;
use crate::geometry::{Color, point, rect};
use crate::path::Path;
use crate::pixmap::Pixmap;
use crate::retained::Tree;
use std::ffi::{CStr, c_char, c_int};

fn color(rgba: u32) -> Paint {
    Paint::Solid(Color::rgba(
        ((rgba >> 24) & 255) as f32 / 255.0,
        ((rgba >> 16) & 255) as f32 / 255.0,
        ((rgba >> 8) & 255) as f32 / 255.0,
        (rgba & 255) as f32 / 255.0,
    ))
}

unsafe fn text<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(s) }.to_str().ok()
}

macro_rules! with {
    ($ptr:expr) => {
        match unsafe { $ptr.as_mut() } {
            Some(v) => v,
            None => return,
        }
    };
    ($ptr:expr, $default:expr) => {
        match unsafe { $ptr.as_mut() } {
            Some(v) => v,
            None => return $default,
        }
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_pixmap_new(width: u32, height: u32) -> *mut Pixmap {
    if width == 0 || height == 0 || width as u64 * height as u64 > 1 << 28 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Pixmap::new(width, height)))
}

/// # Safety
///
/// `pixmap` must come from `nrl_pixmap_new` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_pixmap_free(pixmap: *mut Pixmap) {
    if !pixmap.is_null() {
        drop(unsafe { Box::from_raw(pixmap) });
    }
}

/// The premultiplied RGBA bytes (width * height * 4), valid until the pixmap is drawn on or freed.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_pixmap_pixels(pixmap: *mut Pixmap) -> *const u8 {
    with!(pixmap, std::ptr::null()).data.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_pixmap_clear(pixmap: *mut Pixmap, rgba: u32) {
    let p = with!(pixmap);
    if let Paint::Solid(c) = color(rgba) {
        p.fill(c);
    }
}

/// # Safety
///
/// `path` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_pixmap_save_png(pixmap: *mut Pixmap, path: *const c_char) -> c_int {
    let p = with!(pixmap, -1);
    match unsafe { text(path) } {
        Some(file) => std::fs::write(file, p.encode_png()).map_or(-1, |_| 0),
        None => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_fill_rect(pixmap: *mut Pixmap, x: f32, y: f32, w: f32, h: f32, radius: f32, rgba: u32) {
    Canvas::new(with!(pixmap)).fill_rounded_rect(rect(x, y, w, h), radius, &color(rgba));
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_fill_circle(pixmap: *mut Pixmap, x: f32, y: f32, radius: f32, rgba: u32) {
    Canvas::new(with!(pixmap)).fill_path(&Path::circle(point(x, y), radius), &color(rgba));
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_new() -> *mut Path {
    Box::into_raw(Box::new(Path::new()))
}

/// # Safety
///
/// `path` must come from `nrl_path_new` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_path_free(path: *mut Path) {
    if !path.is_null() {
        drop(unsafe { Box::from_raw(path) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_move_to(path: *mut Path, x: f32, y: f32) {
    with!(path).move_to(x, y);
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_line_to(path: *mut Path, x: f32, y: f32) {
    with!(path).line_to(x, y);
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_quad_to(path: *mut Path, cx: f32, cy: f32, x: f32, y: f32) {
    with!(path).quad_to(cx, cy, x, y);
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_cubic_to(path: *mut Path, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
    with!(path).cubic_to(c1x, c1y, c2x, c2y, x, y);
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_path_close(path: *mut Path) {
    with!(path).close();
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_fill_path(pixmap: *mut Pixmap, path: *mut Path, rgba: u32) {
    let path = with!(path);
    Canvas::new(with!(pixmap)).fill_path(path, &color(rgba));
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_stroke_path(pixmap: *mut Pixmap, path: *mut Path, width: f32, rgba: u32) {
    let path = with!(path);
    Canvas::new(with!(pixmap)).stroke_path(path, width, &color(rgba));
}

/// A font the system has; null when none is found.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_font_system() -> *mut Font {
    crate::font::system_font().map_or(std::ptr::null_mut(), |f| Box::into_raw(Box::new(f)))
}

/// # Safety
///
/// `path` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_font_load(path: *const c_char) -> *mut Font {
    let Some(file) = (unsafe { text(path) }) else { return std::ptr::null_mut() };
    std::fs::read(file).ok().and_then(Font::parse).map_or(std::ptr::null_mut(), |f| Box::into_raw(Box::new(f)))
}

/// # Safety
///
/// `font` must come from `nrl_font_system` or `nrl_font_load` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_font_free(font: *mut Font) {
    if !font.is_null() {
        drop(unsafe { Box::from_raw(font) });
    }
}

/// Draws UTF-8 `utf8` with its baseline at (x, y); returns its width.
///
/// # Safety
///
/// `utf8` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_draw_text(
    pixmap: *mut Pixmap,
    font: *mut Font,
    size: f32,
    x: f32,
    y: f32,
    utf8: *const c_char,
    rgba: u32,
) -> f32 {
    let font = with!(font, 0.0);
    let Some(s) = (unsafe { text(utf8) }) else { return 0.0 };
    let Paint::Solid(c) = color(rgba) else { return 0.0 };
    Canvas::new(with!(pixmap, 0.0)).draw_text(font, size, point(x, y), s, c)
}

/// # Safety
///
/// `utf8` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_measure_text(font: *mut Font, size: f32, utf8: *const c_char) -> f32 {
    let font = with!(font, 0.0);
    unsafe { text(utf8) }.map_or(0.0, |s| font.measure(s, size))
}

/// An input event for C: kind 1 move, 2 down, 3 up, 4 scroll (`delta`), 5 key (`key`: 1 backspace, 2 delete,
/// 3 enter, 4 left, 5 right, 6 home, 7 end, 8 tab, 9 escape, 10 up, 11 down, 12 page up, 13 page down, 14 a
/// character pressed with Ctrl/Alt/Cmd, in `text`), 6 text (`text`, NUL-terminated UTF-8), 7 resize, 8 modifiers
/// (`key` bits: 1 shift, 2 ctrl, 4 alt, 8 meta), 9 paste (`text`), 10 IME composition (`text`, caret character offset in
/// `key`), 11 touch (`id` finger, `key` 0 start 1 move 2 end), 12 pinch (`delta` scale), 13 accessibility action
/// (`id` node, `key` 1 click 2 focus 3 increment 4 decrement 5 set value from `text`), 14 file drag (`key` 0 enter,
/// 1 over, 2 leave, 3 drop; `x`/`y` the point; on a drop `delta` counts the paths, read with
/// `nrl_window_dropped_file`).
#[repr(C)]
pub struct NrlEvent {
    pub kind: c_int,
    pub x: f32,
    pub y: f32,
    pub delta: f32,
    pub key: c_int,
    pub text: [u8; 32],
    pub id: u64,
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
mod window {
    use super::*;
    use crate::a11y::Action;
    use crate::platform::Native;
    use crate::ui::{Event, FileDrop, Key, MouseButton, Phase};

    pub struct Window {
        native: Native,
        queue: std::collections::VecDeque<Event>,
        /// The paths of the last file drop, read with `nrl_window_dropped_file`.
        drops: Vec<String>,
    }

    /// # Safety
    ///
    /// `title` must be a NUL-terminated string.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nrl_window_open(title: *const c_char, width: u32, height: u32) -> *mut Window {
        let title = unsafe { text(title) }.unwrap_or("Nrl");
        Native::open(title, width, height).map_or(std::ptr::null_mut(), |native| {
            Box::into_raw(Box::new(Window { native, queue: Default::default(), drops: Vec::new() }))
        })
    }

    /// Makes the window see-through where its background has alpha 0. Returns 1 when the platform did it, 0 when the
    /// window stays opaque.
    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_set_transparent(window: *mut Window, on: c_int) -> c_int {
        let w = with!(window, 0);
        w.native.set_transparent(on != 0) as c_int
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_handle(window: *mut Window, kind: *mut u32, value: *mut u64) -> c_int {
        let w = with!(window, -1);
        if kind.is_null() || value.is_null() {
            return -1;
        }
        match w.native.native_handle() {
            Some((k, v)) => {
                unsafe {
                    *kind = k;
                    *value = v;
                }
                0
            }
            None => {
                unsafe { *kind = 0 };
                -1
            }
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_accept_files(window: *mut Window, on: c_int) -> c_int {
        let w = with!(window, 0);
        w.native.set_file_drop(on != 0) as c_int
    }

    /// Copies path `index` of the last file drop into `out` (NUL-terminated, cut to whole characters) and returns its
    /// full length in bytes; -1 when there is no such path.
    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_dropped_file(
        window: *mut Window,
        index: usize,
        out: *mut u8,
        capacity: usize,
    ) -> isize {
        let w = with!(window, -1);
        let Some(p) = w.drops.get(index) else { return -1 };
        if !out.is_null() && capacity > 0 {
            let out = unsafe { std::slice::from_raw_parts_mut(out, capacity) };
            fill(out, p);
        }
        p.len() as isize
    }

    /// # Safety
    ///
    /// `window` must come from `nrl_window_open` and not be used afterwards.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nrl_window_close(window: *mut Window) {
        if !window.is_null() {
            drop(unsafe { Box::from_raw(window) });
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_present(window: *mut Window, pixmap: *mut Pixmap) {
        let w = with!(window);
        let p = with!(pixmap);
        let mut bgra = p.bgra();
        w.native.present(&mut bgra, p.width, p.height);
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_size(window: *mut Window, width: *mut u32, height: *mut u32) {
        let w = with!(window);
        unsafe {
            if let Some(out) = width.as_mut() {
                *out = w.native.width;
            }
            if let Some(out) = height.as_mut() {
                *out = w.native.height;
            }
        }
    }

    /// Copies the clipboard's text into `out` (NUL-terminated, cut to whole characters) and returns its full length
    /// in bytes, so a caller can grow `out` and ask again; -1 when the clipboard holds no text.
    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_clipboard(window: *mut Window, out: *mut u8, capacity: usize) -> isize {
        let w = with!(window, -1);
        let Some(t) = w.native.clipboard() else { return -1 };
        if !out.is_null() && capacity > 0 {
            let out = unsafe { std::slice::from_raw_parts_mut(out, capacity) };
            fill(out, &t);
        }
        t.len() as isize
    }

    /// # Safety
    ///
    /// `utf8` must be a NUL-terminated string.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nrl_window_set_clipboard(window: *mut Window, utf8: *const c_char) {
        let w = with!(window);
        if let Some(t) = unsafe { text(utf8) } {
            w.native.set_clipboard(t);
        }
    }

    /// Whole characters of `t` into `out`, leaving room for the NUL.
    fn fill(out: &mut [u8], t: &str) {
        let mut end = t.len().min(out.len().saturating_sub(1));
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        out[..end].copy_from_slice(&t.as_bytes()[..end]);
        if let Some(nul) = out.get_mut(end) {
            *nul = 0;
        }
    }

    /// Fills `event` with the next event: 1 when there was one, 0 when none (and `block` is 0), -1 when the window
    /// was closed.
    #[unsafe(no_mangle)]
    pub extern "C" fn nrl_window_poll(window: *mut Window, event: *mut NrlEvent, block: c_int) -> c_int {
        let w = with!(window, -1);
        let out = with!(event, -1);
        if w.queue.is_empty() {
            match w.native.events(block != 0) {
                Some(events) => w.queue.extend(events),
                None => return -1,
            }
        }
        let Some(next) = w.queue.pop_front() else { return 0 };
        *out = NrlEvent { kind: 0, x: 0.0, y: 0.0, delta: 0.0, key: 0, text: [0; 32], id: 0 };
        match next {
            Event::MouseMove(p) => (out.kind, out.x, out.y) = (1, p.x, p.y),
            Event::MouseDown(p) => (out.kind, out.x, out.y) = (2, p.x, p.y),
            Event::MouseUp(p) => (out.kind, out.x, out.y) = (3, p.x, p.y),
            // key: 1 right, 2 middle; delta 1 pressed, 0 released.
            Event::Button(b, down, p) => {
                (out.kind, out.x, out.y, out.delta) = (15, p.x, p.y, if down { 1.0 } else { 0.0 });
                out.key = match b {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                };
            }
            // delta: the new scale factor.
            Event::Scale(s) => (out.kind, out.delta) = (16, s),
            Event::Focus(on) => (out.kind, out.delta) = (17, if on { 1.0 } else { 0.0 }),
            Event::Scroll(p, d) => (out.kind, out.x, out.y, out.delta) = (4, p.x, p.y, d),
            Event::Key(k) => {
                out.kind = 5;
                out.key = match k {
                    Key::Backspace => 1,
                    Key::Delete => 2,
                    Key::Enter => 3,
                    Key::Left => 4,
                    Key::Right => 5,
                    Key::Home => 6,
                    Key::End => 7,
                    Key::Tab => 8,
                    Key::Escape => 9,
                    Key::Up => 10,
                    Key::Down => 11,
                    Key::PageUp => 12,
                    Key::PageDown => 13,
                    Key::Char(c) => {
                        fill(&mut out.text, c.encode_utf8(&mut [0; 4]));
                        14
                    }
                };
            }
            Event::Text(t) => {
                out.kind = 6;
                fill(&mut out.text, &t);
            }
            Event::Resize(w, h) => (out.kind, out.x, out.y) = (7, w, h),
            Event::Modifiers(m) => {
                out.kind = 8;
                out.key = m.shift as c_int | (m.ctrl as c_int) << 1 | (m.alt as c_int) << 2 | (m.meta as c_int) << 3;
            }
            Event::Paste(t) => {
                out.kind = 9;
                fill(&mut out.text, &t);
            }
            Event::Compose(t, caret) => {
                out.kind = 10;
                out.key = caret as c_int;
                fill(&mut out.text, &t);
            }
            Event::Touch(id, phase, p) => {
                (out.kind, out.x, out.y, out.id) = (11, p.x, p.y, id);
                out.key = match phase {
                    Phase::Start => 0,
                    Phase::Move => 1,
                    Phase::End => 2,
                };
            }
            Event::Pinch(p, scale) => (out.kind, out.x, out.y, out.delta) = (12, p.x, p.y, scale),
            Event::FileDrop(drop) => {
                out.kind = 14;
                match drop {
                    FileDrop::Enter(p) => (out.x, out.y, out.key) = (p.x, p.y, 0),
                    FileDrop::Over(p) => (out.x, out.y, out.key) = (p.x, p.y, 1),
                    FileDrop::Leave => out.key = 2,
                    FileDrop::Drop(p, paths) => {
                        (out.x, out.y, out.key, out.delta) = (p.x, p.y, 3, paths.len() as f32);
                        w.drops = paths;
                    }
                }
            }
            Event::Action(id, action) => {
                (out.kind, out.id) = (13, id);
                out.key = match action {
                    Action::Click => 1,
                    Action::Focus => 2,
                    Action::Increment => 3,
                    Action::Decrement => 4,
                    Action::SetValue(v) => {
                        fill(&mut out.text, &v);
                        5
                    }
                };
            }
        }
        1
    }
}

/// A retained node tree that Smear's op batches build and change (see `retained`).
#[unsafe(no_mangle)]
pub extern "C" fn nrl_tree_new() -> *mut Tree {
    Box::into_raw(Box::new(Tree::new()))
}

/// # Safety
///
/// `tree` must come from `nrl_tree_new` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_free(tree: *mut Tree) {
    if !tree.is_null() {
        drop(unsafe { Box::from_raw(tree) });
    }
}

/// Applies a JSON array of ops (`c`, `s`, `i`, `r`, `l`, `x`) to the tree. Returns 0 on success, -1 when the text is
/// not valid or an op does not fit the tree; ops before the bad one stay applied.
///
/// # Safety
///
/// `tree` must come from `nrl_tree_new`; `json` must point to `len` readable bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_apply(tree: *mut Tree, json: *const u8, len: usize) -> c_int {
    let tree = with!(tree, -1);
    if json.is_null() {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(json, len) };
    match std::str::from_utf8(bytes) {
        Ok(text) if tree.apply_json(text).is_ok() => 0,
        _ => -1,
    }
}

/// The number of nodes in the tree, the root included.
///
/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_node_count(tree: *mut Tree) -> usize {
    with!(tree, 0).nodes.len()
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_render(
    tree: *mut Tree,
    font: *mut Font,
    width: f32,
    height: f32,
    scale: f32,
    rgba: u32,
) -> *mut Pixmap {
    let tree = with!(tree, std::ptr::null_mut());
    let font = with!(font, std::ptr::null_mut());
    let background = Tree::rgba(rgba);
    match tree.render(font.clone(), (width, height), scale, background) {
        Some(pixmap) => Box::into_raw(Box::new(pixmap)),
        None => std::ptr::null_mut(),
    }
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_frame(tree: *mut Tree, id: u64, out: *mut f32) -> c_int {
    let tree = with!(tree, -1);
    if out.is_null() {
        return -1;
    }
    match tree.frame(id) {
        Some(frame) => {
            unsafe { std::ptr::copy_nonoverlapping(frame.as_ptr(), out, 4) };
            0
        }
        None => -1,
    }
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_scroll(tree: *mut Tree, id: u64, out: *mut f32) -> c_int {
    let tree = with!(tree, -1);
    if out.is_null() {
        return -1;
    }
    match tree.scroll(id) {
        Some(values) => {
            unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, 4) };
            0
        }
        None => -1,
    }
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_pointer(
    tree: *mut Tree,
    phase: c_int,
    x: f32,
    y: f32,
    button: c_int,
    buttons: c_int,
    now: f64,
) -> c_int {
    let tree = with!(tree, -1);
    let phase = match phase {
        0 => "move",
        1 => "down",
        2 => "up",
        _ => "cancel",
    };
    tree.pointer(phase, x, y, button.max(0) as u32, buttons.max(0) as u32, now);
    0
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_wheel(tree: *mut Tree, dx: f32, dy: f32, x: f32, y: f32) -> c_int {
    let tree = with!(tree, -1);
    tree.wheel(dx, dy, x, y);
    0
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_key(
    tree: *mut Tree,
    key: *const c_char,
    code: *const c_char,
    up: c_int,
    modifiers: c_int,
) -> c_int {
    let tree = with!(tree, -1);
    let code = unsafe { text(code) }.unwrap_or("");
    match unsafe { text(key) } {
        Some(key) => {
            tree.key(key, code, up != 0, modifiers.max(0) as u32);
            0
        }
        None => -1,
    }
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_modifiers(tree: *mut Tree, modifiers: c_int) -> c_int {
    let tree = with!(tree, -1);
    tree.set_modifiers(modifiers.max(0) as u32);
    0
}

/// # Safety
///
/// Every pointer argument must be null or come from the matching `nrl_*` constructor, and must stay valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nrl_tree_next_event(tree: *mut Tree, out: *mut c_char, capacity: usize) -> isize {
    let tree = with!(tree, -1);
    let Some(json) = tree.next_event() else { return 0 };
    if json.len() + 1 > capacity || out.is_null() {
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(json.as_ptr(), out.cast::<u8>(), json.len());
        *out.add(json.len()) = 0;
    }
    tree.pop_event();
    json.len() as isize
}

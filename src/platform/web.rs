//! Nrl in a browser tab (WebAssembly): the same UI tree and CPU rasterizer, drawn into a `<canvas>` by the small
//! loader in `nrl/web/nrl.js`. The page hands Nrl a font, the app mounts its state and view with [`mount`], and the
//! loader calls the exported `nrl_web_*` functions for each frame and each input event.
//!
//! An app built for the web exports `nrl_web_start`, which calls [`mount`] with [`font`]:
//!
//! ```ignore
//! #[unsafe(no_mangle)]
//! pub extern "C" fn nrl_web_start() {
//!     nrl::platform::web::mount(nrl::platform::web::font().unwrap(), State::default(), view, None::<fn(&mut State) -> bool>, Color::WHITE);
//! }
//! ```

use crate::font::Font;
use crate::geometry::{Color, point};
use crate::retained::Tree;
use crate::ui::{Element, Event, Key, Modifiers, Phase, Request, Ui};
use std::cell::{Cell, RefCell};

trait Driver {
    fn frame(&mut self, width: f32, height: f32, scale: f32) -> &[u8];
    fn event(&mut self, event: Event);
    fn tick(&mut self, now: f64) -> bool;
    fn dirty(&self) -> bool;
    fn ui_requests(&mut self) -> Vec<Request>;
    fn caret(&self) -> Option<crate::geometry::Rect>;
}

struct Mounted<S, V, U> {
    ui: Ui<S>,
    state: S,
    view: V,
    update: Option<U>,
    background: Color,
    rgba: Vec<u8>,
}

impl<S, V: FnMut(&S) -> Element<S>, U: FnMut(&mut S) -> bool> Driver for Mounted<S, V, U> {
    fn frame(&mut self, width: f32, height: f32, scale: f32) -> &[u8] {
        let pixmap = self.ui.render(
            {
                crate::ui::set_viewport(width, height);
                (self.view)(&self.state)
            },
            (width, height),
            scale,
            self.background,
        );
        self.rgba = pixmap.unpremultiplied();
        &self.rgba
    }

    fn event(&mut self, event: Event) {
        self.ui.event(&mut self.state, event);
    }

    fn tick(&mut self, now: f64) -> bool {
        self.ui.now = now;
        if let Some(update) = self.update.as_mut()
            && update(&mut self.state)
        {
            self.ui.dirty = true;
        }
        self.ui.dirty || self.ui.frame_due()
    }

    fn dirty(&self) -> bool {
        self.ui.dirty
    }

    fn ui_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.ui.requests)
    }

    fn caret(&self) -> Option<crate::geometry::Rect> {
        self.ui.caret
    }
}

thread_local! {
    static APP: RefCell<Option<Box<dyn Driver>>> = const { RefCell::new(None) };
    static FONT: RefCell<Option<Font>> = const { RefCell::new(None) };
    /// Bytes the page writes into Nrl's memory: the font file, typed text.
    static INBOX: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// Bytes Nrl hands the page: text to copy, the caret's rectangle.
    static OUTBOX: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static TREE: RefCell<Option<Tree>> = const { RefCell::new(None) };
    static TREE_PIXELS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static TREE_EVENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static TREE_FRAME: RefCell<[f32; 4]> = const { RefCell::new([0.0; 4]) };
    static TREE_NOW: Cell<f64> = const { Cell::new(0.0) };
    static TREE_MODIFIERS: Cell<u32> = const { Cell::new(0) };
}

fn with_tree<T>(f: impl FnOnce(&mut Tree) -> T) -> Option<T> {
    TREE.with(|t| t.borrow_mut().as_mut().map(f))
}

fn tree_pointer(kind: u32, x: f32, y: f32, lines: f32) -> u32 {
    let now = TREE_NOW.with(|n| n.get());
    with_tree(|t| match kind {
        0 => t.pointer("move", x, y, 0, 0, now),
        1 => t.pointer("down", x, y, 0, 1, now),
        2 => t.pointer("up", x, y, 0, 0, now),
        3 => t.wheel(0.0, lines, x, y),
        _ => (),
    })
    .map_or(0, |_| 1)
}

fn tree_frame(width: f32, height: f32, scale: f32) -> *const u8 {
    let Some(font) = font() else { return std::ptr::null() };
    let pixmap = with_tree(|t| t.render(font, (width, height), scale, crate::theme::LIGHT.canvas)).flatten();
    match pixmap {
        Some(p) => TREE_PIXELS.with(|b| {
            *b.borrow_mut() = p.unpremultiplied();
            b.borrow().as_ptr()
        }),
        None => std::ptr::null(),
    }
}

/// The font the page handed over with `nrl_web_font`.
pub fn font() -> Option<Font> {
    FONT.with(|f| f.borrow().clone())
}

/// Makes `view` over `state` the app drawn in the page; `update` runs before each frame, as in `run_with`.
pub fn mount<S: 'static>(
    font: Font,
    state: S,
    view: impl FnMut(&S) -> Element<S> + 'static,
    update: Option<impl FnMut(&mut S) -> bool + 'static>,
    background: Color,
) {
    let app = Mounted { ui: Ui::new(font), state, view, update, background, rgba: Vec::new() };
    APP.with(|a| *a.borrow_mut() = Some(Box::new(app)));
}

fn with_app<T>(f: impl FnOnce(&mut dyn Driver) -> T) -> Option<T> {
    APP.with(|a| a.borrow_mut().as_mut().map(|app| f(app.as_mut())))
}

/// Room for `len` bytes the page is about to write; the pointer stays valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_inbox(len: usize) -> *mut u8 {
    INBOX.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        b.resize(len, 0);
        b.as_mut_ptr()
    })
}

/// Reads the font file the page wrote into the inbox. Returns 1 when it parsed.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_font() -> u32 {
    let parsed = INBOX.with(|b| Font::parse(std::mem::take(&mut *b.borrow_mut())));
    let ok = parsed.is_some() as u32;
    FONT.with(|f| *f.borrow_mut() = parsed);
    ok
}

/// Draws a frame at `width`×`height` logical pixels and `scale` device pixels each; returns the RGBA pixels
/// (`ceil(width*scale)` × `ceil(height*scale)`), valid until the next frame, or null when nothing is mounted.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_frame(width: f32, height: f32, scale: f32) -> *const u8 {
    match with_app(|app| app.frame(width, height, scale).as_ptr()) {
        Some(ptr) => ptr,
        None => tree_frame(width, height, scale),
    }
}

/// Runs the app's update at `now` seconds (`performance.now() / 1000`); returns 1 when a new frame should be drawn.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tick(now: f64) -> u32 {
    TREE_NOW.with(|n| n.set(now));
    with_app(|app| app.tick(now) as u32).unwrap_or_else(|| with_tree(|_| 1).unwrap_or(0))
}

fn send(event: Event) -> u32 {
    with_app(|app| {
        app.event(event);
        app.dirty() as u32
    })
    .unwrap_or(0)
}

fn inbox_text() -> String {
    INBOX.with(|b| String::from_utf8_lossy(&b.borrow()).into_owned())
}

/// The next clipboard request: 0 none, 1 copy (the text is in the outbox, see [`nrl_web_outbox`]), 2 paste (answer
/// with [`nrl_web_paste`]).
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_request() -> u32 {
    thread_local! {
        static QUEUE: RefCell<std::collections::VecDeque<Request>> = RefCell::new(Default::default());
    }
    let fresh = with_app(|app| app.ui_requests()).unwrap_or_default();
    QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        q.extend(fresh);
        match q.pop_front() {
            Some(Request::Copy(text)) => {
                OUTBOX.with(|o| *o.borrow_mut() = text.into_bytes());
                1
            }
            Some(Request::Paste) => 2,
            None => 0,
        }
    })
}

/// The outbox: its address; its length is [`nrl_web_outbox_len`].
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_outbox() -> *const u8 {
    OUTBOX.with(|o| o.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_outbox_len() -> usize {
    OUTBOX.with(|o| o.borrow().len())
}

/// Puts the focused text field's caret (x, y, width, height as four f32) in the outbox; 0 when nothing is focused.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_caret() -> u32 {
    let Some(r) = with_app(|app| app.caret()).flatten() else { return 0 };
    OUTBOX.with(|o| *o.borrow_mut() = [r.x, r.y, r.width, r.height].iter().flat_map(|v| v.to_le_bytes()).collect());
    1
}

/// Pasted text, written into the inbox first.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_paste() -> u32 {
    send(Event::Paste(inbox_text()))
}

/// The input method's composition, written into the inbox first, with the caret's character offset in it; empty ends it.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_compose(caret: usize) -> u32 {
    send(Event::Compose(inbox_text(), caret))
}

/// Modifier keys held: bits 1 shift, 2 ctrl, 4 alt, 8 meta.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_modifiers(bits: u32) -> u32 {
    if with_app(|_| ()).is_none() {
        TREE_MODIFIERS.with(|m| m.set(bits));
        return with_tree(|t| t.set_modifiers(bits)).map_or(0, |_| 1);
    }
    send(Event::Modifiers(Modifiers {
        shift: bits & 1 != 0,
        ctrl: bits & 2 != 0,
        alt: bits & 4 != 0,
        meta: bits & 8 != 0,
    }))
}

/// A finger: `phase` 0 start, 1 move, 2 end.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_touch(id: u32, phase: u32, x: f32, y: f32) -> u32 {
    let phase = match phase {
        0 => Phase::Start,
        1 => Phase::Move,
        _ => Phase::End,
    };
    send(Event::Touch(id as u64, phase, point(x, y)))
}

/// Pointer input in logical pixels. `kind`: 0 move, 1 down, 2 up, 3 wheel (`lines` positive down).
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_pointer(kind: u32, x: f32, y: f32, lines: f32) -> u32 {
    if with_app(|_| ()).is_none() {
        return tree_pointer(kind, x, y, lines);
    }
    let p = point(x, y);
    let event = match kind {
        0 => Event::MouseMove(p),
        1 => Event::MouseDown(p),
        2 => Event::MouseUp(p),
        3 => Event::Scroll(p, lines),
        _ => return 0,
    };
    send(event)
}

/// A key with no text: 0 Backspace, 1 Delete, 2 Enter, 3 Left, 4 Right, 5 Home, 6 End, 7 Tab, 8 Escape, 9 Up,
/// 10 Down, 11 PageUp, 12 PageDown; 13 a character pressed with Ctrl/Alt/Cmd, written into the inbox first.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_key(code: u32) -> u32 {
    const KEYS: [Key; 13] = [
        Key::Backspace,
        Key::Delete,
        Key::Enter,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::Tab,
        Key::Escape,
        Key::Up,
        Key::Down,
        Key::PageUp,
        Key::PageDown,
    ];
    const NAMES: [&str; 13] = [
        "Backspace",
        "Delete",
        "Enter",
        "ArrowLeft",
        "ArrowRight",
        "Home",
        "End",
        "Tab",
        "Escape",
        "ArrowUp",
        "ArrowDown",
        "PageUp",
        "PageDown",
    ];
    if with_app(|_| ()).is_none() {
        let name = match code {
            13 => inbox_text().chars().next().map(|c| c.to_ascii_lowercase().to_string()),
            _ => NAMES.get(code as usize).map(|n| n.to_string()),
        };
        let Some(name) = name else { return 0 };
        let mods = TREE_MODIFIERS.with(|m| m.get());
        return with_tree(|t| t.key(&name, &name, false, mods)).map_or(0, |_| 1);
    }
    let key = match code {
        13 => match inbox_text().chars().next() {
            Some(c) => Key::Char(c.to_ascii_lowercase()),
            None => return 0,
        },
        _ => match KEYS.get(code as usize) {
            Some(&k) => k,
            None => return 0,
        },
    };
    send(Event::Key(key))
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_focus(on: u32) -> u32 {
    send(Event::Focus(on != 0))
}

/// Typed text, written into the inbox as UTF-8 first.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_text() -> u32 {
    send(Event::Text(inbox_text()))
}

fn with_tree_or_new<T>(f: impl FnOnce(&mut Tree) -> T) -> T {
    TREE.with(|t| f(t.borrow_mut().get_or_insert_with(Tree::new)))
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tree_apply() -> i32 {
    let text = inbox_text();
    with_tree_or_new(|t| t.apply_json(&text).map_or(-1, |_| 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tree_event() -> usize {
    let Some(json) = with_tree(|t| {
        let next = t.next_event();
        if next.is_some() {
            t.pop_event();
        }
        next
    })
    .flatten() else {
        return 0;
    };
    let len = json.len();
    TREE_EVENT.with(|e| *e.borrow_mut() = json.into_bytes());
    len
}

/// A key for the tree: the inbox holds the key name and the physical code on one line each. `up` is 1 for a release.
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tree_key(up: u32, mods: u32) -> u32 {
    let text = inbox_text();
    let (key, code) = text.split_once('\n').unwrap_or((text.as_str(), text.as_str()));
    with_tree(|t| t.key(key, code, up != 0, mods)).map_or(0, |_| 1)
}
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tree_out() -> *const u8 {
    TREE_EVENT.with(|e| e.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_tree_layout(id: u64) -> *const f32 {
    let Some(frame) = with_tree(|t| t.frame(id)).flatten() else { return std::ptr::null() };
    TREE_FRAME.with(|f| {
        *f.borrow_mut() = frame;
        f.borrow().as_ptr()
    })
}

//! The UI layer, in the manner of GPUI: each frame the app describes its interface as a tree of elements from its
//! state (`div`, `text`, `image`, `button`, `input`, and the widgets in [`crate::widgets`]), Nrl lays it out with
//! [`crate::layout`], paints it with [`crate::canvas`], and routes input back to the handlers, which change the
//! state for the next frame. Hover, focus, press, scroll, text editing, open menus and running animations are kept
//! between frames by element key.
//!
//! Beyond clicks: drags and pinches ([`Div::on_drag`], [`Div::on_pinch`]), keyboard focus with Tab and Shift+Tab,
//! text selection with the mouse and keyboard, the clipboard (through [`Request`]s the app loop answers), IME
//! composition, smooth wheel and kinetic touch scrolling, implicit animations ([`Div::animate`]), overlay layers
//! for menus and dialogs, tooltips, and an accessibility tree for screen readers ([`Ui::tree`]).

use crate::a11y::{self, Action, Role, Semantics, Tree};
use crate::anim::{Animated, Kinetic, Scheduler, Transition, VelocityTracker};
use crate::canvas::{Canvas, Paint, Scene};
use crate::font::Font;
use crate::geometry::{Color, Edges, Point, Rect, point, rect, size};
use crate::layout::{Align, Direction, Justify, Layout, Length, NodeId, Style};
use crate::pixmap::Pixmap;
use crate::text;
use crate::theme::LIGHT as T;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

thread_local! {
    static VIEWPORT: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
}

/// Sets the logical size the next `view` call is drawn into (the platforms do this before every frame).
pub fn set_viewport(width: f32, height: f32) {
    VIEWPORT.with(|v| v.set((width, height)));
}

/// The logical size of the window or canvas the view is being built for, for layouts that adapt to it.
pub fn viewport() -> (f32, f32) {
    VIEWPORT.with(|v| v.get())
}

pub type Handler<S> = Rc<dyn Fn(&mut S)>;
pub type TextHandler<S> = Rc<dyn Fn(&mut S, String)>;
pub type HoverHandler<S> = Rc<dyn Fn(&mut S, bool)>;
pub type DragHandler<S> = Rc<dyn Fn(&mut S, &Drag)>;
/// Returns true when it used the key.
pub type KeyHandler<S> = Rc<dyn Fn(&mut S, Key) -> bool>;
/// Called with the zoom factor since the last call and the gesture's center.
pub type PinchHandler<S> = Rc<dyn Fn(&mut S, f32, Point)>;

/// How a box looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub background: Option<Paint>,
    pub hover_background: Option<Paint>,
    pub press_background: Option<Paint>,
    pub border: Option<(f32, Color)>,
    pub sides: Option<([f32; 4], Color)>,
    pub gradient: Option<(f32, Vec<(f32, Color)>)>,
    pub focus_border: Option<(f32, Color)>,
    pub radius: f32,
    pub shadow: Option<(f32, Color)>,
    pub opacity: f32,
    pub clip: bool,
    pub scroll: bool,
    pub cursor_pointer: bool,
    /// Painted after everything else, above it, unclipped by its parents (menus, dialogs, popovers).
    pub layer: bool,
    /// Position, size, opacity and solid background ease to new values with this transition.
    pub transition: Option<Transition>,
    /// With `transition`: fades in from transparent when the box first appears.
    pub appear: bool,
}

pub struct Div<S> {
    pub key: Option<String>,
    pub style: Style,
    pub look: Look,
    pub children: Vec<Element<S>>,
    pub on_click: Option<Handler<S>>,
    pub on_hover: Option<HoverHandler<S>>,
    pub on_drag: Option<DragHandler<S>>,
    pub on_key: Option<KeyHandler<S>>,
    pub on_pinch: Option<PinchHandler<S>>,
    /// A value set by assistive technology (a slider's number as text).
    pub on_value: Option<TextHandler<S>>,
    /// A UI flag (see [`Memory::flag`]) a click flips (`None`) or sets.
    pub flag: Option<(String, Option<bool>)>,
    pub semantics: Semantics,
    pub tooltip: Option<String>,
    /// Keyboard focus stays inside while it is shown, and Escape clicks it (a dialog's backdrop).
    pub modal: bool,
    /// Takes keyboard focus even without a click handler.
    pub focusable: bool,
}

pub struct Text {
    pub content: String,
    pub size: f32,
    pub color: Color,
    pub style: Style,
    /// Drawn with the semibold face when the `Ui` has one.
    pub bold: bool,
    /// A face of its own (another family or weight), over `bold` and the `Ui`'s font.
    pub font: Option<Font>,
    pub align: f32,
    pub line_height: f32,
    pub nowrap: bool,
    /// Extra space after each character, in pixels (CSS letter-spacing).
    pub letter_spacing: f32,
    /// With `nowrap`: lines wider than the box end in an ellipsis.
    pub ellipsis: bool,
    pub italic: bool,
}

pub struct Input<S> {
    pub key: String,
    pub value: String,
    pub placeholder: String,
    pub on_change: TextHandler<S>,
    pub on_submit: Option<TextHandler<S>>,
    pub style: Style,
    pub size: f32,
    pub look: InputLook,
    /// Several lines: Enter adds a line (Ctrl/Cmd+Enter submits), text wraps and scrolls.
    pub multiline: bool,
}

/// A text field's colors; the default is the light look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputLook {
    /// `None` draws no box, for fields sitting in a box of their own.
    pub background: Option<Color>,
    pub text: Color,
    pub placeholder: Color,
    pub border: Option<Color>,
    pub focus: Option<Color>,
    pub radius: f32,
}

impl Default for InputLook {
    fn default() -> Self {
        InputLook {
            background: Some(T.background),
            text: T.foreground,
            placeholder: T.subtle,
            border: Some(T.border),
            focus: Some(T.primary),
            radius: crate::theme::RADIUS_CONTROL,
        }
    }
}

/// An icon: a path drawn in a square of `size`, from a `viewbox`-sized source (24 for most icon sets).
pub struct Icon {
    pub path: Rc<crate::path::Path>,
    pub viewbox: f32,
    pub color: Color,
    /// Stroke width in source units; 0 fills the path instead.
    pub stroke: f32,
    pub style: Style,
}

type Lazy<S> = Box<dyn FnOnce(&Memory) -> Element<S>>;

#[allow(clippy::large_enum_variant)]
pub enum Element<S> {
    Div(Div<S>),
    Text(Text),
    Image(Rc<Pixmap>, Style),
    Input(Input<S>),
    Icon(Icon),
    /// Built during layout with access to the UI's own state (open menus, scroll offsets, last frames), for
    /// widgets that depend on it: dropdowns, virtualized lists.
    Lazy(Lazy<S>),
}

/// What a [`Element::Lazy`] builder may read of the UI's state.
pub struct Memory<'a> {
    pub now: f64,
    flags: &'a HashSet<String>,
    scroll: &'a HashMap<String, Scroll>,
    frames: &'a HashMap<String, Rect>,
    hovered: Option<&'a str>,
    focused: Option<&'a str>,
    viewport: f32,
    culled: &'a RefCell<Vec<(String, bool)>>,
}

fn near(frame: Rect, height: f32) -> bool {
    frame.y + frame.height >= -height && frame.y <= 2.0 * height
}

impl Memory<'_> {
    /// Whether the flag `key` is set (a dropdown open, say); [`Div::toggle_flag`] and [`Div::set_flag`] set it.
    pub fn flag(&self, key: &str) -> bool {
        self.flags.contains(key)
    }

    /// The scroll offset of the scrolling box `key`.
    pub fn scroll(&self, key: &str) -> f32 {
        self.scroll.get(key).map_or(0.0, |s| s.offset)
    }

    /// Where the keyed box was drawn last frame.
    pub fn frame(&self, key: &str) -> Option<Rect> {
        self.frames.get(key).copied()
    }

    /// True when the keyed box was within one window height of the screen in the last frame. Each question is remembered; after drawing, if a box has moved across that edge the interface marks itself dirty and draws again.
    pub fn visible(&self, key: &str) -> bool {
        let shown = self.frames.get(key).is_some_and(|f| near(*f, self.viewport));
        self.culled.borrow_mut().push((key.to_string(), shown));
        shown
    }

    pub fn hovered(&self, key: &str) -> bool {
        self.hovered == Some(key)
    }

    pub fn focused(&self, key: &str) -> bool {
        self.focused == Some(key)
    }
}

/// A stroked 24-unit icon (line icons) shown at `size`.
pub fn icon<S>(path: Rc<crate::path::Path>, size: f32, color: Color) -> Element<S> {
    Element::Icon(Icon {
        path,
        viewbox: 24.0,
        color,
        stroke: 2.0,
        style: Style { width: Length::Px(size), height: Length::Px(size), shrink: Some(0.0), ..Style::default() },
    })
}

pub fn div<S>() -> Div<S> {
    Div {
        key: None,
        style: Style::default(),
        look: Look { opacity: 1.0, ..Look::default() },
        children: Vec::new(),
        on_click: None,
        on_hover: None,
        on_drag: None,
        on_key: None,
        on_pinch: None,
        on_value: None,
        flag: None,
        semantics: Semantics::default(),
        tooltip: None,
        modal: false,
        focusable: false,
    }
}

pub fn text<S>(content: impl Into<String>) -> Element<S> {
    Element::Text(Text {
        content: content.into(),
        size: 14.0,
        color: T.foreground,
        style: Style::default(),
        bold: false,
        font: None,
        align: 0.0,
        line_height: 0.0,
        nowrap: false,
        letter_spacing: 0.0,
        ellipsis: false,
        italic: false,
    })
}

/// Text with a size and color.
pub fn label<S>(content: impl Into<String>, size: f32, color: Color) -> Element<S> {
    Element::Text(Text {
        content: content.into(),
        size,
        color,
        style: Style::default(),
        bold: false,
        font: None,
        align: 0.0,
        line_height: 0.0,
        nowrap: false,
        letter_spacing: 0.0,
        ellipsis: false,
        italic: false,
    })
}

/// Semibold text with a size and color (CSS weights 500-700).
pub fn strong<S>(content: impl Into<String>, size: f32, color: Color) -> Element<S> {
    Element::Text(Text {
        content: content.into(),
        size,
        color,
        style: Style::default(),
        bold: true,
        font: None,
        align: 0.0,
        line_height: 0.0,
        nowrap: false,
        letter_spacing: 0.0,
        ellipsis: false,
        italic: false,
    })
}

pub fn image<S>(pixmap: Rc<Pixmap>, width: f32, height: f32) -> Element<S> {
    Element::Image(pixmap, Style { width: Length::Px(width), height: Length::Px(height), ..Style::default() })
}

/// An element built with the UI's state at hand (see [`Memory`]).
pub fn lazy<S>(build: impl FnOnce(&Memory) -> Element<S> + 'static) -> Element<S> {
    Element::Lazy(Box::new(build))
}

/// A one-line text field; `key` keeps its caret, selection and focus between frames.
pub fn input<S>(key: &str, value: &str, on_change: impl Fn(&mut S, String) + 'static) -> Input<S> {
    Input {
        key: key.into(),
        value: value.into(),
        placeholder: String::new(),
        on_change: Rc::new(on_change),
        on_submit: None,
        style: Style { min_width: 120.0, ..Style::default() },
        size: 14.0,
        look: InputLook::default(),
        multiline: false,
    }
}

/// A multi-line text area, `rows` lines tall.
pub fn textarea<S>(key: &str, value: &str, rows: u32, on_change: impl Fn(&mut S, String) + 'static) -> Input<S> {
    let mut i = input(key, value, on_change);
    i.multiline = true;
    i.style.height = Length::Px(rows.max(1) as f32 * 20.0 + 12.0);
    i
}

impl<S> Input<S> {
    pub fn placeholder(mut self, text: &str) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn on_submit(mut self, f: impl Fn(&mut S, String) + 'static) -> Self {
        self.on_submit = Some(Rc::new(f));
        self
    }

    pub fn grow(mut self) -> Self {
        self.style.grow = 1.0;
        self
    }

    pub fn width(mut self, v: Length) -> Self {
        self.style.width = v;
        self
    }

    pub fn height(mut self, v: Length) -> Self {
        self.style.height = v;
        self
    }

    pub fn look(mut self, look: InputLook) -> Self {
        self.look = look;
        self
    }

    pub fn text_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl<S> From<Input<S>> for Element<S> {
    fn from(i: Input<S>) -> Element<S> {
        Element::Input(i)
    }
}

/// A clickable box with a label and the usual hover and press shading.
pub fn button<S>(caption: &str, on_click: impl Fn(&mut S) + 'static) -> Div<S> {
    div()
        .key(&format!("button:{caption}"))
        .padding(Edges::xy(14.0, 7.0))
        .radius(6.0)
        .background(T.primary)
        .hover_background(T.primary_hover)
        .press_background(T.primary_press)
        .align_items(Align::Center)
        .justify(Justify::Center)
        .pointer()
        .role(Role::Button)
        .child(label(caption, 14.0, Color::WHITE))
        .on_click(on_click)
}

impl<S> From<Div<S>> for Element<S> {
    fn from(d: Div<S>) -> Element<S> {
        Element::Div(d)
    }
}

macro_rules! setters {
    ($($name:ident($($arg:ident: $ty:ty),*) => |$s:ident| $body:expr;)*) => {
        $(pub fn $name(mut self, $($arg: $ty),*) -> Self { let $s = &mut self; $body; self })*
    };
}

impl<S> Div<S> {
    setters! {
        row() => |s| s.style.direction = Direction::Row;
        column() => |s| s.style.direction = Direction::Column;
        stack() => |s| s.style.direction = Direction::Stack;
        grid(columns: u16) => |s| s.style.direction = Direction::Grid(columns);
        span(columns: u16) => |s| s.style.span = columns;
        padding(e: Edges) => |s| s.style.padding = e;
        margin(e: Edges) => |s| s.style.margin = e;
        gap(v: f32) => |s| s.style.gap = v;
        grow() => |s| s.style.grow = 1.0;
        no_shrink() => |s| s.style.shrink = Some(0.0);
        width(v: Length) => |s| s.style.width = v;
        height(v: Length) => |s| s.style.height = v;
        size(w: f32, h: f32) => |s| { s.style.width = Length::Px(w); s.style.height = Length::Px(h) };
        fill() => |s| { s.style.width = Length::Fraction(1.0); s.style.height = Length::Fraction(1.0) };
        min_width(v: f32) => |s| s.style.min_width = v;
        min_height(v: f32) => |s| s.style.min_height = v;
        max_width(v: f32) => |s| s.style.max_width = Some(v);
        max_height(v: f32) => |s| s.style.max_height = Some(v);
        align_items(a: Align) => |s| s.style.align_items = a;
        align_self(a: Align) => |s| s.style.align_self = Some(a);
        justify(j: Justify) => |s| s.style.justify = j;
        absolute(inset: Edges) => |s| { s.style.absolute = true; s.style.inset = inset };
        fixed(inset: Edges) => |s| { s.style.absolute = true; s.style.fixed = true; s.style.inset = inset };
        radius(r: f32) => |s| s.look.radius = r;
        border(w: f32, c: Color) => |s| s.look.border = Some((w, c));
        focus_border(w: f32, c: Color) => |s| s.look.focus_border = Some((w, c));
        shadow(blur: f32, c: Color) => |s| s.look.shadow = Some((blur, c));
        opacity(a: f32) => |s| s.look.opacity = a;
        clip() => |s| s.look.clip = true;
        scroll() => |s| { s.look.scroll = true; s.look.clip = true };
        pointer() => |s| s.look.cursor_pointer = true;
        layer() => |s| s.look.layer = true;
        animate(t: Transition) => |s| s.look.transition = Some(t);
        fade_in(t: Transition) => |s| { s.look.transition = Some(t); s.look.appear = true };
        role(r: Role) => |s| s.semantics.role = Some(r);
        checked(on: bool) => |s| s.semantics.checked = Some(on);
        selected(on: bool) => |s| s.semantics.selected = on;
        semantics(m: Semantics) => |s| s.semantics = m;
        modal() => |s| s.modal = true;
        focusable() => |s| s.focusable = true;
    }

    pub fn key(mut self, key: &str) -> Self {
        self.key = Some(key.into());
        self
    }

    /// The accessible name, for boxes whose text does not say what they are.
    pub fn describe(mut self, name: &str) -> Self {
        self.semantics.label = Some(name.into());
        self
    }

    /// Text shown in a small box after the pointer rests on this box for half a second.
    pub fn tooltip(mut self, text: &str) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A click flips the UI flag `key` (open and close a menu).
    pub fn toggle_flag(mut self, key: &str) -> Self {
        self.flag = Some((key.into(), None));
        self
    }

    /// A click sets the UI flag `key` to `on`.
    pub fn set_flag(mut self, key: &str, on: bool) -> Self {
        self.flag = Some((key.into(), Some(on)));
        self
    }

    pub fn background(mut self, paint: impl Into<Paint>) -> Self {
        self.look.background = Some(paint.into());
        self
    }

    pub fn hover_background(mut self, paint: impl Into<Paint>) -> Self {
        self.look.hover_background = Some(paint.into());
        self
    }

    pub fn press_background(mut self, paint: impl Into<Paint>) -> Self {
        self.look.press_background = Some(paint.into());
        self
    }

    pub fn child(mut self, child: impl Into<Element<S>>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = Element<S>>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn on_hover(mut self, f: impl Fn(&mut S, bool) + 'static) -> Self {
        self.on_hover = Some(Rc::new(f));
        self
    }

    /// Pointer drags that start on this box (needs a key).
    pub fn on_drag(mut self, f: impl Fn(&mut S, &Drag) + 'static) -> Self {
        self.on_drag = Some(Rc::new(f));
        self
    }

    /// Keys while this box has keyboard focus (needs a key); return true for the keys used.
    pub fn on_key(mut self, f: impl Fn(&mut S, Key) -> bool + 'static) -> Self {
        self.on_key = Some(Rc::new(f));
        self
    }

    /// A value assistive technology sets (a screen reader moving a slider), as text.
    pub fn on_value(mut self, f: impl Fn(&mut S, String) + 'static) -> Self {
        self.on_value = Some(Rc::new(f));
        self
    }

    /// Pinch zoom over this box: two fingers, a trackpad's pinch, or Ctrl+wheel (needs a key).
    pub fn on_pinch(mut self, f: impl Fn(&mut S, f32, Point) + 'static) -> Self {
        self.on_pinch = Some(Rc::new(f));
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
}

/// One step of a drag, in the dragged box's own coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub phase: Phase,
    /// The pointer, relative to the box's top left.
    pub position: Point,
    /// Where the drag started, relative to the box's top left.
    pub start: Point,
    /// Movement since the last step.
    pub delta: Point,
    /// The box, in window coordinates.
    pub frame: Rect,
    /// Pixels per second, on `End` the fling velocity.
    pub velocity: Point,
}

/// Modifier keys held down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Command on macOS, the Windows key elsewhere.
    pub meta: bool,
}

impl Modifiers {
    /// The shortcut modifier: Command on macOS and iOS, Ctrl elsewhere.
    pub fn command(&self) -> bool {
        if cfg!(any(target_os = "macos", target_os = "ios")) { self.meta } else { self.ctrl }
    }
}

/// The buttons `Event::Button` reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Input as the platform reports it, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    MouseMove(Point),
    MouseDown(Point),
    MouseUp(Point),
    /// A right or middle button pressed (`true`) or released. The left button keeps `MouseDown` and `MouseUp`.
    Button(MouseButton, bool, Point),
    /// The window's scale factor changed (device pixels per logical pixel).
    Scale(f32),
    Focus(bool),
    /// Lines to scroll, positive down.
    Scroll(Point, f32),
    Key(Key),
    /// Typed text (already composed by the platform).
    Text(String),
    Resize(f32, f32),
    /// The modifier keys changed; sent before the key or click they modify.
    Modifiers(Modifiers),
    /// Clipboard text, the answer to [`Request::Paste`].
    Paste(String),
    /// IME composition in progress: the text being composed and the cursor in it (chars); empty when it ends.
    Compose(String, usize),
    /// A finger: its id, phase and position.
    Touch(u64, Phase, Point),
    /// A trackpad pinch around a point: the zoom factor since the last event.
    Pinch(Point, f32),
    /// Assistive technology acting on the accessibility node with this id.
    Action(u64, Action),
    /// Files dragged over the window, and dropped on it.
    FileDrop(FileDrop),
}

/// A drag of files from the desktop onto the window. Paths are UTF-8 (lossy where the OS name is not UTF-8).
#[derive(Clone, Debug, PartialEq)]
pub enum FileDrop {
    /// The drag entered the window at this point (logical pixels).
    Enter(Point),
    /// The drag moved to this point.
    Over(Point),
    /// The drag left without dropping.
    Leave,
    /// The files were dropped at this point.
    Drop(Point, Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Backspace,
    Delete,
    Enter,
    Left,
    Right,
    Home,
    End,
    Tab,
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
    /// A letter or digit pressed with Ctrl, Alt or Command held (shortcuts such as Ctrl+C), lowercase.
    Char(char),
}

/// What the UI asks of the app loop, which owns the window: `Copy` puts text on the clipboard, `Paste` asks for
/// an [`Event::Paste`] with the clipboard's text.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Copy(String),
    Paste,
}

/// A text field's editing state: caret and selection anchor (chars), composition and scroll.
#[derive(Clone, Debug, Default)]
struct Edit {
    caret: usize,
    anchor: usize,
    preedit: String,
    preedit_cursor: usize,
    scroll: Point,
    /// The x to come back to when moving up and down lines.
    goal_x: Option<f32>,
}

/// A scrolling box: the shown offset, the offset it eases to (wheel), its limit, and fling velocity (touch).
#[derive(Clone, Debug, Default)]
pub struct Scroll {
    offset: f32,
    target: f32,
    max: f32,
    kinetic: Kinetic,
}

struct Implicit {
    frame: Animated<Rect>,
    opacity: Animated<f32>,
    background: Animated<Color>,
}

struct InputHit<S> {
    value: String,
    on_change: TextHandler<S>,
    on_submit: Option<TextHandler<S>>,
    multiline: bool,
    size: f32,
    content: Rect,
    lines: Vec<Range<usize>>,
    line_height: f32,
    scroll: Point,
}

impl<S> Clone for InputHit<S> {
    fn clone(&self) -> Self {
        InputHit {
            value: self.value.clone(),
            on_change: self.on_change.clone(),
            on_submit: self.on_submit.clone(),
            multiline: self.multiline,
            size: self.size,
            content: self.content,
            lines: self.lines.clone(),
            line_height: self.line_height,
            scroll: self.scroll,
        }
    }
}

/// What a frame left behind for input routing: each interactive box by key, in paint order.
struct Hit<S> {
    key: String,
    frame: Rect,
    clip: Rect,
    on_click: Option<Handler<S>>,
    on_hover: Option<HoverHandler<S>>,
    on_drag: Option<DragHandler<S>>,
    on_key: Option<KeyHandler<S>>,
    on_pinch: Option<PinchHandler<S>>,
    on_value: Option<TextHandler<S>>,
    input: Option<InputHit<S>>,
    scroll: bool,
    flag: Option<(String, Option<bool>)>,
    focusable: bool,
    modal: bool,
    tooltip: Option<String>,
}

impl<S> Hit<S> {
    fn under(&self, p: Point) -> bool {
        self.frame.contains(p) && self.clip.contains(p)
    }

    fn interactive(&self) -> bool {
        self.on_click.is_some()
            || self.on_hover.is_some()
            || self.input.is_some()
            || self.on_drag.is_some()
            || self.flag.is_some()
            || self.tooltip.is_some()
            || self.modal
    }
}

struct DragState {
    key: String,
    start: Point,
    last: Point,
    frame: Rect,
}

struct TouchScroll {
    key: String,
    last: Point,
}

/// UI state kept between frames.
pub struct Ui<S> {
    pub font: Font,
    /// The semibold face for `strong` text; regular text stands in when there is none.
    pub bold: Option<Font>,
    hovered: Option<String>,
    pressed: Option<String>,
    focused: Option<String>,
    /// Focus came from the keyboard, so the focus ring shows.
    focus_visible: bool,
    edits: HashMap<String, Edit>,
    scroll: HashMap<String, Scroll>,
    flags: HashSet<String>,
    /// Flags in the order they were set, so Escape closes the newest.
    flag_order: Vec<String>,
    frames: HashMap<String, Rect>,
    culled: RefCell<Vec<(String, bool)>>,
    implicit: HashMap<String, Implicit>,
    seen: HashSet<String>,
    hits: Vec<Hit<S>>,
    /// Layers waiting to be painted after the main tree: node, offset, opacity, accessibility parent.
    deferred: Vec<(NodeId, Point, f32, usize)>,
    pub mouse: Point,
    pub mods: Modifiers,
    /// Set when something changed and the app should be drawn again.
    pub dirty: bool,
    /// Seconds on the app's clock; the loop sets it before each frame and event.
    pub now: f64,
    last_tick: f64,
    /// When the next frame is due for animations and timers.
    pub scheduler: Scheduler,
    /// Clipboard work for the app loop.
    pub requests: Vec<Request>,
    /// The focused text field's caret, in logical pixels, for placing the IME's candidate window.
    pub caret: Option<Rect>,
    /// The accessibility tree of the last frame.
    pub tree: Tree,
    tree_changed: bool,
    /// The window title, the accessibility tree's root name.
    pub title: String,
    drag: Option<DragState>,
    selecting: Option<String>,
    velocity: VelocityTracker,
    last_click: (f64, Point, u32),
    hover_since: f64,
    blink_epoch: f64,
    touches: HashMap<u64, Point>,
    touch_down: Option<Point>,
    touch_scroll: Option<TouchScroll>,
    pinch_last: Option<f32>,
    viewport: Rect,
}

const FOCUS: Color = T.primary;
const SELECTION: Color = Color { r: 0.184, g: 0.435, b: 0.922, a: 0.28 };

impl<S> Ui<S> {
    pub fn new(font: Font) -> Ui<S> {
        Ui {
            font,
            bold: crate::font::system_bold(),
            hovered: None,
            pressed: None,
            focused: None,
            focus_visible: false,
            edits: HashMap::new(),
            scroll: HashMap::new(),
            flags: HashSet::new(),
            flag_order: Vec::new(),
            frames: HashMap::new(),
            culled: RefCell::new(Vec::new()),
            implicit: HashMap::new(),
            seen: HashSet::new(),
            hits: Vec::new(),
            deferred: Vec::new(),
            mouse: point(-1.0, -1.0),
            mods: Modifiers::default(),
            dirty: true,
            now: 0.0,
            last_tick: 0.0,
            scheduler: Scheduler::default(),
            requests: Vec::new(),
            caret: None,
            tree: Tree::default(),
            tree_changed: true,
            title: String::new(),
            drag: None,
            selecting: None,
            velocity: VelocityTracker::default(),
            last_click: (f64::NEG_INFINITY, point(0.0, 0.0), 0),
            hover_since: 0.0,
            blink_epoch: 0.0,
            touches: HashMap::new(),
            touch_down: None,
            touch_scroll: None,
            pinch_last: None,
            viewport: Rect::default(),
        }
    }

    fn face<'a>(&'a self, t: &'a Text) -> &'a Font {
        match (&t.font, t.bold) {
            (Some(f), _) => f,
            (None, true) => self.bold.as_ref().unwrap_or(&self.font),
            _ => &self.font,
        }
    }

    /// True once after each frame whose accessibility tree differs from the one before.
    pub fn take_tree_changed(&mut self) -> bool {
        std::mem::take(&mut self.tree_changed)
    }

    pub fn frame(&self, key: &str) -> Option<Rect> {
        self.frames.get(key).copied()
    }

    pub fn scroll_offset(&self, key: &str) -> f32 {
        self.scroll.get(key).map_or(0.0, |s| s.offset)
    }

    pub fn scroll_to(&mut self, key: &str, y: f32) {
        let s = self.scroll.entry(key.to_string()).or_default();
        s.kinetic.velocity = 0.0;
        s.target = y.clamp(0.0, s.max);
        self.scheduler.frame(self.now);
        self.dirty = true;
    }

    /// Whether a frame is due now for an animation or timer.
    pub fn frame_due(&self) -> bool {
        self.scheduler.due(self.now)
    }

    /// Lays out and paints `root` at `scale` (device pixels per logical pixel) into a new pixmap.
    pub fn render(&mut self, root: Element<S>, logical: (f32, f32), scale: f32, background: Color) -> Pixmap {
        let mut pixmap = Pixmap::new((logical.0 * scale).ceil() as u32, (logical.1 * scale).ceil() as u32);
        pixmap.fill(background);
        self.draw(&mut Canvas::new(&mut pixmap), root, logical, scale);
        pixmap
    }

    /// Like `render`, recording the frame for the GPU renderer instead of drawing it.
    pub fn render_scene(&mut self, root: Element<S>, logical: (f32, f32), scale: f32, background: Color) -> Scene {
        let mut scene = Scene::new((logical.0 * scale).ceil() as u32, (logical.1 * scale).ceil() as u32);
        let mut canvas = Canvas::record(&mut scene);
        canvas.clear(background);
        self.draw(&mut canvas, root, logical, scale);
        scene
    }

    fn memory(&self) -> Memory<'_> {
        Memory {
            now: self.now,
            flags: &self.flags,
            scroll: &self.scroll,
            frames: &self.frames,
            hovered: self.hovered.as_deref(),
            focused: self.focused.as_deref(),
            viewport: self.viewport.height,
            culled: &self.culled,
        }
    }

    /// Moves scroll animations and flings forward to `now`.
    fn tick(&mut self) {
        let dt = ((self.now - self.last_tick) as f32).clamp(0.0, 0.1);
        self.last_tick = self.now;
        let mut moving = false;
        for s in self.scroll.values_mut() {
            if s.kinetic.moving() {
                s.offset += s.kinetic.step(dt);
                if s.offset < 0.0 || s.offset > s.max {
                    s.offset = s.offset.clamp(0.0, s.max);
                    s.kinetic.velocity = 0.0;
                }
                s.target = s.offset;
                moving |= s.kinetic.moving();
            } else if (s.target - s.offset).abs() > 0.5 {
                s.offset += (s.target - s.offset) * (1.0 - (-dt * 18.0).exp());
                moving = true;
            } else {
                s.offset = s.target;
            }
        }
        if moving {
            self.scheduler.frame(self.now);
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, root: Element<S>, logical: (f32, f32), scale: f32) {
        self.scheduler.clear();
        self.tick();
        let mut layout = Layout::new();
        let mut flat: Vec<Flat<S>> = Vec::new();
        let root_id = self.build(&mut layout, &mut flat, root);
        layout.compute(root_id, size(logical.0, logical.1));
        canvas.transform(crate::geometry::Transform::scale(scale, scale));
        self.hits.clear();
        self.seen.clear();
        self.caret = None;
        let previous = std::mem::replace(&mut self.tree, Tree::new(logical.0, logical.1, &self.title));
        let viewport = rect(0.0, 0.0, logical.0, logical.1);
        self.viewport = viewport;
        self.paint(canvas, &layout, &flat, root_id, point(0.0, 0.0), viewport, 1.0, 0, false);
        // Layers in the order they were met, each above the last; layers inside them paint in place.
        let mut i = 0;
        while i < self.deferred.len() {
            let (id, offset, opacity, parent) = self.deferred[i];
            self.paint(canvas, &layout, &flat, id, offset, viewport, opacity, parent, true);
            i += 1;
        }
        self.deferred.clear();
        self.paint_tooltip(canvas, viewport);
        let seen = &self.seen;
        self.implicit.retain(|k, _| seen.contains(k));
        if self.focused.as_ref().is_some_and(|f| !self.hits.iter().any(|h| &h.key == f)) {
            self.focused = None;
        }
        self.tree_changed |= previous != self.tree;
        let frames = &self.frames;
        self.dirty =
            self.culled.borrow_mut().drain(..).fold(false, |stale, (key, shown)| {
                stale | frames.get(&key).is_some_and(|f| near(*f, logical.1) != shown)
            });
    }

    fn build(&mut self, layout: &mut Layout, flat: &mut Vec<Flat<S>>, element: Element<S>) -> NodeId {
        match element {
            Element::Div(d) => {
                let children: Vec<NodeId> = d.children.into_iter().map(|c| self.build(layout, flat, c)).collect();
                let id = layout.add(d.style, children);
                grow_to(flat, id);
                let reachable = d.on_click.is_some()
                    || d.on_hover.is_some()
                    || d.on_drag.is_some()
                    || d.on_key.is_some()
                    || d.on_pinch.is_some()
                    || d.on_value.is_some()
                    || d.flag.is_some()
                    || d.tooltip.is_some()
                    || d.modal
                    || d.look.hover_background.is_some();
                let key = d.key.or_else(|| reachable.then(|| format!("~{id}")));
                flat[id] = Flat::Div(Box::new(FlatDiv {
                    key,
                    look: d.look,
                    on_click: d.on_click,
                    on_hover: d.on_hover,
                    on_drag: d.on_drag,
                    on_key: d.on_key,
                    on_pinch: d.on_pinch,
                    on_value: d.on_value,
                    flag: d.flag,
                    semantics: d.semantics,
                    tooltip: d.tooltip,
                    modal: d.modal,
                    focusable: d.focusable,
                }));
                id
            }
            Element::Text(t) => {
                let face = self.face(&t);
                let font = if t.letter_spacing != 0.0 { face.tracked(t.letter_spacing / t.size) } else { face.clone() };
                let (content, sz) = (t.content.clone(), t.size);
                let (nowrap, mult) = (t.nowrap, t.line_height);
                let id = layout.leaf(
                    t.style,
                    Box::new(move |width| {
                        let lines = match width {
                            Some(w) if w > 0.0 && !nowrap => font.wrap(&content, sz, w),
                            _ => content.split('\n').map(str::to_string).collect(),
                        };
                        let widest = lines.iter().map(|l| font.measure(l, sz)).fold(0.0, f32::max);
                        size(widest.ceil(), lines.len() as f32 * text_line_height(&font, sz, mult))
                    }),
                );
                grow_to(flat, id);
                flat[id] = Flat::Text(t);
                id
            }
            Element::Image(p, style) => {
                let id = layout.add(style, Vec::new());
                grow_to(flat, id);
                flat[id] = Flat::Image(p);
                id
            }
            Element::Icon(i) => {
                let id = layout.add(i.style, Vec::new());
                grow_to(flat, id);
                flat[id] = Flat::Icon(i);
                id
            }
            Element::Input(i) => {
                let font = self.font.clone();
                let sz = i.size;
                let mut style = i.style;
                style.padding = Edges::xy(8.0, 6.0);
                let id = layout.leaf(style, Box::new(move |_| size(120.0, line_height(&font, sz))));
                grow_to(flat, id);
                flat[id] = Flat::Input(i);
                id
            }
            Element::Lazy(f) => {
                let element = f(&self.memory());
                self.build(layout, flat, element)
            }
        }
    }

    /// Adds an accessibility node under `parent`; returns its index.
    fn node(
        &mut self,
        parent: usize,
        key: Option<&str>,
        role: Role,
        semantics: &Semantics,
        bounds: Rect,
        focusable: bool,
    ) -> usize {
        let id = key.map_or_else(|| a11y::positional_id(self.tree.nodes.len()), a11y::key_id);
        let focused = key.is_some() && key == self.focused.as_deref();
        let name = semantics.label.clone().unwrap_or_default();
        self.tree.push(
            parent,
            a11y::Node {
                id,
                parent: None,
                children: Vec::new(),
                role,
                name,
                semantics: semantics.clone(),
                focusable,
                focused,
                bounds,
            },
        )
    }

    /// Text inside a button-like node names it; elsewhere it is a node of its own.
    fn text_node(&mut self, parent: usize, content: &str, bounds: Rect) {
        let p = &mut self.tree.nodes[parent];
        let named_by_content = matches!(
            p.role,
            Role::Button
                | Role::CheckBox
                | Role::Switch
                | Role::RadioButton
                | Role::Tab
                | Role::MenuItem
                | Role::ListItem
                | Role::Tooltip
                | Role::ComboBox
        );
        if named_by_content && p.semantics.label.is_none() {
            if !p.name.is_empty() {
                p.name.push(' ');
            }
            p.name.push_str(content);
        } else {
            let semantics = Semantics { label: Some(content.into()), ..Semantics::default() };
            self.node(parent, None, Role::Text, &semantics, bounds, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        canvas: &mut Canvas,
        layout: &Layout,
        flat: &[Flat<S>],
        id: NodeId,
        offset: Point,
        clip: Rect,
        opacity: f32,
        parent: usize,
        in_layer: bool,
    ) {
        let laid = layout.frame(id);
        let frame = laid.translate(offset);
        if frame.intersect(&clip).is_empty() && !matches!(flat[id], Flat::Div(_)) {
            return;
        }
        match &flat[id] {
            Flat::Div(d) => {
                if d.look.layer && !in_layer {
                    self.deferred.push((id, offset, opacity, parent));
                    return;
                }
                let look = &d.look;
                let key = d.key.as_ref();
                let mut opacity = opacity * look.opacity;
                let mut frame = frame;
                let mut background = look.background.clone();
                let mut shift = point(0.0, 0.0);
                if let (Some(key), Some(t)) = (key, look.transition) {
                    let now = self.now;
                    let solid = match &look.background {
                        Some(Paint::Solid(c)) => Some(*c),
                        _ => None,
                    };
                    let anim = self.implicit.entry(key.clone()).or_insert_with(|| {
                        let mut a = Implicit {
                            frame: Animated::new(laid, t),
                            opacity: Animated::new(look.opacity, t),
                            background: Animated::new(solid.unwrap_or(Color::TRANSPARENT), t),
                        };
                        if look.appear {
                            a.opacity.snap(0.0);
                        }
                        a
                    });
                    anim.frame.set(laid, now);
                    anim.opacity.set(look.opacity, now);
                    let shown = anim.frame.value(now);
                    shift = point(shown.x - laid.x, shown.y - laid.y);
                    frame = shown.translate(offset);
                    opacity = opacity / look.opacity.max(1e-3) * anim.opacity.value(now);
                    if let Some(c) = solid {
                        anim.background.set(c, now);
                        background = Some(Paint::Solid(anim.background.value(now)));
                    }
                    if anim.frame.running(now) || anim.opacity.running(now) || anim.background.running(now) {
                        self.scheduler.frame(now);
                    }
                    self.seen.insert(key.clone());
                }
                let hovered = key.is_some() && key == self.hovered.as_ref();
                let pressed = key.is_some() && key == self.pressed.as_ref();
                let focused = key.is_some() && key == self.focused.as_ref();
                if let Some((blur, color)) = look.shadow {
                    canvas.save();
                    canvas.clip(clip);
                    canvas.shadow(frame, look.radius, blur, color.with_alpha(opacity));
                    canvas.restore();
                }
                let gradient =
                    look.gradient.as_ref().map(|(angle, stops)| linear_gradient(frame, *angle, stops, opacity));
                let paint = if pressed {
                    look.press_background.as_ref().or(look.hover_background.as_ref())
                } else if hovered {
                    look.hover_background.as_ref()
                } else {
                    None
                }
                .or(gradient.as_ref())
                .or(background.as_ref());
                canvas.save();
                canvas.clip(clip);
                if let Some(paint) = paint {
                    canvas.fill_rounded_rect(frame, look.radius, &faded(paint, opacity));
                }
                let border = if focused { look.focus_border.or(look.border) } else { look.border };
                if let Some((width, color)) = border {
                    let inner = frame.inset(Edges::all(width / 2.0));
                    canvas.stroke_path(
                        &crate::path::Path::rounded_rect(inner, (look.radius - width / 2.0).max(0.0)),
                        width,
                        &Paint::Solid(color.with_alpha(opacity)),
                    );
                }
                if let Some(([top, right, bottom, left], color)) = look.sides {
                    let edge = Paint::Solid(color.with_alpha(opacity));
                    canvas.fill_rounded_rect(rect(frame.x, frame.y, frame.width, top), 0.0, &edge);
                    canvas.fill_rounded_rect(
                        rect(frame.x, frame.y + frame.height - bottom, frame.width, bottom),
                        0.0,
                        &edge,
                    );
                    canvas.fill_rounded_rect(rect(frame.x, frame.y, left, frame.height), 0.0, &edge);
                    canvas.fill_rounded_rect(
                        rect(frame.x + frame.width - right, frame.y, right, frame.height),
                        0.0,
                        &edge,
                    );
                }
                if focused && self.focus_visible && look.focus_border.is_none() {
                    let ring = frame.inset(Edges::all(-2.5));
                    canvas.stroke_path(
                        &crate::path::Path::rounded_rect(ring, look.radius + 2.5),
                        2.0,
                        &Paint::Solid(FOCUS.with_alpha(opacity)),
                    );
                }
                canvas.restore();
                let inner_clip = if look.clip { clip.intersect(&frame) } else { clip };
                let mut scroll_by = 0.0;
                if look.scroll
                    && let Some(key) = key
                {
                    let content_height =
                        layout.nodes[id].children.iter().map(|c| layout.frame(*c).bottom()).fold(0.0, f32::max)
                            - layout.frame(id).y
                            + layout.nodes[id].style.padding.bottom;
                    let max = (content_height - frame.height).max(0.0);
                    let s = self.scroll.entry(key.clone()).or_default();
                    s.max = max;
                    s.offset = s.offset.clamp(0.0, max);
                    s.target = s.target.clamp(0.0, max);
                    scroll_by = s.offset;
                    if max > 0.0 {
                        // A thin thumb on the right edge.
                        let track = frame.height - 4.0;
                        let thumb = (track * frame.height / content_height).max(24.0);
                        let y = frame.y + 2.0 + (track - thumb) * scroll_by / max;
                        canvas.save();
                        canvas.clip(inner_clip);
                        canvas.fill_rounded_rect(
                            rect(frame.right() - 6.0, y, 4.0, thumb),
                            2.0,
                            &Paint::Solid(Color::rgba(0.0, 0.0, 0.0, 0.25 * opacity)),
                        );
                        canvas.restore();
                    }
                }
                let focusable = d.focusable || d.on_click.is_some() || d.on_key.is_some() || d.flag.is_some();
                if let Some(key) = key {
                    self.frames.insert(key.clone(), frame);
                    self.hits.push(Hit {
                        key: key.clone(),
                        frame,
                        clip: inner_clip,
                        on_click: d.on_click.clone(),
                        on_hover: d.on_hover.clone(),
                        on_drag: d.on_drag.clone(),
                        on_key: d.on_key.clone(),
                        on_pinch: d.on_pinch.clone(),
                        on_value: d.on_value.clone(),
                        input: None,
                        scroll: look.scroll,
                        flag: d.flag.clone(),
                        focusable,
                        modal: d.modal,
                        tooltip: d.tooltip.clone(),
                    });
                }
                let role = d.semantics.role.or_else(|| {
                    if key.is_some() && (d.on_click.is_some() || d.flag.is_some()) {
                        Some(Role::Button)
                    } else if look.scroll {
                        Some(Role::ScrollArea)
                    } else {
                        None
                    }
                });
                let node = match role {
                    Some(role) => self.node(
                        parent,
                        key.map(|k| k.as_str()),
                        role,
                        &d.semantics,
                        frame,
                        focusable && key.is_some(),
                    ),
                    None => parent,
                };
                for &child in &layout.nodes[id].children {
                    self.paint(
                        canvas,
                        layout,
                        flat,
                        child,
                        point(offset.x + shift.x, offset.y + shift.y - scroll_by),
                        inner_clip,
                        opacity,
                        node,
                        in_layer,
                    );
                }
            }
            Flat::Text(t) => {
                canvas.save();
                canvas.clip(clip);
                let content = frame.inset(layout.nodes[id].style.padding);
                let tracked;
                let font = if t.letter_spacing != 0.0 {
                    tracked = self.face(t).tracked(t.letter_spacing / t.size);
                    &tracked
                } else {
                    self.face(t)
                };
                let lh = text_line_height(font, t.size, t.line_height);
                let ascent = font.ascender() as f32 * t.size / font.units_per_em() as f32;
                let descent = font.descender() as f32 * t.size / font.units_per_em() as f32;
                let lines: Vec<String> = if t.nowrap {
                    t.content.split('\n').map(str::to_string).collect()
                } else {
                    font.wrap(&t.content, t.size, content.width.max(1.0) + 0.5)
                };
                let lines: Vec<String> = if t.ellipsis {
                    lines.iter().map(|l| ellipsize(font, l, t.size, content.width)).collect()
                } else {
                    lines
                };
                for (i, line) in lines.iter().enumerate() {
                    let slack = (content.width - font.measure(line, t.size)).max(0.0);
                    let x = content.x + slack * t.align;
                    canvas.draw_text_slanted(
                        font,
                        t.size,
                        point(x, content.y + i as f32 * lh + ascent + (lh - (ascent - descent)) / 2.0),
                        &text::display(line),
                        t.color.with_alpha(opacity),
                        if t.italic { 0.2126 } else { 0.0 },
                    );
                }
                canvas.restore();
                let content = t.content.clone();
                self.text_node(parent, &content, frame);
            }
            Flat::Image(p) => {
                canvas.save();
                canvas.clip(clip);
                canvas.draw_image(p, frame);
                canvas.restore();
                self.node(parent, None, Role::Image, &Semantics::default(), frame, false);
            }
            Flat::Input(i) => self.paint_input(canvas, i, frame, clip, opacity, parent),
            Flat::Icon(i) => {
                canvas.save();
                canvas.clip(clip);
                let k = frame.width.min(frame.height) / i.viewbox;
                canvas.transform(
                    crate::geometry::Transform::scale(k, k)
                        .then(&crate::geometry::Transform::translate(frame.x, frame.y)),
                );
                let paint = Paint::Solid(i.color.with_alpha(opacity));
                if i.stroke > 0.0 {
                    canvas.stroke_path(&i.path, i.stroke, &paint);
                } else {
                    canvas.fill_path(&i.path, &paint);
                }
                canvas.restore();
            }
            Flat::Empty => {}
        }
    }

    /// One line of a field in display order, with the x of each visual char.
    fn line_layout(&self, chars: &[char], size: f32) -> (text::Visual, Vec<f32>) {
        let v = text::visual(chars);
        let offsets = self.font.offsets(&v.string(), size);
        (v, offsets)
    }

    fn field_lines(&self, chars: &[char], size: f32, width: f32, multiline: bool) -> Vec<Range<usize>> {
        if multiline {
            text::wrap(&self.font, chars, size, width.max(1.0))
        } else {
            std::iter::once(0..chars.len()).collect()
        }
    }

    /// The line holding `caret` (the later one when it sits on a wrap).
    fn line_of(lines: &[Range<usize>], caret: usize) -> usize {
        lines
            .iter()
            .position(|l| caret >= l.start && caret < l.end.max(l.start + 1) && !(caret == l.end && l.end > l.start))
            .or_else(|| lines.iter().rposition(|l| caret >= l.start && caret <= l.end))
            .unwrap_or(0)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_input(&mut self, canvas: &mut Canvas, i: &Input<S>, frame: Rect, clip: Rect, opacity: f32, parent: usize) {
        let focused = self.focused.as_deref() == Some(&i.key);
        let look = i.look;
        canvas.save();
        canvas.clip(clip);
        if let Some(bg) = look.background {
            canvas.fill_rounded_rect(frame, look.radius, &Paint::Solid(bg.with_alpha(opacity)));
        }
        if let Some(border) = if focused { look.focus.or(look.border) } else { look.border } {
            let width = if focused && look.focus.is_some() { 2.0 } else { 1.0 };
            canvas.stroke_path(
                &crate::path::Path::rounded_rect(frame.inset(Edges::all(0.5)), look.radius),
                width,
                &Paint::Solid(border.with_alpha(opacity)),
            );
        }
        let content = frame.inset(Edges::xy(8.0, 6.0));
        canvas.clip(content);
        let lh = line_height(&self.font, i.size);
        let ascent = self.font.ascender() as f32 * i.size / self.font.units_per_em() as f32;
        let chars: Vec<char> = i.value.chars().collect();
        let mut edit = self.edits.get(&i.key).cloned().unwrap_or_else(|| Edit {
            caret: chars.len(),
            anchor: chars.len(),
            ..Edit::default()
        });
        edit.caret = edit.caret.min(chars.len());
        edit.anchor = edit.anchor.min(chars.len());
        // What is shown: the value with the composition (if any) at the caret.
        let mut shown = chars.clone();
        let composing = focused && !edit.preedit.is_empty();
        let pre_len = edit.preedit.chars().count();
        if composing {
            shown.splice(edit.caret..edit.caret, edit.preedit.chars());
        }
        let caret_shown = if composing { edit.caret + edit.preedit_cursor.min(pre_len) } else { edit.caret };
        let lines = self.field_lines(&shown, i.size, content.width, i.multiline);
        let caret_line = Self::line_of(&lines, caret_shown);
        let (cv, coffsets) = self.line_layout(&shown[lines[caret_line].clone()], i.size);
        let caret_x = text::caret_x(&cv, &coffsets, caret_shown - lines[caret_line].start);
        // Keep the caret in view.
        if focused {
            if i.multiline {
                let y = caret_line as f32 * lh;
                if y < edit.scroll.y {
                    edit.scroll.y = y;
                } else if y + lh > edit.scroll.y + content.height {
                    edit.scroll.y = y + lh - content.height;
                }
                edit.scroll.y = edit.scroll.y.clamp(0.0, (lines.len() as f32 * lh - content.height).max(0.0));
            } else {
                if caret_x < edit.scroll.x {
                    edit.scroll.x = caret_x;
                } else if caret_x > edit.scroll.x + content.width - 2.0 {
                    edit.scroll.x = caret_x - content.width + 2.0;
                }
                edit.scroll.x =
                    edit.scroll.x.clamp(0.0, (coffsets.last().copied().unwrap_or(0.0) - content.width + 2.0).max(0.0));
            }
        }
        let origin = point(content.x - edit.scroll.x, content.y - edit.scroll.y);
        if i.value.is_empty() && !composing {
            canvas.draw_text(
                &self.font,
                i.size,
                point(origin.x, origin.y + ascent),
                &i.placeholder,
                look.placeholder.with_alpha(opacity),
            );
        }
        let (lo, hi) = (edit.caret.min(edit.anchor), edit.caret.max(edit.anchor));
        for (n, line) in lines.iter().enumerate() {
            let top = origin.y + n as f32 * lh;
            if top + lh < content.y || top > content.bottom() {
                continue;
            }
            let (v, offsets) = self.line_layout(&shown[line.clone()], i.size);
            for (j, &l) in v.logical.iter().enumerate() {
                let index = line.start + l;
                let x = origin.x + offsets[j];
                let w = offsets[j + 1] - offsets[j];
                // Selection in value positions; the composition shifts later chars.
                let value_index = if composing && index >= edit.caret {
                    index.checked_sub(pre_len).filter(|&k| k >= edit.caret)
                } else {
                    Some(index)
                };
                if focused && lo < hi && value_index.is_some_and(|k| k >= lo && k < hi) {
                    canvas.fill_rect(rect(x, top, w, lh), &Paint::Solid(SELECTION));
                }
                if composing && index >= edit.caret && index < edit.caret + pre_len {
                    canvas.fill_rect(rect(x, top + lh - 2.0, w, 1.0), &Paint::Solid(look.text));
                }
            }
            canvas.draw_text(
                &self.font,
                i.size,
                point(origin.x, top + ascent),
                &v.string(),
                look.text.with_alpha(opacity),
            );
        }
        if focused {
            let caret = rect(origin.x + caret_x, origin.y + caret_line as f32 * lh, 1.5, lh);
            self.caret = Some(caret);
            // The caret blinks half a second on, half off, and stays on while typing.
            let phase = ((self.now - self.blink_epoch) * 2.0).floor();
            if phase as i64 % 2 == 0 || composing {
                canvas.fill_rect(caret, &Paint::Solid(look.text));
            }
            self.scheduler.at(self.blink_epoch + (phase + 1.0) / 2.0);
        }
        canvas.restore();
        let value_lines = if composing { self.field_lines(&chars, i.size, content.width, i.multiline) } else { lines };
        let scroll = edit.scroll;
        self.edits.insert(i.key.clone(), edit);
        self.frames.insert(i.key.clone(), frame);
        self.hits.push(Hit {
            key: i.key.clone(),
            frame,
            clip,
            on_click: None,
            on_hover: None,
            on_drag: None,
            on_key: None,
            on_pinch: None,
            on_value: None,
            input: Some(InputHit {
                value: i.value.clone(),
                on_change: i.on_change.clone(),
                on_submit: i.on_submit.clone(),
                multiline: i.multiline,
                size: i.size,
                content,
                lines: value_lines,
                line_height: lh,
                scroll,
            }),
            scroll: false,
            flag: None,
            focusable: true,
            modal: false,
            tooltip: None,
        });
        let semantics = Semantics {
            label: (!i.placeholder.is_empty()).then(|| i.placeholder.clone()),
            value: Some(i.value.clone()),
            ..Semantics::default()
        };
        self.node(
            parent,
            Some(&i.key),
            if i.multiline { Role::TextArea } else { Role::TextField },
            &semantics,
            frame,
            true,
        );
    }

    fn paint_tooltip(&mut self, canvas: &mut Canvas, viewport: Rect) {
        let Some(tip) = self
            .hovered
            .as_ref()
            .and_then(|k| self.hits.iter().rev().find(|h| &h.key == k))
            .and_then(|h| h.tooltip.clone())
        else {
            return;
        };
        if self.drag.is_some() || self.pressed.is_some() {
            return;
        }
        let due = self.hover_since + 0.5;
        if self.now < due {
            self.scheduler.at(due);
            return;
        }
        let size = 12.0;
        let lh = line_height(&self.font, size);
        let w = self.font.measure(&tip, size) + 16.0;
        let h = lh + 8.0;
        let x = (self.mouse.x + 12.0).min(viewport.right() - w - 4.0).max(4.0);
        let mut y = self.mouse.y + 20.0;
        if y + h > viewport.bottom() - 4.0 {
            y = self.mouse.y - h - 8.0;
        }
        let r = rect(x, y, w, h);
        canvas.save();
        canvas.shadow(r, 4.0, 6.0, Color::rgba(0.0, 0.0, 0.0, 0.2));
        canvas.fill_rounded_rect(r, 4.0, &Paint::Solid(T.inverse));
        let ascent = self.font.ascender() as f32 * size / self.font.units_per_em() as f32;
        canvas.draw_text(&self.font, size, point(x + 8.0, y + 4.0 + ascent), &text::display(&tip), T.background);
        canvas.restore();
        let semantics = Semantics { label: Some(tip), ..Semantics::default() };
        self.node(0, None, Role::Tooltip, &semantics, r, false);
    }

    /// The topmost interactive box under `p`.
    fn hit_index(&self, p: Point) -> Option<usize> {
        self.hits.iter().rposition(|h| h.under(p) && h.interactive())
    }

    fn index_of(&self, key: &str) -> Option<usize> {
        self.hits.iter().rposition(|h| h.key == key)
    }

    /// Clicks the hit at `index`: its handler, then its flag.
    fn activate(&mut self, state: &mut S, index: usize) {
        let (on_click, flag) = (self.hits[index].on_click.clone(), self.hits[index].flag.clone());
        if let Some(f) = on_click {
            f(state);
        }
        if let Some((key, set)) = flag {
            let on = set.unwrap_or(!self.flags.contains(&key));
            self.set_flag_value(&key, on);
        }
        self.dirty = true;
    }

    fn set_flag_value(&mut self, key: &str, on: bool) {
        self.flag_order.retain(|k| k != key);
        if on {
            self.flags.insert(key.to_string());
            self.flag_order.push(key.to_string());
        } else {
            self.flags.remove(key);
        }
    }

    fn focus(&mut self, key: Option<String>, visible: bool) {
        if key != self.focused {
            self.focused = key;
            self.blink_epoch = self.now;
            self.dirty = true;
        }
        self.focus_visible = visible;
    }

    /// The next (or previous) focusable box in paint order, kept inside the topmost modal while one shows.
    fn traverse(&mut self, back: bool) {
        let floor = self.hits.iter().rposition(|h| h.modal).unwrap_or(0);
        let order: Vec<usize> =
            (floor..self.hits.len()).filter(|&i| self.hits[i].focusable && !self.hits[i].modal).collect();
        if order.is_empty() {
            return;
        }
        let current = self.focused.as_ref().and_then(|f| order.iter().position(|&i| &self.hits[i].key == f));
        let next = match (current, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(c), false) => (c + 1) % order.len(),
            (Some(c), true) => (c + order.len() - 1) % order.len(),
        };
        let key = self.hits[order[next]].key.clone();
        if let Some(e) = self.edits.get_mut(&key) {
            // Tabbing into a field selects its text, as browsers do.
            e.anchor = 0;
            e.caret = usize::MAX;
        }
        self.focus(Some(key), true);
    }

    fn focused_input(&self) -> Option<(String, InputHit<S>)> {
        let key = self.focused.clone()?;
        let input = self.hits.iter().find(|h| h.key == key)?.input.clone()?;
        Some((key, input))
    }

    /// The caret index in a field nearest to the window point `p`.
    fn index_at(&self, hit: &InputHit<S>, p: Point) -> usize {
        let chars: Vec<char> = hit.value.chars().collect();
        let y = p.y - hit.content.y + hit.scroll.y;
        let n = ((y / hit.line_height).floor().max(0.0) as usize).min(hit.lines.len().saturating_sub(1));
        let Some(line) = hit.lines.get(n) else { return 0 };
        let (v, offsets) = self.line_layout(&chars[line.clone()], hit.size);
        line.start + text::hit(&v, &offsets, p.x - hit.content.x + hit.scroll.x)
    }

    fn caret_x_at(&self, chars: &[char], line: &Range<usize>, caret: usize, size: f32) -> f32 {
        let (v, offsets) = self.line_layout(&chars[line.clone()], size);
        text::caret_x(&v, &offsets, caret - line.start)
    }

    fn line_index_at_x(&self, chars: &[char], line: &Range<usize>, x: f32, size: f32) -> usize {
        let (v, offsets) = self.line_layout(&chars[line.clone()], size);
        (line.start + text::hit(&v, &offsets, x)).min(line.end)
    }

    /// Replaces the selection in the focused field with `typed`.
    fn insert(&mut self, state: &mut S, typed: &str) {
        let Some((key, hit)) = self.focused_input() else { return };
        let mut chars: Vec<char> = hit.value.chars().collect();
        let e = self.edits.entry(key).or_default();
        let (lo, hi) = (e.caret.min(e.anchor).min(chars.len()), e.caret.max(e.anchor).min(chars.len()));
        let typed: Vec<char> = typed.chars().filter(|&c| !c.is_control() || (c == '\n' && hit.multiline)).collect();
        chars.splice(lo..hi, typed.iter().copied());
        e.caret = lo + typed.len();
        e.anchor = e.caret;
        e.goal_x = None;
        e.preedit.clear();
        self.blink_epoch = self.now;
        (hit.on_change)(state, chars.into_iter().collect());
        self.dirty = true;
    }

    fn selected_text(&self) -> Option<String> {
        let (key, hit) = self.focused_input()?;
        let e = self.edits.get(&key)?;
        let chars: Vec<char> = hit.value.chars().collect();
        let (lo, hi) = (e.caret.min(e.anchor).min(chars.len()), e.caret.max(e.anchor).min(chars.len()));
        (lo < hi).then(|| chars[lo..hi].iter().collect())
    }

    /// Editing keys in the focused field; false when the key is not an editing key.
    fn edit_key(&mut self, state: &mut S, k: Key) -> bool {
        let Some((key, hit)) = self.focused_input() else { return false };
        let chars: Vec<char> = hit.value.chars().collect();
        let len = chars.len();
        let mut e = self.edits.get(&key).cloned().unwrap_or_default();
        e.caret = e.caret.min(len);
        e.anchor = e.anchor.min(len);
        let (lo, hi) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
        let (cmd, shift, word) = (self.mods.command(), self.mods.shift, self.mods.ctrl || self.mods.alt);
        let line = Self::line_of(&hit.lines, e.caret);
        let current = hit.lines.get(line).cloned().unwrap_or(0..len);
        let mut moved = None;
        let mut deleted = None;
        let mut keep_goal = false;
        match k {
            Key::Left => {
                moved = Some(if !shift && lo != hi {
                    lo
                } else if word {
                    text::word_left(&chars, e.caret)
                } else {
                    e.caret.saturating_sub(1)
                })
            }
            Key::Right => {
                moved = Some(if !shift && lo != hi {
                    hi
                } else if word {
                    text::word_right(&chars, e.caret)
                } else {
                    (e.caret + 1).min(len)
                })
            }
            Key::Home => moved = Some(if cmd { 0 } else { current.start }),
            Key::End => moved = Some(if cmd { len } else { current.end }),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if hit.multiline => {
                let step = match k {
                    Key::PageUp | Key::PageDown => ((hit.content.height / hit.line_height).floor() as usize).max(1),
                    _ => 1,
                };
                let x = e.goal_x.unwrap_or_else(|| self.caret_x_at(&chars, &current, e.caret, hit.size));
                let target = if matches!(k, Key::Up | Key::PageUp) {
                    line.checked_sub(step)
                } else {
                    Some(line + step).filter(|&l| l < hit.lines.len())
                };
                moved = Some(match target {
                    Some(t) => self.line_index_at_x(&chars, &hit.lines[t], x, hit.size),
                    None if matches!(k, Key::Up | Key::PageUp) => 0,
                    None => len,
                });
                e.goal_x = Some(x);
                keep_goal = true;
            }
            Key::Up | Key::PageUp => moved = Some(0),
            Key::Down | Key::PageDown => moved = Some(len),
            Key::Backspace => {
                deleted = Some(if lo != hi {
                    lo..hi
                } else if word {
                    text::word_left(&chars, e.caret)..e.caret
                } else {
                    e.caret.saturating_sub(1)..e.caret
                })
            }
            Key::Delete => {
                deleted = Some(if lo != hi {
                    lo..hi
                } else if word {
                    e.caret..text::word_right(&chars, e.caret)
                } else {
                    e.caret..(e.caret + 1).min(len)
                })
            }
            Key::Enter if hit.multiline && !cmd => {
                self.insert(state, "\n");
                return true;
            }
            Key::Enter => {
                if let Some(f) = hit.on_submit.clone() {
                    f(state, hit.value.clone());
                }
            }
            Key::Escape => {
                self.focus(None, false);
                return true;
            }
            Key::Char('a') if cmd => {
                e.anchor = 0;
                e.caret = len;
            }
            Key::Char('c') if cmd => {
                if let Some(t) = self.selected_text() {
                    self.requests.push(Request::Copy(t));
                }
            }
            Key::Char('x') if cmd => {
                if let Some(t) = self.selected_text() {
                    self.requests.push(Request::Copy(t));
                    deleted = Some(lo..hi);
                }
            }
            Key::Char('v') if cmd => self.requests.push(Request::Paste),
            _ => return false,
        }
        if let Some(to) = moved {
            e.caret = to;
            if !shift {
                e.anchor = to;
            }
        }
        if !keep_goal {
            e.goal_x = None;
        }
        self.blink_epoch = self.now;
        if let Some(range) = deleted.filter(|r| r.start < r.end) {
            let mut chars = chars;
            chars.drain(range.clone());
            e.caret = range.start;
            e.anchor = range.start;
            self.edits.insert(key, e);
            (hit.on_change)(state, chars.into_iter().collect());
        } else {
            self.edits.insert(key, e);
        }
        self.dirty = true;
        true
    }

    fn drag_event(&mut self, state: &mut S, phase: Phase, p: Point) {
        let Some(d) = self.drag.as_ref() else { return };
        let (key, start, delta) = (d.key.clone(), d.start, p - d.last);
        let index = self.index_of(&key);
        let frame = index.map_or(d.frame, |i| self.hits[i].frame);
        if let Some(d) = self.drag.as_mut() {
            d.last = p;
            d.frame = frame;
        }
        let event = Drag {
            phase,
            position: point(p.x - frame.x, p.y - frame.y),
            start: point(start.x - frame.x, start.y - frame.y),
            delta,
            frame,
            velocity: self.velocity.velocity(),
        };
        if let Some(f) = index.and_then(|i| self.hits[i].on_drag.clone()) {
            f(state, &event);
        }
        self.dirty = true;
    }

    fn pinch(&mut self, state: &mut S, center: Point, factor: f32) -> bool {
        let Some(f) =
            self.hits.iter().rev().find(|h| h.under(center) && h.on_pinch.is_some()).and_then(|h| h.on_pinch.clone())
        else {
            return false;
        };
        f(state, factor, center);
        self.dirty = true;
        true
    }

    /// Routes one input event to the handlers; returns true when the state may have changed.
    pub fn event(&mut self, state: &mut S, event: Event) -> bool {
        match event {
            Event::MouseMove(p) => {
                self.mouse = p;
                self.velocity.add(self.now, p);
                if self.drag.is_some() {
                    self.drag_event(state, Phase::Move, p);
                }
                if let Some(key) = self.selecting.clone()
                    && let Some(hit) = self.index_of(&key).and_then(|i| self.hits[i].input.clone())
                {
                    let at = self.index_at(&hit, p);
                    let e = self.edits.entry(key).or_default();
                    if e.caret != at {
                        e.caret = at;
                        self.dirty = true;
                    }
                }
                let now = self.hit_index(p).map(|i| self.hits[i].key.clone());
                if now != self.hovered {
                    if let Some(old) = self.hovered.take()
                        && let Some(f) = self.index_of(&old).and_then(|i| self.hits[i].on_hover.clone())
                    {
                        f(state, false);
                    }
                    if let Some(f) =
                        now.as_ref().and_then(|k| self.index_of(k)).and_then(|i| self.hits[i].on_hover.clone())
                    {
                        f(state, true);
                    }
                    self.hovered = now;
                    self.hover_since = self.now;
                    self.dirty = true;
                }
            }
            Event::MouseDown(p) => {
                self.mouse = p;
                let (t, at, count) = self.last_click;
                let count = if self.now - t < 0.4 && (p - at).length() < 5.0 { count % 3 + 1 } else { 1 };
                self.last_click = (self.now, p, count);
                self.velocity.clear();
                self.velocity.add(self.now, p);
                let target = self.hit_index(p);
                self.pressed = target.map(|i| self.hits[i].key.clone());
                match target {
                    Some(i) if self.hits[i].input.is_some() => {
                        let key = self.hits[i].key.clone();
                        let hit = self.hits[i].input.clone().expect("an input");
                        let at = self.index_at(&hit, p);
                        let chars: Vec<char> = hit.value.chars().collect();
                        let shift = self.mods.shift;
                        self.focus(Some(key.clone()), false);
                        let e = self.edits.entry(key.clone()).or_default();
                        match count {
                            2 => (e.anchor, e.caret) = text::word_at(&chars, at),
                            3 => (e.anchor, e.caret) = (0, chars.len()),
                            _ => {
                                e.caret = at;
                                if !shift {
                                    e.anchor = at;
                                }
                            }
                        }
                        e.goal_x = None;
                        self.selecting = (count == 1).then_some(key);
                    }
                    Some(i) => {
                        let focus = self.hits[i].focusable.then(|| self.hits[i].key.clone());
                        self.focus(focus, false);
                        if self.hits[i].on_drag.is_some() {
                            self.drag = Some(DragState {
                                key: self.hits[i].key.clone(),
                                start: p,
                                last: p,
                                frame: self.hits[i].frame,
                            });
                            self.drag_event(state, Phase::Start, p);
                        }
                    }
                    None => self.focus(None, false),
                }
                self.dirty = true;
            }
            Event::MouseUp(p) => {
                self.mouse = p;
                if self.drag.is_some() {
                    self.drag_event(state, Phase::End, p);
                    self.drag = None;
                }
                self.selecting = None;
                let pressed = self.pressed.take();
                let target = self.hits.iter().rposition(|h| h.under(p) && (h.on_click.is_some() || h.flag.is_some()));
                if let (Some(pressed), Some(i)) = (pressed, target)
                    && self.hits[i].key == pressed
                {
                    self.activate(state, i);
                }
                self.dirty = true;
            }
            Event::Scroll(p, lines) => {
                if self.mods.ctrl && self.pinch(state, p, 1.1f32.powf(-lines)) {
                    return self.dirty;
                }
                if let Some(key) = self.hits.iter().rev().find(|h| h.scroll && h.under(p)).map(|h| h.key.clone()) {
                    let s = self.scroll.entry(key).or_default();
                    s.kinetic.velocity = 0.0;
                    s.target = (s.target + lines * 40.0).clamp(0.0, s.max);
                    self.scheduler.frame(self.now);
                    self.dirty = true;
                }
            }
            Event::Text(typed) => {
                if self.focused_input().is_some() {
                    self.insert(state, &typed);
                } else if typed == " "
                    && let Some(i) = self.focused.clone().and_then(|f| self.index_of(&f))
                {
                    self.activate(state, i);
                }
            }
            Event::Paste(t) => self.insert(state, &t),
            Event::Compose(t, cursor) => {
                if let Some((key, _)) = self.focused_input() {
                    let e = self.edits.entry(key).or_default();
                    e.preedit = t;
                    e.preedit_cursor = cursor;
                    self.dirty = true;
                }
            }
            Event::Modifiers(m) => self.mods = m,
            Event::Key(Key::Tab) => self.traverse(self.mods.shift),
            Event::Key(k) => {
                if self.edit_key(state, k) {
                    return self.dirty;
                }
                let focused = self.focused.clone().and_then(|f| self.index_of(&f));
                if let Some(f) = focused.and_then(|i| self.hits[i].on_key.clone())
                    && f(state, k)
                {
                    self.dirty = true;
                    return true;
                }
                match k {
                    Key::Enter => {
                        if let Some(i) = focused {
                            self.activate(state, i);
                        }
                    }
                    Key::Escape => {
                        if let Some(flag) = self.flag_order.pop() {
                            self.flags.remove(&flag);
                            self.dirty = true;
                        } else if let Some(i) = self.hits.iter().rposition(|h| h.modal) {
                            self.activate(state, i);
                        } else {
                            self.focus(None, false);
                        }
                    }
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                        // Keys no one used scroll the box under the pointer.
                        let lines = match k {
                            Key::Up => -1.0,
                            Key::Down => 1.0,
                            Key::PageUp => -8.0,
                            Key::PageDown => 8.0,
                            Key::Home => -1e6,
                            _ => 1e6,
                        };
                        let p = self.mouse;
                        self.event(state, Event::Scroll(p, lines));
                    }
                    _ => {}
                }
            }
            Event::Touch(id, phase, p) => self.touch(state, id, phase, p),
            Event::Pinch(center, factor) => {
                self.pinch(state, center, factor);
            }
            Event::Action(id, action) => {
                let Some(i) = self.hits.iter().rposition(|h| a11y::key_id(&h.key) == id) else { return false };
                match action {
                    Action::Click => self.activate(state, i),
                    Action::Focus => self.focus(Some(self.hits[i].key.clone()), true),
                    Action::Increment | Action::Decrement => {
                        if let Some(f) = self.hits[i].on_key.clone() {
                            f(state, if action == Action::Increment { Key::Right } else { Key::Left });
                            self.dirty = true;
                        }
                    }
                    Action::SetValue(v) => {
                        let f = self.hits[i]
                            .input
                            .as_ref()
                            .map(|input| input.on_change.clone())
                            .or_else(|| self.hits[i].on_value.clone());
                        if let Some(f) = f {
                            f(state, v);
                            self.dirty = true;
                        }
                    }
                }
            }
            Event::Resize(..) => self.dirty = true,
            // Current limit: no widget takes drops yet; a Rust app sees them in its own window loop (ffi and lwlaf read them
            // from `Native::events`), and a per-widget `on_files` handler waits for a use.
            Event::FileDrop(_) => {}
            // Current limit: widgets take the left button only; a Rust app sees these in its own window loop.
            Event::Focus(false) => self.focus(None, false),
            Event::Button(..) | Event::Scale(_) | Event::Focus(true) => {}
        }
        self.dirty
    }

    /// Fingers: one acts as the mouse until it moves over a scrolling box, which it then drags and flings; two
    /// pinch.
    fn touch(&mut self, state: &mut S, id: u64, phase: Phase, p: Point) {
        match phase {
            Phase::Start => {
                self.touches.insert(id, p);
                if self.touches.len() == 1 {
                    self.touch_down = Some(p);
                    for s in self.scroll.values_mut() {
                        s.kinetic.velocity = 0.0;
                    }
                    self.event(state, Event::MouseMove(p));
                    self.event(state, Event::MouseDown(p));
                } else {
                    // A second finger turns the gesture into a pinch.
                    self.pressed = None;
                    self.drag = None;
                    self.selecting = None;
                    self.pinch_last = None;
                }
            }
            Phase::Move => {
                self.touches.insert(id, p);
                if self.touches.len() >= 2 {
                    let mut it = self.touches.values();
                    let (a, b) = (*it.next().expect("two"), *it.next().expect("two"));
                    let distance = (a - b).length().max(1.0);
                    if let Some(last) = self.pinch_last {
                        self.pinch(state, a.lerp(b, 0.5), distance / last);
                    }
                    self.pinch_last = Some(distance);
                    return;
                }
                self.velocity.add(self.now, p);
                if let Some(ts) = self.touch_scroll.as_mut() {
                    let dy = p.y - ts.last.y;
                    ts.last = p;
                    if let Some(s) = self.scroll.get_mut(&ts.key) {
                        s.offset = (s.offset - dy).clamp(0.0, s.max);
                        s.target = s.offset;
                    }
                    self.dirty = true;
                    return;
                }
                let start = self.touch_down.unwrap_or(p);
                if (p - start).length() > 8.0
                    && self.drag.is_none()
                    && self.selecting.is_none()
                    && let Some(key) =
                        self.hits.iter().rev().find(|h| h.scroll && h.under(start)).map(|h| h.key.clone())
                {
                    self.pressed = None;
                    self.touch_scroll = Some(TouchScroll { key, last: p });
                    return;
                }
                self.event(state, Event::MouseMove(p));
            }
            Phase::End => {
                self.touches.remove(&id);
                if !self.touches.is_empty() {
                    return;
                }
                self.pinch_last = None;
                if let Some(ts) = self.touch_scroll.take() {
                    let v = self.velocity.velocity();
                    if let Some(s) = self.scroll.get_mut(&ts.key) {
                        s.kinetic.velocity = -v.y;
                    }
                    self.scheduler.frame(self.now);
                    self.dirty = true;
                } else {
                    self.event(state, Event::MouseUp(p));
                    // A lifted finger hovers nothing.
                    self.event(state, Event::MouseMove(point(-1.0, -1.0)));
                }
            }
        }
    }
}

struct FlatDiv<S> {
    key: Option<String>,
    look: Look,
    on_click: Option<Handler<S>>,
    on_hover: Option<HoverHandler<S>>,
    on_drag: Option<DragHandler<S>>,
    on_key: Option<KeyHandler<S>>,
    on_pinch: Option<PinchHandler<S>>,
    on_value: Option<TextHandler<S>>,
    flag: Option<(String, Option<bool>)>,
    semantics: Semantics,
    tooltip: Option<String>,
    modal: bool,
    focusable: bool,
}

enum Flat<S> {
    Empty,
    Div(Box<FlatDiv<S>>),
    Text(Text),
    Image(Rc<Pixmap>),
    Input(Input<S>),
    Icon(Icon),
}

fn grow_to<S>(flat: &mut Vec<Flat<S>>, id: NodeId) {
    while flat.len() <= id {
        flat.push(Flat::Empty);
    }
}

pub(crate) fn line_height(font: &Font, size: f32) -> f32 {
    (font.line_height() as f32 * size / font.units_per_em() as f32).ceil()
}

/// The line cut to fit `width` with an ellipsis at its end.
fn ellipsize(font: &Font, line: &str, size: f32, width: f32) -> String {
    if font.measure(line, size) <= width {
        return line.to_string();
    }
    let mut kept: Vec<char> = line.chars().collect();
    while kept.pop().is_some() {
        let candidate: String = kept.iter().collect::<String>() + "\u{2026}";
        if font.measure(&candidate, size) <= width {
            return candidate;
        }
    }
    "\u{2026}".to_string()
}

pub(crate) fn text_line_height(font: &Font, size: f32, multiplier: f32) -> f32 {
    if multiplier < 0.0 {
        -multiplier
    } else if multiplier > 0.0 {
        (line_height(font, size) * multiplier).ceil()
    } else {
        line_height(font, size)
    }
}

pub(crate) fn linear_gradient(frame: Rect, angle: f32, stops: &[(f32, Color)], opacity: f32) -> Paint {
    let (sin, cos) = (angle.to_radians().sin(), angle.to_radians().cos());
    let half = (frame.width * sin.abs() + frame.height * cos.abs()) / 2.0;
    let (cx, cy) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
    Paint::Linear {
        start: point(cx - sin * half, cy + cos * half),
        end: point(cx + sin * half, cy - cos * half),
        stops: stops.iter().map(|&(t, c)| (t, c.with_alpha(c.a * opacity))).collect(),
    }
}

fn faded(paint: &Paint, opacity: f32) -> Paint {
    match paint {
        Paint::Solid(c) => Paint::Solid(c.with_alpha(opacity)),
        Paint::Linear { start, end, stops } => Paint::Linear {
            start: *start,
            end: *end,
            stops: stops.iter().map(|(t, c)| (*t, c.with_alpha(opacity))).collect(),
        },
        Paint::Radial { center, radius, stops } => Paint::Radial {
            center: *center,
            radius: *radius,
            stops: stops.iter().map(|(t, c)| (*t, c.with_alpha(opacity))).collect(),
        },
    }
}

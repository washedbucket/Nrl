//! This file is the retained tree of the Nrl user interface. The page keeps a tree of nodes, the host sends it changes as JSON operations, and the tree turns the result into drawable elements. It contains a small JSON reader and writer, so no external crate is needed.
//!
//!
//! - `Json`: a JSON value, with `write`, `parse`, `as_u64` and `as_str`.
//! - `Parser` and its methods (`ws`, `value`, `word`, `number`, `string`): the JSON parser.
//! - `Node`: one node of the tree.
//! - `Tree`: the tree itself, with `new` and `apply_json` to apply operations.
//! - `op`: applies one operation to the tree.
//! - `element(id)`: returns the drawable element for a node.
//! - `render`: draws the tree with a font, a logical size, a scale and a background colour.
//! - `scroll_target`, `scroll`, `frame`: scroll positions and frame rectangles.
//! - `rgba(v)`: converts a packed 32-bit value to a colour.
//!
//! Widgets and input:
//!
//! The retained tree draws every Smear kind: `div`, `button`, `text`, `icon`, `input`, `textarea`, `image` (PNG files), `checkbox`, `switch`, `radio`, `slider`, `select`, `tabs`, `dialog`, `list` (rows off screen are not laid out) and `deferred` (the same for any block, `height` is the estimate). Widget callbacks push `toggle`, `change`, `select`, `submit` and `dismiss` events into the same queue as pointer events. Raw pointer, wheel and key input is forwarded to the `Ui`, which does the text editing. Desktop, C ABI and WebAssembly all go through this one tree.

use crate::anim::{Curve, Transition};
use crate::font::Font;
use crate::geometry::{Color, Edges, point};
use crate::layout::{Align, Direction, Justify, Length, Style};
use crate::pixmap::Pixmap;
use crate::theme::LIGHT as T;
use crate::ui::{Element, Event, Key, Text, Ui};
use crate::widgets;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) if n.is_finite() => out.push_str(&n.to_string()),
            Json::Num(_) => out.push_str("null"),
            Json::Str(s) => {
                out.push('"');
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            Json::Arr(v) => {
                out.push('[');
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    x.write(out);
                }
                out.push(']');
            }
            Json::Obj(v) => {
                out.push('{');
                for (i, (k, x)) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    Json::Str(k.clone()).write(out);
                    out.push(':');
                    x.write(out);
                }
                out.push('}');
            }
        }
    }

    pub fn parse(text: &str) -> Option<Json> {
        let mut p = Parser { s: text.as_bytes(), i: 0 };
        let v = p.value()?;
        p.ws();
        (p.i == p.s.len()).then_some(v)
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Option<Json> {
        self.ws();
        match *self.s.get(self.i)? {
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value()?);
                    self.ws();
                    match *self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Json::Arr(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Json::Obj(members));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return None;
                    }
                    self.i += 1;
                    members.push((key, self.value()?));
                    self.ws();
                    match *self.s.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Json::Obj(members));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string().map(Json::Str),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'n' => self.word("null", Json::Null),
            _ => self.number(),
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Some(v)
        } else {
            None
        }
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        while self.i < self.s.len() && matches!(self.s[self.i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse::<f64>().ok().map(Json::Num)
    }

    fn string(&mut self) -> Option<String> {
        self.i += 1;
        let mut out = Vec::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
                            self.i += 4;
                            let ch = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(c),
            }
        }
    }
}

#[derive(Default)]
pub struct Node {
    pub kind: String,
    pub props: HashMap<String, Json>,
    pub parent: Option<u64>,
    pub children: Vec<u64>,
    pub listeners: HashSet<String>,
}

type Queue = Vec<(u64, &'static str, Json)>;

#[derive(Default)]
pub struct Tree {
    pub nodes: HashMap<u64, Node>,
    pub commands: Vec<(u64, String, Json)>,
    pub frames: HashMap<u64, [f32; 4]>,
    pub events: Vec<(u64, &'static str, Json)>,
    pub modifiers: u32,
    pub focused: Option<u64>,
    pressed: Option<u64>,
    last_click: Option<(u64, f64)>,
    ui: Option<Ui<Queue>>,
    images: RefCell<HashMap<String, Rc<Pixmap>>>,
    scroll_cmds: Vec<(u64, String, Json)>,
    scroll_seen: HashMap<u64, f32>,
}

impl Tree {
    pub fn new() -> Tree {
        let mut t = Tree::default();
        t.nodes.insert(0, Node { kind: "root".into(), ..Default::default() });
        t
    }

    pub fn apply_json(&mut self, text: &str) -> Result<(), String> {
        let ops = Json::parse(text).ok_or("ops are not JSON")?;
        let Json::Arr(list) = ops else { return Err("ops are not an array".into()) };
        for op in &list {
            self.op(op).ok_or_else(|| format!("bad op: {op:?}"))?;
        }
        Ok(())
    }

    fn op(&mut self, op: &Json) -> Option<()> {
        let Json::Arr(f) = op else { return None };
        let tag = f.first()?.as_str()?;
        let num = |k: usize| f.get(k)?.as_u64();
        match tag {
            "c" => {
                let (id, kind) = (num(1)?, f.get(2)?.as_str()?);
                self.nodes.insert(id, Node { kind: kind.into(), ..Default::default() });
            }
            "s" => {
                let (id, prop) = (num(1)?, f.get(2)?.as_str()?);
                let value = f.get(3)?.clone();
                let node = self.nodes.get_mut(&id)?;
                match value {
                    Json::Null => {
                        node.props.remove(prop);
                    }
                    v => {
                        node.props.insert(prop.into(), v);
                    }
                }
            }
            "i" => {
                let (parent, child, before) = (num(1)?, num(2)?, num(3)?);
                if !self.nodes.contains_key(&parent) || !self.nodes.contains_key(&child) || parent == child {
                    return None;
                }
                self.detach(child);
                let siblings = &mut self.nodes.get_mut(&parent)?.children;
                let at = siblings.iter().position(|&c| c == before).filter(|_| before != 0).unwrap_or(siblings.len());
                siblings.insert(at, child);
                self.nodes.get_mut(&child)?.parent = Some(parent);
            }
            "r" => {
                let id = num(1)?;
                if id == 0 {
                    return None;
                }
                self.detach(id);
                self.remove_tree(id);
                if self.focused.is_some_and(|f| !self.nodes.contains_key(&f)) {
                    self.focused = None;
                }
            }
            "l" => {
                let (id, event, on) = (num(1)?, f.get(2)?.as_str()?, num(3)?);
                let node = self.nodes.get_mut(&id)?;
                if on == 1 {
                    node.listeners.insert(event.into());
                } else {
                    node.listeners.remove(event);
                }
            }
            "x" => {
                let (id, command) = (num(1)?, f.get(2)?.as_str()?);
                self.nodes.get(&id)?;
                match command {
                    "focus" => self.set_focus(Some(id)),
                    "blur" if self.focused == Some(id) => self.set_focus(None),
                    "blur" => {}
                    "scrollTo" | "scrollIntoView" => {
                        let arg = f.get(3).cloned().unwrap_or(Json::Null);
                        self.scroll_cmds.push((id, command.into(), arg));
                    }
                    _ => {
                        let arg = f.get(3).cloned().unwrap_or(Json::Null);
                        self.commands.push((id, command.into(), arg));
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }

    pub fn element(&self, id: u64) -> Option<Element<Queue>> {
        type S = Queue;
        let node = self.nodes.get(&id)?;
        let prop = |k: &str| node.props.get(k);
        match node.kind.as_str() {
            "text" => {
                let content = prop("content").and_then(Json::as_str).unwrap_or("").to_string();
                let size = prop("size").and_then(Tree::num).unwrap_or(14.0);
                let color = prop("color").and_then(Tree::num).map_or(T.foreground, |v| Tree::rgba(v as u32));
                let weight = prop("weight").and_then(Tree::num).unwrap_or(400.0);
                let font = match prop("font").and_then(Json::as_str) {
                    Some("mono") => crate::theme::font_mono(),
                    _ => None,
                };
                let align = match prop("textAlign").and_then(Json::as_str) {
                    Some("center") => 0.5,
                    Some("right") | Some("end") => 1.0,
                    _ => 0.0,
                };
                let line_height = prop("lineHeight").and_then(Tree::num).unwrap_or(0.0);
                let nowrap = prop("nowrap") == Some(&Json::Bool(true));
                let letter_spacing = prop("letterSpacing").and_then(Tree::num).unwrap_or(0.0);
                let ellipsis = prop("ellipsis") == Some(&Json::Bool(true));
                let italic = prop("italic") == Some(&Json::Bool(true));
                Some(Element::Text(Text {
                    content,
                    size,
                    color,
                    style: Style::default(),
                    bold: weight >= 600.0,
                    font,
                    align,
                    line_height,
                    nowrap,
                    letter_spacing,
                    ellipsis,
                    italic,
                }))
            }
            "icon" => {
                let path = Rc::new(crate::path::Path::from_svg(prop("path").and_then(Json::as_str)?)?);
                let viewbox = prop("viewbox").and_then(Tree::num).unwrap_or(24.0);
                let stroke = prop("stroke").and_then(Tree::num).unwrap_or(0.0);
                let color = prop("color").and_then(Tree::num).map_or(T.foreground, |v| Tree::rgba(v as u32));
                let style = Style {
                    width: prop("width").and_then(Tree::length).unwrap_or(Length::Px(16.0)),
                    height: prop("height").and_then(Tree::length).unwrap_or(Length::Px(16.0)),
                    margin: prop("margin").and_then(Tree::edges).unwrap_or_default(),
                    grow: prop("grow").and_then(Tree::num).unwrap_or(0.0),
                    shrink: if prop("noShrink") == Some(&Json::Bool(true)) { Some(0.0) } else { None },
                    ..Style::default()
                };
                Some(Element::Icon(crate::ui::Icon { path, viewbox, color, stroke, style }))
            }
            "div" | "root" | "button" => {
                let mut d = crate::ui::div::<S>().key(&format!("n{id}"));
                let style = &mut d.style;
                style.direction = match prop("direction").and_then(Json::as_str) {
                    Some("row") => Direction::Row,
                    Some("stack") => Direction::Stack,
                    Some("grid") => Direction::Grid(prop("columns").and_then(Tree::num).unwrap_or(1.0).max(1.0) as u16),
                    _ => Direction::Column,
                };
                style.width = prop("width").and_then(Tree::length).unwrap_or_default();
                style.height = prop("height").and_then(Tree::length).unwrap_or_default();
                style.padding = prop("padding").and_then(Tree::edges).unwrap_or_default();
                style.margin = prop("margin").and_then(Tree::edges).unwrap_or_default();
                style.gap = prop("gap").and_then(Tree::num).unwrap_or(0.0);
                style.wrap = matches!(prop("wrap"), Some(Json::Bool(true)));
                style.grow = prop("grow").and_then(Tree::num).unwrap_or(0.0);
                style.shrink = prop("shrink").and_then(Tree::num);
                if prop("noShrink") == Some(&Json::Bool(true)) {
                    style.shrink = Some(0.0);
                }
                style.min_width = prop("minWidth").and_then(Tree::num).unwrap_or(0.0);
                style.min_height = prop("minHeight").and_then(Tree::num).unwrap_or(0.0);
                style.max_width = prop("maxWidth").and_then(Tree::num);
                style.max_height = prop("maxHeight").and_then(Tree::num);
                style.span = prop("span").and_then(Tree::num).unwrap_or(1.0).max(1.0) as u16;
                style.justify = match prop("justify").and_then(Json::as_str) {
                    Some("center") => Justify::Center,
                    Some("end") => Justify::End,
                    Some("between") => Justify::SpaceBetween,
                    Some("around") => Justify::SpaceAround,
                    Some("evenly") => Justify::SpaceEvenly,
                    _ => Justify::Start,
                };
                let align_of = |j: Option<&Json>| match j.and_then(Json::as_str) {
                    Some("start") => Some(Align::Start),
                    Some("center") => Some(Align::Center),
                    Some("end") => Some(Align::End),
                    Some("stretch") => Some(Align::Stretch),
                    _ => None,
                };
                style.align_items = align_of(prop("alignItems")).unwrap_or_default();
                style.align_self = align_of(prop("alignSelf"));
                if let Some((inset, auto, fraction)) = prop("absolute").and_then(Tree::inset) {
                    style.absolute = true;
                    style.inset = inset;
                    style.inset_auto = auto;
                    style.inset_fraction = fraction;
                }
                if let Some((inset, auto, fraction)) = prop("fixed").and_then(Tree::inset) {
                    style.absolute = true;
                    style.fixed = true;
                    style.inset = inset;
                    style.inset_auto = auto;
                    style.inset_fraction = fraction;
                }
                if prop("scroll") == Some(&Json::Bool(true)) {
                    d.look.scroll = true;
                    d.look.clip = true;
                }
                d.look.radius = prop("radius").and_then(Tree::num).unwrap_or(0.0);
                if let Some(v) = prop("hoverBackground").and_then(Tree::num) {
                    d.look.hover_background = Some(Tree::rgba(v as u32).into());
                }
                if let Some(v) = prop("pressBackground").and_then(Tree::num) {
                    d.look.press_background = Some(Tree::rgba(v as u32).into());
                }
                if let Some(Json::Arr(pair)) = prop("border")
                    && let [Json::Num(w), Json::Num(c)] = pair.as_slice()
                {
                    d.look.border = Some((*w as f32, Tree::rgba(*c as u32)));
                }
                if let Some(Json::Arr(pair)) = prop("focusBorder")
                    && let [Json::Num(w), Json::Num(c)] = pair.as_slice()
                {
                    d.look.focus_border = Some((*w as f32, Tree::rgba(*c as u32)));
                }
                if let Some(Json::Arr(pair)) = prop("shadow")
                    && let [Json::Num(blur), Json::Num(c)] = pair.as_slice()
                {
                    d.look.shadow = Some((*blur as f32, Tree::rgba(*c as u32)));
                }
                if let Some(v) = prop("opacity").and_then(Tree::num) {
                    d.look.opacity = v;
                }
                d.look.clip |= prop("clip") == Some(&Json::Bool(true));
                d.look.cursor_pointer = prop("pointer") == Some(&Json::Bool(true));
                d.look.layer = prop("layer") == Some(&Json::Bool(true));
                d.look.appear = prop("appear") == Some(&Json::Bool(true));
                if let Some(Json::Obj(members)) = prop("transition") {
                    let get = |k: &str| members.iter().find(|(name, _)| name == k).map(|(_, v)| v);
                    let duration = get("duration").and_then(Tree::num).unwrap_or(0.0);
                    let delay = get("delay").and_then(Tree::num).unwrap_or(0.0);
                    let curve = match get("curve").and_then(Json::as_str) {
                        Some("linear") => Curve::Linear,
                        Some("easeIn") => Curve::EaseIn,
                        Some("easeInOut") => Curve::EaseInOut,
                        _ => Curve::EaseOut,
                    };
                    d.look.transition = Some(Transition { duration, delay, curve });
                }
                d.tooltip = prop("tooltip").and_then(Json::as_str).map(str::to_string);
                d.modal = prop("modal") == Some(&Json::Bool(true));
                d.focusable = prop("focusable") == Some(&Json::Bool(true));
                if let Some(v) = prop("background").and_then(Tree::num) {
                    d.look.background = Some(Tree::rgba(v as u32).into());
                }
                if let Some(Json::Obj(members)) = prop("background") {
                    let get = |k: &str| members.iter().find(|(name, _)| name == k).map(|(_, v)| v);
                    let angle = get("angle").and_then(Tree::num).unwrap_or(180.0);
                    let stops: Vec<(f32, Color)> = match get("stops") {
                        Some(Json::Arr(items)) => items
                            .iter()
                            .filter_map(|stop| match stop {
                                Json::Arr(pair) => match pair.as_slice() {
                                    [Json::Num(at), Json::Num(c)] => Some((*at as f32, Tree::rgba(*c as u32))),
                                    _ => None,
                                },
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    d.look.gradient = Some((angle, stops));
                }
                if let Some(w) = prop("border").and_then(Tree::num) {
                    let c = prop("borderColor").and_then(Tree::num).map_or(T.border, |v| Tree::rgba(v as u32));
                    d.look.border = Some((w, c));
                }
                if let Some(e) = prop("borderWidths").and_then(Tree::edges) {
                    let c = prop("borderColor").and_then(Tree::num).map_or(T.border, |v| Tree::rgba(v as u32));
                    d.look.sides = Some(([e.top, e.right, e.bottom, e.left], c));
                }
                let side = |k: &str| match prop(k) {
                    Some(Json::Arr(p)) => match p.as_slice() {
                        [Json::Num(w), Json::Num(c)] => Some((*w as f32, Tree::rgba(*c as u32))),
                        _ => None,
                    },
                    _ => None,
                };
                let sides = [side("borderTop"), side("borderRight"), side("borderBottom"), side("borderLeft")];
                if let Some((_, c)) = sides.iter().flatten().next().copied() {
                    d.look.sides = Some((sides.map(|s| s.map_or(0.0, |(w, _)| w)), c));
                }
                let mut kids: Vec<(i64, u64)> = node.children.iter().map(|&c| (self.z(c), c)).collect();
                kids.sort_by_key(|k| k.0);
                d.children = kids.into_iter().filter_map(|(_, c)| self.element(c)).collect();
                Some(Element::Div(d))
            }
            kind => self.widget(id, node, kind),
        }
    }

    fn widget(&self, id: u64, node: &Node, kind: &str) -> Option<Element<Queue>> {
        let prop = |k: &str| node.props.get(k);
        let key = format!("n{id}");
        let text = |k: &str| prop(k).and_then(Json::as_str).unwrap_or("").to_string();
        let number = |k: &str, or: f32| prop(k).and_then(Tree::num).unwrap_or(or);
        let flag = |k: &str| prop(k) == Some(&Json::Bool(true));
        let list = |k: &str| match prop(k) {
            Some(Json::Arr(items)) => items.iter().filter_map(Json::as_str).map(str::to_string).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let children = || node.children.iter().filter_map(|&c| self.element(c)).collect::<Vec<_>>();
        let toggled = move |q: &mut Queue, on: bool| q.push((id, "toggle", Json::Arr(vec![Json::Bool(on)])));
        let selected =
            move |q: &mut Queue, index: usize| q.push((id, "select", Json::Arr(vec![Json::Num(index as f64)])));
        Some(match kind {
            "input" | "textarea" => {
                let changed =
                    move |q: &mut Queue, value: String| q.push((id, "change", Json::Arr(vec![Json::Str(value)])));
                let mut input = if kind == "textarea" {
                    crate::ui::textarea(&key, &text("value"), number("rows", 3.0) as u32, changed)
                } else {
                    crate::ui::input(&key, &text("value"), changed)
                };
                input = input
                    .placeholder(&text("placeholder"))
                    .on_submit(move |q: &mut Queue, value| q.push((id, "submit", Json::Arr(vec![Json::Str(value)]))));
                if let Some(width) = prop("width").and_then(Tree::length) {
                    input = input.width(width);
                }
                if number("grow", 0.0) > 0.0 {
                    input = input.grow();
                }
                input.into()
            }
            "image" => {
                let src = text("src");
                let cached = self.images.borrow().get(&src).cloned();
                let pixmap = match cached {
                    Some(pixmap) => pixmap,
                    None => {
                        let pixmap = Rc::new(Pixmap::decode_png(&std::fs::read(&src).ok()?)?);
                        self.images.borrow_mut().insert(src, pixmap.clone());
                        pixmap
                    }
                };
                let (width, height) = (number("width", pixmap.width as f32), number("height", pixmap.height as f32));
                crate::ui::image(pixmap, width, height)
            }
            "checkbox" => widgets::checkbox(&key, &text("caption"), flag("checked"), toggled).into(),
            "switch" => widgets::switch(&key, flag("checked"), toggled).into(),
            "radio" => {
                widgets::radio(&key, &text("caption"), flag("checked"), move |q: &mut Queue| toggled(q, true)).into()
            }
            "slider" => widgets::slider(
                &key,
                number("value", 0.0),
                number("min", 0.0),
                number("max", 1.0),
                move |q: &mut Queue, value| q.push((id, "change", Json::Arr(vec![Json::Num(value as f64)]))),
            )
            .into(),
            "select" => widgets::select(&key, list("options"), number("selected", 0.0) as usize, selected),
            "tabs" => {
                let titles = list("titles");
                let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
                widgets::tabs(&key, &titles, number("selected", 0.0) as usize, selected).into()
            }
            "dialog" => {
                let body = crate::ui::div::<Queue>().column().children(children());
                widgets::dialog(&key, &text("title"), body, move |q: &mut Queue| {
                    q.push((id, "dismiss", Json::Arr(Vec::new())))
                })
                .into()
            }
            "list" => {
                let height = number("rowHeight", 32.0);
                let rows = node.children.iter().filter_map(|&c| {
                    let row = self.element(c)?;
                    Some(widgets::deferred(&format!("n{c}:row"), height, move || row))
                });
                let mut d = crate::ui::div::<Queue>().key(&key).column().scroll().children(rows);
                d = d.grow();
                d.into()
            }
            "deferred" => {
                let body = crate::ui::div::<Queue>().column().children(children());
                widgets::deferred(&key, number("height", 64.0), move || body.into())
            }
            _ => return None,
        })
    }

    fn input(&mut self, event: Event) {
        let Some(ui) = self.ui.as_mut() else { return };
        let mut queue = Queue::new();
        ui.event(&mut queue, event);
        for (id, name, args) in &queue {
            if *name == "change"
                && let Json::Arr(values) = args
                && let (Some(value), Some(node)) = (values.first(), self.nodes.get_mut(id))
            {
                node.props.insert("value".into(), value.clone());
            }
        }
        self.events.append(&mut queue);
    }

    pub fn render(&mut self, font: Font, logical: (f32, f32), scale: f32, background: Color) -> Option<Pixmap> {
        let root = self.element(0)?;
        let pixmap = self.ui.get_or_insert_with(|| Ui::<Queue>::new(font)).render(root, logical, scale, background);
        let ui = self.ui.as_ref()?;
        self.frames = self
            .nodes
            .keys()
            .filter_map(|&id| ui.frame(&format!("n{id}")).map(|r| (id, [r.x, r.y, r.width, r.height])))
            .collect();
        let offsets: Vec<(u64, f32)> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.listeners.contains("scroll") || n.props.get("scroll") == Some(&Json::Bool(true)))
            .map(|(&id, _)| (id, ui.scroll_offset(&format!("n{id}"))))
            .collect();
        let pending = std::mem::take(&mut self.scroll_cmds);
        let targets: Vec<(String, f32)> =
            pending.iter().filter_map(|(id, command, arg)| self.scroll_target(*id, command, arg)).collect();
        if let Some(ui) = self.ui.as_mut() {
            for (key, y) in targets {
                ui.scroll_to(&key, y);
            }
        }
        for (id, offset) in offsets {
            if self.scroll_seen.get(&id).copied() != Some(offset) {
                self.scroll_seen.insert(id, offset);
                if self.listens(id, "scroll") {
                    self.events.push((id, "scroll", Json::Arr(vec![])));
                }
            }
        }
        Some(pixmap)
    }

    fn scroll_target(&self, id: u64, command: &str, arg: &Json) -> Option<(String, f32)> {
        match command {
            "scrollTo" => Some((format!("n{id}"), Tree::num(arg)?)),
            "scrollIntoView" => {
                let mut container = self.nodes.get(&id)?.parent?;
                while self.nodes.get(&container)?.props.get("scroll") != Some(&Json::Bool(true)) {
                    container = self.nodes.get(&container)?.parent?;
                }
                let node = self.frames.get(&id)?;
                let area = self.frames.get(&container)?;
                let current = self.scroll_seen.get(&container).copied().unwrap_or(0.0);
                let top = node[1] - area[1] + current;
                let (nh, ch) = (node[3], area[3]);
                let y = match arg.as_str().unwrap_or("start") {
                    "end" => top + nh - ch,
                    "center" => top + nh / 2.0 - ch / 2.0,
                    "nearest" if top >= current && top + nh <= current + ch => current,
                    "nearest" if top < current => top,
                    "nearest" => top + nh - ch,
                    _ => top,
                };
                Some((format!("n{container}"), y.max(0.0)))
            }
            _ => None,
        }
    }

    pub fn frame(&self, id: u64) -> Option<[f32; 4]> {
        self.frames.get(&id).copied()
    }

    pub fn scroll(&self, id: u64) -> Option<[f32; 4]> {
        let area = self.frames.get(&id).copied()?;
        let top = self.scroll_seen.get(&id).copied().unwrap_or(0.0);
        let (mut bottom, mut right) = (area[1] + area[3], area[0] + area[2]);
        let mut stack = self.nodes.get(&id)?.children.clone();
        while let Some(child) = stack.pop() {
            if let Some(f) = self.frames.get(&child) {
                bottom = bottom.max(f[1] + f[3]);
                right = right.max(f[0] + f[2]);
            }
            stack.extend(self.nodes.get(&child).map(|n| n.children.clone()).unwrap_or_default());
        }
        Some([top, 0.0, area[3].max(bottom - area[1] + top), area[2].max(right - area[0])])
    }

    pub fn rgba(v: u32) -> Color {
        Color::rgba(
            ((v >> 24) & 255) as f32 / 255.0,
            ((v >> 16) & 255) as f32 / 255.0,
            ((v >> 8) & 255) as f32 / 255.0,
            (v & 255) as f32 / 255.0,
        )
    }

    fn num(j: &Json) -> Option<f32> {
        match j {
            Json::Num(n) => Some(*n as f32),
            _ => None,
        }
    }

    fn length(j: &Json) -> Option<Length> {
        match j {
            Json::Null => Some(Length::Auto),
            Json::Num(n) => Some(Length::Px(*n as f32)),
            Json::Str(s) => s.strip_suffix('%')?.parse::<f32>().ok().map(|p| Length::Fraction(p / 100.0)),
            _ => None,
        }
    }

    fn inset(j: &Json) -> Option<(Edges, [bool; 4], [f32; 4])> {
        let Json::Arr(v) = j else { return None };
        let [t, r, b, l] = v.as_slice() else { return None };
        let side = |x: &Json| match x {
            Json::Null => Some((0.0, true, 0.0)),
            Json::Str(s) => s.strip_suffix('%')?.parse::<f32>().ok().map(|p| (0.0, false, p / 100.0)),
            other => Tree::num(other).map(|n| (n, false, 0.0)),
        };
        let (top, ta, tf) = side(t)?;
        let (right, ra, rf) = side(r)?;
        let (bottom, ba, bf) = side(b)?;
        let (left, la, lf) = side(l)?;
        Some((Edges { top, right, bottom, left }, [ta, ra, ba, la], [tf, rf, bf, lf]))
    }

    fn z(&self, id: u64) -> i64 {
        self.nodes.get(&id).and_then(|n| n.props.get("z")).and_then(Tree::num).map_or(0, |v| v as i64)
    }

    fn edges(j: &Json) -> Option<Edges> {
        let Json::Arr(v) = j else { return None };
        let [t, r, b, l] = v.as_slice() else { return None };
        let side = |x: &Json| match x {
            Json::Null => Some(0.0),
            other => Tree::num(other),
        };
        Some(Edges { top: side(t)?, right: side(r)?, bottom: side(b)?, left: side(l)? })
    }

    fn paint_order(&self, id: u64, out: &mut Vec<u64>) {
        out.push(id);
        let Some(node) = self.nodes.get(&id) else { return };
        let mut kids: Vec<(i64, u64)> = node.children.iter().map(|&c| (self.z(c), c)).collect();
        kids.sort_by_key(|k| k.0);
        for (_, c) in kids {
            self.paint_order(c, out);
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<u64> {
        let mut order = Vec::new();
        self.paint_order(0, &mut order);
        order.into_iter().rev().find(|id| {
            self.frames.get(id).is_some_and(|f| x >= f[0] && y >= f[1] && x < f[0] + f[2] && y < f[1] + f[3])
        })
    }

    fn listens(&self, id: u64, name: &str) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.listeners.contains(name))
    }

    fn deepest_listener(&self, from: Option<u64>, name: &str) -> Option<u64> {
        let mut id = from?;
        loop {
            if self.listens(id, name) {
                return Some(id);
            }
            id = self.nodes.get(&id)?.parent?;
        }
    }

    fn set_focus(&mut self, next: Option<u64>) {
        if self.focused == next {
            return;
        }
        if let Some(old) = self.focused.filter(|&o| self.listens(o, "blur")) {
            self.events.push((old, "blur", Json::Arr(vec![])));
        }
        self.focused = next;
        if let Some(new) = next.filter(|&n| self.listens(n, "focus")) {
            self.events.push((new, "focus", Json::Arr(vec![])));
        }
    }

    fn local(&self, id: u64, x: f32, y: f32) -> (f32, f32) {
        self.frames.get(&id).map_or((x, y), |f| (x - f[0], y - f[1]))
    }

    pub fn pointer(&mut self, phase: &str, x: f32, y: f32, button: u32, buttons: u32, now: f64) {
        let target = self.hit(x, y);
        if let Some(id) = self.deepest_listener(target, "pointer") {
            let obj = vec![
                ("phase".to_string(), Json::Str(phase.into())),
                ("x".to_string(), Json::Num(x as f64)),
                ("y".to_string(), Json::Num(y as f64)),
                ("id".to_string(), Json::Num(0.0)),
                ("buttons".to_string(), Json::Num(buttons as f64)),
            ];
            self.events.push((id, "pointer", Json::Arr(vec![Json::Obj(obj)])));
        }
        match phase {
            "move" => self.input(Event::MouseMove(point(x, y))),
            "down" if button == 0 => self.input(Event::MouseDown(point(x, y))),
            "up" if button == 0 => self.input(Event::MouseUp(point(x, y))),
            _ => {}
        }
        match phase {
            "down" => {
                self.pressed = target;
                if button == 2
                    && let Some(id) = self.deepest_listener(target, "contextmenu")
                {
                    self.push_mouse(id, "contextmenu", x, y, button);
                }
                let focus = self.deepest_listener(target, "focus");
                self.set_focus(focus);
            }
            "up" => {
                let pressed = self.pressed.take();
                if button == 0 && target.is_some() && pressed == target {
                    let t = target.unwrap_or(0);
                    if let Some(id) = self.deepest_listener(target, "click") {
                        self.push_mouse(id, "click", x, y, button);
                    }
                    let double = self.last_click.is_some_and(|(p, at)| p == t && now - at < 0.4);
                    if double {
                        if let Some(id) = self.deepest_listener(target, "dblclick") {
                            self.push_mouse(id, "dblclick", x, y, button);
                        }
                        self.last_click = None;
                    } else {
                        self.last_click = Some((t, now));
                    }
                }
            }
            _ => {}
        }
    }

    fn push_mouse(&mut self, id: u64, name: &'static str, x: f32, y: f32, button: u32) {
        let (lx, ly) = self.local(id, x, y);
        let obj = vec![
            ("x".to_string(), Json::Num(x as f64)),
            ("y".to_string(), Json::Num(y as f64)),
            ("localX".to_string(), Json::Num(lx as f64)),
            ("localY".to_string(), Json::Num(ly as f64)),
            ("button".to_string(), Json::Num(button as f64)),
            ("ctrl".to_string(), Json::Bool(self.modifiers & 2 != 0)),
            ("shift".to_string(), Json::Bool(self.modifiers & 1 != 0)),
            ("alt".to_string(), Json::Bool(self.modifiers & 4 != 0)),
            ("meta".to_string(), Json::Bool(self.modifiers & 8 != 0)),
        ];
        self.events.push((id, name, Json::Arr(vec![Json::Obj(obj)])));
    }

    pub fn wheel(&mut self, dx: f32, dy: f32, x: f32, y: f32) {
        let target = self.hit(x, y);
        if let Some(id) = self.deepest_listener(target, "wheel") {
            let obj = vec![
                ("dx".to_string(), Json::Num(dx as f64)),
                ("dy".to_string(), Json::Num(dy as f64)),
                ("x".to_string(), Json::Num(x as f64)),
                ("y".to_string(), Json::Num(y as f64)),
            ];
            self.events.push((id, "wheel", Json::Arr(vec![Json::Obj(obj)])));
        }
        self.input(Event::Scroll(point(x, y), dy));
    }

    pub fn set_modifiers(&mut self, mods: u32) {
        self.modifiers = mods;
    }

    pub fn key(&mut self, key: &str, code: &str, up: bool, mods: u32) {
        if !up && mods & 0b1010 == 0 {
            let named = match key {
                "Backspace" => Some(Key::Backspace),
                "Delete" => Some(Key::Delete),
                "Enter" => Some(Key::Enter),
                "ArrowLeft" => Some(Key::Left),
                "ArrowRight" => Some(Key::Right),
                "ArrowUp" => Some(Key::Up),
                "ArrowDown" => Some(Key::Down),
                "Home" => Some(Key::Home),
                "End" => Some(Key::End),
                "Tab" => Some(Key::Tab),
                "Escape" => Some(Key::Escape),
                _ => None,
            };
            match named {
                Some(named) => self.input(Event::Key(named)),
                None if key.chars().count() == 1 => self.input(Event::Text(key.into())),
                None => {}
            }
        }
        let target = self.focused.unwrap_or(0);
        if !self.listens(target, "key") {
            return;
        }
        let obj = vec![
            ("key".to_string(), Json::Str(key.into())),
            ("code".to_string(), Json::Str(code.into())),
            ("up".to_string(), Json::Bool(up)),
            ("shift".to_string(), Json::Bool(mods & 1 != 0)),
            ("ctrl".to_string(), Json::Bool(mods & 2 != 0)),
            ("alt".to_string(), Json::Bool(mods & 4 != 0)),
            ("meta".to_string(), Json::Bool(mods & 8 != 0)),
        ];
        self.events.push((target, "key", Json::Arr(vec![Json::Obj(obj)])));
    }

    pub fn next_event(&self) -> Option<String> {
        let (id, name, args) = self.events.first()?;
        let mut out = format!("[{id},\"{name}\",");
        args.write(&mut out);
        out.push(']');
        Some(out)
    }

    pub fn pop_event(&mut self) {
        if !self.events.is_empty() {
            self.events.remove(0);
        }
    }

    fn detach(&mut self, id: u64) {
        let Some(parent) = self.nodes.get_mut(&id).and_then(|n| n.parent.take()) else { return };
        if let Some(p) = self.nodes.get_mut(&parent) {
            p.children.retain(|&c| c != id);
        }
    }

    fn remove_tree(&mut self, id: u64) {
        if let Some(node) = self.nodes.remove(&id) {
            for child in node.children {
                self.remove_tree(child);
            }
        }
    }
}

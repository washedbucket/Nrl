//! Cascade's interface drawn natively by Nrl. The screens are generated from their Smear form (smear/ports/cascade):
//! layout, style and moving between screens work; other buttons only report what the web interface would handle.
//! With `--png <file>` it draws one frame to a file instead of opening a window (`--screen <name>` picks the screen).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use nrl::anim::{Curve, Transition};
use nrl::geometry::{Color, Edges};
use nrl::layout::{Align, Justify, Length, Style};
use nrl::path::Path;
use nrl::ui::{Element, Icon, InputLook, Text, div, input, textarea};
use nrl::widgets::checkbox;

mod screens;

#[derive(Default)]
pub struct State {
    pub screen: &'static str,
    fields: HashMap<&'static str, String>,
    checks: HashMap<&'static str, bool>,
}

impl State {
    fn go(&mut self, screen: &'static str) {
        self.screen = screen;
    }

    /// Current limit: the screens carry no logic, port it from frontend/*.js as each feature moves over.
    fn todo(&mut self, selector: &'static str) {
        eprintln!("not ported yet: {selector}");
    }

    fn field(&self, id: &'static str, initial: &str) -> String {
        self.fields.get(id).cloned().unwrap_or_else(|| initial.to_string())
    }

    fn set(&mut self, id: &'static str, value: String) {
        self.fields.insert(id, value);
    }

    fn checked(&self, id: &'static str) -> bool {
        self.checks.get(id).copied().unwrap_or(false)
    }

    fn check(&mut self, id: &'static str, on: bool) {
        self.checks.insert(id, on);
    }
}

fn c(rgba: u32) -> Color {
    let channel = |shift: u32| ((rgba >> shift) & 255) as f32 / 255.0;
    Color::rgba(channel(24), channel(16), channel(8), channel(0))
}

fn e(top: f32, right: f32, bottom: f32, left: f32) -> Edges {
    Edges { top, right, bottom, left }
}

fn txt(content: &str, size: f32, color: Color, bold: bool, style: Style) -> Element<State> {
    Element::Text(Text {
        content: content.into(),
        size,
        color,
        style,
        bold,
        font: None,
        align: 0.0,
        line_height: 0.0,
        nowrap: false,
        letter_spacing: 0.0,
        ellipsis: false,
        italic: false,
    })
}

fn ico(index: usize, viewbox: f32, stroke: f32, color: Color, style: Style) -> Element<State> {
    thread_local!(static PATHS: RefCell<HashMap<usize, Rc<Path>>> = RefCell::default());
    let path = PATHS.with(|p| {
        p.borrow_mut().entry(index).or_insert_with(|| Rc::new(nrl::svg::parse(screens::ICONS[index]))).clone()
    });
    Element::Icon(Icon { path, viewbox, color, stroke, style })
}

fn field_look(text: Color) -> InputLook {
    InputLook { background: None, text, placeholder: c(0x8f8f8fff), border: None, focus: None, radius: 0.0 }
}

fn main() {
    let font = nrl::theme::font().or_else(nrl::font::system_font).expect("no font found");
    let args: Vec<String> = std::env::args().collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let mut state = State::default();
    if let Some(name) = after("--screen") {
        state.screen = Box::leak(name.clone().into_boxed_str());
    }
    let black = c(0x000000ff);
    if let Some(file) = after("--png") {
        let png = nrl::platform::snapshot(1440, 920, 1.0, font, &state, screens::screen, black);
        std::fs::write(file, png).expect("write the PNG");
        return;
    }
    let options = nrl::platform::WindowOptions {
        title: "Cascade".into(),
        width: 1440,
        height: 920,
        background: black,
        ..Default::default()
    };
    if let Err(error) = nrl::platform::run(options, font, state, screens::screen) {
        eprintln!("{error}");
    }
}

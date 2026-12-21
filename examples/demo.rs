//! A small app on Nrl showing its widgets: tabs over a counter and list, form controls (checkbox, switch, slider,
//! radio, select, tooltip, dialog), a text area, and grid, stack and a virtualized list. With `--png <file>` it
//! draws one frame to a file instead of opening a window (`--tab <n>` picks the tab, `--dialog` opens the dialog). `examples/web.rs` runs the same view in a browser tab.

use nrl::anim::Transition;
use nrl::geometry::{Color, Edges};
use nrl::layout::{Align, Justify};
use nrl::ui::{Element, button, div, input, label, text, textarea};
use nrl::widgets::{checkbox, dialog, list, radio, select, slider, switch, tabs};

#[derive(Default)]
pub struct State {
    pub count: u32,
    pub name: String,
    pub items: Vec<String>,
    pub tab: usize,
    pub agree: bool,
    pub dark: bool,
    pub volume: f32,
    pub size: usize,
    pub fruit: usize,
    pub dialog: bool,
    pub notes: String,
}

const INK: u32 = 0x1f2328;

fn card(title: &str) -> nrl::ui::Div<State> {
    div()
        .column()
        .gap(10.0)
        .padding(Edges::all(16.0))
        .radius(10.0)
        .background(Color::WHITE)
        .border(1.0, Color::hex(0xd0d7de))
        .shadow(6.0, Color::rgba(0.0, 0.0, 0.0, 0.08))
        .child(label(title, 18.0, Color::hex(INK)))
}

fn basics(s: &State) -> Element<State> {
    div()
        .row()
        .gap(16.0)
        .align_items(Align::Start)
        .child(
            card("Counter")
                .child(text(format!("Clicked {} times", s.count)))
                .child(button("Add one", |s: &mut State| s.count += 1).tooltip("Adds one to the count")),
        )
        .child(
            card("List")
                .grow()
                .child(
                    div()
                        .row()
                        .gap(8.0)
                        .child(
                            input("name", &s.name, |s: &mut State, v| s.name = v)
                                .placeholder("Something to add")
                                .grow()
                                .on_submit(|s: &mut State, v| {
                                    s.items.push(v);
                                    s.name.clear();
                                }),
                        )
                        .child(button("Add", |s: &mut State| {
                            let v = std::mem::take(&mut s.name);
                            s.items.push(v);
                        })),
                )
                .children(s.items.iter().map(|i| text(format!("• {i}")))),
        )
        .into()
}

fn controls(s: &State) -> Element<State> {
    const SIZES: [&str; 3] = ["Small", "Medium", "Large"];
    let fruits = vec!["Apple".to_string(), "Banana".into(), "Cherry".into(), "Date".into()];
    card("Controls")
        .child(checkbox("agree", "I read the terms", s.agree, |s: &mut State, on| s.agree = on))
        .child(
            div()
                .row()
                .gap(10.0)
                .align_items(Align::Center)
                .child(switch("dark", s.dark, |s: &mut State, on| s.dark = on))
                .child(text("Dark mode")),
        )
        .child(
            div()
                .row()
                .gap(10.0)
                .align_items(Align::Center)
                .child(slider("volume", s.volume, 0.0, 100.0, |s: &mut State, v| s.volume = v).grow())
                .child(text(format!("{:.0}", s.volume))),
        )
        .child(
            div().row().gap(16.0).children(SIZES.iter().enumerate().map(|(i, name)| {
                radio(&format!("size{i}"), name, s.size == i, move |s: &mut State| s.size = i).into()
            })),
        )
        .child(select("fruit", fruits, s.fruit, |s: &mut State, i| s.fruit = i))
        .child(button("Open dialog", |s: &mut State| s.dialog = true).tooltip("Shows a modal dialog"))
        .into()
}

fn writing(s: &State) -> Element<State> {
    card("Notes")
        .child(
            textarea("notes", &s.notes, 8, |s: &mut State, v| s.notes = v)
                .placeholder("Type here; Ctrl+C / Ctrl+V and the input method work too"),
        )
        .child(text(format!("{} characters", s.notes.chars().count())))
        .into()
}

fn layouts() -> Element<State> {
    let tile = |name: &str, color: u32| {
        div().padding(Edges::all(12.0)).radius(8.0).background(Color::hex(color)).child(label(name, 14.0, Color::WHITE))
    };
    let badge = div()
        .stack()
        .size(140.0, 70.0)
        .child(
            div()
                .fill()
                .radius(8.0)
                .background(Color::hex(0x2f6feb))
                .child(div().padding(Edges::all(10.0)).child(label("Inbox", 16.0, Color::WHITE))),
        )
        .child(
            div()
                .absolute(Edges { top: 6.0, right: 0.0, bottom: 0.0, left: 110.0 })
                .size(24.0, 24.0)
                .radius(12.0)
                .background(Color::hex(0xcf222e))
                .align_items(Align::Center)
                .justify(Justify::Center)
                .child(label("3", 13.0, Color::WHITE)),
        );
    div()
        .row()
        .gap(16.0)
        .align_items(Align::Start)
        .child(
            card("Grid").grow().child(
                div()
                    .grid(3)
                    .gap(8.0)
                    .child(tile("Wide", 0x8250df).span(2))
                    .child(tile("One", 0x1a7f37))
                    .child(tile("Two", 0x0969da))
                    .child(tile("Three", 0xbf8700))
                    .child(tile("Four", 0xcf222e)),
            ),
        )
        .child(card("Stack").child(badge))
        .child(card("10 000 rows").child(list("rows", 10_000, 26.0, |i| text(format!("Row {i}"))).size(180.0, 220.0)))
        .into()
}

pub fn view(s: &State) -> Element<State> {
    let page = match s.tab {
        0 => basics(s),
        1 => controls(s),
        2 => writing(s),
        _ => layouts(),
    };
    let mut root = div()
        .fill()
        .column()
        .gap(16.0)
        .padding(Edges::all(24.0))
        .child(label("Nrl", 28.0, Color::hex(0x2f6feb)))
        .child(tabs("tabs", &["Basics", "Controls", "Text", "Layout"], s.tab, |s: &mut State, i| s.tab = i))
        .child(div().key(&format!("page{}", s.tab)).fade_in(Transition::default()).child(page));
    if s.dialog {
        root = root.child(dialog(
            "about",
            "About Nrl",
            text("A native UI library with no dependencies."),
            |s: &mut State| s.dialog = false,
        ));
    }
    root.into()
}

#[allow(dead_code)]
fn main() {
    let font = nrl::theme::font().expect("the bundled font parses");
    let args: Vec<String> = std::env::args().collect();
    // `--tab <n>` opens on another tab, so `--png` can draw each.
    let tab = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(0);
    let state = State {
        count: 3,
        items: vec!["Rasterizer".into(), "Fonts".into(), "Flex layout".into()],
        volume: 40.0,
        tab,
        dialog: args.iter().any(|a| a == "--dialog"),
        ..Default::default()
    };
    if let Some(i) = args.iter().position(|a| a == "--png") {
        let png = nrl::platform::snapshot(860, 480, 2.0, font, &state, view, Color::hex(0xf6f8fa));
        std::fs::write(&args[i + 1], png).expect("write the PNG");
        return;
    }
    if let Err(e) = nrl::platform::run(
        nrl::platform::WindowOptions { title: "Nrl demo".into(), ..Default::default() },
        font,
        state,
        view,
    ) {
        eprintln!("{e}");
    }
}

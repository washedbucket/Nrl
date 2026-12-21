//! Ready-made widgets built from [`crate::ui`] boxes: checkbox, switch, slider, radio button, select (dropdown),
//! tabs, dialog, virtualized list. All are controlled, as the rest of the UI layer is: the app keeps the value in
//! its state and the widget reports changes through its handler. Each takes a key, which keeps its focus, hover
//! and animation state between frames. Tooltips are [`Div::tooltip`], multi-line text areas
//! [`crate::ui::textarea`].

use crate::a11y::{Role, Semantics};
use crate::anim::{Curve, Transition};
use crate::geometry::{Color, Edges};
use crate::icons;
use crate::layout::{Align, Justify, Length};
use crate::path::Path;
use crate::theme::LIGHT as T;
use crate::ui::{Div, Element, Key, Phase, div, icon, label, lazy};
use std::rc::Rc;

const ACCENT: Color = T.primary;
const LINE: Color = T.border;
const INK: Color = T.foreground;
const HOVER: Color = T.hover;

fn quick() -> Transition {
    Transition::new(0.16, Curve::EaseOut)
}

fn check_path() -> Rc<Path> {
    icons::get("check").expect("check icon")
}

fn chevron_path() -> Rc<Path> {
    icons::get("chevron-down").expect("chevron icon")
}

/// A checkbox with a label; clicking it (or Space/Enter when focused) calls `on_toggle` with the new value.
pub fn checkbox<S: 'static>(
    key: &str,
    caption: &str,
    checked: bool,
    on_toggle: impl Fn(&mut S, bool) + 'static,
) -> Div<S> {
    let mut mark = div()
        .key(&format!("{key}:box"))
        .size(18.0, 18.0)
        .radius(4.0)
        .align_items(Align::Center)
        .justify(Justify::Center)
        .animate(quick());
    mark = if checked {
        mark.background(ACCENT).child(icon(check_path(), 14.0, Color::WHITE))
    } else {
        mark.background(T.background).border(1.5, LINE)
    };
    div()
        .key(key)
        .row()
        .gap(8.0)
        .align_items(Align::Center)
        .pointer()
        .role(Role::CheckBox)
        .checked(checked)
        .child(mark)
        .child(label(caption, 14.0, INK))
        .on_click(move |s: &mut S| on_toggle(s, !checked))
}

/// An on/off switch whose knob slides between the ends.
pub fn switch<S: 'static>(key: &str, on: bool, on_toggle: impl Fn(&mut S, bool) + 'static) -> Div<S> {
    let knob = div()
        .key(&format!("{key}:knob"))
        .size(16.0, 16.0)
        .radius(8.0)
        .background(T.background)
        .shadow(2.0, Color::rgba(0.0, 0.0, 0.0, 0.25))
        .animate(Transition::new(0.22, Curve::Spring { stiffness: 300.0, damping: 0.7 }));
    div()
        .key(key)
        .row()
        .size(36.0, 20.0)
        .padding(Edges::all(2.0))
        .radius(10.0)
        .align_items(Align::Center)
        .justify(if on { Justify::End } else { Justify::Start })
        .background(if on { ACCENT } else { T.border_hover })
        .animate(quick())
        .pointer()
        .role(Role::Switch)
        .checked(on)
        .child(knob)
        .on_click(move |s: &mut S| on_toggle(s, !on))
}

/// A horizontal slider from `min` to `max`; drag it, click the track, or use the arrow keys, Home and End.
pub fn slider<S: 'static>(
    key: &str,
    value: f32,
    min: f32,
    max: f32,
    on_change: impl Fn(&mut S, f32) + 'static,
) -> Div<S> {
    let span = (max - min).max(f32::EPSILON);
    let t = ((value - min) / span).clamp(0.0, 1.0);
    let on_change = Rc::new(on_change);
    let drag = on_change.clone();
    let keys = on_change.clone();
    let set = on_change.clone();
    div()
        .key(key)
        .row()
        .height(Length::Px(20.0))
        .min_width(120.0)
        .padding(Edges::xy(8.0, 0.0))
        .align_items(Align::Center)
        .pointer()
        .semantics(Semantics { role: Some(Role::Slider), range: Some((value, min, max)), ..Semantics::default() })
        .child(div().width(Length::Fraction(t)).height(Length::Px(4.0)).radius(2.0).background(ACCENT).no_shrink())
        .child(
            div()
                .size(16.0, 16.0)
                .radius(8.0)
                .background(T.background)
                .border(2.0, ACCENT)
                .margin(Edges { left: -8.0, right: -8.0, top: 0.0, bottom: 0.0 })
                .no_shrink(),
        )
        .child(div().grow().height(Length::Px(4.0)).radius(2.0).background(LINE))
        .on_drag(move |s: &mut S, d| {
            let inner = (d.frame.width - 16.0).max(1.0);
            let t = ((d.position.x - 8.0) / inner).clamp(0.0, 1.0);
            if d.phase != Phase::End || d.delta.x != 0.0 {
                drag(s, min + t * span);
            }
        })
        .on_value(move |s: &mut S, v| {
            if let Ok(v) = v.trim().parse::<f32>() {
                set(s, v.clamp(min, max));
            }
        })
        .on_key(move |s: &mut S, k| {
            let step = span / 100.0;
            let next = match k {
                Key::Left | Key::Down => value - step,
                Key::Right | Key::Up => value + step,
                Key::PageDown => value - step * 10.0,
                Key::PageUp => value + step * 10.0,
                Key::Home => min,
                Key::End => max,
                _ => return false,
            };
            keys(s, next.clamp(min, max));
            true
        })
}

/// One radio button; give each in a group its own key and the same handler shape.
pub fn radio<S: 'static>(key: &str, caption: &str, selected: bool, on_select: impl Fn(&mut S) + 'static) -> Div<S> {
    let dot = div()
        .key(&format!("{key}:dot"))
        .size(8.0, 8.0)
        .radius(4.0)
        .background(if selected { ACCENT } else { Color::TRANSPARENT })
        .animate(quick());
    let ring = div()
        .size(18.0, 18.0)
        .radius(9.0)
        .border(if selected { 2.0 } else { 1.5 }, if selected { ACCENT } else { LINE })
        .background(T.background)
        .align_items(Align::Center)
        .justify(Justify::Center)
        .child(dot);
    div()
        .key(key)
        .row()
        .gap(8.0)
        .align_items(Align::Center)
        .pointer()
        .role(Role::RadioButton)
        .checked(selected)
        .child(ring)
        .child(label(caption, 14.0, INK))
        .on_click(on_select)
}

/// A dropdown: the current option, and a menu of all of them that opens above the rest of the window. Up and
/// Down change the choice while it is focused; Escape or a click outside closes the menu.
pub fn select<S: 'static>(
    key: &str,
    options: Vec<String>,
    selected: usize,
    on_select: impl Fn(&mut S, usize) + 'static,
) -> Element<S> {
    let key = key.to_string();
    let on_select = Rc::new(on_select);
    lazy(move |memory| {
        let open = memory.flag(&key);
        let count = options.len();
        let current = options.get(selected).cloned().unwrap_or_default();
        let keys = on_select.clone();
        let mut header = div()
            .key(&key)
            .row()
            .gap(8.0)
            .min_width(140.0)
            .padding(Edges::xy(10.0, 6.0))
            .radius(6.0)
            .border(1.0, if open { ACCENT } else { LINE })
            .background(T.background)
            .hover_background(HOVER)
            .align_items(Align::Center)
            .pointer()
            .semantics(Semantics {
                role: Some(Role::ComboBox),
                value: Some(current.clone()),
                expanded: Some(open),
                ..Semantics::default()
            })
            .child(div().grow().child(label(current, 14.0, INK)))
            .child(icon(chevron_path(), 16.0, T.muted))
            .toggle_flag(&key)
            .on_key(move |s: &mut S, k| match k {
                Key::Up if selected > 0 => {
                    keys(s, selected - 1);
                    true
                }
                Key::Down if selected + 1 < count => {
                    keys(s, selected + 1);
                    true
                }
                _ => false,
            });
        if open {
            // A clear layer over the window closes the menu on a click outside it.
            header = header.child(
                div()
                    .key(&format!("{key}:outside"))
                    .fixed(Edges::all(0.0))
                    .width(Length::Fraction(1.0))
                    .height(Length::Fraction(1.0))
                    .layer()
                    .role(Role::Group)
                    .set_flag(&key, false),
            );
            let items = options.iter().enumerate().map(|(i, option)| {
                let pick = on_select.clone();
                let mut item = div()
                    .key(&format!("{key}:{i}"))
                    .padding(Edges::xy(10.0, 6.0))
                    .radius(4.0)
                    .hover_background(HOVER)
                    .pointer()
                    .role(Role::MenuItem)
                    .selected(i == selected)
                    .child(label(option.clone(), 14.0, if i == selected { ACCENT } else { INK }))
                    .set_flag(&key, false)
                    .on_click(move |s: &mut S| pick(s, i));
                if i == selected {
                    item = item.background(T.primary_surface);
                }
                item.into()
            });
            header = header.child(
                div()
                    .key(&format!("{key}:menu"))
                    .absolute(Edges { left: 0.0, top: 38.0, right: 0.0, bottom: 0.0 })
                    .width(Length::Fraction(1.0))
                    .max_height(240.0)
                    .scroll()
                    .layer()
                    .padding(Edges::all(4.0))
                    .radius(8.0)
                    .background(T.background)
                    .border(1.0, LINE)
                    .shadow(12.0, Color::rgba(0.0, 0.0, 0.0, 0.15))
                    .fade_in(Transition::new(0.12, Curve::EaseOut))
                    .role(Role::List)
                    .children(items),
            );
        }
        header.into()
    })
}

/// A row of tabs with the chosen one underlined; Left and Right move between them. Show the chosen tab's content
/// below it.
pub fn tabs<S: 'static>(
    key: &str,
    titles: &[&str],
    selected: usize,
    on_select: impl Fn(&mut S, usize) + 'static,
) -> Div<S> {
    let on_select = Rc::new(on_select);
    let count = titles.len();
    let bar = titles.iter().enumerate().map(|(i, title)| {
        let pick = on_select.clone();
        let keys = on_select.clone();
        let chosen = i == selected;
        div()
            .key(&format!("{key}:{i}"))
            .column()
            .gap(6.0)
            .padding(Edges { left: 12.0, right: 12.0, top: 8.0, bottom: 0.0 })
            .align_items(Align::Center)
            .hover_background(HOVER)
            .radius(6.0)
            .pointer()
            .role(Role::Tab)
            .selected(chosen)
            .child(label(*title, 14.0, if chosen { INK } else { T.muted }))
            .child(
                div()
                    .key(&format!("{key}:{i}:bar"))
                    .height(Length::Px(2.0))
                    .width(Length::Fraction(1.0))
                    .radius(1.0)
                    .background(if chosen { ACCENT } else { Color::TRANSPARENT })
                    .animate(quick()),
            )
            .on_click(move |s: &mut S| pick(s, i))
            .on_key(move |s: &mut S, k| match k {
                Key::Left if i > 0 => {
                    keys(s, i - 1);
                    true
                }
                Key::Right if i + 1 < count => {
                    keys(s, i + 1);
                    true
                }
                _ => false,
            })
            .into()
    });
    div().key(key).row().gap(4.0).role(Role::TabList).children(bar)
}

/// A modal dialog over a dimmed window: a title, the body, and `on_dismiss` called for a click outside or Escape.
/// Show it while the app's state says it is open; keyboard focus stays inside.
pub fn dialog<S: 'static>(
    key: &str,
    title: &str,
    body: impl Into<Element<S>>,
    on_dismiss: impl Fn(&mut S) + 'static,
) -> Div<S> {
    let panel = div()
        .key(&format!("{key}:panel"))
        .column()
        .gap(12.0)
        .min_width(320.0)
        .max_width(560.0)
        .padding(Edges::all(20.0))
        .radius(12.0)
        .background(T.background)
        .shadow(24.0, Color::rgba(0.0, 0.0, 0.0, 0.3))
        .semantics(Semantics { role: Some(Role::Dialog), label: Some(title.into()), ..Semantics::default() })
        // Clicks inside the panel stop here instead of reaching the backdrop.
        .on_hover(|_: &mut S, _| {})
        .child(crate::ui::strong(title, 18.0, INK))
        .child(body);
    div()
        .key(key)
        .fixed(Edges::all(0.0))
        .width(Length::Fraction(1.0))
        .height(Length::Fraction(1.0))
        .stack()
        .align_items(Align::Center)
        .justify(Justify::Center)
        .layer()
        .modal()
        .role(Role::Group)
        .background(Color::rgba(0.0, 0.0, 0.0, 0.4))
        .fade_in(Transition::new(0.15, Curve::EaseOut))
        .child(panel)
        .on_click(on_dismiss)
}

/// Builds `build` only when the block is within one window height of the screen. Until then, and after it scrolls far away, a box of the last measured height (or `estimate` before the first measurement) stands in its place, so the scroll position does not move. The box shows as a skeleton on the first frame.
///
/// Window frame:
///
/// `window_controls(color, hover)` draws minimize, maximize/restore and close on Windows and nothing elsewhere. `window_drag(key, height)` is the empty part of a title bar that moves the window. `TRAFFIC_LIGHTS` is the width to leave free for the macOS traffic lights, which the system draws itself. Ask for `WindowOp::Frameless` before running.
pub fn deferred<S: 'static>(key: &str, estimate: f32, build: impl FnOnce() -> Element<S> + 'static) -> Element<S> {
    let key = key.to_string();
    lazy(move |memory| {
        let holder = div().key(&key).column().no_shrink().width(Length::Fraction(1.0)).align_items(Align::Center);
        if memory.visible(&key) {
            return holder.child(build()).into();
        }
        let height = memory.frame(&key).map_or(estimate, |f| f.height);
        holder.height(Length::Px(height)).radius(6.0).background(HOVER).into()
    })
}

/// A scrolling list of `count` rows of `row_height` that builds only the rows in view, so it stays fast with a
/// hundred thousand rows. Give it a height (`.height(...)` or `.grow()`).
pub fn list<S: 'static>(
    key: &str,
    count: usize,
    row_height: f32,
    row: impl Fn(usize) -> Element<S> + 'static,
) -> Div<S> {
    let k = key.to_string();
    div().key(key).scroll().role(Role::List).child(lazy(move |memory| {
        let view = memory.frame(&k).map_or(600.0, |f| f.height);
        let offset = memory.scroll(&k);
        let first = ((offset / row_height).floor().max(0.0) as usize).min(count);
        let last = (((offset + view) / row_height).ceil() as usize + 1).min(count);
        let rows = (first..last)
            .map(|i| div().height(Length::Px(row_height)).no_shrink().role(Role::ListItem).child(row(i)).into());
        div()
            .column()
            .no_shrink()
            .child(div().height(Length::Px(first as f32 * row_height)).no_shrink())
            .children(rows)
            .child(div().height(Length::Px((count - last) as f32 * row_height)).no_shrink())
            .into()
    }))
}

pub const TRAFFIC_LIGHTS: f32 = if cfg!(target_os = "macos") { 78.0 } else { 0.0 };

pub fn window_drag<S: 'static>(key: &str, height: f32) -> Div<S> {
    div().key(key).grow().height(Length::Px(height)).on_drag(|_: &mut S, drag: &crate::ui::Drag| {
        if drag.phase == crate::ui::Phase::Start {
            crate::platform::request(crate::platform::WindowOp::Drag);
        }
    })
}

pub fn window_controls<S: 'static>(color: Color, hover: Color) -> Div<S> {
    use crate::platform::{WindowOp, maximized, request};
    if !cfg!(windows) {
        return div();
    }
    let button = |key: &str, path: &str, hover: Color, op: WindowOp| {
        let mut glyph = crate::ui::icon(Rc::new(crate::svg::parse(path)), 12.0, color);
        if let Element::Icon(i) = &mut glyph {
            i.stroke = 2.2;
        }
        div()
            .key(key)
            .size(34.0, 32.0)
            .radius(8.0)
            .align_items(Align::Center)
            .justify(Justify::Center)
            .hover_background(hover)
            .pointer()
            .role(Role::Button)
            .child(glyph)
            .on_click(move |_: &mut S| request(op))
    };
    let max = if maximized() { "M5 8h11v11H5z M9 8V5h10v10h-3" } else { "M5 5h14v14H5z" };
    div()
        .row()
        .no_shrink()
        .align_items(Align::Center)
        .gap(2.0)
        .padding(Edges { top: 0.0, right: 4.0, bottom: 0.0, left: 14.0 })
        .child(button("win:min", "M4 13h16", hover, WindowOp::Minimize))
        .child(button("win:max", max, hover, WindowOp::ToggleMaximize))
        .child(button("win:close", "M5 5l14 14M19 5L5 19", Color::hex(0xe81123), WindowOp::Close))
}

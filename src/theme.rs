//! The default look: colors, spacing, radius and type, as the widgets read them. Light is the default;
//! `DARK` is for apps that switch.
//!
//! Fonts are Cascade Sans and Cascade Neo Mono, our own (`Libs/typefoundry`). Icons are our own (`icons.rs`).

use crate::font::Font;
use crate::geometry::Color;

/// `0xRRGGBB` as an opaque color, usable in consts.
pub const fn rgb(v: u32) -> Color {
    Color::rgba(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, 1.0)
}

/// The colors of one mode.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Behind panels and cards.
    pub canvas: Color,
    /// Cards, inputs, popovers.
    pub background: Color,
    /// Text.
    pub foreground: Color,
    /// Secondary text.
    pub muted: Color,
    /// Hints and placeholders.
    pub subtle: Color,
    pub border: Color,
    pub border_subtle: Color,
    pub border_hover: Color,
    /// The soft fill under the pointer.
    pub hover: Color,
    /// The accent: checked boxes, primary buttons, focus rings.
    pub primary: Color,
    pub primary_hover: Color,
    pub primary_press: Color,
    /// A tint behind a selected row.
    pub primary_surface: Color,
    pub danger: Color,
    pub danger_text: Color,
    pub success: Color,
    pub info: Color,
    pub warning: Color,
    /// The dark tooltip and snackbar grounds.
    pub inverse: Color,
}

pub const LIGHT: Palette = Palette {
    canvas: rgb(0xefefef),
    background: rgb(0xfcfcfc),
    foreground: rgb(0x1f1f1f),
    muted: rgb(0x606060),
    subtle: rgb(0x888888),
    border: rgb(0xcccccc),
    border_subtle: rgb(0xd7d7d7),
    border_hover: rgb(0xb8b8b8),
    hover: rgb(0xefefef),
    primary: rgb(0x009090),
    primary_hover: rgb(0x008686),
    primary_press: rgb(0x006c6e),
    primary_surface: rgb(0xdaf7f7),
    danger: rgb(0xe12e13),
    danger_text: rgb(0xca331c),
    success: rgb(0x00935f),
    info: rgb(0x2d7bfa),
    warning: rgb(0xff9500),
    inverse: rgb(0x1f1f1f),
};

pub const DARK: Palette = Palette {
    canvas: rgb(0x1d1d1d),
    background: rgb(0x141414),
    foreground: rgb(0xf0f0f0),
    muted: rgb(0xbcbcbc),
    subtle: rgb(0x7a7a7a),
    border: rgb(0x505050),
    border_subtle: rgb(0x414141),
    border_hover: rgb(0x6a6a6a),
    hover: rgb(0x272727),
    primary: rgb(0x008383),
    primary_hover: rgb(0x007979),
    primary_press: rgb(0x006c6e),
    primary_surface: rgb(0x0d2d2d),
    danger: rgb(0xd43e27),
    danger_text: rgb(0xf35d43),
    success: rgb(0x008758),
    info: rgb(0x2a71e3),
    warning: rgb(0xff972f),
    inverse: rgb(0xf0f0f0),
};

/// Radius (px): the outer corner of a card is the control's radius plus the padding between them.
pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_CARD: f32 = 8.0;
pub const RADIUS_POPUP: f32 = 10.0;
pub const RADIUS_SECTION: f32 = 14.0;

/// Spacing (px).
pub const GAP_STACK: f32 = 8.0;
pub const GAP_BUTTONS: f32 = 8.0;
pub const PADDING_CARD: f32 = 16.0;
pub const PADDING_PANEL: f32 = 12.0;
pub const PADDING_MENU: f32 = 4.0;

/// Sizes (px).
pub const CONTROL_HEIGHT: f32 = 28.0;
pub const CONTROL_HEIGHT_SM: f32 = 20.0;
pub const ROW_HEIGHT: f32 = 40.0;
pub const BAR_HEIGHT: f32 = 36.0;
pub const HEADER_HEIGHT: f32 = 44.0;
pub const ICON_SIZE: f32 = 16.0;

/// Type sizes (px).
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_BODY: f32 = 14.0;
pub const TEXT_LARGE: f32 = 16.0;

/// Cascade Sans Regular, the UI face.
/// Current limit: this is the static weight 400; upgrade to a variable font when variable fonts parse.
pub fn font() -> Option<Font> {
    Font::parse(include_bytes!("../assets/fonts/cascade-sans-400.ttf").to_vec())
}

/// Cascade Sans SemiBold, for headings. Current limit: static weight 600.
pub fn font_semibold() -> Option<Font> {
    Font::parse(include_bytes!("../assets/fonts/cascade-sans-600.ttf").to_vec())
}

/// Cascade Neo Mono Regular, for code and hashes.
pub fn font_mono() -> Option<Font> {
    Font::parse(include_bytes!("../assets/fonts/cascade-neo-mono-400.ttf").to_vec())
}

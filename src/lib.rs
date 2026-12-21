//! Nrl, the Cascade native rendering library. Everything from the pixel up is written here, with no outside
//! crates: geometry and color ([`geometry`]), images and PNG ([`pixmap`]), vector paths ([`path`]), an anti-aliased
//! rasterizer ([`raster`]), a canvas with transforms, clips, gradients, images and text ([`canvas`]), TrueType fonts
//! ([`font`]), flex layout ([`layout`]), a GPUI-style declarative UI ([`ui`]) and native windows ([`platform`]).
//!
//! ```no_run
//! use nrl::ui::{button, div, text};
//! let font = nrl::font::system_font().expect("a font");
//! nrl::platform::run(Default::default(), font, 0u32, |count| {
//!     div().padding(nrl::geometry::Edges::all(24.0)).gap(12.0)
//!         .child(text(format!("Clicked {count} times")))
//!         .child(button("Click", |count: &mut u32| *count += 1))
//!         .into()
//! }).unwrap();
//! ```
//!
//! C, C++ and C# reach the same through [`ffi`] (`include/nrl.h`, `include/nrl.hpp`, `bindings/Nrl.cs`).
//!
//! The layers are meant to be used on their own as well: LwLaF draws its native windows with them, and the canvas
//! is what Cascade's webview composites into.

pub mod a11y;
pub mod anim;
pub mod canvas;
pub mod ffi;
pub mod font;
pub mod geometry;
pub mod gpu;
pub mod icons;
pub mod layout;
pub mod path;
pub mod pixmap;
pub mod platform;
pub mod raster;
pub mod retained;
pub mod svg;
pub mod text;
pub mod theme;
pub mod ui;
pub mod widgets;

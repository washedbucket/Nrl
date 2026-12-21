//! The demo app in a browser tab: build with
//! `cargo build -p nrl --example web --target wasm32-unknown-unknown --release`, copy `web.wasm` next to
//! `nrl/web/index.html` with a `font.ttf`, and serve the folder.

#[path = "demo.rs"]
mod demo;

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn nrl_web_start() {
    use nrl::platform::web;
    let Some(font) = web::font() else { return };
    let state = demo::State {
        count: 3,
        items: vec!["Rasterizer".into(), "Fonts".into(), "Flex layout".into()],
        volume: 40.0,
        ..Default::default()
    };
    web::mount(font, state, demo::view, None::<fn(&mut demo::State) -> bool>, nrl::geometry::Color::hex(0xf6f8fa));
}

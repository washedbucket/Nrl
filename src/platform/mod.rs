//! Native windows and the app loop: Wayland (when `WAYLAND_DISPLAY` is set) or X11 on Linux and BSD, Win32 on
//! Windows, Cocoa on macOS, UIKit on iOS and NativeActivity on Android; the browser through [`web`]. Without a
//! display a frame can be written to PNG instead ([`snapshot`]).
//!
//! Each platform has the same calls: `open`, `present`, `wait`, `events`, `set_title`, `clipboard`,
//! `set_clipboard`, `set_ime_area` and `set_accessibility`; the loop below is shared by the desktop ones.
//! Accessibility is exported through UI Automation (`uia`), AT-SPI (`atspi`) and NSAccessibility (in `cocoa`).

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub mod atspi;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub mod wayland;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub mod x11;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub use linux::Linux as Native;
#[cfg(windows)]
pub mod uia;
#[cfg(windows)]
pub mod win32;
#[cfg(windows)]
pub use win32::Win32 as Native;
#[cfg(target_os = "macos")]
pub mod cocoa;
#[cfg(target_os = "macos")]
pub use cocoa::Cocoa as Native;
#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "android")]
pub use android::Android as Native;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(target_arch = "wasm32")]
pub mod web;

use crate::font::Font;
use crate::geometry::Color;
use crate::ui::{Element, Ui};
#[cfg(all(any(unix, windows), not(target_os = "ios")))]
use crate::ui::{Event, Request};

/// Linux and the BSDs: a Wayland window when a compositor is there, else X11 (XWayland included).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
mod linux {
    use super::{wayland::Wayland, x11::X11};
    use crate::geometry::Rect;
    use crate::ui::Event;

    #[allow(clippy::large_enum_variant)]
    enum Backend {
        Wayland(Box<Wayland>),
        X11(X11),
    }

    pub struct Linux {
        backend: Backend,
        pub width: u32,
        pub height: u32,
    }

    macro_rules! each {
        ($self:ident, $w:ident => $e:expr) => {
            match &mut $self.backend {
                Backend::Wayland($w) => $e,
                Backend::X11($w) => $e,
            }
        };
    }

    impl Linux {
        pub fn open(title: &str, width: u32, height: u32) -> Result<Linux, String> {
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                && std::env::var_os("NRL_X11").is_none()
                && let Ok(w) = Wayland::open(title, width, height)
            {
                return Ok(Linux { backend: Backend::Wayland(Box::new(w)), width, height });
            }
            X11::open(title, width, height).map(|x| Linux { backend: Backend::X11(x), width, height })
        }

        pub fn set_decorations(&mut self, on: bool) {
            each!(self, w => w.set_decorations(on))
        }

        pub fn start_drag(&mut self) {
            each!(self, w => w.start_drag())
        }

        pub fn set_fullscreen(&mut self, on: bool) {
            each!(self, w => w.set_fullscreen(on))
        }

        pub fn set_title(&mut self, title: &str) {
            each!(self, w => w.set_title(title))
        }

        pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
            each!(self, w => w.present(bgra, width, height))
        }

        /// Shows the rectangle `(x, y, w, h)` of the frame; the whole frame on platforms without partial updates.
        pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, rect: (u32, u32, u32, u32)) {
            each!(self, w => w.present_rect(bgra, width, height, rect))
        }

        pub fn wait(&mut self, ms: i32) -> bool {
            each!(self, w => w.wait(ms))
        }

        pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
            let out = each!(self, w => w.events(block));
            (self.width, self.height) = each!(self, w => (w.width, w.height));
            out
        }

        pub fn clipboard(&mut self) -> Option<String> {
            each!(self, w => w.clipboard())
        }

        pub fn set_clipboard(&mut self, text: &str) {
            each!(self, w => w.set_clipboard(text))
        }

        pub fn set_ime_area(&mut self, r: Rect) {
            each!(self, w => w.set_ime_area(r))
        }

        pub fn set_accessibility(&mut self, tree: &crate::a11y::Tree) {
            each!(self, w => w.set_accessibility(tree))
        }

        pub fn set_file_drop(&mut self, on: bool) -> bool {
            each!(self, w => w.set_file_drop(on))
        }

        pub fn native_handle(&self) -> Option<(u32, u64)> {
            match &self.backend {
                Backend::Wayland(w) => w.native_handle(),
                Backend::X11(x) => x.native_handle(),
            }
        }

        pub fn set_transparent(&mut self, on: bool) -> bool {
            each!(self, w => w.set_transparent(on))
        }

        pub fn scale(&mut self) -> f32 {
            each!(self, w => w.scale())
        }

        pub fn set_cursor(&mut self, cursor: crate::platform::Cursor) -> bool {
            each!(self, w => w.set_cursor(cursor))
        }

        pub fn set_min_size(&mut self, min: Option<(u32, u32)>) -> bool {
            each!(self, w => w.set_min_size(min))
        }

        pub fn set_resizable(&mut self, on: bool) -> bool {
            each!(self, w => w.set_resizable(on))
        }
    }
}

/// The pointer shape `set_cursor` shows over the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cursor {
    Default,
    Text,
    Pointer,
    Grab,
    Grabbing,
    Wait,
    NotAllowed,
    Crosshair,
    Move,
    Help,
    ResizeEw,
    ResizeNs,
    ResizeNwse,
    ResizeNesw,
    /// Hides the pointer.
    None,
}

pub struct WindowOptions {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub background: Color,
    /// Lets the window show what is behind pixels with alpha 0 in `background`. Where the platform cannot, the
    /// window stays opaque; `Native::set_transparent` says which.
    pub transparent: bool,
}

impl Default for WindowOptions {
    fn default() -> Self {
        WindowOptions {
            title: "Nrl".into(),
            width: 960,
            height: 640,
            background: crate::theme::LIGHT.canvas,
            transparent: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowOp {
    Frameless,
    Drag,
    Minimize,
    ToggleMaximize,
    Close,
}

thread_local! {
    static REQUESTS: std::cell::RefCell<Vec<WindowOp>> = const { std::cell::RefCell::new(Vec::new()) };
    static MAXIMIZED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn request(op: WindowOp) {
    REQUESTS.with(|q| q.borrow_mut().push(op));
}

pub fn maximized() -> bool {
    MAXIMIZED.get()
}

/// Opens a window and runs until it is closed: `view` describes the interface from the state each frame, and the
/// handlers in it change the state.
pub fn run<S: 'static>(
    options: WindowOptions,
    font: Font,
    state: S,
    view: impl FnMut(&S) -> Element<S> + 'static,
) -> Result<(), String> {
    run_with(options, font, state, view, None::<fn(&mut S) -> bool>)
}

/// The system's fallback fonts behind `font`, unless it brings its own chain.
#[cfg(not(target_arch = "wasm32"))]
fn with_fallbacks(font: Font) -> Font {
    if font.has_fallbacks() { font } else { font.with_system_fallbacks() }
}

/// Like `run`, and calls `update` about every 30 ms between events; when it returns true (the state changed from
/// outside, such as a reply arriving) the window is drawn again.
pub fn run_with<S: 'static>(
    options: WindowOptions,
    font: Font,
    state: S,
    view: impl FnMut(&S) -> Element<S> + 'static,
    update: Option<impl FnMut(&mut S) -> bool + 'static>,
) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    {
        ios::run(options, with_fallbacks(font), state, view, update)
    }
    #[cfg(all(any(unix, windows), not(target_os = "ios")))]
    {
        desktop_loop(options, font, state, view, update)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (options, font, state, view, update);
        Err("native windows on this platform are not written yet; use headless rendering".into())
    }
}

#[cfg(all(any(unix, windows), not(target_os = "ios")))]
fn desktop_loop<S>(
    options: WindowOptions,
    font: Font,
    mut state: S,
    mut view: impl FnMut(&S) -> Element<S>,
    mut update: Option<impl FnMut(&mut S) -> bool>,
) -> Result<(), String> {
    let mut window = Native::open(&options.title, options.width, options.height)?;
    if options.transparent {
        window.set_transparent(true);
    }
    let mut ui = Ui::new(with_fallbacks(font));
    ui.bold = ui.bold.take().map(with_fallbacks);
    ui.title = options.title.clone();
    let clock = std::time::Instant::now();
    // The GPU draws frames when one is there; any failure falls back to the CPU rasterizer for good.
    let mut gpu = crate::gpu::open().ok();
    let mut ime = None;
    // Reused for every frame, so a frame costs no new allocation once the window size settles.
    let mut bgra = Vec::new();
    loop {
        for op in REQUESTS.take() {
            match op {
                #[cfg(any(windows, target_os = "macos"))]
                WindowOp::Frameless => window.set_decorations(false),
                #[cfg(any(windows, target_os = "macos"))]
                WindowOp::Drag => window.start_drag(),
                #[cfg(windows)]
                WindowOp::Minimize => window.minimize(),
                #[cfg(windows)]
                WindowOp::ToggleMaximize => window.toggle_maximize(),
                WindowOp::Close => return Ok(()),
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        #[cfg(windows)]
        MAXIMIZED.set(window.maximized());
        ui.now = clock.elapsed().as_secs_f64();
        if let Some(update) = update.as_mut()
            && update(&mut state)
        {
            ui.dirty = true;
        }
        if ui.frame_due() {
            ui.dirty = true;
        }
        if ui.dirty {
            #[cfg(target_os = "android")]
            let scale = window.scale();
            #[cfg(not(target_os = "android"))]
            let scale = 1.0;
            let logical = (window.width as f32 / scale, window.height as f32 / scale);
            let drawn = gpu.as_mut().and_then(|r| {
                r.render(&ui.render_scene(
                    {
                        crate::ui::set_viewport(logical.0, logical.1);
                        view(&state)
                    },
                    logical,
                    scale,
                    options.background,
                ))
                .ok()
            });
            let frame = match drawn {
                Some(frame) => frame,
                None => {
                    gpu = None;
                    ui.render(
                        {
                            crate::ui::set_viewport(logical.0, logical.1);
                            view(&state)
                        },
                        logical,
                        scale,
                        options.background,
                    )
                }
            };
            frame.bgra_into(&mut bgra);
            window.present(&mut bgra, frame.width, frame.height);
            if ui.caret != ime {
                ime = ui.caret;
                if let Some(r) = ime {
                    window.set_ime_area(r);
                }
            }
            if ui.take_tree_changed() {
                window.set_accessibility(&ui.tree);
            }
        }
        // Sleep until an event, the update's next poll, or the next animation frame, whichever comes first.
        let mut timeout = update.as_ref().map(|_| 30i32);
        if let Some(at) = ui.scheduler.next() {
            let ms = (((at - clock.elapsed().as_secs_f64()) * 1000.0).ceil() as i32).max(0);
            timeout = Some(timeout.map_or(ms, |t| t.min(ms)));
        }
        if let Some(ms) = timeout
            && !ui.dirty
            && !window.wait(ms)
        {
            continue;
        }
        let Some(events) = window.events(!ui.dirty && timeout.is_none()) else { return Ok(()) };
        for event in events {
            ui.now = clock.elapsed().as_secs_f64();
            ui.event(&mut state, event);
            serve(&mut window, &mut ui, &mut state);
        }
    }
}

/// Answers the UI's clipboard requests through the window.
#[cfg(all(any(unix, windows), not(target_os = "ios")))]
fn serve<S>(window: &mut Native, ui: &mut Ui<S>, state: &mut S) {
    for request in std::mem::take(&mut ui.requests) {
        match request {
            Request::Copy(text) => window.set_clipboard(&text),
            Request::Paste => {
                if let Some(text) = window.clipboard() {
                    ui.event(state, Event::Paste(text));
                }
            }
        }
    }
}

/// Renders one frame of `view` to PNG bytes, for tests, previews and machines without a display.
/// Animations are shown finished: a first frame starts them, the second is drawn ten seconds later.
///
/// Window requests:
///
/// `request(WindowOp)` queues `Frameless`, `Drag`, `Minimize`, `ToggleMaximize` or `Close` from an event handler; the desktop loop applies them on its next turn (Windows only for now). `maximized()` reports whether the window is maximized, for the restore icon.
pub fn snapshot<S>(
    width: u32,
    height: u32,
    scale: f32,
    font: Font,
    state: &S,
    view: impl Fn(&S) -> Element<S>,
    background: Color,
) -> Vec<u8> {
    let mut ui = Ui::new(font);
    let logical = (width as f32, height as f32);
    ui.render(
        {
            crate::ui::set_viewport(logical.0, logical.1);
            view(state)
        },
        logical,
        scale,
        background,
    );
    ui.now = 10.0;
    ui.render(
        {
            crate::ui::set_viewport(logical.0, logical.1);
            view(state)
        },
        logical,
        scale,
        background,
    )
    .encode_png()
}

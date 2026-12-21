//! iOS through UIKit and the Objective-C runtime: [`run`] hands control to `UIApplicationMain` with a delegate
//! class made at run time, `NrlAppDelegate`, whose window shows one `NrlView`. A `CADisplayLink` on that view drives
//! frames; touches come in as Nrl touch events and the on-screen keyboard through `UIKeyInput`.
//!
//! shortcut: `UIKeyInput` gives committed text only (no marked text, so composing input methods type their result
//! at once), the clipboard is `UIPasteboard`'s plain string, and VoiceOver sees one opaque view. Grow `NrlView`
//! into `UITextInput` and `UIAccessibilityContainer` when iOS ships as a product.

use super::WindowOptions;
use crate::font::Font;
use crate::geometry::{Color, point};
use crate::ui::{Element, Event, Key, Phase, Request, Ui};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::time::Instant;

type Id = *mut c_void;
type Sel = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn objc_getProtocol(name: *const c_char) -> Id;
    fn class_addMethod(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> i8;
    fn class_addProtocol(class: Id, protocol: Id) -> i8;
}

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIApplicationMain(argc: c_int, argv: *mut *mut c_char, principal: Id, delegate: Id) -> c_int;
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    static NSRunLoopCommonModes: Id;
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        w: usize,
        h: usize,
        bits: usize,
        row: usize,
        space: *mut c_void,
        info: u32,
    ) -> *mut c_void;
    fn CGBitmapContextCreateImage(ctx: *mut c_void) -> *mut c_void;
    fn CGContextRelease(ctx: *mut c_void);
    fn CGImageRelease(image: *mut c_void);
}

fn class(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

macro_rules! msg {
    ($obj:expr, $sel:expr $(, $a:expr => $t:ty)* ; $r:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> $r = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f($obj, sel($sel) $(, $a)*)
    }};
}

/// A CGRect-returning message: the x86_64 simulator returns it through a hidden pointer.
unsafe fn rect(obj: Id, name: &CStr) -> CgRect {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut out = CgRect::default();
        let f: unsafe extern "C" fn(*mut CgRect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
        f(&mut out, obj, sel(name));
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        msg![obj, name; CgRect]
    }
}

fn ns_string(text: &str) -> Id {
    let text = CString::new(text.replace('\0', "")).expect("no nul");
    unsafe { msg![class(c"NSString"), c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id] }
}

unsafe fn rust_string(s: Id) -> String {
    unsafe {
        if s.is_null() {
            return String::new();
        }
        let utf8: *const c_char = msg![s, c"UTF8String"; *const c_char];
        if utf8.is_null() { String::new() } else { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
    }
}

/// The mounted app, behind a trait so the UIKit callbacks need no type parameters.
trait App {
    fn event(&mut self, event: Event);
    /// Runs the update, answers clipboard requests and draws when due; the frame's BGRA pixels when one was drawn.
    fn step(&mut self, width: f32, height: f32, scale: f32) -> Option<(Vec<u8>, u32, u32)>;
    fn wants_keyboard(&self) -> bool;
}

struct Mounted<S, V, U> {
    ui: Ui<S>,
    state: S,
    view: V,
    update: Option<U>,
    background: Color,
    clock: Instant,
    size: (f32, f32),
}

impl<S, V: FnMut(&S) -> Element<S>, U: FnMut(&mut S) -> bool> App for Mounted<S, V, U> {
    fn event(&mut self, event: Event) {
        self.ui.now = self.clock.elapsed().as_secs_f64();
        self.ui.event(&mut self.state, event);
        self.serve();
    }

    fn step(&mut self, width: f32, height: f32, scale: f32) -> Option<(Vec<u8>, u32, u32)> {
        self.ui.now = self.clock.elapsed().as_secs_f64();
        if (width, height) != self.size {
            self.size = (width, height);
            self.ui.event(&mut self.state, Event::Resize(width, height));
            self.ui.dirty = true;
        }
        if let Some(update) = self.update.as_mut()
            && update(&mut self.state)
        {
            self.ui.dirty = true;
        }
        self.serve();
        if !self.ui.dirty && !self.ui.frame_due() {
            return None;
        }
        let frame = self.ui.render(
            {
                crate::ui::set_viewport(width, height);
                (self.view)(&self.state)
            },
            (width, height),
            scale,
            self.background,
        );
        Some((frame.bgra(), frame.width, frame.height))
    }

    fn wants_keyboard(&self) -> bool {
        self.ui.caret.is_some()
    }
}

impl<S, V, U> Mounted<S, V, U> {
    fn serve(&mut self) {
        for request in std::mem::take(&mut self.ui.requests) {
            unsafe {
                let board: Id = msg![class(c"UIPasteboard"), c"generalPasteboard"; Id];
                match request {
                    Request::Copy(text) => msg![board, c"setString:", ns_string(&text) => Id; ()],
                    Request::Paste => {
                        let text: Id = msg![board, c"string"; Id];
                        if !text.is_null() {
                            let text = rust_string(text);
                            self.ui.event(&mut self.state, Event::Paste(text));
                        }
                    }
                }
            }
        }
    }
}

thread_local! {
    static APP: RefCell<Option<Box<dyn App>>> = RefCell::new(None);
    static WINDOW: RefCell<usize> = const { RefCell::new(0) };
    static BACKGROUND: std::cell::Cell<[f32; 3]> = const { std::cell::Cell::new([0.0; 3]) };
}

fn send(event: Event) {
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            app.event(event);
        }
    });
}

extern "C" fn yes(_: Id, _: Sel) -> i8 {
    1
}

unsafe fn touches(view: Id, set: Id, phase: Phase) {
    unsafe {
        let list: Id = msg![set, c"allObjects"; Id];
        let n: usize = msg![list, c"count"; usize];
        for i in 0..n {
            let touch: Id = msg![list, c"objectAtIndex:", i => usize; Id];
            let p: CgPoint = msg![touch, c"locationInView:", view => Id; CgPoint];
            send(Event::Touch(touch as usize as u64, phase, point(p.x as f32, p.y as f32)));
        }
    }
}

extern "C" fn touches_began(this: Id, _: Sel, set: Id, _: Id) {
    unsafe { touches(this, set, Phase::Start) }
}

extern "C" fn touches_moved(this: Id, _: Sel, set: Id, _: Id) {
    unsafe { touches(this, set, Phase::Move) }
}

extern "C" fn touches_ended(this: Id, _: Sel, set: Id, _: Id) {
    unsafe { touches(this, set, Phase::End) }
}

extern "C" fn insert_text(_: Id, _: Sel, text: Id) {
    let text = unsafe { rust_string(text) };
    if text == "\n" {
        send(Event::Key(Key::Enter));
    } else if !text.is_empty() {
        send(Event::Text(text));
    }
}

extern "C" fn delete_backward(_: Id, _: Sel) {
    send(Event::Key(Key::Backspace));
}

unsafe fn fit_safe_area(view: Id) {
    unsafe {
        let parent: Id = msg![view, c"superview"; Id];
        if parent.is_null() {
            return;
        }
        let outer = rect(parent, c"bounds");
        let insets = rect(parent, c"safeAreaInsets");
        let (top, left, bottom, right) = (insets.x, insets.y, insets.w, insets.h);
        let want = CgRect { x: left, y: top, w: outer.w - left - right, h: outer.h - top - bottom };
        let have = rect(view, c"frame");
        if (have.x, have.y, have.w, have.h) != (want.x, want.y, want.w, want.h) {
            msg![view, c"setFrame:", want => CgRect; ()];
        }
    }
}

/// Each display refresh: step the app, show a new frame, follow the keyboard's wanted state.
extern "C" fn tick(this: Id, _: Sel, _: Id) {
    unsafe {
        fit_safe_area(this);
        let bounds = rect(this, c"bounds");
        let screen: Id = msg![class(c"UIScreen"), c"mainScreen"; Id];
        let scale: f64 = msg![screen, c"scale"; f64];
        let result = APP.with(|a| {
            a.borrow_mut()
                .as_mut()
                .map(|app| (app.step(bounds.w as f32, bounds.h as f32, scale as f32), app.wants_keyboard()))
        });
        let Some((frame, keyboard)) = result else { return };
        if let Some((mut bgra, w, h)) = frame {
            show(this, &mut bgra, w, h);
        }
        let first: i8 = msg![this, c"isFirstResponder"; i8];
        if keyboard && first == 0 {
            msg![this, c"becomeFirstResponder"; i8];
        } else if !keyboard && first != 0 {
            msg![this, c"resignFirstResponder"; i8];
        }
    }
}

/// Sets premultiplied BGRA pixels as the view layer's contents.
unsafe fn show(view: Id, bgra: &mut [u8], width: u32, height: u32) {
    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let ctx = CGBitmapContextCreate(
            bgra.as_mut_ptr() as *mut c_void,
            width as usize,
            height as usize,
            8,
            width as usize * 4,
            space,
            2 | (2 << 12),
        );
        CGColorSpaceRelease(space);
        if ctx.is_null() {
            return;
        }
        let image = CGBitmapContextCreateImage(ctx);
        CGContextRelease(ctx);
        if image.is_null() {
            return;
        }
        let layer: Id = msg![view, c"layer"; Id];
        let transaction = class(c"CATransaction");
        msg![transaction, c"begin"; ()];
        msg![transaction, c"setDisableActions:", 1i8 => i8; ()];
        msg![layer, c"setContents:", image => Id; ()];
        msg![transaction, c"commit"; ()];
        CGImageRelease(image);
    }
}

extern "C" fn did_finish_launching(_: Id, _: Sel, _: Id, _: Id) -> i8 {
    unsafe {
        let screen: Id = msg![class(c"UIScreen"), c"mainScreen"; Id];
        let bounds = rect(screen, c"bounds");
        let window: Id = msg![class(c"UIWindow"), c"alloc"; Id];
        let window: Id = msg![window, c"initWithFrame:", bounds => CgRect; Id];
        let controller: Id = msg![class(c"UIViewController"), c"alloc"; Id];
        let controller: Id = msg![controller, c"init"; Id];
        let view: Id = msg![view_class(), c"alloc"; Id];
        let view: Id = msg![view, c"initWithFrame:", bounds => CgRect; Id];
        msg![view, c"setMultipleTouchEnabled:", 1i8 => i8; ()];
        let [r, g, b] = BACKGROUND.with(std::cell::Cell::get);
        let color: Id = msg![class(c"UIColor"), c"colorWithRed:green:blue:alpha:", r as f64 => f64, g as f64 => f64, b as f64 => f64, 1.0f64 => f64; Id];
        let container: Id = msg![controller, c"view"; Id];
        msg![container, c"setBackgroundColor:", color => Id; ()];
        msg![container, c"addSubview:", view => Id; ()];
        msg![window, c"setRootViewController:", controller => Id; ()];
        msg![window, c"makeKeyAndVisible"; ()];
        WINDOW.with(|w| *w.borrow_mut() = window as usize);
        let link: Id =
            msg![class(c"CADisplayLink"), c"displayLinkWithTarget:selector:", view => Id, sel(c"nrlTick:") => Sel; Id];
        let run_loop: Id = msg![class(c"NSRunLoop"), c"mainRunLoop"; Id];
        msg![link, c"addToRunLoop:forMode:", run_loop => Id, NSRunLoopCommonModes => Id; ()];
        1
    }
}

unsafe fn method(class: Id, name: &CStr, imp: *const c_void, types: &CStr) {
    unsafe { class_addMethod(class, sel(name), imp, types.as_ptr()) };
}

fn view_class() -> Id {
    static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CLASS.get_or_init(|| unsafe {
        let c = objc_allocateClassPair(class(c"UIView"), c"NrlView".as_ptr(), 0);
        method(c, c"touchesBegan:withEvent:", touches_began as *const c_void, c"v@:@@");
        method(c, c"touchesMoved:withEvent:", touches_moved as *const c_void, c"v@:@@");
        method(c, c"touchesEnded:withEvent:", touches_ended as *const c_void, c"v@:@@");
        method(c, c"touchesCancelled:withEvent:", touches_ended as *const c_void, c"v@:@@");
        method(c, c"canBecomeFirstResponder", yes as *const c_void, c"c@:");
        method(c, c"hasText", yes as *const c_void, c"c@:");
        method(c, c"insertText:", insert_text as *const c_void, c"v@:@");
        method(c, c"deleteBackward", delete_backward as *const c_void, c"v@:");
        method(c, c"nrlTick:", tick as *const c_void, c"v@:@");
        let protocol = objc_getProtocol(c"UIKeyInput".as_ptr());
        if !protocol.is_null() {
            class_addProtocol(c, protocol);
        }
        objc_registerClassPair(c);
        c as usize
    }) as Id
}

fn delegate_class() -> Id {
    static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CLASS.get_or_init(|| unsafe {
        let c = objc_allocateClassPair(class(c"UIResponder"), c"NrlAppDelegate".as_ptr(), 0);
        method(c, c"application:didFinishLaunchingWithOptions:", did_finish_launching as *const c_void, c"c@:@@");
        let protocol = objc_getProtocol(c"UIApplicationDelegate".as_ptr());
        if !protocol.is_null() {
            class_addProtocol(c, protocol);
        }
        objc_registerClassPair(c);
        c as usize
    }) as Id
}

/// Runs the app until iOS ends it; never returns on success. The title and size are the system's to choose.
///
/// Safe area:
///
/// The drawing view is a subview of the controller's view and `tick` keeps its frame inside `safeAreaInsets`, so nothing
/// sits under the status bar, the notch or the home indicator. The controller's view is filled with the window's
/// background colour.
pub fn run<S: 'static>(
    options: WindowOptions,
    font: Font,
    state: S,
    view: impl FnMut(&S) -> Element<S> + 'static,
    update: Option<impl FnMut(&mut S) -> bool + 'static>,
) -> Result<(), String> {
    let mut ui = Ui::new(font);
    ui.title = options.title.clone();
    BACKGROUND.with(|c| c.set([options.background.r, options.background.g, options.background.b]));
    let app =
        Mounted { ui, state, view, update, background: options.background, clock: Instant::now(), size: (0.0, 0.0) };
    APP.with(|a| *a.borrow_mut() = Some(Box::new(app)));
    let _ = delegate_class();
    unsafe {
        let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
        let name = ns_string("NrlAppDelegate");
        UIApplicationMain(0, std::ptr::null_mut(), std::ptr::null_mut(), name);
        msg![pool, c"drain"; ()];
    }
    Ok(())
}

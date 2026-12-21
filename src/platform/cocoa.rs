//! A window on macOS (Cocoa), drawn by giving the content view's layer a `CGImage` of Nrl's pixmap. It talks to
//! AppKit through the Objective-C runtime and pulls events with `nextEventMatchingMask`. The content view is a
//! small runtime subclass, `NrlView`, so the input method can talk to it (`NSTextInputClient`) and VoiceOver can
//! find the accessibility elements built from Nrl's tree (`NrlElement`, an `NSAccessibilityElement`).
//! Current limit: IME and accessibility state is per thread, so one window at a time gets them; key it by view when an
//! app needs several windows.
//! Current limit: frames are drawn at 1x and the layer scales them on Retina screens; pass `backingScaleFactor` to the
//! renderer for sharp text there.

use crate::a11y::{Action, Role, Tree};
use crate::geometry::{Rect, point};
use crate::ui::{Event, FileDrop, Key, Modifiers};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;

pub(crate) type Id = *mut c_void;
pub(crate) type Sel = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NsRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NsRange {
    location: usize,
    length: usize,
}

const NOT_FOUND: usize = isize::MAX as usize;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn objc_getProtocol(name: *const c_char) -> Id;
    fn class_addMethod(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> i8;
    fn class_addProtocol(class: Id, protocol: Id) -> i8;
    fn sel_registerName(name: *const c_char) -> Sel;
    pub(crate) fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSPasteboardTypeString: Id;
    static NSAccessibilityFocusedUIElementChangedNotification: Id;
    fn NSAccessibilityPostNotification(element: Id, notification: Id);
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    static NSDefaultRunLoopMode: Id;
}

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

pub(crate) fn class(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

pub(crate) fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

// `[obj sel args...]` with the argument and return types spelled out, as objc_msgSend needs.
macro_rules! msg {
    ($obj:expr, $sel:expr $(, $a:expr => $t:ty)* ; $r:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> $r = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f($obj, sel($sel) $(, $a)*)
    }};
}
pub(crate) use msg;

/// An NSRect-returning message: x86_64 returns large structs through a hidden pointer.
unsafe fn rect(obj: Id, name: &CStr) -> NsRect {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut out = NsRect::default();
        let f: unsafe extern "C" fn(*mut NsRect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
        f(&mut out, obj, sel(name));
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        msg![obj, name; NsRect]
    }
}

/// An NSRect-returning message with one NSRect argument.
unsafe fn rect_with(obj: Id, name: &CStr, arg: NsRect) -> NsRect {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut out = NsRect::default();
        let f: unsafe extern "C" fn(*mut NsRect, Id, Sel, NsRect) =
            std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
        f(&mut out, obj, sel(name), arg);
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        msg![obj, name, arg => NsRect; NsRect]
    }
}

fn ns_string(text: &str) -> Id {
    let text = CString::new(text.replace('\0', "")).expect("no nul");
    unsafe { msg![class(c"NSString"), c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id] }
}

/// The text of an `NSString` or `NSAttributedString`.
unsafe fn rust_string(mut s: Id) -> String {
    unsafe {
        if s.is_null() {
            return String::new();
        }
        if msg![s, c"isKindOfClass:", class(c"NSAttributedString") => Id; i8] != 0 {
            s = msg![s, c"string"; Id];
        }
        let utf8: *const c_char = msg![s, c"UTF8String"; *const c_char];
        if utf8.is_null() { String::new() } else { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
    }
}

/// What the view's and elements' methods, called by AppKit, hand back to the event loop.
struct Shared {
    events: Vec<Event>,
    /// The text being composed, empty when none.
    marked: String,
    /// Where the caret is, in window pixels from the top left, for the candidate window.
    ime: Rect,
    window: Id,
    height: f64,
    /// The `NSArray` of top-level accessibility elements (retained).
    elements: Id,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new(Shared { events: Vec::new(), marked: String::new(), ime: Rect::default(), window: std::ptr::null_mut(), height: 0.0, elements: std::ptr::null_mut() });
}

fn push(e: Event) {
    SHARED.with(|s| s.borrow_mut().events.push(e));
}

extern "C" fn yes(_: Id, _: Sel) -> i8 {
    1
}

extern "C" fn insert_text(_: Id, _: Sel, text: Id, _: NsRange) {
    let text: String = unsafe { rust_string(text) }.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
    let was_marked = SHARED.with(|s| !std::mem::take(&mut s.borrow_mut().marked).is_empty());
    if was_marked {
        push(Event::Compose(String::new(), 0));
    }
    if !text.is_empty() {
        push(Event::Text(text));
    }
}

extern "C" fn set_marked_text(_: Id, _: Sel, text: Id, selected: NsRange, _: NsRange) {
    let text = unsafe { rust_string(text) };
    // The selection is in UTF-16 units; Nrl wants characters, so count the code points before it.
    let caret = text.encode_utf16().take(selected.location).filter(|u| !(0xdc00..0xe000).contains(u)).count();
    SHARED.with(|s| s.borrow_mut().marked = text.clone());
    push(Event::Compose(text, caret));
}

extern "C" fn unmark_text(_: Id, _: Sel) {
    let text = SHARED.with(|s| std::mem::take(&mut s.borrow_mut().marked));
    if !text.is_empty() {
        push(Event::Compose(String::new(), 0));
        push(Event::Text(text));
    }
}

extern "C" fn has_marked_text(_: Id, _: Sel) -> i8 {
    SHARED.with(|s| !s.borrow().marked.is_empty()) as i8
}

extern "C" fn marked_range(_: Id, _: Sel) -> NsRange {
    let len = SHARED.with(|s| s.borrow().marked.encode_utf16().count());
    if len == 0 { NsRange { location: NOT_FOUND, length: 0 } } else { NsRange { location: 0, length: len } }
}

extern "C" fn selected_range(_: Id, _: Sel) -> NsRange {
    NsRange { location: 0, length: 0 }
}

extern "C" fn valid_attributes(_: Id, _: Sel) -> Id {
    unsafe { msg![class(c"NSArray"), c"array"; Id] }
}

extern "C" fn no_substring(_: Id, _: Sel, _: NsRange, _: *mut NsRange) -> Id {
    std::ptr::null_mut()
}

extern "C" fn first_rect(_: Id, _: Sel, _: NsRange, _: *mut NsRange) -> NsRect {
    let (window, height, r) = SHARED.with(|s| {
        let s = s.borrow();
        (s.window, s.height, s.ime)
    });
    if window.is_null() {
        return NsRect::default();
    }
    let local = NsRect {
        x: r.x as f64,
        y: height - (r.y + r.height) as f64,
        w: r.width.max(1.0) as f64,
        h: r.height.max(1.0) as f64,
    };
    unsafe { rect_with(window, c"convertRectToScreen:", local) }
}

extern "C" fn character_index(_: Id, _: Sel, _: f64, _: f64) -> usize {
    NOT_FOUND
}

extern "C" fn do_command(_: Id, _: Sel, _: Sel) {}

extern "C" fn view_children(_: Id, _: Sel) -> Id {
    SHARED.with(|s| s.borrow().elements)
}

/// The Nrl node id an element was made for, kept in its accessibility identifier.
unsafe fn element_id(this: Id) -> Option<u64> {
    unsafe { rust_string(msg![this, c"accessibilityIdentifier"; Id]).parse().ok() }
}

extern "C" fn perform_press(this: Id, _: Sel) -> i8 {
    unsafe { element_id(this) }.map(|id| push(Event::Action(id, Action::Click))).is_some() as i8
}

extern "C" fn perform_increment(this: Id, _: Sel) -> i8 {
    unsafe { element_id(this) }.map(|id| push(Event::Action(id, Action::Increment))).is_some() as i8
}

extern "C" fn perform_decrement(this: Id, _: Sel) -> i8 {
    unsafe { element_id(this) }.map(|id| push(Event::Action(id, Action::Decrement))).is_some() as i8
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NsPoint {
    x: f64,
    y: f64,
}

/// The drag's point in the view, top-left origin, as Nrl counts it.
unsafe fn drag_point(sender: Id) -> crate::geometry::Point {
    let p: NsPoint = unsafe { msg![sender, c"draggingLocation"; NsPoint] };
    let height = SHARED.with(|s| s.borrow().height);
    crate::geometry::point(p.x as f32, height as f32 - p.y as f32)
}

/// The paths of the files on the drag's pasteboard.
unsafe fn dropped_paths(sender: Id) -> Vec<String> {
    unsafe {
        let board: Id = msg![sender, c"draggingPasteboard"; Id];
        let list: Id = msg![board, c"propertyListForType:", ns_string("NSFilenamesPboardType") => Id; Id];
        if list.is_null() {
            return Vec::new();
        }
        let n: usize = msg![list, c"count"; usize];
        (0..n).map(|i| rust_string(msg![list, c"objectAtIndex:", i => usize; Id])).collect()
    }
}

/// NSDragOperationCopy: the window takes the files as a copy.
const DRAG_COPY: usize = 1;

extern "C" fn drag_entered(_: Id, _: Sel, sender: Id) -> usize {
    push(Event::FileDrop(FileDrop::Enter(unsafe { drag_point(sender) })));
    DRAG_COPY
}

extern "C" fn drag_updated(_: Id, _: Sel, sender: Id) -> usize {
    push(Event::FileDrop(FileDrop::Over(unsafe { drag_point(sender) })));
    DRAG_COPY
}

extern "C" fn drag_exited(_: Id, _: Sel, _: Id) {
    push(Event::FileDrop(FileDrop::Leave));
}

extern "C" fn prepare_drop(_: Id, _: Sel, _: Id) -> i8 {
    1
}

extern "C" fn perform_drop(_: Id, _: Sel, sender: Id) -> i8 {
    let (at, files) = unsafe { (drag_point(sender), dropped_paths(sender)) };
    push(Event::FileDrop(FileDrop::Drop(at, files)));
    1
}

unsafe fn method(class: Id, name: &CStr, imp: *const c_void, types: &CStr) {
    unsafe { class_addMethod(class, sel(name), imp, types.as_ptr()) };
}

const RANGE: &str = "{_NSRange=QQ}";

fn view_class() -> Id {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe {
        let c = objc_allocateClassPair(class(c"NSView"), c"NrlView".as_ptr(), 0);
        let t = |s: String| CString::new(s).expect("no nul");
        method(c, c"acceptsFirstResponder", yes as *const c_void, c"c@:");
        method(c, c"insertText:replacementRange:", insert_text as *const c_void, &t(format!("v@:@{RANGE}")));
        method(
            c,
            c"setMarkedText:selectedRange:replacementRange:",
            set_marked_text as *const c_void,
            &t(format!("v@:@{RANGE}{RANGE}")),
        );
        method(c, c"unmarkText", unmark_text as *const c_void, c"v@:");
        method(c, c"hasMarkedText", has_marked_text as *const c_void, c"c@:");
        method(c, c"markedRange", marked_range as *const c_void, &t(format!("{RANGE}@:")));
        method(c, c"selectedRange", selected_range as *const c_void, &t(format!("{RANGE}@:")));
        method(c, c"validAttributesForMarkedText", valid_attributes as *const c_void, c"@@:");
        method(
            c,
            c"attributedSubstringForProposedRange:actualRange:",
            no_substring as *const c_void,
            &t(format!("@@:{RANGE}^{RANGE}")),
        );
        method(
            c,
            c"firstRectForCharacterRange:actualRange:",
            first_rect as *const c_void,
            &t(format!("{{CGRect={{CGPoint=dd}}{{CGSize=dd}}}}@:{RANGE}^{RANGE}")),
        );
        method(c, c"characterIndexForPoint:", character_index as *const c_void, c"Q@:{CGPoint=dd}");
        method(c, c"doCommandBySelector:", do_command as *const c_void, c"v@::");
        method(c, c"accessibilityChildren", view_children as *const c_void, c"@@:");
        method(c, c"draggingEntered:", drag_entered as *const c_void, c"Q@:@");
        method(c, c"draggingUpdated:", drag_updated as *const c_void, c"Q@:@");
        method(c, c"draggingExited:", drag_exited as *const c_void, c"v@:@");
        method(c, c"prepareForDragOperation:", prepare_drop as *const c_void, c"c@:@");
        method(c, c"performDragOperation:", perform_drop as *const c_void, c"c@:@");
        let protocol = objc_getProtocol(c"NSTextInputClient".as_ptr());
        if !protocol.is_null() {
            class_addProtocol(c, protocol);
        }
        objc_registerClassPair(c);
        c as usize
    }) as Id
}

fn element_class() -> Id {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| unsafe {
        let c = objc_allocateClassPair(class(c"NSAccessibilityElement"), c"NrlElement".as_ptr(), 0);
        method(c, c"accessibilityPerformPress", perform_press as *const c_void, c"c@:");
        method(c, c"accessibilityPerformIncrement", perform_increment as *const c_void, c"c@:");
        method(c, c"accessibilityPerformDecrement", perform_decrement as *const c_void, c"c@:");
        objc_registerClassPair(c);
        c as usize
    }) as Id
}

fn ax_role(role: Role) -> &'static str {
    match role {
        Role::Window | Role::Group | Role::Dialog | Role::ListItem => "AXGroup",
        Role::Text => "AXStaticText",
        Role::Image => "AXImage",
        Role::Button => "AXButton",
        Role::CheckBox | Role::Switch => "AXCheckBox",
        Role::RadioButton | Role::Tab => "AXRadioButton",
        Role::Slider => "AXSlider",
        Role::ComboBox => "AXPopUpButton",
        Role::MenuItem => "AXMenuItem",
        Role::List => "AXList",
        Role::TabList => "AXTabGroup",
        Role::TextField => "AXTextField",
        Role::TextArea => "AXTextArea",
        Role::Tooltip => "AXHelpTag",
        Role::ScrollArea => "AXScrollArea",
    }
}

const LEFT_DOWN: usize = 1;
const LEFT_UP: usize = 2;
const MOVED: usize = 5;
const LEFT_DRAGGED: usize = 6;
const KEY_DOWN: usize = 10;
const FLAGS_CHANGED: usize = 12;
const SCROLL: usize = 22;
const MAGNIFY: usize = 30;

pub struct Cocoa {
    app: Id,
    window: Id,
    layer: Id,
    view: Id,
    mods: Modifiers,
    pub width: u32,
    pub height: u32,
}

impl Cocoa {
    pub fn open(title: &str, width: u32, height: u32) -> Result<Cocoa, String> {
        unsafe {
            let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
            let app: Id = msg![class(c"NSApplication"), c"sharedApplication"; Id];
            if app.is_null() {
                return Err("AppKit is not available".into());
            }
            // regular app with a Dock icon
            msg![app, c"setActivationPolicy:", 0isize => isize; i8];
            msg![app, c"finishLaunching"; ()];
            let frame = NsRect { x: 0.0, y: 0.0, w: width as f64, h: height as f64 };
            let window: Id = msg![class(c"NSWindow"), c"alloc"; Id];
            // Titled, closable, miniaturizable and resizable; buffered backing.
            let window: Id = msg![window, c"initWithContentRect:styleMask:backing:defer:", frame => NsRect, 15usize => usize, 2usize => usize, 0i8 => i8; Id];
            if window.is_null() {
                return Err("NSWindow could not be created".into());
            }
            msg![window, c"setReleasedWhenClosed:", 0i8 => i8; ()];
            msg![window, c"setAcceptsMouseMovedEvents:", 1i8 => i8; ()];
            let title = CString::new(title.replace('\0', "")).expect("no nul");
            let title: Id = msg![class(c"NSString"), c"stringWithUTF8String:", title.as_ptr() => *const c_char; Id];
            msg![window, c"setTitle:", title => Id; ()];
            msg![window, c"center"; ()];
            msg![window, c"makeKeyAndOrderFront:", std::ptr::null_mut() => Id; ()];
            msg![app, c"activateIgnoringOtherApps:", 1i8 => i8; ()];
            let view: Id = msg![view_class(), c"alloc"; Id];
            let view: Id = msg![view, c"initWithFrame:", frame => NsRect; Id];
            msg![window, c"setContentView:", view => Id; ()];
            let backdrop: Id = msg![class(c"NSColor"), c"windowBackgroundColor"; Id];
            msg![window, c"setBackgroundColor:", backdrop => Id; ()];
            msg![window, c"makeFirstResponder:", view => Id; i8];
            msg![view, c"setWantsLayer:", 1i8 => i8; ()];
            let file_type = ns_string("NSFilenamesPboardType");
            let types: Id = msg![class(c"NSArray"), c"arrayWithObject:", file_type => Id; Id];
            msg![view, c"registerForDraggedTypes:", types => Id; ()];
            let layer: Id = msg![view, c"layer"; Id];
            msg![pool, c"drain"; ()];
            SHARED.with(|s| {
                let mut s = s.borrow_mut();
                s.window = window;
                s.height = height as f64;
            });
            Ok(Cocoa { app, window, layer, view, mods: Modifiers::default(), width, height })
        }
    }

    /// Shows or removes the title bar; the traffic lights stay over the page.
    pub fn set_decorations(&mut self, on: bool) {
        unsafe {
            let mask = msg![self.window, c"styleMask"; usize];
            let full_size = 1usize << 15;
            msg![self.window, c"setStyleMask:", if on { mask & !full_size } else { mask | full_size } => usize; ()];
            msg![self.window, c"setTitlebarAppearsTransparent:", i8::from(!on) => i8; ()];
            msg![self.window, c"setTitleVisibility:", isize::from(!on) => isize; ()];
        }
    }

    /// Moves the window with the pointer while the button stays down.
    pub fn start_drag(&mut self) {
        unsafe {
            let event: Id = msg![self.app, c"currentEvent"; Id];
            if !event.is_null() {
                msg![self.window, c"performWindowDragWithEvent:", event => Id; ()];
            }
        }
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        unsafe {
            if (msg![self.window, c"styleMask"; usize] & (1 << 14) != 0) != on {
                msg![self.window, c"toggleFullScreen:", std::ptr::null_mut() => Id; ()];
            }
        }
    }

    pub fn set_title(&mut self, title: &str) {
        let title = CString::new(title.replace('\0', "")).expect("no nul");
        unsafe {
            let title: Id = msg![class(c"NSString"), c"stringWithUTF8String:", title.as_ptr() => *const c_char; Id];
            msg![self.window, c"setTitle:", title => Id; ()];
        }
    }

    /// The window and its layer stop being opaque, so pixels with alpha 0 show what is behind the window.
    /// Current limit: Cocoa scale, pointer shape, min size and resizable are not wired yet; they report unsupported.
    pub fn scale(&self) -> f32 {
        1.0
    }

    pub fn set_cursor(&mut self, _cursor: crate::platform::Cursor) -> bool {
        false
    }

    pub fn set_min_size(&mut self, _min: Option<(u32, u32)>) -> bool {
        false
    }

    pub fn set_resizable(&mut self, _on: bool) -> bool {
        false
    }

    pub fn set_file_drop(&mut self, _on: bool) -> bool {
        false
    }

    pub fn native_handle(&self) -> Option<(u32, u64)> {
        Some((3, self.window as usize as u64))
    }

    pub fn set_transparent(&mut self, on: bool) -> bool {
        unsafe {
            msg![self.window, c"setOpaque:", (!on) as i8 => i8; ()];
            let color: Id = if on {
                msg![class(c"NSColor"), c"clearColor"; Id]
            } else {
                msg![class(c"NSColor"), c"windowBackgroundColor"; Id]
            };
            msg![self.window, c"setBackgroundColor:", color => Id; ()];
            msg![self.layer, c"setOpaque:", (!on) as i8 => i8; ()];
        }
        true
    }

    /// Shows BGRA pixels (premultiplied) of the window's size.
    /// Current limit: Cocoa shows the whole frame for a rectangle too; upgrade by updating only that part of the layer.
    pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, _rect: (u32, u32, u32, u32)) {
        self.present(bgra, width, height);
    }

    pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
        if bgra.len() < width as usize * height as usize * 4 {
            return;
        }
        unsafe {
            let space = CGColorSpaceCreateDeviceRGB();
            // Premultiplied alpha first, 32-bit little endian: B, G, R, A in memory.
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
            // The image copies the pixels, so the caller's buffer is free again once this returns.
            let image = CGBitmapContextCreateImage(ctx);
            CGContextRelease(ctx);
            if image.is_null() {
                return;
            }
            let transaction = class(c"CATransaction");
            msg![transaction, c"begin"; ()];
            msg![transaction, c"setDisableActions:", 1i8 => i8; ()];
            msg![self.layer, c"setContents:", image => Id; ()];
            msg![transaction, c"commit"; ()];
            CGImageRelease(image);
        }
    }

    unsafe fn next(&self, until: Id, dequeue: bool) -> Id {
        unsafe {
            msg![self.app, c"nextEventMatchingMask:untilDate:inMode:dequeue:", usize::MAX => usize, until => Id, NSDefaultRunLoopMode => Id, dequeue as i8 => i8; Id]
        }
    }

    /// Waits up to `ms` milliseconds for events; true when some are queued.
    pub fn wait(&mut self, ms: i32) -> bool {
        unsafe {
            let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
            let until: Id =
                msg![class(c"NSDate"), c"dateWithTimeIntervalSinceNow:", ms.max(0) as f64 / 1000.0 => f64; Id];
            let some = !self.next(until, false).is_null();
            msg![pool, c"drain"; ()];
            some
        }
    }

    /// The next events; waits for one when `block` and none are queued. `None` when the window was closed.
    pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
        let mut out = Vec::new();
        unsafe {
            let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
            loop {
                let until: Id = if block && out.is_empty() {
                    msg![class(c"NSDate"), c"distantFuture"; Id]
                } else {
                    msg![class(c"NSDate"), c"distantPast"; Id]
                };
                let event = self.next(until, true);
                if event.is_null() {
                    break;
                }
                let kind: usize = msg![event, c"type"; usize];
                let ours = {
                    let w: Id = msg![event, c"window"; Id];
                    w == self.window
                };
                let before = out.len();
                if ours {
                    self.translate(event, kind, &mut out);
                    out.extend(SHARED.with(|s| std::mem::take(&mut s.borrow_mut().events)));
                }
                // Key presses go to the input method through `interpretKeyEvents`, not the responder chain.
                if !(ours && kind == KEY_DOWN) {
                    msg![self.app, c"sendEvent:", event => Id; ()];
                }
                msg![self.app, c"updateWindows"; ()];
                // A click on the close button arrives as an event with nothing for us; check after each.
                if before == out.len() && !self.open_still() {
                    break;
                }
            }
            msg![pool, c"drain"; ()];
            if !self.open_still() {
                return None;
            }
            let view: Id = msg![self.window, c"contentView"; Id];
            let r = rect(view, c"frame");
            let (w, h) = (r.w.round() as u32, r.h.round() as u32);
            if (w, h) != (self.width, self.height) && w > 0 && h > 0 {
                (self.width, self.height) = (w, h);
                SHARED.with(|s| s.borrow_mut().height = h as f64);
                out.push(Event::Resize(w as f32, h as f32));
            }
        }
        out.extend(SHARED.with(|s| std::mem::take(&mut s.borrow_mut().events)));
        Some(out)
    }

    /// Closing hides the window; a miniaturized one is hidden as well but still open.
    unsafe fn open_still(&self) -> bool {
        unsafe { msg![self.window, c"isVisible"; i8] != 0 || msg![self.window, c"isMiniaturized"; i8] != 0 }
    }

    unsafe fn translate(&mut self, event: Id, kind: usize, out: &mut Vec<Event>) {
        unsafe {
            // Window coordinates start at the bottom left of the content area.
            let at = || {
                #[repr(C)]
                struct P(f64, f64);
                let p: P = msg![event, c"locationInWindow"; P];
                point(p.0 as f32, self.height as f32 - p.1 as f32)
            };
            if matches!(kind, LEFT_DOWN | LEFT_UP | MOVED | LEFT_DRAGGED | KEY_DOWN | FLAGS_CHANGED | SCROLL) {
                let flags: usize = msg![event, c"modifierFlags"; usize];
                let mods = Modifiers {
                    shift: flags & 1 << 17 != 0,
                    ctrl: flags & 1 << 18 != 0,
                    alt: flags & 1 << 19 != 0,
                    meta: flags & 1 << 20 != 0,
                };
                if mods != self.mods {
                    self.mods = mods;
                    out.push(Event::Modifiers(mods));
                }
            }
            match kind {
                LEFT_DOWN => out.push(Event::MouseDown(at())),
                LEFT_UP => out.push(Event::MouseUp(at())),
                MOVED | LEFT_DRAGGED => out.push(Event::MouseMove(at())),
                SCROLL => {
                    let dy: f64 = msg![event, c"scrollingDeltaY"; f64];
                    // Trackpads report points, wheels report lines; content follows the fingers, so up is negative.
                    let precise: i8 = msg![event, c"hasPreciseScrollingDeltas"; i8];
                    let lines = if precise != 0 { dy / 10.0 } else { dy };
                    if lines != 0.0 {
                        out.push(Event::Scroll(at(), -lines as f32));
                    }
                }
                MAGNIFY => {
                    let m: f64 = msg![event, c"magnification"; f64];
                    out.push(Event::Pinch(at(), 1.0 + m as f32));
                }
                KEY_DOWN => {
                    let code: u16 = msg![event, c"keyCode"; u16];
                    let composing = SHARED.with(|s| !s.borrow().marked.is_empty());
                    let key = match code {
                        51 => Some(Key::Backspace),
                        117 => Some(Key::Delete),
                        36 | 76 => Some(Key::Enter),
                        123 => Some(Key::Left),
                        124 => Some(Key::Right),
                        126 => Some(Key::Up),
                        125 => Some(Key::Down),
                        116 => Some(Key::PageUp),
                        121 => Some(Key::PageDown),
                        115 => Some(Key::Home),
                        119 => Some(Key::End),
                        48 => Some(Key::Tab),
                        53 => Some(Key::Escape),
                        _ if self.mods.meta || self.mods.ctrl => {
                            let chars: Id = msg![event, c"charactersIgnoringModifiers"; Id];
                            rust_string(chars)
                                .chars()
                                .next()
                                .filter(|c| c.is_ascii_alphanumeric())
                                .map(|c| Key::Char(c.to_ascii_lowercase()))
                        }
                        _ => None,
                    };
                    // While composing, every key belongs to the input method.
                    if let Some(k) = key.filter(|_| !composing) {
                        out.push(Event::Key(k));
                        return;
                    }
                    let list: Id = msg![class(c"NSArray"), c"arrayWithObject:", event => Id; Id];
                    msg![self.view, c"interpretKeyEvents:", list => Id; ()];
                }
                _ => {}
            }
        }
    }
}

impl Cocoa {
    pub fn clipboard(&mut self) -> Option<String> {
        unsafe {
            let board: Id = msg![class(c"NSPasteboard"), c"generalPasteboard"; Id];
            let text: Id = msg![board, c"stringForType:", NSPasteboardTypeString => Id; Id];
            (!text.is_null()).then(|| rust_string(text))
        }
    }

    pub fn set_clipboard(&mut self, text: &str) {
        unsafe {
            let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
            let board: Id = msg![class(c"NSPasteboard"), c"generalPasteboard"; Id];
            msg![board, c"clearContents"; isize];
            msg![board, c"setString:forType:", ns_string(text) => Id, NSPasteboardTypeString => Id; i8];
            msg![pool, c"drain"; ()];
        }
    }

    /// Where the candidate window should sit.
    pub fn set_ime_area(&mut self, r: Rect) {
        SHARED.with(|s| s.borrow_mut().ime = r);
    }

    /// Rebuilds the accessibility elements VoiceOver sees from `tree`.
    pub fn set_accessibility(&mut self, tree: &Tree) {
        unsafe {
            let pool: Id = msg![class(c"NSAutoreleasePool"), c"new"; Id];
            let height = self.height as f64;
            let mut elements: Vec<Id> = vec![std::ptr::null_mut(); tree.nodes.len()];
            for (i, n) in tree.nodes.iter().enumerate().skip(1) {
                let e: Id = msg![element_class(), c"alloc"; Id];
                let e: Id = msg![e, c"init"; Id];
                msg![e, c"autorelease"; Id];
                msg![e, c"setAccessibilityElement:", 1i8 => i8; ()];
                msg![e, c"setAccessibilityRole:", ns_string(ax_role(n.role)) => Id; ()];
                if n.role == Role::Switch {
                    msg![e, c"setAccessibilitySubrole:", ns_string("AXSwitch") => Id; ()];
                }
                msg![e, c"setAccessibilityLabel:", ns_string(&n.name) => Id; ()];
                msg![e, c"setAccessibilityIdentifier:", ns_string(&n.id.to_string()) => Id; ()];
                msg![e, c"setAccessibilityEnabled:", (!n.semantics.disabled) as i8 => i8; ()];
                msg![e, c"setAccessibilityFocused:", n.focused as i8 => i8; ()];
                msg![e, c"setAccessibilitySelected:", n.semantics.selected as i8 => i8; ()];
                if let Some(c) = n.semantics.checked {
                    let number: Id = msg![class(c"NSNumber"), c"numberWithInt:", c as i32 => i32; Id];
                    msg![e, c"setAccessibilityValue:", number => Id; ()];
                } else if let Some((v, min, max)) = n.semantics.range {
                    let number = |x: f32| -> Id { msg![class(c"NSNumber"), c"numberWithDouble:", x as f64 => f64; Id] };
                    msg![e, c"setAccessibilityValue:", number(v) => Id; ()];
                    msg![e, c"setAccessibilityMinValue:", number(min) => Id; ()];
                    msg![e, c"setAccessibilityMaxValue:", number(max) => Id; ()];
                } else if let Some(v) = &n.semantics.value {
                    msg![e, c"setAccessibilityValue:", ns_string(v) => Id; ()];
                }
                // Frames are relative to the parent, measured from the bottom left as AppKit does.
                let b = n.bounds;
                let p = n.parent.filter(|p| *p != 0).map(|p| tree.nodes[p].bounds);
                let y = match p {
                    Some(p) => (p.y + p.height - b.y - b.height) as f64,
                    None => height - (b.y + b.height) as f64,
                };
                let x = p.map_or(b.x, |p| b.x - p.x) as f64;
                msg![e, c"setAccessibilityFrameInParentSpace:", NsRect { x, y, w: b.width as f64, h: b.height as f64 } => NsRect; ()];
                elements[i] = e;
            }
            for (i, n) in tree.nodes.iter().enumerate() {
                let children: Id = msg![class(c"NSMutableArray"), c"array"; Id];
                let parent = if i == 0 { self.view } else { elements[i] };
                for &c in &n.children {
                    msg![children, c"addObject:", elements[c] => Id; ()];
                    msg![elements[c], c"setAccessibilityParent:", parent => Id; ()];
                }
                if i == 0 {
                    msg![children, c"retain"; Id];
                    let old = SHARED.with(|s| std::mem::replace(&mut s.borrow_mut().elements, children));
                    if !old.is_null() {
                        msg![old, c"release"; ()];
                    }
                } else {
                    msg![elements[i], c"setAccessibilityChildren:", children => Id; ()];
                }
            }
            if let Some(f) = tree.focus.filter(|f| *f != 0) {
                NSAccessibilityPostNotification(elements[f], NSAccessibilityFocusedUIElementChangedNotification);
            }
            msg![pool, c"drain"; ()];
        }
    }
}

impl Drop for Cocoa {
    fn drop(&mut self) {
        unsafe {
            let elements = SHARED.with(|s| {
                let mut s = s.borrow_mut();
                s.window = std::ptr::null_mut();
                s.events.clear();
                std::mem::replace(&mut s.elements, std::ptr::null_mut())
            });
            if !elements.is_null() {
                msg![elements, c"release"; ()];
            }
            msg![self.window, c"close"; ()];
            msg![self.view, c"release"; ()];
            msg![self.window, c"release"; ()];
        }
    }
}

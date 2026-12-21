//! A window on X11 (and XWayland), drawn with `XPutImage` from Nrl's pixmap. `libX11.so.6` is opened at run time
//! with `dlopen`, so building Nrl needs no X11 headers or libraries, and a machine without X11 gets a clear error.
//! Text arrives through XIM (so input methods for Chinese, Japanese and Korean work), the clipboard is the
//! `CLIPBOARD` selection with `UTF8_STRING`, and accessibility goes out over AT-SPI (see `atspi.rs`).
//! Current limit: the input method draws its own composition window (root style) instead of composing inline, no INCR
//! transfers (clipboard text over ~256 KB), and no XInput2 touch; add them when users ask.

use crate::geometry::{Rect, point};
use crate::ui::{Event, Key, Modifiers};
use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};

type Display = c_void;
type Window = c_ulong;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;

/// NetBSD's loader does not search where it keeps X11, hence the full path.
const LIBX11: [&std::ffi::CStr; 3] = [c"libX11.so.6", c"libX11.so", c"/usr/X11R7/lib/libX11.so"];

fn libx11() -> Option<*mut c_void> {
    LIBX11.iter().map(|n| unsafe { dlopen(n.as_ptr(), RTLD_NOW) }).find(|h| !h.is_null())
}

#[cfg(target_os = "linux")]
const LC_CTYPE: c_int = 0;
/// on the BSDs 0 is LC_ALL
#[cfg(not(target_os = "linux"))]
const LC_CTYPE: c_int = 2;

/// `poll`'s `nfds_t`.
#[cfg(target_os = "linux")]
pub(super) type NFds = c_ulong;
#[cfg(not(target_os = "linux"))]
pub(super) type NFds = c_uint;

macro_rules! xlib {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Xlib { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Xlib {
            fn load() -> Result<Xlib, String> {
                let library = libx11().ok_or("libX11 is not installed")?;
                Ok(Xlib { $($name: unsafe {
                    let symbol = dlsym(library, concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                    if symbol.is_null() { return Err(format!("libX11 has no {}", stringify!($name))); }
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol)
                },)* })
            }
        }
    };
}

xlib! {
    XOpenDisplay: fn(*const c_char) -> *mut Display;
    XDefaultScreen: fn(*mut Display) -> c_int;
    XRootWindow: fn(*mut Display, c_int) -> Window;
    XDefaultVisual: fn(*mut Display, c_int) -> *mut c_void;
    XDefaultDepth: fn(*mut Display, c_int) -> c_int;
    XDefaultGC: fn(*mut Display, c_int) -> *mut c_void;
    XCreateSimpleWindow: fn(*mut Display, Window, c_int, c_int, c_uint, c_uint, c_uint, c_ulong, c_ulong) -> Window;
    XSelectInput: fn(*mut Display, Window, c_long) -> c_int;
    XStoreName: fn(*mut Display, Window, *const c_char) -> c_int;
    XMapWindow: fn(*mut Display, Window) -> c_int;
    XInternAtom: fn(*mut Display, *const c_char, c_int) -> c_ulong;
    XSetWMProtocols: fn(*mut Display, Window, *mut c_ulong, c_int) -> c_int;
    XNextEvent: fn(*mut Display, *mut XEvent) -> c_int;
    XPending: fn(*mut Display) -> c_int;
    XConnectionNumber: fn(*mut Display) -> c_int;
    XCreateImage: fn(*mut Display, *mut c_void, c_uint, c_int, c_int, *mut c_char, c_uint, c_uint, c_int, c_int) -> *mut XImage;
    XPutImage: fn(*mut Display, Window, *mut c_void, *mut XImage, c_int, c_int, c_int, c_int, c_uint, c_uint) -> c_int;
    XFree: fn(*mut c_void) -> c_int;
    XFlush: fn(*mut Display) -> c_int;
    XLookupString: fn(*mut XEvent, *mut c_char, c_int, *mut c_ulong, *mut c_void) -> c_int;
    XDestroyWindow: fn(*mut Display, Window) -> c_int;
    XCloseDisplay: fn(*mut Display) -> c_int;
    XSetSelectionOwner: fn(*mut Display, c_ulong, Window, c_ulong) -> c_int;
    XGetSelectionOwner: fn(*mut Display, c_ulong) -> Window;
    XConvertSelection: fn(*mut Display, c_ulong, c_ulong, c_ulong, Window, c_ulong) -> c_int;
    XCheckTypedWindowEvent: fn(*mut Display, Window, c_int, *mut XEvent) -> c_int;
    XGetWindowProperty: fn(*mut Display, Window, c_ulong, c_long, c_long, c_int, c_ulong, *mut c_ulong, *mut c_int, *mut c_ulong, *mut c_ulong, *mut *mut u8) -> c_int;
    XChangeProperty: fn(*mut Display, Window, c_ulong, c_ulong, c_int, c_int, *const u8, c_int) -> c_int;
    XQueryPointer: fn(*mut Display, Window, *mut Window, *mut Window, *mut c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_uint) -> c_int;
    XUngrabPointer: fn(*mut Display, c_ulong) -> c_int;
    XSendEvent: fn(*mut Display, Window, c_int, c_long, *mut XEvent) -> c_int;
    XFilterEvent: fn(*mut XEvent, Window) -> c_int;
    XOpenIM: fn(*mut Display, *mut c_void, *mut c_char, *mut c_char) -> *mut c_void;
    Xutf8LookupString: fn(*mut c_void, *mut XEvent, *mut c_char, c_int, *mut c_ulong, *mut c_int) -> c_int;
    XSetICFocus: fn(*mut c_void) -> ();
    XSetLocaleModifiers: fn(*const c_char) -> *mut c_char;
}

/// Xlib's event union: 24 longs.
#[repr(C)]
pub struct XEvent {
    words: [c_long; 24],
}

#[repr(C)]
pub struct XImage {
    width: c_int,
    height: c_int,
    xoffset: c_int,
    format: c_int,
    data: *mut c_char,
}

impl XEvent {
    fn kind(&self) -> c_int {
        self.words[0] as c_int
    }

    /// The `int` at byte `offset` of the event.
    fn int(&self, offset: usize) -> c_int {
        let bytes: &[u8; 192] = unsafe { &*(self.words.as_ptr() as *const [u8; 192]) };
        c_int::from_ne_bytes(bytes[offset..offset + 4].try_into().expect("4 bytes"))
    }

    /// The `long`-sized field at byte `offset` (8-aligned).
    fn long(&self, offset: usize) -> c_ulong {
        self.words[offset / 8] as c_ulong
    }

    fn set_long(&mut self, offset: usize, v: c_ulong) {
        self.words[offset / 8] = v as c_long;
    }
}

const KEY_PRESS: c_int = 2;
const BUTTON_PRESS: c_int = 4;
const BUTTON_RELEASE: c_int = 5;
const MOTION_NOTIFY: c_int = 6;
const EXPOSE: c_int = 12;
const CONFIGURE_NOTIFY: c_int = 22;
const CLIENT_MESSAGE: c_int = 33;
const SELECTION_CLEAR: c_int = 29;
const SELECTION_REQUEST: c_int = 30;
const SELECTION_NOTIFY: c_int = 31;
const MASKS: c_long = (1 << 0) | (1 << 2) | (1 << 3) | (1 << 6) | (1 << 15) | (1 << 17);

pub struct X11 {
    x: Xlib,
    display: *mut Display,
    screen: c_int,
    window: Window,
    delete: c_ulong,
    /// CLIPBOARD, UTF8_STRING, TARGETS and the property selections are delivered to.
    atoms: [c_ulong; 4],
    /// The text we offer while we own the clipboard.
    offered: Option<String>,
    ic: *mut c_void,
    mods: Modifiers,
    atspi: Option<super::atspi::Bridge>,
    pub width: u32,
    pub height: u32,
}

/// An input context for `window` on the display's input method, or null when there is none.
unsafe fn input_context(x: &Xlib, display: *mut Display, window: Window) -> *mut c_void {
    unsafe extern "C" {
        fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    }
    unsafe {
        // LC_CTYPE from the environment, so XIM knows the encoding
        setlocale(LC_CTYPE, c"".as_ptr());
        (x.XSetLocaleModifiers)(c"".as_ptr());
        let im = (x.XOpenIM)(display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if im.is_null() {
            return std::ptr::null_mut();
        }
        let symbol = libx11().map_or(std::ptr::null_mut(), |library| dlsym(library, c"XCreateIC".as_ptr()));
        if symbol.is_null() {
            return std::ptr::null_mut();
        }
        let create: unsafe extern "C" fn(*mut c_void, ...) -> *mut c_void = std::mem::transmute(symbol);
        // XIMPreeditNothing | XIMStatusNothing: the input method shows composition in its own window.
        let ic = create(
            im,
            c"inputStyle".as_ptr(),
            0x0008 as c_long | 0x0400,
            c"clientWindow".as_ptr(),
            window,
            c"focusWindow".as_ptr(),
            window,
            std::ptr::null_mut::<c_void>(),
        );
        if !ic.is_null() {
            (x.XSetICFocus)(ic);
        }
        ic
    }
}

impl X11 {
    pub fn open(title: &str, width: u32, height: u32) -> Result<X11, String> {
        let x = Xlib::load()?;
        unsafe {
            let display = (x.XOpenDisplay)(std::ptr::null());
            if display.is_null() {
                return Err("no X11 display (is DISPLAY set?)".into());
            }
            let screen = (x.XDefaultScreen)(display);
            if (x.XDefaultDepth)(display, screen) < 24 {
                return Err("the X11 screen has fewer than 24 bits per pixel".into());
            }
            let canvas = crate::theme::LIGHT.canvas;
            let channel = |v: f32| (v * 255.0).round() as c_ulong;
            let pixel = (channel(canvas.r) << 16) | (channel(canvas.g) << 8) | channel(canvas.b);
            let window =
                (x.XCreateSimpleWindow)(display, (x.XRootWindow)(display, screen), 0, 0, width, height, 0, 0, pixel);
            (x.XSelectInput)(display, window, MASKS);
            let name = CString::new(title.replace('\0', "")).expect("no nul");
            (x.XStoreName)(display, window, name.as_ptr());
            let protocol = CString::new("WM_DELETE_WINDOW").expect("no nul");
            let mut delete = (x.XInternAtom)(display, protocol.as_ptr(), 0);
            (x.XSetWMProtocols)(display, window, &mut delete, 1);
            (x.XMapWindow)(display, window);
            (x.XFlush)(display);
            let atom = |n: &std::ffi::CStr| (x.XInternAtom)(display, n.as_ptr(), 0);
            let atoms = [atom(c"CLIPBOARD"), atom(c"UTF8_STRING"), atom(c"TARGETS"), atom(c"NRL_SELECTION")];
            let ic = input_context(&x, display, window);
            Ok(X11 {
                x,
                display,
                screen,
                window,
                delete,
                atoms,
                offered: None,
                ic,
                mods: Modifiers::default(),
                atspi: super::atspi::Bridge::connect(title),
                width,
                height,
            })
        }
    }

    fn atom(&self, name: &std::ffi::CStr) -> c_ulong {
        unsafe { (self.x.XInternAtom)(self.display, name.as_ptr(), 0) }
    }

    /// Asks the window manager for something, as a client message to the root window.
    fn ask_manager(&mut self, message: &std::ffi::CStr, data: [c_long; 5]) {
        let mut event = XEvent { words: [0; 24] };
        // XClientMessageEvent: type, serial, send_event, display, window, message_type, format, data.
        event.words[0] = 33;
        event.words[3] = self.display as c_long;
        event.words[4] = self.window as c_long;
        event.words[5] = self.atom(message) as c_long;
        event.words[6] = 32;
        event.words[7..12].copy_from_slice(&data);
        unsafe {
            let root = (self.x.XRootWindow)(self.display, self.screen);
            (self.x.XSendEvent)(self.display, root, 0, (1 << 19) | (1 << 20), &mut event);
            (self.x.XFlush)(self.display);
        }
    }

    /// Shows or removes the title bar (the Motif hint window managers read).
    pub fn set_decorations(&mut self, on: bool) {
        let property = self.atom(c"_MOTIF_WM_HINTS");
        let hints: [c_long; 5] = [2, 0, c_long::from(on), 0, 0];
        unsafe {
            (self.x.XChangeProperty)(
                self.display,
                self.window,
                property,
                property,
                32,
                0,
                hints.as_ptr() as *const u8,
                5,
            );
            (self.x.XFlush)(self.display);
        }
    }

    /// Hands the pressed pointer to the window manager, which moves the window until release.
    pub fn start_drag(&mut self) {
        let (mut root, mut child, mut x, mut y, mut wx, mut wy, mut mask) = (0, 0, 0, 0, 0, 0, 0);
        unsafe {
            (self.x.XQueryPointer)(
                self.display,
                self.window,
                &mut root,
                &mut child,
                &mut x,
                &mut y,
                &mut wx,
                &mut wy,
                &mut mask,
            );
            (self.x.XUngrabPointer)(self.display, 0);
        }
        // _NET_WM_MOVERESIZE_MOVE with button 1, from a normal application.
        self.ask_manager(c"_NET_WM_MOVERESIZE", [x as c_long, y as c_long, 8, 1, 1]);
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        let state = self.atom(c"_NET_WM_STATE_FULLSCREEN") as c_long;
        self.ask_manager(c"_NET_WM_STATE", [c_long::from(on), state, 0, 1, 0]);
    }

    pub fn set_title(&mut self, title: &str) {
        let name = CString::new(title.replace('\0', "")).expect("no nul");
        unsafe {
            (self.x.XStoreName)(self.display, self.window, name.as_ptr());
            (self.x.XFlush)(self.display);
        }
    }

    /// Shows BGRA pixels (premultiplied) of the window's size.
    /// Current limit: X11 shows the whole frame for a rectangle too; upgrade by putting only that part with XPutImage's offsets.
    pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, _rect: (u32, u32, u32, u32)) {
        self.present(bgra, width, height);
    }

    pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
        unsafe {
            let visual = (self.x.XDefaultVisual)(self.display, self.screen);
            let image = (self.x.XCreateImage)(
                self.display,
                visual,
                24,
                2,
                0,
                bgra.as_mut_ptr() as *mut c_char,
                width,
                height,
                32,
                0,
            );
            if image.is_null() {
                return;
            }
            (self.x.XPutImage)(
                self.display,
                self.window,
                (self.x.XDefaultGC)(self.display, self.screen),
                image,
                0,
                0,
                0,
                0,
                width,
                height,
            );
            // The pixels belong to the caller: detach them before freeing the image header.
            (*image).data = std::ptr::null_mut();
            (self.x.XFree)(image as *mut c_void);
            (self.x.XFlush)(self.display);
        }
    }

    /// The clipboard's text: ours if we own it, else asked from the owner (waiting up to half a second).
    pub fn clipboard(&mut self) -> Option<String> {
        let [clipboard, utf8, _, property] = self.atoms;
        unsafe {
            if (self.x.XGetSelectionOwner)(self.display, clipboard) == self.window {
                return self.offered.clone();
            }
            (self.x.XConvertSelection)(self.display, clipboard, utf8, property, self.window, 0);
            (self.x.XFlush)(self.display);
            let mut event = XEvent { words: [0; 24] };
            let start = std::time::Instant::now();
            while (self.x.XCheckTypedWindowEvent)(self.display, self.window, SELECTION_NOTIFY, &mut event) == 0 {
                if start.elapsed().as_millis() > 500 {
                    return None;
                }
                self.wait(20);
            }
            if event.long(56) == 0 {
                return None;
            }
            let (mut kind, mut format, mut items, mut after, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
            (self.x.XGetWindowProperty)(
                self.display,
                self.window,
                property,
                0,
                1 << 16,
                1,
                0,
                &mut kind,
                &mut format,
                &mut items,
                &mut after,
                &mut data,
            );
            if data.is_null() {
                return None;
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(data, items as usize)).into_owned();
            (self.x.XFree)(data as *mut c_void);
            Some(text)
        }
    }

    pub fn set_file_drop(&mut self, _on: bool) -> bool {
        false
    }

    #[allow(clippy::unnecessary_cast)]
    pub fn native_handle(&self) -> Option<(u32, u64)> {
        Some((2, self.window as u64))
    }

    /// Current limit: the window uses the default 24-bit visual; a 32-bit ARGB visual with its own colormap would make it
    /// transparent, and the frame would need XPutImage at depth 32. Until then the window stays opaque.
    pub fn set_transparent(&mut self, _on: bool) -> bool {
        false
    }

    /// Current limit: X11 window scale, pointer shape, min size and resizable are not wired yet; they report unsupported.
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

    /// Owns the clipboard with `text`; other apps get it through selection requests answered in `events`.
    pub fn set_clipboard(&mut self, text: &str) {
        self.offered = Some(text.to_string());
        unsafe {
            (self.x.XSetSelectionOwner)(self.display, self.atoms[0], self.window, 0);
            (self.x.XFlush)(self.display);
        }
    }

    /// The input method places its windows itself in root style; nothing to do.
    pub fn set_ime_area(&mut self, _r: Rect) {}

    pub fn set_accessibility(&mut self, tree: &crate::a11y::Tree) {
        if let Some(b) = self.atspi.as_mut() {
            b.update(tree);
        }
    }

    /// Answers another app asking for our clipboard.
    unsafe fn answer(&mut self, request: &XEvent) {
        let [_, utf8, targets, _] = self.atoms;
        let (requestor, selection, target, mut property, time) =
            (request.long(40), request.long(48), request.long(56), request.long(64), request.long(72));
        unsafe {
            match (&self.offered, target) {
                (Some(text), t) if t == utf8 || t == 31 => {
                    (self.x.XChangeProperty)(
                        self.display,
                        requestor,
                        property,
                        t,
                        8,
                        0,
                        text.as_ptr(),
                        text.len() as c_int,
                    );
                }
                (Some(_), t) if t == targets => {
                    let list: [c_long; 3] = [targets as c_long, utf8 as c_long, 31];
                    (self.x.XChangeProperty)(
                        self.display,
                        requestor,
                        property,
                        4,
                        32,
                        0,
                        list.as_ptr() as *const u8,
                        3,
                    );
                }
                _ => property = 0,
            }
            let mut reply = XEvent { words: [0; 24] };
            reply.words[0] = SELECTION_NOTIFY as c_long;
            reply.set_long(32, requestor);
            reply.set_long(40, selection);
            reply.set_long(48, target);
            reply.set_long(56, property);
            reply.set_long(64, time);
            (self.x.XSendEvent)(self.display, requestor, 0, 0, &mut reply);
            (self.x.XFlush)(self.display);
        }
    }

    /// Waits up to `ms` milliseconds for X events to arrive; true when some are queued.
    pub fn wait(&mut self, ms: i32) -> bool {
        #[repr(C)]
        struct PollFd {
            fd: c_int,
            events: i16,
            revents: i16,
        }
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, n: NFds, timeout: c_int) -> c_int;
        }
        unsafe {
            if (self.x.XPending)(self.display) > 0 {
                return true;
            }
            let mut fd = PollFd { fd: (self.x.XConnectionNumber)(self.display), events: 1, revents: 0 };
            poll(&mut fd, 1, ms) > 0 && (self.x.XPending)(self.display) > 0
        }
    }

    /// The next events; waits for one when `block` and none are queued. `None` when the window was closed.
    pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
        let mut out = Vec::new();
        unsafe {
            if let Some(b) = self.atspi.as_mut() {
                out.extend(b.poll());
            }
            while block && out.is_empty() || (self.x.XPending)(self.display) > 0 {
                let mut event = XEvent { words: [0; 24] };
                (self.x.XNextEvent)(self.display, &mut event);
                // The input method may take the event (keys it composes with).
                if (self.x.XFilterEvent)(&mut event, 0) != 0 {
                    continue;
                }
                let (ex, ey) = (event.int(64) as f32, event.int(68) as f32);
                if matches!(event.kind(), KEY_PRESS | BUTTON_PRESS | BUTTON_RELEASE | MOTION_NOTIFY) {
                    let state = event.int(80);
                    let mods = Modifiers {
                        shift: state & 1 != 0,
                        ctrl: state & 4 != 0,
                        alt: state & 8 != 0,
                        meta: state & 64 != 0,
                    };
                    if mods != self.mods {
                        self.mods = mods;
                        out.push(Event::Modifiers(mods));
                    }
                }
                match event.kind() {
                    SELECTION_REQUEST => self.answer(&event),
                    SELECTION_CLEAR => self.offered = None,
                    MOTION_NOTIFY => out.push(Event::MouseMove(point(ex, ey))),
                    BUTTON_PRESS => match event.int(84) {
                        1 => out.push(Event::MouseDown(point(ex, ey))),
                        4 => out.push(Event::Scroll(point(ex, ey), -1.0)),
                        5 => out.push(Event::Scroll(point(ex, ey), 1.0)),
                        _ => {}
                    },
                    BUTTON_RELEASE if event.int(84) == 1 => out.push(Event::MouseUp(point(ex, ey))),
                    KEY_PRESS => {
                        let mut buffer = [0 as c_char; 64];
                        let mut keysym: c_ulong = 0;
                        let count = if self.ic.is_null() {
                            (self.x.XLookupString)(
                                &mut event,
                                buffer.as_mut_ptr(),
                                64,
                                &mut keysym,
                                std::ptr::null_mut(),
                            )
                        } else {
                            let mut status = 0;
                            (self.x.Xutf8LookupString)(
                                self.ic,
                                &mut event,
                                buffer.as_mut_ptr(),
                                64,
                                &mut keysym,
                                &mut status,
                            )
                            .max(0)
                        };
                        let key = keysym_key(keysym as u32, self.mods);
                        match key {
                            Some(k) => out.push(Event::Key(k)),
                            None if count > 0 => {
                                let bytes: Vec<u8> = buffer[..count as usize].iter().map(|c| *c as u8).collect();
                                let text: String =
                                    String::from_utf8_lossy(&bytes).chars().filter(|c| !c.is_control()).collect();
                                if !text.is_empty() {
                                    out.push(Event::Text(text));
                                }
                            }
                            None => {}
                        }
                    }
                    CONFIGURE_NOTIFY => {
                        let (w, h) = (event.int(56) as u32, event.int(60) as u32);
                        if (w, h) != (self.width, self.height) && w > 0 && h > 0 {
                            (self.width, self.height) = (w, h);
                            out.push(Event::Resize(w as f32, h as f32));
                        }
                    }
                    EXPOSE => out.push(Event::Resize(self.width as f32, self.height as f32)),
                    CLIENT_MESSAGE if event.words[7] as c_ulong == self.delete => return None,
                    _ => {}
                }
            }
        }
        Some(out)
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        unsafe {
            (self.x.XDestroyWindow)(self.display, self.window);
            (self.x.XCloseDisplay)(self.display);
        }
    }
}

/// The [`Key`] an X keysym stands for; shared with Wayland, whose XKB keysyms are the same numbers.
pub(super) fn keysym_key(keysym: u32, mods: Modifiers) -> Option<Key> {
    match keysym {
        0xff52 => Some(Key::Up),
        0xff54 => Some(Key::Down),
        0xff55 => Some(Key::PageUp),
        0xff56 => Some(Key::PageDown),
        0x30..=0x39 | 0x61..=0x7a if mods.ctrl || mods.alt => Some(Key::Char(keysym as u8 as char)),
        0x41..=0x5a if mods.ctrl || mods.alt => Some(Key::Char((keysym as u8 as char).to_ascii_lowercase())),
        0xff08 => Some(Key::Backspace),
        0xffff => Some(Key::Delete),
        0xff0d | 0xff8d => Some(Key::Enter),
        0xff51 => Some(Key::Left),
        0xff53 => Some(Key::Right),
        0xff50 => Some(Key::Home),
        0xff57 => Some(Key::End),
        0xff09 => Some(Key::Tab),
        0xff1b => Some(Key::Escape),
        _ => None,
    }
}

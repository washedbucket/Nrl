//! A window on Windows, drawn with `SetDIBitsToDevice` from Nrl's pixmap. Only system DLLs every Windows has are
//! linked: user32, gdi32, kernel32, imm32 (IME composition), and for accessibility uiautomationcore and oleaut32
//! (see `uia.rs`). Touch screens arrive as pointer messages, the clipboard is read and written as UTF-16 text.
//! Current limit: Windows draws nothing new while the user drags the window edge (the modal size loop runs inside
//! DispatchMessage); the frame catches up on release. Render from WM_SIZE through a callback if that matters.

use crate::geometry::{Rect as Area, point};
use crate::platform::Cursor;
use crate::ui::{Event, FileDrop, Key, Modifiers, MouseButton, Phase};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;

type Hwnd = *mut c_void;

#[repr(C)]
struct WndClassExW {
    size: u32,
    style: u32,
    proc_: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: *mut c_void,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: [i32; 2],
    private: u32,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_ppm: i32,
    y_ppm: i32,
    clr_used: u32,
    clr_important: u32,
    colors: [u32; 1],
}

#[repr(C)]
struct PaintStruct {
    hdc: *mut c_void,
    erase: i32,
    paint: Rect,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(h: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(h: *mut c_void) -> i32;
    fn GlobalFree(h: *mut c_void) -> *mut c_void;
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: Hwnd) -> *mut c_void;
    fn ImmReleaseContext(hwnd: Hwnd, himc: *mut c_void) -> i32;
    fn ImmGetCompositionStringW(himc: *mut c_void, index: u32, buf: *mut c_void, len: u32) -> i32;
    fn ImmSetCompositionWindow(himc: *mut c_void, form: *const CompositionForm) -> i32;
    fn ImmSetCandidateWindow(himc: *mut c_void, form: *const CandidateForm) -> i32;
}

#[repr(C)]
struct CompositionForm {
    style: u32,
    pos: [i32; 2],
    area: Rect,
}

#[repr(C)]
struct CandidateForm {
    index: u32,
    style: u32,
    pos: [i32; 2],
    area: Rect,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetPropW(hwnd: Hwnd, name: *const u16, data: *mut c_void) -> i32;
    fn GetPropW(hwnd: Hwnd, name: *const u16) -> *mut c_void;
    fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn IsZoomed(hwnd: Hwnd) -> i32;
    fn SendMessageW(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize;
    fn RegisterClassExW(class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> Hwnd;
    fn GetClientRect(hwnd: Hwnd, r: *mut Rect) -> i32;
    fn FillRect(hdc: *mut c_void, r: *const Rect, brush: *mut c_void) -> i32;
    fn CreateSolidBrush(color: u32) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    fn SetWindowTextW(hwnd: Hwnd, text: *const u16) -> i32;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostQuitMessage(code: i32);
    fn LoadCursorW(instance: *mut c_void, name: *const u16) -> *mut c_void;
    fn AdjustWindowRect(rect: *mut Rect, style: u32, menu: i32) -> i32;
    fn GetDC(hwnd: Hwnd) -> *mut c_void;
    fn ReleaseDC(hwnd: Hwnd, hdc: *mut c_void) -> i32;
    fn BeginPaint(hwnd: Hwnd, ps: *mut PaintStruct) -> *mut c_void;
    fn EndPaint(hwnd: Hwnd, ps: *const PaintStruct) -> i32;
    fn ScreenToClient(hwnd: Hwnd, pt: *mut [i32; 2]) -> i32;
    fn SetCapture(hwnd: Hwnd) -> Hwnd;
    fn ReleaseCapture() -> i32;
    fn GetKeyState(key: i32) -> i16;
    fn OpenClipboard(hwnd: Hwnd) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn SetClipboardData(format: u32, h: *mut c_void) -> *mut c_void;
    fn GetPointerType(id: u32, kind: *mut u32) -> i32;
    fn SetCursor(cursor: *mut c_void) -> *mut c_void;
    fn GetDpiForWindow(hwnd: Hwnd) -> u32;
    fn MsgWaitForMultipleObjects(count: u32, handles: *const *mut c_void, all: i32, ms: u32, mask: u32) -> u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn DragAcceptFiles(hwnd: Hwnd, accept: i32);
    fn DragQueryFileW(drop: *mut c_void, index: u32, file: *mut u16, len: u32) -> u32;
    fn DragQueryPoint(drop: *mut c_void, pt: *mut [i32; 2]) -> i32;
    fn DragFinish(drop: *mut c_void);
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn SetDIBitsToDevice(
        hdc: *mut c_void,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        sx: i32,
        sy: i32,
        start: u32,
        lines: u32,
        bits: *const c_void,
        info: *const BitmapInfo,
        usage: u32,
    ) -> i32;
}

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_CLIPCHILDREN: u32 = 0x0200_0000;
const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_NCCALCSIZE: u32 = 0x0083;
const GWL_STYLE: i32 = -16;
const WS_CAPTION: isize = 0x00C0_0000;
const WS_THICKFRAME: isize = 0x0004_0000;

unsafe fn paint_background(hdc: *mut c_void, hwnd: Hwnd) {
    let mut area = Rect::default();
    unsafe { GetClientRect(hwnd, &mut area) };
    let c = crate::theme::LIGHT.canvas;
    let channel = |v: f32| (v * 255.0).round() as u32;
    let color = channel(c.r) | (channel(c.g) << 8) | (channel(c.b) << 16);
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, &area, brush);
        DeleteObject(brush);
    }
}
/// The window property that marks a window without a title bar.
/// "nrl.frameless"
const FRAMELESS: [u16; 14] = [110, 114, 108, 46, 102, 114, 97, 109, 101, 108, 101, 115, 115, 0];

/// Recomputes the frame after the style or the frameless mark changed.
unsafe fn reframe(hwnd: Hwnd) {
    // NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | FRAMECHANGED
    unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, 0x37) };
}
const WM_DROPFILES: u32 = 0x0233;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_SETCURSOR: u32 = 0x0020;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_DPICHANGED: u32 = 0x02E0;
const WS_MAXIMIZEBOX: isize = 0x0001_0000;
const HTCLIENT: isize = 1;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_GETOBJECT: u32 = 0x003D;
const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
const WM_IME_COMPOSITION: u32 = 0x010F;
const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;
const GCS_COMPSTR: u32 = 0x0008;
const GCS_CURSORPOS: u32 = 0x0080;
const GCS_RESULTSTR: u32 = 0x0800;
const CF_UNICODETEXT: u32 = 13;

thread_local! {
    /// What the window procedure saw since the last `events` call.
    static QUEUE: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static CLOSED: Cell<bool> = const { Cell::new(false) };
    /// A UTF-16 high surrogate waiting for its pair (WM_CHAR delivers code units).
    static HIGH: Cell<u16> = const { Cell::new(0) };
    static MODS: Cell<Modifiers> = const { Cell::new(Modifiers { shift: false, ctrl: false, alt: false, meta: false }) };
    /// The cursor resource id (IDC_ARROW by default); 0 hides the pointer.
    static CURSOR: Cell<usize> = const { Cell::new(32512) };
    /// The minimum window size, frame included; (0, 0) for none.
    static MIN_SIZE: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
}

/// Reports the modifier keys when they changed since the last input message.
fn sync_modifiers() {
    let down = |vk: i32| unsafe { GetKeyState(vk) } < 0;
    let now = Modifiers { shift: down(0x10), ctrl: down(0x11), alt: down(0x12), meta: down(0x5B) || down(0x5C) };
    if MODS.replace(now) != now {
        push(Event::Modifiers(now));
    }
}

/// A composition string of the current IME context.
unsafe fn composition(himc: *mut c_void, index: u32) -> String {
    unsafe {
        let bytes = ImmGetCompositionStringW(himc, index, std::ptr::null_mut(), 0);
        if bytes <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; bytes as usize / 2];
        ImmGetCompositionStringW(himc, index, buf.as_mut_ptr() as *mut c_void, bytes as u32);
        String::from_utf16_lossy(&buf)
    }
}

fn push(e: Event) {
    QUEUE.with(|q| q.borrow_mut().push(e));
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|&c| c != 0).chain([0]).collect()
}

/// Client coordinates packed in an lParam (signed: they go negative while the mouse is captured).
fn at(l: isize) -> crate::geometry::Point {
    point(l as u16 as i16 as f32, (l >> 16) as u16 as i16 as f32)
}

unsafe extern "system" fn window_proc(hwnd: Hwnd, msg: u32, w: usize, l: isize) -> isize {
    // Without a title bar the side and bottom borders stay, so resizing, snapping and the shadow keep working.
    if msg == WM_NCCALCSIZE
        && w != 0
        && unsafe {
            !GetPropW(hwnd, FRAMELESS.as_ptr()).is_null()
                && GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION == WS_CAPTION
        }
    {
        // The first rectangle of NCCALCSIZE_PARAMS: left, top, right, bottom.
        let rect = l as *mut [i32; 4];
        unsafe {
            let top = (*rect)[1];
            let result = DefWindowProcW(hwnd, msg, w, l);
            // A maximized window hangs over the screen edge by its frame (SM_CYSIZEFRAME + SM_CXPADDEDBORDER).
            (*rect)[1] = top + if IsZoomed(hwnd) != 0 { GetSystemMetrics(33) + GetSystemMetrics(92) } else { 0 };
            return result;
        }
    }
    if (WM_KEYDOWN..=WM_SYSKEYUP).contains(&msg) || (WM_MOUSEMOVE..=WM_MOUSEWHEEL).contains(&msg) {
        sync_modifiers();
    }
    match msg {
        WM_GETOBJECT => {
            return super::uia::get_object(hwnd, w, l).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, w, l) });
        }
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            let id = w as u16 as u32;
            let mut kind = 0u32;
            // Touch (2) only; mouse and pen keep their mouse messages.
            if unsafe { GetPointerType(id, &mut kind) } == 0 || kind != 2 {
                return unsafe { DefWindowProcW(hwnd, msg, w, l) };
            }
            let mut pt = [l as u16 as i16 as i32, (l >> 16) as u16 as i16 as i32];
            unsafe { ScreenToClient(hwnd, &mut pt) };
            let phase = match msg {
                WM_POINTERDOWN => Phase::Start,
                WM_POINTERUP => Phase::End,
                _ => Phase::Move,
            };
            push(Event::Touch(id as u64, phase, point(pt[0] as f32, pt[1] as f32)));
        }
        WM_IME_STARTCOMPOSITION => {}
        WM_IME_ENDCOMPOSITION => push(Event::Compose(String::new(), 0)),
        WM_IME_COMPOSITION => unsafe {
            let himc = ImmGetContext(hwnd);
            if l as u32 & GCS_RESULTSTR != 0 {
                let done = composition(himc, GCS_RESULTSTR);
                push(Event::Compose(String::new(), 0));
                if !done.is_empty() {
                    push(Event::Text(done));
                }
            }
            if l as u32 & GCS_COMPSTR != 0 {
                let text = composition(himc, GCS_COMPSTR);
                // The IME counts UTF-16 units; Nrl wants characters, so count the code points before the caret.
                let units = ImmGetCompositionStringW(himc, GCS_CURSORPOS, std::ptr::null_mut(), 0).max(0) as usize;
                let cursor = text.encode_utf16().take(units).filter(|u| !(0xdc00..0xe000).contains(u)).count();
                push(Event::Compose(text, cursor));
            }
            ImmReleaseContext(hwnd, himc);
        },
        WM_KEYUP | WM_SYSKEYUP => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
        WM_MOUSEMOVE => push(Event::MouseMove(at(l))),
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            unsafe { SetCapture(hwnd) };
            push(Event::Button(
                if msg == WM_RBUTTONDOWN { MouseButton::Right } else { MouseButton::Middle },
                true,
                at(l),
            ));
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            unsafe { ReleaseCapture() };
            push(Event::Button(
                if msg == WM_RBUTTONUP { MouseButton::Right } else { MouseButton::Middle },
                false,
                at(l),
            ));
        }
        WM_SETCURSOR if l as u16 as isize == HTCLIENT => {
            let id = CURSOR.get();
            unsafe {
                SetCursor(if id == 0 {
                    std::ptr::null_mut()
                } else {
                    LoadCursorW(std::ptr::null_mut(), id as *const u16)
                })
            };
            return 1;
        }
        WM_GETMINMAXINFO => {
            let (mw, mh) = MIN_SIZE.get();
            if mw > 0 {
                // MINMAXINFO: reserved point, max size, max position, then the minimum track size.
                let info = unsafe { &mut *(l as *mut [i32; 10]) };
                info[6..8].copy_from_slice(&[mw, mh]);
            }
            return unsafe { DefWindowProcW(hwnd, msg, w, l) };
        }
        WM_DPICHANGED => {
            // The new size and place the system suggests, in the RECT behind lParam.
            push(Event::Scale((w & 0xffff) as f32 / 96.0));
            let r = unsafe { *(l as *const Rect) };
            // NOZORDER | NOACTIVATE
            unsafe {
                SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, 0x14)
            };
            return 0;
        }
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(hwnd) };
            push(Event::MouseDown(at(l)));
        }
        WM_LBUTTONUP => {
            unsafe { ReleaseCapture() };
            push(Event::MouseUp(at(l)));
        }
        WM_MOUSEWHEEL => {
            // Screen coordinates here; one notch is 120, and a positive delta scrolls up.
            let mut pt = [l as u16 as i16 as i32, (l >> 16) as u16 as i16 as i32];
            unsafe { ScreenToClient(hwnd, &mut pt) };
            let delta = (w >> 16) as u16 as i16 as f32 / 120.0;
            push(Event::Scroll(point(pt[0] as f32, pt[1] as f32), -delta));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let mods = MODS.get();
            let key = match w {
                0x26 => Key::Up,
                0x28 => Key::Down,
                0x21 => Key::PageUp,
                0x22 => Key::PageDown,
                0x30..=0x39 | 0x41..=0x5A if mods.ctrl || mods.alt => Key::Char((w as u8 as char).to_ascii_lowercase()),
                0x08 => Key::Backspace,
                0x2E => Key::Delete,
                0x0D => Key::Enter,
                0x25 => Key::Left,
                0x27 => Key::Right,
                0x24 => Key::Home,
                0x23 => Key::End,
                0x09 => Key::Tab,
                0x1B => Key::Escape,
                _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
            };
            push(Event::Key(key));
            if msg == WM_SYSKEYDOWN {
                return unsafe { DefWindowProcW(hwnd, msg, w, l) };
            }
        }
        WM_CHAR => {
            let unit = w as u16;
            if (0xD800..0xDC00).contains(&unit) {
                HIGH.set(unit);
            } else {
                let text = if (0xDC00..0xE000).contains(&unit) {
                    String::from_utf16(&[HIGH.replace(0), unit]).ok()
                } else if unit >= 0x20 && unit != 0x7F {
                    // Control characters arrive as WM_KEYDOWN keys already.
                    char::from_u32(unit as u32).map(String::from)
                } else {
                    None
                };
                if let Some(t) = text {
                    push(Event::Text(t));
                }
            }
        }
        WM_SIZE => {
            let (cw, ch) = (l as u16 as f32, (l >> 16) as u16 as f32);
            if cw > 0.0 && ch > 0.0 {
                push(Event::Resize(cw, ch));
            }
        }
        WM_PAINT => {
            let mut ps: PaintStruct = unsafe { std::mem::zeroed() };
            unsafe {
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
            }
            // Asks the loop for a fresh frame, as Expose does on X11.
            push(Event::Resize(f32::NAN, f32::NAN));
        }
        WM_DROPFILES => unsafe {
            // Current limit: Win32 reports only the drop (no Enter/Over/Leave) until an IDropTarget is added.
            let drop = w as *mut c_void;
            let mut pt = [0i32; 2];
            DragQueryPoint(drop, &mut pt);
            let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let mut paths = Vec::new();
            for i in 0..count {
                let len = DragQueryFileW(drop, i, std::ptr::null_mut(), 0) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, buf.as_mut_ptr(), len as u32 + 1);
                paths.push(String::from_utf16_lossy(&buf[..len]));
            }
            DragFinish(drop);
            push(Event::FileDrop(FileDrop::Drop(point(pt[0] as f32, pt[1] as f32), paths)));
        },
        WM_ERASEBKGND => {
            unsafe { paint_background(w as *mut c_void, hwnd) };
            return 1;
        }
        WM_DESTROY => {
            CLOSED.set(true);
            unsafe { PostQuitMessage(0) };
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    0
}

pub struct Win32 {
    hwnd: Hwnd,
    /// The style and maximized state to come back to from full screen.
    windowed: Option<(isize, bool)>,
    pub width: u32,
    pub height: u32,
}

fn hidden_console() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleCP() -> u32;
        fn AttachConsole(process: u32) -> i32;
    }
    if unsafe { GetConsoleCP() } != 0 {
        return;
    }
    let Some(root) = std::env::var_os("SystemRoot") else { return };
    let holder = Command::new(std::path::Path::new(&root).join("System32").join("cmd.exe"))
        .args(["/d", "/q", "/k"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn();
    let Ok(mut holder) = holder else { return };
    for _ in 0..200 {
        if unsafe { AttachConsole(holder.id()) } != 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = holder.kill();
    let _ = holder.wait();
}

impl Win32 {
    pub fn open(title: &str, width: u32, height: u32) -> Result<Win32, String> {
        // A window program has no console, so every command line program it starts (git, language servers, containers) would open its own terminal window. `Win32::open` borrows the windowless console of a short-lived `cmd.exe` and stays attached to it, so child processes inherit it and no window appears. This covers Nrl windows and every LwLaF app.
        hidden_console();
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = wide("NrlWindow");
            let wc = WndClassExW {
                size: size_of::<WndClassExW>() as u32,
                // CS_HREDRAW | CS_VREDRAW
                style: 3,
                proc_: window_proc,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: std::ptr::null_mut(),
                // IDC_ARROW
                cursor: LoadCursorW(std::ptr::null_mut(), 32512 as *const u16),
                background: std::ptr::null_mut(),
                menu_name: std::ptr::null(),
                class_name: class.as_ptr(),
                icon_small: std::ptr::null_mut(),
            };
            // A second window registers the same class again; that failure is harmless.
            RegisterClassExW(&wc);
            let mut r = Rect { right: width as i32, bottom: height as i32, ..Default::default() };
            AdjustWindowRect(&mut r, WS_OVERLAPPEDWINDOW, 0);
            let title = wide(title);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                r.right - r.left,
                r.bottom - r.top,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return Err("CreateWindowExW failed".into());
            }
            CLOSED.set(false);
            DragAcceptFiles(hwnd, 1);
            // SW_SHOW
            ShowWindow(hwnd, 5);
            let mut client = Rect::default();
            GetClientRect(hwnd, &mut client);
            push(Event::Resize((client.right - client.left) as f32, (client.bottom - client.top) as f32));
            Ok(Win32 { hwnd, windowed: None, width, height })
        }
    }

    /// Shows or removes the title bar.
    pub fn set_decorations(&mut self, on: bool) {
        unsafe {
            SetPropW(self.hwnd, FRAMELESS.as_ptr(), usize::from(!on) as *mut c_void);
            reframe(self.hwnd);
        }
    }

    pub fn minimize(&mut self) {
        unsafe { ShowWindow(self.hwnd, 6) };
    }

    pub fn maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd) != 0 }
    }

    pub fn toggle_maximize(&mut self) {
        unsafe { ShowWindow(self.hwnd, if IsZoomed(self.hwnd) != 0 { 9 } else { 3 }) };
    }

    /// Moves the window with the pointer while the button stays down; returns when it is released.
    pub fn start_drag(&mut self) {
        unsafe {
            ReleaseCapture();
            // WM_NCLBUTTONDOWN on HTCAPTION
            SendMessageW(self.hwnd, 0xA1, 2, 0);
        }
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        unsafe {
            if on == self.windowed.is_some() {
                return;
            }
            match self.windowed.take() {
                None => {
                    let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
                    let zoomed = IsZoomed(self.hwnd) != 0;
                    self.windowed = Some((style, zoomed));
                    // Maximizing a window without caption and frame covers the whole screen.
                    if zoomed {
                        ShowWindow(self.hwnd, 9);
                    }
                    SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !(WS_CAPTION | WS_THICKFRAME));
                    reframe(self.hwnd);
                    ShowWindow(self.hwnd, 3);
                }
                Some((style, zoomed)) => {
                    ShowWindow(self.hwnd, 9);
                    SetWindowLongPtrW(self.hwnd, GWL_STYLE, style);
                    reframe(self.hwnd);
                    if zoomed {
                        ShowWindow(self.hwnd, 3);
                    }
                }
            }
        }
    }

    pub fn set_title(&mut self, title: &str) {
        let title = wide(title);
        unsafe { SetWindowTextW(self.hwnd, title.as_ptr()) };
    }

    /// Shows BGRA pixels (premultiplied) of the window's size.
    pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
        self.present_rect(bgra, width, height, (0, 0, width, height));
    }

    /// Shows only the rectangle `(x, y, w, h)` of the BGRA pixels; the rest of the window keeps what it shows.
    pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, (x, y, w, h): (u32, u32, u32, u32)) {
        if bgra.len() < width as usize * height as usize * 4 {
            return;
        }
        let (x, y) = (x.min(width), y.min(height));
        let (w, h) = (w.min(width - x), h.min(height - y));
        if w == 0 || h == 0 {
            return;
        }
        // Only the dirty rows are copied into their own bitmap, so the device offsets stay zero; a full frame is used as it is.
        let part;
        let (src, src_w, src_h) = if (x, y, w, h) == (0, 0, width, height) {
            (&*bgra, width, height)
        } else {
            let stride = width as usize * 4;
            let mut buf = Vec::with_capacity(w as usize * h as usize * 4);
            for row in y..y + h {
                let start = row as usize * stride + x as usize * 4;
                buf.extend_from_slice(&bgra[start..start + w as usize * 4]);
            }
            part = buf;
            (&part[..], w, h)
        };
        // A negative height makes the bitmap top-down, as the pixmap is.
        let info = BitmapInfo {
            size: 40,
            width: src_w as i32,
            height: -(src_h as i32),
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_ppm: 0,
            y_ppm: 0,
            clr_used: 0,
            clr_important: 0,
            colors: [0],
        };
        unsafe {
            let hdc = GetDC(self.hwnd);
            SetDIBitsToDevice(hdc, x as i32, y as i32, w, h, 0, 0, 0, src_h, src.as_ptr() as *const c_void, &info, 0);
            ReleaseDC(self.hwnd, hdc);
        }
    }

    /// Current limit: a window with a frame cannot take per-pixel alpha (UpdateLayeredWindow needs a borderless popup),
    /// so it stays opaque; upgrade with a WS_POPUP window that draws its own frame and drags itself.
    pub fn set_file_drop(&mut self, on: bool) -> bool {
        unsafe { DragAcceptFiles(self.hwnd, on as i32) };
        true
    }

    pub fn native_handle(&self) -> Option<(u32, u64)> {
        Some((1, self.hwnd as usize as u64))
    }

    pub fn set_transparent(&mut self, _on: bool) -> bool {
        false
    }

    /// Device pixels per logical pixel of this window (1.0 at 96 DPI).
    pub fn scale(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) as f32 / 96.0 }
    }

    /// Sets the pointer shape over the client area. It takes effect with the next pointer move.
    /// Current limit: no immediate repaint of the pointer shape while the pointer stays still; upgrade by posting WM_SETCURSOR.
    pub fn set_cursor(&mut self, cursor: Cursor) -> bool {
        let id = match cursor {
            Cursor::Default => 32512,
            Cursor::Text => 32513,
            Cursor::Wait => 32514,
            Cursor::Crosshair => 32515,
            Cursor::Pointer | Cursor::Grab | Cursor::Grabbing => 32649,
            Cursor::NotAllowed => 32648,
            Cursor::Move => 32646,
            Cursor::ResizeNs => 32645,
            Cursor::ResizeEw => 32644,
            Cursor::ResizeNesw => 32643,
            Cursor::ResizeNwse => 32642,
            Cursor::Help => 32651,
            Cursor::None => 0,
        };
        CURSOR.set(id);
        true
    }

    /// Smallest size the user can drag to, in client pixels; `None` removes the limit.
    pub fn set_min_size(&mut self, min: Option<(u32, u32)>) -> bool {
        let (w, h) = min.map_or((0, 0), |(w, h)| (w as i32, h as i32));
        // The limit applies to the whole window, frame included.
        let mut r = Rect { right: w, bottom: h, ..Default::default() };
        unsafe { AdjustWindowRect(&mut r, WS_OVERLAPPEDWINDOW, 0) };
        MIN_SIZE.set(if w > 0 { (r.right - r.left, r.bottom - r.top) } else { (0, 0) });
        true
    }

    /// Lets the user resize (edge drag and maximize) or not.
    pub fn set_resizable(&mut self, on: bool) -> bool {
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            let edges = WS_THICKFRAME | WS_MAXIMIZEBOX;
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, if on { style | edges } else { style & !edges });
            reframe(self.hwnd);
        }
        true
    }

    /// The clipboard's text.
    pub fn clipboard(&mut self) -> Option<String> {
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return None;
            }
            let h = GetClipboardData(CF_UNICODETEXT);
            let text = if h.is_null() {
                None
            } else {
                let p = GlobalLock(h) as *const u16;
                let t = (!p.is_null()).then(|| {
                    let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(p, len)).replace("\r\n", "\n")
                });
                GlobalUnlock(h);
                t
            };
            CloseClipboard();
            text
        }
    }

    pub fn set_clipboard(&mut self, text: &str) {
        let units: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain([0]).collect();
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return;
            }
            EmptyClipboard();
            // GMEM_MOVEABLE
            let h = GlobalAlloc(2, units.len() * 2);
            if !h.is_null() {
                let p = GlobalLock(h) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                    GlobalUnlock(h);
                    // The clipboard owns the memory once it takes it.
                    if SetClipboardData(CF_UNICODETEXT, h).is_null() {
                        GlobalFree(h);
                    }
                }
            }
            CloseClipboard();
        }
    }

    /// Places the IME's composition and candidate windows at the caret (logical pixels of the client area).
    pub fn set_ime_area(&mut self, r: Area) {
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if himc.is_null() {
                return;
            }
            let area = Rect { left: r.x as i32, top: r.y as i32, right: r.right() as i32, bottom: r.bottom() as i32 };
            // CFS_POINT
            ImmSetCompositionWindow(himc, &CompositionForm { style: 2, pos: [r.x as i32, r.y as i32], area });
            // CFS_EXCLUDE
            ImmSetCandidateWindow(
                himc,
                &CandidateForm { index: 0, style: 0x80, pos: [r.x as i32, r.bottom() as i32], area },
            );
            ImmReleaseContext(self.hwnd, himc);
        }
    }

    /// Hands the frame's accessibility tree to UI Automation.
    pub fn set_accessibility(&mut self, tree: &crate::a11y::Tree) {
        super::uia::update(self.hwnd, tree);
    }

    /// Waits up to `ms` milliseconds for window messages; true when some are queued.
    pub fn wait(&mut self, ms: i32) -> bool {
        QUEUE.with(|q| !q.borrow().is_empty())
            || unsafe { MsgWaitForMultipleObjects(0, std::ptr::null(), 0, ms.max(0) as u32, 0x04FF) == 0 }
    }

    /// The next events; waits for one when `block` and none are queued. `None` when the window was closed.
    pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
        let mut msg: Msg = unsafe { std::mem::zeroed() };
        loop {
            let pending = QUEUE.with(|q| !q.borrow().is_empty());
            let got = unsafe {
                if block && !pending && !CLOSED.get() {
                    GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0
                } else {
                    // PM_REMOVE
                    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 1) != 0
                }
            };
            if !got {
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if CLOSED.get() {
            return None;
        }
        let mut events = QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()));
        events.extend(super::uia::take_actions());
        for e in events.iter_mut() {
            if let Event::Resize(w, h) = e {
                if w.is_nan() {
                    (*w, *h) = (self.width as f32, self.height as f32);
                } else {
                    (self.width, self.height) = (*w as u32, *h as u32);
                }
            }
        }
        Some(events)
    }
}

impl Drop for Win32 {
    fn drop(&mut self) {
        if !CLOSED.get() {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

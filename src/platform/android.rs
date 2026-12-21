//! Android through the raw NDK: a `NativeActivity` hands Nrl its window (`ANativeWindow`, drawn by locking its
//! buffer) and its input queue (`AInputQueue`, read on the app's own thread through an `ALooper`). No Java, no glue
//! library: the app's `cdylib` exports `ANativeActivity_onCreate` with [`android_main!`](crate::android_main),
//! which starts the app's `main` on a thread of its own, and that `main` calls `nrl::platform::run` as on desktop.
//!
//! ```ignore
//! nrl::android_main!(main);
//! fn main() { nrl::platform::run(options, font, state, view).unwrap(); }
//! ```
//!
//! Current limit: the soft keyboard is shown for text fields but its text, the system clipboard and TalkBack all need
//! JNI (InputConnection, ClipboardManager, AccessibilityNodeProvider); keys from a hardware keyboard are mapped
//! by a US table and the clipboard stays inside the process. Add a JNI bridge when Android ships as a product.

use crate::geometry::{Rect, point};
use crate::ui::{Event, Key, Modifiers, Phase};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

#[repr(C)]
struct Buffer {
    width: i32,
    height: i32,
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

/// `ANativeActivityCallbacks`, in the NDK's order.
#[repr(C)]
pub struct Callbacks {
    on_start: Option<unsafe extern "C" fn(*mut Activity)>,
    on_resume: Option<unsafe extern "C" fn(*mut Activity)>,
    on_save_instance_state: Option<unsafe extern "C" fn(*mut Activity, *mut usize) -> *mut c_void>,
    on_pause: Option<unsafe extern "C" fn(*mut Activity)>,
    on_stop: Option<unsafe extern "C" fn(*mut Activity)>,
    on_destroy: Option<unsafe extern "C" fn(*mut Activity)>,
    on_window_focus_changed: Option<unsafe extern "C" fn(*mut Activity, c_int)>,
    on_native_window_created: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_native_window_resized: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_native_window_redraw_needed: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_native_window_destroyed: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_input_queue_created: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_input_queue_destroyed: Option<unsafe extern "C" fn(*mut Activity, *mut c_void)>,
    on_content_rect_changed: Option<unsafe extern "C" fn(*mut Activity, *const c_void)>,
    on_configuration_changed: Option<unsafe extern "C" fn(*mut Activity)>,
    on_low_memory: Option<unsafe extern "C" fn(*mut Activity)>,
}

/// The start of `ANativeActivity`; only the callbacks are touched.
#[repr(C)]
pub struct Activity {
    callbacks: *mut Callbacks,
    vm: *mut c_void,
    env: *mut c_void,
    object: *mut c_void,
    internal_data: *const u8,
    external_data: *const u8,
    sdk: i32,
    instance: *mut c_void,
    assets: *mut c_void,
}

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_getWidth(window: *mut c_void) -> i32;
    fn ANativeWindow_getHeight(window: *mut c_void) -> i32;
    fn ANativeWindow_setBuffersGeometry(window: *mut c_void, width: i32, height: i32, format: i32) -> i32;
    fn ANativeWindow_lock(window: *mut c_void, buffer: *mut Buffer, dirty: *mut c_void) -> i32;
    fn ANativeWindow_unlockAndPost(window: *mut c_void) -> i32;
    fn ANativeWindow_acquire(window: *mut c_void);
    fn ANativeWindow_release(window: *mut c_void);
    fn ALooper_prepare(options: c_int) -> *mut c_void;
    fn ALooper_pollOnce(timeout: c_int, fd: *mut c_int, events: *mut c_int, data: *mut *mut c_void) -> c_int;
    fn ALooper_wake(looper: *mut c_void);
    fn AInputQueue_attachLooper(
        queue: *mut c_void,
        looper: *mut c_void,
        ident: c_int,
        callback: *mut c_void,
        data: *mut c_void,
    );
    fn AInputQueue_detachLooper(queue: *mut c_void);
    fn AInputQueue_getEvent(queue: *mut c_void, event: *mut *mut c_void) -> i32;
    fn AInputQueue_preDispatchEvent(queue: *mut c_void, event: *mut c_void) -> i32;
    fn AInputQueue_finishEvent(queue: *mut c_void, event: *mut c_void, handled: c_int);
    fn AInputEvent_getType(event: *const c_void) -> i32;
    fn AMotionEvent_getAction(event: *const c_void) -> i32;
    fn AMotionEvent_getPointerCount(event: *const c_void) -> usize;
    fn AMotionEvent_getPointerId(event: *const c_void, index: usize) -> i32;
    fn AMotionEvent_getX(event: *const c_void, index: usize) -> f32;
    fn AMotionEvent_getY(event: *const c_void, index: usize) -> f32;
    fn AKeyEvent_getAction(event: *const c_void) -> i32;
    fn AKeyEvent_getKeyCode(event: *const c_void) -> i32;
    fn AKeyEvent_getMetaState(event: *const c_void) -> i32;
    fn AConfiguration_new() -> *mut c_void;
    fn AConfiguration_delete(config: *mut c_void);
    fn AConfiguration_fromAssetManager(config: *mut c_void, assets: *mut c_void);
    fn AConfiguration_getDensity(config: *mut c_void) -> i32;
    fn ANativeActivity_showSoftInput(activity: *mut Activity, flags: u32);
}

/// What the activity's callbacks (on the main thread) tell the app's thread.
struct Shared {
    activity: usize,
    window: usize,
    queue: usize,
    looper: usize,
    destroyed: bool,
    typed: Vec<Event>,
}

static SHARED: Mutex<Shared> =
    Mutex::new(Shared { activity: 0, window: 0, queue: 0, looper: 0, destroyed: false, typed: Vec::new() });
static CHANGED: Condvar = Condvar::new();

fn wake(s: &Shared) {
    if s.looper != 0 {
        unsafe { ALooper_wake(s.looper as *mut c_void) };
    }
    CHANGED.notify_all();
}

unsafe extern "C" fn window_created(_: *mut Activity, window: *mut c_void) {
    unsafe { ANativeWindow_acquire(window) };
    // Holding the lock waits out a frame being drawn into it.
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    s.window = window as usize;
    wake(&s);
}

unsafe extern "C" fn window_destroyed(_: *mut Activity, window: *mut c_void) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if s.window == window as usize {
        s.window = 0;
        unsafe { ANativeWindow_release(window) };
    }
    wake(&s);
}

unsafe extern "C" fn window_changed(_: *mut Activity, _: *mut c_void) {
    wake(&SHARED.lock().unwrap_or_else(|e| e.into_inner()));
}

unsafe extern "C" fn queue_created(_: *mut Activity, queue: *mut c_void) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    s.queue = queue as usize;
    wake(&s);
}

unsafe extern "C" fn queue_destroyed(_: *mut Activity, queue: *mut c_void) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if s.queue == queue as usize {
        s.queue = 0;
    }
    unsafe { AInputQueue_detachLooper(queue) };
    wake(&s);
}

unsafe extern "C" fn destroyed(_: *mut Activity) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    s.destroyed = true;
    wake(&s);
}

/// The app's private files folder, the only place it may write. Empty before the activity exists.
///
/// Activity bridge:
///
/// The activity is `dev.nrl.NrlActivity` (see `android/dev/nrl/NrlActivity.java`). Native code calls it through raw
/// JNI function table calls: `pick_files()` opens the system file picker, `export_file(path)` hands a file to another
/// app, and `imported()` tells once that files arrived in `imports`. Text and key events from the soft keyboard come
/// back through `nativeText` and `nativeKey` and are queued like any other input event.
///
/// Physical keyboards have no character map here: `key` translates key codes with a US layout and applies Shift to
/// letters, digits and punctuation.
pub fn data_path() -> std::path::PathBuf {
    let activity = SHARED.lock().unwrap_or_else(|e| e.into_inner()).activity as *const Activity;
    if activity.is_null() {
        return std::path::PathBuf::new();
    }
    let path = unsafe { (*activity).internal_data };
    if path.is_null() {
        return std::path::PathBuf::new();
    }
    std::path::PathBuf::from(unsafe { std::ffi::CStr::from_ptr(path.cast()) }.to_string_lossy().into_owned())
}

fn density(activity: *const Activity) -> f32 {
    if activity.is_null() {
        return 1.0;
    }
    let dpi = unsafe {
        let config = AConfiguration_new();
        AConfiguration_fromAssetManager(config, (*activity).assets);
        let dpi = AConfiguration_getDensity(config);
        AConfiguration_delete(config);
        dpi
    };
    if (1..0xfffe).contains(&dpi) { dpi as f32 / 160.0 } else { 1.0 }
}

/// Wires the activity's callbacks and starts `main` on its own thread; called from `ANativeActivity_onCreate`.
///
/// # Safety
///
/// `activity` must be the `ANativeActivity` Android passed to `ANativeActivity_onCreate`.
pub unsafe fn on_create(activity: *mut Activity, main: fn()) {
    unsafe {
        let c = &mut *(*activity).callbacks;
        c.on_destroy = Some(destroyed);
        c.on_native_window_created = Some(window_created);
        c.on_native_window_destroyed = Some(window_destroyed);
        c.on_native_window_resized = Some(window_changed);
        c.on_native_window_redraw_needed = Some(window_changed);
        c.on_input_queue_created = Some(queue_created);
        c.on_input_queue_destroyed = Some(queue_destroyed);
    }
    {
        let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        s.activity = activity as usize;
        s.destroyed = false;
    }
    std::thread::spawn(main);
}

// Exports `ANativeActivity_onCreate` running `$main` on the app's thread.
#[macro_export]
macro_rules! android_main {
    ($main:path) => {
        /// Safety:
        /// Called by Android's `NativeActivity` with its activity.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn ANativeActivity_onCreate(
            activity: *mut $crate::platform::android::Activity,
            _saved: *mut ::std::ffi::c_void,
            _len: usize,
        ) {
            unsafe { $crate::platform::android::on_create(activity, $main) }
        }
    };
}

static IMPORTED: AtomicBool = AtomicBool::new(false);

type Env = *mut *const *const c_void;

#[repr(C)]
union Value {
    object: *mut c_void,
}

unsafe fn entry<T: Copy>(table: *mut *const *const c_void, index: usize) -> T {
    unsafe { std::mem::transmute_copy(&*(*table).add(index)) }
}

fn call(name: &CStr, argument: Option<&str>) -> bool {
    let activity = SHARED.lock().unwrap_or_else(|e| e.into_inner()).activity as *const Activity;
    if activity.is_null() {
        return false;
    }
    let signature: &CStr = if argument.is_some() { c"(Ljava/lang/String;)V" } else { c"()V" };
    unsafe {
        let vm = (*activity).vm as Env;
        let attach: unsafe extern "system" fn(Env, *mut Env, *mut c_void) -> i32 = entry(vm, 4);
        let detach: unsafe extern "system" fn(Env) -> i32 = entry(vm, 5);
        let mut env: Env = std::ptr::null_mut();
        if attach(vm, &mut env, std::ptr::null_mut()) != 0 {
            return false;
        }
        let class_of: unsafe extern "system" fn(Env, *mut c_void) -> *mut c_void = entry(env, 31);
        let method: unsafe extern "system" fn(Env, *mut c_void, *const c_char, *const c_char) -> *mut c_void =
            entry(env, 33);
        let invoke: unsafe extern "system" fn(Env, *mut c_void, *mut c_void, *const Value) = entry(env, 63);
        let clear: unsafe extern "system" fn(Env) = entry(env, 17);
        let string: unsafe extern "system" fn(Env, *const u16, i32) -> *mut c_void = entry(env, 163);
        let free: unsafe extern "system" fn(Env, *mut c_void) = entry(env, 23);
        let object = (*activity).object;
        let class = class_of(env, object);
        let id = method(env, class, name.as_ptr(), signature.as_ptr());
        let found = !id.is_null();
        if found {
            let units: Vec<u16> = argument.unwrap_or("").encode_utf16().collect();
            let text = argument.map(|_| string(env, units.as_ptr(), units.len() as i32));
            let values = [Value { object: text.unwrap_or(std::ptr::null_mut()) }];
            invoke(env, object, id, values.as_ptr());
            if let Some(text) = text {
                free(env, text);
            }
        }
        clear(env);
        free(env, class);
        detach(vm);
        found
    }
}

pub fn pick_files() -> bool {
    call(c"pickFiles", None)
}

pub fn export_file(path: &str) -> bool {
    call(c"exportFile", Some(path))
}

pub fn imported() -> bool {
    IMPORTED.swap(false, Ordering::Relaxed)
}

fn push(event: Event) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    s.typed.push(event);
    wake(&s);
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_nrl_NrlActivity_nativeText(env: Env, _this: *mut c_void, text: *mut c_void) {
    unsafe {
        let length: unsafe extern "system" fn(Env, *mut c_void) -> i32 = entry(env, 164);
        let chars: unsafe extern "system" fn(Env, *mut c_void, *mut u8) -> *const u16 = entry(env, 165);
        let release: unsafe extern "system" fn(Env, *mut c_void, *const u16) = entry(env, 166);
        let units = chars(env, text, std::ptr::null_mut());
        if units.is_null() {
            return;
        }
        let typed = String::from_utf16_lossy(std::slice::from_raw_parts(units, length(env, text).max(0) as usize));
        release(env, text, units);
        if typed == "\n" {
            push(Event::Key(Key::Enter));
        } else {
            push(Event::Text(typed));
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_nrl_NrlActivity_nativeKey(_env: Env, _this: *mut c_void, code: i32) {
    if let Some(key) = named(code) {
        push(Event::Key(key));
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_nrl_NrlActivity_nativeImported(_env: Env, _this: *mut c_void) {
    IMPORTED.store(true, Ordering::Relaxed);
    wake(&SHARED.lock().unwrap_or_else(|e| e.into_inner()));
}

fn named(code: i32) -> Option<Key> {
    match code {
        67 => Some(Key::Backspace),
        112 => Some(Key::Delete),
        66 | 160 => Some(Key::Enter),
        21 => Some(Key::Left),
        22 => Some(Key::Right),
        19 => Some(Key::Up),
        20 => Some(Key::Down),
        92 => Some(Key::PageUp),
        93 => Some(Key::PageDown),
        122 => Some(Key::Home),
        123 => Some(Key::End),
        61 => Some(Key::Tab),
        111 => Some(Key::Escape),
        _ => None,
    }
}

pub struct Android {
    looper: *mut c_void,
    queue: usize,
    window: usize,
    mods: Modifiers,
    clipboard: Option<String>,
    pending: Vec<Event>,
    pub width: u32,
    pub height: u32,
    density: f32,
}

impl Android {
    /// Waits for the activity's window; the title and size are the system's to choose.
    pub fn open(_title: &str, _width: u32, _height: u32) -> Result<Android, String> {
        let looper = unsafe { ALooper_prepare(1) };
        let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        s.looper = looper as usize;
        while s.window == 0 && !s.destroyed {
            s = CHANGED.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.destroyed {
            return Err("the activity was destroyed before it had a window".into());
        }
        let window = s.window as *mut c_void;
        let (width, height) =
            unsafe { (ANativeWindow_getWidth(window).max(1) as u32, ANativeWindow_getHeight(window).max(1) as u32) };
        drop(s);
        let mut a = Android {
            looper,
            queue: 0,
            window: 0,
            mods: Modifiers::default(),
            clipboard: None,
            pending: Vec::new(),
            width,
            height,
            density: 1.0,
        };
        a.sync();
        Ok(a)
    }

    pub fn set_title(&mut self, _title: &str) {}

    /// Follows the activity: attaches a new input queue, notices a new window or size. False once destroyed.
    fn sync(&mut self) -> bool {
        let s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if s.queue != self.queue {
            self.queue = s.queue;
            if self.queue != 0 {
                unsafe {
                    AInputQueue_attachLooper(
                        self.queue as *mut c_void,
                        self.looper,
                        1,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
            }
        }
        if s.window != 0 {
            let window = s.window as *mut c_void;
            let (w, h) = unsafe {
                (ANativeWindow_getWidth(window).max(1) as u32, ANativeWindow_getHeight(window).max(1) as u32)
            };
            if s.window != self.window || (w, h) != (self.width, self.height) {
                self.window = s.window;
                (self.width, self.height) = (w, h);
                self.density = density(s.activity as *const Activity);
                let scale = self.density;
                self.pending.push(Event::Resize(w as f32 / scale, h as f32 / scale));
            }
        } else {
            self.window = 0;
        }
        !s.destroyed
    }

    /// Copies BGRA pixels into the window's RGBA buffer.
    /// Current limit: Android shows the whole frame for a rectangle too; upgrade by writing only that part into the buffer.
    pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, _rect: (u32, u32, u32, u32)) {
        self.present(bgra, width, height);
    }

    pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
        let s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if s.window == 0 || bgra.len() < width as usize * height as usize * 4 {
            return;
        }
        let window = s.window as *mut c_void;
        unsafe {
            ANativeWindow_setBuffersGeometry(window, width as i32, height as i32, 1);
            let mut b =
                Buffer { width: 0, height: 0, stride: 0, format: 0, bits: std::ptr::null_mut(), reserved: [0; 6] };
            if ANativeWindow_lock(window, &mut b, std::ptr::null_mut()) != 0 {
                return;
            }
            let rows = (b.height.max(0) as u32).min(height) as usize;
            let cols = (b.width.max(0) as u32).min(width) as usize;
            for y in 0..rows {
                let dst = std::slice::from_raw_parts_mut((b.bits as *mut u8).add(y * b.stride as usize * 4), cols * 4);
                let src = &bgra[y * width as usize * 4..][..cols * 4];
                for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0.iter()) {
                    d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                }
            }
            ANativeWindow_unlockAndPost(window);
        }
    }

    pub fn clipboard(&mut self) -> Option<String> {
        self.clipboard.clone()
    }

    pub fn set_file_drop(&mut self, _on: bool) -> bool {
        false
    }

    pub fn native_handle(&self) -> Option<(u32, u64)> {
        None
    }

    /// Current limit: NativeActivity windows stay opaque; a transparent surface needs the window format changed before it is created.
    pub fn set_transparent(&mut self, _on: bool) -> bool {
        false
    }

    /// Current limit: Android scale, pointer shape, min size and resizable are not wired yet; they report unsupported.
    pub fn scale(&self) -> f32 {
        self.density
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

    pub fn set_clipboard(&mut self, text: &str) {
        self.clipboard = Some(text.to_string());
    }

    /// A text field has the focus: bring up the soft keyboard.
    pub fn set_ime_area(&mut self, _r: Rect) {
        if call(c"showKeyboard", None) {
            return;
        }
        let activity = SHARED.lock().unwrap_or_else(|e| e.into_inner()).activity;
        if activity != 0 {
            unsafe { ANativeActivity_showSoftInput(activity as *mut Activity, 1) };
        }
    }

    pub fn set_accessibility(&mut self, _tree: &crate::a11y::Tree) {}

    /// Waits up to `ms` milliseconds for input; true when some is queued.
    pub fn wait(&mut self, ms: i32) -> bool {
        if !self.pending.is_empty() {
            return true;
        }
        let ident = unsafe { ALooper_pollOnce(ms, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        // A wake (-1) means the activity changed; an ident of 1 means input.
        ident == 1 || ident == -1
    }

    /// The next events; waits for one when `block` and none are queued. `None` when the activity is gone.
    pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
        loop {
            if !self.sync() {
                return None;
            }
            self.read_input();
            self.pending.append(&mut SHARED.lock().unwrap_or_else(|e| e.into_inner()).typed);
            if !block || !self.pending.is_empty() {
                return Some(std::mem::take(&mut self.pending));
            }
            unsafe { ALooper_pollOnce(-1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
        }
    }

    fn read_input(&mut self) {
        // Held across the reads: `queue_destroyed` detaches the queue under the same lock.
        let s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if s.queue == 0 {
            return;
        }
        let queue = s.queue as *mut c_void;
        unsafe {
            let mut event = std::ptr::null_mut();
            while AInputQueue_getEvent(queue, &mut event) >= 0 {
                if AInputQueue_preDispatchEvent(queue, event) != 0 {
                    continue;
                }
                let handled = match AInputEvent_getType(event) {
                    1 => self.key(event),
                    2 => self.motion(event),
                    _ => false,
                };
                AInputQueue_finishEvent(queue, event, handled as c_int);
            }
        }
    }

    unsafe fn motion(&mut self, event: *mut c_void) -> bool {
        unsafe {
            let action = AMotionEvent_getAction(event);
            let index = ((action & 0xff00) >> 8) as usize;
            let scale = self.density;
            let at = |i: usize| point(AMotionEvent_getX(event, i) / scale, AMotionEvent_getY(event, i) / scale);
            let id = |i: usize| AMotionEvent_getPointerId(event, i) as u32 as u64;
            match action & 0xff {
                0 | 5 => self.pending.push(Event::Touch(id(index), Phase::Start, at(index))),
                1 | 6 => self.pending.push(Event::Touch(id(index), Phase::End, at(index))),
                2 => {
                    for i in 0..AMotionEvent_getPointerCount(event) {
                        self.pending.push(Event::Touch(id(i), Phase::Move, at(i)));
                    }
                }
                3 => {
                    for i in 0..AMotionEvent_getPointerCount(event) {
                        self.pending.push(Event::Touch(id(i), Phase::End, at(i)));
                    }
                }
                _ => return false,
            }
            true
        }
    }

    unsafe fn key(&mut self, event: *mut c_void) -> bool {
        unsafe {
            let meta = AKeyEvent_getMetaState(event);
            let mods = Modifiers {
                shift: meta & 1 != 0,
                ctrl: meta & 0x1000 != 0,
                alt: meta & 2 != 0,
                meta: meta & 0x10000 != 0,
            };
            if mods != self.mods {
                self.mods = mods;
                self.pending.push(Event::Modifiers(mods));
            }
            if AKeyEvent_getAction(event) != 0 {
                return false;
            }
            let code = AKeyEvent_getKeyCode(event);
            if let Some(k) = named(code) {
                self.pending.push(Event::Key(k));
                return true;
            }
            // US letters and digits: AKEYCODE_A (29) to Z (54), 0 (7) to 9 (16), space (62).
            //
            // `scale` is the screen density divided by 160, read from the activity's asset configuration, so layouts use density independent pixels.
            let c = match code {
                29..=54 => (b'a' + (code - 29) as u8) as char,
                7..=16 => (b'0' + (code - 7) as u8) as char,
                62 => ' ',
                55 => ',',
                56 => '.',
                68 => '`',
                69 => '-',
                70 => '=',
                71 => '[',
                72 => ']',
                73 => '\\',
                74 => ';',
                75 => '\'',
                76 => '/',
                77 => '@',
                _ => return false,
            };
            if mods.ctrl || mods.alt || mods.meta {
                self.pending.push(Event::Key(Key::Char(c)));
            } else {
                const PLAIN: &str = "0123456789`-=[]\\;',./";
                const SHIFTED: &str = ")!@#$%^&*(~_+{}|:\"<>?";
                let c = match PLAIN.chars().position(|p| p == c) {
                    Some(at) if mods.shift => SHIFTED.chars().nth(at).unwrap_or(c),
                    _ if mods.shift => c.to_ascii_uppercase(),
                    _ => c,
                };
                self.pending.push(Event::Text(c.to_string()));
            }
            true
        }
    }
}

//! A Wayland window spoken over the raw wire protocol: a Unix socket to the compositor, no `libwayland`. The
//! window is an `xdg_toplevel` showing `wl_shm` buffers; input comes from `wl_seat` (pointer, keyboard, touch), the
//! clipboard from `wl_data_device`, and accessibility goes out over AT-SPI as on X11. Keys are mapped by
//! `libxkbcommon` when it can be opened at run time, else by a US layout table.
//!
//! Current limit: no xdg-decoration fallback (GNOME draws no title bar), no fractional/HiDPI scale, no text-input-v3
//! (IME), cursor only through `wp_cursor_shape_v1`; add them when Wayland becomes a primary target.

use super::atspi::Bridge;
use super::x11::{NFds, keysym_key};
use crate::geometry::{Point, Rect, point};
use crate::ui::{Event, FileDrop, Key, Modifiers, Phase};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
type Off = std::ffi::c_long;
/// `off_t` is 64-bit on every BSD, 32-bit ones included
#[cfg(not(target_os = "linux"))]
type Off = i64;
#[cfg(target_os = "linux")]
type Len = usize;
#[cfg(not(target_os = "linux"))]
type Len = u32;
#[cfg(target_os = "linux")]
type IovLen = usize;
#[cfg(not(target_os = "linux"))]
type IovLen = c_int;
#[cfg(target_os = "linux")]
const SOL_SOCKET: c_int = 1;
#[cfg(not(target_os = "linux"))]
const SOL_SOCKET: c_int = 0xffff;
#[cfg(target_os = "linux")]
const DONTWAIT: c_int = 0x40;
#[cfg(not(target_os = "linux"))]
const DONTWAIT: c_int = 0x80;
const SCM_RIGHTS: c_int = 1;

#[repr(C)]
struct IoVec {
    base: *mut c_void,
    len: usize,
}

#[repr(C)]
struct MsgHdr {
    name: *mut c_void,
    namelen: u32,
    iov: *mut IoVec,
    iovlen: IovLen,
    control: *mut c_void,
    controllen: Len,
    flags: c_int,
}

#[repr(C)]
struct CmsgHdr {
    len: Len,
    level: c_int,
    kind: c_int,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn sendmsg(fd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut MsgHdr, flags: c_int) -> isize;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, offset: Off) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn pipe(fds: *mut c_int) -> c_int;
    fn poll(fds: *mut PollFd, n: NFds, timeout: c_int) -> c_int;
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const fn align(n: usize) -> usize {
    (n + size_of::<usize>() - 1) & !(size_of::<usize>() - 1)
}

/// Where a control message's payload starts, `CMSG_DATA`.
const CMSG_DATA: usize = align(size_of::<CmsgHdr>());

fn readable(fd: RawFd, ms: i32) -> bool {
    let mut p = PollFd { fd, events: 1, revents: 0 };
    unsafe { poll(&mut p, 1, ms) > 0 }
}

/// One request being built: header, then 32-bit words, strings padded to 4 bytes.
struct Msg(Vec<u8>);

impl Msg {
    fn new(object: u32, opcode: u16) -> Msg {
        let mut v = Vec::with_capacity(32);
        v.extend(object.to_ne_bytes());
        v.extend((opcode as u32).to_ne_bytes());
        Msg(v)
    }

    fn u(mut self, v: u32) -> Msg {
        self.0.extend(v.to_ne_bytes());
        self
    }

    fn i(self, v: i32) -> Msg {
        self.u(v as u32)
    }

    fn s(mut self, s: &str) -> Msg {
        self = self.u(s.len() as u32 + 1);
        self.0.extend(s.as_bytes());
        self.0.push(0);
        while !self.0.len().is_multiple_of(4) {
            self.0.push(0);
        }
        self
    }
}

/// An event's arguments, read in order.
struct Args<'a> {
    b: &'a [u8],
    at: usize,
}

impl Args<'_> {
    fn u(&mut self) -> u32 {
        let v = self.b.get(self.at..self.at + 4).map_or(0, |w| u32::from_ne_bytes([w[0], w[1], w[2], w[3]]));
        self.at += 4;
        v
    }

    fn i(&mut self) -> i32 {
        self.u() as i32
    }

    /// A 24.8 fixed-point number.
    fn f(&mut self) -> f32 {
        self.i() as f32 / 256.0
    }

    fn s(&mut self) -> String {
        let len = self.u() as usize;
        let text = self
            .b
            .get(self.at..self.at + len.saturating_sub(1))
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        self.at += (len + 3) & !3;
        text
    }
}

/// The socket: outgoing bytes and file descriptors, incoming bytes and the descriptors that came with them.
struct Wire {
    stream: UnixStream,
    out: Vec<u8>,
    out_fds: Vec<RawFd>,
    input: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    eof: bool,
}

impl Wire {
    fn send(&mut self, mut m: Msg) {
        // The header's size field is 16 bits; a longer request cannot be framed, so it is dropped.
        if m.0.len() > u16::MAX as usize {
            return;
        }
        let size = m.0.len() as u32;
        let word = u32::from_ne_bytes([m.0[4], m.0[5], m.0[6], m.0[7]]) | size << 16;
        m.0[4..8].copy_from_slice(&word.to_ne_bytes());
        self.out.extend(m.0);
    }

    fn send_fd(&mut self, m: Msg, fd: RawFd) {
        // Only queue the descriptor for a message `send` will keep, or the next message would carry it.
        if m.0.len() <= u16::MAX as usize {
            self.out_fds.push(fd);
        }
        self.send(m);
    }

    fn flush(&mut self) {
        let mut sent = 0;
        while sent < self.out.len() {
            let mut iov = IoVec { base: self.out[sent..].as_mut_ptr() as *mut c_void, len: self.out.len() - sent };
            let mut control = [0usize; 32];
            let mut msg = MsgHdr {
                name: std::ptr::null_mut(),
                namelen: 0,
                iov: &mut iov,
                iovlen: 1,
                control: std::ptr::null_mut(),
                controllen: 0,
                flags: 0,
            };
            if !self.out_fds.is_empty() {
                let n = self.out_fds.len() * 4;
                let base = control.as_mut_ptr() as *mut u8;
                unsafe {
                    std::ptr::write_unaligned(
                        base as *mut CmsgHdr,
                        CmsgHdr { len: (CMSG_DATA + n) as Len, level: SOL_SOCKET, kind: SCM_RIGHTS },
                    );
                    for (k, fd) in self.out_fds.iter().enumerate() {
                        std::ptr::write_unaligned(base.add(CMSG_DATA + k * 4) as *mut c_int, *fd);
                    }
                }
                msg.control = base as *mut c_void;
                msg.controllen = (CMSG_DATA + align(n)) as Len;
            }
            let r = unsafe { sendmsg(self.stream.as_raw_fd(), &msg, 0) };
            if r <= 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                self.eof = true;
                break;
            }
            self.out_fds.clear();
            sent += r as usize;
        }
        self.out.clear();
    }

    /// Reads what is waiting without blocking; false when nothing was.
    fn recv(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut control = [0usize; 32];
        let mut iov = IoVec { base: buf.as_mut_ptr() as *mut c_void, len: buf.len() };
        let mut msg = MsgHdr {
            name: std::ptr::null_mut(),
            namelen: 0,
            iov: &mut iov,
            iovlen: 1,
            control: control.as_mut_ptr() as *mut c_void,
            controllen: size_of_val(&control) as Len,
            flags: 0,
        };
        let r = unsafe { recvmsg(self.stream.as_raw_fd(), &mut msg, DONTWAIT) };
        if r <= 0 {
            if r == 0 {
                self.eof = true;
            }
            return false;
        }
        let base = control.as_ptr() as *const u8;
        let total = msg.controllen as usize;
        let mut at = 0;
        while at + size_of::<CmsgHdr>() <= total {
            let h = unsafe { std::ptr::read_unaligned(base.add(at) as *const CmsgHdr) };
            let len = h.len as usize;
            if len < CMSG_DATA {
                break;
            }
            if h.level == SOL_SOCKET && h.kind == SCM_RIGHTS {
                for k in 0..(len - CMSG_DATA) / 4 {
                    let fd = unsafe { std::ptr::read_unaligned(base.add(at + CMSG_DATA + k * 4) as *const c_int) };
                    self.fds.push_back(unsafe { OwnedFd::from_raw_fd(fd) });
                }
            }
            at += CMSG_DATA + align(len - CMSG_DATA);
        }
        self.input.extend_from_slice(&buf[..r as usize]);
        true
    }
}

/// `libxkbcommon`, opened at run time.
struct Xkb {
    context: *mut c_void,
    keymap: *mut c_void,
    state: *mut c_void,
    keymap_new_from_string: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> *mut c_void,
    keymap_unref: unsafe extern "C" fn(*mut c_void),
    state_new: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    state_unref: unsafe extern "C" fn(*mut c_void),
    update_mask: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32, u32, u32) -> c_int,
    one_sym: unsafe extern "C" fn(*mut c_void, u32) -> u32,
    utf8: unsafe extern "C" fn(*mut c_void, u32, *mut c_char, usize) -> c_int,
}

impl Xkb {
    #[allow(clippy::missing_transmute_annotations)]
    fn open() -> Option<Xkb> {
        unsafe {
            let library = [
                "libxkbcommon.so.0",
                "libxkbcommon.so",
                "/usr/pkg/lib/libxkbcommon.so",
                "/usr/X11R7/lib/libxkbcommon.so",
            ]
            .iter()
            .map(|n| dlopen(CString::new(*n).expect("no nul").as_ptr(), 2))
            .find(|h| !h.is_null())?;
            macro_rules! sym {
                ($name:literal) => {{
                    let p = dlsym(library, concat!($name, "\0").as_ptr() as *const c_char);
                    if p.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, _>(p)
                }};
            }
            let context_new: unsafe extern "C" fn(c_int) -> *mut c_void = sym!("xkb_context_new");
            let context = context_new(0);
            if context.is_null() {
                return None;
            }
            Some(Xkb {
                context,
                keymap: std::ptr::null_mut(),
                state: std::ptr::null_mut(),
                keymap_new_from_string: sym!("xkb_keymap_new_from_string"),
                keymap_unref: sym!("xkb_keymap_unref"),
                state_new: sym!("xkb_state_new"),
                state_unref: sym!("xkb_state_unref"),
                update_mask: sym!("xkb_state_update_mask"),
                one_sym: sym!("xkb_state_key_get_one_sym"),
                utf8: sym!("xkb_state_key_get_utf8"),
            })
        }
    }

    fn set_keymap(&mut self, text: &CString) {
        unsafe {
            let keymap = (self.keymap_new_from_string)(self.context, text.as_ptr(), 1, 0);
            if keymap.is_null() {
                return;
            }
            if !self.state.is_null() {
                (self.state_unref)(self.state);
                (self.keymap_unref)(self.keymap);
            }
            self.keymap = keymap;
            self.state = (self.state_new)(keymap);
        }
    }
}

/// A US layout for when `libxkbcommon` is missing: evdev code to (plain, shifted).
fn us_layout(code: u32) -> Option<(char, char)> {
    const ROWS: [(u32, &str, &str); 4] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    if code == 57 {
        return Some((' ', ' '));
    }
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let k = code.checked_sub(*first)? as usize;
        Some((plain.chars().nth(k)?, shifted.chars().nth(k)?))
    })
}

/// The X keysym of an evdev code without XKB: the special keys, then Latin-1 from [`us_layout`].
fn fallback_keysym(code: u32, shift: bool) -> u32 {
    match code {
        14 => 0xff08,
        111 => 0xffff,
        28 | 96 => 0xff0d,
        105 => 0xff51,
        106 => 0xff53,
        103 => 0xff52,
        108 => 0xff54,
        102 => 0xff50,
        107 => 0xff57,
        104 => 0xff55,
        109 => 0xff56,
        15 => 0xff09,
        1 => 0xff1b,
        _ => us_layout(code).map_or(0, |(plain, shifted)| if shift { shifted } else { plain } as u32),
    }
}

/// Both halves of the shared-memory pixels: one file, two `wl_buffer`s, so one can be drawn while the
/// compositor still reads the other.
struct Pool {
    id: u32,
    _file: File,
    map: *mut u8,
    size: usize,
    buffers: [u32; 2],
    busy: [bool; 2],
    width: u32,
    height: u32,
}

pub struct Wayland {
    wire: Wire,
    next: u32,
    registry: u32,
    globals: Vec<(u32, String, u32)>,
    sync: u32,
    synced: bool,
    compositor: u32,
    compositor_version: u32,
    shm: u32,
    wm_base: u32,
    seat: u32,
    data_manager: u32,
    decorations: u32,
    /// This window's decoration object, 0 when the compositor has none.
    decoration: u32,
    cursor_shapes: u32,
    surface: u32,
    xdg_surface: u32,
    toplevel: u32,
    pointer: u32,
    keyboard: u32,
    touch: u32,
    data_device: u32,
    cursor: u32,
    pool: Option<Pool>,
    configured: bool,
    size: Option<(u32, u32)>,
    closed: bool,
    pending: Vec<Event>,
    at: Point,
    touches: HashMap<i32, Point>,
    serial: u32,
    mods: Modifiers,
    caps: bool,
    xkb: Option<Xkb>,
    rate: i32,
    delay: i32,
    held: Option<(u32, Instant)>,
    offers: HashMap<u32, Vec<String>>,
    selection: Option<u32>,
    source: Option<(u32, String)>,
    /// The file drag over the window: its offer and last point.
    drag: Option<(u32, Point)>,
    data_version: u32,
    transparent: bool,
    atspi: Option<Bridge>,
    pub width: u32,
    pub height: u32,
}

const TEXT_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

impl Wayland {
    pub fn open(title: &str, width: u32, height: u32) -> Result<Wayland, String> {
        let name = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
        let path = std::path::PathBuf::from(&name);
        let path = if path.is_absolute() {
            path
        } else {
            std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?)
                .join(path)
        };
        let stream = UnixStream::connect(&path)
            .map_err(|e| format!("cannot reach the Wayland compositor at {}: {e}", path.display()))?;
        let wire =
            Wire { stream, out: Vec::new(), out_fds: Vec::new(), input: Vec::new(), fds: VecDeque::new(), eof: false };
        let mut w = Wayland {
            wire,
            next: 2,
            registry: 0,
            globals: Vec::new(),
            sync: 0,
            synced: false,
            compositor: 0,
            compositor_version: 1,
            shm: 0,
            wm_base: 0,
            seat: 0,
            data_manager: 0,
            decorations: 0,
            decoration: 0,
            cursor_shapes: 0,
            surface: 0,
            xdg_surface: 0,
            toplevel: 0,
            pointer: 0,
            keyboard: 0,
            touch: 0,
            data_device: 0,
            cursor: 0,
            pool: None,
            configured: false,
            size: None,
            closed: false,
            pending: Vec::new(),
            at: point(0.0, 0.0),
            touches: HashMap::new(),
            serial: 0,
            mods: Modifiers::default(),
            caps: false,
            xkb: None,
            rate: 25,
            delay: 600,
            held: None,
            offers: HashMap::new(),
            selection: None,
            source: None,
            drag: None,
            data_version: 1,
            transparent: false,
            atspi: None,
            width,
            height,
        };
        w.registry = w.id();
        w.wire.send(Msg::new(1, 1).u(w.registry));
        w.roundtrip();
        for (name, interface, version) in w.globals.clone() {
            let v = |max: u32| version.min(max);
            match interface.as_str() {
                "wl_compositor" => {
                    w.compositor_version = v(4);
                    w.compositor = w.bind(name, &interface, v(4));
                }
                "wl_shm" => w.shm = w.bind(name, &interface, 1),
                "xdg_wm_base" => w.wm_base = w.bind(name, &interface, 1),
                "wl_seat" if w.seat == 0 => w.seat = w.bind(name, &interface, v(5)),
                "wl_data_device_manager" => {
                    w.data_version = v(3);
                    w.data_manager = w.bind(name, &interface, v(3));
                }
                "zxdg_decoration_manager_v1" => w.decorations = w.bind(name, &interface, 1),
                "wp_cursor_shape_manager_v1" => w.cursor_shapes = w.bind(name, &interface, 1),
                _ => {}
            }
        }
        if w.compositor == 0 || w.shm == 0 || w.wm_base == 0 {
            return Err("the Wayland compositor lacks wl_compositor, wl_shm or xdg_wm_base".into());
        }
        if w.data_manager != 0 && w.seat != 0 {
            w.data_device = w.id();
            w.wire.send(Msg::new(w.data_manager, 1).u(w.data_device).u(w.seat));
        }
        w.surface = w.id();
        w.wire.send(Msg::new(w.compositor, 0).u(w.surface));
        w.xdg_surface = w.id();
        w.wire.send(Msg::new(w.wm_base, 2).u(w.xdg_surface).u(w.surface));
        w.toplevel = w.id();
        w.wire.send(Msg::new(w.xdg_surface, 1).u(w.toplevel));
        w.wire.send(Msg::new(w.toplevel, 2).s(title));
        w.wire.send(Msg::new(w.toplevel, 3).s("nrl"));
        if w.decorations != 0 {
            let decoration = w.id();
            w.wire.send(Msg::new(w.decorations, 1).u(decoration).u(w.toplevel));
            w.wire.send(Msg::new(decoration, 1).u(2));
            w.decoration = decoration;
        }
        w.wire.send(Msg::new(w.surface, 6));
        let start = Instant::now();
        while !w.configured && !w.closed && start.elapsed() < Duration::from_secs(5) {
            w.pump(100);
        }
        if !w.configured {
            return Err("the Wayland compositor never configured the window".into());
        }
        w.atspi = Bridge::connect(title);
        Ok(w)
    }

    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    fn bind(&mut self, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.id();
        self.wire.send(Msg::new(self.registry, 0).u(name).s(interface).u(version).u(id));
        id
    }

    fn roundtrip(&mut self) {
        self.sync = self.id();
        self.synced = false;
        self.wire.send(Msg::new(1, 0).u(self.sync));
        let start = Instant::now();
        while !self.synced && !self.closed && start.elapsed() < Duration::from_secs(5) {
            self.pump(100);
        }
    }

    /// Sends what is queued, waits up to `ms` for the compositor, reads and handles what came.
    fn pump(&mut self, ms: i32) {
        self.wire.flush();
        if readable(self.wire.stream.as_raw_fd(), ms) {
            while self.wire.recv() {}
        }
        while self.wire.input.len() >= 8 {
            let input = &self.wire.input;
            let object = u32::from_ne_bytes([input[0], input[1], input[2], input[3]]);
            let word = u32::from_ne_bytes([input[4], input[5], input[6], input[7]]);
            let size = (word >> 16) as usize;
            if size < 8 || input.len() < size {
                break;
            }
            let body = input[8..size].to_vec();
            self.wire.input.drain(..size);
            self.handle(object, word & 0xffff, Args { b: &body, at: 0 });
        }
        if self.wire.eof {
            self.closed = true;
        }
    }

    fn handle(&mut self, object: u32, op: u32, mut a: Args) {
        match object {
            // A drag over the window: enter(serial, surface, x, y, offer), leave, motion(time, x, y), drop.
            1 => {
                if op == 0 {
                    let (target, code, message) = (a.u(), a.u(), a.s());
                    eprintln!("nrl: Wayland protocol error on object {target}: {code} {message}");
                    self.closed = true;
                }
            }
            o if o == self.sync => self.synced = true,
            o if o == self.registry => {
                if op == 0 {
                    let (name, interface, version) = (a.u(), a.s(), a.u());
                    self.globals.push((name, interface, version));
                }
            }
            o if o == self.wm_base => {
                if op == 0 {
                    let serial = a.u();
                    self.wire.send(Msg::new(self.wm_base, 3).u(serial));
                }
            }
            o if o == self.xdg_surface => {
                if op == 0 {
                    let serial = a.u();
                    self.wire.send(Msg::new(self.xdg_surface, 4).u(serial));
                    self.configured = true;
                    if let Some((w, h)) = self.size.take() {
                        (self.width, self.height) = (w, h);
                    }
                    self.pending.push(Event::Resize(self.width as f32, self.height as f32));
                }
            }
            o if o == self.toplevel => match op {
                0 => {
                    let (w, h) = (a.i(), a.i());
                    if w > 0 && h > 0 {
                        self.size = Some((w as u32, h as u32));
                    }
                }
                1 => self.closed = true,
                _ => {}
            },
            o if o == self.seat => {
                if op == 0 {
                    let caps = a.u();
                    if caps & 1 != 0 && self.pointer == 0 {
                        self.pointer = self.id();
                        self.wire.send(Msg::new(self.seat, 0).u(self.pointer));
                        if self.cursor_shapes != 0 {
                            self.cursor = self.id();
                            self.wire.send(Msg::new(self.cursor_shapes, 1).u(self.cursor).u(self.pointer));
                        }
                    }
                    if caps & 2 != 0 && self.keyboard == 0 {
                        self.keyboard = self.id();
                        self.wire.send(Msg::new(self.seat, 1).u(self.keyboard));
                    }
                    if caps & 4 != 0 && self.touch == 0 {
                        self.touch = self.id();
                        self.wire.send(Msg::new(self.seat, 2).u(self.touch));
                    }
                }
            }
            o if o == self.pointer => self.pointer_event(op, a),
            o if o == self.keyboard => self.keyboard_event(op, a),
            o if o == self.touch => self.touch_event(op, a),
            o if o == self.data_device => match op {
                0 => {
                    let offer = a.u();
                    self.offers.insert(offer, Vec::new());
                }
                5 => {
                    let offer = a.u();
                    if let Some(old) = self.selection.take().filter(|old| *old != offer) {
                        self.offers.remove(&old);
                        self.wire.send(Msg::new(old, 2));
                    }
                    self.selection = (offer != 0).then_some(offer);
                }
                1 => {
                    let serial = a.u();
                    let _surface = a.u();
                    let at = point(a.f(), a.f());
                    let offer = a.u();
                    if self.offers.get(&offer).is_some_and(|m| m.iter().any(|t| t == "text/uri-list")) {
                        self.wire.send(Msg::new(offer, 0).u(serial).s("text/uri-list"));
                        self.wire.flush();
                        self.drag = Some((offer, at));
                        self.pending.push(Event::FileDrop(FileDrop::Enter(at)));
                    }
                }
                2 => {
                    if let Some((offer, _)) = self.drag.take() {
                        self.offers.remove(&offer);
                        self.wire.send(Msg::new(offer, 2));
                        self.wire.flush();
                        self.pending.push(Event::FileDrop(FileDrop::Leave));
                    }
                }
                3 => {
                    let _time = a.u();
                    let at = point(a.f(), a.f());
                    if let Some((_, p)) = self.drag.as_mut() {
                        *p = at;
                        self.pending.push(Event::FileDrop(FileDrop::Over(at)));
                    }
                }
                4 => {
                    if let Some((offer, at)) = self.drag.take() {
                        let files = self.dropped_files(offer);
                        // Finish (v3) tells the source the drop was used; destroy then frees the offer.
                        if self.data_version >= 3 {
                            self.wire.send(Msg::new(offer, 3));
                        }
                        self.wire.send(Msg::new(offer, 2));
                        self.wire.flush();
                        self.offers.remove(&offer);
                        self.pending.push(Event::FileDrop(FileDrop::Drop(at, files)));
                    }
                }
                _ => {}
            },
            o if self.source.as_ref().is_some_and(|s| s.0 == o) => match op {
                1 => {
                    let _mime = a.s();
                    if let (Some(fd), Some((_, text))) = (self.wire.fds.pop_front(), self.source.as_ref()) {
                        // Current limit: blocking write, stalls on a reader slower than the pipe buffer (64 KiB); move to a
                        // writer thread when large copies matter.
                        let _ = File::from(fd).write_all(text.as_bytes());
                    }
                }
                2 => {
                    self.wire.send(Msg::new(o, 1));
                    self.source = None;
                }
                _ => {}
            },
            o if self.offers.contains_key(&o) => {
                if op == 0 {
                    let mime = a.s();
                    self.offers.entry(o).or_default().push(mime);
                }
            }
            o => {
                if let Some(pool) = self.pool.as_mut()
                    && let Some(k) = pool.buffers.iter().position(|b| *b == o)
                {
                    pool.busy[k] = false;
                }
            }
        }
    }

    fn pointer_event(&mut self, op: u32, mut a: Args) {
        match op {
            0 => {
                let serial = a.u();
                let _surface = a.u();
                self.at = point(a.f(), a.f());
                if self.cursor != 0 {
                    self.wire.send(Msg::new(self.cursor, 1).u(serial).u(1));
                }
                self.pending.push(Event::MouseMove(self.at));
            }
            2 => {
                let _time = a.u();
                self.at = point(a.f(), a.f());
                self.pending.push(Event::MouseMove(self.at));
            }
            3 => {
                self.serial = a.u();
                let (_time, button, state) = (a.u(), a.u(), a.u());
                if button == 0x110 {
                    self.pending.push(if state == 1 { Event::MouseDown(self.at) } else { Event::MouseUp(self.at) });
                }
            }
            4 => {
                let (_time, axis, value) = (a.u(), a.u(), a.f());
                if axis == 0 {
                    // About ten units a wheel notch, which is one line.
                    self.pending.push(Event::Scroll(self.at, value / 10.0));
                }
            }
            _ => {}
        }
    }

    fn keyboard_event(&mut self, op: u32, mut a: Args) {
        match op {
            0 => {
                let (format, size) = (a.u(), a.u() as usize);
                let Some(fd) = self.wire.fds.pop_front() else { return };
                if format != 1 || size == 0 {
                    return;
                }
                if self.xkb.is_none() {
                    self.xkb = Xkb::open();
                }
                let Some(xkb) = self.xkb.as_mut() else { return };
                unsafe {
                    let map = mmap(std::ptr::null_mut(), size, 1, 2, fd.as_raw_fd(), 0);
                    if map as isize == -1 {
                        return;
                    }
                    let bytes = std::slice::from_raw_parts(map as *const u8, size);
                    let end = bytes.iter().position(|b| *b == 0).unwrap_or(size);
                    if let Ok(text) = CString::new(&bytes[..end]) {
                        xkb.set_keymap(&text);
                    }
                    munmap(map, size);
                }
            }
            2 => self.held = None,
            3 => {
                self.serial = a.u();
                let (_time, code, state) = (a.u(), a.u(), a.u());
                if state == 1 {
                    if let Some(e) = self.translate(code) {
                        self.pending.push(e);
                    }
                    // Modifier keys never repeat.
                    if self.rate > 0 && !matches!(code, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126) {
                        self.held = Some((code, Instant::now() + Duration::from_millis(self.delay.max(0) as u64)));
                    }
                } else if self.held.is_some_and(|(held, _)| held == code) {
                    self.held = None;
                }
            }
            4 => {
                let _serial = a.u();
                let (depressed, latched, locked, group) = (a.u(), a.u(), a.u(), a.u());
                if let Some(xkb) = self.xkb.as_ref().filter(|x| !x.state.is_null()) {
                    unsafe { (xkb.update_mask)(xkb.state, depressed, latched, locked, 0, 0, group) };
                }
                // The standard masks: Shift, Lock, Control, Mod1 (Alt), Mod4 (Super).
                let m = depressed | latched;
                self.caps = locked & 2 != 0;
                let mods = Modifiers { shift: m & 1 != 0, ctrl: m & 4 != 0, alt: m & 8 != 0, meta: m & 64 != 0 };
                if mods != self.mods {
                    self.mods = mods;
                    self.pending.push(Event::Modifiers(mods));
                }
            }
            5 => {
                (self.rate, self.delay) = (a.i(), a.i());
            }
            _ => {}
        }
    }

    fn touch_event(&mut self, op: u32, mut a: Args) {
        match op {
            0 => {
                self.serial = a.u();
                let (_time, _surface, id) = (a.u(), a.u(), a.i());
                let p = point(a.f(), a.f());
                self.touches.insert(id, p);
                self.pending.push(Event::Touch(id as u32 as u64, Phase::Start, p));
            }
            1 => {
                let (_serial, _time, id) = (a.u(), a.u(), a.i());
                let p = self.touches.remove(&id).unwrap_or(self.at);
                self.pending.push(Event::Touch(id as u32 as u64, Phase::End, p));
            }
            2 => {
                let (_time, id) = (a.u(), a.i());
                let p = point(a.f(), a.f());
                self.touches.insert(id, p);
                self.pending.push(Event::Touch(id as u32 as u64, Phase::Move, p));
            }
            4 => {
                for (id, p) in std::mem::take(&mut self.touches) {
                    self.pending.push(Event::Touch(id as u32 as u64, Phase::End, p));
                }
            }
            _ => {}
        }
    }

    /// The event an evdev key code makes now: a [`Key`], else the text it types.
    fn translate(&self, code: u32) -> Option<Event> {
        let (sym, text) = match self.xkb.as_ref().filter(|x| !x.state.is_null()) {
            Some(xkb) => unsafe {
                let sym = (xkb.one_sym)(xkb.state, code + 8);
                let mut buf = [0 as c_char; 64];
                let n = (xkb.utf8)(xkb.state, code + 8, buf.as_mut_ptr(), buf.len()).clamp(0, 63) as usize;
                let bytes: Vec<u8> = buf[..n].iter().map(|c| *c as u8).collect();
                (sym, String::from_utf8_lossy(&bytes).into_owned())
            },
            None => {
                let letter = us_layout(code).is_some_and(|(c, _)| c.is_ascii_alphabetic());
                let shift = self.mods.shift ^ (self.caps && letter);
                let sym = fallback_keysym(code, shift);
                let text = if sym < 0x100 { char::from(sym as u8).to_string() } else { String::new() };
                (sym, text)
            }
        };
        if let Some(key) = keysym_key(sym, self.mods) {
            return Some(Event::Key(key));
        }
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        (!text.is_empty() && !self.mods.ctrl).then_some(Event::Text(text))
    }

    /// Key repeat, which Wayland leaves to the client.
    fn repeat(&mut self) {
        let Some((code, due)) = self.held else { return };
        let now = Instant::now();
        if now < due {
            return;
        }
        if let Some(e) = self.translate(code)
            && !matches!(e, Event::Key(Key::Escape | Key::Tab | Key::Enter))
        {
            self.pending.push(e);
        }
        self.held = Some((code, now + Duration::from_millis(1000 / self.rate.max(1) as u64)));
    }

    fn repeat_wait(&self) -> Option<i32> {
        self.held.map(|(_, due)| due.saturating_duration_since(Instant::now()).as_millis() as i32)
    }

    /// Server-side (2) or client-side (1) decorations.
    pub fn set_decorations(&mut self, on: bool) {
        if self.decoration != 0 {
            self.wire.send(Msg::new(self.decoration, 1).u(if on { 2 } else { 1 }));
            self.wire.flush();
        }
    }

    /// `xdg_toplevel.move`, with the serial of the press that started it.
    pub fn start_drag(&mut self) {
        self.wire.send(Msg::new(self.toplevel, 5).u(self.seat).u(self.serial));
        self.wire.flush();
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.wire.send(if on { Msg::new(self.toplevel, 11).u(0) } else { Msg::new(self.toplevel, 12) });
        self.wire.flush();
    }

    pub fn set_title(&mut self, title: &str) {
        self.wire.send(Msg::new(self.toplevel, 2).s(title));
        self.wire.flush();
    }

    /// Current limit: Wayland shows the whole frame for a rectangle too; upgrade with wl_surface.damage_buffer on that rectangle.
    pub fn present_rect(&mut self, bgra: &mut [u8], width: u32, height: u32, _rect: (u32, u32, u32, u32)) {
        self.present(bgra, width, height);
    }

    pub fn present(&mut self, bgra: &mut [u8], width: u32, height: u32) {
        let frame = width as usize * height as usize * 4;
        if !self.configured || frame == 0 || bgra.len() < frame {
            return;
        }
        if self.pool.as_ref().is_none_or(|p| (p.width, p.height) != (width, height)) {
            self.drop_pool();
            self.pool = self.make_pool(width, height);
        }
        let mut free = self.pool.as_ref().and_then(|p| p.busy.iter().position(|b| !b));
        for _ in 0..10 {
            if free.is_some() || self.closed {
                break;
            }
            self.pump(16);
            free = self.pool.as_ref().and_then(|p| p.busy.iter().position(|b| !b));
        }
        let (Some(k), Some(pool)) = (free, self.pool.as_mut()) else { return };
        unsafe { std::ptr::copy_nonoverlapping(bgra.as_ptr(), pool.map.add(k * frame), frame) };
        pool.busy[k] = true;
        let buffer = pool.buffers[k];
        self.wire.send(Msg::new(self.surface, 1).u(buffer).i(0).i(0));
        if self.compositor_version >= 4 {
            self.wire.send(Msg::new(self.surface, 9).i(0).i(0).i(width as i32).i(height as i32));
        } else {
            self.wire.send(Msg::new(self.surface, 2).i(0).i(0).i(width as i32).i(height as i32));
        }
        self.wire.send(Msg::new(self.surface, 6));
        self.wire.flush();
    }

    fn make_pool(&mut self, width: u32, height: u32) -> Option<Pool> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let frame = width as usize * height as usize * 4;
        let size = frame * 2;
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let path = dir.join(format!("nrl-shm-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).ok()?;
        let _ = std::fs::remove_file(&path);
        file.set_len(size as u64).ok()?;
        let map = unsafe { mmap(std::ptr::null_mut(), size, 3, 1, file.as_raw_fd(), 0) };
        if map as isize == -1 {
            return None;
        }
        let id = self.id();
        self.wire.send_fd(Msg::new(self.shm, 0).u(id).i(size as i32), file.as_raw_fd());
        let mut buffers = [0; 2];
        for (k, b) in buffers.iter_mut().enumerate() {
            *b = self.id();
            // Format 0 is ARGB8888 (premultiplied alpha shows through), format 1 XRGB8888 (alpha ignored).
            let format = if self.transparent { 0 } else { 1 };
            self.wire.send(
                Msg::new(id, 0)
                    .u(*b)
                    .i((k * frame) as i32)
                    .i(width as i32)
                    .i(height as i32)
                    .i(width as i32 * 4)
                    .u(format),
            );
        }
        self.wire.flush();
        Some(Pool { id, _file: file, map: map as *mut u8, size, buffers, busy: [false; 2], width, height })
    }

    fn drop_pool(&mut self) {
        if let Some(pool) = self.pool.take() {
            for b in pool.buffers {
                self.wire.send(Msg::new(b, 0));
            }
            self.wire.send(Msg::new(pool.id, 1));
            self.wire.flush();
            unsafe { munmap(pool.map as *mut c_void, pool.size) };
        }
    }

    /// Pixels with alpha show through from the next frame on. Always true: the compositor composites ARGB buffers.
    /// Current limit: Wayland scale, pointer shape, min size and resizable are not wired yet; they report unsupported.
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
        None
    }

    pub fn set_transparent(&mut self, on: bool) -> bool {
        if self.transparent != on {
            self.transparent = on;
            self.drop_pool();
        }
        true
    }

    /// The bytes an offer holds for `mime`, read until the sender closes the pipe (at most 500 ms).
    fn receive(&mut self, offer: u32, mime: &str) -> Vec<u8> {
        let mut fds = [0 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return Vec::new();
        }
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        self.wire.send_fd(Msg::new(offer, 1).s(mime), write.as_raw_fd());
        self.wire.flush();
        drop(write);
        let mut file = File::from(read);
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as i32;
            if left == 0 || !readable(file.as_raw_fd(), left) {
                break;
            }
            let mut b = [0u8; 4096];
            match file.read(&mut b) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&b[..n]),
            }
        }
        out
    }

    /// The offer's file paths, from its `text/uri-list` (one `file://` URI per line).
    fn dropped_files(&mut self, offer: u32) -> Vec<String> {
        // Current limit: the drop's bytes are read on the event thread, up to 500 ms; move to a reader thread for big lists.
        let bytes = self.receive(offer, "text/uri-list");
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|line| line.trim().strip_prefix("file://"))
            .map(|path| {
                // Percent-decoding (%20 and the like); `file://host/` is not handled, only local paths.
                let raw = path.trim_start_matches("localhost");
                let mut out = Vec::with_capacity(raw.len());
                let b = raw.as_bytes();
                let mut i = 0;
                while i < b.len() {
                    match (
                        b[i],
                        b.get(i + 1..i + 3)
                            .and_then(|h| std::str::from_utf8(h).ok())
                            .and_then(|h| u8::from_str_radix(h, 16).ok()),
                    ) {
                        (b'%', Some(v)) => {
                            out.push(v);
                            i += 3;
                        }
                        _ => {
                            out.push(b[i]);
                            i += 1;
                        }
                    }
                }
                String::from_utf8_lossy(&out).into_owned()
            })
            .collect()
    }

    pub fn clipboard(&mut self) -> Option<String> {
        if let Some((_, text)) = &self.source {
            return Some(text.clone());
        }
        let offer = self.selection?;
        let mime = *TEXT_TYPES.iter().find(|t| self.offers.get(&offer).is_some_and(|m| m.iter().any(|x| x == **t)))?;
        Some(String::from_utf8_lossy(&self.receive(offer, mime)).into_owned())
    }

    pub fn set_clipboard(&mut self, text: &str) {
        if self.data_manager == 0 || self.data_device == 0 {
            return;
        }
        if let Some((old, _)) = self.source.take() {
            self.wire.send(Msg::new(old, 1));
        }
        let source = self.id();
        self.wire.send(Msg::new(self.data_manager, 0).u(source));
        for t in TEXT_TYPES {
            self.wire.send(Msg::new(source, 0).s(t));
        }
        self.wire.send(Msg::new(self.data_device, 1).u(source).u(self.serial));
        self.wire.flush();
        self.source = Some((source, text.to_string()));
    }

    pub fn set_ime_area(&mut self, _r: Rect) {}

    pub fn set_accessibility(&mut self, tree: &crate::a11y::Tree) {
        if let Some(b) = self.atspi.as_mut() {
            b.update(tree);
        }
    }

    /// Waits up to `ms` milliseconds for input; true when some is queued.
    pub fn wait(&mut self, ms: i32) -> bool {
        if !self.pending.is_empty() {
            return true;
        }
        let ms = self.repeat_wait().map_or(ms, |r| r.min(ms));
        self.pump(ms);
        self.repeat();
        !self.pending.is_empty() || self.closed
    }

    /// The next events; waits for one when `block` and none are queued. `None` when the window was closed.
    pub fn events(&mut self, block: bool) -> Option<Vec<Event>> {
        loop {
            if let Some(b) = self.atspi.as_mut() {
                self.pending.extend(b.poll());
            }
            self.pump(0);
            self.repeat();
            if self.closed {
                return None;
            }
            if !block || !self.pending.is_empty() {
                return Some(std::mem::take(&mut self.pending));
            }
            // Wake now and then so AT-SPI requests, which come on their own socket, are served.
            let ms = self.repeat_wait().map_or(250, |r| r.min(250));
            self.pump(ms);
        }
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.drop_pool();
        if let Some(xkb) = self.xkb.as_ref().filter(|x| !x.state.is_null()) {
            unsafe {
                (xkb.state_unref)(xkb.state);
                (xkb.keymap_unref)(xkb.keymap);
            }
        }
    }
}

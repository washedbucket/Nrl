//! AT-SPI on Linux: the accessibility tree served on the accessibility bus to Orca and other assistive
//! technology. `libdbus-1.so.3` is opened at run time with `dlopen` (as `libX11` is), so nothing is needed to build,
//! and a desktop without D-Bus or AT-SPI simply gets no bridge.
//!
//! Objects live under `/org/a11y/atspi/accessible`: `root` is the application, `<id>` each node of the tree (the
//! window is node 0). They answer the `Accessible`, `Component`, `Action`, `Value` and `Application` interfaces
//! and the properties on them; focus moves are signalled as `StateChanged` events.
//! Current limit: extents are relative to the window, not the screen (X11 and Wayland give no cheap way to the window's
//! screen position), no `Text` interface and no `Cache`; screen readers walk the tree instead. Add them when Orca's
//! review mode or text navigation matters.

use crate::a11y::{Action, Node, Role, Tree};
use crate::ui::Event;
use std::ffi::{CStr, CString, c_char, c_int, c_void};

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Conn = c_void;
type Msg = c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Iter([u64; 16]);

impl Iter {
    fn new() -> Iter {
        Iter([0; 16])
    }
}

#[repr(C)]
struct VTable {
    unregister: Option<unsafe extern "C" fn(*mut Conn, *mut c_void)>,
    message: unsafe extern "C" fn(*mut Conn, *mut Msg, *mut c_void) -> c_int,
    pad: [Option<unsafe extern "C" fn()>; 4],
}

macro_rules! dbus {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Dbus { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Dbus {
            fn load() -> Option<Dbus> {
                let library = ["libdbus-1.so.3", "libdbus-1.so", "/usr/pkg/lib/libdbus-1.so"].iter().map(|n| { let n = CString::new(*n).expect("no nul"); unsafe { dlopen(n.as_ptr(), 2) } }).find(|h| !h.is_null())?;
                Some(Dbus { $($name: unsafe {
                    let symbol = dlsym(library, concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                    if symbol.is_null() { return None; }
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol)
                },)* })
            }
        }
    };
}

dbus! {
    dbus_error_init: fn(*mut c_void);
    dbus_bus_get: fn(c_int, *mut c_void) -> *mut Conn;
    dbus_connection_open_private: fn(*const c_char, *mut c_void) -> *mut Conn;
    dbus_bus_register: fn(*mut Conn, *mut c_void) -> u32;
    dbus_bus_get_unique_name: fn(*mut Conn) -> *const c_char;
    dbus_connection_register_fallback: fn(*mut Conn, *const c_char, *const VTable, *mut c_void) -> u32;
    dbus_connection_read_write: fn(*mut Conn, c_int) -> u32;
    dbus_connection_dispatch: fn(*mut Conn) -> c_int;
    dbus_connection_send: fn(*mut Conn, *mut Msg, *mut u32) -> u32;
    dbus_connection_send_with_reply_and_block: fn(*mut Conn, *mut Msg, c_int, *mut c_void) -> *mut Msg;
    dbus_connection_flush: fn(*mut Conn);
    dbus_connection_unregister_object_path: fn(*mut Conn, *const c_char) -> u32;
    dbus_connection_close: fn(*mut Conn);
    dbus_connection_unref: fn(*mut Conn);
    dbus_message_new_method_call: fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut Msg;
    dbus_message_new_method_return: fn(*mut Msg) -> *mut Msg;
    dbus_message_new_signal: fn(*const c_char, *const c_char, *const c_char) -> *mut Msg;
    dbus_message_new_error: fn(*mut Msg, *const c_char, *const c_char) -> *mut Msg;
    dbus_message_unref: fn(*mut Msg);
    dbus_message_get_path: fn(*mut Msg) -> *const c_char;
    dbus_message_get_interface: fn(*mut Msg) -> *const c_char;
    dbus_message_get_member: fn(*mut Msg) -> *const c_char;
    dbus_message_iter_init: fn(*mut Msg, *mut Iter) -> u32;
    dbus_message_iter_init_append: fn(*mut Msg, *mut Iter);
    dbus_message_iter_get_arg_type: fn(*mut Iter) -> c_int;
    dbus_message_iter_get_basic: fn(*mut Iter, *mut c_void);
    dbus_message_iter_next: fn(*mut Iter) -> u32;
    dbus_message_iter_recurse: fn(*mut Iter, *mut Iter);
    dbus_message_iter_append_basic: fn(*mut Iter, c_int, *const c_void) -> u32;
    dbus_message_iter_open_container: fn(*mut Iter, c_int, *const c_char, *mut Iter) -> u32;
    dbus_message_iter_close_container: fn(*mut Iter, *mut Iter) -> u32;
}

const BASE: &str = "/org/a11y/atspi/accessible";
const ROOT: &str = "/org/a11y/atspi/accessible/root";

/// Appends values to a message being built.
struct Writer<'a> {
    d: &'a Dbus,
    it: Iter,
}

impl<'a> Writer<'a> {
    fn new(d: &'a Dbus, msg: *mut Msg) -> Writer<'a> {
        let mut it = Iter::new();
        unsafe { (d.dbus_message_iter_init_append)(msg, &mut it) };
        Writer { d, it }
    }

    fn basic<T>(&mut self, kind: u8, v: &T) -> &mut Self {
        unsafe { (self.d.dbus_message_iter_append_basic)(&mut self.it, kind as c_int, v as *const T as *const c_void) };
        self
    }

    fn text(&mut self, kind: u8, s: &str) -> &mut Self {
        let c = CString::new(s.replace('\0', "")).expect("no nul");
        let p = c.as_ptr();
        self.basic(kind, &p)
    }

    fn s(&mut self, s: &str) -> &mut Self {
        self.text(b's', s)
    }

    fn o(&mut self, s: &str) -> &mut Self {
        self.text(b'o', s)
    }

    fn i(&mut self, v: i32) -> &mut Self {
        self.basic(b'i', &v)
    }

    fn u(&mut self, v: u32) -> &mut Self {
        self.basic(b'u', &v)
    }

    fn b(&mut self, v: bool) -> &mut Self {
        self.basic(b'b', &(v as u32))
    }

    fn d(&mut self, v: f64) -> &mut Self {
        self.basic(b'd', &v)
    }

    /// A container (`a`, `r`, `v`, `e`) filled by `f`.
    fn open(&mut self, kind: u8, signature: Option<&str>, f: impl FnOnce(&mut Writer)) -> &mut Self {
        let sig = signature.map(|s| CString::new(s).expect("no nul"));
        let mut sub = Writer { d: self.d, it: Iter::new() };
        unsafe {
            (self.d.dbus_message_iter_open_container)(
                &mut self.it,
                kind as c_int,
                sig.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                &mut sub.it,
            );
            f(&mut sub);
            (self.d.dbus_message_iter_close_container)(&mut self.it, &mut sub.it);
        }
        self
    }

    /// An object reference `(so)`.
    fn reference(&mut self, bus: &str, path: &str) -> &mut Self {
        self.open(b'r', None, |w| {
            w.s(bus).o(path);
        })
    }
}

/// Reads the arguments of a received message.
struct Reader<'a> {
    d: &'a Dbus,
    it: Iter,
    ok: bool,
}

impl<'a> Reader<'a> {
    fn new(d: &'a Dbus, msg: *mut Msg) -> Reader<'a> {
        let mut it = Iter::new();
        let ok = unsafe { (d.dbus_message_iter_init)(msg, &mut it) } != 0;
        Reader { d, it, ok }
    }

    fn kind(&mut self) -> u8 {
        if self.ok { unsafe { (self.d.dbus_message_iter_get_arg_type)(&mut self.it) as u8 } } else { 0 }
    }

    fn advance(&mut self) {
        self.ok = self.ok && unsafe { (self.d.dbus_message_iter_next)(&mut self.it) } != 0;
    }

    fn string(&mut self) -> Option<String> {
        if !matches!(self.kind(), b's' | b'o') {
            return None;
        }
        let mut p: *const c_char = std::ptr::null();
        unsafe { (self.d.dbus_message_iter_get_basic)(&mut self.it, &mut p as *mut _ as *mut c_void) };
        self.advance();
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    fn int(&mut self) -> Option<i64> {
        let k = self.kind();
        let v = match k {
            b'i' | b'u' => {
                let mut v = 0u32;
                unsafe { (self.d.dbus_message_iter_get_basic)(&mut self.it, &mut v as *mut _ as *mut c_void) };
                if k == b'i' { v as i32 as i64 } else { v as i64 }
            }
            _ => return None,
        };
        self.advance();
        Some(v)
    }

    /// A double, also from inside a variant.
    fn double(&mut self) -> Option<f64> {
        match self.kind() {
            b'd' => {
                let mut v = 0f64;
                unsafe { (self.d.dbus_message_iter_get_basic)(&mut self.it, &mut v as *mut _ as *mut c_void) };
                self.advance();
                Some(v)
            }
            b'v' => {
                let mut sub = Reader { d: self.d, it: Iter::new(), ok: true };
                unsafe { (self.d.dbus_message_iter_recurse)(&mut self.it, &mut sub.it) };
                self.advance();
                sub.double()
            }
            _ => None,
        }
    }

    /// The first `(so)` struct's path.
    fn reference_path(&mut self) -> Option<String> {
        if self.kind() != b'r' {
            return None;
        }
        let mut sub = Reader { d: self.d, it: Iter::new(), ok: true };
        unsafe { (self.d.dbus_message_iter_recurse)(&mut self.it, &mut sub.it) };
        let bus = sub.string()?;
        let path = sub.string()?;
        self.advance();
        Some(format!("{bus}\n{path}"))
    }
}

struct State {
    d: Dbus,
    conn: *mut Conn,
    name: String,
    /// The registry's desktop, our application's parent: (bus, path).
    parent: (String, String),
    tree: Tree,
    actions: Vec<Event>,
    title: String,
}

/// A connection to the accessibility bus serving one window's tree.
pub struct Bridge {
    state: Box<State>,
}

impl Drop for Bridge {
    /// The fallback handler points at `State`; unregister it before `State` is freed.
    fn drop(&mut self) {
        unsafe {
            let base = CString::new(BASE).expect("no nul");
            (self.state.d.dbus_connection_unregister_object_path)(self.state.conn, base.as_ptr());
            (self.state.d.dbus_connection_close)(self.state.conn);
            (self.state.d.dbus_connection_unref)(self.state.conn);
        }
    }
}

fn role_number(role: Role) -> u32 {
    match role {
        Role::Window => 23,
        Role::Group => 39,
        Role::Text => 29,
        Role::Image => 27,
        Role::Button => 43,
        Role::CheckBox => 7,
        Role::Switch => 62,
        Role::RadioButton => 44,
        Role::Slider => 51,
        Role::ComboBox => 11,
        Role::MenuItem => 35,
        Role::List => 31,
        Role::ListItem => 32,
        Role::TabList => 38,
        Role::Tab => 37,
        Role::Dialog => 16,
        Role::TextField | Role::TextArea => 61,
        Role::Tooltip => 64,
        Role::ScrollArea => 49,
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Window => "frame",
        Role::Group => "panel",
        Role::Text => "label",
        Role::Image => "image",
        Role::Button => "push button",
        Role::CheckBox => "check box",
        Role::Switch => "toggle button",
        Role::RadioButton => "radio button",
        Role::Slider => "slider",
        Role::ComboBox => "combo box",
        Role::MenuItem => "menu item",
        Role::List => "list",
        Role::ListItem => "list item",
        Role::TabList => "page tab list",
        Role::Tab => "page tab",
        Role::Dialog => "dialog",
        Role::TextField | Role::TextArea => "text",
        Role::Tooltip => "tool tip",
        Role::ScrollArea => "scroll pane",
    }
}

fn states(n: &Node) -> [u32; 2] {
    let mut bits = [0u32; 2];
    let mut set = |s: u32| bits[(s / 32) as usize] |= 1 << (s % 32);
    for s in [8, 24, 25, 30] {
        // enabled, sensitive, showing, visible
        set(s);
    }
    if n.role == Role::Window {
        set(1);
    }
    if n.focusable {
        set(11);
    }
    if n.focused {
        set(12);
    }
    if n.semantics.checked == Some(true) {
        set(4);
    }
    if n.semantics.checked.is_some() {
        set(41);
    }
    if n.semantics.selected {
        set(23);
    }
    if matches!(n.role, Role::Tab | Role::MenuItem | Role::ListItem) {
        set(22);
    }
    match n.role {
        Role::TextField => {
            set(7);
            set(26);
        }
        Role::TextArea => {
            set(7);
            set(17);
        }
        Role::Dialog => set(16),
        _ => {}
    }
    if let Some(open) = n.semantics.expanded {
        set(9);
        if open {
            set(10);
        }
    }
    bits
}

/// Which object a path names.
enum Target {
    App,
    Node(usize),
}

impl State {
    fn path(&self, index: usize) -> String {
        format!("{BASE}/{}", self.tree.nodes[index].id)
    }

    fn target(&self, path: &str) -> Option<Target> {
        if path == ROOT {
            return Some(Target::App);
        }
        let id: u64 = path.strip_prefix(BASE)?.strip_prefix('/')?.parse().ok()?;
        self.tree.find(id).map(Target::Node)
    }

    fn reference(&self, w: &mut Writer, target: Option<usize>) {
        match target {
            Some(i) => w.reference(&self.name, &self.path(i)),
            None => w.reference(&self.name, ROOT),
        };
    }

    fn children(&self, t: &Target) -> Vec<usize> {
        match t {
            Target::App => (!self.tree.nodes.is_empty()).then_some(0).into_iter().collect(),
            Target::Node(i) => self.tree.nodes[*i].children.clone(),
        }
    }

    fn act(&mut self, i: usize, action: Action) {
        self.actions.push(Event::Action(self.tree.nodes[i].id, action));
    }

    /// Fills the reply to `member` of `interface` on `t`; false when there is no such method.
    fn reply(&mut self, t: &Target, interface: &str, member: &str, args: &mut Reader, w: &mut Writer) -> bool {
        let node = match t {
            Target::Node(i) => Some(&self.tree.nodes[*i]),
            Target::App => None,
        };
        let index = match t {
            Target::Node(i) => Some(*i),
            Target::App => None,
        };
        match (interface, member) {
            ("org.a11y.atspi.Accessible", "GetChildAtIndex") => {
                let at = args.int().unwrap_or(0).max(0) as usize;
                let c = self.children(t).get(at).copied();
                match c {
                    Some(c) => self.reference(w, Some(c)),
                    None => {
                        w.reference("", "/org/a11y/atspi/null");
                    }
                }
            }
            ("org.a11y.atspi.Accessible", "GetChildren") => {
                let children = self.children(t);
                w.open(b'a', Some("(so)"), |a| {
                    for c in children {
                        self.reference(a, Some(c));
                    }
                });
            }
            ("org.a11y.atspi.Accessible", "GetIndexInParent") => {
                w.i(index.map_or(-1, |i| self.tree.index_in_parent(i) as i32));
            }
            ("org.a11y.atspi.Accessible", "GetRelationSet") => {
                w.open(b'a', Some("(ua(so))"), |_| {});
            }
            ("org.a11y.atspi.Accessible", "GetRole") => {
                w.u(node.map_or(75, |n| role_number(n.role)));
            }
            ("org.a11y.atspi.Accessible", "GetRoleName" | "GetLocalizedRoleName") => {
                w.s(node.map_or("application", |n| role_name(n.role)));
            }
            ("org.a11y.atspi.Accessible", "GetState") => {
                let bits = node.map_or([0, 0], states);
                w.open(b'a', Some("u"), |a| {
                    a.u(bits[0]).u(bits[1]);
                });
            }
            ("org.a11y.atspi.Accessible", "GetAttributes") => {
                w.open(b'a', Some("{ss}"), |a| {
                    a.open(b'e', None, |e| {
                        e.s("toolkit").s("Nrl");
                    });
                });
            }
            ("org.a11y.atspi.Accessible", "GetApplication") => self.reference(w, None),
            ("org.a11y.atspi.Accessible", "GetInterfaces") => {
                let mut list = vec!["org.a11y.atspi.Accessible"];
                match node {
                    None => list.push("org.a11y.atspi.Application"),
                    Some(n) => {
                        list.push("org.a11y.atspi.Component");
                        if !n.actions().is_empty() {
                            list.push("org.a11y.atspi.Action");
                        }
                        if n.semantics.range.is_some() {
                            list.push("org.a11y.atspi.Value");
                        }
                    }
                }
                w.open(b'a', Some("s"), |a| {
                    for s in list {
                        a.s(s);
                    }
                });
            }
            ("org.a11y.atspi.Application", "GetLocale") => {
                w.s("en_US");
            }
            ("org.a11y.atspi.Component", "GetExtents") => {
                let b = node.map_or(crate::geometry::Rect::default(), |n| n.bounds);
                w.open(b'r', None, |r| {
                    r.i(b.x as i32).i(b.y as i32).i(b.width as i32).i(b.height as i32);
                });
            }
            ("org.a11y.atspi.Component", "GetPosition") => {
                let b = node.map_or(crate::geometry::Rect::default(), |n| n.bounds);
                w.i(b.x as i32).i(b.y as i32);
            }
            ("org.a11y.atspi.Component", "GetSize") => {
                let b = node.map_or(crate::geometry::Rect::default(), |n| n.bounds);
                w.i(b.width as i32).i(b.height as i32);
            }
            ("org.a11y.atspi.Component", "Contains") => {
                let (x, y) = (args.int().unwrap_or(0) as f32, args.int().unwrap_or(0) as f32);
                w.b(node.is_some_and(|n| n.bounds.contains(crate::geometry::point(x, y))));
            }
            ("org.a11y.atspi.Component", "GetAccessibleAtPoint") => {
                let (x, y) = (args.int().unwrap_or(0) as f32, args.int().unwrap_or(0) as f32);
                let at = self.tree.at(crate::geometry::point(x, y));
                self.reference(w, Some(at));
            }
            ("org.a11y.atspi.Component", "GrabFocus") => {
                if let Some(i) = index {
                    self.act(i, Action::Focus);
                }
                w.b(index.is_some());
            }
            ("org.a11y.atspi.Component", "GetLayer") => {
                w.u(3);
            }
            ("org.a11y.atspi.Component", "GetMDIZOrder") => {
                w.basic(b'n', &0i16);
            }
            ("org.a11y.atspi.Component", "GetAlpha") => {
                w.d(1.0);
            }
            ("org.a11y.atspi.Action", "GetActions") => {
                let names = node.map_or(&[][..], |n| n.actions());
                w.open(b'a', Some("(sss)"), |a| {
                    for name in names {
                        a.open(b'r', None, |r| {
                            r.s(name).s(name).s("");
                        });
                    }
                });
            }
            ("org.a11y.atspi.Action", "GetName" | "GetLocalizedName" | "GetDescription") => {
                let at = args.int().unwrap_or(0) as usize;
                w.s(node.and_then(|n| n.actions().get(at)).copied().unwrap_or(""));
            }
            ("org.a11y.atspi.Action", "GetKeyBinding") => {
                w.s("");
            }
            ("org.a11y.atspi.Action", "DoAction") => {
                let at = args.int().unwrap_or(0) as usize;
                let name = node.and_then(|n| n.actions().get(at)).copied();
                if let (Some(i), Some(name)) = (index, name) {
                    self.act(
                        i,
                        match name {
                            "increment" => Action::Increment,
                            "decrement" => Action::Decrement,
                            _ => Action::Click,
                        },
                    );
                }
                w.b(name.is_some());
            }
            ("org.freedesktop.DBus.Properties", "Get") => {
                let (iface, prop) = (args.string().unwrap_or_default(), args.string().unwrap_or_default());
                return self.property(t, &iface, &prop, w);
            }
            ("org.freedesktop.DBus.Properties", "GetAll") => {
                let iface = args.string().unwrap_or_default();
                let props: &[&str] = match iface.as_str() {
                    "org.a11y.atspi.Accessible" => {
                        &["Name", "Description", "Parent", "ChildCount", "Locale", "AccessibleId"]
                    }
                    "org.a11y.atspi.Application" => &["ToolkitName", "Version", "AtspiVersion", "Id"],
                    "org.a11y.atspi.Action" => &["NActions"],
                    "org.a11y.atspi.Value" => &["CurrentValue", "MinimumValue", "MaximumValue", "MinimumIncrement"],
                    _ => &[],
                };
                w.open(b'a', Some("{sv}"), |a| {
                    for p in props {
                        a.open(b'e', None, |e| {
                            e.s(p);
                            self.property(t, &iface, p, e);
                        });
                    }
                });
            }
            ("org.freedesktop.DBus.Properties", "Set") => {
                let (iface, prop) = (args.string().unwrap_or_default(), args.string().unwrap_or_default());
                if let (Some(i), "org.a11y.atspi.Value", "CurrentValue", Some(v)) =
                    (index, iface.as_str(), prop.as_str(), args.double())
                {
                    self.act(i, Action::SetValue(v.to_string()));
                }
            }
            _ => return false,
        }
        true
    }

    /// Writes property `prop` as a variant.
    fn property(&self, t: &Target, iface: &str, prop: &str, w: &mut Writer) -> bool {
        let node = match t {
            Target::Node(i) => Some(&self.tree.nodes[*i]),
            Target::App => None,
        };
        let range = node.and_then(|n| n.semantics.range).unwrap_or((0.0, 0.0, 1.0));
        match (iface, prop) {
            (_, "Name") => {
                let name = node.map_or(self.title.clone(), |n| n.name.clone());
                w.open(b'v', Some("s"), |v| {
                    v.s(&name);
                })
            }
            (_, "Description") | (_, "Locale") | ("org.a11y.atspi.Application", "Version") => {
                w.open(b'v', Some("s"), |v| {
                    v.s(if prop == "Locale" { "en_US" } else { "" });
                })
            }
            (_, "AccessibleId") => w.open(b'v', Some("s"), |v| {
                v.s(&node.map_or("root".into(), |n| format!("n{}", n.id)));
            }),
            (_, "ToolkitName") => w.open(b'v', Some("s"), |v| {
                v.s("Nrl");
            }),
            (_, "AtspiVersion") => w.open(b'v', Some("s"), |v| {
                v.s("2.1");
            }),
            (_, "Id") => w.open(b'v', Some("i"), |v| {
                v.i(0);
            }),
            (_, "Parent") => w.open(b'v', Some("(so)"), |v| match (t, node.and_then(|n| n.parent)) {
                (Target::App, _) => {
                    v.reference(&self.parent.0, &self.parent.1);
                }
                (_, Some(p)) => self.reference(v, Some(p)),
                _ => self.reference(v, None),
            }),
            (_, "ChildCount") => {
                let n = self.children(t).len() as i32;
                w.open(b'v', Some("i"), |v| {
                    v.i(n);
                })
            }
            (_, "NActions") => w.open(b'v', Some("i"), |v| {
                v.i(node.map_or(0, |n| n.actions().len() as i32));
            }),
            (_, "CurrentValue") => w.open(b'v', Some("d"), |v| {
                v.d(range.0 as f64);
            }),
            (_, "MinimumValue") => w.open(b'v', Some("d"), |v| {
                v.d(range.1 as f64);
            }),
            (_, "MaximumValue") => w.open(b'v', Some("d"), |v| {
                v.d(range.2 as f64);
            }),
            (_, "MinimumIncrement") => w.open(b'v', Some("d"), |v| {
                v.d(((range.2 - range.1) / 100.0) as f64);
            }),
            _ => return false,
        };
        true
    }
}

unsafe extern "C" fn handle(_conn: *mut Conn, msg: *mut Msg, data: *mut c_void) -> c_int {
    unsafe {
        let state = &mut *(data as *mut State);
        let get = |p: *const c_char| {
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        let (path, interface, member) = (
            get((state.d.dbus_message_get_path)(msg)),
            get((state.d.dbus_message_get_interface)(msg)),
            get((state.d.dbus_message_get_member)(msg)),
        );
        let Some(target) = state.target(&path) else {
            let reply = (state.d.dbus_message_new_error)(
                msg,
                c"org.freedesktop.DBus.Error.UnknownObject".as_ptr(),
                c"gone".as_ptr(),
            );
            (state.d.dbus_connection_send)(state.conn, reply, std::ptr::null_mut());
            (state.d.dbus_message_unref)(reply);
            return 0;
        };
        let reply = (state.d.dbus_message_new_method_return)(msg);
        // The reader and writer borrow the loaded functions, which outlive this call; the state is used mutably
        // beside them, so they hold their own reference.
        let d: &Dbus = &*(&state.d as *const Dbus);
        let mut args = Reader::new(d, msg);
        let mut w = Writer::new(d, reply);
        let handled = state.reply(&target, &interface, &member, &mut args, &mut w);
        if handled {
            (d.dbus_connection_send)(state.conn, reply, std::ptr::null_mut());
        }
        (d.dbus_message_unref)(reply);
        if handled { 0 } else { 1 }
    }
}

impl Bridge {
    /// Joins the accessibility bus and registers with the registry; `None` when there is no such bus.
    pub fn connect(title: &str) -> Option<Bridge> {
        let d = Dbus::load()?;
        unsafe {
            let mut error = [0usize; 8];
            (d.dbus_error_init)(error.as_mut_ptr() as *mut c_void);
            let session = (d.dbus_bus_get)(0, error.as_mut_ptr() as *mut c_void);
            if session.is_null() {
                return None;
            }
            let call = (d.dbus_message_new_method_call)(
                c"org.a11y.Bus".as_ptr(),
                c"/org/a11y/bus".as_ptr(),
                c"org.a11y.Bus".as_ptr(),
                c"GetAddress".as_ptr(),
            );
            let reply =
                (d.dbus_connection_send_with_reply_and_block)(session, call, 1000, error.as_mut_ptr() as *mut c_void);
            (d.dbus_message_unref)(call);
            if reply.is_null() {
                return None;
            }
            let address = Reader::new(&d, reply).string();
            (d.dbus_message_unref)(reply);
            let address = CString::new(address?).ok()?;
            let conn = (d.dbus_connection_open_private)(address.as_ptr(), error.as_mut_ptr() as *mut c_void);
            if conn.is_null() || (d.dbus_bus_register)(conn, error.as_mut_ptr() as *mut c_void) == 0 {
                return None;
            }
            let name = CStr::from_ptr((d.dbus_bus_get_unique_name)(conn)).to_string_lossy().into_owned();
            let mut state = Box::new(State {
                d,
                conn,
                name,
                parent: (String::new(), "/org/a11y/atspi/null".into()),
                tree: Tree::default(),
                actions: Vec::new(),
                title: title.into(),
            });
            static VTABLE: VTable = VTable { unregister: None, message: handle, pad: [None; 4] };
            let base = CString::new(BASE).expect("no nul");
            (state.d.dbus_connection_register_fallback)(
                conn,
                base.as_ptr(),
                &VTABLE,
                &mut *state as *mut State as *mut c_void,
            );
            // Tell the registry about us; it answers with the desktop that becomes our parent.
            let root = CString::new(ROOT).expect("no nul");
            let call = (state.d.dbus_message_new_method_call)(
                c"org.a11y.atspi.Registry".as_ptr(),
                root.as_ptr(),
                c"org.a11y.atspi.Socket".as_ptr(),
                c"Embed".as_ptr(),
            );
            if call.is_null() {
                return Some(Bridge { state });
            }
            let me = state.name.clone();
            Writer::new(&state.d, call).reference(&me, ROOT);
            let reply = (state.d.dbus_connection_send_with_reply_and_block)(
                conn,
                call,
                1000,
                error.as_mut_ptr() as *mut c_void,
            );
            (state.d.dbus_message_unref)(call);
            if !reply.is_null() {
                if let Some(r) = Reader::new(&state.d, reply).reference_path() {
                    let (bus, path) = r.split_once('\n').unwrap_or_default();
                    state.parent = (bus.into(), path.into());
                }
                (state.d.dbus_message_unref)(reply);
            }
            Some(Bridge { state })
        }
    }

    /// Answers queued requests; returns the actions assistive technology asked for.
    pub fn poll(&mut self) -> Vec<Event> {
        let s = &mut self.state;
        unsafe {
            (s.d.dbus_connection_read_write)(s.conn, 0);
            while (s.d.dbus_connection_dispatch)(s.conn) == 0 {}
        }
        std::mem::take(&mut s.actions)
    }

    /// Takes a new frame's tree and signals a focus move.
    pub fn update(&mut self, tree: &Tree) {
        let s = &mut self.state;
        let before = s.tree.focus.map(|f| s.tree.nodes[f].id);
        s.tree = tree.clone();
        let Some(f) = tree.focus else { return };
        if before == Some(tree.nodes[f].id) {
            return;
        }
        let path = CString::new(s.path(f)).expect("no nul");
        unsafe {
            let signal = (s.d.dbus_message_new_signal)(
                path.as_ptr(),
                c"org.a11y.atspi.Event.Object".as_ptr(),
                c"StateChanged".as_ptr(),
            );
            if signal.is_null() {
                return;
            }
            Writer::new(&s.d, signal)
                .s("focused")
                .i(1)
                .i(0)
                .open(b'v', Some("i"), |v| {
                    v.i(0);
                })
                .open(b'a', Some("{sv}"), |_| {});
            (s.d.dbus_connection_send)(s.conn, signal, std::ptr::null_mut());
            (s.d.dbus_connection_flush)(s.conn);
            (s.d.dbus_message_unref)(signal);
        }
    }
}

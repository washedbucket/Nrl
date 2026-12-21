//! UI Automation on Windows: the accessibility tree served to Narrator, NVDA and other clients as COM providers
//! written by hand (no windows crate). One provider object per node answers `IRawElementProviderSimple`,
//! `IRawElementProviderFragment`, the root's `IRawElementProviderFragmentRoot`, and the patterns its role needs
//! (Invoke, Toggle, RangeValue, Value). The window hands the root out on `WM_GETOBJECT`.
//!
//! UIA calls providers on its own threads, so the tree sits behind a mutex and actions are queued for the UI
//! thread, which is woken with a posted `WM_NULL`.
//! Current limit: no text pattern (screen readers read a field's value, not its caret or selection) and no structure
//! change events; add them when users rely on editing large text through a screen reader.

use crate::a11y::{Action, Node, Role, Tree};
use crate::ui::Event;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

type Hresult = i32;
type Out = *mut *mut c_void;

#[repr(C)]
#[derive(PartialEq, Eq)]
struct Guid(u32, u16, u16, [u8; 8]);

const IID_IUNKNOWN: Guid = Guid(0x0000_0000, 0x0000, 0x0000, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_SIMPLE: Guid = Guid(0xd6dd68d1, 0x86fd, 0x4332, [0x86, 0x66, 0x9a, 0xbe, 0xde, 0xa2, 0xd2, 0x4c]);
const IID_FRAGMENT: Guid = Guid(0xf7063da8, 0x8359, 0x439c, [0x92, 0x97, 0xbb, 0xc5, 0x29, 0x9a, 0x7d, 0x87]);
const IID_ROOT: Guid = Guid(0x620ce2a5, 0xab8f, 0x40a9, [0x86, 0xcb, 0xde, 0x3c, 0x75, 0x59, 0x9b, 0x58]);
const IID_INVOKE: Guid = Guid(0x54fcb24b, 0xe18e, 0x47a2, [0xb4, 0xd3, 0xec, 0xcb, 0xe7, 0x75, 0x99, 0xa2]);
const IID_TOGGLE: Guid = Guid(0x56d00bd0, 0xc4f4, 0x433c, [0xa8, 0x36, 0x1a, 0x52, 0xa5, 0x7e, 0x08, 0x92]);
const IID_RANGE: Guid = Guid(0x36dc7aef, 0x33e6, 0x4691, [0xaf, 0xe1, 0x2b, 0xe7, 0x27, 0x4b, 0x3d, 0x33]);
const IID_VALUE: Guid = Guid(0xc7935180, 0x6fb3, 0x4201, [0xb1, 0x74, 0x7d, 0xf7, 0x3a, 0xdb, 0xf6, 0x4a]);

const S_OK: Hresult = 0;
const E_NOINTERFACE: Hresult = 0x8000_4002u32 as i32;
const E_INVALIDARG: Hresult = 0x8007_0057u32 as i32;
/// UIA_E_ELEMENTNOTAVAILABLE
const NOT_AVAILABLE: Hresult = 0x8004_0201u32 as i32;

#[repr(C)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    data: [u64; 2],
}

#[repr(C)]
struct UiaRect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

#[link(name = "uiautomationcore")]
unsafe extern "system" {
    fn UiaReturnRawElementProvider(hwnd: *mut c_void, w: usize, l: isize, provider: *mut c_void) -> isize;
    fn UiaHostProviderFromHwnd(hwnd: *mut c_void, out: Out) -> Hresult;
    fn UiaRaiseAutomationEvent(provider: *mut c_void, id: i32) -> Hresult;
    fn UiaClientsAreListening() -> i32;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysAllocString(s: *const u16) -> *mut u16;
    fn SafeArrayCreateVector(vt: u16, lower: i32, count: u32) -> *mut c_void;
    fn SafeArrayPutElement(array: *mut c_void, index: *const i32, value: *const c_void) -> Hresult;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn ClientToScreen(hwnd: *mut c_void, pt: *mut [i32; 2]) -> i32;
    fn ScreenToClient(hwnd: *mut c_void, pt: *mut [i32; 2]) -> i32;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
}

static TREE: Mutex<Option<Tree>> = Mutex::new(None);
static HWND: AtomicUsize = AtomicUsize::new(0);
/// Actions from UIA threads for the UI thread.
pub(crate) static PENDING: Mutex<Vec<Event>> = Mutex::new(Vec::new());

fn hwnd() -> *mut c_void {
    HWND.load(Ordering::Relaxed) as *mut c_void
}

fn with_node<T>(id: u64, f: impl FnOnce(&Tree, usize, &Node) -> T) -> Option<T> {
    let tree = TREE.lock().ok()?;
    let tree = tree.as_ref()?;
    let i = tree.find(id)?;
    Some(f(tree, i, &tree.nodes[i]))
}

fn act(id: u64, action: Action) -> Hresult {
    if let Ok(mut q) = PENDING.lock() {
        q.push(Event::Action(id, action));
    }
    unsafe { PostMessageW(hwnd(), 0, 0, 0) };
    S_OK
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn control_type(role: Role) -> i32 {
    match role {
        Role::Window => 50032,
        Role::Group | Role::ScrollArea => 50026,
        Role::Text => 50020,
        Role::Image => 50006,
        Role::Button => 50000,
        Role::CheckBox | Role::Switch => 50002,
        Role::RadioButton => 50013,
        Role::Slider => 50015,
        Role::ComboBox => 50003,
        Role::MenuItem => 50011,
        Role::List => 50008,
        Role::ListItem => 50007,
        Role::TabList => 50018,
        Role::Tab => 50019,
        Role::Dialog => 50032,
        Role::TextField | Role::TextArea => 50004,
        Role::Tooltip => 50022,
    }
}

/// One node's provider: a vtable pointer per interface, then the reference count and the node's id.
#[repr(C)]
struct Provider {
    vtables: [*const c_void; 7],
    refs: AtomicU32,
    id: u64,
}

const SIMPLE: usize = 0;
const FRAGMENT: usize = 1;
const ROOT: usize = 2;
const INVOKE: usize = 3;
const TOGGLE: usize = 4;
const RANGE: usize = 5;
const VALUE: usize = 6;

/// The provider an interface pointer at vtable slot `K` belongs to.
unsafe fn base<const K: usize>(this: *mut c_void) -> &'static Provider {
    unsafe { &*((this as *mut *const c_void).sub(K) as *const Provider) }
}

/// A new provider for node `id`, returned as the interface at slot `k` with one reference.
fn provider(id: u64, k: usize) -> *mut c_void {
    let p = Box::into_raw(Box::new(Provider {
        vtables: [
            &SIMPLE_VT as *const _ as *const c_void,
            &FRAGMENT_VT as *const _ as *const c_void,
            &ROOT_VT as *const _ as *const c_void,
            &INVOKE_VT as *const _ as *const c_void,
            &TOGGLE_VT as *const _ as *const c_void,
            &RANGE_VT as *const _ as *const c_void,
            &VALUE_VT as *const _ as *const c_void,
        ],
        refs: AtomicU32::new(1),
        id,
    }));
    unsafe { (p as *mut *const c_void).add(k) as *mut c_void }
}

unsafe fn release_raw(p: *mut c_void) {
    unsafe { release::<0>(p) };
}

fn node_provider(tree: &Tree, index: Option<usize>) -> *mut c_void {
    index.map_or(std::ptr::null_mut(), |i| provider(tree.nodes[i].id, FRAGMENT))
}

unsafe extern "system" fn query<const K: usize>(this: *mut c_void, riid: *const Guid, out: Out) -> Hresult {
    unsafe {
        let p = base::<K>(this);
        let riid = &*riid;
        let wanted = with_node(p.id, |_, _, n| {
            let slot = if *riid == IID_IUNKNOWN || *riid == IID_SIMPLE {
                SIMPLE
            } else if *riid == IID_FRAGMENT {
                FRAGMENT
            } else if *riid == IID_ROOT && p.id == 0 {
                ROOT
            } else if *riid == IID_INVOKE
                && !n.actions().is_empty()
                && n.semantics.checked.is_none()
                && n.semantics.range.is_none()
            {
                INVOKE
            } else if *riid == IID_TOGGLE && n.semantics.checked.is_some() {
                TOGGLE
            } else if *riid == IID_RANGE && n.semantics.range.is_some() {
                RANGE
            } else if *riid == IID_VALUE && n.semantics.value.is_some() {
                VALUE
            } else {
                return None;
            };
            Some(slot)
        });
        match wanted.flatten().or((*riid == IID_IUNKNOWN).then_some(SIMPLE)) {
            Some(slot) => {
                p.refs.fetch_add(1, Ordering::Relaxed);
                *out = (p as *const Provider as *mut *const c_void).add(slot) as *mut c_void;
                S_OK
            }
            None => {
                *out = std::ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }
}

unsafe extern "system" fn add_ref<const K: usize>(this: *mut c_void) -> u32 {
    unsafe { base::<K>(this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release<const K: usize>(this: *mut c_void) -> u32 {
    unsafe {
        let p = base::<K>(this);
        let left = p.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(p as *const Provider as *mut Provider));
        }
        left
    }
}

macro_rules! vtable {
    ($name:ident: $ty:ident, $k:expr, { $($field:ident: $sig:ty = $f:expr,)* }) => {
        #[repr(C)]
        struct $ty {
            query: unsafe extern "system" fn(*mut c_void, *const Guid, Out) -> Hresult,
            add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            $($field: $sig,)*
        }
        unsafe impl Sync for $ty {}
        static $name: $ty = $ty { query: query::<{ $k }>, add_ref: add_ref::<{ $k }>, release: release::<{ $k }>, $($field: $f,)* };
    };
}

vtable!(SIMPLE_VT: SimpleVt, SIMPLE, {
    options: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult = options,
    pattern: unsafe extern "system" fn(*mut c_void, i32, Out) -> Hresult = pattern,
    property: unsafe extern "system" fn(*mut c_void, i32, *mut Variant) -> Hresult = property,
    host: unsafe extern "system" fn(*mut c_void, Out) -> Hresult = host,
});

vtable!(FRAGMENT_VT: FragmentVt, FRAGMENT, {
    navigate: unsafe extern "system" fn(*mut c_void, i32, Out) -> Hresult = navigate,
    runtime_id: unsafe extern "system" fn(*mut c_void, Out) -> Hresult = runtime_id,
    bounds: unsafe extern "system" fn(*mut c_void, *mut UiaRect) -> Hresult = bounds,
    embedded: unsafe extern "system" fn(*mut c_void, Out) -> Hresult = embedded,
    set_focus: unsafe extern "system" fn(*mut c_void) -> Hresult = set_focus,
    fragment_root: unsafe extern "system" fn(*mut c_void, Out) -> Hresult = fragment_root,
});

vtable!(ROOT_VT: RootVt, ROOT, {
    from_point: unsafe extern "system" fn(*mut c_void, f64, f64, Out) -> Hresult = from_point,
    focus: unsafe extern "system" fn(*mut c_void, Out) -> Hresult = get_focus,
});

vtable!(INVOKE_VT: InvokeVt, INVOKE, {
    invoke: unsafe extern "system" fn(*mut c_void) -> Hresult = invoke,
});

vtable!(TOGGLE_VT: ToggleVt, TOGGLE, {
    toggle: unsafe extern "system" fn(*mut c_void) -> Hresult = toggle,
    state: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult = toggle_state,
});

vtable!(RANGE_VT: RangeVt, RANGE, {
    set_value: unsafe extern "system" fn(*mut c_void, f64) -> Hresult = range_set,
    value: unsafe extern "system" fn(*mut c_void, *mut f64) -> Hresult = range_value,
    read_only: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult = range_read_only,
    maximum: unsafe extern "system" fn(*mut c_void, *mut f64) -> Hresult = range_max,
    minimum: unsafe extern "system" fn(*mut c_void, *mut f64) -> Hresult = range_min,
    large: unsafe extern "system" fn(*mut c_void, *mut f64) -> Hresult = range_large,
    small: unsafe extern "system" fn(*mut c_void, *mut f64) -> Hresult = range_small,
});

vtable!(VALUE_VT: ValueVt, VALUE, {
    set_value: unsafe extern "system" fn(*mut c_void, *const u16) -> Hresult = value_set,
    value: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hresult = value_get,
    read_only: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult = value_read_only,
});

unsafe extern "system" fn options(_: *mut c_void, out: *mut i32) -> Hresult {
    // ProviderOptions_ServerSideProvider
    unsafe { *out = 1 };
    S_OK
}

unsafe extern "system" fn pattern(this: *mut c_void, id: i32, out: Out) -> Hresult {
    unsafe {
        let p = base::<SIMPLE>(this);
        let riid = match id {
            10000 => IID_INVOKE,
            10015 => IID_TOGGLE,
            10003 => IID_RANGE,
            10002 => IID_VALUE,
            _ => {
                *out = std::ptr::null_mut();
                return S_OK;
            }
        };
        if query::<SIMPLE>(this, &riid, out) != S_OK {
            *out = std::ptr::null_mut();
        }
        let _ = p;
        S_OK
    }
}

unsafe fn set_bool(v: &mut Variant, on: bool) {
    // VT_BOOL
    v.vt = 11;
    v.data[0] = if on { 0xFFFF } else { 0 };
}

unsafe fn set_str(v: &mut Variant, s: &str) {
    // VT_BSTR
    v.vt = 8;
    v.data[0] = unsafe { SysAllocString(wide(s).as_ptr()) } as u64;
}

unsafe extern "system" fn property(this: *mut c_void, id: i32, out: *mut Variant) -> Hresult {
    unsafe {
        let p = base::<SIMPLE>(this);
        let v = &mut *out;
        *v = Variant { vt: 0, reserved: [0; 3], data: [0; 2] };
        let found = with_node(p.id, |_, _, n| match id {
            30003 if n.role != Role::Window => {
                v.vt = 3;
                v.data[0] = control_type(n.role) as u32 as u64;
            }
            30005 if !n.name.is_empty() => set_str(v, &n.name),
            30008 => set_bool(v, n.focused),
            30009 => set_bool(v, n.focusable),
            30010 => set_bool(v, !n.semantics.disabled),
            30011 => set_str(v, &format!("n{}", n.id)),
            30016 | 30017 => set_bool(v, n.role != Role::Group || !n.name.is_empty()),
            _ => {}
        });
        if found.is_some() { S_OK } else { NOT_AVAILABLE }
    }
}

unsafe extern "system" fn host(this: *mut c_void, out: Out) -> Hresult {
    unsafe {
        if base::<SIMPLE>(this).id == 0 {
            return UiaHostProviderFromHwnd(hwnd(), out);
        }
        *out = std::ptr::null_mut();
        S_OK
    }
}

unsafe extern "system" fn navigate(this: *mut c_void, direction: i32, out: Out) -> Hresult {
    unsafe {
        let p = base::<FRAGMENT>(this);
        let r = with_node(p.id, |tree, i, n| {
            let target = match direction {
                0 => n.parent,
                1 | 2 => n.parent.and_then(|parent| {
                    let siblings = &tree.nodes[parent].children;
                    let at = tree.index_in_parent(i);
                    if direction == 1 { siblings.get(at + 1).copied() } else { at.checked_sub(1).map(|a| siblings[a]) }
                }),
                3 => n.children.first().copied(),
                4 => n.children.last().copied(),
                _ => None,
            };
            node_provider(tree, target)
        });
        *out = r.unwrap_or(std::ptr::null_mut());
        if r.is_some() { S_OK } else { NOT_AVAILABLE }
    }
}

unsafe extern "system" fn runtime_id(this: *mut c_void, out: Out) -> Hresult {
    unsafe {
        let id = base::<FRAGMENT>(this).id;
        *out = std::ptr::null_mut();
        if id == 0 {
            return S_OK;
        }
        let array = SafeArrayCreateVector(3, 0, 2);
        if array.is_null() {
            return E_INVALIDARG;
        }
        // UiaAppendRuntimeId, then the node's id folded to 32 bits.
        let parts = [3i32, (id ^ (id >> 32)) as i32];
        for (i, v) in parts.iter().enumerate() {
            SafeArrayPutElement(array, &(i as i32), v as *const i32 as *const c_void);
        }
        *out = array;
        S_OK
    }
}

unsafe extern "system" fn bounds(this: *mut c_void, out: *mut UiaRect) -> Hresult {
    unsafe {
        let p = base::<FRAGMENT>(this);
        let mut origin = [0i32; 2];
        ClientToScreen(hwnd(), &mut origin);
        let r = with_node(p.id, |_, _, n| n.bounds);
        match r {
            Some(b) => {
                *out = UiaRect {
                    left: origin[0] as f64 + b.x as f64,
                    top: origin[1] as f64 + b.y as f64,
                    width: b.width as f64,
                    height: b.height as f64,
                };
                S_OK
            }
            None => NOT_AVAILABLE,
        }
    }
}

unsafe extern "system" fn embedded(_: *mut c_void, out: Out) -> Hresult {
    unsafe { *out = std::ptr::null_mut() };
    S_OK
}

unsafe extern "system" fn set_focus(this: *mut c_void) -> Hresult {
    act(unsafe { base::<FRAGMENT>(this) }.id, Action::Focus)
}

unsafe extern "system" fn fragment_root(_: *mut c_void, out: Out) -> Hresult {
    unsafe { *out = provider(0, FRAGMENT) };
    S_OK
}

unsafe extern "system" fn from_point(_: *mut c_void, x: f64, y: f64, out: Out) -> Hresult {
    unsafe {
        let mut pt = [x as i32, y as i32];
        ScreenToClient(hwnd(), &mut pt);
        let tree = TREE.lock();
        *out = match tree.as_ref().ok().and_then(|t| t.as_ref()) {
            Some(t) => node_provider(t, Some(t.at(crate::geometry::point(pt[0] as f32, pt[1] as f32)))),
            None => std::ptr::null_mut(),
        };
        S_OK
    }
}

unsafe extern "system" fn get_focus(_: *mut c_void, out: Out) -> Hresult {
    unsafe {
        let tree = TREE.lock();
        *out = match tree.as_ref().ok().and_then(|t| t.as_ref()) {
            Some(t) => node_provider(t, t.focus),
            None => std::ptr::null_mut(),
        };
        S_OK
    }
}

unsafe extern "system" fn invoke(this: *mut c_void) -> Hresult {
    act(unsafe { base::<INVOKE>(this) }.id, Action::Click)
}

unsafe extern "system" fn toggle(this: *mut c_void) -> Hresult {
    act(unsafe { base::<TOGGLE>(this) }.id, Action::Click)
}

unsafe extern "system" fn toggle_state(this: *mut c_void, out: *mut i32) -> Hresult {
    unsafe {
        let on = with_node(base::<TOGGLE>(this).id, |_, _, n| n.semantics.checked.unwrap_or(false));
        *out = on.unwrap_or(false) as i32;
        if on.is_some() { S_OK } else { NOT_AVAILABLE }
    }
}

unsafe fn range_field(this: *mut c_void, out: *mut f64, f: impl FnOnce((f32, f32, f32)) -> f32) -> Hresult {
    unsafe {
        let r = with_node(base::<RANGE>(this).id, |_, _, n| n.semantics.range).flatten();
        match r {
            Some(r) => {
                *out = f(r) as f64;
                S_OK
            }
            None => NOT_AVAILABLE,
        }
    }
}

unsafe extern "system" fn range_set(this: *mut c_void, value: f64) -> Hresult {
    act(unsafe { base::<RANGE>(this) }.id, Action::SetValue(value.to_string()))
}

unsafe extern "system" fn range_value(this: *mut c_void, out: *mut f64) -> Hresult {
    unsafe { range_field(this, out, |r| r.0) }
}

unsafe extern "system" fn range_read_only(_: *mut c_void, out: *mut i32) -> Hresult {
    unsafe { *out = 0 };
    S_OK
}

unsafe extern "system" fn range_max(this: *mut c_void, out: *mut f64) -> Hresult {
    unsafe { range_field(this, out, |r| r.2) }
}

unsafe extern "system" fn range_min(this: *mut c_void, out: *mut f64) -> Hresult {
    unsafe { range_field(this, out, |r| r.1) }
}

unsafe extern "system" fn range_large(this: *mut c_void, out: *mut f64) -> Hresult {
    unsafe { range_field(this, out, |r| (r.2 - r.1) / 10.0) }
}

unsafe extern "system" fn range_small(this: *mut c_void, out: *mut f64) -> Hresult {
    unsafe { range_field(this, out, |r| (r.2 - r.1) / 100.0) }
}

unsafe extern "system" fn value_set(this: *mut c_void, text: *const u16) -> Hresult {
    unsafe {
        if text.is_null() {
            return E_INVALIDARG;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        act(base::<VALUE>(this).id, Action::SetValue(s))
    }
}

unsafe extern "system" fn value_get(this: *mut c_void, out: *mut *mut u16) -> Hresult {
    unsafe {
        let v = with_node(base::<VALUE>(this).id, |_, _, n| n.value().unwrap_or_default());
        *out = SysAllocString(wide(&v.clone().unwrap_or_default()).as_ptr());
        if v.is_some() { S_OK } else { NOT_AVAILABLE }
    }
}

unsafe extern "system" fn value_read_only(_: *mut c_void, out: *mut i32) -> Hresult {
    unsafe { *out = 0 };
    S_OK
}

/// Answers `WM_GETOBJECT` asking for the UIA root; `None` for other requests.
// The window handle and message parameters come straight from the window procedure.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn get_object(hwnd: *mut c_void, w: usize, l: isize) -> Option<isize> {
    if l as i32 != -25 {
        // UiaRootObjectId
        return None;
    }
    HWND.store(hwnd as usize, Ordering::Relaxed);
    if TREE.lock().ok()?.is_none() {
        return None;
    }
    let root = provider(0, SIMPLE);
    let r = unsafe { UiaReturnRawElementProvider(hwnd, w, l, root) };
    unsafe { release_raw(root) };
    Some(r)
}

/// Takes a new frame's tree; tells listening clients when keyboard focus moved.
pub fn update(hwnd: *mut c_void, tree: &Tree) {
    HWND.store(hwnd as usize, Ordering::Relaxed);
    let before = TREE.lock().ok().and_then(|t| t.as_ref().and_then(|t| t.focus.map(|f| t.nodes[f].id)));
    if let Ok(mut t) = TREE.lock() {
        *t = Some(tree.clone());
    }
    let now = tree.focus.map(|f| tree.nodes[f].id);
    if now != before
        && unsafe { UiaClientsAreListening() } != 0
        && let Some(id) = now
    {
        let p = provider(id, SIMPLE);
        unsafe {
            // UIA_AutomationFocusChangedEventId
            UiaRaiseAutomationEvent(p, 20005);
            release_raw(p);
        }
    }
}

/// Actions UIA queued since the last call.
pub fn take_actions() -> Vec<Event> {
    PENDING.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

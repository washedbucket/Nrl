//! The accessibility tree: each frame the UI layer writes what a screen reader needs (role, name, value, state,
//! bounds, children) into a [`Tree`], and the platform exports it: UI Automation on Windows
//! (`platform/uia.rs`), AT-SPI on Linux (`platform/atspi.rs`) and NSAccessibility on macOS (`platform/cocoa.rs`).
//! Assistive technology acts back through [`crate::ui::Event::Action`].

use crate::geometry::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    /// The window itself (the tree's root).
    Window,
    #[default]
    Group,
    Text,
    Image,
    Button,
    CheckBox,
    Switch,
    RadioButton,
    Slider,
    ComboBox,
    MenuItem,
    List,
    ListItem,
    TabList,
    Tab,
    Dialog,
    TextField,
    TextArea,
    Tooltip,
    ScrollArea,
}

/// What a box tells assistive technology about itself; set with `Div::role`, `Div::label` and the widgets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Semantics {
    pub role: Option<Role>,
    /// The accessible name; when unset, the text inside the box is used.
    pub label: Option<String>,
    pub checked: Option<bool>,
    pub selected: bool,
    pub expanded: Option<bool>,
    /// Text value (text fields, combo boxes).
    pub value: Option<String>,
    /// (value, min, max) for sliders.
    pub range: Option<(f32, f32, f32)>,
    pub disabled: bool,
}

/// What assistive technology asks a node to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Click,
    Focus,
    Increment,
    Decrement,
    SetValue(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Stable between frames for keyed boxes (a hash of the key), positional otherwise.
    pub id: u64,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub role: Role,
    pub name: String,
    pub semantics: Semantics,
    pub focusable: bool,
    pub focused: bool,
    /// In logical pixels of the window's client area.
    pub bounds: Rect,
}

impl Node {
    /// The value to report: the explicit one, else the range's number.
    pub fn value(&self) -> Option<String> {
        self.semantics
            .value
            .clone()
            .or_else(|| self.semantics.range.map(|(v, _, _)| format!("{}", (v * 100.0).round() / 100.0)))
    }

    /// The actions this node supports.
    pub fn actions(&self) -> &'static [&'static str] {
        match self.role {
            Role::Button
            | Role::CheckBox
            | Role::Switch
            | Role::RadioButton
            | Role::Tab
            | Role::MenuItem
            | Role::ComboBox
            | Role::ListItem => &["click"],
            Role::Slider => &["increment", "decrement"],
            _ if self.focusable => &["click"],
            _ => &[],
        }
    }
}

/// The whole tree; `nodes[0]` is the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub focus: Option<usize>,
}

impl Tree {
    pub fn new(width: f32, height: f32, title: &str) -> Tree {
        Tree {
            nodes: vec![Node {
                id: 0,
                parent: None,
                children: Vec::new(),
                role: Role::Window,
                name: title.into(),
                semantics: Semantics::default(),
                focusable: false,
                focused: false,
                bounds: crate::geometry::rect(0.0, 0.0, width, height),
            }],
            focus: None,
        }
    }

    pub fn find(&self, id: u64) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// The deepest node whose bounds hold `p`.
    pub fn at(&self, p: crate::geometry::Point) -> usize {
        let mut current = 0;
        'down: loop {
            for &c in self.nodes[current].children.iter().rev() {
                if self.nodes[c].bounds.contains(p) {
                    current = c;
                    continue 'down;
                }
            }
            return current;
        }
    }

    /// Adds a node under `parent`; returns its index.
    pub fn push(&mut self, parent: usize, mut node: Node) -> usize {
        node.parent = Some(parent);
        let index = self.nodes.len();
        if node.focused {
            self.focus = Some(index);
        }
        self.nodes.push(node);
        self.nodes[parent].children.push(index);
        index
    }

    /// Index of `child` among its parent's children.
    pub fn index_in_parent(&self, child: usize) -> usize {
        self.nodes[child].parent.and_then(|p| self.nodes[p].children.iter().position(|&c| c == child)).unwrap_or(0)
    }
}

/// FNV-1a of a key: the node id of a keyed box (the top bit clear, so it never meets a positional id).
pub fn key_id(key: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    (h >> 1).max(1)
}

/// The id of an unkeyed node: its position in the frame, top bit set.
pub fn positional_id(index: usize) -> u64 {
    (1 << 63) | index as u64
}

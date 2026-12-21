//! Flex layout: rows and columns with padding, margins, gaps, grow and shrink, alignment on both axes, minimum
//! and maximum sizes, and absolutely placed children (against the parent, or against the window when `fixed`).
//! Two more containers: stacks, whose children sit on top of one another aligned in the box, and grids of equal
//! columns where children may span several.
//! Current limit: grid columns are equal fractions (no track templates such as `200px 1fr`) and rows size to their
//! tallest item; add track lists when a layout needs mixed column widths. Nodes live in an arena; leaves (text, images) report their
//! size through a measure function given the width they may take.

use crate::geometry::{Edges, Rect, Size, rect, size};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    /// A fraction of the parent's content box (0.5 is half).
    Fraction(f32),
}

impl Length {
    fn resolve(self, parent: f32) -> Option<f32> {
        match self {
            Length::Auto => None,
            Length::Px(v) => Some(v),
            Length::Fraction(f) => Some(parent * f),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    Row,
    #[default]
    Column,
    /// Children overlap, placed in the content box by `align_items` (across) and `justify` (down).
    Stack,
    /// Children fill this many equal columns left to right, then wrap; `gap` separates rows and columns.
    Grid(u16),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub direction: Direction,
    pub width: Length,
    pub height: Length,
    pub min_width: f32,
    pub min_height: f32,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
    pub padding: Edges,
    pub margin: Edges,
    pub gap: f32,
    pub grow: f32,
    /// 1 by default, as in CSS: an item gives up room in proportion to its size.
    pub shrink: Option<f32>,
    pub align_items: Align,
    /// Overrides the parent's `align_items` for this item.
    pub align_self: Option<Align>,
    pub justify: Justify,
    /// Row or column items that do not fit the main axis start a new line, as CSS flex-wrap.
    pub wrap: bool,
    /// Taken out of the flow and placed by `inset` against the parent's padding box.
    pub absolute: bool,
    pub inset: Edges,
    pub inset_auto: [bool; 4],
    pub inset_fraction: [f32; 4],
    /// With `absolute`: placed against the window instead of the parent (overlays, dialogs).
    pub fixed: bool,
    /// Grid columns this item takes (0 and 1 both mean one).
    pub span: u16,
}

pub type NodeId = usize;

/// Given the width a leaf may take (`None` for as much as it wants), its size.
pub type Measure = Box<dyn Fn(Option<f32>) -> Size>;

pub struct Node {
    pub style: Style,
    pub children: Vec<NodeId>,
    pub measure: Option<Measure>,
    /// Where layout put the node's border box, relative to the root.
    pub frame: Rect,
}

type Row = (Vec<(NodeId, usize, usize)>, f32);

#[derive(Default)]
pub struct Layout {
    pub nodes: Vec<Node>,
    /// The window, for `fixed` boxes.
    pub viewport: Rect,
}

impl Layout {
    pub fn new() -> Layout {
        Layout::default()
    }

    pub fn add(&mut self, style: Style, children: Vec<NodeId>) -> NodeId {
        self.nodes.push(Node { style, children, measure: None, frame: Rect::default() });
        self.nodes.len() - 1
    }

    pub fn leaf(&mut self, style: Style, measure: Measure) -> NodeId {
        self.nodes.push(Node { style, children: Vec::new(), measure: Some(measure), frame: Rect::default() });
        self.nodes.len() - 1
    }

    pub fn frame(&self, id: NodeId) -> Rect {
        self.nodes[id].frame
    }

    /// Lays out the tree under `root` into `viewport`.
    pub fn compute(&mut self, root: NodeId, viewport: Size) {
        let s = self.nodes[root].style;
        let width = s.width.resolve(viewport.width).unwrap_or(viewport.width);
        let height = s.height.resolve(viewport.height).unwrap_or(viewport.height);
        self.viewport = rect(0.0, 0.0, viewport.width, viewport.height);
        self.arrange(root, rect(0.0, 0.0, width, height));
    }

    fn clamp(style: &Style, mut sz: Size) -> Size {
        sz.width = sz.width.max(style.min_width);
        sz.height = sz.height.max(style.min_height);
        if let Some(m) = style.max_width {
            sz.width = sz.width.min(m);
        }
        if let Some(m) = style.max_height {
            sz.height = sz.height.min(m);
        }
        sz
    }

    /// The border-box size a node wants when it may take `available` (width, height) at most.
    pub fn intrinsic(&self, id: NodeId, available: Size) -> Size {
        let node = &self.nodes[id];
        let s = &node.style;
        let fixed_w = s.width.resolve(available.width);
        let fixed_h = s.height.resolve(available.height);
        let inner_w = fixed_w.unwrap_or(available.width) - s.padding.horizontal();
        let content = if let Some(measure) = &node.measure {
            measure(Some(inner_w.max(0.0)))
        } else if let Direction::Grid(columns) = s.direction {
            let inner = size(inner_w.max(0.0), fixed_h.unwrap_or(available.height) - s.padding.vertical());
            let flow: Vec<NodeId> = node.children.iter().copied().filter(|&c| !self.nodes[c].style.absolute).collect();
            let (rows, widest) = self.grid_rows(&flow, columns, inner, s.gap);
            let height: f32 = rows.iter().map(|r| r.1).sum::<f32>() + s.gap * (rows.len().max(1) - 1) as f32;
            let n = columns.max(1) as f32;
            size(widest * n + s.gap * (n - 1.0), height)
        } else if s.direction == Direction::Stack {
            let inner = size(inner_w.max(0.0), fixed_h.unwrap_or(available.height) - s.padding.vertical());
            node.children.iter().filter(|&&c| !self.nodes[c].style.absolute).fold(size(0.0, 0.0), |acc, &c| {
                let m = self.nodes[c].style.margin;
                let w = self.intrinsic(c, inner);
                size(acc.width.max(w.width + m.horizontal()), acc.height.max(w.height + m.vertical()))
            })
        } else {
            let inner = size(inner_w.max(0.0), fixed_h.unwrap_or(available.height) - s.padding.vertical());
            let mut main = 0.0f32;
            let mut cross = 0.0f32;
            let mut count = 0;
            for &child in &node.children {
                let cs = &self.nodes[child].style;
                if cs.absolute {
                    continue;
                }
                let c = self.intrinsic(child, inner);
                let (w, h) = (c.width + cs.margin.horizontal(), c.height + cs.margin.vertical());
                count += 1;
                if s.direction == Direction::Row {
                    main += w;
                    cross = cross.max(h);
                } else {
                    main += h;
                    cross = cross.max(w);
                }
            }
            main += s.gap * (count.max(1) - 1) as f32;
            if s.direction == Direction::Row { size(main, cross) } else { size(cross, main) }
        };
        Self::clamp(
            s,
            size(
                fixed_w.unwrap_or(content.width + s.padding.horizontal()),
                fixed_h.unwrap_or(content.height + s.padding.vertical()),
            ),
        )
    }

    fn arrange(&mut self, id: NodeId, frame: Rect) {
        self.nodes[id].frame = frame;
        let s = self.nodes[id].style;
        let content = frame.inset(s.padding);
        let children = self.nodes[id].children.clone();
        let flow: Vec<NodeId> = children.iter().copied().filter(|&c| !self.nodes[c].style.absolute).collect();

        match s.direction {
            Direction::Stack => self.arrange_stack(&s, content, &flow),
            Direction::Grid(columns) => self.arrange_grid(&s, content, &flow, columns),
            _ => self.arrange_flex(&s, content, &flow),
        }

        // Absolutely placed children: against the padding box, sized by their insets or by themselves.
        let placed: Vec<NodeId> = children.iter().copied().filter(|&c| self.nodes[c].style.absolute).collect();
        for child in placed {
            let cs = self.nodes[child].style;
            let frame = if cs.fixed { self.viewport } else { frame };
            let want = self.intrinsic(child, frame.size());
            let [top_auto, right_auto, bottom_auto, left_auto] = cs.inset_auto;
            let [pt, pr, pb, pl] = cs.inset_fraction;
            let inset = Edges {
                top: cs.inset.top + pt * frame.height,
                right: cs.inset.right + pr * frame.width,
                bottom: cs.inset.bottom + pb * frame.height,
                left: cs.inset.left + pl * frame.width,
            };
            let horizontal = !left_auto && !right_auto;
            let width = cs.width.resolve(frame.width).unwrap_or(
                if horizontal && cs.width == Length::Auto && cs.inset != Edges::default() {
                    frame.width - inset.horizontal()
                } else {
                    want.width
                },
            );
            let height = cs.height.resolve(frame.height).unwrap_or(want.height);
            let x = if left_auto && !right_auto {
                frame.x + frame.width - inset.right - width
            } else {
                frame.x + inset.left
            };
            let y = if top_auto && !bottom_auto {
                frame.y + frame.height - inset.bottom - height
            } else {
                frame.y + inset.top
            };
            self.arrange(child, rect(x, y, width.max(0.0), height.max(0.0)));
        }
    }

    fn arrange_flex(&mut self, s: &Style, content: Rect, flow: &[NodeId]) {
        let row = s.direction == Direction::Row;
        if s.wrap && flow.len() > 1 {
            let mut lines: Vec<(Vec<NodeId>, f32)> = Vec::new();
            let (mut line, mut used, mut cross) = (Vec::new(), 0.0f32, 0.0f32);
            for &child in flow {
                let cs = self.nodes[child].style;
                let want = self.intrinsic(child, content.size());
                let (main, other, m_main, m_other) = if row {
                    (want.width, want.height, cs.margin.horizontal(), cs.margin.vertical())
                } else {
                    (want.height, want.width, cs.margin.vertical(), cs.margin.horizontal())
                };
                let step = main + m_main + if line.is_empty() { 0.0 } else { s.gap };
                let limit = if row { content.width } else { content.height };
                if !line.is_empty() && used + step > limit {
                    lines.push((std::mem::take(&mut line), cross));
                    used = 0.0;
                    cross = 0.0;
                }
                let step = main + m_main + if line.is_empty() { 0.0 } else { s.gap };
                used += step;
                cross = cross.max(other + m_other);
                line.push(child);
            }
            if !line.is_empty() {
                lines.push((line, cross));
            }
            let mut inner = *s;
            inner.wrap = false;
            let mut cursor = 0.0;
            for (members, extent) in lines {
                let line_rect = if row {
                    rect(content.x, content.y + cursor, content.width, extent)
                } else {
                    rect(content.x + cursor, content.y, extent, content.height)
                };
                self.arrange_flex(&inner, line_rect, &members);
                cursor += extent + s.gap;
            }
            return;
        }
        let main_size = if row { content.width } else { content.height };
        let cross_size = if row { content.height } else { content.width };
        // Base sizes on the main axis, then grow or shrink to fill it.
        let mut items: Vec<(NodeId, f32, f32)> = Vec::with_capacity(flow.len());
        for &child in flow {
            let cs = self.nodes[child].style;
            let want = self.intrinsic(child, content.size());
            let margin_main = if row { cs.margin.horizontal() } else { cs.margin.vertical() };
            let base = if row { want.width } else { want.height };
            items.push((child, base, margin_main));
        }
        let used: f32 = items.iter().map(|(_, b, m)| b + m).sum::<f32>() + s.gap * (items.len().max(1) - 1) as f32;
        let free = main_size - used;
        if free > 0.0 {
            let grow: f32 = items.iter().map(|(c, _, _)| self.nodes[*c].style.grow).sum();
            if grow > 0.0 {
                for item in &mut items {
                    item.1 += free * self.nodes[item.0].style.grow / grow;
                }
            }
        } else if free < 0.0 {
            let weight: f32 = items.iter().map(|(c, b, _)| self.nodes[*c].style.shrink.unwrap_or(1.0) * b).sum();
            if weight > 0.0 {
                for item in &mut items {
                    let w = self.nodes[item.0].style.shrink.unwrap_or(1.0) * item.1;
                    item.1 = (item.1 + free * w / weight).max(0.0);
                }
            }
        }
        let used: f32 = items.iter().map(|(_, b, m)| b + m).sum::<f32>() + s.gap * (items.len().max(1) - 1) as f32;
        let leftover = (main_size - used).max(0.0);
        let n = items.len() as f32;
        let (mut cursor, between) = match s.justify {
            Justify::Start => (0.0, 0.0),
            Justify::Center => (leftover / 2.0, 0.0),
            Justify::End => (leftover, 0.0),
            Justify::SpaceBetween => (0.0, if n > 1.0 { leftover / (n - 1.0) } else { 0.0 }),
            Justify::SpaceAround => (leftover / n.max(1.0) / 2.0, leftover / n.max(1.0)),
            Justify::SpaceEvenly => (leftover / (n + 1.0), leftover / (n + 1.0)),
        };
        for (child, main, _) in items {
            let cs = self.nodes[child].style;
            let (m_start, m_end, c_start, c_end) = if row {
                (cs.margin.left, cs.margin.right, cs.margin.top, cs.margin.bottom)
            } else {
                (cs.margin.top, cs.margin.bottom, cs.margin.left, cs.margin.right)
            };
            let want = self.intrinsic(child, if row { size(main, cross_size) } else { size(cross_size, main) });
            let room = cross_size - c_start - c_end;
            let fixed_cross = if row { cs.height.resolve(content.height) } else { cs.width.resolve(content.width) };
            let align = cs.align_self.unwrap_or(s.align_items);
            let cross = match (align, fixed_cross) {
                (Align::Stretch, None) => room.max(0.0),
                _ => {
                    if row {
                        want.height
                    } else {
                        want.width
                    }
                }
            };
            let offset = match align {
                Align::Start | Align::Stretch => 0.0,
                Align::Center => (room - cross) / 2.0,
                Align::End => room - cross,
            };
            cursor += m_start;
            let child_frame = if row {
                rect(content.x + cursor, content.y + c_start + offset, main, cross)
            } else {
                rect(content.x + c_start + offset, content.y + cursor, cross, main)
            };
            let child_frame = {
                let sz = Self::clamp(&cs, child_frame.size());
                rect(child_frame.x, child_frame.y, sz.width, sz.height)
            };
            self.arrange(child, child_frame);
            cursor += main + m_end + s.gap + between;
        }
    }

    /// Each child of a stack fills the content box on an axis where it stretches, else sits aligned in it.
    fn arrange_stack(&mut self, s: &Style, content: Rect, flow: &[NodeId]) {
        for &child in flow {
            let cs = self.nodes[child].style;
            let room = content.inset(cs.margin);
            let want = self.intrinsic(child, room.size());
            let across = cs.align_self.unwrap_or(s.align_items);
            let w = if across == Align::Stretch && cs.width == Length::Auto { room.width } else { want.width };
            let h = if s.justify == Justify::Start && across == Align::Stretch && cs.height == Length::Auto {
                room.height
            } else {
                want.height
            };
            let x = match across {
                Align::Center => room.x + (room.width - w) / 2.0,
                Align::End => room.right() - w,
                _ => room.x,
            };
            let y = match s.justify {
                Justify::Center | Justify::SpaceAround | Justify::SpaceEvenly => room.y + (room.height - h) / 2.0,
                Justify::End => room.bottom() - h,
                _ => room.y,
            };
            let sz = Self::clamp(&cs, size(w.max(0.0), h.max(0.0)));
            self.arrange(child, rect(x, y, sz.width, sz.height));
        }
    }

    /// Rows of a grid: the children in each and the row's height; also the widest item's natural width.
    fn grid_rows(&self, flow: &[NodeId], columns: u16, inner: Size, gap: f32) -> (Vec<Row>, f32) {
        let n = columns.max(1) as usize;
        let column = ((inner.width - gap * (n as f32 - 1.0)) / n as f32).max(0.0);
        let mut rows: Vec<Row> = Vec::new();
        let mut col = n;
        let mut widest = 0.0f32;
        for &child in flow {
            let cs = &self.nodes[child].style;
            let span = (cs.span.max(1) as usize).min(n);
            if col + span > n {
                rows.push((Vec::new(), 0.0));
                col = 0;
            }
            let width = column * span as f32 + gap * (span as f32 - 1.0);
            let want = self.intrinsic(child, size(width - cs.margin.horizontal(), inner.height));
            widest = widest.max((want.width + cs.margin.horizontal()) / span as f32);
            let row = rows.last_mut().expect("a row");
            row.1 = row.1.max(want.height + cs.margin.vertical());
            row.0.push((child, col, span));
            col += span;
        }
        (rows, widest)
    }

    fn arrange_grid(&mut self, s: &Style, content: Rect, flow: &[NodeId], columns: u16) {
        let n = columns.max(1) as f32;
        let column = ((content.width - s.gap * (n - 1.0)) / n).max(0.0);
        let (rows, _) = self.grid_rows(flow, columns, content.size(), s.gap);
        let mut y = content.y;
        for (items, height) in rows {
            for (child, col, span) in items {
                let cs = self.nodes[child].style;
                let x = content.x + col as f32 * (column + s.gap);
                let cell = rect(x, y, column * span as f32 + s.gap * (span as f32 - 1.0), height).inset(cs.margin);
                let want = self.intrinsic(child, cell.size());
                let align = cs.align_self.unwrap_or(s.align_items);
                let w = if cs.width == Length::Auto { cell.width } else { want.width.min(cell.width) };
                let h = if align == Align::Stretch && cs.height == Length::Auto { cell.height } else { want.height };
                let dy = match align {
                    Align::Center => (cell.height - h) / 2.0,
                    Align::End => cell.height - h,
                    _ => 0.0,
                };
                let sz = Self::clamp(&cs, size(w, h));
                self.arrange(child, rect(cell.x, cell.y + dy, sz.width, sz.height));
            }
            y += height + s.gap;
        }
    }
}

//! The split tree behind [`crate::tiling::LayoutKind::Tree`]: Hyprland-style
//! tiling driven by the pointer.
//!
//! Every tiled window is a leaf. A new window splits the leaf under the
//! pointer (the focused one when the pointer is elsewhere): side by side when
//! that window is wider than tall, one above the other otherwise, and the new
//! window takes the half the pointer is on. Closing a window gives its space
//! to its sibling.
//!
//! Each split remembers where its border sits (`ratio`), so a window can be
//! made bigger or smaller with `super` + right drag or `resize` bindings
//! ([`SplitTree::move_border`]).
//!
//! The workspace's window list stays the source of truth; [`SplitTree::sync`]
//! brings the tree in line after any change made elsewhere (moves between
//! workspaces, layout switches).

use crate::{
    geometry::{Point, Rect},
    layout::Placement,
    tiling::split_at,
    window::WindowId,
};

/// Smallest share of a split either side keeps when a border is dragged.
const MIN_RATIO: f64 = 0.05;
/// Smallest length, in logical pixels, either side keeps.
const MIN_SIDE: i32 = 64;

/// Border of a window that [`SplitTree::move_border`] moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Border {
    Left,
    Right,
    Top,
    Bottom,
}

impl Border {
    /// Whether the border separates windows side by side.
    fn vertical_line(self) -> bool {
        matches!(self, Border::Left | Border::Right)
    }

    /// Whether the window sits in the first half of the split that owns
    /// this border (the border is its right or bottom edge).
    fn window_is_first(self) -> bool {
        matches!(self, Border::Right | Border::Bottom)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Leaf(WindowId),
    Split {
        /// `true`: side by side; `false`: one above the other.
        horizontal: bool,
        /// Share of the split's length taken by `first` (0.5 by default).
        ratio: f64,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// Split tree of one workspace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SplitTree {
    root: Option<Node>,
}

impl SplitTree {
    /// Whether `window` is a leaf of the tree.
    pub fn contains(&self, window: WindowId) -> bool {
        fn walk(node: &Node, window: WindowId) -> bool {
            match node {
                Node::Leaf(id) => *id == window,
                Node::Split { first, second, .. } => walk(first, window) || walk(second, window),
            }
        }
        self.root.as_ref().is_some_and(|root| walk(root, window))
    }

    /// Windows in tree order (first halves before second halves).
    pub fn windows(&self) -> Vec<WindowId> {
        fn walk(node: &Node, out: &mut Vec<WindowId>) {
            match node {
                Node::Leaf(id) => out.push(*id),
                Node::Split { first, second, .. } => {
                    walk(first, out);
                    walk(second, out);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            walk(root, &mut out);
        }
        out
    }

    /// Geometry of every window inside `viewport`, with `gap` between them.
    pub fn placements(&self, viewport: Rect, gap: i32) -> Vec<Placement> {
        fn walk(node: &Node, rect: Rect, gap: i32, out: &mut Vec<Placement>) {
            match node {
                Node::Leaf(window) => out.push(Placement {
                    window: *window,
                    rect,
                }),
                Node::Split {
                    horizontal,
                    ratio,
                    first,
                    second,
                } => {
                    let (a, b) = split_at(rect, gap, *horizontal, *ratio);
                    walk(first, a, gap, out);
                    walk(second, b, gap, out);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            if !viewport.is_empty() {
                walk(root, viewport, gap.max(0), &mut out);
            }
        }
        out
    }

    /// Add `window` by splitting the leaf under `pointer`, else `fallback`
    /// (normally the focused window), else the last leaf. Without a pointer
    /// the new window takes the right or bottom half.
    pub fn insert(
        &mut self,
        window: WindowId,
        pointer: Option<Point>,
        fallback: Option<WindowId>,
        viewport: Rect,
        gap: i32,
    ) {
        if self.contains(window) {
            return;
        }
        let Some(root) = self.root.as_mut() else {
            self.root = Some(Node::Leaf(window));
            return;
        };
        let placements = Self::placements_of(root, viewport, gap);
        let target = pointer
            .and_then(|point| {
                placements
                    .iter()
                    .find(|placement| placement.rect.contains(point))
            })
            .or_else(|| {
                fallback.and_then(|id| placements.iter().find(|placement| placement.window == id))
            })
            .or_else(|| placements.last())
            .copied();
        let Some(target) = target else {
            return;
        };
        let rect = target.rect;
        let horizontal = rect.w >= rect.h;
        // The new window goes to the pointer's half of the split window.
        let new_first = pointer
            .filter(|point| rect.contains(*point))
            .is_some_and(|point| {
                if horizontal {
                    point.x < rect.x + rect.w / 2
                } else {
                    point.y < rect.y + rect.h / 2
                }
            });
        replace_leaf(root, target.window, &mut |old| {
            let (first, second) = if new_first {
                (Node::Leaf(window), Node::Leaf(old))
            } else {
                (Node::Leaf(old), Node::Leaf(window))
            };
            Node::Split {
                horizontal,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            }
        });
    }

    /// Whether `border` of `window` is shared with another window, so
    /// [`SplitTree::move_border`] can move it.
    pub fn has_border(&self, window: WindowId, border: Border) -> bool {
        fn walk(node: &Node, window: WindowId, border: Border) -> Option<bool> {
            match node {
                Node::Leaf(id) => (*id == window).then_some(false),
                Node::Split {
                    horizontal,
                    first,
                    second,
                    ..
                } => [(false, first), (true, second)]
                    .into_iter()
                    .find_map(|(in_second, child)| {
                        walk(child, window, border).map(|found| {
                            found
                                || (*horizontal == border.vertical_line()
                                    && in_second != border.window_is_first())
                        })
                    }),
            }
        }
        self.root
            .as_ref()
            .and_then(|root| walk(root, window, border))
            .unwrap_or(false)
    }

    /// Move `border` of `window` to `position` (an x coordinate for left and
    /// right borders, a y coordinate for top and bottom), so the window and
    /// its neighbours on that side share the space differently. The split
    /// moved is the innermost one with the window on the right side of it.
    /// Returns whether anything changed; a border on the edge of the
    /// viewport (nothing on that side) cannot move.
    pub fn move_border(
        &mut self,
        window: WindowId,
        border: Border,
        position: i32,
        viewport: Rect,
        gap: i32,
    ) -> bool {
        /// Walk down to `window`, remembering the innermost matching split
        /// as the path of `first`/`second` turns and its rectangle.
        fn find(
            node: &Node,
            rect: Rect,
            gap: i32,
            window: WindowId,
            border: Border,
            path: &mut Vec<bool>,
            best: &mut Option<(Vec<bool>, Rect)>,
        ) -> bool {
            match node {
                Node::Leaf(id) => *id == window,
                Node::Split {
                    horizontal,
                    ratio,
                    first,
                    second,
                } => {
                    let (a, b) = split_at(rect, gap, *horizontal, *ratio);
                    for (in_second, child, child_rect) in [(false, first, a), (true, second, b)] {
                        path.push(in_second);
                        let found = find(child, child_rect, gap, window, border, path, best);
                        path.pop();
                        if found {
                            if *horizontal == border.vertical_line()
                                && in_second != border.window_is_first()
                                && best.is_none()
                            {
                                *best = Some((path.clone(), rect));
                            }
                            return true;
                        }
                    }
                    false
                }
            }
        }

        let gap = gap.max(0);
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        let mut best = None;
        if viewport.is_empty()
            || !find(
                root,
                viewport,
                gap,
                window,
                border,
                &mut Vec::new(),
                &mut best,
            )
        {
            return false;
        }
        let Some((path, rect)) = best else {
            return false;
        };
        let mut node = root;
        for in_second in path {
            let Node::Split { first, second, .. } = node else {
                return false;
            };
            node = if in_second { second } else { first };
        }
        let Node::Split { ratio, .. } = node else {
            return false;
        };
        let (start, length) = if border.vertical_line() {
            (rect.x, rect.w)
        } else {
            (rect.y, rect.h)
        };
        let usable = (length - gap.min(length.saturating_sub(2))).max(2);
        // The border is the middle of the gap between the two halves.
        let first = position - start - gap / 2;
        let min = (MIN_SIDE as f64 / usable as f64).clamp(MIN_RATIO, 0.5);
        let updated = (first as f64 / usable as f64).clamp(min, 1.0 - min);
        if (updated - *ratio).abs() < 1e-6 {
            return false;
        }
        *ratio = updated;
        true
    }

    /// Remove `window`; its sibling takes the freed space.
    pub fn remove(&mut self, window: WindowId) -> bool {
        fn walk(node: Node, window: WindowId, removed: &mut bool) -> Option<Node> {
            match node {
                Node::Leaf(id) if id == window => {
                    *removed = true;
                    None
                }
                Node::Leaf(id) => Some(Node::Leaf(id)),
                Node::Split {
                    horizontal,
                    ratio,
                    first,
                    second,
                } => match (
                    walk(*first, window, removed),
                    walk(*second, window, removed),
                ) {
                    (Some(first), Some(second)) => Some(Node::Split {
                        horizontal,
                        ratio,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                },
            }
        }
        let mut removed = false;
        if let Some(root) = self.root.take() {
            self.root = walk(root, window, &mut removed);
        }
        removed
    }

    /// Make the leaves exactly `windows`: drop leaves that are gone, add the
    /// missing ones next to `focused`. Returns whether the tree changed.
    pub fn sync(
        &mut self,
        windows: &[WindowId],
        focused: Option<WindowId>,
        viewport: Rect,
        gap: i32,
    ) -> bool {
        let mut changed = false;
        for stale in self.windows() {
            if !windows.contains(&stale) {
                changed |= self.remove(stale);
            }
        }
        for window in windows {
            if !self.contains(*window) {
                self.insert(*window, None, focused, viewport, gap);
                changed = true;
            }
        }
        changed
    }

    fn placements_of(root: &Node, viewport: Rect, gap: i32) -> Vec<Placement> {
        SplitTree {
            root: Some(root.clone()),
        }
        .placements(viewport, gap)
    }
}

/// Replace the leaf holding `window` with `make(window)`.
fn replace_leaf(node: &mut Node, window: WindowId, make: &mut dyn FnMut(WindowId) -> Node) -> bool {
    match node {
        Node::Leaf(id) if *id == window => {
            *node = make(window);
            true
        }
        Node::Leaf(_) => false,
        Node::Split { first, second, .. } => {
            replace_leaf(first, window, make) || replace_leaf(second, window, make)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        w: 1000,
        h: 600,
    };

    fn rect_of(tree: &SplitTree, id: u64) -> Rect {
        tree.placements(SCREEN, 0)
            .into_iter()
            .find(|placement| placement.window == WindowId(id))
            .expect("placed")
            .rect
    }

    #[test]
    fn a_new_window_splits_the_one_under_the_pointer_on_its_side() {
        let mut tree = SplitTree::default();
        tree.insert(WindowId(1), None, None, SCREEN, 0);
        assert_eq!(rect_of(&tree, 1), SCREEN);

        // Pointer on the left half of a wide window: the new one goes left.
        tree.insert(WindowId(2), Some(Point::new(100, 300)), None, SCREEN, 0);
        assert_eq!(rect_of(&tree, 2), Rect::new(0, 0, 500, 600));
        assert_eq!(rect_of(&tree, 1), Rect::new(500, 0, 500, 600));

        // Pointer in the top of window 1 (taller than wide): split above.
        tree.insert(WindowId(3), Some(Point::new(800, 50)), None, SCREEN, 0);
        assert_eq!(rect_of(&tree, 3), Rect::new(500, 0, 500, 300));
        assert_eq!(rect_of(&tree, 1), Rect::new(500, 300, 500, 300));
        assert_eq!(rect_of(&tree, 2), Rect::new(0, 0, 500, 600), "untouched");

        // Bottom-right corner of window 1: right half of it.
        tree.insert(WindowId(4), Some(Point::new(990, 590)), None, SCREEN, 0);
        assert_eq!(rect_of(&tree, 4), Rect::new(750, 300, 250, 300));
    }

    #[test]
    fn dragging_a_border_resizes_the_windows_on_both_sides() {
        let mut tree = SplitTree::default();
        tree.insert(WindowId(1), None, None, SCREEN, 0);
        tree.insert(WindowId(2), None, Some(WindowId(1)), SCREEN, 0);
        // 1 | 2 side by side; 2 split into 2 over 3.
        tree.insert(WindowId(3), None, Some(WindowId(2)), SCREEN, 0);

        // Right border of window 1 to x = 700.
        assert!(tree.move_border(WindowId(1), Border::Right, 700, SCREEN, 0));
        assert_eq!(rect_of(&tree, 1), Rect::new(0, 0, 700, 600));
        assert_eq!(rect_of(&tree, 2).x, 700);
        assert_eq!(rect_of(&tree, 2).w, 300);
        // The same border seen from window 2 (its left one).
        assert!(tree.move_border(WindowId(2), Border::Left, 400, SCREEN, 0));
        assert_eq!(rect_of(&tree, 1).w, 400);
        assert_eq!(rect_of(&tree, 3).w, 600);
        // Bottom border of 2 moves the inner split only.
        assert!(tree.move_border(WindowId(2), Border::Bottom, 450, SCREEN, 0));
        assert_eq!(rect_of(&tree, 2).h, 450);
        assert_eq!(rect_of(&tree, 3), Rect::new(400, 450, 600, 150));
        assert_eq!(rect_of(&tree, 1).h, 600, "untouched");

        // Nothing on the left of window 1 or above window 2.
        assert!(!tree.has_border(WindowId(1), Border::Left));
        assert!(tree.has_border(WindowId(1), Border::Right));
        assert!(tree.has_border(WindowId(3), Border::Left));
        assert!(tree.has_border(WindowId(3), Border::Top));
        assert!(!tree.has_border(WindowId(3), Border::Bottom));
        assert!(!tree.move_border(WindowId(1), Border::Left, 100, SCREEN, 0));
        assert!(!tree.move_border(WindowId(2), Border::Top, 100, SCREEN, 0));

        // A drag past the edge keeps a minimum size on both sides.
        tree.move_border(WindowId(1), Border::Right, -500, SCREEN, 0);
        assert!(rect_of(&tree, 1).w >= MIN_SIDE);
        tree.move_border(WindowId(1), Border::Right, 5000, SCREEN, 0);
        assert!(rect_of(&tree, 2).w >= MIN_SIDE);
    }

    #[test]
    fn closing_a_window_keeps_the_other_borders_where_they_were() {
        let mut tree = SplitTree::default();
        for id in 1..=3 {
            tree.insert(
                WindowId(id),
                None,
                Some(WindowId(id.saturating_sub(1))),
                SCREEN,
                0,
            );
        }
        assert!(tree.move_border(WindowId(1), Border::Right, 300, SCREEN, 0));
        assert!(tree.remove(WindowId(3)));
        assert_eq!(rect_of(&tree, 1).w, 300);
    }

    #[test]
    fn without_a_pointer_the_fallback_is_split_to_the_right() {
        let mut tree = SplitTree::default();
        tree.insert(WindowId(1), None, None, SCREEN, 0);
        tree.insert(WindowId(2), None, Some(WindowId(1)), SCREEN, 0);
        assert_eq!(rect_of(&tree, 1), Rect::new(0, 0, 500, 600));
        assert_eq!(rect_of(&tree, 2), Rect::new(500, 0, 500, 600));
    }

    #[test]
    fn removing_gives_the_space_to_the_sibling_and_sync_follows_the_list() {
        let mut tree = SplitTree::default();
        for id in 1..=3 {
            tree.insert(WindowId(id), None, None, SCREEN, 0);
        }
        assert!(tree.remove(WindowId(3)));
        assert_eq!(rect_of(&tree, 2), Rect::new(500, 0, 500, 600));
        assert!(!tree.remove(WindowId(3)));

        let changed = tree.sync(&[WindowId(2), WindowId(5)], Some(WindowId(2)), SCREEN, 8);
        assert!(changed);
        assert_eq!(tree.windows(), vec![WindowId(2), WindowId(5)]);
        assert!(!tree.sync(&[WindowId(2), WindowId(5)], None, SCREEN, 8));

        let placements = tree.placements(SCREEN, 8);
        assert_eq!(placements.len(), 2);
        assert_eq!(placements[0].rect.intersection(placements[1].rect), None);
        assert!(tree.sync(&[], None, SCREEN, 8));
        assert!(tree.placements(SCREEN, 8).is_empty());
    }
}

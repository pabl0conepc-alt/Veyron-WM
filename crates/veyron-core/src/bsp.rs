//! The split tree behind [`crate::tiling::LayoutKind::Tree`]: Hyprland-style
//! tiling driven by the pointer.
//!
//! Every tiled window is a leaf. A new window splits the leaf under the
//! pointer (the focused one when the pointer is elsewhere): side by side when
//! that window is wider than tall, one above the other otherwise, and the new
//! window takes the half the pointer is on. Closing a window gives its space
//! to its sibling.
//!
//! The workspace's window list stays the source of truth; [`SplitTree::sync`]
//! brings the tree in line after any change made elsewhere (moves between
//! workspaces, layout switches).

use crate::{
    geometry::{Point, Rect},
    layout::Placement,
    tiling::split,
    window::WindowId,
};

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Leaf(WindowId),
    Split {
        /// `true`: side by side; `false`: one above the other.
        horizontal: bool,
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
                    first,
                    second,
                } => {
                    let (a, b) = split(rect, gap, *horizontal);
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
                first: Box::new(first),
                second: Box::new(second),
            }
        });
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
                    first,
                    second,
                } => match (
                    walk(*first, window, removed),
                    walk(*second, window, removed),
                ) {
                    (Some(first), Some(second)) => Some(Node::Split {
                        horizontal,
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

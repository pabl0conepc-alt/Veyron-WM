//! The dynamic canvas ([`crate::tiling::LayoutKind::Orbit`]): every window of
//! the workspace drawn small, in a loose ring around the middle of the
//! screen, and one of them brought up to fill it when it is used.
//!
//! Every window is configured at the same size, the [`frame`]: the usable
//! area minus a thin margin. The ring only draws them scaled down, so making
//! one big again is a change of scale, not a new size the client has to
//! follow, and it can be animated smoothly.
//!
//! - The ring is a little irregular: each window leans off the circle by a
//!   fixed amount drawn from its id, so it does not look machine-placed.
//! - [`OrbitMode::Still`] keeps the ring in place; [`OrbitMode::Spin`] turns
//!   it slowly around the middle.
//! - A window can be made bigger ([`Orbit::grow`]); the others get smaller
//!   and move out.
//! - A window can be dragged ([`Orbit::drag`]); dropped on another one, the
//!   two trade places ([`Orbit::drop_on`]).
//! - In focus mode the focused window fills the frame at full scale and the
//!   others shrink away to nothing as they fly outwards.
//!
//! Everything here is pure geometry: no I/O, no clock, no protocol types.
//! The compositor animates between the rectangles it returns.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    geometry::{Point, Rect},
    window::WindowId,
};

/// How the ring moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OrbitMode {
    /// The windows stay where they are.
    #[default]
    Still,
    /// The ring turns slowly around the middle of the screen.
    Spin,
}

impl OrbitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            OrbitMode::Still => "still",
            OrbitMode::Spin => "spin",
        }
    }

    /// The other mode, for the `orbit-mode` action.
    pub fn next(self) -> Self {
        match self {
            OrbitMode::Still => OrbitMode::Spin,
            OrbitMode::Spin => OrbitMode::Still,
        }
    }
}

/// Radians per second the ring turns in [`OrbitMode::Spin`]: a full turn
/// takes a little over two minutes, slow enough to read and click.
pub const SPIN_SPEED: f64 = 0.05;

/// Size factor bounds for [`Orbit::grow`].
pub const WEIGHT_MIN: f64 = 0.6;
pub const WEIGHT_MAX: f64 = 2.5;

/// Smallest drawn width that still counts as visible; the windows sent away
/// by focus mode end below it and are not drawn.
pub const VISIBLE_WIDTH: i32 = 2;

/// Per-workspace state of the dynamic canvas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Orbit {
    mode: OrbitMode,
    /// The focused window fills the frame; the others are away.
    focus: bool,
    /// Turn of the ring, in radians.
    phase: f64,
    /// Seats on the ring, in order; windows missing here take the next free
    /// seats in workspace order.
    seats: Vec<WindowId>,
    /// Size factor of each window (1 when absent).
    weights: BTreeMap<WindowId, f64>,
    /// Where a window was dragged away from its seat, in pixels.
    offsets: BTreeMap<WindowId, (i32, i32)>,
}

impl Orbit {
    pub fn mode(&self) -> OrbitMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: OrbitMode) {
        self.mode = mode;
    }

    pub fn focus(&self) -> bool {
        self.focus
    }

    pub fn set_focus(&mut self, focus: bool) {
        self.focus = focus;
    }

    pub fn phase(&self) -> f64 {
        self.phase
    }

    /// Whether the ring needs another frame: it turns, and nothing covers it.
    pub fn moving(&self) -> bool {
        self.mode == OrbitMode::Spin && !self.focus
    }

    /// Turn the ring by `seconds` of motion. Returns whether it moved.
    pub fn advance(&mut self, seconds: f64) -> bool {
        if !self.moving() || !seconds.is_finite() || seconds <= 0.0 {
            return false;
        }
        // A long pause (a suspend) does not make the ring jump.
        self.phase = (self.phase + seconds.min(0.1) * SPIN_SPEED) % std::f64::consts::TAU;
        true
    }

    /// Scale `window` by `factor` (within [`WEIGHT_MIN`]..[`WEIGHT_MAX`]).
    /// Returns whether its size changed.
    pub fn grow(&mut self, window: WindowId, factor: f64) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let old = self.weight(window);
        let new = (old * factor).clamp(WEIGHT_MIN, WEIGHT_MAX);
        if (new - old).abs() < 1e-9 {
            return false;
        }
        if (new - 1.0).abs() < 0.02 {
            self.weights.remove(&window);
        } else {
            self.weights.insert(window, new);
        }
        true
    }

    pub fn weight(&self, window: WindowId) -> f64 {
        self.weights.get(&window).copied().unwrap_or(1.0)
    }

    /// Place `window` `offset` pixels away from its seat.
    pub fn drag(&mut self, window: WindowId, offset: (i32, i32)) -> bool {
        let old = self.offset(window);
        if old == offset {
            return false;
        }
        if offset == (0, 0) {
            self.offsets.remove(&window);
        } else {
            self.offsets.insert(window, offset);
        }
        true
    }

    pub fn offset(&self, window: WindowId) -> (i32, i32) {
        self.offsets.get(&window).copied().unwrap_or((0, 0))
    }

    /// `window` was dropped on `target`: the two trade seats and both go
    /// back onto the ring. `order` is the workspace's window order, which
    /// fills the seats of windows not seated yet.
    pub fn drop_on(&mut self, window: WindowId, target: WindowId, order: &[WindowId]) -> bool {
        if window == target {
            return false;
        }
        self.seats = self.seating(order);
        let (Some(a), Some(b)) = (
            self.seats.iter().position(|id| *id == window),
            self.seats.iter().position(|id| *id == target),
        ) else {
            return false;
        };
        self.seats.swap(a, b);
        self.offsets.remove(&window);
        self.offsets.remove(&target);
        true
    }

    /// Forget a window that closed or left the workspace.
    pub fn forget(&mut self, window: WindowId) {
        self.seats.retain(|id| *id != window);
        self.weights.remove(&window);
        self.offsets.remove(&window);
    }

    /// The windows of `order` in seat order.
    fn seating(&self, order: &[WindowId]) -> Vec<WindowId> {
        let mut seats: Vec<WindowId> = self
            .seats
            .iter()
            .copied()
            .filter(|id| order.contains(id))
            .collect();
        for id in order {
            if !seats.contains(id) {
                seats.push(*id);
            }
        }
        seats
    }
}

/// The rectangle every window of the dynamic canvas is configured at, and
/// drawn at in focus mode: the usable area minus a margin left free, where a
/// click goes back to the ring.
pub fn frame(viewport: Rect) -> Rect {
    let margin = (viewport.w.min(viewport.h) / 32).max(12);
    let frame = viewport.inset(margin);
    if frame.is_empty() {
        viewport
    } else {
        frame
    }
}

/// Where each window of `order` is drawn: a rectangle with the frame's
/// proportions, in workspace order. A window sent away by focus mode gets a
/// rectangle narrower than [`VISIBLE_WIDTH`].
pub fn arrange(
    order: &[WindowId],
    focused: Option<WindowId>,
    viewport: Rect,
    orbit: &Orbit,
) -> Vec<(WindowId, Rect)> {
    let frame = frame(viewport);
    if order.is_empty() || frame.is_empty() {
        return Vec::new();
    }
    let seats = orbit.seating(order);
    let count = seats.len();
    let centre = (
        f64::from(viewport.x) + f64::from(viewport.w) / 2.0,
        f64::from(viewport.y) + f64::from(viewport.h) / 2.0,
    );
    let (fw, fh) = (f64::from(frame.w), f64::from(frame.h));
    // Fewer windows are drawn bigger. One window sits alone in the middle.
    let base = if count == 1 {
        0.62
    } else {
        (1.6 / (count as f64 + 1.5)).clamp(0.14, 0.36)
    };
    let biggest = seats
        .iter()
        .map(|id| orbit.weight(*id))
        .fold(1.0_f64, f64::max);
    let pad = f64::from(frame.x - viewport.x).max(8.0);
    let step = std::f64::consts::TAU / count as f64;

    let focus_on = orbit.focus.then_some(focused).flatten();
    let seated = seats.iter().enumerate().map(|(seat, id)| {
        let weight = orbit.weight(*id);
        // One window made bigger shrinks the rest and pushes them out.
        let mut scale = base * weight / biggest.sqrt();
        if Some(*id) == focused && !orbit.focus {
            scale *= 1.12;
        }
        let scale = scale.clamp(0.08, 0.9);
        let (w, h) = (fw * scale, fh * scale);
        let (lean_angle, lean_radius) = lean(*id);
        let (x, y) = if count == 1 {
            centre
        } else {
            let push = if weight < biggest {
                1.0 + 0.12 * (biggest - 1.0)
            } else {
                1.0
            };
            // The ring fits the screen around windows of the base size.
            let rx = (f64::from(viewport.w) - fw * base) / 2.0 - pad;
            let ry = (f64::from(viewport.h) - fh * base) / 2.0 - pad;
            let angle = -std::f64::consts::FRAC_PI_2
                + seat as f64 * step
                + orbit.phase
                + lean_angle * step * 0.3;
            let radius = (1.0 + lean_radius * 0.14) * push;
            (
                centre.0 + rx.max(0.0) * radius * angle.cos(),
                centre.1 + ry.max(0.0) * radius * angle.sin(),
            )
        };
        let (dx, dy) = orbit.offset(*id);
        let rect = Rect::new(
            (x - w / 2.0).round() as i32 + dx,
            (y - h / 2.0).round() as i32 + dy,
            w.round().max(1.0) as i32,
            h.round().max(1.0) as i32,
        );
        (*id, keep_inside(rect, viewport))
    });

    let placed: Vec<(WindowId, Rect)> = seated.collect();
    let Some(shown) = focus_on.filter(|id| seats.contains(id)) else {
        return in_order(order, placed);
    };
    // Focus mode: the focused window fills the frame; the others fly out
    // from the middle and shrink to nothing on the way.
    let away = placed
        .into_iter()
        .map(|(id, rect)| {
            if id == shown {
                return (id, frame);
            }
            let (cx, cy) = (
                f64::from(rect.x) + f64::from(rect.w) / 2.0,
                f64::from(rect.y) + f64::from(rect.h) / 2.0,
            );
            let (mut ox, mut oy) = (cx - centre.0, cy - centre.1);
            if ox.abs() < 1.0 && oy.abs() < 1.0 {
                oy = -1.0;
                ox = 0.0;
            }
            let length = (ox * ox + oy * oy).sqrt();
            let reach = f64::from(viewport.w.max(viewport.h)) * 0.6;
            let x = centre.0 + ox / length * reach;
            let y = centre.1 + oy / length * reach;
            (id, Rect::new(x.round() as i32, y.round() as i32, 0, 0))
        })
        .collect();
    in_order(order, away)
}

/// Whether a drawn rectangle is big enough to be drawn at all.
pub fn visible(rect: Rect) -> bool {
    rect.w >= VISIBLE_WIDTH && rect.h >= VISIBLE_WIDTH
}

/// The window whose drawn rectangle is under `point`, `stack` listing the
/// drawn rectangles from the top window down.
pub fn window_at(stack: &[(WindowId, Rect)], point: Point) -> Option<WindowId> {
    stack
        .iter()
        .find(|(_, rect)| visible(*rect) && rect.contains(point))
        .map(|(id, _)| *id)
}

/// The window a dragged one is dropped on: the topmost other visible window
/// under the centre of `dragged`'s rectangle.
pub fn drop_target(stack: &[(WindowId, Rect)], dragged: WindowId) -> Option<WindowId> {
    let (_, rect) = stack.iter().find(|(id, _)| *id == dragged)?;
    let centre = Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
    stack
        .iter()
        .filter(|(id, _)| *id != dragged)
        .find(|(_, rect)| visible(*rect) && rect.contains(centre))
        .map(|(id, _)| *id)
}

fn in_order(order: &[WindowId], placed: Vec<(WindowId, Rect)>) -> Vec<(WindowId, Rect)> {
    order
        .iter()
        .filter_map(|id| placed.iter().find(|(other, _)| other == id).copied())
        .collect()
}

/// Move `rect` back inside `area` where it can (the screen is a limited
/// space); a rectangle bigger than `area` keeps its top left corner in it.
fn keep_inside(rect: Rect, area: Rect) -> Rect {
    let x = rect.x.min(area.right() - rect.w).max(area.x);
    let y = rect.y.min(area.bottom() - rect.h).max(area.y);
    Rect::new(x, y, rect.w, rect.h)
}

/// How far a window leans off the circle: an angle and a radius factor,
/// each in -1..1, fixed for the window (drawn from its id).
fn lean(window: WindowId) -> (f64, f64) {
    // SplitMix64: small, well mixed and stable across runs.
    let mut z = window.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let unit = |bits: u64| (bits & 0xffff) as f64 / f64::from(0xffff_u32) * 2.0 - 1.0;
    (unit(z), unit(z >> 16))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(count: u64) -> Vec<WindowId> {
        (1..=count).map(WindowId).collect()
    }

    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        w: 1366,
        h: 768,
    };

    #[test]
    fn the_frame_leaves_a_margin_to_click_back_to_the_ring() {
        let frame = frame(SCREEN);
        assert_eq!(frame, Rect::new(24, 24, 1318, 720));
        assert!(!frame.contains(Point::new(5, 5)), "the corner is free");
    }

    #[test]
    fn windows_sit_on_a_loose_ring_inside_the_screen() {
        let order = ids(6);
        let placed = arrange(&order, None, SCREEN, &Orbit::default());
        assert_eq!(placed.len(), 6);
        let centre = (683.0, 384.0);
        let mut distances = Vec::new();
        for (id, rect) in &placed {
            assert!(
                rect.x >= 0 && rect.y >= 0 && rect.right() <= 1366 && rect.bottom() <= 768,
                "{id} leaves the screen: {rect:?}"
            );
            // Same shape as the frame, smaller.
            let ratio = f64::from(rect.w) / f64::from(rect.h);
            assert!((ratio - 1318.0 / 720.0).abs() < 0.05, "{rect:?}");
            assert!(rect.w < 1318 / 2);
            let (cx, cy) = (
                f64::from(rect.x + rect.w / 2) - centre.0,
                f64::from(rect.y + rect.h / 2) - centre.1,
            );
            distances.push((cx / 683.0).hypot(cy / 384.0));
        }
        // Around the middle, not on it, and not all at the same distance.
        assert!(distances.iter().all(|d| *d > 0.3), "{distances:?}");
        let spread = distances.iter().cloned().fold(0.0, f64::max)
            - distances.iter().cloned().fold(f64::MAX, f64::min);
        assert!(
            spread > 0.01,
            "the ring is not perfectly round: {distances:?}"
        );
    }

    #[test]
    fn a_lone_window_sits_in_the_middle() {
        let placed = arrange(&ids(1), None, SCREEN, &Orbit::default());
        let rect = placed[0].1;
        assert!((rect.x + rect.w / 2 - 683).abs() <= 1);
        assert!((rect.y + rect.h / 2 - 384).abs() <= 1);
    }

    #[test]
    fn the_focused_window_is_drawn_a_little_bigger() {
        let order = ids(4);
        let plain = arrange(&order, None, SCREEN, &Orbit::default());
        let focused = arrange(&order, Some(WindowId(2)), SCREEN, &Orbit::default());
        assert!(focused[1].1.w > plain[1].1.w);
        assert_eq!(focused[0].1, plain[0].1);
    }

    #[test]
    fn focus_mode_fills_the_frame_and_sends_the_rest_away() {
        let order = ids(4);
        let mut orbit = Orbit::default();
        orbit.set_focus(true);
        let placed = arrange(&order, Some(WindowId(3)), SCREEN, &orbit);
        for (id, rect) in placed {
            if id == WindowId(3) {
                assert_eq!(rect, frame(SCREEN));
            } else {
                assert!(!visible(rect), "{id} is still visible: {rect:?}");
            }
        }
        // Without a focused window, focus mode shows the ring.
        let ring = arrange(&order, None, SCREEN, &orbit);
        assert!(ring.iter().all(|(_, rect)| visible(*rect)));
    }

    #[test]
    fn a_bigger_window_shrinks_the_others_and_pushes_them_out() {
        let order = ids(5);
        let mut orbit = Orbit::default();
        let before = arrange(&order, None, SCREEN, &orbit);
        assert!(orbit.grow(WindowId(1), 2.0));
        let after = arrange(&order, None, SCREEN, &orbit);
        assert!(after[0].1.w > before[0].1.w, "the grown one is bigger");
        for index in 1..5 {
            assert!(after[index].1.w < before[index].1.w, "the others shrink");
        }
        // Back to its size.
        assert!(orbit.grow(WindowId(1), 0.5));
        assert_eq!(orbit.weight(WindowId(1)), 1.0);
        assert!(!orbit.grow(WindowId(1), 0.0));
        // Bounded.
        orbit.grow(WindowId(2), 100.0);
        assert_eq!(orbit.weight(WindowId(2)), WEIGHT_MAX);
    }

    #[test]
    fn dropping_a_window_on_another_trades_their_seats() {
        let order = ids(4);
        let mut orbit = Orbit::default();
        let before = arrange(&order, None, SCREEN, &orbit);
        assert!(orbit.drag(WindowId(1), (40, 10)));
        let dragged = arrange(&order, None, SCREEN, &orbit);
        assert_eq!(dragged[0].1.x, before[0].1.x + 40);
        assert!(orbit.drop_on(WindowId(1), WindowId(3), &order));
        let after = arrange(&order, None, SCREEN, &orbit);
        // Each now sits where the other was (the lean is per window, so the
        // seat, not the exact pixel, moves): window 1 is in the lower half.
        let middle = |rect: Rect| rect.y + rect.h / 2;
        assert!(middle(before[0].1) < 384 && middle(after[0].1) > 384);
        assert!(middle(before[2].1) > 384 && middle(after[2].1) < 384);
        assert_eq!(orbit.offset(WindowId(1)), (0, 0), "back on the ring");
        assert!(!orbit.drop_on(WindowId(2), WindowId(2), &order));
    }

    #[test]
    fn the_ring_turns_only_when_spinning_and_not_covered() {
        let mut orbit = Orbit::default();
        assert!(!orbit.advance(1.0), "still");
        orbit.set_mode(OrbitMode::Still.next());
        assert!(orbit.advance(0.05));
        assert!(orbit.phase() > 0.0);
        let order = ids(3);
        let turned = arrange(&order, None, SCREEN, &orbit);
        assert_ne!(turned, arrange(&order, None, SCREEN, &Orbit::default()));
        orbit.set_focus(true);
        assert!(!orbit.advance(0.05), "focus mode covers it");
        // A long pause moves it no further than a tenth of a second.
        orbit.set_focus(false);
        let before = orbit.phase();
        orbit.advance(30.0);
        assert!(orbit.phase() - before <= 0.1 * SPIN_SPEED + 1e-12);
    }

    #[test]
    fn hits_and_drops_use_the_drawn_rectangles_top_first() {
        let stack = [
            (WindowId(1), Rect::new(100, 100, 200, 100)),
            (WindowId(2), Rect::new(150, 120, 200, 100)),
            (WindowId(3), Rect::new(500, 500, 0, 0)),
        ];
        assert_eq!(window_at(&stack, Point::new(160, 130)), Some(WindowId(1)));
        assert_eq!(window_at(&stack, Point::new(340, 210)), Some(WindowId(2)));
        assert_eq!(window_at(&stack, Point::new(500, 500)), None, "hidden");
        assert_eq!(drop_target(&stack, WindowId(1)), Some(WindowId(2)));
        assert_eq!(drop_target(&stack, WindowId(2)), Some(WindowId(1)));
        assert_eq!(drop_target(&stack, WindowId(3)), None, "nothing under it");
    }

    #[test]
    fn closed_windows_are_forgotten() {
        let mut orbit = Orbit::default();
        orbit.grow(WindowId(1), 2.0);
        orbit.drag(WindowId(1), (5, 5));
        orbit.drop_on(WindowId(1), WindowId(2), &ids(2));
        orbit.forget(WindowId(1));
        assert_eq!(orbit.weight(WindowId(1)), 1.0);
        assert_eq!(orbit.offset(WindowId(1)), (0, 0));
        assert_eq!(orbit.seating(&[WindowId(2)]), vec![WindowId(2)]);
    }
}

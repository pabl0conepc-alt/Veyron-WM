//! Where a new window opens on the infinite canvas (a workspace whose layout
//! is [`crate::tiling::LayoutKind::Floating`]).
//!
//! The window is centred on the pointer. When that spot is taken it opens
//! right next to a window already there, on the free side closest to the
//! pointer, so windows never land on top of each other by accident.

use crate::geometry::Rect;

/// `desired` if it overlaps none of `others`; otherwise the free spot,
/// `gap` pixels beside one of `others` (right, left, below or above, aligned
/// with its top or left edge), whose centre is closest to `desired`'s.
/// Distances count in window widths and heights, so the side the pointer
/// leans towards wins even for wide windows.
pub fn place_beside(desired: Rect, others: &[Rect], gap: i32) -> Rect {
    let free = |rect: &Rect| {
        others
            .iter()
            .all(|other| rect.intersection(*other).is_none())
    };
    if free(&desired) {
        return desired;
    }
    let gap = gap.max(0);
    let (w, h) = (desired.w, desired.h);
    let center = |rect: &Rect| {
        (
            i64::from(rect.x) * 2 + i64::from(rect.w),
            i64::from(rect.y) * 2 + i64::from(rect.h),
        )
    };
    let target = center(&desired);
    others
        .iter()
        .flat_map(|other| {
            [
                Rect::new(other.right() + gap, other.y, w, h),
                Rect::new(other.x - gap - w, other.y, w, h),
                Rect::new(other.x, other.bottom() + gap, w, h),
                Rect::new(other.x, other.y - gap - h, w, h),
            ]
        })
        .filter(free)
        .min_by(|a, b| {
            let distance = |rect: &Rect| {
                let (x, y) = center(rect);
                let dx = (x - target.0) as f64 / f64::from(w.max(1));
                let dy = (y - target.1) as f64 / f64::from(h.max(1));
                dx * dx + dy * dy
            };
            distance(a).total_cmp(&distance(b))
        })
        .unwrap_or(desired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_spot_keeps_the_window_on_the_pointer() {
        let desired = Rect::new(100, 100, 400, 300);
        let others = [Rect::new(1000, 1000, 200, 200)];
        assert_eq!(place_beside(desired, &others, 8), desired);
        assert_eq!(place_beside(desired, &[], 8), desired);
    }

    #[test]
    fn a_taken_spot_puts_the_window_right_beside_on_the_nearest_side() {
        let existing = Rect::new(0, 0, 400, 300);
        // Pointer a little right of the existing window's centre.
        let desired = Rect::new(60, 0, 400, 300);
        let placed = place_beside(desired, &[existing], 8);
        assert_eq!(placed, Rect::new(408, 0, 400, 300), "glued to the right");

        let desired = Rect::new(0, -40, 400, 300);
        let placed = place_beside(desired, &[existing], 8);
        assert_eq!(placed, Rect::new(0, -308, 400, 300), "glued above");
    }

    #[test]
    fn crowded_neighbourhoods_find_the_closest_free_side() {
        let middle = Rect::new(0, 0, 400, 300);
        let right = Rect::new(408, 0, 400, 300);
        let desired = Rect::new(100, 0, 400, 300);
        let placed = place_beside(desired, &[middle, right], 8);
        assert!(placed.intersection(middle).is_none());
        assert!(placed.intersection(right).is_none());
        // Right of `middle` is taken; below it is the nearest free side.
        assert_eq!(placed, Rect::new(0, 308, 400, 300));
    }
}

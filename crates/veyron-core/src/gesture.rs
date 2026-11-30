//! Touchpad swipe gestures turned into actions.
//!
//! The compositor feeds libinput swipe events in; a swipe that travels far
//! enough becomes one action when the fingers lift. Content follows the
//! fingers, as on niri and macOS: swiping left reveals what is on the right.
//!
//! - three fingers, horizontally: focus the neighbouring column;
//! - three fingers, vertically: the workspace above or below;
//! - four fingers, any direction: walk the 2D workspace grid.
//!
//! Swipes with other finger counts are not claimed and go to the client.

use crate::action::{Action, Direction};

/// Travel, in touchpad logical pixels, before a swipe counts.
pub const SWIPE_THRESHOLD: f64 = 100.0;

/// Accumulates one swipe from begin to end.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SwipeTracker {
    /// Fingers of the swipe in progress; `None` when the compositor does not
    /// own the current swipe.
    fingers: Option<u32>,
    dx: f64,
    dy: f64,
}

impl SwipeTracker {
    /// Start a swipe. Returns whether the compositor claims it (three or four
    /// fingers); an unclaimed swipe belongs to the client under the pointer.
    pub fn begin(&mut self, fingers: u32) -> bool {
        *self = Self::default();
        if matches!(fingers, 3 | 4) {
            self.fingers = Some(fingers);
            true
        } else {
            false
        }
    }

    /// Whether a claimed swipe is in progress.
    pub fn active(&self) -> bool {
        self.fingers.is_some()
    }

    /// Add finger travel. Ignored when no swipe is claimed.
    pub fn update(&mut self, dx: f64, dy: f64) {
        if self.fingers.is_some() && dx.is_finite() && dy.is_finite() {
            self.dx += dx;
            self.dy += dy;
        }
    }

    /// Finish the swipe: the action it stands for, if it went far enough
    /// and was not cancelled.
    pub fn end(&mut self, cancelled: bool) -> Option<Action> {
        let fingers = self.fingers.take()?;
        let (dx, dy) = (self.dx, self.dy);
        *self = Self::default();
        if cancelled || dx.abs().max(dy.abs()) < SWIPE_THRESHOLD {
            return None;
        }
        // Content follows the fingers: the view moves the other way.
        let direction = if dx.abs() >= dy.abs() {
            if dx < 0.0 {
                Direction::Right
            } else {
                Direction::Left
            }
        } else if dy < 0.0 {
            Direction::Down
        } else {
            Direction::Up
        };
        Some(match (fingers, direction) {
            (3, Direction::Left | Direction::Right) => Action::Focus { direction },
            _ => Action::WorkspaceNavigate { direction },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swipe(fingers: u32, steps: &[(f64, f64)], cancelled: bool) -> Option<Action> {
        let mut tracker = SwipeTracker::default();
        if !tracker.begin(fingers) {
            return None;
        }
        for (dx, dy) in steps {
            tracker.update(*dx, *dy);
        }
        tracker.end(cancelled)
    }

    #[test]
    fn three_finger_swipes_move_between_columns_and_workspaces() {
        assert_eq!(
            swipe(3, &[(-60.0, 5.0), (-70.0, 3.0)], false),
            Some(Action::Focus {
                direction: Direction::Right
            }),
            "swiping left reveals the column on the right"
        );
        assert_eq!(
            swipe(3, &[(150.0, 0.0)], false),
            Some(Action::Focus {
                direction: Direction::Left
            })
        );
        assert_eq!(
            swipe(3, &[(10.0, -140.0)], false),
            Some(Action::WorkspaceNavigate {
                direction: Direction::Down
            }),
            "swiping up brings the workspace below"
        );
    }

    #[test]
    fn four_finger_swipes_walk_the_grid() {
        assert_eq!(
            swipe(4, &[(-200.0, 0.0)], false),
            Some(Action::WorkspaceNavigate {
                direction: Direction::Right
            })
        );
        assert_eq!(
            swipe(4, &[(0.0, 200.0)], false),
            Some(Action::WorkspaceNavigate {
                direction: Direction::Up
            })
        );
    }

    #[test]
    fn short_cancelled_and_unclaimed_swipes_do_nothing() {
        assert_eq!(swipe(3, &[(-40.0, 0.0), (-40.0, 0.0)], false), None);
        assert_eq!(swipe(4, &[(-300.0, 0.0)], true), None);
        let mut tracker = SwipeTracker::default();
        assert!(!tracker.begin(2), "two fingers scroll the client");
        tracker.update(-500.0, 0.0);
        assert!(!tracker.active());
        assert_eq!(tracker.end(false), None);
    }
}

//! The camera over the windows, as on driftwm: zoom and pan.
//!
//! A window point `c` is drawn at `zoom * c + offset` on screen. Zooming at a
//! screen point keeps the window point under it in place, so the wheel zooms
//! "into" whatever is under the mouse; panning moves the offset.

/// Zoom range: far enough out to see a long row of columns, in for detail.
pub const ZOOM_MIN: f64 = 0.2;
pub const ZOOM_MAX: f64 = 3.0;
/// Factor of one zoom step (one wheel notch, one key press).
pub const ZOOM_STEP: f64 = 1.15;

/// Zoom and pan of the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    zoom: f64,
    offset: (f64, f64),
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: (0.0, 0.0),
        }
    }
}

impl Camera {
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Screen position of the window origin.
    pub fn offset(&self) -> (f64, f64) {
        self.offset
    }

    /// Whether the view differs from the plain one.
    pub fn is_moved(&self) -> bool {
        *self != Self::default()
    }

    /// The window (canvas) point drawn at screen point `(x, y)`.
    pub fn to_canvas(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x - self.offset.0) / self.zoom,
            (y - self.offset.1) / self.zoom,
        )
    }

    /// The screen point where window point `(x, y)` is drawn.
    pub fn to_screen(&self, x: f64, y: f64) -> (f64, f64) {
        (x * self.zoom + self.offset.0, y * self.zoom + self.offset.1)
    }

    /// Zoom to `zoom` (clamped, and snapped to 1.0 when within 2%) keeping
    /// the window point under screen point `(x, y)` in place. Returns whether
    /// anything changed.
    pub fn zoom_at(&mut self, zoom: f64, x: f64, y: f64) -> bool {
        if !zoom.is_finite() {
            return false;
        }
        let mut zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        if (zoom - 1.0).abs() < 0.02 {
            zoom = 1.0;
        }
        if zoom == self.zoom {
            return false;
        }
        let (cx, cy) = self.to_canvas(x, y);
        self.zoom = zoom;
        self.offset = (x - cx * zoom, y - cy * zoom);
        true
    }

    /// Move the view by a screen distance. Returns whether it moved.
    pub fn pan(&mut self, dx: f64, dy: f64) -> bool {
        if !(dx.is_finite() && dy.is_finite()) || (dx == 0.0 && dy == 0.0) {
            return false;
        }
        self.offset.0 += dx;
        self.offset.1 += dy;
        true
    }

    /// Back to the plain view. Returns whether anything changed.
    pub fn reset(&mut self) -> bool {
        let moved = self.is_moved();
        *self = Self::default();
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn the_point_under_the_mouse_stays_put_while_zooming() {
        let mut camera = Camera::default();
        let mouse = (300.0, 200.0);
        let under = camera.to_canvas(mouse.0, mouse.1);
        assert!(camera.zoom_at(0.5, mouse.0, mouse.1));
        assert!(close(camera.to_screen(under.0, under.1), mouse));

        // Zooming again elsewhere keeps that new point fixed instead.
        let mouse = (900.0, 650.0);
        let under = camera.to_canvas(mouse.0, mouse.1);
        assert!(camera.zoom_at(camera.zoom() * ZOOM_STEP, mouse.0, mouse.1));
        assert!(close(camera.to_screen(under.0, under.1), mouse));
        assert!(close(camera.to_canvas(mouse.0, mouse.1), under));
    }

    #[test]
    fn zoom_is_clamped_and_snaps_back_to_one() {
        let mut camera = Camera::default();
        camera.zoom_at(0.001, 0.0, 0.0);
        assert_eq!(camera.zoom(), ZOOM_MIN);
        camera.zoom_at(1e9, 0.0, 0.0);
        assert_eq!(camera.zoom(), ZOOM_MAX);
        camera.zoom_at(1.01, 0.0, 0.0);
        assert_eq!(camera.zoom(), 1.0);
        assert!(!camera.zoom_at(f64::NAN, 0.0, 0.0));
    }

    #[test]
    fn panning_moves_the_view_and_reset_restores_it() {
        let mut camera = Camera::default();
        assert!(!camera.is_moved());
        assert!(camera.pan(40.0, -10.0));
        assert!(camera.is_moved());
        assert!(close(camera.to_canvas(40.0, -10.0), (0.0, 0.0)));
        assert!(!camera.pan(0.0, 0.0));
        assert!(camera.reset());
        assert!(!camera.is_moved());
        assert!(!camera.reset());
    }
}

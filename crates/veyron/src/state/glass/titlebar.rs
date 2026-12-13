//! The glass shell's title bars: a bar over each window with its title and
//! three round buttons on the left (close, minimize, maximize).
//!
//! The compositor keeps the bar's height out of the window's rectangle: the
//! client is placed and sized below it. Each bar is drawn once on the CPU and
//! drawn again only when its width, title, focus or hover changes.

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

use super::super::menu::{buffer_from, empty_buffer, Colors};
use super::super::orb::fill_in;
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// Height of a title bar, above the window.
pub const HEIGHT: i32 = 32;
/// Centre of the first button from the bar's left edge.
const FIRST: f32 = 20.0;
/// Distance between the buttons' centres.
const PITCH: f32 = 20.0;
const RADIUS: f32 = 6.5;

/// A title bar button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Close,
    Minimize,
    Maximize,
}

/// A line of a button's symbol, from one point to another (from its centre).
type Stroke = ((f32, f32), (f32, f32));

const BUTTONS: [Button; 3] = [Button::Close, Button::Minimize, Button::Maximize];

/// The button at (`x`, `y`), measured from the bar's top-left corner.
pub fn button_at(x: f64, y: f64) -> Option<Button> {
    let cy = f64::from(HEIGHT) / 2.0;
    BUTTONS.iter().enumerate().find_map(|(index, button)| {
        let cx = f64::from(FIRST + index as f32 * PITCH);
        let reach = f64::from(RADIUS) + 3.0;
        ((x - cx).powi(2) + (y - cy).powi(2) <= reach * reach).then_some(*button)
    })
}

/// Whether (`x`, `y`) lies over the buttons (they show their symbols then).
pub fn over_buttons(x: f64, y: f64) -> bool {
    let reach = f64::from(RADIUS) + 4.0;
    x >= f64::from(FIRST) - reach
        && x <= f64::from(FIRST + 2.0 * PITCH) + reach
        && (y - f64::from(HEIGHT) / 2.0).abs() <= reach
}

/// What a bar shows; it is drawn again only when this changes.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    width: i32,
    radius: i32,
    title: String,
    focused: bool,
    hover: bool,
    colors: [[u8; 4]; 3],
}

/// One window's bar.
#[derive(Debug)]
pub struct Bar {
    look: Option<Look>,
    buffer: MemoryRenderBuffer,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            look: None,
            buffer: empty_buffer(),
        }
    }
}

fn key(color: [f32; 4]) -> [u8; 4] {
    color.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

impl Bar {
    /// The bar's picture: `width` wide and `HEIGHT + radius` tall, so its
    /// lower part fills in behind the window's rounded top corners.
    pub fn buffer(
        &mut self,
        width: i32,
        radius: i32,
        title: &str,
        focused: bool,
        hover: bool,
        colors: &Colors,
    ) -> &MemoryRenderBuffer {
        let (width, radius) = (width.max(1), radius.max(0));
        let keys = [key(colors.background), key(colors.text), key(colors.track)];
        // Asked for every frame: compare in place, allocate only on a change.
        let same = self.look.as_ref().is_some_and(|look| {
            look.width == width
                && look.radius == radius
                && look.title == title
                && look.focused == focused
                && look.hover == hover
                && look.colors == keys
        });
        if !same {
            let look = Look {
                width,
                radius,
                title: title.to_string(),
                focused,
                hover,
                colors: keys,
            };
            self.buffer = buffer_from(&draw(&look, colors));
            self.look = Some(look);
        }
        &self.buffer
    }
}

fn draw(look: &Look, colors: &Colors) -> Canvas {
    let (width, radius) = (look.width, look.radius);
    let height = HEIGHT + radius;
    let mut canvas = Canvas::new(width, height);
    let (w, h, r) = (width as f32, height as f32, radius as f32);

    // The bar: the window's surface colour, a touch darker when unfocused.
    let mut background = colors.background;
    background[3] = 1.0;
    if !look.focused {
        background = mix(background, colors.track, 0.35);
    }
    fill_in(&mut canvas, (0.0, 0.0, w, h), background, |px, py| {
        // Rounded at the top only: the bottom runs on under the window.
        0.5 - rounded_rect(px, py, 0.0, 0.0, w, h + r * 2.0, r)
    });
    // A hairline between the bar and the window.
    let mut line = colors.text;
    line[3] = 0.08;
    fill_in(
        &mut canvas,
        (0.0, HEIGHT as f32 - 1.0, w, HEIGHT as f32),
        line,
        |_, _| 1.0,
    );

    // The buttons: their colours while the window is focused or the pointer
    // is over them, grey otherwise.
    let cy = HEIGHT as f32 / 2.0;
    for (index, button) in BUTTONS.iter().enumerate() {
        let cx = FIRST + index as f32 * PITCH;
        let lit = look.focused || look.hover;
        let color = if lit {
            match button {
                Button::Close => [1.0, 0.37, 0.34, 1.0],
                Button::Minimize => [1.0, 0.74, 0.18, 1.0],
                Button::Maximize => [0.16, 0.78, 0.25, 1.0],
            }
        } else {
            let mut grey = colors.text;
            grey[3] = 0.22;
            grey
        };
        let bounds = (
            cx - RADIUS - 1.0,
            cy - RADIUS - 1.0,
            cx + RADIUS + 1.0,
            cy + RADIUS + 1.0,
        );
        fill_in(&mut canvas, bounds, color, |px, py| {
            RADIUS + 0.5 - ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
        });
        if look.hover {
            let ink = [0.0, 0.0, 0.0, 0.55];
            let s = 3.0;
            let segments: &[Stroke] = match button {
                Button::Close => &[((-s, -s), (s, s)), ((-s, s), (s, -s))],
                Button::Minimize => &[((-s - 0.5, 0.0), (s + 0.5, 0.0))],
                Button::Maximize => &[
                    ((-s - 0.5, 0.0), (s + 0.5, 0.0)),
                    ((0.0, -s - 0.5), (0.0, s + 0.5)),
                ],
            };
            for &((ax, ay), (bx, by)) in segments {
                let (ax, ay, bx, by) = (cx + ax, cy + ay, cx + bx, cy + by);
                fill_in(&mut canvas, bounds, ink, |px, py| {
                    0.5 + 0.7 - segment(px, py, ax, ay, bx, by)
                });
            }
        }
    }

    // The title, centred over the whole bar and kept clear of the buttons.
    if let Some(font) = font() {
        let face = font.label();
        let room = width - 2 * (FIRST + 2.0 * PITCH + RADIUS + 14.0) as i32;
        if room > 24 && !look.title.is_empty() {
            let text = ellipsize(face, &look.title, room);
            let x = (width - face.measure(&text)) / 2;
            let baseline = (HEIGHT - face.line_height) / 2 + face.ascent;
            let mut ink = colors.text;
            if !look.focused {
                ink[3] *= 0.55;
            }
            canvas.text(face, &text, x, baseline, ink, font.coverage);
        }
    }
    canvas
}

/// Distance from (`px`, `py`) to the segment from a to b.
fn segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}

fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_sit_left_to_right_close_minimize_maximize() {
        let y = f64::from(HEIGHT) / 2.0;
        assert_eq!(button_at(f64::from(FIRST), y), Some(Button::Close));
        assert_eq!(
            button_at(f64::from(FIRST + PITCH), y),
            Some(Button::Minimize)
        );
        assert_eq!(
            button_at(f64::from(FIRST + 2.0 * PITCH), y),
            Some(Button::Maximize)
        );
        assert_eq!(button_at(200.0, y), None);
        assert!(over_buttons(f64::from(FIRST + PITCH), y));
        assert!(!over_buttons(200.0, y));
    }

    #[test]
    fn a_bar_is_drawn_again_only_when_it_changes() {
        let colors = Colors::from_palette(None);
        let mut bar = Bar::default();
        bar.buffer(400, 12, "Files", true, false, &colors);
        let first = bar.look.clone();
        bar.buffer(400, 12, "Files", true, false, &colors);
        assert_eq!(bar.look, first);
        bar.buffer(400, 12, "Files", false, false, &colors);
        assert_ne!(bar.look, first);
        assert_eq!(
            draw(first.as_ref().expect("drawn"), &colors).height,
            HEIGHT + 12
        );
    }
}

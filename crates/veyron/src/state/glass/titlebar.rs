//! The glass shell's title bars: a bar over each window with its title and
//! three round buttons on the left (close, minimize, maximize). In the
//! Fluent shell the buttons are wide squares at the right end instead
//! (minimize, maximize, close), and close turns red under the pointer.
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

/// Width of a Fluent button.
const WIDE: f32 = 46.0;
const FLUENT: [Button; 3] = [Button::Minimize, Button::Maximize, Button::Close];

/// The button at (`x`, `y`), measured from the top-left corner of a bar
/// `width` pixels wide.
pub fn button_at(x: f64, y: f64, width: f64, fluent: bool) -> Option<Button> {
    if fluent {
        if !(0.0..f64::from(HEIGHT)).contains(&y) {
            return None;
        }
        let from_right = width - x;
        if !(0.0..3.0 * f64::from(WIDE)).contains(&from_right) {
            return None;
        }
        let index = 2 - (from_right / f64::from(WIDE)) as usize;
        return FLUENT.get(index).copied();
    }
    let cy = f64::from(HEIGHT) / 2.0;
    BUTTONS.iter().enumerate().find_map(|(index, button)| {
        let cx = f64::from(FIRST + index as f32 * PITCH);
        let reach = f64::from(RADIUS) + 3.0;
        ((x - cx).powi(2) + (y - cy).powi(2) <= reach * reach).then_some(*button)
    })
}

/// Whether (`x`, `y`) lies over the round buttons (they show their symbols
/// then).
fn over_round_buttons(x: f64, y: f64) -> bool {
    let reach = f64::from(RADIUS) + 4.0;
    x >= f64::from(FIRST) - reach
        && x <= f64::from(FIRST + 2.0 * PITCH) + reach
        && (y - f64::from(HEIGHT) / 2.0).abs() <= reach
}

/// What the pointer at (`x`, `y`) lights on a bar: the button under it.
/// Over the round buttons' row, any of them lights all three.
pub fn hovered(x: f64, y: f64, width: f64, fluent: bool) -> Option<Button> {
    match button_at(x, y, width, fluent) {
        Some(button) => Some(button),
        None if !fluent && over_round_buttons(x, y) => Some(Button::Minimize),
        None => None,
    }
}

/// What a bar shows; it is drawn again only when this changes.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    width: i32,
    radius: i32,
    title: String,
    focused: bool,
    hover: Option<Button>,
    fluent: bool,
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
    #[allow(clippy::too_many_arguments)]
    pub fn buffer(
        &mut self,
        width: i32,
        radius: i32,
        title: &str,
        focused: bool,
        hover: Option<Button>,
        fluent: bool,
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
                && look.fluent == fluent
                && look.colors == keys
        });
        if !same {
            let look = Look {
                width,
                radius,
                title: title.to_string(),
                focused,
                hover,
                fluent,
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

    if look.fluent {
        fluent_buttons(&mut canvas, look, colors);
        title_text(
            &mut canvas,
            look,
            colors,
            16,
            width - 3 * WIDE as i32 - 16,
            false,
        );
        return canvas;
    }

    // The buttons: their colours while the window is focused or the pointer
    // is over them, grey otherwise.
    let cy = HEIGHT as f32 / 2.0;
    for (index, button) in BUTTONS.iter().enumerate() {
        let cx = FIRST + index as f32 * PITCH;
        let lit = look.focused || look.hover.is_some();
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
        if look.hover.is_some() {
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
    let clear = (FIRST + 2.0 * PITCH + RADIUS + 14.0) as i32;
    title_text(&mut canvas, look, colors, clear, width - clear, true);
    canvas
}

/// The window's title between `left` and `right`: centred over the whole
/// bar (`centred`) or from the left.
fn title_text(
    canvas: &mut Canvas,
    look: &Look,
    colors: &Colors,
    left: i32,
    right: i32,
    centred: bool,
) {
    let Some(font) = font() else {
        return;
    };
    let face = font.label();
    let room = if centred {
        look.width - 2 * left
    } else {
        right - left
    };
    if room <= 24 || look.title.is_empty() {
        return;
    }
    let text = ellipsize(face, &look.title, room);
    let x = if centred {
        (look.width - face.measure(&text)) / 2
    } else {
        left
    };
    let baseline = (HEIGHT - face.line_height) / 2 + face.ascent;
    let mut ink = colors.text;
    if !look.focused {
        ink[3] *= 0.55;
    }
    canvas.text(face, &text, x, baseline, ink, font.coverage);
}

/// Fluent's buttons: wide squares at the right end with thin symbols; the
/// one under the pointer lit, close in red.
fn fluent_buttons(canvas: &mut Canvas, look: &Look, colors: &Colors) {
    let width = look.width as f32;
    let h = HEIGHT as f32;
    let mut ink = colors.text;
    if !look.focused {
        ink[3] *= 0.55;
    }
    for (index, button) in FLUENT.iter().enumerate() {
        let x0 = width - (3 - index) as f32 * WIDE;
        let lit = look.hover == Some(*button);
        let mut symbol = ink;
        if lit {
            let fill = if *button == Button::Close {
                symbol = [1.0, 1.0, 1.0, 1.0];
                [0.77, 0.17, 0.11, 1.0]
            } else {
                let mut hover = colors.text;
                hover[3] = 0.09;
                hover
            };
            // The last button follows the bar's rounded top-right corner.
            let r = look.radius as f32;
            fill_in(canvas, (x0, 0.0, x0 + WIDE, h), fill, |px, py| {
                if *button == Button::Close {
                    0.5 - rounded_rect(px, py, x0 - r * 2.0, 0.0, width, h + r * 2.0, r)
                } else {
                    1.0
                }
            });
        }
        let (cx, cy) = (x0 + WIDE / 2.0, h / 2.0);
        let s = 5.0;
        let segments: &[Stroke] = match button {
            Button::Close => &[((-s, -s), (s, s)), ((-s, s), (s, -s))],
            Button::Minimize => &[((-s, 0.0), (s, 0.0))],
            Button::Maximize => &[
                ((-s, -s), (s, -s)),
                ((s, -s), (s, s)),
                ((s, s), (-s, s)),
                ((-s, s), (-s, -s)),
            ],
        };
        for &((ax, ay), (bx, by)) in segments {
            let (ax, ay, bx, by) = (cx + ax, cy + ay, cx + bx, cy + by);
            fill_in(
                canvas,
                (cx - 8.0, cy - 8.0, cx + 8.0, cy + 8.0),
                symbol,
                |px, py| 0.5 + 0.5 - segment(px, py, ax, ay, bx, by),
            );
        }
    }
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
        let at = |x: f32| button_at(f64::from(x), y, 400.0, false);
        assert_eq!(at(FIRST), Some(Button::Close));
        assert_eq!(at(FIRST + PITCH), Some(Button::Minimize));
        assert_eq!(at(FIRST + 2.0 * PITCH), Some(Button::Maximize));
        assert_eq!(at(200.0), None);
        assert!(hovered(f64::from(FIRST + PITCH), y, 400.0, false).is_some());
        assert!(hovered(200.0, y, 400.0, false).is_none());
    }

    #[test]
    fn fluent_puts_minimize_maximize_close_at_the_right_end() {
        let y = f64::from(HEIGHT) / 2.0;
        let at = |x: f64| button_at(x, y, 400.0, true);
        assert_eq!(at(399.0), Some(Button::Close));
        assert_eq!(at(400.0 - 46.0 - 1.0), Some(Button::Maximize));
        assert_eq!(at(400.0 - 92.0 - 1.0), Some(Button::Minimize));
        assert_eq!(at(400.0 - 138.0 - 1.0), None);
        assert_eq!(at(20.0), None, "nothing at the left end");
        assert_eq!(hovered(399.0, y, 400.0, true), Some(Button::Close));
    }

    #[test]
    fn a_bar_is_drawn_again_only_when_it_changes() {
        let colors = Colors::from_palette(None);
        let mut bar = Bar::default();
        bar.buffer(400, 12, "Files", true, None, false, &colors);
        let first = bar.look.clone();
        bar.buffer(400, 12, "Files", true, None, false, &colors);
        assert_eq!(bar.look, first);
        bar.buffer(400, 12, "Files", false, None, false, &colors);
        assert_ne!(bar.look, first);
        bar.buffer(400, 12, "Files", false, None, true, &colors);
        assert_ne!(bar.look, first);
        assert_eq!(
            draw(first.as_ref().expect("drawn"), &colors).height,
            HEIGHT + 12
        );
    }

    #[test]
    fn fluent_close_turns_red_under_the_pointer() {
        let colors = Colors::from_palette(None);
        let look = Look {
            width: 400,
            radius: 0,
            title: "Files".into(),
            focused: true,
            hover: Some(Button::Close),
            fluent: true,
            colors: [[0; 4]; 3],
        };
        let canvas = draw(&look, &colors);
        let index = ((4 * canvas.width + 360) * 4) as usize;
        let red = canvas.pixels[index + 2];
        let blue = canvas.pixels[index];
        assert!(red > 150 && blue < 60, "red close button: r {red} b {blue}");
    }
}

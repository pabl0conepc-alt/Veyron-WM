//! Components every shell draws with: surfaces with shadows, buttons,
//! switches, sliders, search fields, badges and the taskbar's pill. Each is
//! a plain function over a [`Canvas`], given its rectangle, its state and
//! the [`Ink`]; animation is the caller's (pass the spring's value).

use super::tokens::{mix, radius, size, with_alpha, Elevation, Ink};
use super::{ellipsize, rounded_rect, Canvas, Face, Font};

/// A rectangle in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn right(&self) -> f32 {
        self.x + self.w
    }

    pub(crate) fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Shrunk by `by` on every side.
    pub(crate) fn inset(&self, by: f32) -> Self {
        Self::new(
            self.x + by,
            self.y + by,
            (self.w - 2.0 * by).max(0.0),
            (self.h - 2.0 * by).max(0.0),
        )
    }
}

/// What the pointer and keyboard are doing to a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Interaction {
    pub(crate) hover: bool,
    pub(crate) pressed: bool,
    pub(crate) disabled: bool,
    pub(crate) focused: bool,
}

impl Interaction {
    pub(crate) const HOVER: Self = Self {
        hover: true,
        pressed: false,
        disabled: false,
        focused: false,
    };
}

/// Fill the rounded rectangle `rect` with `color`, anti-aliased. Only the
/// pixels under it are visited.
pub(crate) fn fill_rounded(canvas: &mut Canvas, rect: Rect, radius: f32, color: [f32; 4]) {
    if color[3] <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let radius = radius.min(rect.w / 2.0).min(rect.h / 2.0);
    let (x0, y0) = (rect.x.floor() as i32, rect.y.floor() as i32);
    let (x1, y1) = (rect.right().ceil() as i32, rect.bottom().ceil() as i32);
    for y in y0.max(0)..y1.min(canvas.height) {
        for x in x0.max(0)..x1.min(canvas.width) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let distance =
                rounded_rect(px, py, rect.x, rect.y, rect.right(), rect.bottom(), radius);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A `width`-pixel line along the inside of the rounded rectangle.
pub(crate) fn stroke_rounded(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    width: f32,
    color: [f32; 4],
) {
    if color[3] <= 0.0 || width <= 0.0 {
        return;
    }
    let radius = radius.min(rect.w / 2.0).min(rect.h / 2.0);
    let (x0, y0) = (rect.x.floor() as i32, rect.y.floor() as i32);
    let (x1, y1) = (rect.right().ceil() as i32, rect.bottom().ceil() as i32);
    for y in y0.max(0)..y1.min(canvas.height) {
        for x in x0.max(0)..x1.min(canvas.width) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let distance =
                rounded_rect(px, py, rect.x, rect.y, rect.right(), rect.bottom(), radius);
            // Inside the shape and less than `width` from its edge.
            let outer = (0.5 - distance).clamp(0.0, 1.0);
            let inner = (0.5 - (distance + width)).clamp(0.0, 1.0);
            let coverage = outer - inner;
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// The soft shadow under a surface at `rect`, for its elevation. Draw it
/// before the surface; the canvas needs the shadow's reach of margin.
pub(crate) fn shadow(
    canvas: &mut Canvas,
    rect: Rect,
    radius: f32,
    elevation: Elevation,
    ink: &Ink,
) {
    let (reach, strength, offset) = elevation.shadow();
    if reach <= 0.0 {
        return;
    }
    let (x0, y0) = (
        (rect.x - reach).floor() as i32,
        (rect.y - reach + offset).floor() as i32,
    );
    let (x1, y1) = (
        (rect.right() + reach).ceil() as i32,
        (rect.bottom() + reach + offset).ceil() as i32,
    );
    for y in y0.max(0)..y1.min(canvas.height) {
        for x in x0.max(0)..x1.min(canvas.width) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            if rounded_rect(px, py, rect.x, rect.y, rect.right(), rect.bottom(), radius) <= 0.0 {
                // Under the surface itself: hidden, and drawing it would
                // darken a translucent surface.
                continue;
            }
            // The shadow is the surface moved down by `offset`, fading out.
            let distance = rounded_rect(
                px,
                py - offset,
                rect.x,
                rect.y,
                rect.right(),
                rect.bottom(),
                radius,
            )
            .max(0.0);
            let falloff = 1.0 - (distance / reach).clamp(0.0, 1.0);
            let coverage = strength * falloff * falloff;
            if coverage > 0.003 {
                canvas.blend(x, y, ink.shadow, coverage);
            }
        }
    }
}

/// Fill `rect` with the bottom corners rounded (the footer of a panel).
pub(crate) fn fill_bottom(canvas: &mut Canvas, rect: Rect, corner: f32, color: [f32; 4]) {
    // A rounded rectangle taller than the band, cut at the band's top.
    let tall = Rect::new(rect.x, rect.y - corner * 2.0, rect.w, rect.h + corner * 2.0);
    let (x0, y0) = (rect.x.floor() as i32, rect.y.floor() as i32);
    let (x1, y1) = (rect.right().ceil() as i32, rect.bottom().ceil() as i32);
    for y in y0.max(0)..y1.min(canvas.height) {
        for x in x0.max(0)..x1.min(canvas.width) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d =
                super::rounded_rect(px, py, tall.x, tall.y, tall.right(), tall.bottom(), corner);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A small chevron centred on (`cx`, `cy`), pointing right or left.
pub(crate) fn chevron(canvas: &mut Canvas, cx: f32, cy: f32, right: bool, color: [f32; 4]) {
    let dir = if right { 1.0 } else { -1.0 };
    let (tip_x, back_x) = (cx + 2.5 * dir, cx - 2.5 * dir);
    for y in cy as i32 - 7..=cy as i32 + 7 {
        for x in cx as i32 - 6..=cx as i32 + 6 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let segment = |ax: f32, ay: f32, bx: f32, by: f32| {
                let (dx, dy) = (bx - ax, by - ay);
                let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                (px - ax - t * dx).hypot(py - ay - t * dy)
            };
            let d = segment(back_x, cy - 5.0, tip_x, cy).min(segment(tip_x, cy, back_x, cy + 5.0));
            let coverage = (0.5 + 0.7 - d).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A card or panel: shadow, fill and a hairline outline.
pub(crate) fn surface(
    canvas: &mut Canvas,
    rect: Rect,
    elevation: Elevation,
    fill: [f32; 4],
    ink: &Ink,
) {
    shadow(canvas, rect, radius::LARGE, elevation, ink);
    fill_rounded(canvas, rect, radius::LARGE, fill);
    stroke_rounded(
        canvas,
        rect,
        radius::LARGE,
        1.0,
        with_alpha(ink.outline, 0.6),
    );
}

/// How a button looks at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// Filled with the accent: the one thing to do.
    Primary,
    /// Only a hover layer until pointed at: toolbars, lists.
    Subtle,
    /// Turns red under the pointer: close, delete.
    Danger,
}

/// Background, text colour of a button in its state.
fn button_colors(kind: ButtonKind, state: Interaction, ink: &Ink) -> ([f32; 4], [f32; 4]) {
    let (mut fill, mut text) = match kind {
        ButtonKind::Primary => (ink.accent, ink.on_accent),
        ButtonKind::Subtle | ButtonKind::Danger => ([0.0; 4], ink.text),
    };
    if kind == ButtonKind::Danger && (state.hover || state.pressed) {
        fill = ink.danger;
        text = ink.on_danger;
        if state.pressed {
            fill = mix(fill, [0.0, 0.0, 0.0, 1.0], 0.15);
        }
    } else if state.pressed {
        fill = over(fill, ink.pressed);
    } else if state.hover {
        fill = over(fill, ink.hover);
    }
    if state.disabled {
        fill[3] *= 0.4;
        text[3] *= 0.4;
    }
    (fill, text)
}

/// `top` laid over `below` (straight alpha).
fn over(below: [f32; 4], top: [f32; 4]) -> [f32; 4] {
    let alpha = top[3] + below[3] * (1.0 - top[3]);
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let channel = |i: usize| (top[i] * top[3] + below[i] * below[3] * (1.0 - top[3])) / alpha;
    [channel(0), channel(1), channel(2), alpha]
}

/// A button with a centred label.
pub(crate) fn button(
    canvas: &mut Canvas,
    font: &Font,
    rect: Rect,
    label: &str,
    kind: ButtonKind,
    state: Interaction,
    ink: &Ink,
) {
    let (fill, text) = button_colors(kind, state, ink);
    fill_rounded(canvas, rect, radius::MEDIUM, fill);
    if state.focused {
        stroke_rounded(canvas, rect, radius::MEDIUM, 2.0, ink.accent);
    }
    let face = font.label();
    let label = ellipsize(face, label, (rect.w - 16.0) as i32);
    text_centered(canvas, font, face, &label, rect, text);
}

/// `text` centred in `rect` with `face`.
pub(crate) fn text_centered(
    canvas: &mut Canvas,
    font: &Font,
    face: &Face,
    text: &str,
    rect: Rect,
    color: [f32; 4],
) {
    let width = face.measure(text) as f32;
    let x = (rect.x + (rect.w - width) / 2.0).round() as i32;
    let baseline = baseline_in(face, rect);
    canvas.text(face, text, x, baseline, color, font.coverage);
}

/// The baseline that centres a line of `face` vertically in `rect`.
pub(crate) fn baseline_in(face: &Face, rect: Rect) -> i32 {
    let descent = face.line_height - face.ascent;
    (rect.y + (rect.h + face.ascent as f32 - descent as f32) / 2.0).round() as i32
}

/// The rectangle of a switch whose left edge is `x` and centre line `cy`.
pub(crate) fn toggle_rect(x: f32, cy: f32) -> Rect {
    Rect::new(x, cy - size::TOGGLE_H / 2.0, size::TOGGLE_W, size::TOGGLE_H)
}

/// An on/off switch. `on` runs from 0 (off) to 1 (on); pass a spring's
/// value to slide the knob.
pub(crate) fn toggle(canvas: &mut Canvas, rect: Rect, on: f32, state: Interaction, ink: &Ink) {
    let on = on.clamp(0.0, 1.0);
    let mut track = mix(ink.track, ink.accent, on);
    if state.hover && !state.disabled {
        track = over(track, ink.hover);
    }
    if state.disabled {
        track[3] *= 0.4;
    }
    fill_rounded(canvas, rect, rect.h / 2.0, track);
    if on < 1.0 {
        stroke_rounded(
            canvas,
            rect,
            rect.h / 2.0,
            1.0,
            with_alpha(ink.outline, 1.0 - on),
        );
    }
    let knob_radius = rect.h / 2.0 - 3.0 + if state.pressed { 1.0 } else { 0.0 };
    let travel = rect.w - rect.h;
    let cx = rect.x + rect.h / 2.0 + travel * on;
    let knob = mix(ink.muted, ink.on_accent, on);
    canvas.disc(cx, rect.y + rect.h / 2.0, knob_radius, knob);
    if state.focused {
        stroke_rounded(
            canvas,
            rect.inset(-3.0),
            rect.h / 2.0 + 3.0,
            2.0,
            ink.accent,
        );
    }
}

/// A horizontal slider in `rect` (the knob travels its full width) at
/// `value` (0–1).
pub(crate) fn slider(canvas: &mut Canvas, rect: Rect, value: f32, state: Interaction, ink: &Ink) {
    let value = value.clamp(0.0, 1.0);
    let (_, cy) = rect.center();
    let track = Rect::new(rect.x, cy - size::TRACK / 2.0, rect.w, size::TRACK);
    fill_rounded(canvas, track, size::TRACK / 2.0, ink.track);
    let filled = Rect::new(track.x, track.y, track.w * value, track.h);
    let mut accent = ink.accent;
    if state.disabled {
        accent[3] *= 0.4;
    }
    fill_rounded(canvas, filled, size::TRACK / 2.0, accent);
    let cx = rect.x + rect.w * value;
    let grow = if state.pressed {
        2.0
    } else if state.hover {
        1.0
    } else {
        0.0
    };
    if state.hover || state.pressed {
        canvas.disc(cx, cy, size::KNOB + 5.0, with_alpha(ink.accent, 0.18));
    }
    canvas.disc(cx, cy, size::KNOB + grow, accent);
    canvas.disc(cx, cy, (size::KNOB + grow) * 0.45, ink.on_accent);
}

/// The value (0–1) a slider in `rect` takes for a pointer at `x`.
pub(crate) fn slider_value_at(rect: Rect, x: f32) -> f32 {
    if rect.w <= 0.0 {
        return 0.0;
    }
    ((x - rect.x) / rect.w).clamp(0.0, 1.0)
}

/// A search field: a magnifier, the text or a placeholder, and the caret
/// while focused (`caret` false hides it for blinking).
#[allow(clippy::too_many_arguments)]
pub(crate) fn search_field(
    canvas: &mut Canvas,
    font: &Font,
    rect: Rect,
    text: &str,
    placeholder: &str,
    focused: bool,
    caret: bool,
    ink: &Ink,
) {
    fill_rounded(canvas, rect, radius::MEDIUM, ink.raised);
    if focused {
        // The accent underline Fluent fields have.
        let line = Rect::new(rect.x + 1.0, rect.bottom() - 2.0, rect.w - 2.0, 2.0);
        fill_rounded(canvas, line, 1.0, ink.accent);
    } else {
        stroke_rounded(
            canvas,
            rect,
            radius::MEDIUM,
            1.0,
            with_alpha(ink.outline, 0.7),
        );
    }
    let (_, cy) = rect.center();
    magnifier(canvas, rect.x + 18.0, cy, ink.muted);
    let face = &font.faces[0];
    let left = rect.x + 34.0;
    let room = (rect.right() - left - 10.0) as i32;
    let baseline = baseline_in(face, rect);
    if text.is_empty() {
        // The caret stands just before the placeholder, not on its first letter.
        let shown = ellipsize(face, placeholder, room - 4);
        canvas.text(
            face,
            &shown,
            left as i32 + 4,
            baseline,
            ink.muted,
            font.coverage,
        );
        if focused && caret {
            caret_at(canvas, left, rect, ink.text);
        }
    } else {
        let shown = tail_to_fit(face, text, room);
        canvas.text(face, &shown, left as i32, baseline, ink.text, font.coverage);
        if focused && caret {
            caret_at(
                canvas,
                left + face.measure(&shown) as f32 + 1.0,
                rect,
                ink.text,
            );
        }
    }
}

/// The end of `text` that fits `max` pixels: a long query shows what is
/// being typed.
fn tail_to_fit(face: &Face, text: &str, max: i32) -> String {
    let chars: Vec<char> = text.chars().collect();
    for start in 0..chars.len() {
        let tail: String = chars[start..].iter().collect();
        if face.measure(&tail) <= max {
            return tail;
        }
    }
    String::new()
}

fn caret_at(canvas: &mut Canvas, x: f32, rect: Rect, color: [f32; 4]) {
    let (_, cy) = rect.center();
    fill_rounded(
        canvas,
        Rect::new(x.round(), cy - 8.0, 1.5, 16.0),
        0.5,
        color,
    );
}

/// A magnifying glass centred on (`cx`, `cy`).
pub(crate) fn magnifier(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let (lx, ly, r) = (cx - 1.5, cy - 1.5, 5.0);
    let reach = 9;
    for y in cy as i32 - reach..=cy as i32 + reach {
        for x in cx as i32 - reach..=cx as i32 + reach {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let ring = (((px - lx).powi(2) + (py - ly).powi(2)).sqrt() - r).abs() - 0.8;
            // The handle, from the lens' rim down to the right.
            let (ax, ay) = (lx + r * 0.72, ly + r * 0.72);
            let (dx, dy) = (px - ax, py - ay);
            let t = ((dx + dy) / 2.0).clamp(0.0, 4.0);
            let handle = ((dx - t).powi(2) + (dy - t).powi(2)).sqrt() - 1.0;
            let coverage = (0.5 - ring.min(handle)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A notification count in a small accent disc centred on (`cx`, `cy`);
/// 100 and more read "99+".
pub(crate) fn badge(canvas: &mut Canvas, font: &Font, cx: f32, cy: f32, count: u32, ink: &Ink) {
    if count == 0 {
        return;
    }
    let text = badge_text(count);
    let face = font.label();
    let width = (face.measure(&text) as f32 + 10.0).max(20.0);
    let rect = Rect::new(cx - width / 2.0, cy - 10.0, width, 20.0);
    fill_rounded(canvas, rect, 10.0, ink.accent);
    text_centered(canvas, font, face, &text, rect, ink.on_accent);
}

pub(crate) fn badge_text(count: u32) -> String {
    if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    }
}

/// The taskbar's mark under an app: a short dot-like dash when it runs, a
/// longer accent dash while focused. `focus` runs from 0 to 1 so the pill
/// can stretch with a spring.
pub(crate) fn pill(canvas: &mut Canvas, cx: f32, y: f32, focus: f32, ink: &Ink) {
    let focus = focus.clamp(0.0, 1.0);
    let width = 6.0 + 10.0 * focus;
    let color = mix(ink.muted, ink.accent, focus);
    fill_rounded(
        canvas,
        Rect::new(cx - width / 2.0, y, width, 3.0),
        1.5,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::font;

    fn ink() -> Ink {
        Ink::from_palette(None)
    }

    /// Straight RGBA of a canvas pixel.
    fn pixel(canvas: &Canvas, x: i32, y: i32) -> [f32; 4] {
        let index = ((y * canvas.width + x) * 4) as usize;
        let p = &canvas.pixels[index..index + 4];
        let alpha = f32::from(p[3]) / 255.0;
        [
            f32::from(p[2]) / 255.0,
            f32::from(p[1]) / 255.0,
            f32::from(p[0]) / 255.0,
            alpha,
        ]
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).take(3).all(|(x, y)| (x - y).abs() < 0.03)
    }

    #[test]
    fn a_rounded_fill_leaves_its_corners_clear() {
        let mut canvas = Canvas::new(40, 40);
        fill_rounded(
            &mut canvas,
            Rect::new(0.0, 0.0, 40.0, 40.0),
            12.0,
            [1.0, 0.0, 0.0, 1.0],
        );
        assert_eq!(pixel(&canvas, 0, 0)[3], 0.0);
        assert_eq!(pixel(&canvas, 20, 20), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(pixel(&canvas, 20, 0)[3], 1.0);
    }

    #[test]
    fn a_stroke_draws_the_edge_but_not_the_middle() {
        let mut canvas = Canvas::new(40, 40);
        stroke_rounded(
            &mut canvas,
            Rect::new(0.0, 0.0, 40.0, 40.0),
            8.0,
            2.0,
            [1.0; 4],
        );
        assert_eq!(pixel(&canvas, 20, 0)[3], 1.0);
        assert_eq!(pixel(&canvas, 20, 20)[3], 0.0);
    }

    #[test]
    fn the_shadow_falls_around_and_below_but_not_under_the_surface() {
        let mut canvas = Canvas::new(100, 100);
        let rect = Rect::new(30.0, 30.0, 40.0, 40.0);
        shadow(&mut canvas, rect, 8.0, Elevation::Overlay, &ink());
        assert_eq!(pixel(&canvas, 50, 50)[3], 0.0, "nothing under the surface");
        // Ten pixels below and ten above the surface.
        let below = pixel(&canvas, 50, 80)[3];
        // Right under the bottom edge, where the moved-down copy still
        // covers: full strength, no gap.
        assert!(pixel(&canvas, 50, 71)[3] > below);
        let above = pixel(&canvas, 50, 20)[3];
        assert!(
            below > above,
            "the light comes from above: {below} > {above}"
        );
        assert!(above > 0.0);
    }

    #[test]
    fn a_switch_slides_its_knob_and_takes_the_accent() {
        let ink = ink();
        let rect = toggle_rect(0.0, 10.0);
        let mut off = Canvas::new(40, 20);
        toggle(&mut off, rect, 0.0, Interaction::default(), &ink);
        let mut on = Canvas::new(40, 20);
        toggle(&mut on, rect, 1.0, Interaction::default(), &ink);
        // Knob left when off, right when on.
        assert!(close(pixel(&off, 10, 10), ink.muted));
        assert!(close(pixel(&on, 30, 10), ink.on_accent));
        // The track's free end shows the accent only when on.
        assert!(close(pixel(&on, 8, 10), ink.accent));
        assert!(!close(pixel(&off, 30, 10), ink.accent));
    }

    #[test]
    fn a_slider_fills_its_share_and_reads_the_pointer() {
        let ink = ink();
        let rect = Rect::new(10.0, 0.0, 100.0, 24.0);
        let mut canvas = Canvas::new(120, 24);
        slider(&mut canvas, rect, 0.5, Interaction::default(), &ink);
        assert!(close(pixel(&canvas, 25, 12), ink.accent));
        assert!(close(pixel(&canvas, 95, 12), ink.track));
        assert_eq!(slider_value_at(rect, 10.0), 0.0);
        assert_eq!(slider_value_at(rect, 60.0), 0.5);
        assert_eq!(slider_value_at(rect, 500.0), 1.0);
        assert_eq!(slider_value_at(rect, -5.0), 0.0);
    }

    #[test]
    fn a_danger_button_turns_red_only_when_pointed_at() {
        let ink = ink();
        let (rest, _) = button_colors(ButtonKind::Danger, Interaction::default(), &ink);
        let (hover, text) = button_colors(ButtonKind::Danger, Interaction::HOVER, &ink);
        assert_eq!(rest[3], 0.0);
        assert_eq!(hover, ink.danger);
        assert_eq!(text, ink.on_danger);
    }

    #[test]
    fn pressing_darkens_more_than_hovering() {
        let ink = ink();
        let (hover, _) = button_colors(ButtonKind::Subtle, Interaction::HOVER, &ink);
        let pressed = Interaction {
            pressed: true,
            ..Interaction::default()
        };
        let (down, _) = button_colors(ButtonKind::Subtle, pressed, &ink);
        assert!(down[3] > hover[3]);
    }

    #[test]
    fn badges_cap_at_ninety_nine() {
        assert_eq!(badge_text(7), "7");
        assert_eq!(badge_text(99), "99");
        assert_eq!(badge_text(100), "99+");
    }

    #[test]
    fn a_long_query_shows_its_end() {
        let font = font().expect("built-in font");
        let face = &font.faces[0];
        let text = "uma busca bem comprida que não cabe";
        let shown = tail_to_fit(face, text, 80);
        assert!(text.ends_with(&shown));
        assert!(face.measure(&shown) <= 80);
        assert!(shown.len() < text.len());
    }

    #[test]
    fn the_focused_pill_is_longer_and_takes_the_accent() {
        let ink = ink();
        let mut running = Canvas::new(40, 6);
        pill(&mut running, 20.0, 1.0, 0.0, &ink);
        let mut focused = Canvas::new(40, 6);
        pill(&mut focused, 20.0, 1.0, 1.0, &ink);
        let width = |canvas: &Canvas| (0..40).filter(|&x| pixel(canvas, x, 2)[3] > 0.5).count();
        assert!(width(&focused) > width(&running) + 6);
        assert!(close(pixel(&focused, 20, 2), ink.accent));
    }

    #[test]
    fn button_and_field_draw_text_inside_their_rect() {
        let font = font().expect("built-in font");
        let ink = ink();
        let mut canvas = Canvas::new(200, 40);
        let rect = Rect::new(4.0, 4.0, 120.0, 32.0);
        button(
            &mut canvas,
            font,
            rect,
            "Abrir",
            ButtonKind::Primary,
            Interaction::default(),
            &ink,
        );
        let inked = (0..200)
            .flat_map(|x| (0..40).map(move |y| (x, y)))
            .filter(|&(x, y)| !rect.contains(x as f32 + 0.5, y as f32 + 0.5))
            .all(|(x, y)| pixel(&canvas, x, y)[3] == 0.0);
        assert!(inked, "nothing drawn outside the button");
        let mut field = Canvas::new(200, 40);
        search_field(&mut field, font, rect, "", "Pesquisar", true, true, &ink);
        assert!(pixel(&field, 60, 34)[3] > 0.9, "the focus underline");
    }

    /// A sheet of every component in the dark and the light theme, as raw
    /// BGRA (`kit-dark.bgra`, 480×300): `VEYRON_KIT_DUMP=/dir cargo test -p
    /// veyron dump_kit -- --ignored`, then `ffmpeg -f rawvideo -pix_fmt bgra
    /// -s 480x300 -i kit-dark.bgra kit-dark.png`.
    #[test]
    #[ignore = "writes files; run by hand"]
    fn dump_kit() {
        let Some(dir) = std::env::var_os("VEYRON_KIT_DUMP") else {
            return;
        };
        let font = font().expect("built-in font");
        for (name, mode) in [
            ("dark", veyron_core::ThemeMode::Dark),
            ("light", veyron_core::ThemeMode::Light),
        ] {
            let theme = veyron_core::ThemeConfig {
                mode,
                ..veyron_core::ThemeConfig::default()
            };
            let ink = Ink::from_palette(Some(&theme.palette()));
            let mut canvas = Canvas::new(480, 300);
            // A gradient backdrop, like a wallpaper, to see the shadows on.
            for y in 0..300 {
                for x in 0..480 {
                    let t = (x + y) as f32 / 780.0;
                    canvas.blend(x, y, [0.25 + 0.4 * t, 0.35, 0.65 - 0.3 * t, 1.0], 1.0);
                }
            }
            let panel = Rect::new(24.0, 24.0, 432.0, 252.0);
            surface(&mut canvas, panel, Elevation::Overlay, ink.surface, &ink);
            search_field(
                &mut canvas,
                font,
                Rect::new(44.0, 44.0, 392.0, 34.0),
                "",
                "Pesquisar apps, configurações e arquivos",
                true,
                true,
                &ink,
            );
            let buttons = [
                ("Abrir", ButtonKind::Primary, Interaction::default()),
                ("Cancelar", ButtonKind::Subtle, Interaction::HOVER),
                ("Fechar", ButtonKind::Danger, Interaction::HOVER),
            ];
            for (index, (label, kind, state)) in buttons.into_iter().enumerate() {
                let rect = Rect::new(44.0 + index as f32 * 132.0, 96.0, 120.0, 32.0);
                button(&mut canvas, font, rect, label, kind, state, &ink);
            }
            for (index, on) in [0.0, 0.5, 1.0].into_iter().enumerate() {
                let x = 44.0 + index as f32 * 60.0;
                toggle(
                    &mut canvas,
                    toggle_rect(x, 160.0),
                    on,
                    Interaction::default(),
                    &ink,
                );
            }
            slider(
                &mut canvas,
                Rect::new(230.0, 148.0, 200.0, 24.0),
                0.62,
                Interaction::HOVER,
                &ink,
            );
            let tile = Rect::new(44.0, 190.0, 180.0, 64.0);
            fill_rounded(&mut canvas, tile, radius::MEDIUM, ink.raised);
            let face = font.label();
            canvas.text(
                face,
                "Wi-Fi",
                60,
                baseline_in(face, Rect::new(60.0, 198.0, 100.0, 24.0)),
                ink.text,
                font.coverage,
            );
            canvas.text(
                &font.faces[0],
                "Casa 5G",
                60,
                baseline_in(face, Rect::new(60.0, 222.0, 100.0, 24.0)),
                ink.muted,
                font.coverage,
            );
            for (index, focus) in [0.0, 1.0].into_iter().enumerate() {
                let cx = 270.0 + index as f32 * 48.0;
                fill_rounded(
                    &mut canvas,
                    Rect::new(cx - 18.0, 198.0, 36.0, 36.0),
                    radius::MEDIUM,
                    with_alpha(ink.accent, 0.35),
                );
                pill(&mut canvas, cx, 240.0, focus, &ink);
            }
            badge(&mut canvas, font, 300.0, 200.0, 3, &ink);
            badge(&mut canvas, font, 400.0, 220.0, 120, &ink);
            std::fs::write(
                std::path::Path::new(&dir).join(format!("kit-{name}.bgra")),
                &canvas.pixels,
            )
            .expect("write the sheet");
        }
    }
}

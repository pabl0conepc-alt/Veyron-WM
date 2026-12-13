//! App icons in the glass shell all share one shape: a rounded square with
//! continuous corners (a superellipse), the same size for every app.
//!
//! An icon that already fills a square (most app icons) is cut to that
//! shape and stretched to fill it, whatever margin its theme gave it. Any
//! other icon (a round logo, a glyph) sits on a light plate of that shape.
//! The pictures are premultiplied B G R A, `side` × `side`, made once per
//! icon.

/// The superellipse's exponent: 2 is a circle, larger is squarer.
const SHAPE: f32 = 5.0;
/// The space left around the shape, for its shadow, as part of the side.
const MARGIN: f32 = 0.05;
/// How much of the plate a plated icon covers.
const ON_PLATE: f32 = 0.66;

/// Reshape `pixels` (`side` × `side`) into the shared icon shape.
pub fn squircle(pixels: &[u8], side: usize) -> Vec<u8> {
    let mut out = vec![0u8; side * side * 4];
    if pixels.len() < side * side * 4 || side == 0 {
        return out;
    }
    let source = Source { pixels, side };
    let Some(bounds) = source.bounds() else {
        return out;
    };
    let s = side as f32;
    let center = s / 2.0;
    let half = s * (0.5 - MARGIN);
    let full = fills_square(&source, bounds);
    let (bx0, by0, bx1, by1) = bounds;
    let base = source.average();
    // Where a point of the shape reads the icon from.
    let (scale_x, scale_y, offset_x, offset_y) = if full {
        (
            (bx1 - bx0) / (2.0 * half),
            (by1 - by0) / (2.0 * half),
            bx0,
            by0,
        )
    } else {
        let inner = 2.0 * half * ON_PLATE;
        let longest = (bx1 - bx0).max(by1 - by0).max(1.0);
        let k = longest / inner;
        let (w, h) = ((bx1 - bx0) / k, (by1 - by0) / k);
        let (left, top) = (
            center - w / 2.0 - (center - half),
            center - h / 2.0 - (center - half),
        );
        (k, k, bx0 - left * k, by0 - top * k)
    };
    for y in 0..side {
        for x in 0..side {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let edge = shape_distance(px, py, center, half);
            let cover = (0.5 - edge).clamp(0.0, 1.0);
            let mut color = [0.0f32; 4];
            // A soft shadow just below the shape.
            let below = shape_distance(px, py - 1.5, center, half);
            if below > -1.0 {
                let t = (1.0 - below.max(0.0) / (s * MARGIN + 1.0)).clamp(0.0, 1.0);
                color[3] = 0.28 * t * t;
            }
            if cover > 0.0 {
                // Inside the shape, in the icon's own pixels.
                let (u, v) = (
                    offset_x + (px - (center - half)) * scale_x,
                    offset_y + (py - (center - half)) * scale_y,
                );
                // A full icon's gaps (a folder's tab, soft edges) take its
                // own average colour.
                let mut fill = if full {
                    base
                } else {
                    plate((py - (center - half)) / (2.0 * half))
                };
                let icon = source.sample(u, v);
                // The icon over the plate (premultiplied).
                for channel in 0..4 {
                    fill[channel] = icon[channel] + fill[channel] * (1.0 - icon[3]);
                }
                // Over the shadow.
                for channel in 0..4 {
                    color[channel] =
                        fill[channel] * cover + color[channel] * (1.0 - cover * fill[3]);
                }
            }
            let at = (y * side + x) * 4;
            for channel in 0..4 {
                out[at + channel] = (color[channel].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    }
    out
}

/// How far `(px, py)` is outside the shape, in pixels (negative inside).
fn shape_distance(px: f32, py: f32, center: f32, half: f32) -> f32 {
    let u = ((px - center) / half).abs();
    let v = ((py - center) / half).abs();
    let r = (u.powf(SHAPE) + v.powf(SHAPE)).powf(1.0 / SHAPE);
    (r - 1.0) * half
}

/// The plate behind an icon that does not fill the shape: light, a touch
/// darker at the bottom. `t` runs 0 at the top to 1 at the bottom.
fn plate(t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    let top = [0.985, 0.98, 0.975];
    let bottom = [0.90, 0.895, 0.885];
    // B G R order.
    let mix = |channel: usize| top[channel] * (1.0 - t) + bottom[channel] * t;
    [mix(2), mix(1), mix(0), 1.0]
}

/// Whether the icon already fills a square: inside the shape fitted to its
/// visible part, nearly every point is opaque.
fn fills_square(source: &Source, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> bool {
    let (w, h) = (x1 - x0, y1 - y0);
    if w < 8.0 || h < 8.0 || (w / h - 1.0).abs() > 0.15 {
        return false;
    }
    // A round logo leaves the corners empty: a square icon fills them.
    let corners = [(0.12, 0.12), (0.88, 0.12), (0.12, 0.88), (0.88, 0.88)];
    if corners
        .iter()
        .any(|(u, v)| source.sample(x0 + u * w, y0 + v * h)[3] < 0.8)
    {
        return false;
    }
    let (mut inside, mut solid) = (0u32, 0u32);
    let steps = 24;
    for j in 0..steps {
        for i in 0..steps {
            let (u, v) = (
                (i as f32 + 0.5) / steps as f32,
                (j as f32 + 0.5) / steps as f32,
            );
            // Well inside the shape fitted to the bounds.
            if shape_distance(u, v, 0.5, 0.5) > -0.06 {
                continue;
            }
            inside += 1;
            if source.sample(x0 + u * w, y0 + v * h)[3] > 0.9 {
                solid += 1;
            }
        }
    }
    inside > 0 && solid as f32 / inside as f32 > 0.9
}

struct Source<'a> {
    pixels: &'a [u8],
    side: usize,
}

impl Source<'_> {
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.side as i32 || y >= self.side as i32 {
            return [0.0; 4];
        }
        let at = (y as usize * self.side + x as usize) * 4;
        let p = &self.pixels[at..at + 4];
        [
            f32::from(p[0]) / 255.0,
            f32::from(p[1]) / 255.0,
            f32::from(p[2]) / 255.0,
            f32::from(p[3]) / 255.0,
        ]
    }

    /// The colour at `(u, v)` in pixels, smoothly in between them.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (fx, fy) = (u - 0.5, v - 0.5);
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let (a, b, c, d) = (
            self.at(x0, y0),
            self.at(x0 + 1, y0),
            self.at(x0, y0 + 1),
            self.at(x0 + 1, y0 + 1),
        );
        let mut out = [0.0; 4];
        for channel in 0..4 {
            let top = a[channel] * (1.0 - tx) + b[channel] * tx;
            let bottom = c[channel] * (1.0 - tx) + d[channel] * tx;
            out[channel] = top * (1.0 - ty) + bottom * ty;
        }
        out
    }

    /// The average colour of the solid pixels, opaque.
    fn average(&self) -> [f32; 4] {
        let mut sum = [0.0f32; 3];
        let mut weight = 0.0f32;
        for pixel in self.pixels.as_chunks::<4>().0 {
            let a = f32::from(pixel[3]) / 255.0;
            if a > 0.5 {
                for channel in 0..3 {
                    sum[channel] += f32::from(pixel[channel]) / 255.0;
                }
                weight += a;
            }
        }
        if weight <= 0.0 {
            return [0.5, 0.5, 0.5, 1.0];
        }
        [sum[0] / weight, sum[1] / weight, sum[2] / weight, 1.0]
    }

    /// The box around the visible pixels.
    fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..self.side {
            for x in 0..self.side {
                if self.pixels[(y * self.side + x) * 4 + 3] > 24 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        (x0 < x1).then_some((x0 as f32, y0 as f32, x1 as f32, y1 as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 72;

    fn picture(paint: impl Fn(f32, f32) -> Option<[u8; 4]>) -> Vec<u8> {
        let mut pixels = vec![0u8; SIDE * SIDE * 4];
        for y in 0..SIDE {
            for x in 0..SIDE {
                if let Some(color) = paint(x as f32 + 0.5, y as f32 + 0.5) {
                    pixels[(y * SIDE + x) * 4..][..4].copy_from_slice(&color);
                }
            }
        }
        pixels
    }

    fn alpha(pixels: &[u8], x: usize, y: usize) -> u8 {
        pixels[(y * SIDE + x) * 4 + 3]
    }

    #[test]
    fn a_square_icon_with_a_margin_fills_the_shape() {
        // A red square with a wide margin, as some themes draw them.
        let icon = picture(|x, y| {
            ((12.0..60.0).contains(&x) && (12.0..60.0).contains(&y)).then_some([0, 0, 255, 255])
        });
        let out = squircle(&icon, SIDE);
        assert_eq!(alpha(&out, 36, 36), 255);
        assert_eq!(alpha(&out, 6, 36), 255, "stretched out to the shape's edge");
        assert!(alpha(&out, 4, 4) < 120, "the corners are cut");
        let at = (36 * SIDE + 6) * 4;
        assert!(out[at + 2] > 200 && out[at] < 40, "still red");
    }

    #[test]
    fn a_round_logo_sits_on_a_light_plate() {
        let icon = picture(|x, y| ((x - 36.0).hypot(y - 36.0) < 30.0).then_some([255, 0, 0, 255]));
        let out = squircle(&icon, SIDE);
        let at = (36 * SIDE + 7) * 4;
        assert_eq!(out[at + 3], 255, "the plate fills the shape");
        assert!(
            out[at] > 200 && out[at + 1] > 200 && out[at + 2] > 200,
            "light"
        );
        let middle = (36 * SIDE + 36) * 4;
        assert!(
            out[middle] > 200 && out[middle + 2] < 40,
            "the blue logo on it"
        );
    }

    #[test]
    fn an_empty_picture_stays_empty() {
        let out = squircle(&vec![0; SIDE * SIDE * 4], SIDE);
        assert!(out.iter().all(|&byte| byte == 0));
    }
}

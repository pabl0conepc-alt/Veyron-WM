//! Veyron's mark: a glowing orb of light, drawn in code so every part of
//! the desktop (the shell, the settings app, the session icon) shows the
//! same picture at any size without shipping image files.

/// The ways the orb can be drawn (the official one is chosen by the
/// project; the others stay for previews).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogoStyle {
    /// A dark glass sphere with coloured ribbons of light swirling inside.
    Orb,
    /// A ring of light around a dark core.
    Halo,
    /// A soft, bright bloom of colour with a white heart.
    Bloom,
}

/// The light inside the orb: magenta, violet, blue and cyan.
const LIGHTS: [[f32; 3]; 4] = [
    [1.00, 0.24, 0.62],
    [0.56, 0.32, 1.00],
    [0.16, 0.48, 1.00],
    [0.10, 0.86, 0.96],
];

/// Draw the mark `size` pixels square: straight (not premultiplied) RGBA,
/// row by row from the top.
pub fn render(size: u32, style: LogoStyle) -> Vec<u8> {
    let side = size.max(1) as usize;
    let mut out = vec![0u8; side * side * 4];
    // Four samples per pixel smooth the edge.
    let offsets = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0.0f32; 4];
            for (dx, dy) in offsets {
                // -1..1 across the square, y up.
                let u = ((x as f32 + dx) / side as f32) * 2.0 - 1.0;
                let v = 1.0 - ((y as f32 + dy) / side as f32) * 2.0;
                let [r, g, b, a] = shade(u, v, style);
                sum[0] += r * a;
                sum[1] += g * a;
                sum[2] += b * a;
                sum[3] += a;
            }
            let alpha = sum[3] / 4.0;
            let index = (y * side + x) * 4;
            if alpha > 0.0 {
                for channel in 0..3 {
                    let straight = sum[channel] / sum[3];
                    out[index + channel] = (straight.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            out[index + 3] = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

/// The colour (straight RGBA) at (`u`, `v`), both -1..1.
fn shade(u: f32, v: f32, style: LogoStyle) -> [f32; 4] {
    match style {
        LogoStyle::Orb => orb(u, v),
        LogoStyle::Halo => halo(u, v),
        LogoStyle::Bloom => bloom(u, v),
    }
}

/// Radius of the sphere in the square.
const R: f32 = 0.92;

fn smooth(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A ribbon of light: a band along a curve, bright at its spine and
/// thinning towards its ends.
fn ribbon(u: f32, v: f32, phase: f32, tilt: f32, width: f32, bend: f32) -> f32 {
    let (s, c) = tilt.sin_cos();
    let (x, y) = (u * c - v * s, u * s + v * c);
    let spine = bend * (x * 2.1 + phase).sin() + 0.12 * (x * 4.7 - phase).sin();
    let taper = (1.0 - x * x * 0.85).max(0.0);
    let w = width * (0.35 + 0.65 * taper);
    let d = y - spine;
    (-(d * d) / (w * w)).exp() * taper
}

/// Light that adds up without clipping: 1 - e^-x.
fn tone(x: f32) -> f32 {
    1.0 - (-x).exp()
}

/// The orb's colour at (`u`, `v`) on the unit disc (y up), for something
/// drawn in its own shape: the sphere in the corner of the screen.
pub fn orb_at(u: f32, v: f32) -> [f32; 3] {
    let [r, g, b, _] = orb(u * (R - 0.02), v * (R - 0.02));
    [r, g, b]
}

fn orb(u: f32, v: f32) -> [f32; 4] {
    let r = (u * u + v * v).sqrt();
    let edge = smooth(R + 0.015, R - 0.015, r);
    if edge <= 0.0 {
        return [0.0; 4];
    }
    let z = (1.0 - (r / R).powi(2)).max(0.0).sqrt();
    // The ribbons, added like light, then tone mapped.
    let ribbons = [
        (LIGHTS[0], 0.3, 0.50, 0.10, 0.30),
        (LIGHTS[1], 2.0, -0.30, 0.13, 0.36),
        (LIGHTS[2], 3.9, 0.10, 0.12, 0.28),
        (LIGHTS[3], 5.2, -0.85, 0.08, 0.32),
    ];
    let mut light = [0.0f32; 3];
    for (tint, phase, tilt, width, bend) in ribbons {
        let amount = ribbon(u, v, phase, tilt, width, bend) * (0.45 + 0.55 * z);
        for channel in 0..3 {
            light[channel] += tint[channel] * amount * 3.6;
        }
    }
    // The glass: near black, blue at the rim.
    let rim = (1.0 - z).powf(4.0);
    let glass = [0.03 + rim * 0.30, 0.03 + rim * 0.34, 0.08 + rim * 0.62];
    let spot = (-((u + 0.34).powi(2) + (v - 0.46).powi(2)) / 0.035).exp() * 0.28;
    let mut color = [0.0f32; 3];
    for channel in 0..3 {
        color[channel] = tone(glass[channel] + light[channel] + spot);
    }
    [color[0], color[1], color[2], edge]
}

fn halo(u: f32, v: f32) -> [f32; 4] {
    let r = (u * u + v * v).sqrt();
    let angle = v.atan2(u);
    // The colour turns around the ring.
    let turn = (angle / std::f32::consts::TAU + 0.5) * LIGHTS.len() as f32;
    let index = turn.floor() as usize % LIGHTS.len();
    let next = (index + 1) % LIGHTS.len();
    let t = smooth(0.0, 1.0, turn.fract());
    let tint: [f32; 3] =
        std::array::from_fn(|c| LIGHTS[index][c] * (1.0 - t) + LIGHTS[next][c] * t);
    let ring = (-((r - 0.64) / 0.09).powi(2)).exp();
    let glow = (-((r - 0.64) / 0.22).powi(2)).exp() * 0.55;
    let core = smooth(0.6, 0.52, r);
    // The core is dark glass; the ring and its glow are pure light, their
    // strength carried by alpha so they look right on any ground.
    let light = (ring + glow).min(1.0);
    let alpha = (core + light * (1.0 - core)).clamp(0.0, 1.0) * smooth(1.0, 0.92, r);
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let white = ring.powi(4) * 0.6;
    // Dark glass under, coloured light over: mixed by how much of each.
    let glow = (1.0 - core) * light;
    let color: [f32; 3] = std::array::from_fn(|c| {
        let lit = (tint[c] + white).min(1.0);
        (0.04 * core * (1.0 - light) + lit * light)
            / (core * (1.0 - light) + glow + light * core).max(0.001)
    });
    [color[0], color[1], color[2], alpha]
}

fn bloom(u: f32, v: f32) -> [f32; 4] {
    let r = (u * u + v * v).sqrt();
    let edge = smooth(R + 0.02, R - 0.02, r);
    if edge <= 0.0 {
        return [0.0; 4];
    }
    let mut color = [0.0f32; 3];
    let lobes = [
        (LIGHTS[0], -0.3, 0.25),
        (LIGHTS[1], 0.32, 0.3),
        (LIGHTS[2], 0.15, -0.38),
        (LIGHTS[3], -0.35, -0.25),
    ];
    for (light, cx, cy) in lobes {
        let amount = (-((u - cx).powi(2) + (v - cy).powi(2)) / 0.22).exp();
        for channel in 0..3 {
            color[channel] += light[channel] * amount;
        }
    }
    let heart = (-((u + 0.1).powi(2) + (v - 0.12).powi(2)) / 0.025).exp() * 0.8;
    for channel in &mut color {
        *channel = (*channel * 0.95 + heart).min(1.0);
    }
    let rim = smooth(0.6, R, r) * 0.25;
    for channel in &mut color {
        *channel += rim;
    }
    [color[0], color[1], color[2], edge]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_is_round_and_lit() {
        for style in [LogoStyle::Orb, LogoStyle::Halo, LogoStyle::Bloom] {
            let pixels = render(64, style);
            assert_eq!(pixels.len(), 64 * 64 * 4);
            // Corners are clear, the middle row has light.
            assert_eq!(pixels[3], 0, "{style:?}");
            let row = 32 * 64 * 4;
            let lit = (0..64).any(|x| {
                let p = &pixels[row + x * 4..row + x * 4 + 4];
                p[3] > 200 && p[0].max(p[1]).max(p[2]) > 120
            });
            assert!(lit, "{style:?}");
        }
    }
}

//! The full edition's dashboard: one panel that grows down out of the
//! centre piece, fused to the top edge like the other pieces (Caelestia's
//! dashboard is the reference). Three cards side by side: the time, three
//! rings (processor, memory, battery) and the system with the latest
//! notifications. The power actions live on the clock, not here.
//!
//! The rings fill up from empty as the panel opens and follow the readings
//! (sampled every 2 s while it is open) with a spring; the cards come in
//! one after another.

use std::time::{Duration, Instant};

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use veyron_core::motion::{Spring, SpringConfig};

use super::super::menu::{empty_buffer, format_age, format_duration, read_stats, Colors, Stats};
use super::{capitalize, centered, fill_in, hanging, row_in, upload, Cached, FILLET, PADDING};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

pub const HEIGHT: i32 = 196;
/// The cards' widths: the time, the rings, the system.
const CARD_WIDTHS: [i32; 3] = [160, 270, 180];
const CARD_GAP: i32 = 10;
const CARD_RADIUS: f32 = 16.0;
/// The rings: outer radius and stroke.
const RING: f32 = 27.0;
const STROKE: f32 = 6.0;
const SAMPLE_EVERY: Duration = Duration::from_secs(2);

/// The rings follow their readings.
const FILL: SpringConfig = SpringConfig {
    stiffness: 120.0,
    damping: 20.0,
    mass: 1.0,
};

#[derive(Debug)]
pub struct Dashboard {
    stats: Stats,
    cpu_before: Option<(u64, u64)>,
    sampled: Option<Instant>,
    /// Processor, memory and battery in percent, as drawn.
    rings: [Spring; 3],
    notes: Vec<(String, Instant)>,
    pub buffer: MemoryRenderBuffer,
    /// The size of the picture in `buffer`.
    drawn: (i32, i32),
    /// The empty panel, kept: only the cards change from frame to frame.
    background: Option<Cached>,
    /// The panel with its empty cards, once they are all in: then only the
    /// rings and the words are drawn each frame.
    with_cards: Option<Cached>,
    /// Which cards show (`[menu.orb]`).
    cards: [bool; 3],
}

impl Default for Dashboard {
    fn default() -> Self {
        Self {
            stats: Stats::default(),
            cpu_before: None,
            sampled: None,
            rings: [Spring::new(0.0), Spring::new(0.0), Spring::new(0.0)],
            notes: Vec::new(),
            buffer: empty_buffer(),
            drawn: (0, 0),
            background: None,
            with_cards: None,
            cards: [true; 3],
        }
    }
}

impl Dashboard {
    pub fn restyle(&mut self) {
        self.background = None;
        self.with_cards = None;
    }

    pub fn set_cards(&mut self, cards: [bool; 3]) {
        if cards != self.cards {
            self.cards = cards;
            self.background = None;
            self.with_cards = None;
        }
    }

    /// Whether any card shows (else the centre opens nothing).
    pub fn any(&self) -> bool {
        self.cards.iter().any(|shown| *shown)
    }

    /// The panel's width: the cards that show, side by side.
    pub fn width(&self) -> i32 {
        let shown: Vec<i32> = CARD_WIDTHS
            .iter()
            .zip(self.cards)
            .filter(|(_, shown)| *shown)
            .map(|(width, _)| *width)
            .collect();
        let gaps = (shown.len().max(1) as i32 - 1) * CARD_GAP;
        (shown.iter().sum::<i32>() + gaps + 2 * PADDING).max(200)
    }

    /// Remember a notification for the notifications card.
    pub fn note(&mut self, title: &str, now: Instant) {
        self.notes.insert(0, (title.to_string(), now));
        self.notes.truncate(3);
    }

    /// The panel starts to open: the rings fill up from empty.
    pub fn opening(&mut self, now: Instant) {
        for ring in &mut self.rings {
            ring.set_position(0.0);
        }
        self.sample(now);
    }

    fn sample(&mut self, now: Instant) {
        let mut stats = read_stats(&mut self.cpu_before);
        stats.cpu_percent = stats.cpu_percent.or(self.stats.cpu_percent);
        self.stats = stats;
        self.sampled = Some(now);
    }

    fn targets(&self) -> [f64; 3] {
        let cpu = self.stats.cpu_percent.unwrap_or(0.0) / 100.0;
        let memory = self
            .stats
            .memory
            .map_or(0.0, |(used, total)| used as f64 / total.max(1) as f64);
        let battery = self
            .stats
            .battery
            .map_or(0.0, |(percent, _)| f64::from(percent) / 100.0);
        [cpu, memory, battery].map(|value| value.clamp(0.0, 1.0) * 100.0)
    }

    pub fn moving(&self) -> bool {
        let targets = self.targets();
        self.rings
            .iter()
            .zip(targets)
            .any(|(ring, target)| !ring.is_settled(target, &FILL))
    }

    /// Advance while open. Returns whether the picture changed.
    pub fn tick(&mut self, now: Instant, dt: f64) -> bool {
        let mut changed = false;
        if self
            .sampled
            .is_none_or(|at| now.duration_since(at) >= SAMPLE_EVERY)
        {
            self.sample(now);
            changed = true;
        }
        let targets = self.targets();
        for (ring, target) in self.rings.iter_mut().zip(targets) {
            if !ring.is_settled(target, &FILL) {
                ring.step(target, dt, &FILL);
                if ring.is_settled(target, &FILL) {
                    ring.set_position(target);
                }
                changed = true;
            }
        }
        changed
    }

    /// When the next sample is due.
    pub fn next_wake(&self, now: Instant) -> Duration {
        self.sampled.map_or(Duration::ZERO, |at| {
            SAMPLE_EVERY.saturating_sub(now.duration_since(at))
        })
    }

    /// Draw the panel: `progress` is how far it has opened (cards come in
    /// one after another), `open` whether it is opening or folding.
    pub fn redraw(&mut self, colors: &Colors, open: bool, progress: f64, now: Instant) {
        let Some(font) = font() else {
            return;
        };
        let body = &font.faces[0];
        let title = &font.faces[font.faces.len() - 1];
        let label = font.label();
        let display = font.display();
        let pt = crate::notify::portuguese();
        let width = self.width();
        let top = PADDING - 2;
        let card_h = HEIGHT - top - PADDING;
        let mut card_color = colors.track;
        card_color[3] = 0.55;
        // The cards that show, left to right.
        let mut x = FILLET as i32 + PADDING;
        let mut place = Vec::new();
        for (kind, (&w, shown)) in CARD_WIDTHS.iter().zip(self.cards).enumerate() {
            if shown {
                place.push((kind, x, w));
                x += w + CARD_GAP;
            }
        }

        let card_box = |canvas: &mut Canvas, x: i32, w: i32, rise: i32, color: [f32; 4]| {
            let (x0, y0) = (x as f32, (top + rise) as f32);
            let (x1, y1) = (x0 + w as f32, y0 + card_h as f32);
            fill_in(canvas, (x0, y0, x1, y1), color, |px, py| {
                0.5 - rounded_rect(px, py, x0, y0, x1, y1, CARD_RADIUS)
            });
        };
        let background = self
            .background
            .get_or_insert_with(|| Cached(hanging(width, HEIGHT, true, true, colors.background)));
        let all_in = place
            .iter()
            .enumerate()
            .all(|(order, _)| row_in(open, progress, order) >= 1.0);
        let mut canvas = if all_in {
            self.with_cards
                .get_or_insert_with(|| {
                    let mut canvas = background.copy();
                    for &(_, x, w) in &place {
                        card_box(&mut canvas, x, w, 0, card_color);
                    }
                    Cached(canvas)
                })
                .copy()
        } else {
            background.copy()
        };

        for (order, &(index, x, w)) in place.iter().enumerate() {
            let shown = row_in(open, progress, order) as f32;
            if shown <= 0.0 {
                continue;
            }
            let rise = ((1.0 - shown) * 10.0) as i32;
            if !all_in {
                let mut card = card_color;
                card[3] *= shown;
                card_box(&mut canvas, x, w, rise, card);
            }
            let fade = |mut color: [f32; 4]| {
                color[3] *= shown;
                color
            };
            let y = top + rise;
            match index {
                // The time.
                0 => {
                    // The time and date in the middle, the uptime below.
                    let block = display.line_height + body.line_height;
                    let clock_base = y + (card_h - block) / 2 - 8 + display.ascent;
                    centered(
                        &mut canvas,
                        display,
                        &self.stats.clock,
                        x,
                        w,
                        clock_base,
                        fade(colors.text),
                        font.coverage,
                    );
                    let date = match self.stats.date.split_once(' ') {
                        Some((weekday, rest)) => format!("{} {rest}", capitalize(weekday)),
                        None => self.stats.date.clone(),
                    };
                    centered(
                        &mut canvas,
                        body,
                        &date,
                        x,
                        w,
                        clock_base + body.line_height + 2,
                        fade(colors.muted),
                        font.coverage,
                    );
                    if let Some(secs) = self.stats.uptime_secs {
                        let up = if pt {
                            format!("ligado há {}", format_duration(secs, true))
                        } else {
                            format!("up {}", format_duration(secs, false))
                        };
                        centered(
                            &mut canvas,
                            body,
                            &up,
                            x,
                            w,
                            y + card_h - 18,
                            fade(colors.muted),
                            font.coverage,
                        );
                    }
                }
                // The rings.
                1 => {
                    let names = if pt {
                        ["CPU", "Memória", "Bateria"]
                    } else {
                        ["CPU", "Memory", "Battery"]
                    };
                    let step = w / 3;
                    let cy = (y + card_h / 2 - 8) as f32;
                    for (ring_index, name) in names.iter().enumerate() {
                        let cx = (x + step * ring_index as i32 + step / 2) as f32;
                        let value =
                            (self.rings[ring_index].position() / 100.0).clamp(0.0, 1.0) as f32;
                        ring(&mut canvas, cx, cy, 1.0, fade(colors.track));
                        if value > 0.002 {
                            ring(&mut canvas, cx, cy, value, fade(colors.accent));
                        }
                        let percent = format!("{}%", (value * 100.0).round() as i32);
                        let mid =
                            |face: &crate::ui::Face, text: &str| cx as i32 - face.measure(text) / 2;
                        canvas.text(
                            label,
                            &percent,
                            mid(label, &percent),
                            cy as i32 + label.ascent / 2 - 1,
                            fade(colors.text),
                            font.coverage,
                        );
                        canvas.text(
                            body,
                            name,
                            mid(body, name),
                            (cy + RING) as i32 + 8 + body.ascent,
                            fade(colors.muted),
                            font.coverage,
                        );
                    }
                }
                // The system and the latest notifications.
                _ => {
                    let text_x = x + 14;
                    let room = w - 28;
                    let mut base = y + 14 + title.ascent;
                    let host = ellipsize(title, &self.stats.host, room);
                    canvas.text(title, &host, text_x, base, fade(colors.text), font.coverage);
                    base += body.line_height + 2;
                    let kernel = ellipsize(body, &self.stats.kernel, room);
                    canvas.text(
                        body,
                        &kernel,
                        text_x,
                        base,
                        fade(colors.muted),
                        font.coverage,
                    );
                    base += body.line_height + 12;
                    let heading = if pt {
                        "Notificações"
                    } else {
                        "Notifications"
                    };
                    canvas.text(
                        label,
                        heading,
                        text_x,
                        base,
                        fade(colors.text),
                        font.coverage,
                    );
                    base += body.line_height + 2;
                    if self.notes.is_empty() {
                        let none = if pt { "Nada por aqui" } else { "Nothing here" };
                        canvas.text(body, none, text_x, base, fade(colors.muted), font.coverage);
                    }
                    // The latest one, and how long ago.
                    if let Some((note, at)) = self.notes.first() {
                        let text = ellipsize(body, note, room);
                        canvas.text(body, &text, text_x, base, fade(colors.text), font.coverage);
                        base += body.line_height;
                        let mut age = format_age(now.duration_since(*at).as_secs(), pt);
                        if self.notes.len() > 1 {
                            let more = self.notes.len() - 1;
                            age = if pt {
                                format!("{age} · +{more}")
                            } else {
                                format!("{age} · {more} more")
                            };
                        }
                        canvas.text(body, &age, text_x, base, fade(colors.muted), font.coverage);
                    }
                }
            }
        }
        upload(&mut self.buffer, &mut self.drawn, &canvas);
    }
}

/// A ring `value` (0–1) of the way round, clockwise from the top, with
/// round ends.
fn ring(canvas: &mut Canvas, cx: f32, cy: f32, value: f32, color: [f32; 4]) {
    let radius = RING - STROKE / 2.0;
    let sweep = value * 360.0;
    let end = (sweep - 90.0).to_radians();
    let (ex, ey) = (cx + radius * end.cos(), cy + radius * end.sin());
    let (sx, sy) = (cx, cy - radius);
    let reach = RING + 1.0;
    let near = (cx - reach, cy - reach, cx + reach, cy + reach);
    fill_in(canvas, near, color, |px, py| {
        let (dx, dy) = (px - cx, py - cy);
        let band = (dx.hypot(dy) - radius).abs() - STROKE / 2.0;
        let mut angle = dx.atan2(-dy).to_degrees();
        if angle < 0.0 {
            angle += 360.0;
        }
        let arc = if value >= 0.999 || angle <= sweep {
            band
        } else {
            f32::MAX
        };
        let caps = ((px - sx).hypot(py - sy)).min((px - ex).hypot(py - ey)) - STROKE / 2.0;
        0.5 - arc.min(caps)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rings_fill_up_from_empty_when_it_opens() {
        let mut dashboard = Dashboard::default();
        let now = Instant::now();
        dashboard.opening(now);
        dashboard.stats.memory = Some((1, 2));
        assert_eq!(dashboard.rings[1].position(), 0.0);
        let mut at = now;
        for _ in 0..120 {
            at += Duration::from_millis(16);
            dashboard.tick(at, 0.016);
        }
        assert!((dashboard.rings[1].position() - 50.0).abs() < 1.0);
    }

    #[test]
    fn a_ring_covers_its_share_of_the_circle() {
        let side = 80;
        let mut half = Canvas::new(side, side);
        ring(&mut half, 40.0, 40.0, 0.5, [1.0; 4]);
        let at = |canvas: &Canvas, x: i32, y: i32| canvas.pixels[((y * side + x) * 4 + 3) as usize];
        let edge = (RING - STROKE / 2.0) as i32;
        assert!(at(&half, 40 + edge, 40) > 200, "right side drawn");
        assert_eq!(at(&half, 40 - edge, 40), 0, "left side not");
    }
}

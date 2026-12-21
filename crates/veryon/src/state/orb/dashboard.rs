//! The full edition's dashboard: one panel that grows down out of the
//! centre piece, fused to the top edge like the other pieces (Caelestia's
//! dashboard is the reference). Three cards side by side: the time, three
//! rings (processor, memory, battery) and the system with the latest
//! notifications. The power actions live on the clock, not here.
//!
//! A second row, like Caelestia's: the music playing (with its buttons),
//! the month and the weather (see [`super::feeds`]).
//!
//! The rings fill up from empty as the panel opens and follow the readings
//! (sampled every 2 s while it is open) with a spring; the cards come in
//! one after another.

use std::time::{Duration, Instant};

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use veryon_core::motion::{Spring, SpringConfig};

use super::super::menu::{empty_buffer, format_age, format_duration, read_stats, Colors, Stats};
use super::feeds::{Control, Feeds, Month};
use super::{capitalize, centered, fill_in, hanging, row_in, upload, Cached, FILLET, PADDING};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// The height of the panel with only the first row.
pub const HEIGHT: i32 = 196;
/// The cards' widths: the time, the rings, the system; then the music,
/// the month and the weather.
const CARD_WIDTHS: [i32; 6] = [160, 270, 180, 280, 200, 130];
/// The cards of each row and their height.
const ROWS: [(usize, usize, i32); 2] = [(0, 3, 170), (3, 6, 168)];
/// How many cards there are.
pub const CARDS: usize = 6;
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
    cards: [bool; CARDS],
    /// The music and the weather, read on threads.
    pub feeds: Feeds,
    /// The month the calendar shows, read when the panel opens.
    month: Option<Month>,
    /// Where the media buttons are, in the panel's picture.
    buttons: Vec<(Control, (i32, i32, i32, i32))>,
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
            cards: [true; CARDS],
            feeds: Feeds::default(),
            month: None,
            buttons: Vec::new(),
        }
    }
}

impl Dashboard {
    pub fn restyle(&mut self) {
        self.background = None;
        self.with_cards = None;
    }

    pub fn set_cards(&mut self, cards: [bool; CARDS]) {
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

    /// The width of the cards of one row that show, side by side.
    fn row_width(&self, from: usize, to: usize) -> i32 {
        let shown: Vec<i32> = (from..to)
            .filter(|kind| self.cards[*kind])
            .map(|kind| CARD_WIDTHS[kind])
            .collect();
        if shown.is_empty() {
            return 0;
        }
        shown.iter().sum::<i32>() + (shown.len() as i32 - 1) * CARD_GAP
    }

    /// The panel's width: its widest row.
    pub fn width(&self) -> i32 {
        let widest = ROWS
            .iter()
            .map(|&(from, to, _)| self.row_width(from, to))
            .max()
            .unwrap_or(0);
        (widest + 2 * PADDING).max(200)
    }

    /// The panel's height: one or two rows.
    pub fn height(&self) -> i32 {
        let rows: Vec<i32> = ROWS
            .iter()
            .filter(|&&(from, to, _)| self.row_width(from, to) > 0)
            .map(|&(_, _, height)| height)
            .collect();
        if rows.is_empty() {
            return HEIGHT;
        }
        PADDING - 2 + rows.iter().sum::<i32>() + (rows.len() as i32 - 1) * CARD_GAP + PADDING
    }

    /// The cards that show: (kind, x, y, width, height) in the picture.
    fn layout(&self) -> Vec<(usize, i32, i32, i32, i32)> {
        let inner = self.width() - 2 * PADDING;
        let mut y = PADDING - 2;
        let mut out = Vec::new();
        for &(from, to, height) in &ROWS {
            let row = self.row_width(from, to);
            if row == 0 {
                continue;
            }
            let mut x = FILLET as i32 + PADDING + (inner - row) / 2;
            for kind in from..to {
                if self.cards[kind] {
                    out.push((kind, x, y, CARD_WIDTHS[kind], height));
                    x += CARD_WIDTHS[kind] + CARD_GAP;
                }
            }
            y += height + CARD_GAP;
        }
        out
    }

    #[cfg(test)]
    pub fn set_month_for_preview(&mut self, month: Month) {
        self.month = Some(month);
    }

    /// The media button at `(x, y)` in the panel's picture, if any.
    pub fn control_at(&self, x: f64, y: f64) -> Option<Control> {
        let (x, y) = (x as i32, y as i32);
        self.buttons
            .iter()
            .find(|(_, (x0, y0, x1, y1))| (*x0..*x1).contains(&x) && (*y0..*y1).contains(&y))
            .map(|(control, _)| *control)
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
        if self.cards[4] {
            self.month = Month::current();
        }
        self.feeds.ask(now, self.cards[3], self.cards[5]);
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
        self.feeds.ask(now, self.cards[3], self.cards[5]);
        changed |= self.feeds.receive();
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
        let stats = self.sampled.map_or(Duration::ZERO, |at| {
            SAMPLE_EVERY.saturating_sub(now.duration_since(at))
        });
        if self.cards[3] {
            stats.min(self.feeds.next_wake(now))
        } else {
            stats
        }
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
        let height = self.height();
        let mut card_color = colors.track;
        card_color[3] = 0.55;
        // The cards that show, row by row.
        let place = self.layout();
        let mut buttons = Vec::new();

        let card_box =
            |canvas: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), color: [f32; 4]| {
                let (x0, y0) = (x as f32, y as f32);
                let (x1, y1) = (x0 + w as f32, y0 + h as f32);
                fill_in(canvas, (x0, y0, x1, y1), color, |px, py| {
                    0.5 - rounded_rect(px, py, x0, y0, x1, y1, CARD_RADIUS)
                });
            };
        let background = self
            .background
            .get_or_insert_with(|| Cached(hanging(width, height, true, true, colors.background)));
        let all_in = place
            .iter()
            .enumerate()
            .all(|(order, _)| row_in(open, progress, order) >= 1.0);
        let mut canvas = if all_in {
            self.with_cards
                .get_or_insert_with(|| {
                    let mut canvas = background.copy();
                    for &(_, x, y, w, h) in &place {
                        card_box(&mut canvas, (x, y, w, h), card_color);
                    }
                    Cached(canvas)
                })
                .copy()
        } else {
            background.copy()
        };

        for (order, &(index, x, card_y, w, card_h)) in place.iter().enumerate() {
            let shown = row_in(open, progress, order) as f32;
            if shown <= 0.0 {
                continue;
            }
            let rise = ((1.0 - shown) * 10.0) as i32;
            if !all_in {
                let mut card = card_color;
                card[3] *= shown;
                card_box(&mut canvas, (x, card_y + rise, w, card_h), card);
            }
            let fade = |mut color: [f32; 4]| {
                color[3] *= shown;
                color
            };
            let y = card_y + rise;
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
                // The music playing, with its buttons.
                3 => {
                    let art = 84;
                    let (ax, ay) = ((x + 14) as f32, (y + (card_h - art) / 2) as f32);
                    let (bx, by) = (ax + art as f32, ay + art as f32);
                    let mut cover = colors.accent;
                    cover[3] = 0.9;
                    fill_in(&mut canvas, (ax, ay, bx, by), fade(cover), |px, py| {
                        0.5 - rounded_rect(px, py, ax, ay, bx, by, 16.0)
                    });
                    note_glyph(
                        &mut canvas,
                        (ax + bx) / 2.0,
                        (ay + by) / 2.0,
                        fade(colors.on_accent),
                    );
                    let text_x = x + 14 + art + 14;
                    let room = x + w - 14 - text_x;
                    let mut base = y + 18 + title.ascent;
                    let playing = self.feeds.media.as_ref().is_some_and(|media| media.playing);
                    match &self.feeds.media {
                        Some(media) => {
                            let name = ellipsize(title, &media.title, room);
                            canvas.text(
                                title,
                                &name,
                                text_x,
                                base,
                                fade(colors.text),
                                font.coverage,
                            );
                            base += body.line_height + 2;
                            let artist = ellipsize(body, &media.artist, room);
                            canvas.text(
                                body,
                                &artist,
                                text_x,
                                base,
                                fade(colors.muted),
                                font.coverage,
                            );
                        }
                        None => {
                            let none = if pt {
                                "Nada tocando"
                            } else {
                                "Nothing playing"
                            };
                            canvas.text(
                                title,
                                none,
                                text_x,
                                base,
                                fade(colors.muted),
                                font.coverage,
                            );
                            base += body.line_height + 2;
                            let hint = ellipsize(
                                body,
                                if pt {
                                    "Toque algo num player"
                                } else {
                                    "Play something"
                                },
                                room,
                            );
                            canvas.text(
                                body,
                                &hint,
                                text_x,
                                base,
                                fade(colors.muted),
                                font.coverage,
                            );
                        }
                    }
                    let cy = y + card_h - 34;
                    let enabled = self.feeds.media.is_some();
                    for (slot, control) in [Control::Previous, Control::PlayPause, Control::Next]
                        .into_iter()
                        .enumerate()
                    {
                        let cx = text_x + 16 + slot as i32 * 46;
                        let mut ink = if control == Control::PlayPause {
                            let (x0, y0, x1, y1) = (
                                (cx - 18) as f32,
                                (cy - 18) as f32,
                                (cx + 18) as f32,
                                (cy + 18) as f32,
                            );
                            let mut disc = colors.accent;
                            disc[3] = if enabled { 1.0 } else { 0.35 };
                            fill_in(&mut canvas, (x0, y0, x1, y1), fade(disc), |px, py| {
                                0.5 - ((px - cx as f32).hypot(py - cy as f32) - 18.0)
                            });
                            colors.on_accent
                        } else {
                            colors.text
                        };
                        if !enabled {
                            ink[3] *= 0.45;
                        }
                        media_glyph(
                            &mut canvas,
                            control,
                            playing,
                            cx as f32,
                            cy as f32,
                            fade(ink),
                        );
                        buttons.push((control, (cx - 20, cy - 20, cx + 20, cy + 20)));
                    }
                }
                // The month, today marked.
                4 => {
                    if let Some(month) = self.month {
                        let names_pt = [
                            "Janeiro",
                            "Fevereiro",
                            "Março",
                            "Abril",
                            "Maio",
                            "Junho",
                            "Julho",
                            "Agosto",
                            "Setembro",
                            "Outubro",
                            "Novembro",
                            "Dezembro",
                        ];
                        let names_en = [
                            "January",
                            "February",
                            "March",
                            "April",
                            "May",
                            "June",
                            "July",
                            "August",
                            "September",
                            "October",
                            "November",
                            "December",
                        ];
                        let names = if pt { names_pt } else { names_en };
                        let index = (month.month.clamp(1, 12) - 1) as usize;
                        let heading = format!("{} {}", names[index], month.year);
                        canvas.text(
                            label,
                            &heading,
                            x + 14,
                            y + 12 + label.ascent,
                            fade(colors.text),
                            font.coverage,
                        );
                        let initials = if pt {
                            ["S", "T", "Q", "Q", "S", "S", "D"]
                        } else {
                            ["M", "T", "W", "T", "F", "S", "S"]
                        };
                        let cell = (w - 20) / 7;
                        let left = x + 10;
                        let center = |column: u32| left + column as i32 * cell + cell / 2;
                        let initials_base = y + 38 + body.ascent / 2;
                        for (column, initial) in initials.iter().enumerate() {
                            let cx = center(column as u32);
                            canvas.text(
                                body,
                                initial,
                                cx - body.measure(initial) / 2,
                                initials_base,
                                fade(colors.muted),
                                font.coverage,
                            );
                        }
                        let rows = (month.first_weekday + month.days).div_ceil(7) as i32;
                        let grid_top = y + 50;
                        let row_h = ((card_h - 56) / rows.max(1)).min(22);
                        for day in 1..=month.days {
                            let slot = month.first_weekday + day - 1;
                            let cx = center(slot % 7);
                            let cy = grid_top + (slot / 7) as i32 * row_h + row_h / 2;
                            let text = day.to_string();
                            let mut ink = colors.text;
                            if day == month.today {
                                let r = (row_h.min(cell) as f32) / 2.0;
                                let (fx, fy) = (cx as f32, cy as f32);
                                fill_in(
                                    &mut canvas,
                                    (fx - r, fy - r, fx + r, fy + r),
                                    fade(colors.accent),
                                    |px, py| 0.5 - ((px - fx).hypot(py - fy) - r),
                                );
                                ink = colors.on_accent;
                            }
                            canvas.text(
                                body,
                                &text,
                                cx - body.measure(&text) / 2,
                                cy + body.ascent / 2 - 1,
                                fade(ink),
                                font.coverage,
                            );
                        }
                    }
                }
                // The weather.
                5 => {
                    let cx = x + w / 2;
                    match (&self.feeds.weather, self.feeds.weather_known) {
                        (Some(weather), _) => {
                            sky_glyph(
                                &mut canvas,
                                sky_of(&weather.icon),
                                cx as f32,
                                (y + 36) as f32,
                                fade(colors.accent),
                            );
                            centered(
                                &mut canvas,
                                display,
                                &weather.temperature,
                                x,
                                w,
                                y + 70 + display.ascent / 2,
                                fade(colors.text),
                                font.coverage,
                            );
                            // Up to two lines, broken between words.
                            let room = w - 16;
                            let words: Vec<&str> = weather.condition.split_whitespace().collect();
                            let mut lines = vec![weather.condition.clone()];
                            if body.measure(&weather.condition) > room {
                                for cut in (1..words.len()).rev() {
                                    let first = words[..cut].join(" ");
                                    if body.measure(&first) <= room {
                                        lines = vec![first, words[cut..].join(" ")];
                                        break;
                                    }
                                }
                            }
                            let last = y + card_h - 14;
                            let start = last - (lines.len() as i32 - 1) * body.line_height;
                            for (row, line) in lines.iter().take(2).enumerate() {
                                let line = ellipsize(body, line, room);
                                centered(
                                    &mut canvas,
                                    body,
                                    &line,
                                    x,
                                    w,
                                    start + row as i32 * body.line_height,
                                    fade(colors.muted),
                                    font.coverage,
                                );
                            }
                        }
                        (None, known) => {
                            sky_glyph(
                                &mut canvas,
                                Sky::Cloud,
                                cx as f32,
                                (y + 52) as f32,
                                fade(colors.muted),
                            );
                            let text = match (known, pt) {
                                (false, _) => "…",
                                (true, true) => "Sem conexão",
                                (true, false) => "Offline",
                            };
                            centered(
                                &mut canvas,
                                body,
                                text,
                                x,
                                w,
                                y + card_h - 30,
                                fade(colors.muted),
                                font.coverage,
                            );
                        }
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
        self.buttons = buttons;
        upload(&mut self.buffer, &mut self.drawn, &canvas);
    }
}

/// The signed distance to a convex polygon (negative inside).
fn convex(px: f32, py: f32, points: &[(f32, f32)]) -> f32 {
    let n = points.len() as f32;
    let (mx, my) = points
        .iter()
        .fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x / n, sy + y / n));
    let mut far = f32::MIN;
    for (index, &(ax, ay)) in points.iter().enumerate() {
        let (bx, by) = points[(index + 1) % points.len()];
        let (ex, ey) = (bx - ax, by - ay);
        let length = ex.hypot(ey).max(0.001);
        let (mut nx, mut ny) = (ey / length, -ex / length);
        // Point the normal away from the middle.
        if (mx - ax) * nx + (my - ay) * ny > 0.0 {
            (nx, ny) = (-nx, -ny);
        }
        far = far.max((px - ax) * nx + (py - ay) * ny);
    }
    far
}

fn segment(px: f32, py: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32), width: f32) -> f32 {
    let (vx, vy, wx, wy) = (bx - ax, by - ay, px - ax, py - ay);
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy).max(0.001)).clamp(0.0, 1.0);
    (wx - vx * t).hypot(wy - vy * t) - width / 2.0
}

/// Previous, play or pause, next.
pub(in crate::state) fn media_glyph(
    canvas: &mut Canvas,
    control: Control,
    playing: bool,
    cx: f32,
    cy: f32,
    color: [f32; 4],
) {
    let near = (cx - 12.0, cy - 12.0, cx + 12.0, cy + 12.0);
    fill_in(canvas, near, color, |px, py| {
        let d = match control {
            Control::PlayPause if playing => {
                let bar = |x0: f32| rounded_rect(px, py, x0, cy - 6.5, x0 + 4.0, cy + 6.5, 1.5);
                bar(cx - 5.5).min(bar(cx + 1.5))
            }
            Control::PlayPause => {
                convex(
                    px,
                    py,
                    &[(cx - 4.0, cy - 7.0), (cx + 7.0, cy), (cx - 4.0, cy + 7.0)],
                ) - 0.8
            }
            Control::Next => {
                let tri = convex(
                    px,
                    py,
                    &[(cx - 6.0, cy - 6.5), (cx + 3.0, cy), (cx - 6.0, cy + 6.5)],
                ) - 0.6;
                tri.min(rounded_rect(
                    px,
                    py,
                    cx + 3.5,
                    cy - 6.5,
                    cx + 6.0,
                    cy + 6.5,
                    1.0,
                ))
            }
            Control::Previous => {
                let tri = convex(
                    px,
                    py,
                    &[(cx + 6.0, cy - 6.5), (cx - 3.0, cy), (cx + 6.0, cy + 6.5)],
                ) - 0.6;
                tri.min(rounded_rect(
                    px,
                    py,
                    cx - 6.0,
                    cy - 6.5,
                    cx - 3.5,
                    cy + 6.5,
                    1.0,
                ))
            }
        };
        0.5 - d
    });
}

/// Two joined eighth notes, for the cover of the music card.
fn note_glyph(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let near = (cx - 22.0, cy - 22.0, cx + 22.0, cy + 22.0);
    fill_in(canvas, near, color, |px, py| {
        let head = |hx: f32, hy: f32| (px - hx).hypot((py - hy) * 1.25) - 5.0;
        let heads = head(cx - 9.0, cy + 10.0).min(head(cx + 9.0, cy + 7.0));
        let stems = segment(px, py, (cx - 4.6, cy + 9.0), (cx - 4.6, cy - 12.0), 2.6).min(segment(
            px,
            py,
            (cx + 13.4, cy + 6.0),
            (cx + 13.4, cy - 15.0),
            2.6,
        ));
        let beam = segment(px, py, (cx - 4.6, cy - 11.0), (cx + 13.4, cy - 14.0), 5.0);
        0.5 - heads.min(stems).min(beam)
    });
}

/// The kinds of sky the weather card draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sky {
    Sun,
    SunCloud,
    Cloud,
    Rain,
    Snow,
    Fog,
}

/// The sky of a wttr.in symbol.
fn sky_of(icon: &str) -> Sky {
    let has = |symbols: &[char]| icon.chars().any(|c| symbols.contains(&c));
    if has(&['🌧', '🌦', '⛈', '🌩', '☔']) {
        Sky::Rain
    } else if has(&['❄', '🌨']) {
        Sky::Snow
    } else if has(&['🌫']) {
        Sky::Fog
    } else if has(&['⛅', '🌤', '🌥']) {
        Sky::SunCloud
    } else if has(&['☀', '🌞']) {
        Sky::Sun
    } else {
        Sky::Cloud
    }
}

fn sky_glyph(canvas: &mut Canvas, sky: Sky, cx: f32, cy: f32, color: [f32; 4]) {
    let near = (cx - 26.0, cy - 24.0, cx + 26.0, cy + 26.0);
    fill_in(canvas, near, color, |px, py| {
        let sun = |sx: f32, sy: f32, r: f32| {
            let disc = (px - sx).hypot(py - sy) - r;
            let mut rays = f32::MAX;
            for step in 0..8 {
                let a = step as f32 * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (a.cos(), a.sin());
                rays = rays.min(segment(
                    px,
                    py,
                    (sx + dx * (r + 4.0), sy + dy * (r + 4.0)),
                    (sx + dx * (r + 8.0), sy + dy * (r + 8.0)),
                    2.4,
                ));
            }
            disc.min(rays)
        };
        let cloud = |ox: f32, oy: f32| {
            let ball = |bx: f32, by: f32, r: f32| (px - bx).hypot(py - by) - r;
            ball(ox - 8.0, oy + 2.0, 8.0)
                .min(ball(ox + 3.0, oy - 4.0, 10.0))
                .min(ball(ox + 12.0, oy + 3.0, 7.0))
                .min(rounded_rect(
                    px,
                    py,
                    ox - 16.0,
                    oy + 2.0,
                    ox + 19.0,
                    oy + 10.0,
                    4.0,
                ))
        };
        let d = match sky {
            Sky::Sun => sun(cx, cy, 9.0),
            Sky::SunCloud => sun(cx - 8.0, cy - 7.0, 7.0).min(cloud(cx + 2.0, cy + 4.0)),
            Sky::Cloud => cloud(cx, cy),
            Sky::Rain | Sky::Snow => {
                let mut d = cloud(cx, cy - 6.0);
                for drop in 0..3 {
                    let dx = cx - 9.0 + drop as f32 * 9.0;
                    d = d.min(if sky == Sky::Rain {
                        segment(px, py, (dx + 2.0, cy + 9.0), (dx - 1.0, cy + 17.0), 2.4)
                    } else {
                        (px - dx).hypot(py - (cy + 14.0)) - 2.4
                    });
                }
                d
            }
            Sky::Fog => {
                let line = |ly: f32, x0: f32, x1: f32| segment(px, py, (x0, ly), (x1, ly), 3.0);
                line(cy - 8.0, cx - 14.0, cx + 10.0)
                    .min(line(cy, cx - 18.0, cx + 18.0))
                    .min(line(cy + 8.0, cx - 10.0, cx + 14.0))
            }
        };
        0.5 - d
    });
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

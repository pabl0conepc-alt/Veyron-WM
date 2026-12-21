//! The volume on screen: what the `volume` actions (the media keys) show.
//!
//! - Compact (`[osd] style = "compact"`): a thin bar hanging from the top
//!   edge in the middle of the screen, fused to it like the shell's pieces.
//!   A speaker, a track that fills and the percentage.
//! - Expanded (`"expanded"`): a translucent square low in the middle of the
//!   screen with a large speaker and a row of sixteen segments, in the spirit
//!   of the classic desktop volume display.
//!
//! Above 100 % the bar grows out of its place (the compact track stretches
//! sideways, the expanded segments run out of the square) and turns red, up
//! to `[osd] max`.
//!
//! The sound server is driven on a worker thread (`wpctl` for PipeWire,
//! `pactl` for PulseAudio): the event loop never waits for a child process.
//! Presses that arrive while the worker is busy are merged into one change.
//! The picture is drawn on the CPU only when the level, the red or the
//! colours change; showing and hiding only move and fade it.

use std::{
    sync::mpsc::{channel, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

use smithay::{
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            Kind,
        },
        gles::GlesRenderer,
    },
    utils::{Logical, Point, Size},
};
use veryon_core::{
    motion::{Spring, SpringConfig},
    AudioBackend, OsdConfig, OsdStyle, Palette, VolumeOp,
};

use super::menu::{buffer_from, empty_buffer, Colors};
use crate::ui::{font, rounded_rect, Canvas};

/// Compact: height of the bar, the same as the shell's hanging pieces.
const BAR_HEIGHT: i32 = 34;
/// Compact: the track's length for 0–100 %; above, it grows with the level.
const TRACK: f32 = 168.0;
const TRACK_THICKNESS: f32 = 6.0;
/// Concave corners where the compact bar meets the top edge.
const FILLET: f32 = 14.0;
const BAR_RADIUS: f32 = 12.0;

/// Expanded: side and corner of the square, segments in a full row.
const BOX: i32 = 200;
const BOX_RADIUS: f32 = 18.0;
const SEGMENTS: u32 = 16;
const SEGMENT_W: f32 = 8.0;
const SEGMENT_H: f32 = 7.0;
const SEGMENT_GAP: f32 = 2.0;

/// The red above 100 %, the same in light and dark themes.
const LOUD: [f32; 4] = [1.0, 0.27, 0.23, 1.0];

/// Showing: quick and without overshoot; the level slides a little slower.
const APPEAR: SpringConfig = SpringConfig {
    stiffness: 620.0,
    damping: 50.0,
    mass: 1.0,
};
const LEVEL: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 46.0,
    mass: 1.0,
};
const FRAME: Duration = Duration::from_millis(16);
/// A sound server that has not answered by then is given up on.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// The output volume as the sound server reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub percent: u32,
    pub muted: bool,
}

/// One press, with the settings it was made under.
#[derive(Debug, Clone, Copy)]
struct Job {
    op: VolumeOp,
    step: u32,
    max: u32,
    backend: AudioBackend,
}

#[derive(Debug)]
pub struct Osd {
    /// Strips the shell keeps along the top and bottom edges (the glass
    /// shell's menu bar and dock): the volume stays clear of them.
    top: i32,
    bottom: i32,
    config: OsdConfig,
    colors: Colors,
    jobs: Option<Sender<Job>>,
    answers: Option<Receiver<Result<Reading, String>>>,
    /// When the oldest unanswered press was sent.
    waiting: Option<Instant>,
    reading: Option<Reading>,
    /// When the volume last changed on screen; it hides `timeout` later.
    changed_at: Option<Instant>,
    appear: Spring,
    /// Shown level in percent (follows the reading).
    level: Spring,
    /// 0 (normal) to 100 (red, above 100 %).
    heat: Spring,
    last_tick: Option<Instant>,
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
    dirty: bool,
    error: Option<String>,
    output: Size<i32, Logical>,
}

impl Default for Osd {
    fn default() -> Self {
        Self {
            config: OsdConfig::default(),
            colors: Colors::from_palette(None),
            jobs: None,
            answers: None,
            waiting: None,
            reading: None,
            changed_at: None,
            appear: Spring::new(0.0),
            level: Spring::new(0.0),
            heat: Spring::new(0.0),
            last_tick: None,
            buffer: empty_buffer(),
            size: (1, 1),
            dirty: true,
            error: None,
            output: (1280, 800).into(),
            top: 0,
            bottom: 0,
        }
    }
}

impl Osd {
    pub fn configure(&mut self, config: &OsdConfig) {
        if self.config.style != config.style {
            self.dirty = true;
        }
        self.config = config.clone();
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.colors = Colors::from_palette(Some(palette));
        self.dirty = true;
    }

    /// A `volume` action: hand it to the worker (started on first use).
    pub fn request(&mut self, op: VolumeOp, now: Instant) {
        let job = Job {
            op,
            step: self.config.step,
            max: self.config.max,
            backend: self.config.backend,
        };
        if self
            .jobs
            .as_ref()
            .is_none_or(|jobs| jobs.send(job).is_err())
        {
            let (jobs, answers) = start_worker();
            if jobs.send(job).is_err() {
                return;
            }
            self.jobs = Some(jobs);
            self.answers = Some(answers);
        }
        self.waiting.get_or_insert(now);
    }

    /// The last failure (no sound server, a command that failed), once.
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    fn visible_target(&self, now: Instant) -> f64 {
        let timeout = Duration::from_secs_f64(self.config.timeout);
        match self.changed_at {
            Some(at) if now.saturating_duration_since(at) < timeout => 100.0,
            _ => 0.0,
        }
    }

    fn level_target(&self) -> f64 {
        self.reading
            .map_or(0.0, |reading| f64::from(reading.percent))
    }

    fn heat_target(&self) -> f64 {
        match self.reading {
            Some(reading) if reading.percent > 100 && !reading.muted => 100.0,
            _ => 0.0,
        }
    }

    /// Advance; returns whether the screen must be redrawn.
    pub fn tick(&mut self, now: Instant, output: Size<i32, Logical>) -> bool {
        self.output = output;
        let mut changed = false;
        if let Some(answers) = &self.answers {
            loop {
                match answers.try_recv() {
                    Ok(Ok(reading)) => {
                        let first = self.reading.is_none() || self.appear.position() < 1.0;
                        if self.reading != Some(reading) {
                            self.dirty = true;
                        }
                        self.reading = Some(reading);
                        if first {
                            // Appearing: start at the level, slide only
                            // while it is on screen.
                            self.level.set_position(self.level_target());
                            self.heat.set_position(self.heat_target());
                        }
                        self.changed_at = Some(now);
                        self.waiting = None;
                        changed = true;
                    }
                    Ok(Err(error)) => {
                        self.error = Some(error);
                        self.waiting = None;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.jobs = None;
                        self.answers = None;
                        self.waiting = None;
                        break;
                    }
                }
            }
        }
        if self
            .waiting
            .is_some_and(|since| now.saturating_duration_since(since) > ANSWER_TIMEOUT)
        {
            self.waiting = None;
        }

        let dt = self.last_tick.map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f64()
        });
        self.last_tick = Some(now);
        let before = (
            self.appear.position(),
            self.level.position(),
            self.heat.position(),
        );
        let appear = self.visible_target(now);
        let (level, heat) = (self.level_target(), self.heat_target());
        settle(&mut self.appear, appear, dt, &APPEAR);
        settle(&mut self.level, level, dt, &LEVEL);
        settle(&mut self.heat, heat, dt, &LEVEL);
        if (self.level.position() - before.1).abs() > 0.01
            || (self.heat.position() - before.2).abs() > 0.01
        {
            self.dirty = true;
        }
        // A picture to redraw counts only while it is on screen.
        let visible = self.appear.position() > 1.0;
        changed || (self.appear.position() - before.0).abs() > 0.001 || (self.dirty && visible)
    }

    /// When the loop must wake up for the next change, if ever.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        let moving = !self.appear.is_settled(self.visible_target(now), &APPEAR)
            || !self.level.is_settled(self.level_target(), &LEVEL)
            || !self.heat.is_settled(self.heat_target(), &LEVEL);
        if self.waiting.is_some() || moving {
            return Some(FRAME);
        }
        let timeout = Duration::from_secs_f64(self.config.timeout);
        self.changed_at
            .map(|at| timeout.saturating_sub(now.saturating_duration_since(at)))
            .filter(|left| !left.is_zero())
    }

    /// The picture, in front of everything, while it is on screen.
    pub fn elements(
        &mut self,
        renderer: &mut GlesRenderer,
    ) -> Vec<MemoryRenderBufferRenderElement<GlesRenderer>> {
        let shown = (self.appear.position() / 100.0).clamp(0.0, 1.0);
        let Some(reading) = self.reading.filter(|_| shown > 0.01) else {
            return Vec::new();
        };
        if self.dirty {
            self.dirty = false;
            let canvas = match self.config.style {
                OsdStyle::Compact => self.draw_compact(reading),
                OsdStyle::Expanded => self.draw_expanded(reading),
            };
            self.size = (canvas.width, canvas.height);
            self.buffer = buffer_from(&canvas);
        }
        let (width, height) = self.size;
        let output = self.output;
        let location: Point<f64, Logical> = match self.config.style {
            // Hangs from the top edge and slides down out of it.
            OsdStyle::Compact => (
                f64::from(output.w - width) / 2.0,
                f64::from(self.top) - f64::from(height) * (1.0 - shown) * 0.6,
            )
                .into(),
            // The square stays centred on the screen; the segments that run
            // out of it extend the picture to the right only.
            OsdStyle::Expanded => (
                f64::from(output.w - BOX) / 2.0,
                (f64::from(output.h) * 0.78 - f64::from(BOX) / 2.0)
                    .min(f64::from(output.h - self.bottom - BOX - 16))
                    + 8.0 * (1.0 - shown),
            )
                .into(),
        };
        let location = Point::<f64, Logical>::from((location.x.round(), location.y.round()));
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            location.to_physical(1.0),
            &self.buffer,
            Some(shown as f32),
            None,
            None,
            Kind::Unspecified,
        )
        .map_err(|error| tracing::warn!(?error, "could not upload the volume"))
        .ok()
        .into_iter()
        .collect()
    }

    /// The fill colour: the accent, turning red above 100 %, grey when muted.
    fn fill_color(&self, reading: Reading, normal: [f32; 4]) -> [f32; 4] {
        if reading.muted {
            return self.colors.muted;
        }
        mix(
            normal,
            LOUD,
            (self.heat.position() / 100.0).clamp(0.0, 1.0) as f32,
        )
    }

    /// The level as drawn: as it is up to 200 %; past that, the part above
    /// 100 % is squeezed so the highest level is drawn as 200 % would be,
    /// keeping a 500 % ceiling on screen.
    fn drawn_level(&self) -> f32 {
        let level = self.level.position().max(0.0) as f32;
        let over = (self.config.max as f32 - 100.0).max(100.0);
        if level <= 100.0 {
            level
        } else {
            100.0 + (level - 100.0) * 100.0 / over
        }
    }

    /// Keep clear of strips along the top and bottom edges.
    #[cfg_attr(not(feature = "orb-shell"), allow(dead_code))]
    pub fn set_margins(&mut self, top: i32, bottom: i32) {
        self.top = top.max(0);
        self.bottom = bottom.max(0);
    }

    fn draw_compact(&self, reading: Reading) -> Canvas {
        let colors = &self.colors;
        let level = self.drawn_level();
        let track = TRACK * (level / 100.0).max(1.0);
        let face = font().map(|font| font.label());
        // Room for "200%" so the bar does not jump while the number changes.
        let text_width = face.map_or(34, |face| face.measure("200%")) as f32;
        let (pad, icon, gap) = (16.0, 16.0, 12.0);
        let body = pad + icon + gap + track + gap + text_width + pad;
        let width = (body + 2.0 * FILLET).ceil() as i32;
        let height = BAR_HEIGHT;
        let mut canvas = Canvas::new(width, height);
        let (x0, x1, h) = (FILLET, FILLET + body, height as f32);

        let mut background = colors.background;
        background[3] = 0.97;
        fill(&mut canvas, background, |px, py| {
            let mut amount = 0.5 - rounded_rect(px, py, x0, -BAR_RADIUS, x1, h, BAR_RADIUS);
            if px < x0 && py < FILLET {
                let distance = (px - (x0 - FILLET)).hypot(py - FILLET);
                amount = amount.max(distance - FILLET + 0.5);
            }
            if px > x1 && py < FILLET {
                let distance = (px - (x1 + FILLET)).hypot(py - FILLET);
                amount = amount.max(distance - FILLET + 0.5);
            }
            amount
        });

        let middle = h / 2.0;
        let icon_left = x0 + pad;
        speaker(
            &mut canvas,
            (icon_left, middle - icon / 2.0, icon),
            reading,
            colors.text,
        );

        let track_left = icon_left + icon + gap;
        let (t0, t1) = (
            middle - TRACK_THICKNESS / 2.0,
            middle + TRACK_THICKNESS / 2.0,
        );
        let radius = TRACK_THICKNESS / 2.0;
        fill(&mut canvas, colors.track, |px, py| {
            0.5 - rounded_rect(px, py, track_left, t0, track_left + track, t1, radius)
        });
        let filled = track * (level / level.max(100.0)).clamp(0.0, 1.0);
        if filled > 0.5 && !reading.muted {
            let color = self.fill_color(reading, colors.accent);
            let end = track_left + filled.max(TRACK_THICKNESS);
            fill(&mut canvas, color, |px, py| {
                0.5 - rounded_rect(px, py, track_left, t0, end, t1, radius)
            });
        }

        if let (Some(font), Some(face)) = (font(), face) {
            let text = format!("{}%", reading.percent);
            let right = x1 - pad;
            let x = right as i32 - face.measure(&text);
            let baseline = (middle + face.ascent as f32 * 0.36).round() as i32;
            let color = if reading.muted {
                colors.muted
            } else {
                mix(
                    colors.text,
                    LOUD,
                    (self.heat.position() / 100.0).clamp(0.0, 1.0) as f32,
                )
            };
            canvas.text(face, &text, x, baseline, color, font.coverage);
        }
        canvas
    }

    fn draw_expanded(&self, reading: Reading) -> Canvas {
        let level = self.drawn_level();
        let per_segment = 100.0 / SEGMENTS as f32;
        let pitch = SEGMENT_W + SEGMENT_GAP;
        let row_width = SEGMENTS as f32 * pitch - SEGMENT_GAP;
        let row_left = (BOX as f32 - row_width) / 2.0;
        // Segments past the sixteenth, for the level above 100 %.
        let extra = ((level - 100.0).max(0.0) / per_segment).ceil();
        let row_right = row_left + (SEGMENTS as f32 + extra) * pitch - SEGMENT_GAP;
        let width = (row_right + row_left).max(BOX as f32).ceil() as i32;
        let mut canvas = Canvas::new(width, BOX);
        let size = BOX as f32;

        // A dark, translucent square, the same in both themes.
        let backdrop = [0.08, 0.08, 0.09, 0.62];
        let row_top = size - 38.0;
        let row_bottom = row_top + SEGMENT_H;
        fill(&mut canvas, backdrop, |px, py| {
            let square = 0.5 - rounded_rect(px, py, 0.0, 0.0, size, size, BOX_RADIUS);
            // Past the square the row keeps a backdrop of its own: a tongue
            // the same colour, so the segments stay readable on anything.
            let tongue = if extra > 0.0 {
                0.5 - rounded_rect(
                    px,
                    py,
                    size - BOX_RADIUS,
                    row_top - 7.0,
                    row_right + 9.0,
                    row_bottom + 7.0,
                    10.0,
                )
            } else {
                0.0
            };
            square.max(tongue)
        });

        let white = [1.0, 1.0, 1.0, 0.96];
        speaker(&mut canvas, (54.0, 40.0, 92.0), reading, white);

        let lit = self.fill_color(reading, white);
        let dim = [1.0, 1.0, 1.0, 0.16];
        let count = SEGMENTS + extra as u32;
        let shown = if reading.muted { 0.0 } else { level };
        for index in 0..count {
            let left = row_left + index as f32 * pitch;
            let right = left + SEGMENT_W;
            let start = index as f32 * per_segment;
            if index < SEGMENTS {
                fill(&mut canvas, dim, |px, py| {
                    0.5 - rounded_rect(px, py, left, row_top, right, row_bottom, 1.5)
                });
            }
            // A segment fills from the left as the level passes through it.
            let part = ((shown - start) / per_segment).clamp(0.0, 1.0);
            if part > 0.0 {
                let end = left + SEGMENT_W * part;
                fill(&mut canvas, lit, |px, py| {
                    (0.5 - rounded_rect(px, py, left, row_top, right, row_bottom, 1.5))
                        .min(end - px + 0.5)
                });
            }
        }
        canvas
    }
}

/// Step `spring` towards `target`, snapping once settled.
fn settle(spring: &mut Spring, target: f64, dt: f64, config: &SpringConfig) {
    if spring.is_settled(target, config) {
        if spring.position() != target {
            *spring = Spring::new(target);
        }
    } else {
        spring.step(target, dt, config);
    }
}

fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (i, channel) in out.iter_mut().enumerate() {
        *channel = a[i] + (b[i] - a[i]) * t;
    }
    out
}

/// Blend `color` with the coverage a shape gives each pixel centre.
fn fill(canvas: &mut Canvas, color: [f32; 4], coverage: impl Fn(f32, f32) -> f32) {
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            let amount = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
            if amount > 0.0 {
                canvas.blend(x, y, color, amount);
            }
        }
    }
}

/// A speaker in a `size` square at (`left`, `top`): body, cone and up to three
/// sound waves for the level; muted, a small cross in place of the waves.
fn speaker(
    canvas: &mut Canvas,
    (left, top, size): (f32, f32, f32),
    reading: Reading,
    color: [f32; 4],
) {
    let s = size;
    let (cy, half) = (top + s / 2.0, s * 0.16);
    let body = (left, cy - half, left + s * 0.24, cy + half);
    let (neck, mouth) = (left + s * 0.24, left + s * 0.5);
    let flare = s * 0.38;
    let x_min = (left - 1.0).floor().max(0.0) as i32;
    let x_max = ((left + s + 2.0).ceil() as i32).min(canvas.width);
    let y_min = (top - 1.0).floor().max(0.0) as i32;
    let y_max = ((top + s + 2.0).ceil() as i32).min(canvas.height);
    let waves = if reading.muted {
        0
    } else {
        match reading.percent {
            0 => 0,
            1..=33 => 1,
            34..=66 => 2,
            _ => 3,
        }
    };
    let stroke = (s * 0.075).max(1.6);
    for y in y_min..y_max {
        for x in x_min..x_max {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // The body: a small rounded box.
            let mut amount = 0.5 - rounded_rect(px, py, body.0, body.1, body.2, body.3, s * 0.03);
            // The cone: between the neck and the mouth, the half height
            // grows from `half` to `flare`; anti-aliased on every side.
            if px > neck - 1.0 && px < mouth + 1.0 {
                let t = ((px - neck) / (mouth - neck)).clamp(0.0, 1.0);
                let reach = half + (flare - half) * t;
                let slope = ((flare - half) / (mouth - neck)).hypot(1.0);
                let edge = (reach - (py - cy).abs()) / slope;
                let sides = (px - neck + 0.5).min(mouth - px + 0.5);
                amount = amount.max(edge.min(sides).min(s * 0.04 + 0.5));
            }
            // The waves: arcs centred on the mouth, cut to ±48°.
            for wave in 0..waves {
                let radius = s * (0.2 + 0.15 * wave as f32);
                let (dx, dy) = (px - mouth + s * 0.04, py - cy);
                if dx <= 0.0 {
                    continue;
                }
                let ring = stroke / 2.0 - ((dx.hypot(dy)) - radius).abs() + 0.5;
                let angle = dy.atan2(dx).abs();
                let cut = (0.84 - angle) * radius + 0.5;
                amount = amount.max(ring.min(cut));
            }
            // Muted: a cross, as thick as the waves, where they would be.
            if reading.muted {
                let (dx, dy) = ((px - (left + s * 0.78)).abs(), (py - cy).abs());
                let reach = s * 0.11;
                // Distance to the diagonal from the centre to (reach, reach).
                let t = ((dx + dy) / 2.0).min(reach);
                let distance = (dx - t).hypot(dy - t);
                amount = amount.max(stroke / 2.0 - distance + 0.5);
            }
            let amount = amount.clamp(0.0, 1.0);
            if amount > 0.0 {
                canvas.blend(x, y, color, amount);
            }
        }
    }
}

/// Start the worker that talks to the sound server.
fn start_worker() -> (Sender<Job>, Receiver<Result<Reading, String>>) {
    let (jobs, inbox) = channel::<Job>();
    let (outbox, answers) = channel();
    let spawned = std::thread::Builder::new()
        .name("veryon-volume".into())
        .spawn(move || {
            while let Ok(first) = inbox.recv() {
                // Presses that piled up while the last change ran become one.
                let mut batch = vec![first];
                batch.extend(inbox.try_iter());
                if outbox.send(apply(&batch)).is_err() {
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the volume worker");
    }
    (jobs, answers)
}

/// Net effect of a batch of presses: the change in percent and whether mute
/// flips (an odd number of mute presses).
fn net(batch: &[Job]) -> (i64, bool) {
    let mut delta = 0i64;
    let mut flips = false;
    for job in batch {
        match job.op {
            VolumeOp::Up => delta += i64::from(job.step),
            VolumeOp::Down => delta -= i64::from(job.step),
            VolumeOp::Mute => flips = !flips,
        }
    }
    (delta, flips)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Server {
    PipeWire,
    PulseAudio,
}

fn server(backend: AudioBackend) -> Option<Server> {
    match backend {
        AudioBackend::Pipewire => Some(Server::PipeWire),
        AudioBackend::Pulseaudio => Some(Server::PulseAudio),
        AudioBackend::Auto if super::on_path("wpctl") => Some(Server::PipeWire),
        AudioBackend::Auto if super::on_path("pactl") => Some(Server::PulseAudio),
        AudioBackend::Auto => None,
    }
}

fn apply(batch: &[Job]) -> Result<Reading, String> {
    let Some(last) = batch.last() else {
        return Err("no change".into());
    };
    let server = server(last.backend).ok_or_else(|| {
        if crate::notify::portuguese() {
            "Instale wpctl (PipeWire) ou pactl (PulseAudio)".to_string()
        } else {
            "Install wpctl (PipeWire) or pactl (PulseAudio)".to_string()
        }
    })?;
    let (delta, flip) = net(batch);
    match server {
        Server::PipeWire => {
            const SINK: &str = "@DEFAULT_AUDIO_SINK@";
            if delta != 0 {
                let limit = format!("{:.2}", f64::from(last.max) / 100.0);
                let change = format!("{}%{}", delta.abs(), if delta > 0 { '+' } else { '-' });
                run("wpctl", &["set-volume", "-l", &limit, SINK, &change])?;
                // Changing the level brings the sound back.
                run("wpctl", &["set-mute", SINK, "0"])?;
            }
            if flip {
                run("wpctl", &["set-mute", SINK, "toggle"])?;
            }
            parse_wpctl(&run("wpctl", &["get-volume", SINK])?)
                .ok_or_else(|| "wpctl: unexpected answer".to_string())
        }
        Server::PulseAudio => {
            const SINK: &str = "@DEFAULT_SINK@";
            if delta != 0 {
                // pactl has no ceiling of its own: work out the level here.
                let now = parse_pactl_volume(&run("pactl", &["get-sink-volume", SINK])?)
                    .ok_or_else(|| "pactl: unexpected answer".to_string())?;
                let target = clamp_level(now, delta, last.max);
                run("pactl", &["set-sink-volume", SINK, &format!("{target}%")])?;
                run("pactl", &["set-sink-mute", SINK, "0"])?;
            }
            if flip {
                run("pactl", &["set-sink-mute", SINK, "toggle"])?;
            }
            let percent = parse_pactl_volume(&run("pactl", &["get-sink-volume", SINK])?)
                .ok_or_else(|| "pactl: unexpected answer".to_string())?;
            let muted = parse_pactl_mute(&run("pactl", &["get-sink-mute", SINK])?).unwrap_or(false);
            Ok(Reading { percent, muted })
        }
    }
}

/// The default output's level and mute, read now (the glass shell's
/// control centre).
#[cfg(feature = "orb-shell")]
pub(super) fn read_volume(backend: AudioBackend) -> Option<Reading> {
    match server(backend)? {
        Server::PipeWire => {
            parse_wpctl(&run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).ok()?)
        }
        Server::PulseAudio => {
            const SINK: &str = "@DEFAULT_SINK@";
            let percent = parse_pactl_volume(&run("pactl", &["get-sink-volume", SINK]).ok()?)?;
            let muted =
                parse_pactl_mute(&run("pactl", &["get-sink-mute", SINK]).ok()?).unwrap_or(false);
            Some(Reading { percent, muted })
        }
    }
}

/// Set the default output's level (percent, already within the maximum)
/// and bring the sound back; or flip mute.
#[cfg(feature = "orb-shell")]
pub(super) fn set_volume(backend: AudioBackend, level: Option<u32>, flip_mute: bool) {
    let Some(server) = server(backend) else {
        return;
    };
    let result = match server {
        Server::PipeWire => {
            const SINK: &str = "@DEFAULT_AUDIO_SINK@";
            let mut result = Ok(String::new());
            if let Some(level) = level {
                let value = format!("{:.2}", f64::from(level) / 100.0);
                result = run("wpctl", &["set-volume", SINK, &value])
                    .and_then(|_| run("wpctl", &["set-mute", SINK, "0"]));
            }
            if flip_mute {
                result = run("wpctl", &["set-mute", SINK, "toggle"]);
            }
            result
        }
        Server::PulseAudio => {
            const SINK: &str = "@DEFAULT_SINK@";
            let mut result = Ok(String::new());
            if let Some(level) = level {
                result = run("pactl", &["set-sink-volume", SINK, &format!("{level}%")])
                    .and_then(|_| run("pactl", &["set-sink-mute", SINK, "0"]));
            }
            if flip_mute {
                result = run("pactl", &["set-sink-mute", SINK, "toggle"]);
            }
            result
        }
    };
    if let Err(error) = result {
        tracing::warn!(%error, "volume");
    }
}

/// `now` changed by `delta` percent, kept within 0 and `max`.
fn clamp_level(now: u32, delta: i64, max: u32) -> u32 {
    (i64::from(now) + delta).clamp(0, i64::from(max)) as u32
}

/// Run a sound server command and return what it printed.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = super::child_command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{program}: {}", message.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `wpctl get-volume`: `Volume: 0.40` or `Volume: 0.40 [MUTED]`.
fn parse_wpctl(text: &str) -> Option<Reading> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let number = rest.split_whitespace().next()?.parse::<f64>().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some(Reading {
        percent: (number * 100.0).round() as u32,
        muted: rest.contains("[MUTED]"),
    })
}

/// `pactl get-sink-volume`: the first channel's percentage in
/// `Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: ...`.
fn parse_pactl_volume(text: &str) -> Option<u32> {
    text.split('/')
        .map(str::trim)
        .find_map(|part| part.strip_suffix('%')?.trim().parse::<u32>().ok())
}

/// `pactl get-sink-mute`: `Mute: yes` or `Mute: no`.
fn parse_pactl_mute(text: &str) -> Option<bool> {
    match text.trim().strip_prefix("Mute:")?.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(op: VolumeOp) -> Job {
        Job {
            op,
            step: 5,
            max: 150,
            backend: AudioBackend::Auto,
        }
    }

    #[test]
    fn wpctl_answers_parse() {
        assert_eq!(
            parse_wpctl("Volume: 0.40\n"),
            Some(Reading {
                percent: 40,
                muted: false
            })
        );
        assert_eq!(
            parse_wpctl("Volume: 1.25 [MUTED]\n"),
            Some(Reading {
                percent: 125,
                muted: true
            })
        );
        assert_eq!(parse_wpctl("nothing"), None);
    }

    #[test]
    fn pactl_answers_parse() {
        let volume = "Volume: front-left: 26214 /  40% / -23,88 dB,   \
                      front-right: 26214 /  40% / -23,88 dB\n        balance 0,00\n";
        assert_eq!(parse_pactl_volume(volume), Some(40));
        assert_eq!(
            parse_pactl_volume("Volume: mono: 98304 / 150% / 10 dB"),
            Some(150)
        );
        assert_eq!(parse_pactl_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_pactl_mute("Mute: no"), Some(false));
        assert_eq!(parse_pactl_volume("garbage"), None);
    }

    #[test]
    fn pactl_levels_stop_at_the_ceiling_and_at_zero() {
        assert_eq!(clamp_level(145, 10, 150), 150);
        assert_eq!(clamp_level(3, -5, 150), 0);
        assert_eq!(clamp_level(40, 5, 150), 45);
    }

    #[test]
    fn piled_up_presses_merge_into_one_change() {
        let batch = [
            job(VolumeOp::Up),
            job(VolumeOp::Up),
            job(VolumeOp::Down),
            job(VolumeOp::Mute),
        ];
        assert_eq!(net(&batch), (5, true));
        assert_eq!(net(&[job(VolumeOp::Mute), job(VolumeOp::Mute)]), (0, false));
    }

    fn shown(percent: u32, muted: bool, style: OsdStyle) -> Osd {
        let mut osd = Osd::default();
        osd.config.style = style;
        osd.reading = Some(Reading { percent, muted });
        osd.level = Spring::new(f64::from(percent));
        osd.heat = Spring::new(osd.heat_target());
        osd
    }

    #[test]
    fn the_expanded_row_runs_out_of_the_square_above_100() {
        let reading = |p| Reading {
            percent: p,
            muted: false,
        };
        let normal = shown(100, false, OsdStyle::Expanded).draw_expanded(reading(100));
        assert_eq!(normal.width, BOX);
        let loud = shown(150, false, OsdStyle::Expanded).draw_expanded(reading(150));
        assert!(loud.width > BOX, "segments past 100 % leave the square");
    }

    #[test]
    fn a_500_ceiling_is_drawn_no_wider_than_200_was() {
        let mut osd = shown(500, false, OsdStyle::Compact);
        osd.config.max = 500;
        assert!(
            (osd.drawn_level() - 200.0).abs() < 0.5,
            "500 % draws as 200 %"
        );
        let mut osd = shown(300, false, OsdStyle::Compact);
        osd.config.max = 500;
        assert!((osd.drawn_level() - 150.0).abs() < 0.5);
        let mut osd = shown(150, false, OsdStyle::Compact);
        osd.config.max = 150;
        assert!(
            (osd.drawn_level() - 150.0).abs() < 0.5,
            "unchanged up to 200"
        );
    }

    #[test]
    fn the_compact_track_stretches_above_100() {
        let reading = |p| Reading {
            percent: p,
            muted: false,
        };
        let normal = shown(80, false, OsdStyle::Compact).draw_compact(reading(80));
        let loud = shown(150, false, OsdStyle::Compact).draw_compact(reading(150));
        assert_eq!(normal.height, BAR_HEIGHT);
        assert!(loud.width > normal.width);
    }

    #[test]
    fn red_only_above_100_and_not_while_muted() {
        assert_eq!(shown(100, false, OsdStyle::Compact).heat_target(), 0.0);
        assert_eq!(shown(105, false, OsdStyle::Compact).heat_target(), 100.0);
        assert_eq!(shown(150, true, OsdStyle::Compact).heat_target(), 0.0);
    }

    /// Pictures to look at: `cargo test -p veryon osd_previews -- --ignored`
    /// writes PNGs to `$VERYON_PREVIEWS` (default `~/.cache/veryon-previews`).
    #[test]
    #[ignore]
    #[cfg(feature = "wallpaper")]
    fn osd_previews() {
        let dir = std::env::var_os("VERYON_PREVIEWS").map_or_else(
            || {
                std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                    .join(".cache/veryon-previews")
            },
            std::path::PathBuf::from,
        );
        std::fs::create_dir_all(&dir).expect("preview folder");
        let palette = veryon_core::ThemeConfig::default().palette();
        for (name, percent, muted, style) in [
            ("compact-40", 40, false, OsdStyle::Compact),
            ("compact-100", 100, false, OsdStyle::Compact),
            ("compact-150", 150, false, OsdStyle::Compact),
            ("compact-mudo", 40, true, OsdStyle::Compact),
            ("expanded-40", 40, false, OsdStyle::Expanded),
            ("expanded-100", 100, false, OsdStyle::Expanded),
            ("expanded-150", 150, false, OsdStyle::Expanded),
            ("expanded-mudo", 40, true, OsdStyle::Expanded),
        ] {
            let mut osd = shown(percent, muted, style);
            osd.restyle(&palette);
            let reading = Reading { percent, muted };
            let canvas = match style {
                OsdStyle::Compact => osd.draw_compact(reading),
                OsdStyle::Expanded => osd.draw_expanded(reading),
            };
            // Over a mid-grey backdrop with some texture, as on a wallpaper.
            let (pad, w, h) = (24u32, canvas.width as u32, canvas.height as u32);
            let mut image = image::RgbaImage::new(w + 2 * pad, h + 2 * pad);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                let shade = 70 + ((x / 12 + y / 12) % 2) as u8 * 14;
                *pixel = image::Rgba([shade, shade + 6, shade + 18, 255]);
            }
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let (b, g, r, a) = (
                        canvas.pixels[i],
                        canvas.pixels[i + 1],
                        canvas.pixels[i + 2],
                        canvas.pixels[i + 3],
                    );
                    let below = image.get_pixel_mut(x + pad, y + pad);
                    let keep = 255 - u16::from(a);
                    for (channel, top) in [(0, r), (1, g), (2, b)] {
                        below[channel] = (u16::from(top) + u16::from(below[channel]) * keep / 255)
                            .min(255) as u8;
                    }
                }
            }
            image
                .save(dir.join(format!("osd-{name}.png")))
                .expect("png");
        }
    }

    #[test]
    fn it_hides_after_the_timeout() {
        let mut osd = shown(50, false, OsdStyle::Compact);
        let start = Instant::now();
        osd.changed_at = Some(start);
        assert_eq!(osd.visible_target(start), 100.0);
        assert_eq!(
            osd.visible_target(start + Duration::from_secs_f64(osd.config.timeout + 0.1)),
            0.0
        );
    }
}

//! Veyron's menu: a small dot in the top-left corner (compact mode) that
//! opens into three bars along the top of the screen (normal mode):
//!
//! - left: the system (host, kernel, uptime) and the latest notifications;
//! - centre: the dashboard (clock, processor, memory, battery, load);
//! - right: power (lock, suspend, restart, shut down, leave Veyron).
//!
//! The dot is elastic: held down it stretches towards the pointer, up to a
//! limit, and released it springs back with a small jelly-like bounce. A
//! click opens the menu, and the bars grow out of the dot. Open bars float up
//! and down a little (`[menu] float`).
//!
//! Everything is drawn on the CPU with the built-in font (`crate::ui`), like
//! the notifications, so it works the same in the lite edition. The loop
//! only wakes for the menu while something moves.

use std::time::{Duration, Instant};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    utils::{Logical, Point, Scale, Transform},
};
use veyron_core::{
    motion::{Spring, SpringConfig},
    MenuConfig, MenuMode, Palette,
};

use super::{SceneElement, ZoomElement};
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face};

/// Distance of the dot and the bars from the screen edges.
const MARGIN: f64 = 6.0;
/// Radius of the dot at rest.
const DOT_RADIUS: f64 = 9.0;
/// Side of the dot's drawing surface; leaves room for stretching.
const DOT_CANVAS: i32 = 72;
/// How far the dot stretches at most, and how much of the drag it follows.
const STRETCH_MAX: f64 = 16.0;
const STRETCH_FOLLOW: f64 = 0.45;
/// A press that moved less than this is a click.
const CLICK_SLOP: f64 = 5.0;
/// Space the notifications leave for the dot above them.
pub const DOT_SPACE: i32 = 30;

/// Bar sizes (logical pixels): preferred width, smallest width, height.
const LEFT_SIZE: (i32, i32, i32) = (300, 210, 214);
const CENTER_SIZE: (i32, i32, i32) = (460, 240, 214);
const RIGHT_SIZE: (i32, i32, i32) = (230, 180, 236);
/// Space between neighbouring bars.
const BAR_GAP: f64 = 10.0;
const BAR_RADIUS: f32 = 18.0;
const PADDING: i32 = 16;
/// Floating: amplitude (pixels) and period (seconds) of the drift.
const FLOAT_AMPLITUDE: f64 = 2.0;
const FLOAT_PERIOD: f64 = 3.6;
/// Frames while something moves; the float is gentle enough for 30 Hz.
const FRAME: Duration = Duration::from_millis(16);
const FLOAT_FRAME: Duration = Duration::from_millis(33);
/// The dashboard refreshes this often while open.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// A second click within this time confirms restart and shut down.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// Power rows in the right bar.
const ROW_HEIGHT: i32 = 34;
const ROWS_TOP: i32 = 48;

/// Jelly: stiff and lightly damped, so it overshoots a little.
const JELLY: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 13.0,
    mass: 1.0,
};
/// Opening and closing: quick, with a hint of overshoot.
const OPEN: SpringConfig = SpringConfig {
    stiffness: 260.0,
    damping: 24.0,
    mass: 1.0,
};

/// What a click in the menu asks the compositor to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Lock,
    Suspend,
    Reboot,
    PowerOff,
    Logout,
}

impl MenuAction {
    const ALL: [MenuAction; 5] = [
        MenuAction::Lock,
        MenuAction::Suspend,
        MenuAction::Reboot,
        MenuAction::PowerOff,
        MenuAction::Logout,
    ];

    fn label(self, pt: bool) -> &'static str {
        match (self, pt) {
            (MenuAction::Lock, true) => "Bloquear",
            (MenuAction::Lock, false) => "Lock",
            (MenuAction::Suspend, true) => "Suspender",
            (MenuAction::Suspend, false) => "Suspend",
            (MenuAction::Reboot, true) => "Reiniciar",
            (MenuAction::Reboot, false) => "Restart",
            (MenuAction::PowerOff, true) => "Desligar",
            (MenuAction::PowerOff, false) => "Shut down",
            (MenuAction::Logout, true) => "Sair do Veyron",
            (MenuAction::Logout, false) => "Leave Veyron",
        }
    }

    /// Actions that end the session need a second click.
    fn needs_confirmation(self) -> bool {
        matches!(
            self,
            MenuAction::Reboot | MenuAction::PowerOff | MenuAction::Logout
        )
    }
}

/// What a pointer press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Not on the menu: the press goes on to windows.
    Missed,
    /// Handled by the menu (the dot, a bar).
    Taken,
}

/// Which bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Center,
    Right,
}

const SIDES: [Side; 3] = [Side::Left, Side::Center, Side::Right];

/// A bar's picture and where it sits when fully open.
#[derive(Debug)]
struct Bar {
    side: Side,
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
}

/// Readings shown by the dashboard.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    pub cpu_percent: Option<f64>,
    pub memory: Option<(u64, u64)>,
    pub battery: Option<(u8, bool)>,
    pub uptime_secs: Option<u64>,
    pub load: Option<String>,
    pub host: String,
    pub kernel: String,
    pub clock: String,
    pub date: String,
}

/// Veyron's menu.
#[derive(Debug)]
pub struct Menu {
    config: MenuConfig,
    open: bool,
    /// 0 (closed, inside the dot) to 100 (fully open).
    expand: Spring,
    /// Where the stretched tip of the dot is, relative to its centre.
    stretch: (Spring, Spring),
    /// The pointer that went down on the dot, and whether it dragged.
    pressed: Option<(Point<f64, Logical>, bool)>,
    pointer: Option<Point<f64, Logical>>,
    hovered: Option<MenuAction>,
    confirm: Option<(MenuAction, Instant)>,
    output: (i32, i32),
    palette: Option<Palette>,
    dot: MemoryRenderBuffer,
    dot_dirty: bool,
    bars: Vec<Bar>,
    bars_dirty: bool,
    stats: Stats,
    cpu_before: Option<(u64, u64)>,
    sampled: Option<Instant>,
    notes: Vec<(String, Instant)>,
    started: Instant,
    last_tick: Instant,
}

impl Default for Menu {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            config: MenuConfig::default(),
            open: false,
            expand: Spring::new(0.0),
            stretch: (Spring::new(0.0), Spring::new(0.0)),
            pressed: None,
            pointer: None,
            hovered: None,
            confirm: None,
            output: (1920, 1080),
            palette: None,
            dot: empty_buffer(),
            dot_dirty: true,
            bars: Vec::new(),
            bars_dirty: true,
            stats: Stats::default(),
            cpu_before: None,
            sampled: None,
            notes: Vec::new(),
            started: now,
            last_tick: now,
        }
    }
}

fn empty_buffer() -> MemoryRenderBuffer {
    MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None)
}

impl Menu {
    /// Apply `[menu]`. Normal mode opens the bars; compact folds them.
    pub fn configure(&mut self, config: MenuConfig) {
        let changed = config != self.config;
        self.config = config;
        if changed {
            self.open = config.mode == MenuMode::Normal;
            self.bars_dirty = true;
        }
    }

    /// Open or fold the menu (the `menu` action).
    pub fn toggle(&mut self) {
        if self.enabled() {
            self.open = !self.open;
            self.confirm = None;
            self.bars_dirty = true;
        }
    }

    /// Whether the menu is open (or opening).
    pub fn is_open(&self) -> bool {
        self.enabled() && self.open
    }

    pub fn enabled(&self) -> bool {
        self.config.mode != MenuMode::Off
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.palette = Some(palette.clone());
        self.dot_dirty = true;
        self.bars_dirty = true;
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        let output = (width.max(1), height.max(1));
        if output != self.output {
            self.output = output;
            self.bars_dirty = true;
        }
    }

    /// Remember a notification for the left bar.
    pub fn note(&mut self, title: &str, now: Instant) {
        self.notes.insert(0, (title.to_string(), now));
        self.notes.truncate(4);
        self.bars_dirty = true;
    }

    fn progress(&self) -> f64 {
        (self.expand.position() / 100.0).clamp(0.0, 1.1)
    }

    fn dot_center(&self) -> Point<f64, Logical> {
        Point::from((MARGIN + DOT_RADIUS, MARGIN + DOT_RADIUS))
    }

    /// Where each bar's top-left corner sits when open (before floating).
    fn bar_origin(&self, side: Side) -> Point<f64, Logical> {
        let (x, _) = bar_layout(self.output.0)[side as usize];
        Point::from((x, MARGIN))
    }

    fn float_offset(&self, index: usize, now: Instant) -> f64 {
        if !self.config.float || self.progress() < 0.99 {
            return 0.0;
        }
        let t = now.duration_since(self.started).as_secs_f64();
        FLOAT_AMPLITUDE * (t * std::f64::consts::TAU / FLOAT_PERIOD + index as f64 * 1.4).sin()
    }

    fn springs_moving(&self) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
        !self.expand.is_settled(target, &OPEN)
            || (self.pressed.is_none()
                && (!self.stretch.0.is_settled(0.0, &JELLY)
                    || !self.stretch.1.is_settled(0.0, &JELLY)))
    }

    /// Advance the animations and refresh the dashboard. Returns whether a
    /// frame must be drawn.
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.enabled() {
            return false;
        }
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.05);
        self.last_tick = now;
        let mut redraw = false;

        let target = if self.open { 100.0 } else { 0.0 };
        if !self.expand.is_settled(target, &OPEN) {
            self.expand.step(target, dt, &OPEN);
            if self.expand.is_settled(target, &OPEN) {
                self.expand.set_position(target);
            }
            redraw = true;
        }
        if self.pressed.is_none() {
            for spring in [&mut self.stretch.0, &mut self.stretch.1] {
                if !spring.is_settled(0.0, &JELLY) {
                    spring.step(0.0, dt, &JELLY);
                    if spring.is_settled(0.0, &JELLY) {
                        spring.set_position(0.0);
                    }
                    self.dot_dirty = true;
                }
            }
        }
        if let Some((_, at)) = self.confirm {
            if now.duration_since(at) > CONFIRM_FOR {
                self.confirm = None;
                self.bars_dirty = true;
            }
        }
        if self.open
            && self
                .sampled
                .is_none_or(|at| now.duration_since(at) >= SAMPLE_EVERY)
        {
            self.sample(now);
        }
        if self.open && self.config.float {
            redraw = true;
        }
        if self.dot_dirty {
            self.redraw_dot();
            redraw = true;
        }
        if self.bars_dirty && self.progress() > 0.0 || self.bars_dirty && self.open {
            self.redraw_bars(now);
            redraw = true;
        }
        redraw
    }

    /// How long the loop may sleep before the menu needs another frame.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if !self.enabled() {
            return None;
        }
        if self.springs_moving() || self.pressed.is_some() {
            return Some(FRAME);
        }
        if self.open && self.config.float {
            return Some(FLOAT_FRAME);
        }
        if self.open {
            let since = self
                .sampled
                .map_or(SAMPLE_EVERY, |at| now.duration_since(at));
            return Some(SAMPLE_EVERY.saturating_sub(since));
        }
        None
    }

    fn sample(&mut self, now: Instant) {
        let mut stats = read_stats(&mut self.cpu_before);
        stats.cpu_percent = stats.cpu_percent.or(self.stats.cpu_percent);
        if stats != self.stats {
            self.stats = stats;
            self.bars_dirty = true;
        }
        self.sampled = Some(now);
    }

    /// The bar under `point`, with the point relative to the bar.
    fn bar_at(&self, point: Point<f64, Logical>, now: Instant) -> Option<(Side, f64, f64)> {
        if self.progress() < 0.95 {
            return None;
        }
        self.bars.iter().enumerate().find_map(|(index, bar)| {
            let origin = self.bar_origin(bar.side);
            let (x, y) = (
                point.x - origin.x,
                point.y - origin.y - self.float_offset(index, now),
            );
            (x >= 0.0 && y >= 0.0 && x < f64::from(bar.size.0) && y < f64::from(bar.size.1))
                .then_some((bar.side, x, y))
        })
    }

    fn on_dot(&self, point: Point<f64, Logical>) -> bool {
        let center = self.dot_center();
        (point.x - center.x).hypot(point.y - center.y) <= DOT_RADIUS + 6.0
    }

    fn action_at(&self, point: Point<f64, Logical>, now: Instant) -> Option<MenuAction> {
        let (side, _, y) = self.bar_at(point, now)?;
        if side != Side::Right {
            return None;
        }
        let row = ((y - f64::from(ROWS_TOP)) / f64::from(ROW_HEIGHT)).floor();
        (row >= 0.0)
            .then(|| MenuAction::ALL.get(row as usize).copied())
            .flatten()
    }

    /// The pointer moved. Returns whether a frame must be drawn.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        if !self.enabled() {
            return false;
        }
        self.pointer = Some(point);
        if let Some((start, moved)) = self.pressed {
            // Stretch towards the pointer, with resistance and a limit.
            let (dx, dy) = (
                (point.x - start.x) * STRETCH_FOLLOW,
                (point.y - start.y) * STRETCH_FOLLOW,
            );
            let length = dx.hypot(dy);
            let scale = if length > STRETCH_MAX {
                STRETCH_MAX / length
            } else {
                1.0
            };
            self.stretch.0.set_position(dx * scale);
            self.stretch.1.set_position(dy * scale);
            let dragged = moved || (point.x - start.x).hypot(point.y - start.y) > CLICK_SLOP;
            self.pressed = Some((start, dragged));
            self.dot_dirty = true;
            return true;
        }
        let hovered = self.action_at(point, now);
        if hovered != self.hovered {
            self.hovered = hovered;
            self.bars_dirty = true;
            return true;
        }
        false
    }

    /// A button went down at `point`.
    pub fn press(&mut self, point: Point<f64, Logical>, now: Instant) -> Press {
        if !self.enabled() {
            return Press::Missed;
        }
        if self.on_dot(point) {
            self.pressed = Some((point, false));
            return Press::Taken;
        }
        if self.bar_at(point, now).is_some() {
            return Press::Taken;
        }
        // A click elsewhere folds a compact menu away.
        if self.open && self.config.mode == MenuMode::Compact {
            self.open = false;
            self.confirm = None;
        }
        Press::Missed
    }

    /// A button came up at `point`. Returns an action to carry out.
    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<MenuAction> {
        if let Some((_, dragged)) = self.pressed.take() {
            // Let go: the stretch springs back from where it is.
            self.dot_dirty = true;
            if !dragged {
                self.open = !self.open;
                self.confirm = None;
                self.bars_dirty = true;
            }
            return None;
        }
        let action = self.action_at(point, now)?;
        if action.needs_confirmation()
            && self
                .confirm
                .is_none_or(|(asked, at)| asked != action || now.duration_since(at) > CONFIRM_FOR)
        {
            self.confirm = Some((action, now));
            self.bars_dirty = true;
            return None;
        }
        self.confirm = None;
        self.open = self.config.mode == MenuMode::Normal;
        self.bars_dirty = true;
        Some(action)
    }

    /// Render elements, front to back.
    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        if !self.enabled() {
            return Vec::new();
        }
        let mut elements = Vec::new();
        let progress = self.progress();
        let center = self.dot_center();
        if progress > 0.01 {
            // The bars grow out of the dot: scaled around its centre.
            let origin = center.to_physical_precise_round(1.0);
            let scale = progress.clamp(0.05, 1.05);
            for (index, bar) in self.bars.iter().enumerate() {
                let open = self.bar_origin(bar.side);
                let location = Point::from((open.x, open.y + self.float_offset(index, now)));
                let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    location.to_physical(1.0),
                    &bar.buffer,
                    Some(progress.min(1.0) as f32),
                    None,
                    None,
                    Kind::Unspecified,
                ) else {
                    continue;
                };
                elements.push(ZoomElement::from(RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(
                        SceneElement::from(element),
                        origin,
                        Scale::from(scale),
                    ),
                    (0, 0),
                    Relocate::Relative,
                )));
            }
        }
        let half = f64::from(DOT_CANVAS) / 2.0;
        if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Logical>::from((center.x - half, center.y - half)).to_physical(1.0),
            &self.dot,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            elements.insert(0, ZoomElement::from(SceneElement::from(element)));
        }
        elements
    }

    fn colors(&self) -> Colors {
        Colors::from_palette(self.palette.as_ref())
    }

    /// The dot, stretched towards its tip: an ellipse along the stretch
    /// whose area stays roughly that of the dot at rest.
    fn redraw_dot(&mut self) {
        self.dot_dirty = false;
        let colors = self.colors();
        let mut canvas = Canvas::new(DOT_CANVAS, DOT_CANVAS);
        let (sx, sy) = (self.stretch.0.position(), self.stretch.1.position());
        let length = sx.hypot(sy);
        let (ux, uy) = if length > 0.01 {
            (sx / length, sy / length)
        } else {
            (1.0, 0.0)
        };
        let major = DOT_RADIUS + length / 2.0;
        let minor = (DOT_RADIUS * DOT_RADIUS / major).max(DOT_RADIUS * 0.55);
        let c = f64::from(DOT_CANVAS) / 2.0;
        let (cx, cy) = (c + sx / 2.0, c + sy / 2.0);
        let fill = if self.open { colors.accent } else { colors.dot };
        for y in 0..DOT_CANVAS {
            for x in 0..DOT_CANVAS {
                let (px, py) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let along = px * ux + py * uy;
                let across = -px * uy + py * ux;
                let normalized = ((along / major).powi(2) + (across / minor).powi(2)).sqrt();
                let distance = (normalized - 1.0) * minor;
                canvas.blend(x, y, colors.ring, (1.5 - distance).clamp(0.0, 1.0) as f32);
                canvas.blend(x, y, fill, (0.5 - distance).clamp(0.0, 1.0) as f32);
            }
        }
        self.dot = MemoryRenderBuffer::from_slice(
            &canvas.pixels,
            Fourcc::Argb8888,
            (DOT_CANVAS, DOT_CANVAS),
            1,
            Transform::Normal,
            None,
        );
    }

    fn redraw_bars(&mut self, now: Instant) {
        self.bars_dirty = false;
        let Some(font) = font() else {
            return;
        };
        let colors = self.colors();
        let pt = crate::notify::portuguese();
        let body = &font.faces[0];
        let title = &font.faces[font.faces.len() - 1];
        let layout = bar_layout(self.output.0);
        self.bars = SIDES
            .iter()
            .map(|side| {
                let height = match side {
                    Side::Left => LEFT_SIZE.2,
                    Side::Center => CENTER_SIZE.2,
                    Side::Right => RIGHT_SIZE.2,
                };
                let size = (layout[*side as usize].1, height);
                let mut canvas = Canvas::new(size.0, size.1);
                panel(&mut canvas, &colors);
                let draw = Draw {
                    canvas: &mut canvas,
                    body,
                    title,
                    coverage: font.coverage,
                    colors: &colors,
                };
                match side {
                    Side::Left => self.draw_left(draw, pt, now),
                    Side::Center => self.draw_center(draw, pt),
                    Side::Right => self.draw_right(draw, pt),
                }
                Bar {
                    side: *side,
                    buffer: MemoryRenderBuffer::from_slice(
                        &canvas.pixels,
                        Fourcc::Argb8888,
                        size,
                        1,
                        Transform::Normal,
                        None,
                    ),
                    size,
                }
            })
            .collect();
    }

    fn draw_left(&self, mut draw: Draw<'_>, pt: bool, now: Instant) {
        let width = draw.canvas.width - PADDING * 2;
        let mut y = PADDING + draw.title.ascent;
        draw.title_text(if pt { "Sistema" } else { "System" }, y);
        y += draw.title.line_height + 4;
        let uptime = self.stats.uptime_secs.map(|secs| format_duration(secs, pt));
        for (label, value) in [
            (
                if pt { "Máquina" } else { "Host" },
                Some(self.stats.host.clone()),
            ),
            ("Kernel", Some(self.stats.kernel.clone())),
            (if pt { "Ligado há" } else { "Up for" }, uptime),
        ] {
            let Some(value) = value.filter(|value| !value.is_empty()) else {
                continue;
            };
            draw.pair(label, &value, y, width);
            y += draw.body.line_height + 2;
        }
        y += 10;
        draw.title_text(
            if pt {
                "Notificações"
            } else {
                "Notifications"
            },
            y,
        );
        y += draw.title.line_height;
        if self.notes.is_empty() {
            draw.muted(if pt { "Nada por aqui" } else { "Nothing here" }, y, width);
        }
        for (text, at) in &self.notes {
            let age = format_age(now.duration_since(*at).as_secs(), pt);
            draw.pair(text, &age, y, width);
            y += draw.body.line_height + 2;
        }
    }

    fn draw_center(&self, mut draw: Draw<'_>, pt: bool) {
        let width = draw.canvas.width - PADDING * 2;
        let mut y = PADDING + draw.title.ascent;
        let heading = if self.stats.clock.is_empty() {
            if pt { "Painel" } else { "Dashboard" }.to_string()
        } else {
            format!("{}  ·  {}", self.stats.clock, self.stats.date)
        };
        draw.title_text(&heading, y);
        y += draw.title.line_height + 10;
        let cpu = self.stats.cpu_percent.map(|percent| percent / 100.0);
        let memory = self
            .stats
            .memory
            .map(|(used, total)| used as f64 / total.max(1) as f64);
        let memory_text = self
            .stats
            .memory
            .map(|(used, total)| format!("{:.1} / {:.1} GB", gib(used), gib(total)));
        let battery = self
            .stats
            .battery
            .map(|(percent, _)| f64::from(percent) / 100.0);
        let battery_text = self.stats.battery.map(|(percent, charging)| {
            let state = match (charging, pt) {
                (true, true) => " · carregando",
                (true, false) => " · charging",
                _ => "",
            };
            format!("{percent}%{state}")
        });
        let cpu_text = self
            .stats
            .cpu_percent
            .map(|percent| format!("{percent:.0}%"));
        let rows = [
            (if pt { "Processador" } else { "Processor" }, cpu, cpu_text),
            (if pt { "Memória" } else { "Memory" }, memory, memory_text),
            (
                if pt { "Bateria" } else { "Battery" },
                battery,
                battery_text,
            ),
        ];
        for (label, fraction, text) in rows {
            let Some(fraction) = fraction else {
                continue;
            };
            draw.pair(label, text.as_deref().unwrap_or(""), y, width);
            y += 8;
            draw.meter(PADDING, y, width, 8, fraction);
            y += 8 + draw.body.line_height + 4;
        }
        if let Some(load) = &self.stats.load {
            draw.pair(if pt { "Carga" } else { "Load" }, load, y, width);
        }
    }

    fn draw_right(&self, mut draw: Draw<'_>, pt: bool) {
        let width = draw.canvas.width - PADDING * 2;
        draw.title_text(
            if pt { "Energia" } else { "Power" },
            PADDING + draw.title.ascent,
        );
        for (index, action) in MenuAction::ALL.iter().enumerate() {
            let top = ROWS_TOP + index as i32 * ROW_HEIGHT;
            let confirming = self.confirm.is_some_and(|(asked, _)| asked == *action);
            if self.hovered == Some(*action) || confirming {
                let fill = if confirming {
                    draw.colors.danger
                } else {
                    draw.colors.hover
                };
                draw.pill(PADDING - 6, top + 2, width + 12, ROW_HEIGHT - 4, fill);
            }
            let label = if confirming {
                if pt {
                    "Clique de novo para confirmar"
                } else {
                    "Click again to confirm"
                }
            } else {
                action.label(pt)
            };
            let baseline = top + (ROW_HEIGHT + draw.body.ascent) / 2 - 2;
            let color = if confirming {
                draw.colors.on_danger
            } else {
                draw.colors.text
            };
            let label = ellipsize(draw.body, label, width);
            draw.canvas
                .text(draw.body, &label, PADDING, baseline, color, draw.coverage);
        }
    }
}

/// Colours of the menu, from the Material palette.
#[derive(Debug, Clone, Copy)]
struct Colors {
    background: [f32; 4],
    border: [f32; 4],
    accent: [f32; 4],
    dot: [f32; 4],
    ring: [f32; 4],
    text: [f32; 4],
    muted: [f32; 4],
    track: [f32; 4],
    hover: [f32; 4],
    danger: [f32; 4],
    on_danger: [f32; 4],
}

impl Colors {
    fn from_palette(palette: Option<&Palette>) -> Self {
        let role =
            |name: &str, fallback: [f32; 4]| palette.and_then(|p| p.rgba(name)).unwrap_or(fallback);
        let mut background = role("surface_container", [0.13, 0.12, 0.15, 1.0]);
        background[3] = 0.97;
        let text = role("on_surface", [0.9, 0.88, 0.91, 1.0]);
        let mut hover = text;
        hover[3] = 0.12;
        let mut ring = role("primary", [0.81, 0.74, 1.0, 1.0]);
        ring[3] = 0.35;
        Self {
            background,
            border: role("outline_variant", [0.3, 0.3, 0.33, 1.0]),
            accent: role("primary", [0.81, 0.74, 1.0, 1.0]),
            dot: role("primary_container", [0.3, 0.24, 0.46, 1.0]),
            ring,
            text,
            muted: role("on_surface_variant", text),
            track: role("surface_container_highest", [0.21, 0.2, 0.23, 1.0]),
            hover,
            danger: role("error_container", [0.58, 0.0, 0.04, 1.0]),
            on_danger: role("on_error_container", [1.0, 0.85, 0.84, 1.0]),
        }
    }
}

/// A bar's background: a rounded panel with a thin border.
fn panel(canvas: &mut Canvas, colors: &Colors) {
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let outer = (0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, BAR_RADIUS)).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = (0.5 - rounded_rect(px, py, 1.0, 1.0, w - 1.0, h - 1.0, BAR_RADIUS - 1.0))
                .clamp(0.0, 1.0);
            canvas.blend(x, y, colors.border, outer - inner);
            canvas.blend(x, y, colors.background, inner);
        }
    }
}

/// Text and shapes on one bar.
struct Draw<'a> {
    canvas: &'a mut Canvas,
    body: &'a Face,
    title: &'a Face,
    coverage: &'static [u8],
    colors: &'a Colors,
}

impl Draw<'_> {
    fn title_text(&mut self, text: &str, baseline: i32) {
        let text = ellipsize(self.title, text, self.canvas.width - PADDING * 2);
        self.canvas.text(
            self.title,
            &text,
            PADDING,
            baseline,
            self.colors.text,
            self.coverage,
        );
    }

    fn muted(&mut self, text: &str, baseline: i32, width: i32) {
        let text = ellipsize(self.body, text, width);
        self.canvas.text(
            self.body,
            &text,
            PADDING,
            baseline,
            self.colors.muted,
            self.coverage,
        );
    }

    /// `label` on the left, `value` right-aligned.
    fn pair(&mut self, label: &str, value: &str, baseline: i32, width: i32) {
        let value_width = self.body.measure(value).min(width / 2);
        let value = ellipsize(self.body, value, value_width.max(1));
        let label = ellipsize(self.body, label, width - value_width - 8);
        self.canvas.text(
            self.body,
            &label,
            PADDING,
            baseline,
            self.colors.muted,
            self.coverage,
        );
        let right = PADDING + width - self.body.measure(&value);
        self.canvas.text(
            self.body,
            &value,
            right,
            baseline,
            self.colors.text,
            self.coverage,
        );
    }

    fn pill(&mut self, x: i32, y: i32, w: i32, h: i32, color: [f32; 4]) {
        let radius = h as f32 / 2.0;
        let (x0, y0, x1, y1) = (x as f32, y as f32, (x + w) as f32, (y + h) as f32);
        for py in y..y + h {
            for px in x..x + w {
                let coverage = (0.5
                    - rounded_rect(px as f32 + 0.5, py as f32 + 0.5, x0, y0, x1, y1, radius))
                .clamp(0.0, 1.0);
                self.canvas.blend(px, py, color, coverage);
            }
        }
    }

    /// A rounded meter, `fraction` filled with the accent colour.
    fn meter(&mut self, x: i32, y: i32, w: i32, h: i32, fraction: f64) {
        self.pill(x, y, w, h, self.colors.track);
        let filled = ((f64::from(w) * fraction.clamp(0.0, 1.0)).round() as i32).max(h);
        self.pill(x, y, filled, h, self.colors.accent);
    }
}

/// Left edge and width of the left, centre and right bars on an output
/// `width` pixels wide. The centre bar shrinks first, then the side bars,
/// down to their smallest widths, so the three never overlap.
fn bar_layout(width: i32) -> [(f64, i32); 3] {
    let start = MARGIN + DOT_RADIUS * 2.0 + BAR_GAP;
    let end = f64::from(width) - MARGIN;
    let mut widths = [LEFT_SIZE.0, CENTER_SIZE.0, RIGHT_SIZE.0];
    let minimums = [LEFT_SIZE.1, CENTER_SIZE.1, RIGHT_SIZE.1];
    let room = (end - start - 2.0 * BAR_GAP).max(0.0) as i32;
    for index in [1, 0, 2] {
        let total: i32 = widths.iter().sum();
        if total <= room {
            break;
        }
        widths[index] = (widths[index] - (total - room)).max(minimums[index]);
    }
    let left = start;
    let right = end - f64::from(widths[2]);
    // The centre bar centres on the screen when it can, else between the
    // other two.
    let centered = (f64::from(width) - f64::from(widths[1])) / 2.0;
    let center = centered
        .max(left + f64::from(widths[0]) + BAR_GAP)
        .min(right - BAR_GAP - f64::from(widths[1]));
    [(left, widths[0]), (center, widths[1]), (right, widths[2])]
}

fn gib(kib: u64) -> f64 {
    kib as f64 / 1024.0 / 1024.0
}

fn format_duration(secs: u64, pt: bool) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    match (days, pt) {
        (0, _) => format!("{hours}h {minutes:02}min"),
        (_, true) => format!("{days}d {hours}h"),
        (_, false) => format!("{days}d {hours}h"),
    }
}

fn format_age(secs: u64, pt: bool) -> String {
    match (secs, pt) {
        (0..=59, true) => "agora".into(),
        (0..=59, false) => "now".into(),
        (60..=3599, true) => format!("há {} min", secs / 60),
        (60..=3599, false) => format!("{} min ago", secs / 60),
        (_, true) => format!("há {} h", secs / 3600),
        (_, false) => format!("{} h ago", secs / 3600),
    }
}

/// Read the dashboard's numbers from `/proc` and `/sys`. `cpu_before` keeps
/// the previous processor counters, since usage is a difference over time.
fn read_stats(cpu_before: &mut Option<(u64, u64)>) -> Stats {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let cpu_now = parse_cpu(&read("/proc/stat"));
    let cpu_percent = match (*cpu_before, cpu_now) {
        (Some((total_a, idle_a)), Some((total_b, idle_b))) if total_b > total_a => {
            let busy = (total_b - total_a).saturating_sub(idle_b.saturating_sub(idle_a));
            Some(busy as f64 * 100.0 / (total_b - total_a) as f64)
        }
        _ => None,
    };
    if cpu_now.is_some() {
        *cpu_before = cpu_now;
    }
    let (clock, date) = local_time();
    Stats {
        cpu_percent,
        memory: parse_meminfo(&read("/proc/meminfo")),
        battery: read_battery(),
        uptime_secs: read("/proc/uptime")
            .split_whitespace()
            .next()
            .and_then(|secs| secs.parse::<f64>().ok())
            .map(|secs| secs as u64),
        load: read("/proc/loadavg")
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
            .into(),
        host: read("/proc/sys/kernel/hostname").trim().to_string(),
        kernel: read("/proc/sys/kernel/osrelease").trim().to_string(),
        clock,
        date,
    }
}

/// Total and idle jiffies of the `cpu` line of `/proc/stat`.
pub fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|value| value.parse().ok())
        .collect();
    let idle = values.get(3)? + values.get(4).copied().unwrap_or(0);
    Some((values.iter().sum(), idle))
}

/// Used and total memory in KiB, from `/proc/meminfo`.
pub fn parse_meminfo(meminfo: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        meminfo
            .lines()
            .find(|line| line.starts_with(name))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    Some((total.saturating_sub(available), total))
}

fn read_battery() -> Option<(u8, bool)> {
    let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = std::fs::read_to_string(path.join("type")).unwrap_or_default();
        if kind.trim() != "Battery" {
            continue;
        }
        let capacity = std::fs::read_to_string(path.join("capacity"))
            .ok()?
            .trim()
            .parse::<u8>()
            .ok()?;
        let status = std::fs::read_to_string(path.join("status")).unwrap_or_default();
        return Some((capacity.min(100), status.trim() == "Charging"));
    }
    None
}

/// The local time and date, as `date` formats them for the user's locale.
fn local_time() -> (String, String) {
    let output = std::process::Command::new("date")
        .arg("+%H:%M|%a %d %b")
        .output();
    let text = output
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default();
    match text.split_once('|') {
        Some((clock, date)) => (clock.to_string(), date.to_string()),
        None => (String::new(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_fit_side_by_side_on_common_screens() {
        for width in [800, 1024, 1366, 1920, 2560] {
            let layout = bar_layout(width);
            for pair in layout.windows(2) {
                let (left, left_width) = pair[0];
                let (right, _) = pair[1];
                assert!(
                    left + f64::from(left_width) + BAR_GAP <= right + 1e-6,
                    "{width}: bars overlap {layout:?}"
                );
            }
            let (last, last_width) = layout[2];
            assert!(
                last + f64::from(last_width) <= f64::from(width),
                "{width}: off screen"
            );
            assert!(
                layout[0].0 > MARGIN + DOT_RADIUS * 2.0,
                "{width}: covers the dot"
            );
        }
        // Wide screens keep the preferred widths and centre the dashboard.
        let wide = bar_layout(1920);
        assert_eq!(wide[1].1, CENTER_SIZE.0);
        assert!((wide[1].0 - f64::from((1920 - CENTER_SIZE.0) / 2)).abs() < 1.0);
    }

    #[test]
    fn processor_and_memory_readings_parse() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(parse_cpu(stat), Some((1000, 850)));
        let meminfo = "MemTotal:       3897000 kB\nMemFree: 1 kB\nMemAvailable:   2897000 kB\n";
        assert_eq!(parse_meminfo(meminfo), Some((1_000_000, 3_897_000)));
        assert_eq!(parse_cpu("nonsense"), None);
        assert_eq!(parse_meminfo("MemTotal: 5 kB\n"), None);
    }

    #[test]
    fn the_dot_stretches_within_its_limit_and_a_click_opens_the_menu() {
        let mut menu = Menu::default();
        let now = Instant::now();
        let center = menu.dot_center();
        assert_eq!(menu.press(center, now), Press::Taken);
        // Drag far away: the stretch is capped.
        menu.pointer_moved(Point::from((center.x + 400.0, center.y)), now);
        let (sx, sy) = (menu.stretch.0.position(), menu.stretch.1.position());
        assert!(
            (sx.hypot(sy) - STRETCH_MAX).abs() < 1e-9,
            "capped at the limit"
        );
        // A drag is not a click: the menu stays closed.
        assert_eq!(menu.release(center, now), None);
        assert!(!menu.open);

        // Released, it springs back past the rest position (the bounce)
        // and settles there.
        let mut overshot = false;
        let mut at = now;
        for _ in 0..200 {
            at += Duration::from_millis(16);
            menu.tick(at);
            overshot |= menu.stretch.0.position() < -0.5;
        }
        assert!(overshot, "the jelly bounce overshoots");
        assert_eq!(menu.stretch.0.position(), 0.0);

        // A press and release without moving is a click: it opens.
        menu.press(center, at);
        assert_eq!(menu.release(center, at), None);
        assert!(menu.open);
    }

    #[test]
    fn power_actions_ask_twice_before_ending_the_session() {
        let mut menu = Menu::default();
        menu.set_output(1366, 768);
        menu.open = true;
        menu.expand.set_position(100.0);
        let now = Instant::now();
        menu.redraw_bars(now);
        let origin = menu.bar_origin(Side::Right);
        let row = |action: MenuAction| {
            let index = MenuAction::ALL
                .iter()
                .position(|a| *a == action)
                .expect("row");
            Point::from((
                origin.x + 30.0,
                origin.y + f64::from(ROWS_TOP + index as i32 * ROW_HEIGHT + ROW_HEIGHT / 2),
            ))
        };
        // Lock acts at once.
        assert_eq!(menu.press(row(MenuAction::Lock), now), Press::Taken);
        assert_eq!(
            menu.release(row(MenuAction::Lock), now),
            Some(MenuAction::Lock)
        );
        // Shutting down needs a second click.
        menu.open = true;
        let point = row(MenuAction::PowerOff);
        menu.press(point, now);
        assert_eq!(menu.release(point, now), None);
        menu.press(point, now);
        assert_eq!(menu.release(point, now), Some(MenuAction::PowerOff));
    }
}

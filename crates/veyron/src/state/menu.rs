//! Veyron's menu: a small dot in the top-left corner (compact mode) that
//! opens into bars along the top of the screen (normal mode). By default:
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
//! The edit mode (the "Edit" button, a long press on the dot, or the
//! `menu-edit` action) changes the composition: drag a bar by its edge to
//! move it (it docks to the screen's edges and to other bars), drop it on
//! another bar to swap the two, drag the corner to resize it, drag a widget
//! to another bar, into empty space for a bar of its own, or to the tray to
//! put it away, create and remove bars, and place your own widgets
//! (`[[menu.widgets]]`). The layout is saved (see `menu_layout`).
//!
//! Everything is drawn on the CPU with the built-in font (`crate::ui`), like
//! the notifications, so it works the same in the lite edition. The loop
//! only wakes for the menu while something moves.

use std::{
    collections::HashMap,
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant},
};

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

use super::menu_layout::{snap, Layout, Rect, Widget, GAP, MARGIN};
use super::{SceneElement, ZoomElement};
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face};

/// Radius of the dot at rest.
const DOT_RADIUS: f64 = 9.0;
/// Side of the dot's drawing surface; leaves room for stretching.
const DOT_CANVAS: i32 = 72;
/// How far the dot stretches at most, and how much of the drag it follows.
const STRETCH_MAX: f64 = 16.0;
const STRETCH_FOLLOW: f64 = 0.45;
/// A press that moved less than this is a click.
const CLICK_SLOP: f64 = 5.0;
/// Holding the dot this long enters the edit mode.
const LONG_PRESS: Duration = Duration::from_millis(550);
/// Space the notifications leave for the dot above them.
#[cfg(not(feature = "orb-shell"))]
pub const DOT_SPACE: i32 = 30;

const BAR_RADIUS: f32 = 18.0;
const PADDING: i32 = 16;
/// Space between two widgets in a bar.
const ROW_GAP: i32 = 10;
/// Height of an empty bar in the edit mode.
const EMPTY_HEIGHT: i32 = 70;
/// Width of a bar made by dropping a widget into empty space.
const NEW_BAR_WIDTH: f64 = 260.0;
/// Edit mode: the remove button and the resize grip, in a bar's corners.
const REMOVE_SIZE: i32 = 22;
const GRIP_SIZE: i32 = 18;
/// The toolbar: height, and distance from the bottom (above the wallpaper
/// picker).
const TOOLBAR_HEIGHT: i32 = 46;
const TOOLBAR_BOTTOM: i32 = 160;
const PILL_HEIGHT: i32 = 30;
/// Floating: amplitude (pixels) and period (seconds) of the drift.
const FLOAT_AMPLITUDE: f64 = 2.0;
const FLOAT_PERIOD: f64 = 3.6;
/// Frames while something moves; the float is gentle enough for 30 Hz.
const FRAME: Duration = Duration::from_millis(16);
const FLOAT_FRAME: Duration = Duration::from_millis(33);
/// While a widget's command runs, look for its output this often.
const POLL: Duration = Duration::from_millis(100);
/// The dashboard refreshes this often while open.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// A second click within this time confirms restart, shut down,
/// hibernate and leaving.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// Power rows.
const ROW_HEIGHT: i32 = 34;
/// Lines of a custom widget's output shown at most.
const CUSTOM_LINES: usize = 3;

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
    /// The sphere's power panel (full edition) only.
    #[cfg(feature = "orb-shell")]
    Hibernate,
}

impl MenuAction {
    const ALL: [MenuAction; 5] = [
        MenuAction::Lock,
        MenuAction::Suspend,
        MenuAction::Reboot,
        MenuAction::PowerOff,
        MenuAction::Logout,
    ];

    pub(super) fn label(self, pt: bool) -> &'static str {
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
            #[cfg(feature = "orb-shell")]
            (MenuAction::Hibernate, true) => "Hibernar",
            #[cfg(feature = "orb-shell")]
            (MenuAction::Hibernate, false) => "Hibernate",
        }
    }

    /// Actions that end the session — or hibernate it — need a second
    /// click. Hibernate fails silently when it cannot run (no swap,
    /// hibernation disabled), so it must never start by accident.
    pub(super) fn needs_confirmation(self) -> bool {
        match self {
            MenuAction::Reboot | MenuAction::PowerOff | MenuAction::Logout => true,
            #[cfg(feature = "orb-shell")]
            MenuAction::Hibernate => true,
            _ => false,
        }
    }
}

/// What a pointer press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Not on the menu: the press goes on to windows.
    Missed,
    /// Handled by the menu (the dot, a bar, the toolbar).
    Taken,
}

/// A widget's place in a drawn bar (pixels from the bar's top).
#[derive(Debug, Clone)]
struct Row {
    widget: Widget,
    top: i32,
    bottom: i32,
    /// Power: where its first action row starts.
    actions_top: i32,
}

/// A bar's picture. `bars[i]` draws `layout.bars[i]`.
#[derive(Debug)]
struct Bar {
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
    rows: Vec<Row>,
}

/// A button or chip in the toolbar.
#[derive(Debug, Clone, PartialEq)]
enum Tool {
    Edit,
    Done,
    NewBar,
    Reset,
    Chip(Widget),
}

/// What a held button is doing.
#[derive(Debug, Clone)]
enum Drag {
    /// The dot: stretching, or (held still) about to enter the edit mode.
    Dot {
        start: Point<f64, Logical>,
        at: Instant,
        moved: bool,
        long: bool,
    },
    /// Moving a bar: the pointer's offset in it and where it would land.
    Bar {
        index: usize,
        grab: (f64, f64),
        start: Point<f64, Logical>,
        moved: bool,
        at: (f64, f64),
    },
    Resize {
        index: usize,
        start: Point<f64, Logical>,
        from: (f64, f64),
    },
    Widget {
        widget: Widget,
        start: Point<f64, Logical>,
        moved: bool,
    },
    Tool(Tool),
    Remove(usize),
    /// A press on a bar outside the edit mode: power actions act on release.
    Plain,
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

/// The latest output of a custom widget's command.
#[derive(Debug, Default)]
struct CustomOutput {
    lines: Vec<String>,
    ran: Option<Instant>,
    running: bool,
}

/// Veyron's menu.
#[derive(Debug)]
pub struct Menu {
    config: MenuConfig,
    open: bool,
    editing: bool,
    /// 0 (closed, inside the dot) to 100 (fully open).
    expand: Spring,
    /// Where the stretched tip of the dot is, relative to its centre.
    stretch: (Spring, Spring),
    drag: Option<Drag>,
    pointer: Option<Point<f64, Logical>>,
    hovered: Option<MenuAction>,
    /// The bar a dragged bar or widget would land in.
    drop_target: Option<usize>,
    confirm: Option<(MenuAction, Instant)>,
    output: (i32, i32),
    palette: Option<Palette>,
    layout: Layout,
    /// Save layout changes to disk (off in tests).
    persist: bool,
    dot: MemoryRenderBuffer,
    dot_dirty: bool,
    bars: Vec<Bar>,
    bars_dirty: bool,
    toolbar: MemoryRenderBuffer,
    toolbar_size: (i32, i32),
    toolbar_items: Vec<(Tool, i32, i32)>,
    chip: Option<(MemoryRenderBuffer, (i32, i32))>,
    stats: Stats,
    cpu_before: Option<(u64, u64)>,
    sampled: Option<Instant>,
    notes: Vec<(String, Instant)>,
    customs: HashMap<String, CustomOutput>,
    custom_sender: Sender<(String, Vec<String>)>,
    custom_receiver: Receiver<(String, Vec<String>)>,
    started: Instant,
    last_tick: Instant,
    /// Full edition: the sphere (`orb`) hosts the menu. The dot is not
    /// drawn and the bars grow out of this point.
    #[cfg(feature = "orb-shell")]
    origin: Option<Point<f64, Logical>>,
}

impl Default for Menu {
    fn default() -> Self {
        let now = Instant::now();
        let output = (1920, 1080);
        let (custom_sender, custom_receiver) = channel();
        Self {
            config: MenuConfig::default(),
            open: false,
            editing: false,
            expand: Spring::new(0.0),
            stretch: (Spring::new(0.0), Spring::new(0.0)),
            drag: None,
            pointer: None,
            hovered: None,
            drop_target: None,
            confirm: None,
            output,
            palette: None,
            layout: Layout::default_for(output.0, bars_start()),
            persist: false,
            dot: empty_buffer(),
            dot_dirty: true,
            bars: Vec::new(),
            bars_dirty: true,
            toolbar: empty_buffer(),
            toolbar_size: (1, 1),
            toolbar_items: Vec::new(),
            chip: None,
            stats: Stats::default(),
            cpu_before: None,
            sampled: None,
            notes: Vec::new(),
            customs: HashMap::new(),
            custom_sender,
            custom_receiver,
            started: now,
            last_tick: now,
            #[cfg(feature = "orb-shell")]
            origin: None,
        }
    }
}

pub(super) fn empty_buffer() -> MemoryRenderBuffer {
    MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None)
}

pub(super) fn buffer_from(canvas: &Canvas) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        &canvas.pixels,
        Fourcc::Argb8888,
        (canvas.width, canvas.height),
        1,
        Transform::Normal,
        None,
    )
}

/// Where the default left bar begins: after the dot.
#[cfg(not(feature = "orb-shell"))]
fn bars_start() -> f64 {
    MARGIN + DOT_RADIUS * 2.0 + GAP
}

/// Where the default left bar begins: after the sphere (its default size
/// and sway).
#[cfg(feature = "orb-shell")]
fn bars_start() -> f64 {
    MARGIN + 4.0 + veyron_core::OrbConfig::default().radius * 2.0 + 4.0 + GAP
}

impl Menu {
    /// Use the layout saved by the edit mode, and save changes from now on.
    pub fn load_layout(&mut self) {
        self.persist = true;
        if let Some(mut layout) = Layout::load() {
            layout.retain_customs(&self.custom_names());
            self.layout = layout;
            self.bars_dirty = true;
        }
    }

    /// Apply `[menu]`. Normal mode opens the bars; compact folds them.
    pub fn configure(&mut self, config: MenuConfig) {
        if config == self.config {
            return;
        }
        let mode_changed = config.mode != self.config.mode;
        self.config = config;
        if mode_changed {
            self.open = self.config.mode == MenuMode::Normal;
            if !self.open {
                self.editing = false;
            }
        }
        let names = self.custom_names();
        self.layout.retain_customs(&names);
        self.customs.retain(|name, _| names.contains(name));
        self.bars_dirty = true;
    }

    fn custom_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for widget in &self.config.widgets {
            if !widget.name.is_empty() && !names.contains(&widget.name) {
                names.push(widget.name.clone());
            }
        }
        names
    }

    /// Open or fold the menu (the `menu` action; the sphere does this in the
    /// full edition).
    #[cfg_attr(feature = "orb-shell", allow(dead_code))]
    pub fn toggle(&mut self) {
        if self.enabled() {
            self.set_open(!self.open);
        }
    }

    /// Enter or leave the edit mode (the `menu-edit` action).
    pub fn toggle_edit(&mut self) {
        if !self.enabled() {
            return;
        }
        if self.editing {
            self.finish_editing();
        } else {
            self.editing = true;
            self.open = true;
            self.bars_dirty = true;
        }
    }

    fn finish_editing(&mut self) {
        self.editing = false;
        self.drag = None;
        self.drop_target = None;
        self.chip = None;
        self.bars_dirty = true;
        self.save_layout();
    }

    pub(super) fn set_open(&mut self, open: bool) {
        self.open = open;
        self.confirm = None;
        if !open && self.editing {
            self.finish_editing();
        }
        self.bars_dirty = true;
        self.dot_dirty = true;
    }

    fn save_layout(&self) {
        if self.persist && self.layout.custom {
            self.layout.save();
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
            if !self.layout.custom {
                self.layout = Layout::default_for(output.0, bars_start());
            }
            self.bars_dirty = true;
        }
    }

    /// Remember a notification for the notifications widget.
    pub fn note(&mut self, title: &str, now: Instant) {
        self.notes.insert(0, (title.to_string(), now));
        self.notes.truncate(4);
        self.bars_dirty = true;
    }

    fn progress(&self) -> f64 {
        (self.expand.position() / 100.0).clamp(0.0, 1.1)
    }

    fn dot_center(&self) -> Point<f64, Logical> {
        #[cfg(feature = "orb-shell")]
        if let Some(origin) = self.origin {
            return origin;
        }
        Point::from((MARGIN + DOT_RADIUS, MARGIN + DOT_RADIUS))
    }

    /// Bar `index` on screen (before floating): the layout's place, or
    /// where a drag would put it, kept on the screen.
    fn bar_rect(&self, index: usize) -> Rect {
        let Some(spec) = self.layout.bars.get(index) else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let (w, h) = self.bars.get(index).map_or((spec.width, 0.0), |bar| {
            (f64::from(bar.size.0), f64::from(bar.size.1))
        });
        let (x, y) = match &self.drag {
            Some(Drag::Bar {
                index: dragged, at, ..
            }) if *dragged == index => *at,
            _ => (spec.x, spec.y),
        };
        let (sw, sh) = (f64::from(self.output.0), f64::from(self.output.1));
        (
            x.clamp(0.0, (sw - w).max(0.0)),
            y.clamp(0.0, (sh - h).max(0.0)),
            w,
            h,
        )
    }

    /// Whether bar `index` shows: empty bars only in the edit mode.
    fn bar_visible(&self, index: usize) -> bool {
        self.editing || self.bars.get(index).is_some_and(|bar| !bar.rows.is_empty())
    }

    fn float_offset(&self, index: usize, now: Instant) -> f64 {
        if !self.config.float || self.editing || self.progress() < 0.99 {
            return 0.0;
        }
        let t = now.duration_since(self.started).as_secs_f64();
        FLOAT_AMPLITUDE * (t * std::f64::consts::TAU / FLOAT_PERIOD + index as f64 * 1.4).sin()
    }

    /// The order bars are drawn in, front first: a dragged bar on top.
    fn bar_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.bars.len()).collect();
        if let Some(Drag::Bar { index, .. } | Drag::Resize { index, .. }) = &self.drag {
            if let Some(at) = order.iter().position(|i| i == index) {
                let dragged = order.remove(at);
                order.insert(0, dragged);
            }
        }
        order
    }

    fn springs_moving(&self) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
        let pressing_dot = matches!(self.drag, Some(Drag::Dot { .. }));
        !self.expand.is_settled(target, &OPEN)
            || (!pressing_dot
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
        let mut long_press = false;
        if let Some(Drag::Dot {
            at, moved, long, ..
        }) = &mut self.drag
        {
            if !*moved && !*long && now.duration_since(*at) >= LONG_PRESS {
                *long = true;
                long_press = true;
            }
        } else {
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
        if long_press {
            // Held still: the edit mode. A small squash says so.
            self.editing = true;
            self.open = true;
            self.stretch.1.set_position(4.0);
            self.dot_dirty = true;
            self.bars_dirty = true;
        }
        if let Some((_, at)) = self.confirm {
            if now.duration_since(at) > CONFIRM_FOR {
                self.confirm = None;
                self.bars_dirty = true;
            }
        }
        if self.open {
            if self
                .sampled
                .is_none_or(|at| now.duration_since(at) >= SAMPLE_EVERY)
            {
                self.sample(now);
            }
            self.run_customs(now);
        }
        while let Ok((name, lines)) = self.custom_receiver.try_recv() {
            let output = self.customs.entry(name).or_default();
            output.running = false;
            if output.lines != lines {
                output.lines = lines;
                self.bars_dirty = true;
            }
        }
        if self.open && self.config.float && !self.editing {
            redraw = true;
        }
        if self.dot_dirty {
            self.redraw_dot();
            redraw = true;
        }
        if self.bars_dirty && (self.open || self.progress() > 0.0) {
            self.redraw_bars(now);
            redraw = true;
        }
        redraw
    }

    /// Start the custom widgets whose time has come.
    fn run_customs(&mut self, now: Instant) {
        let shown: Vec<String> = self
            .layout
            .bars
            .iter()
            .flat_map(|bar| bar.widgets.iter())
            .filter_map(|widget| match widget {
                Widget::Custom(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        for widget in &self.config.widgets {
            if !shown.contains(&widget.name) {
                continue;
            }
            let output = self.customs.entry(widget.name.clone()).or_default();
            let every = Duration::from_secs(widget.every.max(1));
            if output.running || output.ran.is_some_and(|at| now.duration_since(at) < every) {
                continue;
            }
            output.running = true;
            output.ran = Some(now);
            let (name, command) = (widget.name.clone(), widget.command.clone());
            let sender = self.custom_sender.clone();
            let spawned = std::thread::Builder::new()
                .name("veyron-widget".into())
                .spawn(move || {
                    let lines = std::process::Command::new("sh")
                        .arg("-c")
                        .arg(&command)
                        .stdin(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .output()
                        .map(|output| {
                            String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .map(str::trim_end)
                                .filter(|line| !line.trim().is_empty())
                                .take(CUSTOM_LINES)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let _ = sender.send((name, lines));
                });
            if spawned.is_err() {
                output.running = false;
            }
        }
    }

    /// How long the loop may sleep before the menu needs another frame.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if !self.enabled() {
            return None;
        }
        if self.springs_moving() || self.drag.is_some() {
            return Some(FRAME);
        }
        if self.open && self.config.float && !self.editing {
            return Some(FLOAT_FRAME);
        }
        if self.customs.values().any(|output| output.running) {
            return Some(POLL);
        }
        if self.open {
            let since = self
                .sampled
                .map_or(SAMPLE_EVERY, |at| now.duration_since(at));
            let mut wait = SAMPLE_EVERY.saturating_sub(since);
            for widget in &self.config.widgets {
                if let Some(ran) = self.customs.get(&widget.name).and_then(|output| output.ran) {
                    let every = Duration::from_secs(widget.every.max(1));
                    wait = wait.min(every.saturating_sub(now.duration_since(ran)));
                }
            }
            return Some(wait);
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

    /// The bar under `point` (front first), with the point relative to it.
    fn bar_at(&self, point: Point<f64, Logical>, now: Instant) -> Option<(usize, f64, f64)> {
        if self.progress() < 0.95 {
            return None;
        }
        self.bar_order().into_iter().find_map(|index| {
            if !self.bar_visible(index) {
                return None;
            }
            let (bx, by, w, h) = self.bar_rect(index);
            let (x, y) = (point.x - bx, point.y - by - self.float_offset(index, now));
            (x >= 0.0 && y >= 0.0 && x < w && y < h).then_some((index, x, y))
        })
    }

    /// Like `bar_at`, leaving out bar `skip` (the one being dragged).
    fn other_bar_at(&self, point: Point<f64, Logical>, skip: usize) -> Option<usize> {
        (0..self.bars.len()).find(|&index| {
            if index == skip || !self.bar_visible(index) {
                return false;
            }
            let (x, y, w, h) = self.bar_rect(index);
            point.x >= x && point.y >= y && point.x < x + w && point.y < y + h
        })
    }

    fn on_dot(&self, point: Point<f64, Logical>) -> bool {
        #[cfg(feature = "orb-shell")]
        if self.origin.is_some() {
            return false;
        }
        let center = self.dot_center();
        (point.x - center.x).hypot(point.y - center.y) <= DOT_RADIUS + 6.0
    }

    fn toolbar_origin(&self) -> Point<f64, Logical> {
        Point::from((
            MARGIN,
            f64::from(self.output.1 - TOOLBAR_BOTTOM - TOOLBAR_HEIGHT),
        ))
    }

    fn on_toolbar(&self, point: Point<f64, Logical>) -> bool {
        if self.progress() < 0.95 {
            return false;
        }
        let origin = self.toolbar_origin();
        let (w, h) = self.toolbar_size;
        point.x >= origin.x
            && point.y >= origin.y
            && point.x < origin.x + f64::from(w)
            && point.y < origin.y + f64::from(h)
    }

    fn tool_at(&self, point: Point<f64, Logical>) -> Option<Tool> {
        if !self.on_toolbar(point) {
            return None;
        }
        let x = (point.x - self.toolbar_origin().x) as i32;
        self.toolbar_items
            .iter()
            .find(|(_, x0, x1)| x >= *x0 && x < *x1)
            .map(|(tool, _, _)| tool.clone())
    }

    fn row_at(&self, index: usize, y: f64) -> Option<&Row> {
        let y = y as i32;
        self.bars
            .get(index)?
            .rows
            .iter()
            .find(|row| y >= row.top && y < row.bottom)
    }

    fn action_at(&self, point: Point<f64, Logical>, now: Instant) -> Option<MenuAction> {
        if self.editing {
            return None;
        }
        let (index, _, y) = self.bar_at(point, now)?;
        let row = self.row_at(index, y)?;
        if row.widget != Widget::Power {
            return None;
        }
        let at = ((y - f64::from(row.actions_top)) / f64::from(ROW_HEIGHT)).floor();
        (at >= 0.0)
            .then(|| MenuAction::ALL.get(at as usize).copied())
            .flatten()
    }

    /// Where `widget`, dropped at height `y` in bar `index`, goes.
    fn insertion_index(&self, index: usize, y: f64) -> usize {
        self.bars.get(index).map_or(0, |bar| {
            bar.rows
                .iter()
                .filter(|row| f64::from(row.top + row.bottom) / 2.0 < y)
                .count()
        })
    }

    /// The pointer moved. Returns whether a frame must be drawn.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        if !self.enabled() {
            return false;
        }
        self.pointer = Some(point);
        let moved_far =
            |start: Point<f64, Logical>| (point.x - start.x).hypot(point.y - start.y) > CLICK_SLOP;
        match self.drag.clone() {
            Some(Drag::Dot {
                start,
                at,
                moved,
                long,
            }) => {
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
                self.drag = Some(Drag::Dot {
                    start,
                    at,
                    moved: moved || moved_far(start),
                    long,
                });
                self.dot_dirty = true;
                true
            }
            Some(Drag::Bar {
                index,
                grab,
                start,
                moved,
                ..
            }) => {
                let moved = moved || moved_far(start);
                let (_, _, w, h) = self.bar_rect(index);
                let raw = (point.x - grab.0, point.y - grab.1, w, h);
                let others: Vec<Rect> = (0..self.bars.len())
                    .filter(|&other| other != index && self.bar_visible(other))
                    .map(|other| self.bar_rect(other))
                    .collect();
                let screen = (f64::from(self.output.0), f64::from(self.output.1));
                let at = snap(raw, &others, screen);
                self.drag = Some(Drag::Bar {
                    index,
                    grab,
                    start,
                    moved,
                    at,
                });
                self.set_drop_target(self.other_bar_at(point, index));
                true
            }
            Some(Drag::Resize { index, start, from }) => {
                let width = from.0 + point.x - start.x;
                let height = from.1 + point.y - start.y;
                self.layout.resize(index, width, height);
                self.bars_dirty = true;
                true
            }
            Some(Drag::Widget {
                widget,
                start,
                moved,
            }) => {
                let moved = moved || moved_far(start);
                if moved && self.chip.is_none() {
                    self.chip = self.chip_buffer(&widget);
                }
                self.drag = Some(Drag::Widget {
                    widget,
                    start,
                    moved,
                });
                let target = self.bar_at(point, now).map(|(index, _, _)| index);
                self.set_drop_target(target);
                true
            }
            Some(_) => false,
            None => {
                let hovered = self.action_at(point, now);
                if hovered != self.hovered {
                    self.hovered = hovered;
                    self.bars_dirty = true;
                    return true;
                }
                false
            }
        }
    }

    fn set_drop_target(&mut self, target: Option<usize>) {
        if target != self.drop_target {
            self.drop_target = target;
            self.bars_dirty = true;
        }
    }

    /// A button went down at `point`.
    pub fn press(&mut self, point: Point<f64, Logical>, now: Instant) -> Press {
        if !self.enabled() {
            return Press::Missed;
        }
        if self.on_dot(point) {
            self.drag = Some(Drag::Dot {
                start: point,
                at: now,
                moved: false,
                long: false,
            });
            return Press::Taken;
        }
        if let Some(tool) = self.tool_at(point) {
            self.drag = Some(match tool {
                Tool::Chip(widget) => Drag::Widget {
                    widget,
                    start: point,
                    moved: false,
                },
                tool => Drag::Tool(tool),
            });
            return Press::Taken;
        }
        if self.on_toolbar(point) {
            return Press::Taken;
        }
        if let Some((index, x, y)) = self.bar_at(point, now) {
            self.drag = Some(if self.editing {
                self.edit_press(index, point, x, y)
            } else {
                Drag::Plain
            });
            return Press::Taken;
        }
        // A click elsewhere folds a compact menu away (not while editing).
        if self.open && self.config.mode == MenuMode::Compact && !self.editing {
            self.set_open(false);
        }
        Press::Missed
    }

    /// A press on bar `index` in the edit mode, at `(x, y)` in the bar.
    fn edit_press(&self, index: usize, point: Point<f64, Logical>, x: f64, y: f64) -> Drag {
        let (_, _, w, h) = self.bar_rect(index);
        let (x, y) = (x as i32, y as i32);
        let (w, h) = (w as i32, h as i32);
        if x >= w - REMOVE_SIZE - 6 && y < REMOVE_SIZE + 6 {
            return Drag::Remove(index);
        }
        if x >= w - GRIP_SIZE && y >= h - GRIP_SIZE {
            let spec = &self.layout.bars[index];
            return Drag::Resize {
                index,
                start: point,
                from: (spec.width, f64::from(h)),
            };
        }
        if let Some(row) = self.row_at(index, f64::from(y)) {
            return Drag::Widget {
                widget: row.widget.clone(),
                start: point,
                moved: false,
            };
        }
        let (bx, by, _, _) = self.bar_rect(index);
        Drag::Bar {
            index,
            grab: (point.x - bx, point.y - by),
            start: point,
            moved: false,
            at: (bx, by),
        }
    }

    /// A button came up at `point`. Returns an action to carry out.
    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<MenuAction> {
        let drag = self.drag.take();
        self.drop_target = None;
        self.chip = None;
        match drag {
            Some(Drag::Dot { moved, long, .. }) => {
                // Let go: the stretch springs back from where it is.
                self.dot_dirty = true;
                if !moved && !long {
                    self.set_open(!self.open);
                }
                None
            }
            Some(Drag::Bar {
                index, moved, at, ..
            }) => {
                if moved {
                    match self.other_bar_at(point, index) {
                        Some(other) => self.layout.swap(index, other),
                        None => self.layout.place(index, at.0, at.1),
                    }
                    self.changed();
                }
                None
            }
            Some(Drag::Resize { .. }) => {
                self.changed();
                None
            }
            Some(Drag::Widget { widget, moved, .. }) => {
                if moved {
                    self.drop_widget(widget, point, now);
                }
                self.bars_dirty = true;
                None
            }
            Some(Drag::Tool(tool)) => {
                if self.tool_at(point).as_ref() == Some(&tool) {
                    self.use_tool(tool);
                }
                None
            }
            Some(Drag::Remove(index)) => {
                if self.bar_at(point, now).map(|(at, _, _)| at) == Some(index) {
                    self.layout.remove_bar(index);
                    self.changed();
                }
                None
            }
            Some(Drag::Plain) => self.power(point, now),
            None => None,
        }
    }

    /// The layout changed in the edit mode: redraw and save.
    fn changed(&mut self) {
        self.bars_dirty = true;
        self.redraw_bars(self.last_tick);
        self.save_layout();
    }

    fn drop_widget(&mut self, widget: Widget, point: Point<f64, Logical>, now: Instant) {
        if self.on_toolbar(point) {
            // Back to the tray.
            self.layout.take(&widget);
        } else if let Some((index, _, y)) = self.bar_at(point, now) {
            let at = self.insertion_index(index, y);
            self.layout.insert(widget, index, at);
        } else {
            // Into empty space: a bar of its own, docked if near something.
            let index =
                self.layout
                    .new_bar(point.x - 24.0, point.y - 16.0, NEW_BAR_WIDTH, vec![widget]);
            self.redraw_bars(now);
            let rect = self.bar_rect(index);
            let others: Vec<Rect> = (0..self.bars.len())
                .filter(|&other| other != index && self.bar_visible(other))
                .map(|other| self.bar_rect(other))
                .collect();
            let screen = (f64::from(self.output.0), f64::from(self.output.1));
            let (x, y) = snap(rect, &others, screen);
            self.layout.place(index, x, y);
        }
        self.changed();
    }

    fn use_tool(&mut self, tool: Tool) {
        match tool {
            Tool::Edit => self.toggle_edit(),
            Tool::Done => self.finish_editing(),
            Tool::NewBar => {
                let (w, h) = (f64::from(self.output.0), f64::from(self.output.1));
                self.layout.new_bar(
                    (w - NEW_BAR_WIDTH) / 2.0,
                    h / 3.0,
                    NEW_BAR_WIDTH,
                    Vec::new(),
                );
                self.changed();
            }
            Tool::Reset => {
                if self.persist {
                    Layout::forget();
                }
                self.layout = Layout::default_for(self.output.0, bars_start());
                self.bars_dirty = true;
            }
            Tool::Chip(_) => {}
        }
    }

    /// A click on a power row: act, or ask for a second click first.
    fn power(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<MenuAction> {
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
        let half = f64::from(DOT_CANVAS) / 2.0;
        #[cfg(feature = "orb-shell")]
        let hosted = self.origin.is_some();
        #[cfg(not(feature = "orb-shell"))]
        let hosted = false;
        if hosted {
            // The sphere stands in for the dot.
        } else if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Logical>::from((center.x - half, center.y - half)).to_physical(1.0),
            &self.dot,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            elements.push(ZoomElement::from(SceneElement::from(element)));
        }
        if progress <= 0.01 {
            return elements;
        }
        if let (Some((chip, size)), Some(pointer)) = (&self.chip, self.pointer) {
            let at = Point::<f64, Logical>::from((
                pointer.x - f64::from(size.0) / 2.0,
                pointer.y - f64::from(size.1) / 2.0,
            ));
            if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                at.to_physical(1.0),
                chip,
                Some(0.95),
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(ZoomElement::from(SceneElement::from(element)));
            }
        }
        // The bars and the toolbar grow out of the dot: scaled around its
        // centre while they fade in.
        let origin = center.to_physical_precise_round(1.0);
        let scale = progress.clamp(0.05, 1.05);
        let alpha = progress.min(1.0) as f32;
        let mut grown = |location: Point<f64, Logical>, buffer: &MemoryRenderBuffer| {
            let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location.to_physical(1.0),
                buffer,
                Some(alpha),
                None,
                None,
                Kind::Unspecified,
            ) else {
                return;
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
        };
        grown(self.toolbar_origin(), &self.toolbar);
        for index in self.bar_order() {
            if !self.bar_visible(index) {
                continue;
            }
            let (x, y, _, _) = self.bar_rect(index);
            let location = Point::from((x, y + self.float_offset(index, now)));
            grown(location, &self.bars[index].buffer);
        }
        elements
    }

    /// Full edition: let the sphere host the menu, the bars growing out of
    /// `origin` (where the pointer opened them).
    #[cfg(feature = "orb-shell")]
    pub(super) fn host(&mut self, origin: Point<f64, Logical>) {
        self.origin = Some(origin);
    }

    /// Whether `point` is on an open bar or the toolbar.
    #[cfg(feature = "orb-shell")]
    pub(super) fn contains(&self, point: Point<f64, Logical>, now: Instant) -> bool {
        self.is_open() && (self.bar_at(point, now).is_some() || self.on_toolbar(point))
    }

    #[cfg(feature = "orb-shell")]
    pub(super) fn is_editing(&self) -> bool {
        self.editing
    }

    #[cfg(feature = "orb-shell")]
    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some()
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
        self.dot = buffer_from(&canvas);
    }

    /// Height of `widget` in a bar.
    fn widget_height(&self, widget: &Widget, body: &Face, title: &Face) -> i32 {
        let line = body.line_height + 2;
        match widget {
            Widget::System => title.line_height + 4 + 3 * line,
            Widget::Notifications => title.line_height + (self.notes.len().max(1) as i32) * line,
            Widget::Clock => title.line_height + 2,
            Widget::Processor | Widget::Memory | Widget::Battery => body.ascent + 24,
            Widget::Load => line,
            Widget::Power => title.line_height + 6 + MenuAction::ALL.len() as i32 * ROW_HEIGHT,
            Widget::Custom(name) => {
                let lines = self
                    .customs
                    .get(name)
                    .map_or(1, |output| output.lines.len().clamp(1, CUSTOM_LINES));
                title.line_height + lines as i32 * line
            }
        }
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
        let mut bars = Vec::with_capacity(self.layout.bars.len());
        for (index, spec) in self.layout.bars.iter().enumerate() {
            // Where each widget goes, then the bar's size.
            let mut rows = Vec::with_capacity(spec.widgets.len());
            let mut y = PADDING;
            for widget in &spec.widgets {
                let height = self.widget_height(widget, body, title);
                rows.push(Row {
                    widget: widget.clone(),
                    top: y,
                    bottom: y + height,
                    actions_top: y + title.line_height + 6,
                });
                y += height + ROW_GAP;
            }
            let content = if rows.is_empty() {
                EMPTY_HEIGHT
            } else {
                y - ROW_GAP + PADDING
            };
            let size = (
                spec.width.round() as i32,
                content.max(spec.height.round() as i32),
            );
            let mut canvas = Canvas::new(size.0, size.1);
            let highlight = self.editing && self.drop_target == Some(index);
            panel(&mut canvas, &colors, self.editing, highlight);
            let mut draw = Draw {
                canvas: &mut canvas,
                body,
                title,
                coverage: font.coverage,
                colors: &colors,
            };
            if rows.is_empty() {
                let hint = if pt {
                    "Arraste dados para cá"
                } else {
                    "Drag widgets here"
                };
                let width = draw.canvas.width - PADDING * 2;
                draw.muted(hint, (size.1 + body.ascent) / 2 - 2, width);
            }
            for row in &rows {
                self.draw_widget(&mut draw, row, pt, now);
            }
            if self.editing {
                draw.edit_chrome();
            }
            bars.push(Bar {
                buffer: buffer_from(&canvas),
                size,
                rows,
            });
        }
        self.bars = bars;
        self.redraw_toolbar(&colors, pt);
    }

    fn draw_widget(&self, draw: &mut Draw<'_>, row: &Row, pt: bool, now: Instant) {
        let width = draw.canvas.width - PADDING * 2;
        let top = row.top;
        let line = draw.body.line_height + 2;
        match &row.widget {
            Widget::System => {
                let mut y = top + draw.title.ascent;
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
                    let value = value.filter(|value| !value.is_empty()).unwrap_or_default();
                    draw.pair(label, &value, y, width);
                    y += line;
                }
            }
            Widget::Notifications => {
                let mut y = top + draw.title.ascent;
                let heading = if pt {
                    "Notificações"
                } else {
                    "Notifications"
                };
                draw.title_text(heading, y);
                y += draw.title.line_height;
                if self.notes.is_empty() {
                    draw.muted(if pt { "Nada por aqui" } else { "Nothing here" }, y, width);
                }
                for (text, at) in &self.notes {
                    let age = format_age(now.duration_since(*at).as_secs(), pt);
                    draw.pair(text, &age, y, width);
                    y += line;
                }
            }
            Widget::Clock => {
                let heading = if self.stats.clock.is_empty() {
                    if pt { "Painel" } else { "Dashboard" }.to_string()
                } else {
                    format!("{}  ·  {}", self.stats.clock, self.stats.date)
                };
                draw.title_text(&heading, top + draw.title.ascent);
            }
            Widget::Processor | Widget::Memory | Widget::Battery => {
                let (label, fraction, text) = self.meter_reading(&row.widget, pt);
                let baseline = top + draw.body.ascent;
                draw.pair(label, &text, baseline, width);
                draw.meter(PADDING, baseline + 6, width, 8, fraction.unwrap_or(0.0));
            }
            Widget::Load => {
                let load = self.stats.load.clone().unwrap_or_default();
                draw.pair(
                    if pt { "Carga" } else { "Load" },
                    &load,
                    top + draw.body.ascent,
                    width,
                );
            }
            Widget::Power => {
                draw.title_text(
                    if pt { "Energia" } else { "Power" },
                    top + draw.title.ascent,
                );
                for (index, action) in MenuAction::ALL.iter().enumerate() {
                    let row_top = row.actions_top + index as i32 * ROW_HEIGHT;
                    let confirming = self.confirm.is_some_and(|(asked, _)| asked == *action);
                    if !self.editing && (self.hovered == Some(*action) || confirming) {
                        let fill = if confirming {
                            draw.colors.danger
                        } else {
                            draw.colors.hover
                        };
                        draw.pill(PADDING - 6, row_top + 2, width + 12, ROW_HEIGHT - 4, fill);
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
                    let baseline = row_top + (ROW_HEIGHT + draw.body.ascent) / 2 - 2;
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
            Widget::Custom(name) => {
                let mut y = top + draw.title.ascent;
                draw.title_text(name, y);
                y += draw.title.line_height;
                let lines = self
                    .customs
                    .get(name)
                    .map(|output| output.lines.clone())
                    .unwrap_or_default();
                if lines.is_empty() {
                    draw.muted("…", y, width);
                }
                for text in lines {
                    draw.text(&text, y, width);
                    y += line;
                }
            }
        }
    }

    /// Label, filled fraction and text of a meter widget.
    fn meter_reading(&self, widget: &Widget, pt: bool) -> (&'static str, Option<f64>, String) {
        match widget {
            Widget::Processor => (
                if pt { "Processador" } else { "Processor" },
                self.stats.cpu_percent.map(|percent| percent / 100.0),
                self.stats
                    .cpu_percent
                    .map(|percent| format!("{percent:.0}%"))
                    .unwrap_or_default(),
            ),
            Widget::Memory => (
                if pt { "Memória" } else { "Memory" },
                self.stats
                    .memory
                    .map(|(used, total)| used as f64 / total.max(1) as f64),
                self.stats
                    .memory
                    .map(|(used, total)| format!("{:.1} / {:.1} GB", gib(used), gib(total)))
                    .unwrap_or_default(),
            ),
            _ => (
                if pt { "Bateria" } else { "Battery" },
                self.stats
                    .battery
                    .map(|(percent, _)| f64::from(percent) / 100.0),
                self.stats
                    .battery
                    .map(|(percent, charging)| {
                        let state = match (charging, pt) {
                            (true, true) => " · carregando",
                            (true, false) => " · charging",
                            _ => "",
                        };
                        format!("{percent}%{state}")
                    })
                    .unwrap_or_else(|| if pt { "sem bateria" } else { "no battery" }.into()),
            ),
        }
    }

    /// The toolbar: "Edit" while open; in the edit mode "Done", "New bar",
    /// "Reset" and the tray of widgets in no bar.
    fn redraw_toolbar(&mut self, colors: &Colors, pt: bool) {
        let Some(font) = font() else {
            return;
        };
        let face = &font.faces[0];
        let mut tools = Vec::new();
        if self.editing {
            tools.push((Tool::Done, if pt { "Concluir" } else { "Done" }.to_string()));
            tools.push((
                Tool::NewBar,
                if pt { "Nova barra" } else { "New bar" }.to_string(),
            ));
            tools.push((
                Tool::Reset,
                if pt { "Restaurar" } else { "Reset" }.to_string(),
            ));
            for widget in self.layout.unused(&self.custom_names()) {
                let label = format!("+ {}", widget.label(pt));
                tools.push((Tool::Chip(widget), label));
            }
        } else {
            tools.push((
                Tool::Edit,
                if pt { "Editar menu" } else { "Edit menu" }.to_string(),
            ));
        }
        let pad = (TOOLBAR_HEIGHT - PILL_HEIGHT) / 2;
        let widths: Vec<i32> = tools
            .iter()
            .map(|(_, label)| face.measure(label) + 28)
            .collect();
        let total = pad * 2 + widths.iter().sum::<i32>() + 8 * (widths.len() as i32 - 1);
        let width = total
            .min(self.output.0 - (MARGIN as i32) * 2)
            .max(PILL_HEIGHT);
        let mut canvas = Canvas::new(width, TOOLBAR_HEIGHT);
        panel(&mut canvas, colors, false, false);
        let mut items = Vec::new();
        let mut x = pad;
        for ((tool, label), w) in tools.into_iter().zip(widths) {
            if x + w > width - pad {
                break;
            }
            let primary = matches!(tool, Tool::Done | Tool::Edit);
            let chip = matches!(tool, Tool::Chip(_));
            let mut draw = Draw {
                canvas: &mut canvas,
                body: face,
                title: face,
                coverage: font.coverage,
                colors,
            };
            let (fill, text) = if primary {
                (colors.accent, colors.on_accent)
            } else if chip {
                (colors.track, colors.text)
            } else {
                (colors.hover, colors.text)
            };
            draw.pill(x, pad, w, PILL_HEIGHT, fill);
            let baseline = pad + (PILL_HEIGHT + face.ascent) / 2 - 2;
            draw.canvas
                .text(face, &label, x + 14, baseline, text, font.coverage);
            items.push((tool, x, x + w));
            x += w + 8;
        }
        self.toolbar = buffer_from(&canvas);
        self.toolbar_size = (width, TOOLBAR_HEIGHT);
        self.toolbar_items = items;
    }

    /// The pill that follows the pointer while a widget is dragged.
    fn chip_buffer(&self, widget: &Widget) -> Option<(MemoryRenderBuffer, (i32, i32))> {
        let font = font()?;
        let face = &font.faces[0];
        let colors = self.colors();
        let label = widget.label(crate::notify::portuguese());
        let size = (face.measure(&label) + 28, PILL_HEIGHT);
        let mut canvas = Canvas::new(size.0, size.1);
        let mut draw = Draw {
            canvas: &mut canvas,
            body: face,
            title: face,
            coverage: font.coverage,
            colors: &colors,
        };
        draw.pill(0, 0, size.0, size.1, colors.accent);
        let baseline = (size.1 + face.ascent) / 2 - 2;
        canvas.text(face, &label, 14, baseline, colors.on_accent, font.coverage);
        Some((buffer_from(&canvas), size))
    }
}

/// Colours of the menu, from the Material palette.
#[derive(Debug, Clone, Copy)]
pub(super) struct Colors {
    pub(super) background: [f32; 4],
    pub(super) border: [f32; 4],
    pub(super) accent: [f32; 4],
    pub(super) on_accent: [f32; 4],
    pub(super) dot: [f32; 4],
    pub(super) ring: [f32; 4],
    pub(super) text: [f32; 4],
    pub(super) muted: [f32; 4],
    pub(super) track: [f32; 4],
    pub(super) hover: [f32; 4],
    pub(super) danger: [f32; 4],
    pub(super) on_danger: [f32; 4],
}

impl Colors {
    pub(super) fn from_palette(palette: Option<&Palette>) -> Self {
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
            on_accent: role("on_primary", [0.2, 0.12, 0.35, 1.0]),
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

/// A bar's background: a rounded panel with a thin border. In the edit
/// mode the border is the accent colour, thicker on the bar something would
/// be dropped into.
fn panel(canvas: &mut Canvas, colors: &Colors, editing: bool, highlight: bool) {
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    let stroke = match (editing, highlight) {
        (_, true) => 3.0,
        (true, false) => 1.5,
        _ => 1.0,
    };
    let border = if editing {
        colors.accent
    } else {
        colors.border
    };
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let outer = (0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, BAR_RADIUS)).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = (0.5
                - rounded_rect(
                    px,
                    py,
                    stroke,
                    stroke,
                    w - stroke,
                    h - stroke,
                    BAR_RADIUS - stroke,
                ))
            .clamp(0.0, 1.0);
            canvas.blend(x, y, border, outer - inner);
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

    fn text(&mut self, text: &str, baseline: i32, width: i32) {
        let text = ellipsize(self.body, text, width);
        self.canvas.text(
            self.body,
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

    /// Edit mode: a grip at the top (drag the bar), a remove button in the
    /// top-right corner and a resize grip in the bottom-right one.
    fn edit_chrome(&mut self) {
        let (w, h) = (self.canvas.width, self.canvas.height);
        let mut grip = self.colors.muted;
        grip[3] = 0.6;
        self.pill(w / 2 - 18, 5, 36, 4, grip);
        // ×
        let (cx, cy) = (w - REMOVE_SIZE / 2 - 6, REMOVE_SIZE / 2 + 6);
        self.canvas.disc(
            cx as f32,
            cy as f32,
            REMOVE_SIZE as f32 / 2.0,
            self.colors.track,
        );
        self.canvas
            .cross(cx as f32, cy as f32, 4.0, self.colors.text);
        // Resize grip: three short diagonal strokes.
        for step in 0..3 {
            let offset = 5 + step * 4;
            for t in 0..offset {
                let x = w - 5 - t;
                let y = h - 5 - (offset - t);
                self.canvas.blend(x, y, grip, 1.0);
            }
        }
    }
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
pub(super) fn local_time() -> (String, String) {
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

    /// An open menu on a 1366×768 screen, drawn once.
    fn open_menu() -> (Menu, Instant) {
        let mut menu = Menu::default();
        menu.set_output(1366, 768);
        menu.open = true;
        menu.expand.set_position(100.0);
        let now = Instant::now();
        menu.redraw_bars(now);
        (menu, now)
    }

    /// The centre of `widget`'s row on screen.
    fn widget_point(menu: &Menu, widget: &Widget) -> Point<f64, Logical> {
        let (index, row) = menu
            .bars
            .iter()
            .enumerate()
            .find_map(|(index, bar)| {
                bar.rows
                    .iter()
                    .find(|row| row.widget == *widget)
                    .map(|row| (index, row.clone()))
            })
            .expect("widget shown");
        let (x, y, _, _) = menu.bar_rect(index);
        Point::from((x + 40.0, y + f64::from(row.top + row.bottom) / 2.0))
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
    fn holding_the_dot_enters_the_edit_mode() {
        let mut menu = Menu::default();
        let now = Instant::now();
        let center = menu.dot_center();
        menu.press(center, now);
        menu.tick(now + Duration::from_millis(100));
        assert!(!menu.editing);
        menu.tick(now + LONG_PRESS + Duration::from_millis(10));
        assert!(menu.editing && menu.open);
        // Letting go does not fold it again.
        menu.release(center, now + LONG_PRESS + Duration::from_millis(20));
        assert!(menu.editing && menu.open);
    }

    #[test]
    fn power_actions_ask_twice_before_ending_the_session() {
        let (mut menu, now) = open_menu();
        let row = |menu: &Menu, action: MenuAction| {
            let at = MenuAction::ALL
                .iter()
                .position(|a| *a == action)
                .expect("row");
            let (index, row) = menu
                .bars
                .iter()
                .enumerate()
                .find_map(|(index, bar)| {
                    bar.rows
                        .iter()
                        .find(|row| row.widget == Widget::Power)
                        .map(|row| (index, row.clone()))
                })
                .expect("power shown");
            let (x, y, _, _) = menu.bar_rect(index);
            Point::from((
                x + 30.0,
                y + f64::from(row.actions_top + at as i32 * ROW_HEIGHT + ROW_HEIGHT / 2),
            ))
        };
        // Lock acts at once.
        let point = row(&menu, MenuAction::Lock);
        assert_eq!(menu.press(point, now), Press::Taken);
        assert_eq!(menu.release(point, now), Some(MenuAction::Lock));
        // Shutting down needs a second click.
        menu.open = true;
        let point = row(&menu, MenuAction::PowerOff);
        menu.press(point, now);
        assert_eq!(menu.release(point, now), None);
        menu.press(point, now);
        assert_eq!(menu.release(point, now), Some(MenuAction::PowerOff));
    }

    #[test]
    fn editing_separates_a_widget_into_a_bar_of_its_own() {
        let (mut menu, now) = open_menu();
        menu.toggle_edit();
        menu.redraw_bars(now);
        let from = widget_point(&menu, &Widget::Battery);
        assert_eq!(menu.press(from, now), Press::Taken);
        let empty = Point::from((700.0, 450.0));
        menu.pointer_moved(empty, now);
        assert!(
            menu.chip.is_some(),
            "the dragged widget follows the pointer"
        );
        menu.release(empty, now);
        let bar = menu.layout.bars.last().expect("new bar");
        assert_eq!(bar.widgets, vec![Widget::Battery]);
        assert!(!menu.layout.bars[1].widgets.contains(&Widget::Battery));

        // Dropping it on the toolbar puts it back in the tray.
        menu.redraw_bars(now);
        let from = widget_point(&menu, &Widget::Battery);
        menu.press(from, now);
        let tray = menu.toolbar_origin() + Point::from((10.0, 10.0));
        menu.pointer_moved(tray, now);
        menu.release(tray, now);
        assert!(menu.layout.unused(&[]).contains(&Widget::Battery));
        assert!(menu.layout.custom);
    }

    #[test]
    fn dropping_a_bar_on_another_swaps_them() {
        let (mut menu, now) = open_menu();
        menu.toggle_edit();
        menu.redraw_bars(now);
        let (lx, ly, _, _) = menu.bar_rect(0);
        let (rx, ry, rw, _) = menu.bar_rect(2);
        // Grab the left bar by its top edge and drop it on the power bar.
        let grab = Point::from((lx + 60.0, ly + 6.0));
        assert_eq!(menu.press(grab, now), Press::Taken);
        let target = Point::from((rx + rw / 2.0, ry + 60.0));
        menu.pointer_moved(target, now);
        assert_eq!(menu.drop_target, Some(2));
        menu.release(target, now);
        assert_eq!((menu.layout.bars[0].x, menu.layout.bars[0].y), (rx, ry));
        assert_eq!((menu.layout.bars[2].x, menu.layout.bars[2].y), (lx, ly));
    }
}

//! The full edition's desktop shell (`orb-shell` feature): a floating sphere
//! in the top-left corner that the panels grow out of and fold back into.
//!
//! - Compact (minimised) state: only the sphere, swaying and breathing
//!   gently (`[menu.orb] sway`).
//! - Expanded state (`[menu] mode = "normal"`, or the `menu` action): three
//!   pieces hang from the top edge, fused to it with concave corners: the
//!   sphere's own piece on the left, the dashboard handle in the centre and
//!   the clock on the right. Hovering the centre opens the dashboard (the
//!   bars of [`Menu`], edit mode included); hovering the clock opens the
//!   power panel (shut down, restart, hibernate, lock).
//! - A click on the sphere, or a tap of super+shift, opens the second menu:
//!   the entries of `[[menu.orb.items]]`. Nothing is preset there.
//! - A tap of super (with no `behavior.launcher` of your own), or the
//!   pointer resting on the sphere's corner in the expanded state, unrolls
//!   the app launcher out of the sphere ([`launcher`]).
//! - Holding the sphere still enters the dashboard's edit mode, as the dot
//!   of the lite edition does.
//!
//! Everything is drawn on the CPU with the built-in font, like the menu. The
//! sway wakes the loop 25 times a second only while something happens near
//! the sphere: it settles a few seconds later (an idle compositor then
//! sleeps), and stops while a window is in fullscreen.

mod icons;
mod lamp;
mod launcher;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use smithay::{
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
            Kind,
        },
        gles::GlesRenderer,
    },
    utils::{Logical, Physical, Point, Scale},
};
use veyron_core::{
    motion::{Spring, SpringConfig},
    Action, DesktopEntry, MenuConfig, MenuMode, OrbConfig, Palette,
};

use super::menu::{buffer_from, empty_buffer, local_time, Colors, Menu, MenuAction};
use super::menu_layout::MARGIN;
use super::{SceneElement, ZoomElement};
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face};

/// The sphere sways along an ellipse (pixels) and breathes (scale).
const SWAY_X: f64 = 2.5;
const SWAY_Y: f64 = 3.5;
const SWAY_PERIOD: f64 = 4.4;
const BREATHE: f64 = 0.035;
const BREATHE_PERIOD: f64 = 3.1;
/// Frames while the sphere only sways; while something else moves.
const SWAY_FRAME: Duration = Duration::from_millis(40);
/// The sphere sways this long after the last thing that happened near it,
/// then settles in `SWAY_FADE` seconds and holds still. Motion that never
/// ends pulls the eye all day and keeps the compositor awake for nothing.
const SWAY_AWAKE: Duration = Duration::from_secs(6);
const SWAY_FADE: f64 = 0.9;
/// The pointer coming this close (pixels from the sphere's edge) wakes it.
const WAKE_REACH: f64 = 90.0;
/// A press squeezes the sphere a little, so it answers at once.
const PRESS_SCALE: f64 = 0.92;
const FRAME: Duration = Duration::from_millis(16);
/// Stretching the sphere: how far at most, and how much of the drag.
const STRETCH_MAX: f64 = 20.0;
const STRETCH_FOLLOW: f64 = 0.45;
const CLICK_SLOP: f64 = 5.0;
const LONG_PRESS: Duration = Duration::from_millis(550);
/// The pieces hanging from the top edge.
const PILL_HEIGHT: i32 = 34;
const CENTER_WIDTH: i32 = 200;
const CLOCK_WIDTH: i32 = 112;
const FILLET: f32 = 14.0;
const RADIUS: f32 = 20.0;
/// The power panel and the second menu.
const POWER_WIDTH: i32 = 236;
const POWER_HEADER: i32 = 64;
const ROW: i32 = 40;
const SECOND_WIDTH: i32 = 250;
const PADDING: i32 = 14;
/// Leaving a panel closes it after this long (moving back keeps it).
const LEAVE_DELAY: Duration = Duration::from_millis(350);
/// A second click within this time confirms restart and shut down.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// The pointer rests this long on the sphere's corner to open the launcher.
const HOVER_OPEN: Duration = Duration::from_millis(300);

/// Jelly: the sphere springs back after a stretch.
const JELLY: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 13.0,
    mass: 1.0,
};
/// Panels open quickly, with a hint of overshoot...
const OPEN: SpringConfig = SpringConfig {
    stiffness: 300.0,
    damping: 25.0,
    mass: 1.0,
};
/// ...and fold back faster, without one: leaving should never wait.
const CLOSE: SpringConfig = SpringConfig {
    stiffness: 460.0,
    damping: 43.0,
    mass: 1.0,
};

fn panel_spring(open: bool) -> &'static SpringConfig {
    if open {
        &OPEN
    } else {
        &CLOSE
    }
}

/// The power panel, in the order of the specification.
const POWER: [MenuAction; 4] = [
    MenuAction::PowerOff,
    MenuAction::Reboot,
    MenuAction::Hibernate,
    MenuAction::Lock,
];

/// What a pointer press did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrbPress {
    Missed,
    Taken,
}

/// What the compositor must do after a click in the shell.
#[derive(Debug, Clone, PartialEq)]
pub enum OrbOutput {
    Power(MenuAction),
    Action(Action),
    /// Start this application (picked in the launcher).
    Launch(DesktopEntry),
}

#[derive(Debug, Clone)]
enum Held {
    Sphere {
        start: Point<f64, Logical>,
        at: Instant,
        moved: bool,
        long: bool,
    },
    Second(Option<usize>),
    Power(Option<MenuAction>),
    Pill,
    Launcher,
}

/// A panel that grows out of something and folds back into it.
#[derive(Debug)]
struct Panel {
    open: bool,
    grow: Spring,
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
    dirty: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            grow: Spring::new(0.0),
            buffer: empty_buffer(),
            size: (1, 1),
            dirty: true,
        }
    }
}

impl Panel {
    fn target(&self) -> f64 {
        if self.open {
            100.0
        } else {
            0.0
        }
    }

    fn progress(&self) -> f64 {
        (self.grow.position() / 100.0).clamp(0.0, 1.1)
    }

    fn moving(&self) -> bool {
        !self.grow.is_settled(self.target(), panel_spring(self.open))
    }

    /// Advance; returns whether it moved.
    fn step(&mut self, dt: f64) -> bool {
        let target = self.target();
        let spring = panel_spring(self.open);
        if self.grow.is_settled(target, spring) {
            return false;
        }
        self.grow.step(target, dt, spring);
        if self.grow.is_settled(target, spring) {
            self.grow.set_position(target);
        }
        true
    }
}

/// The sphere and its panels.
#[derive(Debug)]
pub struct Orb {
    config: OrbConfig,
    mode: MenuMode,
    /// 0 (only the sphere) to 100 (the three pieces down).
    expand: Spring,
    palette: Option<Palette>,
    output: (i32, i32),
    started: Instant,
    last_tick: Instant,
    /// A fullscreen window: the sphere holds still.
    paused: bool,
    /// The sphere sways until then (see `SWAY_AWAKE`).
    awake_until: Instant,
    /// How much it sways now: 0 (still) to 1, eased in and out.
    sway: f64,
    stretch: (Spring, Spring),
    held: Option<Held>,
    sphere: MemoryRenderBuffer,
    sphere_dirty: bool,
    second: Panel,
    second_hover: Option<usize>,
    power: Panel,
    power_hover: Option<MenuAction>,
    confirm: Option<(MenuAction, Instant)>,
    center_pill: MemoryRenderBuffer,
    clock_pill: MemoryRenderBuffer,
    left_pill: MemoryRenderBuffer,
    pills_dirty: bool,
    clock: (String, String),
    clock_minute: Option<u64>,
    /// The dashboard was opened by hovering the centre.
    dashboard: bool,
    /// The menu's bars are out: they cover the centre and the clock.
    menu_open: bool,
    dashboard_leave: Option<Instant>,
    power_leave: Option<Instant>,
    launcher: launcher::Launcher,
    /// Since when the pointer rests on the sphere's corner.
    corner_since: Option<Instant>,
    launcher_leave: Option<Instant>,
}

impl Default for Orb {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            config: OrbConfig::default(),
            mode: MenuMode::Compact,
            expand: Spring::new(0.0),
            palette: None,
            output: (1920, 1080),
            started: now,
            last_tick: now,
            paused: false,
            awake_until: now + SWAY_AWAKE,
            sway: 0.0,
            stretch: (Spring::new(0.0), Spring::new(0.0)),
            held: None,
            sphere: empty_buffer(),
            sphere_dirty: true,
            second: Panel::default(),
            second_hover: None,
            power: Panel::default(),
            power_hover: None,
            confirm: None,
            center_pill: empty_buffer(),
            clock_pill: empty_buffer(),
            left_pill: empty_buffer(),
            pills_dirty: true,
            clock: (String::new(), String::new()),
            clock_minute: None,
            dashboard: false,
            menu_open: false,
            dashboard_leave: None,
            power_leave: None,
            launcher: launcher::Launcher::default(),
            corner_since: None,
            launcher_leave: None,
        }
    }
}

impl Orb {
    /// Apply `[menu]`. Returns the configuration the hosted [`Menu`] gets:
    /// the sphere decides when its bars open, so it never stays open.
    pub fn configure(&mut self, config: &MenuConfig) -> MenuConfig {
        if config.orb != self.config {
            self.config = config.orb.clone();
            self.sphere_dirty = true;
            self.second.dirty = true;
            self.pills_dirty = true;
        }
        if config.mode != self.mode {
            self.mode = config.mode;
            if self.mode == MenuMode::Off {
                self.second.open = false;
                self.power.open = false;
                self.launcher.set_open(false, false, Instant::now());
            }
        }
        let mut hosted = config.clone();
        if hosted.mode != MenuMode::Off {
            hosted.mode = MenuMode::Compact;
        }
        hosted
    }

    pub fn enabled(&self) -> bool {
        self.mode != MenuMode::Off
    }

    fn expanded(&self) -> bool {
        self.mode == MenuMode::Normal
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.palette = Some(palette.clone());
        self.launcher.restyle(self.colors());
        self.sphere_dirty = true;
        self.second.dirty = true;
        self.power.dirty = true;
        self.pills_dirty = true;
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        let output = (width.max(1), height.max(1));
        if output != self.output {
            self.output = output;
            self.pills_dirty = true;
        }
    }

    /// Hold the sphere still (a window is in fullscreen).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Space the notifications leave for the sphere above them.
    pub fn space(&self) -> i32 {
        (MARGIN + 4.0 + self.config.radius * 2.0 + SWAY_Y + 10.0).ceil() as i32
    }

    /// The `menu` action: the expanded state, or only the sphere.
    pub fn toggle_expanded(&mut self, menu: &mut Menu) {
        self.mode = match self.mode {
            MenuMode::Compact => MenuMode::Normal,
            MenuMode::Normal => MenuMode::Compact,
            MenuMode::Off => return,
        };
        if !self.expanded() {
            self.power.open = false;
            if self.dashboard {
                self.dashboard = false;
                menu.set_open(false);
            }
        }
    }

    /// The `orb-menu` action (a super+shift tap): the second menu.
    pub fn toggle_second(&mut self) {
        if self.enabled() {
            self.wake(Instant::now());
            self.second.open = !self.second.open;
            self.second_hover = None;
            self.sphere_dirty = true;
            if self.second.open {
                self.launcher.set_open(false, false, Instant::now());
            }
        }
    }

    /// The `launcher` action (a super tap): the app launcher.
    pub fn toggle_launcher(&mut self, now: Instant) {
        if self.enabled() {
            self.wake(now);
            self.launcher.toggle(now);
            self.launcher_leave = None;
            if self.launcher.is_open() {
                self.second.open = false;
                self.sphere_dirty = true;
            }
        }
    }

    /// The wheel over the launcher scrolls it. Returns whether it took it.
    pub fn scroll(&mut self, point: Point<f64, Logical>, notches: f64, pixels: f64) -> bool {
        self.enabled() && self.launcher.scroll(point, notches, pixels)
    }

    /// The `menu-edit` action: the dashboard grows out of the sphere.
    pub fn host_at_sphere(&mut self, menu: &mut Menu) {
        self.dashboard = false;
        menu.host(self.rest_center());
    }

    /// Whether the sphere may sway at all.
    fn sway_allowed(&self) -> bool {
        self.enabled() && self.config.sway && !self.paused
    }

    /// Whether the sway needs frames: awake, or still settling.
    fn swaying(&self, now: Instant) -> bool {
        self.sway_allowed() && (self.sway > 0.0 || now < self.awake_until)
    }

    /// Something happened near the sphere: it sways again for a while.
    fn wake(&mut self, now: Instant) {
        self.awake_until = now + SWAY_AWAKE;
    }

    fn rest_center(&self) -> Point<f64, Logical> {
        let at = MARGIN + 4.0 + self.config.radius;
        Point::from((at, at))
    }

    fn seconds(&self, now: Instant) -> f64 {
        now.duration_since(self.started).as_secs_f64()
    }

    fn sphere_center(&self, now: Instant) -> Point<f64, Logical> {
        let rest = self.rest_center();
        let amount = self.sway_amount();
        if amount <= 0.0 {
            return rest;
        }
        let t = self.seconds(now) * std::f64::consts::TAU / SWAY_PERIOD;
        Point::from((
            rest.x + amount * SWAY_X * t.sin(),
            rest.y + amount * SWAY_Y * (2.0 * t).sin() / 2.0,
        ))
    }

    /// The sway's strength, eased so it starts and settles softly.
    fn sway_amount(&self) -> f64 {
        if !self.sway_allowed() {
            return 0.0;
        }
        let s = self.sway.clamp(0.0, 1.0);
        s * s * (3.0 - 2.0 * s)
    }

    /// The sphere's scale: breathing, and squeezed while pressed.
    fn breathe(&self, now: Instant) -> f64 {
        let pressed = match &self.held {
            Some(Held::Sphere { moved: false, .. }) => PRESS_SCALE,
            _ => 1.0,
        };
        let amount = self.sway_amount();
        if amount <= 0.0 {
            return pressed;
        }
        pressed
            * (1.0
                + amount
                    * BREATHE
                    * (self.seconds(now) * std::f64::consts::TAU / BREATHE_PERIOD).sin())
    }

    fn on_sphere(&self, point: Point<f64, Logical>, now: Instant) -> bool {
        let center = self.sphere_center(now);
        (point.x - center.x).hypot(point.y - center.y) <= self.config.radius + 6.0
    }

    fn expand_progress(&self) -> f64 {
        (self.expand.position() / 100.0).clamp(0.0, 1.0)
    }

    /// The canvas side of the sphere: room for the stretch and the glow.
    fn sphere_side(&self) -> i32 {
        (2.0 * (self.config.radius + STRETCH_MAX + 6.0)).ceil() as i32
    }

    // Geometry of the hanging pieces (on screen, when fully down).

    fn center_rect(&self) -> (f64, f64, f64, f64) {
        let x = (f64::from(self.output.0) - f64::from(CENTER_WIDTH)) / 2.0;
        (x, 0.0, f64::from(CENTER_WIDTH), f64::from(PILL_HEIGHT))
    }

    fn clock_rect(&self) -> (f64, f64, f64, f64) {
        let x = f64::from(self.output.0 - CLOCK_WIDTH);
        (x, 0.0, f64::from(CLOCK_WIDTH), f64::from(PILL_HEIGHT))
    }

    fn left_height(&self) -> i32 {
        (self.rest_center().y + self.config.radius + 8.0).ceil() as i32
    }

    fn left_width(&self) -> i32 {
        (self.rest_center().x + self.config.radius + 10.0).ceil() as i32
    }

    fn power_rect(&self) -> (f64, f64, f64, f64) {
        let x = f64::from(self.output.0 - POWER_WIDTH);
        (x, 0.0, f64::from(POWER_WIDTH), f64::from(self.power.size.1))
    }

    fn second_rect(&self) -> (f64, f64, f64, f64) {
        let center = self.rest_center();
        (
            MARGIN,
            center.y + self.config.radius + 12.0,
            f64::from(self.second.size.0),
            f64::from(self.second.size.1),
        )
    }

    fn pieces_down(&self) -> bool {
        self.expanded() && self.expand_progress() > 0.9
    }

    fn second_row_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        if self.second.progress() < 0.95 || self.config.items.is_empty() {
            return None;
        }
        let (x, y, w, h) = self.second_rect();
        if !inside(point, (x, y, w, h)) {
            return None;
        }
        let top = y + f64::from(second_header());
        let index = ((point.y - top) / f64::from(ROW)).floor();
        (index >= 0.0 && (index as usize) < self.config.items.len()).then_some(index as usize)
    }

    fn power_action_at(&self, point: Point<f64, Logical>) -> Option<MenuAction> {
        if self.power.progress() < 0.95 {
            return None;
        }
        let rect = self.power_rect();
        if !inside(point, rect) {
            return None;
        }
        let top = f64::from(POWER_HEADER);
        let index = ((point.y - top) / f64::from(ROW)).floor();
        (index >= 0.0)
            .then(|| POWER.get(index as usize).copied())
            .flatten()
    }

    fn springs_moving(&self) -> bool {
        let target = if self.expanded() { 100.0 } else { 0.0 };
        let pressing = matches!(self.held, Some(Held::Sphere { .. }));
        !self.expand.is_settled(target, &OPEN)
            || self.second.moving()
            || self.power.moving()
            || (!pressing
                && (!self.stretch.0.is_settled(0.0, &JELLY)
                    || !self.stretch.1.is_settled(0.0, &JELLY)))
    }

    /// Advance the animations. Returns whether a frame must be drawn.
    pub fn tick(&mut self, now: Instant, menu: &mut Menu) -> bool {
        if !self.enabled() {
            return false;
        }
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.05);
        self.last_tick = now;
        let mut redraw = false;

        let target = if self.expanded() { 100.0 } else { 0.0 };
        if !self.expand.is_settled(target, &OPEN) {
            self.expand.step(target, dt, &OPEN);
            if self.expand.is_settled(target, &OPEN) {
                self.expand.set_position(target);
            }
            redraw = true;
        }
        redraw |= self.second.step(dt);
        redraw |= self.power.step(dt);
        // The lamp aims at the sphere at rest: the sway is a few pixels,
        // and a steady point keeps the lamp's picture (and texture) one size.
        let center = self.rest_center();
        let top = center.y + self.config.radius + 12.0;
        self.launcher.place(self.output, top, (center.x, center.y));
        redraw |= self.launcher.tick(now, dt);
        // The pointer resting on the sphere's corner opens the launcher;
        // leaving one opened that way closes it.
        if let Some(since) = self.corner_since {
            if now.duration_since(since) >= HOVER_OPEN
                && !self.launcher.is_open()
                && !self.second.open
                && self.held.is_none()
            {
                self.corner_since = None;
                self.launcher.set_open(true, true, now);
                redraw = true;
            }
        }
        if let Some(at) = self.launcher_leave {
            if now.duration_since(at) >= LEAVE_DELAY {
                self.launcher_leave = None;
                if self.launcher.by_hover && !self.launcher.holding() {
                    self.launcher.set_open(false, false, now);
                    redraw = true;
                }
            }
        }

        let mut long_press = false;
        if let Some(Held::Sphere {
            at, moved, long, ..
        }) = &mut self.held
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
                    self.sphere_dirty = true;
                }
            }
        }
        if long_press {
            // Held still: the dashboard's edit mode, out of the sphere.
            self.second.open = false;
            self.host_at_sphere(menu);
            if !menu.is_editing() {
                menu.toggle_edit();
            }
            self.stretch.1.set_position(5.0);
            self.sphere_dirty = true;
            redraw = true;
        }

        // Closing what the pointer left.
        if let Some(at) = self.dashboard_leave {
            if now.duration_since(at) >= LEAVE_DELAY {
                self.dashboard_leave = None;
                if self.dashboard && !menu.is_editing() && !menu.is_dragging() {
                    self.dashboard = false;
                    menu.set_open(false);
                    redraw = true;
                }
            }
        }
        if self.dashboard && !menu.is_open() {
            self.dashboard = false;
        }
        if self.menu_open != menu.is_open() {
            self.menu_open = menu.is_open();
            redraw = true;
        }
        if let Some(at) = self.power_leave {
            if now.duration_since(at) >= LEAVE_DELAY {
                self.power_leave = None;
                if !matches!(self.held, Some(Held::Power(_))) {
                    self.power.open = false;
                    self.confirm = None;
                    redraw = true;
                }
            }
        }
        if let Some((_, at)) = self.confirm {
            if now.duration_since(at) > CONFIRM_FOR {
                self.confirm = None;
                self.power.dirty = true;
            }
        }

        // The clock changes once a minute.
        if self.expanded() || self.power.open {
            let minute = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() / 60);
            if self.clock_minute != Some(minute) {
                self.clock_minute = Some(minute);
                self.clock = local_time();
                self.pills_dirty = true;
                self.power.dirty = true;
            }
        }

        if self.sphere_dirty {
            self.redraw_sphere();
            redraw = true;
        }
        if self.second.dirty && (self.second.open || self.second.progress() > 0.0) {
            self.redraw_second();
            redraw = true;
        }
        if self.power.dirty && (self.power.open || self.power.progress() > 0.0) {
            self.redraw_power();
            redraw = true;
        }
        if self.pills_dirty && (self.expanded() || self.expand_progress() > 0.0) {
            self.redraw_pills();
            redraw = true;
        }
        // The sway eases in while awake and settles once it is not.
        if self.paused {
            self.sway = 0.0;
        } else {
            let target = if self.sway_allowed() && now < self.awake_until {
                1.0
            } else {
                0.0
            };
            if self.sway != target {
                let step = dt / SWAY_FADE;
                self.sway = if target > self.sway {
                    (self.sway + step).min(target)
                } else {
                    (self.sway - step).max(target)
                };
                // The last step back to rest needs its frame too.
                redraw = true;
            }
        }
        if self.sway_amount() > 0.0 {
            redraw = true;
        }
        redraw
    }

    /// How long the loop may sleep before the shell needs another frame.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if !self.enabled() {
            return None;
        }
        if self.springs_moving() || self.held.is_some() {
            return Some(FRAME);
        }
        if let Some(wait) = self.launcher.next_wake() {
            return Some(wait);
        }
        let mut wait: Option<Duration> = None;
        let mut sooner = |candidate: Duration| {
            wait = Some(wait.map_or(candidate, |current| current.min(candidate)));
        };
        if self.swaying(now) {
            sooner(SWAY_FRAME);
        }
        for at in [self.dashboard_leave, self.power_leave, self.launcher_leave]
            .into_iter()
            .flatten()
        {
            sooner(LEAVE_DELAY.saturating_sub(now.duration_since(at)));
        }
        if let Some(since) = self.corner_since {
            sooner(HOVER_OPEN.saturating_sub(now.duration_since(since)));
        }
        if self.confirm.is_some() {
            sooner(Duration::from_millis(500));
        }
        if self.expanded() || self.power.open {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() % 60);
            sooner(Duration::from_secs(60 - seconds));
        }
        wait
    }

    /// The pointer moved. Returns whether a frame must be drawn.
    pub fn pointer_moved(
        &mut self,
        point: Point<f64, Logical>,
        now: Instant,
        menu: &mut Menu,
    ) -> bool {
        if !self.enabled() {
            return false;
        }
        if let Some(Held::Sphere {
            start,
            at,
            moved,
            long,
        }) = self.held.clone()
        {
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
            self.held = Some(Held::Sphere {
                start,
                at,
                moved: moved || (point.x - start.x).hypot(point.y - start.y) > CLICK_SLOP,
                long,
            });
            self.sphere_dirty = true;
            return true;
        }
        let mut redraw = self.launcher.pointer_moved(point, now);

        // The pointer coming near wakes the sphere's sway.
        let center = self.rest_center();
        if (point.x - center.x).hypot(point.y - center.y) <= self.config.radius + WAKE_REACH {
            redraw |= !self.swaying(now);
            self.wake(now);
        }

        // The sphere's corner (expanded state): resting there opens the
        // launcher.
        let on_corner = self.pieces_down() && inside(point, self.left_rect());
        if on_corner {
            if self.corner_since.is_none() && !self.launcher.is_open() {
                self.corner_since = Some(now);
            }
        } else {
            self.corner_since = None;
        }
        if self.launcher.by_hover {
            if on_corner || self.launcher.contains(point) {
                self.launcher_leave = None;
            } else if self.launcher_leave.is_none() {
                self.launcher_leave = Some(now);
            }
        }

        let hover = self.second_row_at(point);
        if hover != self.second_hover {
            self.second_hover = hover;
            self.second.dirty = true;
            redraw = true;
        }
        let hover = self.power_action_at(point);
        if hover != self.power_hover {
            self.power_hover = hover;
            self.power.dirty = true;
            redraw = true;
        }

        if self.pieces_down() {
            // The clock: the power panel comes down while the pointer is on
            // the clock or the panel.
            // (Not while the dashboard's bars cover the clock.)
            let on_power = !menu.is_open()
                && (inside(point, self.clock_rect())
                    || (self.power.open && inside(point, self.power_rect())));
            if on_power {
                self.power_leave = None;
                if !self.power.open {
                    self.power.open = true;
                    self.power.dirty = true;
                    redraw = true;
                }
            } else if self.power.open && self.power_leave.is_none() {
                self.power_leave = Some(now);
            }

            // The centre: the dashboard.
            let on_center = inside(point, self.center_rect());
            if on_center && !menu.is_open() {
                let (x, _, w, h) = self.center_rect();
                menu.host(Point::from((x + w / 2.0, h / 2.0)));
                menu.set_open(true);
                self.dashboard = true;
                redraw = true;
            }
            if self.dashboard {
                if on_center || menu.contains(point, now) {
                    self.dashboard_leave = None;
                } else if self.dashboard_leave.is_none() {
                    self.dashboard_leave = Some(now);
                }
            }
        }
        redraw
    }

    /// A button went down at `point`.
    pub fn press(&mut self, point: Point<f64, Logical>, now: Instant) -> OrbPress {
        if !self.enabled() {
            return OrbPress::Missed;
        }
        if self.launcher.press(point, now) {
            self.held = Some(Held::Launcher);
            return OrbPress::Taken;
        }
        if self.on_sphere(point, now) {
            self.corner_since = None;
            self.wake(now);
            self.held = Some(Held::Sphere {
                start: point,
                at: now,
                moved: false,
                long: false,
            });
            return OrbPress::Taken;
        }
        if self.second.open && self.second.progress() > 0.5 && inside(point, self.second_rect()) {
            self.held = Some(Held::Second(self.second_row_at(point)));
            return OrbPress::Taken;
        }
        if self.power.open && self.power.progress() > 0.5 && inside(point, self.power_rect()) {
            self.held = Some(Held::Power(self.power_action_at(point)));
            return OrbPress::Taken;
        }
        if self.pieces_down()
            && [self.center_rect(), self.clock_rect(), self.left_rect()]
                .into_iter()
                .any(|rect| inside(point, rect))
        {
            self.held = Some(Held::Pill);
            return OrbPress::Taken;
        }
        // A click elsewhere folds the second menu and the launcher away.
        if self.second.open {
            self.second.open = false;
            self.sphere_dirty = true;
        }
        if self.launcher.is_open() {
            self.launcher.set_open(false, false, now);
        }
        OrbPress::Missed
    }

    fn left_rect(&self) -> (f64, f64, f64, f64) {
        (
            0.0,
            0.0,
            f64::from(self.left_width()),
            f64::from(self.left_height()),
        )
    }

    /// Whether the shell holds the pointer button.
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// A button came up at `point`.
    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<OrbOutput> {
        match self.held.take()? {
            Held::Sphere { moved, long, .. } => {
                self.sphere_dirty = true;
                if !moved && !long {
                    self.toggle_second();
                }
                None
            }
            Held::Second(Some(index)) => {
                if self.second_row_at(point) != Some(index) {
                    return None;
                }
                self.second.open = false;
                self.sphere_dirty = true;
                self.config
                    .items
                    .get(index)
                    .and_then(|item| item.parsed_action())
                    .map(OrbOutput::Action)
            }
            Held::Power(Some(action)) => {
                if self.power_action_at(point) != Some(action) {
                    return None;
                }
                if action.needs_confirmation()
                    && self.confirm.is_none_or(|(asked, at)| {
                        asked != action || now.duration_since(at) > CONFIRM_FOR
                    })
                {
                    self.confirm = Some((action, now));
                    self.power.dirty = true;
                    return None;
                }
                self.confirm = None;
                self.power.open = false;
                Some(OrbOutput::Power(action))
            }
            Held::Launcher => self.launcher.release(point, now).map(OrbOutput::Launch),
            Held::Second(None) | Held::Power(None) | Held::Pill => None,
        }
    }

    /// Render elements, front to back.
    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if !self.enabled() {
            return elements;
        }
        let center = self.sphere_center(now);

        // The sphere, breathing around its centre.
        let half = f64::from(self.sphere_side()) / 2.0;
        push(
            &mut elements,
            renderer,
            &self.sphere,
            Point::from((center.x - half, center.y - half)),
            1.0,
            center,
            (self.breathe(now), self.breathe(now)),
        );

        // The second menu grows out of the sphere like a lamp's genie: it
        // widens first, then unrolls downwards.
        let p = self.second.progress();
        if p > 0.01 {
            let (x, y, _, _) = self.second_rect();
            push(
                &mut elements,
                renderer,
                &self.second.buffer,
                Point::from((x, y)),
                p.min(1.0) as f32,
                center,
                (
                    p.min(1.05).powf(0.6).max(0.05),
                    p.powf(1.6).clamp(0.02, 1.05),
                ),
            );
        }

        // The power panel unrolls from the clock.
        let p = self.power.progress();
        if p > 0.01 && self.expand_progress() > 0.01 {
            let (x, _, w, _) = self.power_rect();
            push(
                &mut elements,
                renderer,
                &self.power.buffer,
                Point::from((x - f64::from(FILLET), 0.0)),
                p.min(1.0) as f32,
                Point::from((x + w / 2.0, 0.0)),
                (1.0, p.clamp(0.02, 1.05)),
            );
        }

        // The launcher unrolls out of the sphere, behind it.
        elements.extend(self.launcher.elements(renderer, now));

        // The three pieces slide down from the top edge.
        let e = self.expand_progress();
        if e > 0.01 {
            let drop = |height: i32| -(1.0 - e) * f64::from(height + 4);
            let still = (1.0, 1.0);
            // The bars cover the centre and the clock while they are out.
            let covered = self.menu_open;
            let (cx, _, _, _) = self.center_rect();
            if !covered {
                push(
                    &mut elements,
                    renderer,
                    &self.center_pill,
                    Point::from((cx - f64::from(FILLET), drop(PILL_HEIGHT))),
                    e as f32,
                    Point::from((0.0, 0.0)),
                    still,
                );
            }
            if !covered && self.power.progress() < 0.98 {
                let (kx, _, _, _) = self.clock_rect();
                push(
                    &mut elements,
                    renderer,
                    &self.clock_pill,
                    Point::from((kx - f64::from(FILLET), drop(PILL_HEIGHT))),
                    e as f32,
                    Point::from((0.0, 0.0)),
                    still,
                );
            }
            push(
                &mut elements,
                renderer,
                &self.left_pill,
                Point::from((-f64::from(FILLET + RADIUS), drop(self.left_height()))),
                e as f32,
                Point::from((0.0, 0.0)),
                still,
            );
        }
        elements
    }

    fn colors(&self) -> Colors {
        Colors::from_palette(self.palette.as_ref())
    }

    /// The sphere: a soft pearl lit from the top left (the accent where the
    /// light falls, the container colour in the shade), resting on a soft
    /// shadow, stretched along the drag like the lite edition's dot. The
    /// accent glow around it says the second menu is open.
    fn redraw_sphere(&mut self) {
        self.sphere_dirty = false;
        let colors = self.colors();
        let side = self.sphere_side();
        let mut canvas = Canvas::new(side, side);
        let radius = self.config.radius;
        let (sx, sy) = (self.stretch.0.position(), self.stretch.1.position());
        let length = sx.hypot(sy);
        let (ux, uy) = if length > 0.01 {
            (sx / length, sy / length)
        } else {
            (1.0, 0.0)
        };
        let major = radius + length / 2.0;
        let minor = (radius * radius / major).max(radius * 0.55);
        let c = f64::from(side) / 2.0;
        let (cx, cy) = (c + sx / 2.0, c + sy / 2.0);
        let (lit, shade) = (colors.accent, colors.dot);
        let glow = if self.second.open {
            Some(colors.ring)
        } else {
            None
        };
        // Light from the top left, towards the viewer.
        let light = normalize((-0.45, -0.6, 0.66));
        // Signed distance (pixels, negative inside) to the stretched
        // ellipse, and the normalised position on it.
        let ellipse = |px: f64, py: f64| {
            let along = px * ux + py * uy;
            let across = -px * uy + py * ux;
            let (a, b) = (along / major, across / minor);
            let normalized = a.hypot(b);
            ((normalized - 1.0) * minor, a, b, normalized)
        };
        let shadow = [0.0, 0.0, 0.0, 1.0];
        for y in 0..side {
            for x in 0..side {
                let (px, py) = (f64::from(x) + 0.5 - cx, f64::from(y) + 0.5 - cy);
                let (distance, a, b, normalized) = ellipse(px, py);
                if distance > -1.0 {
                    // A soft shadow below, a little to the right.
                    let (below, _, _, _) = ellipse(px - 0.6, py - 2.2);
                    let fall = 0.34 * (-(below.max(0.0)) / 2.6).exp();
                    canvas.blend(x, y, shadow, fall as f32);
                    if let Some(glow) = glow {
                        let halo = 0.9 * (-(distance.max(0.0)) / 3.5).exp();
                        canvas.blend(x, y, glow, halo as f32);
                    }
                    if distance > 1.0 {
                        continue;
                    }
                }
                // The surface normal of the (stretched) sphere.
                let (u, v) = (a * ux - b * uy, a * uy + b * ux);
                let z = (1.0 - u * u - v * v).max(0.0).sqrt();
                let diffuse = (u * light.0 + v * light.1 + z * light.2).max(0.0);
                // Accent where the light falls, container in the shade.
                let t = (diffuse * diffuse * 0.85).min(1.0);
                // A broad, soft sheen instead of a hard plastic glint.
                let sheen = diffuse.powi(10) * 0.22;
                // The edge darkens a little, so the ball reads round.
                let edge = 1.0 - 0.18 * ((normalized - 0.78).max(0.0) / 0.22);
                let mut color = [0.0f32; 4];
                for (i, channel) in color.iter_mut().take(3).enumerate() {
                    let mixed = f64::from(shade[i]) + (f64::from(lit[i]) - f64::from(shade[i])) * t;
                    *channel = ((mixed * edge) + sheen).min(1.0) as f32;
                }
                color[3] = 1.0;
                canvas.blend(x, y, color, (0.5 - distance).clamp(0.0, 1.0) as f32);
            }
        }
        self.sphere = buffer_from(&canvas);
    }

    fn redraw_second(&mut self) {
        self.second.dirty = false;
        let Some(font) = font() else {
            return;
        };
        let (body, title) = (&font.faces[0], &font.faces[font.faces.len() - 1]);
        let colors = self.colors();
        let pt = crate::notify::portuguese();
        let rows = self.config.items.len() as i32;
        let height = if rows == 0 {
            second_header() + 2 * (body.line_height + 4) + PADDING
        } else {
            second_header() + rows * ROW + PADDING / 2
        };
        let mut canvas = Canvas::new(SECOND_WIDTH, height);
        let (w, h) = (SECOND_WIDTH as f32, height as f32);
        fill(&mut canvas, colors.background, |px, py| {
            0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, RADIUS)
        });
        canvas.text(
            title,
            "Menu",
            PADDING,
            PADDING + title.ascent,
            colors.text,
            font.coverage,
        );
        let inner = SECOND_WIDTH - 2 * PADDING;
        if rows == 0 {
            let lines = if pt {
                ["Opções ainda não definidas.", "Use [[menu.orb.items]]."]
            } else {
                ["No options chosen yet.", "Use [[menu.orb.items]]."]
            };
            for (index, line) in lines.iter().enumerate() {
                let baseline =
                    second_header() + index as i32 * (body.line_height + 4) + body.ascent;
                let text = ellipsize(body, line, inner);
                canvas.text(body, &text, PADDING, baseline, colors.muted, font.coverage);
            }
        }
        for (index, item) in self.config.items.iter().enumerate() {
            let top = second_header() + index as i32 * ROW;
            if self.second_hover == Some(index) {
                hover_row(&mut canvas, colors.hover, top, 0, SECOND_WIDTH);
            }
            let text = ellipsize(body, &item.label, inner);
            let baseline = top + (ROW + body.ascent) / 2 - 2;
            canvas.text(body, &text, PADDING, baseline, colors.text, font.coverage);
        }
        self.second.size = (SECOND_WIDTH, height);
        self.second.buffer = buffer_from(&canvas);
    }

    /// The power panel, hanging from the top right corner: the clock, the
    /// date and the four actions.
    fn redraw_power(&mut self) {
        self.power.dirty = false;
        let Some(font) = font() else {
            return;
        };
        let (body, title) = (&font.faces[0], &font.faces[font.faces.len() - 1]);
        let colors = self.colors();
        let pt = crate::notify::portuguese();
        let height = POWER_HEADER + POWER.len() as i32 * ROW + PADDING / 2;
        let body_width = POWER_WIDTH + RADIUS as i32;
        let mut canvas = hanging(body_width, height, true, false, colors.background);
        let left = FILLET as i32;
        let (clock, date) = &self.clock;
        centered(
            &mut canvas,
            title,
            clock,
            left,
            POWER_WIDTH,
            PADDING + title.ascent,
            colors.text,
            font.coverage,
        );
        centered(
            &mut canvas,
            body,
            date,
            left,
            POWER_WIDTH,
            PADDING + title.line_height + body.ascent + 2,
            colors.muted,
            font.coverage,
        );
        for (index, action) in POWER.iter().enumerate() {
            let top = POWER_HEADER + index as i32 * ROW;
            let asking = self.confirm.is_some_and(|(asked, _)| asked == *action);
            let mut text_color = colors.text;
            if asking {
                hover_row(&mut canvas, colors.danger, top, left, left + POWER_WIDTH);
                text_color = colors.on_danger;
            } else if self.power_hover == Some(*action) {
                hover_row(&mut canvas, colors.hover, top, left, left + POWER_WIDTH);
            }
            let label = if asking {
                if pt {
                    format!("{}? De novo", action.label(true))
                } else {
                    format!("{}? Again", action.label(false))
                }
            } else {
                action.label(pt).to_string()
            };
            let text = ellipsize(body, &label, POWER_WIDTH - 2 * PADDING);
            let baseline = top + (ROW + body.ascent) / 2 - 2;
            canvas.text(
                body,
                &text,
                left + PADDING,
                baseline,
                text_color,
                font.coverage,
            );
        }
        self.power.size = (POWER_WIDTH, height);
        self.power.buffer = buffer_from(&canvas);
    }

    /// The pieces hanging from the top edge.
    fn redraw_pills(&mut self) {
        self.pills_dirty = false;
        let colors = self.colors();
        let Some(font) = font() else {
            return;
        };
        let body = &font.faces[0];
        let (clock, date) = self.clock.clone();

        let mut center = hanging(CENTER_WIDTH, PILL_HEIGHT, true, true, colors.background);
        let baseline = (PILL_HEIGHT + body.ascent) / 2 - 1;
        centered(
            &mut center,
            body,
            &date,
            FILLET as i32,
            CENTER_WIDTH,
            baseline,
            colors.text,
            font.coverage,
        );
        self.center_pill = buffer_from(&center);

        let mut right = hanging(
            CLOCK_WIDTH + RADIUS as i32,
            PILL_HEIGHT,
            true,
            false,
            colors.background,
        );
        centered(
            &mut right,
            body,
            &clock,
            FILLET as i32,
            CLOCK_WIDTH,
            baseline,
            colors.text,
            font.coverage,
        );
        self.clock_pill = buffer_from(&right);

        // The sphere's own piece: hugs the corner, fused to the top edge on
        // its right.
        let left = hanging(
            self.left_width() + RADIUS as i32,
            self.left_height(),
            false,
            true,
            colors.background,
        );
        self.left_pill = buffer_from(&left);
    }
}

/// A picture at `location`, faded to `alpha` and scaled around `origin`.
fn push(
    elements: &mut Vec<ZoomElement>,
    renderer: &mut GlesRenderer,
    buffer: &MemoryRenderBuffer,
    location: Point<f64, Logical>,
    alpha: f32,
    origin: Point<f64, Logical>,
    scale: (f64, f64),
) {
    let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        location.to_physical(1.0),
        buffer,
        Some(alpha.clamp(0.0, 1.0)),
        None,
        None,
        Kind::Unspecified,
    ) else {
        return;
    };
    let origin: Point<i32, Physical> = origin.to_physical_precise_round(1.0);
    elements.push(ZoomElement::from(RelocateRenderElement::from_element(
        RescaleRenderElement::from_element(SceneElement::from(element), origin, Scale::from(scale)),
        (0, 0),
        Relocate::Relative,
    )));
}

fn second_header() -> i32 {
    font().map_or(40, |font| {
        PADDING + font.faces[font.faces.len() - 1].line_height + 8
    })
}

fn inside(point: Point<f64, Logical>, (x, y, w, h): (f64, f64, f64, f64)) -> bool {
    point.x >= x && point.y >= y && point.x < x + w && point.y < y + h
}

fn normalize((x, y, z): (f64, f64, f64)) -> (f64, f64, f64) {
    let length = (x * x + y * y + z * z).sqrt();
    (x / length, y / length, z / length)
}

/// Fill `canvas` with `color` where `coverage(px, py)` (pixel centres) says.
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

/// A piece hanging from the top edge: a body `width` × `height` with round
/// bottom corners, whose sides flare into the edge with concave corners
/// (`left`, `right`), so it looks fused to the edge rather than placed on
/// it. The canvas has `FILLET` pixels of room on each side.
fn hanging(width: i32, height: i32, left: bool, right: bool, color: [f32; 4]) -> Canvas {
    let side = FILLET as i32;
    let mut canvas = Canvas::new(width + 2 * side, height);
    let (x0, x1, h) = (FILLET, FILLET + width as f32, height as f32);
    fill(&mut canvas, color, |px, py| {
        // The body; its top corners are above the canvas, so square.
        let mut amount = 0.5 - rounded_rect(px, py, x0, -RADIUS, x1, h, RADIUS);
        // Concave corners: the square beside the body at the top, minus a
        // circle.
        if left && px < x0 && py < FILLET {
            let distance = (px - (x0 - FILLET)).hypot(py - FILLET);
            amount = amount.max(distance - FILLET + 0.5);
        }
        if right && px > x1 && py < FILLET {
            let distance = (px - (x1 + FILLET)).hypot(py - FILLET);
            amount = amount.max(distance - FILLET + 0.5);
        }
        amount
    });
    canvas
}

/// A highlighted row across a panel.
fn hover_row(canvas: &mut Canvas, color: [f32; 4], top: i32, left: i32, right: i32) {
    let (x0, x1) = (left as f32 + 8.0, right as f32 - 8.0);
    let (y0, y1) = (top as f32 + 3.0, (top + ROW) as f32 - 3.0);
    fill(canvas, color, |px, py| {
        0.5 - rounded_rect(px, py, x0, y0, x1, y1, 10.0)
    });
}

/// `text` centred in `width` pixels starting at `left`.
#[allow(clippy::too_many_arguments)]
fn centered(
    canvas: &mut Canvas,
    face: &Face,
    text: &str,
    left: i32,
    width: i32,
    baseline: i32,
    color: [f32; 4],
    coverage: &[u8],
) {
    let text = ellipsize(face, text, width - 2 * PADDING);
    let x = left + (width - face.measure(&text)) / 2;
    canvas.text(face, &text, x, baseline, color, coverage);
}

#[cfg(test)]
mod tests {
    use super::*;
    use veyron_core::OrbItem;

    fn orb_with(mode: MenuMode, items: Vec<OrbItem>) -> (Orb, Menu) {
        let mut orb = Orb::default();
        let config = MenuConfig {
            mode,
            orb: OrbConfig {
                items,
                ..OrbConfig::default()
            },
            ..MenuConfig::default()
        };
        let mut menu = Menu::default();
        menu.configure(orb.configure(&config));
        orb.host_at_sphere(&mut menu);
        orb.set_output(1366, 768);
        menu.set_output(1366, 768);
        (orb, menu)
    }

    fn settle(orb: &mut Orb, menu: &mut Menu, mut now: Instant) -> Instant {
        for _ in 0..120 {
            now += Duration::from_millis(16);
            orb.tick(now, menu);
            menu.tick(now);
        }
        now
    }

    #[test]
    fn the_hosted_menu_never_stays_open_on_its_own() {
        let (orb, _) = orb_with(MenuMode::Normal, Vec::new());
        let hosted = Orb::default().configure(&MenuConfig {
            mode: MenuMode::Normal,
            ..MenuConfig::default()
        });
        assert_eq!(hosted.mode, MenuMode::Compact);
        assert!(orb.expanded());
        let off = Orb::default().configure(&MenuConfig {
            mode: MenuMode::Off,
            ..MenuConfig::default()
        });
        assert_eq!(off.mode, MenuMode::Off);
    }

    #[test]
    fn the_sphere_sways_and_holds_still_in_fullscreen() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        let rest = orb.rest_center();
        let mut at = orb.started;
        while at < orb.started + Duration::from_millis(1300) {
            at += Duration::from_millis(40);
            orb.tick(at, &mut menu);
        }
        let swaying = orb.sphere_center(at);
        assert!(
            (swaying - rest).x.abs() > 0.5 || (swaying - rest).y.abs() > 0.5,
            "it moves"
        );
        assert!((swaying.x - rest.x).abs() <= SWAY_X + 1e-9);
        assert_eq!(orb.next_wake(at), Some(SWAY_FRAME));
        orb.set_paused(true);
        assert_eq!(orb.sphere_center(at), rest);
        assert_eq!(orb.next_wake(at), None);
        assert!(orb.config.radius > 9.0, "bigger than the lite dot");
    }

    #[test]
    fn the_sway_settles_when_nothing_happens_and_the_pointer_wakes_it() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        let rest = orb.rest_center();
        let mut at = orb.started;
        let end = orb.started + SWAY_AWAKE + Duration::from_secs(2);
        while at < end {
            at += Duration::from_millis(40);
            orb.tick(at, &mut menu);
        }
        // Asleep: at rest, and the compositor may sleep too.
        assert_eq!(orb.sphere_center(at), rest);
        assert_eq!(orb.next_wake(at), None);
        assert!(!orb.tick(at + Duration::from_millis(40), &mut menu));
        // The pointer far away changes nothing; near, it wakes the sway.
        let far = Point::from((900.0, 600.0));
        orb.pointer_moved(far, at, &mut menu);
        assert_eq!(orb.next_wake(at), None);
        let near = Point::from((rest.x + 60.0, rest.y + 40.0));
        assert!(orb.pointer_moved(near, at, &mut menu));
        assert_eq!(orb.next_wake(at), Some(SWAY_FRAME));
    }

    #[test]
    fn a_press_squeezes_the_sphere() {
        let (mut orb, _) = orb_with(MenuMode::Compact, Vec::new());
        orb.config.sway = false;
        let now = orb.started;
        assert_eq!(orb.breathe(now), 1.0);
        orb.press(orb.rest_center(), now);
        assert_eq!(orb.breathe(now), PRESS_SCALE);
    }

    #[test]
    fn a_click_on_the_sphere_opens_the_second_menu_and_runs_an_item() {
        let items = vec![OrbItem {
            label: "Terminal".to_string(),
            action: "terminal".to_string(),
        }];
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, items);
        orb.set_paused(true);
        let now = Instant::now();
        let center = orb.sphere_center(now);
        assert_eq!(orb.press(center, now), OrbPress::Taken);
        assert_eq!(orb.release(center, now), None);
        assert!(orb.second.open);
        let now = settle(&mut orb, &mut menu, now);
        let (x, y, _, _) = orb.second_rect();
        let row = Point::from((x + 40.0, y + f64::from(second_header() + ROW / 2)));
        assert_eq!(orb.press(row, now), OrbPress::Taken);
        assert_eq!(
            orb.release(row, now),
            Some(OrbOutput::Action(Action::Terminal))
        );
        assert!(!orb.second.open);
        // The super+shift tap toggles it too; a click elsewhere folds it.
        orb.toggle_second();
        assert!(orb.second.open);
        assert_eq!(
            orb.press(Point::from((900.0, 500.0)), now),
            OrbPress::Missed
        );
        assert!(!orb.second.open);
    }

    #[test]
    fn the_second_menu_invents_no_options() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        orb.toggle_second();
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (x, y, _, h) = orb.second_rect();
        assert!(h > 0.0);
        let point = Point::from((x + 40.0, y + h - 10.0));
        assert_eq!(orb.second_row_at(point), None);
        orb.press(point, now);
        assert_eq!(orb.release(point, now), None);
    }

    #[test]
    fn hovering_the_clock_opens_power_and_restart_asks_twice() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        orb.set_paused(true);
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        orb.pointer_moved(Point::from((cx + cw / 2.0, 10.0)), now, &mut menu);
        assert!(orb.power.open);
        let now = settle(&mut orb, &mut menu, now);
        let (px, _, _, _) = orb.power_rect();
        let restart = Point::from((px + 60.0, f64::from(POWER_HEADER + ROW + ROW / 2)));
        orb.pointer_moved(restart, now, &mut menu);
        assert_eq!(orb.power_hover, Some(MenuAction::Reboot));
        orb.press(restart, now);
        assert_eq!(orb.release(restart, now), None, "first click asks");
        orb.press(restart, now);
        assert_eq!(
            orb.release(restart, now),
            Some(OrbOutput::Power(MenuAction::Reboot))
        );
        let lock = Point::from((px + 60.0, f64::from(POWER_HEADER + 3 * ROW + ROW / 2)));
        orb.power.open = true;
        let now = settle(&mut orb, &mut menu, now);
        orb.press(lock, now);
        assert_eq!(
            orb.release(lock, now),
            Some(OrbOutput::Power(MenuAction::Lock)),
            "lock needs no confirmation"
        );

        // Leaving closes it after a moment.
        orb.power.open = true;
        orb.pointer_moved(Point::from((600.0, 500.0)), now, &mut menu);
        assert!(orb.power.open);
        orb.tick(now + LEAVE_DELAY + Duration::from_millis(1), &mut menu);
        assert!(!orb.power.open);
    }

    #[test]
    fn hovering_the_centre_opens_the_dashboard_and_leaving_folds_it() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        orb.set_paused(true);
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (x, _, w, _) = orb.center_rect();
        orb.pointer_moved(Point::from((x + w / 2.0, 10.0)), now, &mut menu);
        assert!(menu.is_open());
        orb.pointer_moved(Point::from((683.0, 700.0)), now, &mut menu);
        orb.tick(now + LEAVE_DELAY + Duration::from_millis(1), &mut menu);
        assert!(!menu.is_open());
    }

    #[test]
    fn compact_shows_only_the_sphere() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        orb.set_paused(true);
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        orb.pointer_moved(Point::from((cx + cw / 2.0, 10.0)), now, &mut menu);
        assert!(!orb.power.open);
        assert_eq!(orb.expand_progress(), 0.0);
        orb.toggle_expanded(&mut menu);
        let now = settle(&mut orb, &mut menu, now);
        assert!(orb.pieces_down());
        orb.pointer_moved(Point::from((cx + cw / 2.0, 10.0)), now, &mut menu);
        assert!(orb.power.open);
    }

    #[test]
    fn the_hanging_piece_is_fused_to_the_top_edge() {
        let canvas = hanging(100, 30, true, true, [1.0, 1.0, 1.0, 1.0]);
        let alpha = |x: i32, y: i32| canvas.pixels[((y * canvas.width + x) * 4 + 3) as usize];
        let side = FILLET as i32;
        // The flare reaches the edge beside the body, not lower down.
        assert_eq!(alpha(side - 1, 0), 255);
        assert_eq!(alpha(1, side - 1), 0);
        assert_eq!(alpha(side + 50, 29), 255);
        // Bottom corners are round.
        assert_eq!(alpha(side, 29), 0);
    }
}

//! The full edition's desktop shell (`orb-shell` feature): a floating sphere
//! in the top-left corner that the panels grow out of and fold back into.
//!
//! - Compact (minimised) state: only the sphere, swaying and breathing
//!   gently (`[menu.orb] sway`).
//! - Expanded state (`[menu] mode = "normal"`, or the `menu` action): three
//!   pieces hang from the top edge, fused to it with concave corners: the
//!   sphere's own piece on the left, the dashboard handle in the centre and
//!   the clock on the right. Hovering the centre grows the dashboard out of
//!   it ([`dashboard`]); hovering the clock opens the power panel (shut
//!   down, restart, hibernate, lock).
//! - A click on the sphere, or a tap of super+shift, opens the second menu:
//!   the entries of `[[menu.orb.items]]`. Nothing is preset there.
//! - A tap of super (with no `behavior.launcher` of your own), or the
//!   pointer resting on the sphere's corner in the expanded state, unrolls
//!   the app launcher out of the sphere ([`launcher`]).
//! - The layout is set in the settings app, not by holding the sphere.
//!
//! Everything is drawn on the CPU with the built-in font, like the menu. The
//! sway wakes the loop 25 times a second only while something happens near
//! the sphere: it settles a few seconds later (an idle compositor then
//! sleeps), and stops while a window is in fullscreen.

mod dashboard;
pub(super) mod feeds;
pub(super) use dashboard::media_glyph;
pub(super) mod icons;
mod lamp;
pub(super) mod launcher;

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
use veryon_core::{
    motion::{Spring, SpringConfig},
    Action, DesktopEntry, MenuConfig, MenuMode, OrbConfig, Palette,
};

use super::menu::{buffer_from, empty_buffer, local_time, Colors, Menu, MenuAction};
use super::menu_layout::MARGIN;
use super::{SceneElement, ZoomElement};
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face};

/// The sphere sways along an ellipse (pixels) and breathes (scale).
/// Slow and small: it floats, it does not shake. The sphere is drawn at
/// its exact (fractional) place every frame, so it glides instead of
/// stepping a whole pixel at a time.
const SWAY_X: f64 = 1.6;
const SWAY_Y: f64 = 2.2;
const SWAY_PERIOD: f64 = 6.5;
const BREATHE: f64 = 0.018;
const BREATHE_PERIOD: f64 = 4.4;
/// The pointer over the sphere swells it a little.
const HOVER_GROW: f64 = 0.08;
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
const POWER_HEADER: i32 = 76;
const ROW: i32 = 40;
const SECOND_WIDTH: i32 = 250;
const PADDING: i32 = 14;
/// Leaving a panel closes it after this long (moving back keeps it).
const LEAVE_DELAY: Duration = Duration::from_millis(350);
/// The pointer this close to the top edge brings hidden pieces down...
const REVEAL_EDGE: f64 = 2.0;
/// ...and they slide away again this long after it leaves them.
const REVEAL_LEAVE: Duration = Duration::from_millis(400);
/// A second click within this time confirms restart, shut down,
/// hibernate and leaving.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// The pointer rests this long on a piece (the sphere's corner, the clock,
/// the centre) before its panel opens: passing over one opens nothing.
const HOVER_OPEN: Duration = Duration::from_secs(1);
/// Animations step at most this often. Pointer events wake the loop far
/// more often than the screen refreshes; painting the panels again for each
/// of them only steals time from the frame that is shown.
const MIN_STEP: Duration = Duration::from_millis(12);

/// The sphere's hover and press: quick, with a little give.
const TOUCH: SpringConfig = SpringConfig {
    stiffness: 420.0,
    damping: 26.0,
    mass: 1.0,
};
/// The hover highlight gliding from row to row.
const GLIDE: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 38.0,
    mass: 1.0,
};
/// The clock's digits rolling to the new minute.
const ROLL: SpringConfig = SpringConfig {
    stiffness: 180.0,
    damping: 24.0,
    mass: 1.0,
};
/// How far the minute rolls (pixels).
const ROLL_DISTANCE: f64 = 13.0;
/// Rows of a panel come in one after another as it opens: this much of the
/// opening apart, each taking this much of it.
const STAGGER: f64 = 0.07;
const ROW_IN: f64 = 0.45;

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
const POWER: [MenuAction; 5] = [
    MenuAction::PowerOff,
    MenuAction::Reboot,
    MenuAction::Hibernate,
    MenuAction::Lock,
    MenuAction::Shortcuts,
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
    /// A media button of the dashboard.
    Dash(Option<feeds::Control>),
}

/// A panel that grows out of something and folds back into it.
#[derive(Debug)]
struct Panel {
    open: bool,
    grow: Spring,
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
    /// The size of the picture in `buffer` (see [`upload`]).
    drawn: (i32, i32),
    /// The empty panel, kept: only what is on it changes between frames.
    backdrop: Option<Cached>,
    dirty: bool,
}

/// A picture kept between frames.
pub(super) struct Cached(pub(super) Canvas);

impl std::fmt::Debug for Cached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cached({}×{})", self.0.width, self.0.height)
    }
}

impl Cached {
    /// A copy to draw on.
    pub(super) fn copy(&self) -> Canvas {
        Canvas {
            width: self.0.width,
            height: self.0.height,
            pixels: self.0.pixels.clone(),
        }
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            grow: Spring::new(0.0),
            buffer: empty_buffer(),
            size: (1, 1),
            drawn: (0, 0),
            backdrop: None,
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

/// A hover highlight that glides to the row under the pointer and fades
/// in and out, instead of jumping.
#[derive(Debug)]
struct Glide {
    top: Spring,
    shown: Spring,
    target: Option<i32>,
}

impl Default for Glide {
    fn default() -> Self {
        Self {
            top: Spring::new(0.0),
            shown: Spring::new(0.0),
            target: None,
        }
    }
}

impl Glide {
    /// Aim at the row starting at `top` (or nothing).
    fn aim(&mut self, top: Option<i32>) {
        if let Some(row) = top {
            // Appearing from nothing: start on the row, only fade in.
            if self.shown.position() < 5.0 {
                self.top.set_position(f64::from(row));
            }
        }
        self.target = top;
    }

    fn moving(&self) -> bool {
        let shown = if self.target.is_some() { 100.0 } else { 0.0 };
        !self.shown.is_settled(shown, &GLIDE)
            || self
                .target
                .is_some_and(|row| !self.top.is_settled(f64::from(row), &GLIDE))
    }

    /// Advance; returns whether it moved.
    fn step(&mut self, dt: f64) -> bool {
        if !self.moving() {
            return false;
        }
        let shown = if self.target.is_some() { 100.0 } else { 0.0 };
        self.shown.step(shown, dt, &GLIDE);
        if self.shown.is_settled(shown, &GLIDE) {
            self.shown.set_position(shown);
        }
        if let Some(row) = self.target {
            let row = f64::from(row);
            self.top.step(row, dt, &GLIDE);
            if self.top.is_settled(row, &GLIDE) {
                self.top.set_position(row);
            }
        }
        true
    }

    /// Draw it on `canvas` between `left` and `right`.
    fn draw(&self, canvas: &mut Canvas, color: [f32; 4], left: i32, right: i32) {
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0) as f32;
        if shown <= 0.01 {
            return;
        }
        let mut color = color;
        color[3] *= shown;
        let top = self.top.position() as f32;
        let (x0, x1) = (left as f32 + 8.0, right as f32 - 8.0);
        let (y0, y1) = (top + 3.0, top + ROW as f32 - 3.0);
        fill(canvas, color, |px, py| {
            0.5 - rounded_rect(px, py, x0, y0, x1, y1, 10.0)
        });
    }
}

/// How far in (0–1) row `index` is while its panel opens at `progress`.
fn row_in(open: bool, progress: f64, index: usize) -> f64 {
    if !open {
        return 1.0;
    }
    let t = ((progress - 0.1 - STAGGER * index as f64) / ROW_IN).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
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
    /// The pointer is over the sphere; how much it has swollen (0–100).
    over_sphere: bool,
    swell: Spring,
    /// How far a press has squeezed it (0–100).
    squeeze: Spring,
    /// The sphere's picture is redrawn in place (see [`upload`]).
    sphere_size: (i32, i32),
    stretch: (Spring, Spring),
    held: Option<Held>,
    sphere: MemoryRenderBuffer,
    sphere_dirty: bool,
    second: Panel,
    second_hover: Option<usize>,
    second_glide: Glide,
    power: Panel,
    power_hover: Option<MenuAction>,
    power_glide: Glide,
    /// The minute the clock rolls away from, and how far it has rolled
    /// (0–100).
    clock_before: Option<String>,
    roll: Spring,
    confirm: Option<(MenuAction, Instant)>,
    center_pill: MemoryRenderBuffer,
    clock_pill: MemoryRenderBuffer,
    left_pill: MemoryRenderBuffer,
    pills_dirty: bool,
    clock: (String, String),
    clock_minute: Option<u64>,
    /// The dashboard, grown out of the centre piece by hovering it.
    dash: Panel,
    dashboard: dashboard::Dashboard,
    /// The menu's bars are out: they cover the centre and the clock.
    menu_open: bool,
    dashboard_leave: Option<Instant>,
    power_leave: Option<Instant>,
    launcher: launcher::Launcher,
    /// Since when the pointer rests on the sphere's corner.
    corner_since: Option<Instant>,
    /// The pointer rests on the clock (the power panel) or the centre (the
    /// dashboard) since then.
    power_since: Option<Instant>,
    dash_since: Option<Instant>,
    /// 100 shown, 0 hidden: a fullscreen window hides the shell (it fades
    /// up and out) unless a shortcut opened the launcher or the second menu.
    veil: Spring,
    launcher_leave: Option<Instant>,
    /// `[menu] autohide`: the pieces slide away from windows.
    autohide: bool,
    /// A window touches the pieces' place.
    covered: bool,
    /// The pointer brought the hidden pieces down; they leave again
    /// `REVEAL_LEAVE` after it goes.
    reveal: bool,
    reveal_leave: Option<Instant>,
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
            over_sphere: false,
            swell: Spring::new(0.0),
            squeeze: Spring::new(0.0),
            sphere_size: (0, 0),
            stretch: (Spring::new(0.0), Spring::new(0.0)),
            held: None,
            sphere: empty_buffer(),
            sphere_dirty: true,
            second: Panel::default(),
            second_hover: None,
            second_glide: Glide::default(),
            power: Panel::default(),
            power_hover: None,
            power_glide: Glide::default(),
            clock_before: None,
            roll: Spring::new(100.0),
            confirm: None,
            center_pill: empty_buffer(),
            clock_pill: empty_buffer(),
            left_pill: empty_buffer(),
            pills_dirty: true,
            clock: (String::new(), String::new()),
            clock_minute: None,
            dash: Panel::default(),
            dashboard: dashboard::Dashboard::default(),
            menu_open: false,
            dashboard_leave: None,
            power_leave: None,
            launcher: launcher::Launcher::default(),
            corner_since: None,
            power_since: None,
            dash_since: None,
            veil: Spring::new(100.0),
            launcher_leave: None,
            autohide: true,
            covered: false,
            reveal: false,
            reveal_leave: None,
        }
    }
}

impl Orb {
    /// Apply `[menu]`. Returns the configuration the hosted [`Menu`] gets:
    /// the sphere decides when its bars open, so it never stays open.
    pub fn configure(&mut self, config: &MenuConfig) -> MenuConfig {
        self.autohide = config.autohide;
        if config.orb != self.config {
            self.config = config.orb.clone();
            self.dashboard.set_cards([
                self.config.clock_card,
                self.config.meters_card,
                self.config.system_card,
                self.config.media_card,
                self.config.calendar_card,
                self.config.weather_card,
            ]);
            self.dash.dirty = true;
            self.sphere_dirty = true;
            self.second.dirty = true;
            self.pills_dirty = true;
        }
        if config.mode != self.mode {
            self.mode = config.mode;
            if self.mode == MenuMode::Off {
                self.second.open = false;
                self.power.open = false;
                self.confirm = None;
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

    /// The icon theme changed: the launcher reads its icons again.
    pub fn reload_icons(&mut self) {
        self.launcher.reload_icons();
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.palette = Some(palette.clone());
        self.launcher.restyle(self.colors());
        self.sphere_dirty = true;
        self.second.dirty = true;
        self.second.backdrop = None;
        self.power.dirty = true;
        self.power.backdrop = None;
        self.pills_dirty = true;
        self.dashboard.restyle();
        self.dash.dirty = true;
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
        if paused && !self.paused {
            // A fullscreen window: what the pointer opened folds away.
            self.power.open = false;
            self.confirm = None;
            self.dash.open = false;
            self.power_since = None;
            self.dash_since = None;
            self.corner_since = None;
        }
        self.paused = paused;
    }

    /// Hidden behind a fullscreen window: only a shortcut brings the shell
    /// (the launcher, the second menu) in front of it.
    fn hidden(&self) -> bool {
        self.paused && !self.launcher.is_open() && !self.second.open
    }

    fn veil_target(&self) -> f64 {
        if self.hidden() {
            0.0
        } else {
            100.0
        }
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
            // A pending confirmation must not survive the fold: the
            // next click after re-opening has to ask again.
            self.confirm = None;
            self.dash.open = false;
            if menu.is_open() {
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
            self.second_glide.aim(None);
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
        self.dash.open = false;
        menu.host(self.rest_center());
    }

    /// A notification arrived: the dashboard lists the latest.
    pub fn note(&mut self, title: &str, now: Instant) {
        self.dashboard.note(title, now);
        self.dash.dirty = true;
    }

    /// The media button under `point`, in screen coordinates.
    fn control_at(&self, point: Point<f64, Logical>) -> Option<feeds::Control> {
        let (x, y, _, _) = self.dash_rect();
        self.dashboard
            .control_at(point.x - x + f64::from(FILLET), point.y - y)
    }

    fn dash_rect(&self) -> (f64, f64, f64, f64) {
        let width = self.dashboard.width();
        let x = (f64::from(self.output.0) - f64::from(width)) / 2.0;
        (x, 0.0, f64::from(width), f64::from(self.dashboard.height()))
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

    /// The sphere's scale: breathing, swollen under the pointer and
    /// squeezed while pressed.
    fn breathe(&self, now: Instant) -> f64 {
        let touch = (1.0 + HOVER_GROW * self.swell.position() / 100.0)
            * (1.0 - (1.0 - PRESS_SCALE) * self.squeeze.position() / 100.0);
        let amount = self.sway_amount();
        if amount <= 0.0 {
            return touch;
        }
        touch
            * (1.0
                + amount
                    * BREATHE
                    * (self.seconds(now) * std::f64::consts::TAU / BREATHE_PERIOD).sin())
    }

    fn squeeze_target(&self) -> f64 {
        match &self.held {
            Some(Held::Sphere { moved: false, .. }) => 100.0,
            _ => 0.0,
        }
    }

    fn swell_target(&self) -> f64 {
        if self.over_sphere && self.held.is_none() {
            100.0
        } else {
            0.0
        }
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
        (2.0 * (self.config.radius * (1.0 + HOVER_GROW) + STRETCH_MAX + 10.0)).ceil() as i32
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
        self.showing() && self.expand_progress() > 0.9
    }

    /// Whether the pieces along the top edge are down (or coming down).
    /// Expanded, they stay unless a window touches them; compact (or with a
    /// window under them), only the pointer at the top edge brings them.
    /// An open panel keeps them down.
    fn showing(&self) -> bool {
        let wanted = self.reveal || self.power.open || self.dash.open;
        match self.mode {
            MenuMode::Off => false,
            MenuMode::Normal => !(self.autohide && self.covered) || wanted,
            MenuMode::Compact => self.autohide && wanted,
        }
    }

    /// The windows on screen (logical rectangles): whether one touches the
    /// place of a piece.
    pub fn set_windows(&mut self, windows: impl IntoIterator<Item = (f64, f64, f64, f64)>) {
        let pieces = [self.left_rect(), self.center_rect(), self.clock_rect()];
        self.covered = windows.into_iter().any(|(x, y, w, h)| {
            pieces.iter().any(|&(px, py, pw, ph)| {
                x < px + pw && x + w > px && y < py + ph + 2.0 && y + h > py
            })
        });
    }

    /// Where the pointer at the top edge brings the pieces down: along the
    /// top edge, over any of them.
    fn at_reveal_edge(&self, point: Point<f64, Logical>) -> bool {
        point.y <= REVEAL_EDGE
            && [self.left_rect(), self.center_rect(), self.clock_rect()]
                .iter()
                .any(|&(x, _, w, _)| point.x >= x && point.x <= x + w)
    }

    fn on_pieces(&self, point: Point<f64, Logical>) -> bool {
        self.expand_progress() > 0.3
            && [self.left_rect(), self.center_rect(), self.clock_rect()]
                .iter()
                .any(|&rect| inside(point, rect))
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
        let target = if self.showing() { 100.0 } else { 0.0 };
        let pressing = matches!(self.held, Some(Held::Sphere { .. }));
        !self.expand.is_settled(target, &OPEN)
            || !self.veil.is_settled(self.veil_target(), &OPEN)
            || self.second.moving()
            || self.power.moving()
            || self.dash.moving()
            || (self.dash.open && self.dashboard.moving())
            || !self.roll.is_settled(100.0, &ROLL)
            || self.second_glide.moving()
            || self.power_glide.moving()
            || !self.swell.is_settled(self.swell_target(), &TOUCH)
            || !self.squeeze.is_settled(self.squeeze_target(), &TOUCH)
            || (!pressing
                && (!self.stretch.0.is_settled(0.0, &JELLY)
                    || !self.stretch.1.is_settled(0.0, &JELLY)))
    }

    /// Advance the animations. Returns whether a frame must be drawn.
    pub fn tick(&mut self, now: Instant, menu: &mut Menu) -> bool {
        if !self.enabled() {
            return false;
        }
        let elapsed = now.saturating_duration_since(self.last_tick);
        if elapsed < MIN_STEP {
            // Too soon after the last step: the next frame's tick catches up.
            return false;
        }
        // After a rest (no frames while nothing moves), the first step is one
        // frame long: taking the whole gap at once makes an animation start
        // with a jump.
        let dt = if elapsed > FRAME * 6 {
            FRAME.as_secs_f64()
        } else {
            elapsed.as_secs_f64().min(0.05)
        };
        self.last_tick = now;
        let mut redraw = false;

        let veil = self.veil_target();
        if !self.veil.is_settled(veil, &OPEN) {
            self.veil.step(veil, dt, &OPEN);
            if self.veil.is_settled(veil, &OPEN) {
                self.veil.set_position(veil);
            }
            redraw = true;
        }
        // Resting a second on the clock or the centre opens its panel.
        if let Some(since) = self.power_since {
            if now.duration_since(since) >= HOVER_OPEN {
                self.power_since = None;
                if !self.power.open && self.pieces_down() {
                    self.power.open = true;
                    self.power.dirty = true;
                    redraw = true;
                }
            }
        }
        if let Some(since) = self.dash_since {
            if now.duration_since(since) >= HOVER_OPEN {
                self.dash_since = None;
                if !self.dash.open && self.pieces_down() && !menu.is_open() {
                    self.dash.open = true;
                    self.dash.dirty = true;
                    self.dashboard.opening(now);
                    redraw = true;
                }
            }
        }

        // The pointer left the pieces it brought down: they go again.
        if let Some(at) = self.reveal_leave {
            if now.duration_since(at) >= REVEAL_LEAVE {
                self.reveal_leave = None;
                self.reveal = false;
                redraw = true;
            }
        }
        let target = if self.showing() { 100.0 } else { 0.0 };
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

        if let Some(Held::Sphere {
            at, moved, long, ..
        }) = &mut self.held
        {
            // Held still: not a click (the second menu stays shut).
            if !*moved && !*long && now.duration_since(*at) >= LONG_PRESS {
                *long = true;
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

        // Closing what the pointer left.
        if let Some(at) = self.dashboard_leave {
            if now.duration_since(at) >= LEAVE_DELAY {
                self.dashboard_leave = None;
                if self.dash.open {
                    self.dash.open = false;
                    redraw = true;
                }
            }
        }
        if !self.expanded() && !self.reveal {
            self.dash.open = false;
        }
        // The dashboard: open, its rings follow the readings.
        redraw |= self.dash.step(dt);
        if self.dash.open || self.dash.progress() > 0.0 {
            if self.dash.open && self.dashboard.tick(now, dt) {
                self.dash.dirty = true;
            }
            if self.dash.open && self.dash.moving() {
                self.dash.dirty = true;
            }
            if self.dash.dirty {
                self.dash.dirty = false;
                let colors = self.colors();
                self.dashboard
                    .redraw(&colors, self.dash.open, self.dash.progress(), now);
                redraw = true;
            }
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
        if self.showing() || self.power.open {
            let minute = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() / 60);
            if self.clock_minute != Some(minute) {
                let first = self.clock_minute.is_none();
                self.clock_minute = Some(minute);
                let before = std::mem::replace(&mut self.clock, local_time());
                // A new minute rolls in (not the first reading).
                if !first && before.0 != self.clock.0 && !before.0.is_empty() {
                    self.clock_before = Some(before.0);
                    self.roll.set_position(0.0);
                }
                self.pills_dirty = true;
                self.power.dirty = true;
            }
        }
        // The micro-animations: the minute rolling, the highlights gliding
        // and the rows coming in.
        if !self.roll.is_settled(100.0, &ROLL) {
            self.roll.step(100.0, dt, &ROLL);
            if self.roll.is_settled(100.0, &ROLL) {
                self.roll.set_position(100.0);
                self.clock_before = None;
            }
            self.pills_dirty = true;
            self.power.dirty = true;
        }
        if self.second_glide.step(dt) || (self.second.open && self.second.moving()) {
            self.second.dirty = true;
        }
        if self.power_glide.step(dt) || (self.power.open && self.power.moving()) {
            self.power.dirty = true;
        }

        if self.second.dirty && (self.second.open || self.second.progress() > 0.0) {
            self.redraw_second();
            redraw = true;
        }
        if self.power.dirty && (self.power.open || self.power.progress() > 0.0) {
            self.redraw_power();
            redraw = true;
        }
        if self.pills_dirty && (self.showing() || self.expand_progress() > 0.0) {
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
        let targets = (self.swell_target(), self.squeeze_target());
        for (spring, target) in [(&mut self.swell, targets.0), (&mut self.squeeze, targets.1)] {
            if !spring.is_settled(target, &TOUCH) {
                spring.step(target, dt, &TOUCH);
                if spring.is_settled(target, &TOUCH) {
                    spring.set_position(target);
                }
                self.sphere_dirty = true;
            }
        }
        // Swaying, the sphere is drawn again at its exact place.
        if self.sway_amount() > 0.0 {
            self.sphere_dirty = true;
        }
        if self.sphere_dirty {
            self.redraw_sphere(now);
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
        if let Some(at) = self.reveal_leave {
            sooner(REVEAL_LEAVE.saturating_sub(now.duration_since(at)));
        }
        for since in [self.corner_since, self.power_since, self.dash_since]
            .into_iter()
            .flatten()
        {
            sooner(HOVER_OPEN.saturating_sub(now.duration_since(since)));
        }
        if self.confirm.is_some() {
            sooner(Duration::from_millis(500));
        }
        if self.dash.open {
            sooner(self.dashboard.next_wake(now));
        }
        if self.showing() || self.power.open {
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
        if self.hidden() {
            self.over_sphere = false;
            self.corner_since = None;
            self.power_since = None;
            self.dash_since = None;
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

        // Hidden pieces come down while the pointer is at the top edge
        // over them, and stay while it is on them or on an open panel.
        if self.autohide && self.mode != MenuMode::Off {
            let near = self.at_reveal_edge(point)
                || (self.reveal
                    && (self.on_pieces(point)
                        || (self.power.open && inside(point, self.power_rect()))
                        || (self.dash.open && inside(point, self.dash_rect()))));
            if near {
                self.reveal_leave = None;
                if !self.reveal {
                    self.reveal = true;
                    redraw = true;
                }
            } else if self.reveal && self.reveal_leave.is_none() {
                self.reveal_leave = Some(now);
            }
        }

        // Over the sphere it swells; near it, it wakes the sway.
        let over = self.on_sphere(point, now);
        if over != self.over_sphere {
            self.over_sphere = over;
            redraw = true;
        }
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
            self.second_glide
                .aim(hover.map(|index| second_header() + index as i32 * ROW));
            self.second.dirty = true;
            redraw = true;
        }
        let hover = self.power_action_at(point);
        if hover != self.power_hover {
            self.power_hover = hover;
            self.power_glide.aim(hover.and_then(|action| {
                POWER
                    .iter()
                    .position(|candidate| *candidate == action)
                    .map(|index| POWER_HEADER + index as i32 * ROW)
            }));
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
                if !self.power.open && self.power_since.is_none() {
                    self.power_since = Some(now);
                }
            } else {
                self.power_since = None;
                if self.power.open && self.power_leave.is_none() {
                    self.power_leave = Some(now);
                }
            }

            // The centre: the dashboard.
            let on_center = inside(point, self.center_rect());
            if on_center && !self.dash.open && !menu.is_open() && self.dashboard.any() {
                if self.dash_since.is_none() {
                    self.dash_since = Some(now);
                }
            } else {
                self.dash_since = None;
            }
            if self.dash.open {
                if on_center || inside(point, self.dash_rect()) {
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
        if !self.enabled() || self.hidden() {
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
        if self.dash.open && self.dash.progress() > 0.5 && inside(point, self.dash_rect()) {
            self.held = Some(Held::Dash(self.control_at(point)));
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
            Held::Dash(Some(control)) => {
                if self.control_at(point) == Some(control) {
                    self.dashboard.feeds.control(control);
                    self.dash.dirty = true;
                }
                None
            }
            Held::Dash(None) => None,
            Held::Second(None) | Held::Power(None) | Held::Pill => None,
        }
    }

    /// Render elements, front to back.
    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if !self.enabled() {
            return elements;
        }
        // Behind a fullscreen window the shell fades and lifts away.
        let veil = (self.veil.position() / 100.0).clamp(0.0, 1.0);
        if veil <= 0.01 {
            elements.extend(self.launcher.elements(renderer, now));
            return elements;
        }
        let lift = -(1.0 - veil) * 14.0;
        let fade = |alpha: f64| (alpha * veil) as f32;
        let center = self.sphere_center(now);

        // The sphere: its picture stays put; the sway and the breathing
        // are drawn inside it, to the fraction of a pixel.
        let half = f64::from(self.sphere_side()) / 2.0;
        let rest = self.rest_center();
        push(
            &mut elements,
            renderer,
            &self.sphere,
            Point::from(((rest.x - half).round(), (rest.y - half + lift).round())),
            fade(1.0),
            rest,
            (1.0, 1.0),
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
                fade(p.min(1.0)),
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
                Point::from((x - f64::from(FILLET), lift)),
                fade(p.min(1.0)),
                Point::from((x + w / 2.0, 0.0)),
                (1.0, p.clamp(0.02, 1.05)),
            );
        }

        // The launcher unrolls out of the sphere, behind it.
        elements.extend(self.launcher.elements(renderer, now));

        // The dashboard: the centre piece widens and drops into it.
        let d = self.dash.progress();
        if d > 0.01 && self.expand_progress() > 0.01 {
            let (x, _, w, _) = self.dash_rect();
            let from_w = f64::from(CENTER_WIDTH) / w;
            let from_h = f64::from(PILL_HEIGHT) / f64::from(self.dashboard.height());
            let grow = |from: f64| from + (1.0 - from) * d;
            push(
                &mut elements,
                renderer,
                &self.dashboard.buffer,
                Point::from((x - f64::from(FILLET), lift)),
                fade((d * 2.5).min(1.0)),
                Point::from((x + w / 2.0, 0.0)),
                (grow(from_w).min(1.04), grow(from_h).clamp(0.02, 1.05)),
            );
        }

        // The three pieces slide down from the top edge.
        let e = self.expand_progress();
        if e > 0.01 {
            let drop = |height: i32| -(1.0 - e) * f64::from(height + 4) + lift;
            let still = (1.0, 1.0);
            // The bars cover the centre and the clock while they are out.
            let covered = self.menu_open;
            let (cx, _, _, _) = self.center_rect();
            if !covered && d < 0.2 {
                push(
                    &mut elements,
                    renderer,
                    &self.center_pill,
                    Point::from((cx - f64::from(FILLET), drop(PILL_HEIGHT))),
                    fade(e),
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
                    fade(e),
                    Point::from((0.0, 0.0)),
                    still,
                );
            }
            push(
                &mut elements,
                renderer,
                &self.left_pill,
                Point::from((-f64::from(FILLET + RADIUS), drop(self.left_height()))),
                fade(e),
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
    fn redraw_sphere(&mut self, now: Instant) {
        self.sphere_dirty = false;
        let colors = self.colors();
        let side = self.sphere_side();
        let mut canvas = Canvas::new(side, side);
        let radius = self.config.radius * self.breathe(now);
        // Where the sway puts it, relative to the picture's (rounded) place.
        let rest = self.rest_center();
        let half = f64::from(side) / 2.0;
        let place = self.sphere_center(now);
        let (ox, oy) = (
            place.x - ((rest.x - half).round() + half),
            place.y - ((rest.y - half).round() + half),
        );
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
        let (cx, cy) = (c + ox + sx / 2.0, c + oy + sy / 2.0);
        let style = self.config.style;
        let role = |name: &str, fallback: [f32; 4]| {
            self.palette
                .as_ref()
                .and_then(|palette| palette.rgba(name))
                .unwrap_or(fallback)
        };
        let tones = Tones {
            lit: colors.accent,
            shade: colors.dot,
            second: role("tertiary", [0.94, 0.72, 0.78, 1.0]),
            third: role("secondary", [0.8, 0.76, 0.86, 1.0]),
        };
        // The flat disc keeps a faint halo of its own; the others glow only
        // under the pointer.
        // The accent glow: full while the second menu is open, a hint
        // under the pointer.
        let glow_strength = if self.second.open {
            1.0
        } else if self.config.style == veryon_core::SphereStyle::Flat {
            0.3 + 0.45 * self.swell.position() / 100.0
        } else {
            0.45 * self.swell.position() / 100.0
        };
        let glow = (glow_strength > 0.01).then_some(colors.ring);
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
                        let halo = 0.9 * glow_strength * (-(distance.max(0.0)) / 3.5).exp();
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
                let surface = Surface {
                    u,
                    v,
                    z,
                    diffuse,
                    normalized,
                };
                let color = sphere_color(style, &surface, &tones);
                canvas.blend(x, y, color, (0.5 - distance).clamp(0.0, 1.0) as f32);
            }
        }
        upload(&mut self.sphere, &mut self.sphere_size, &canvas);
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
        if self
            .second
            .backdrop
            .as_ref()
            .is_none_or(|backdrop| backdrop.0.height != height)
        {
            let mut canvas = Canvas::new(SECOND_WIDTH, height);
            let (w, h) = (SECOND_WIDTH as f32, height as f32);
            fill(&mut canvas, colors.background, |px, py| {
                0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, RADIUS)
            });
            edge(&mut canvas, colors.border, |px, py| {
                rounded_rect(px, py, 0.0, 0.0, w, h, RADIUS)
            });
            self.second.backdrop = Some(Cached(canvas));
        }
        let Some(backdrop) = &self.second.backdrop else {
            return;
        };
        let mut canvas = backdrop.copy();
        canvas.text(
            title,
            "Menu",
            PADDING,
            PADDING + title.ascent,
            colors.text,
            font.coverage,
        );
        let inner = SECOND_WIDTH - 2 * PADDING;
        let progress = self.second.progress();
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
        self.second_glide
            .draw(&mut canvas, colors.hover, 0, SECOND_WIDTH);
        for (index, item) in self.config.items.iter().enumerate() {
            let shown = row_in(self.second.open, progress, index);
            if shown <= 0.0 {
                continue;
            }
            let top = second_header() + index as i32 * ROW;
            let text = ellipsize(body, &item.label, inner);
            let baseline = top + (ROW + body.ascent) / 2 - 2 + ((1.0 - shown) * 8.0) as i32;
            let mut color = colors.text;
            color[3] *= shown as f32;
            canvas.text(body, &text, PADDING, baseline, color, font.coverage);
        }
        self.second.size = (SECOND_WIDTH, height);
        upload(&mut self.second.buffer, &mut self.second.drawn, &canvas);
    }

    /// The power panel, hanging from the top right corner: the big clock,
    /// the date and the four actions, each with its icon.
    fn redraw_power(&mut self) {
        self.power.dirty = false;
        let Some(font) = font() else {
            return;
        };
        let body = &font.faces[0];
        let display = font.display();
        let colors = self.colors();
        let pt = crate::notify::portuguese();
        let height = POWER_HEADER + POWER.len() as i32 * ROW + PADDING / 2;
        let body_width = POWER_WIDTH + RADIUS as i32;
        let left = FILLET as i32;
        if self
            .power
            .backdrop
            .as_ref()
            .is_none_or(|backdrop| backdrop.0.height != height)
        {
            let mut canvas = hanging(body_width, height, true, false, colors.background);
            // A hairline between the clock and the actions.
            let line_y = POWER_HEADER - 6;
            let mut rule = colors.border;
            rule[3] *= 0.6;
            for x in left + PADDING..left + POWER_WIDTH - PADDING {
                canvas.blend(x, line_y, rule, 1.0);
            }
            self.power.backdrop = Some(Cached(canvas));
        }
        let Some(backdrop) = &self.power.backdrop else {
            return;
        };
        let mut canvas = backdrop.copy();
        let (clock, date) = self.clock.clone();
        let clock_baseline = PADDING + 4 + display.ascent;
        self.rolled_text(
            &mut canvas,
            display,
            &clock,
            (left, POWER_WIDTH),
            clock_baseline,
            colors.text,
            font.coverage,
        );
        let date = match date.split_once(' ') {
            Some((weekday, rest)) => format!("{} {rest}", capitalize(weekday)),
            None => date,
        };
        centered(
            &mut canvas,
            body,
            &date,
            left,
            POWER_WIDTH,
            clock_baseline + body.line_height + 2,
            colors.muted,
            font.coverage,
        );
        let progress = self.power.progress();
        self.power_glide
            .draw(&mut canvas, colors.hover, left, left + POWER_WIDTH);
        for (index, action) in POWER.iter().enumerate() {
            let shown = row_in(self.power.open, progress, index);
            if shown <= 0.0 {
                continue;
            }
            let top = POWER_HEADER + index as i32 * ROW;
            let asking = self.confirm.is_some_and(|(asked, _)| asked == *action);
            let mut text_color = colors.text;
            if asking {
                hover_row(&mut canvas, colors.danger, top, left, left + POWER_WIDTH);
                text_color = colors.on_danger;
            }
            text_color[3] *= shown as f32;
            let slide = ((1.0 - shown) * 8.0) as i32;
            let label = if asking {
                if pt {
                    format!("{}? De novo", action.label(true))
                } else {
                    format!("{}? Again", action.label(false))
                }
            } else {
                action.label(pt).to_string()
            };
            let icon_x = left + PADDING + 10;
            let center_y = top + ROW / 2 + slide;
            let mut icon_color = if asking {
                colors.on_danger
            } else {
                colors.accent
            };
            icon_color[3] *= shown as f32;
            power_icon(
                &mut canvas,
                *action,
                icon_x as f32,
                center_y as f32,
                icon_color,
            );
            let text_left = left + PADDING + 30;
            let text = ellipsize(body, &label, POWER_WIDTH - PADDING - 30 - PADDING);
            let baseline = top + (ROW + body.ascent) / 2 - 2 + slide;
            canvas.text(body, &text, text_left, baseline, text_color, font.coverage);
        }
        self.power.size = (POWER_WIDTH, height);
        upload(&mut self.power.buffer, &mut self.power.drawn, &canvas);
    }

    /// `text` centred between `left` and `left + width`, rolling up from
    /// the minute before while [`Orb::roll`] runs.
    #[allow(clippy::too_many_arguments)]
    fn rolled_text(
        &self,
        canvas: &mut Canvas,
        face: &crate::ui::Face,
        text: &str,
        (left, width): (i32, i32),
        baseline: i32,
        color: [f32; 4],
        coverage: &[u8],
    ) {
        let roll = (self.roll.position() / 100.0).clamp(0.0, 1.0);
        match &self.clock_before {
            Some(before) if roll < 1.0 => {
                let out = (roll * ROLL_DISTANCE).round() as i32;
                let into = ((1.0 - roll) * ROLL_DISTANCE).round() as i32;
                let mut old = color;
                old[3] *= (1.0 - roll) as f32;
                let mut new = color;
                new[3] *= roll as f32;
                centered(
                    canvas,
                    face,
                    before,
                    left,
                    width,
                    baseline - out,
                    old,
                    coverage,
                );
                centered(
                    canvas,
                    face,
                    text,
                    left,
                    width,
                    baseline + into,
                    new,
                    coverage,
                );
            }
            _ => centered(canvas, face, text, left, width, baseline, color, coverage),
        }
    }

    /// The pieces hanging from the top edge.
    fn redraw_pills(&mut self) {
        self.pills_dirty = false;
        let colors = self.colors();
        let Some(font) = font() else {
            return;
        };
        let label = font.label();
        let body = &font.faces[0];
        let (clock, date) = self.clock.clone();

        // The centre: the weekday quiet, the day and month plain.
        let mut center = hanging(CENTER_WIDTH, PILL_HEIGHT, true, true, colors.background);
        let baseline = (PILL_HEIGHT + body.ascent) / 2;
        let (weekday, day) = date.split_once(' ').unwrap_or(("", date.as_str()));
        let weekday = capitalize(weekday.trim_end_matches('.'));
        let gap = if weekday.is_empty() { 0 } else { 6 };
        let total = body.measure(&weekday) + gap + label.measure(day);
        let x = FILLET as i32 + (CENTER_WIDTH - total) / 2;
        center.text(body, &weekday, x, baseline, colors.muted, font.coverage);
        center.text(
            label,
            day,
            x + body.measure(&weekday) + gap,
            baseline,
            colors.text,
            font.coverage,
        );
        self.center_pill = buffer_from(&center);

        // The clock: medium weight, an accent dot before it.
        let mut right = hanging(
            CLOCK_WIDTH + RADIUS as i32,
            PILL_HEIGHT,
            true,
            false,
            colors.background,
        );
        let dot_x = FILLET + 20.0;
        right.disc(dot_x, PILL_HEIGHT as f32 / 2.0 + 0.5, 3.0, colors.accent);
        self.rolled_text(
            &mut right,
            label,
            &clock,
            (FILLET as i32 + 12, CLOCK_WIDTH - 12),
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

/// "seg" → "Seg".
pub(super) fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A hairline just inside the outline given by `distance` (negative
/// inside).
fn edge(canvas: &mut Canvas, color: [f32; 4], distance: impl Fn(f32, f32) -> f32) {
    let mut color = color;
    color[3] *= 0.55;
    fill(canvas, color, |px, py| {
        let d = distance(px, py);
        if d > 0.5 {
            return 0.0;
        }
        1.0 - (d + 0.75).abs()
    });
}

/// The power panel's icons, 16 px, drawn with distance fields: power (a
/// broken ring and a bar), restart (an open ring with an arrowhead),
/// hibernate (a crescent) and lock (a shackle over a body).
fn power_icon(canvas: &mut Canvas, action: MenuAction, cx: f32, cy: f32, color: [f32; 4]) {
    let stroke = 1.7;
    let ring = |px: f32, py: f32, r: f32| ((px - cx).hypot(py - cy) - r).abs() - stroke / 2.0;
    let segment = |px: f32, py: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32)| {
        let (vx, vy, wx, wy) = (bx - ax, by - ay, px - ax, py - ay);
        let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
        (wx - vx * t).hypot(wy - vy * t) - stroke / 2.0
    };
    // Angle from straight up, clockwise, in degrees (0–360).
    let angle = |px: f32, py: f32| {
        let a = (px - cx).atan2(-(py - cy)).to_degrees();
        if a < 0.0 {
            a + 360.0
        } else {
            a
        }
    };
    let near = (cx - 11.0, cy - 11.0, cx + 11.0, cy + 11.0);
    match action {
        MenuAction::PowerOff => fill_in(canvas, near, color, |px, py| {
            let a = angle(px, py);
            let gap = !(40.0..=320.0).contains(&a);
            let arc = if gap { f32::MAX } else { ring(px, py, 6.5) };
            let bar = segment(px, py, (cx, cy - 8.0), (cx, cy - 1.0));
            0.5 - arc.min(bar)
        }),
        MenuAction::Reboot => fill_in(canvas, near, color, |px, py| {
            // A ring open between 20° and 70°, an arrowhead at the 20° end
            // pointing along the turn (clockwise).
            let a = angle(px, py);
            let arc = if (20.0..=70.0).contains(&a) {
                f32::MAX
            } else {
                ring(px, py, 6.0)
            };
            let end = (20.0f32 - 90.0).to_radians();
            let (ex, ey) = (cx + 6.0 * end.cos(), cy + 6.0 * end.sin());
            // Tangent (clockwise) and the outward normal at the end.
            let (tx, ty) = (-end.sin(), end.cos());
            let (nx, ny) = (end.cos(), end.sin());
            let tip = (ex + tx * 3.2, ey + ty * 3.2);
            let back = |side: f32| (ex - tx * 0.8 + nx * side, ey - ty * 0.8 + ny * side);
            let head = segment(px, py, back(3.0), tip).min(segment(px, py, back(-3.0), tip));
            0.5 - arc.min(head)
        }),
        MenuAction::Hibernate => fill_in(canvas, near, color, |px, py| {
            let outer = (px - cx).hypot(py - cy) - 7.0;
            let inner = (px - (cx + 4.0)).hypot(py - (cy - 3.0)) - 6.0;
            0.5 - outer.max(-inner)
        }),
        MenuAction::Shortcuts => fill_in(canvas, near, color, |px, py| {
            // A keyboard: a rounded outline, two rows of keys, a space bar.
            let frame = rounded_rect(px, py, cx - 8.5, cy - 6.0, cx + 8.5, cy + 6.0, 2.5).abs()
                - stroke / 2.0;
            let mut keys = f32::MAX;
            for row in 0..2 {
                for column in 0..4 {
                    let kx = cx - 4.8 + column as f32 * 3.2;
                    let ky = cy - 2.6 + row as f32 * 2.8;
                    keys = keys.min((px - kx).hypot(py - ky) - 0.9);
                }
            }
            let space = segment(px, py, (cx - 3.5, cy + 3.2), (cx + 3.5, cy + 3.2));
            0.5 - frame.min(keys).min(space)
        }),
        _ => fill_in(canvas, near, color, |px, py| {
            // Lock: a rounded body and a shackle above it.
            let body = rounded_rect(px, py, cx - 6.5, cy - 1.0, cx + 6.5, cy + 7.5, 2.5);
            let shackle = if py < cy - 1.0 {
                ((px - cx).hypot(py - (cy - 3.5)) - 4.0).abs() - stroke / 2.0
            } else {
                f32::MAX
            };
            0.5 - body.min(shackle)
        }),
    }
}

/// Put `canvas` in `buffer`: in place when the size is the same (the
/// texture stays), a new buffer when it changed.
pub(super) fn upload(buffer: &mut MemoryRenderBuffer, size: &mut (i32, i32), canvas: &Canvas) {
    let now = (canvas.width, canvas.height);
    if now != *size {
        *buffer = buffer_from(canvas);
        *size = now;
        return;
    }
    let mut context = buffer.render();
    let _ = context.draw(|memory| {
        let n = memory.len().min(canvas.pixels.len());
        memory[..n].copy_from_slice(&canvas.pixels[..n]);
        Ok::<_, ()>(vec![smithay::utils::Rectangle::from_size(now.into())])
    });
}

/// A picture at `location`, faded to `alpha` and scaled around `origin`.
pub(super) fn push(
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
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    fill_in(canvas, (0.0, 0.0, w, h), color, coverage);
}

/// [`fill`] inside a box (left, top, right, bottom): a shape is only
/// worked out where it can be, not over the whole picture.
pub(super) fn fill_in(
    canvas: &mut Canvas,
    (left, top, right, bottom): (f32, f32, f32, f32),
    color: [f32; 4],
    coverage: impl Fn(f32, f32) -> f32,
) {
    let x0 = (left.floor() as i32).max(0);
    let y0 = (top.floor() as i32).max(0);
    let x1 = (right.ceil() as i32).min(canvas.width);
    let y1 = (bottom.ceil() as i32).min(canvas.height);
    for y in y0..y1 {
        for x in x0..x1 {
            let amount = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
            if amount > 0.0 {
                canvas.blend(x, y, color, amount);
            }
        }
    }
}

/// Where a pixel sits on the sphere: the surface normal (`u`, `v`, `z`),
/// how much light falls there and how far from the centre it is (0 to 1).
struct Surface {
    u: f64,
    v: f64,
    z: f64,
    diffuse: f64,
    normalized: f64,
}

/// The theme colours a sphere is made of.
struct Tones {
    lit: [f32; 4],
    shade: [f32; 4],
    second: [f32; 4],
    third: [f32; 4],
}

fn lerp(a: [f32; 4], b: [f32; 4], t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t)
}

/// A stronger version of a (pastel) theme colour: pushed away from its own
/// grey by `amount` and brought to a middle lightness.
fn vivid(color: [f32; 4], amount: f64, lightness: f64) -> [f32; 4] {
    let rgb = [0, 1, 2].map(|i| f64::from(color[i]));
    let grey = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let scale = lightness / grey.max(0.05);
    let mut out = [0.0f32; 4];
    for i in 0..3 {
        let pushed = grey + (rgb[i] - grey) * amount;
        out[i] = (pushed * scale).clamp(0.0, 1.0) as f32;
    }
    out[3] = 1.0;
    out
}

fn opaque(rgb: [f64; 3]) -> [f32; 4] {
    [
        rgb[0].clamp(0.0, 1.0) as f32,
        rgb[1].clamp(0.0, 1.0) as f32,
        rgb[2].clamp(0.0, 1.0) as f32,
        1.0,
    ]
}

/// The colour of one point of the sphere's surface.
fn sphere_color(style: veryon_core::SphereStyle, s: &Surface, tones: &Tones) -> [f32; 4] {
    use veryon_core::SphereStyle;
    match style {
        SphereStyle::Siri => {
            // Veryon's mark; its picture has y up.
            let [r, g, b] = veryon_core::logo::orb_at(s.u as f32, -s.v as f32);
            [r, g, b, 1.0]
        }
        SphereStyle::Classic => {
            // Accent where the light falls, container in the shade, a broad
            // soft sheen and an edge that darkens a little.
            let t = (s.diffuse * s.diffuse * 0.85).min(1.0);
            let sheen = s.diffuse.powi(10) * 0.22;
            let edge = 1.0 - 0.18 * ((s.normalized - 0.78).max(0.0) / 0.22);
            opaque(lerp(tones.shade, tones.lit, t).map(|c| c * edge + sheen))
        }
        SphereStyle::Pearl => {
            // Glass: the deep colour in the middle, lighter towards the rim
            // (more surface seen edge-on), light passing through and
            // gathering low on the far side, a soft highlight up left.
            let deep = vivid(tones.lit, 2.4, 0.22);
            let bright = vivid(tones.lit, 1.8, 0.55);
            let fresnel = (1.0 - s.z).powf(1.8);
            let mut rgb = lerp(deep, bright, 0.15 + 0.85 * fresnel);
            let caustic = (-((s.u - 0.32).powi(2) + (s.v - 0.42).powi(2)) / 0.09).exp() * 0.35;
            let highlight = (-((s.u + 0.36).powi(2) + (s.v + 0.42).powi(2)) / 0.035).exp() * 0.85;
            let rim =
                ((s.normalized - 0.86).max(0.0) / 0.14).powi(2) * (0.35 + 0.65 * (-s.v).max(0.0));
            for (i, channel) in rgb.iter_mut().enumerate() {
                let light = f64::from(bright[i]);
                *channel += caustic * (light - *channel).max(0.0) + highlight + rim * 0.45;
            }
            opaque(rgb)
        }
        SphereStyle::Flat => {
            // One colour, the faintest light from above, and a thin darker
            // ring inside the edge that gives it a crisp outline.
            let top = 0.06 * (-s.v);
            let ring = if (0.8..0.9).contains(&s.normalized) {
                0.9
            } else {
                1.0
            };
            opaque(lerp(tones.lit, tones.lit, 0.0).map(|c| (c + top) * ring))
        }
        SphereStyle::Liquid => {
            // Three colours of the theme flowing diagonally, a glossy band
            // over the top half and a darker bottom for depth.
            let flow = ((s.u + s.v) * 0.5 + 0.5).clamp(0.0, 1.0);
            let (first, middle, last) = (
                vivid(tones.second, 2.6, 0.5),
                vivid(tones.lit, 2.6, 0.38),
                vivid(tones.third, 2.6, 0.3),
            );
            let mut rgb = if flow < 0.5 {
                lerp(first, middle, flow * 2.0)
            } else {
                lerp(middle, last, flow * 2.0 - 1.0)
            };
            let depth = 1.0 - 0.25 * s.v.max(0.0);
            let gloss = if s.v < -0.05 {
                let band = (-((s.v + 0.55).powi(2) / 0.06) - (s.u.powi(2) / 0.5)).exp();
                band * 0.38
            } else {
                0.0
            };
            for channel in &mut rgb {
                *channel = *channel * depth + gloss;
            }
            opaque(rgb)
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
    use veryon_core::OrbItem;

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

    /// A tiled window filling the screen below the outer gap.
    const WINDOW: (f64, f64, f64, f64) = (8.0, 8.0, 1350.0, 752.0);

    #[test]
    fn expanded_pieces_slide_away_from_a_window_and_come_back_at_the_edge() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        let now = Instant::now();
        assert!(orb.showing(), "nothing under them: the pieces stay");
        orb.set_windows([WINDOW]);
        assert!(!orb.showing(), "a window touches them: they go");
        // The pointer at the top edge, above the centre piece.
        orb.pointer_moved((683.0, 0.0).into(), now, &mut menu);
        assert!(orb.showing());
        // On the piece it stays down; away from it, it leaves after a while.
        orb.pointer_moved((683.0, 20.0).into(), now, &mut menu);
        orb.expand.set_position(100.0);
        orb.pointer_moved((683.0, 20.0).into(), now, &mut menu);
        assert!(orb.reveal_leave.is_none());
        orb.pointer_moved((683.0, 400.0).into(), now, &mut menu);
        orb.tick(now + REVEAL_LEAVE / 2, &mut menu);
        assert!(orb.showing(), "not at once");
        orb.tick(now + REVEAL_LEAVE + MIN_STEP * 2, &mut menu);
        assert!(!orb.showing());
        // A window that stays clear of the top leaves them alone.
        orb.set_windows([(8.0, 200.0, 600.0, 500.0)]);
        assert!(orb.showing());
    }

    #[test]
    fn compact_pieces_are_hidden_until_the_pointer_reaches_the_top_edge() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        let now = Instant::now();
        assert!(!orb.showing());
        orb.pointer_moved((683.0, 300.0).into(), now, &mut menu);
        assert!(!orb.showing(), "away from the edge nothing happens");
        orb.pointer_moved((1300.0, 1.0).into(), now, &mut menu);
        assert!(orb.showing(), "over the clock at the edge");
        // Between the pieces the edge does nothing.
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        orb.pointer_moved((400.0, 0.0).into(), now, &mut menu);
        assert!(!orb.showing());
    }

    #[test]
    fn without_autohide_the_pieces_ignore_windows() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        menu.configure(orb.configure(&MenuConfig {
            mode: MenuMode::Normal,
            autohide: false,
            ..MenuConfig::default()
        }));
        orb.set_windows([WINDOW]);
        assert!(orb.showing());
    }

    pub(super) fn orb_with_for_preview() -> (Orb, Menu) {
        orb_with(MenuMode::Normal, Vec::new())
    }

    /// Rest the pointer on `point` until its panel opens. Returns when.
    fn rest_on(
        orb: &mut Orb,
        menu: &mut Menu,
        point: Point<f64, Logical>,
        now: Instant,
    ) -> Instant {
        orb.pointer_moved(point, now, menu);
        orb.tick(now + HOVER_OPEN / 2, menu);
        assert!(
            !orb.power.open && !orb.dash.open,
            "passing over opens nothing"
        );
        let now = now + HOVER_OPEN;
        orb.tick(now, menu);
        now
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
        // It fades away behind the fullscreen window, then sleeps.
        assert_eq!(orb.next_wake(at), Some(FRAME));
        let at = settle(&mut orb, &mut menu, at);
        assert!(orb.veil.position() < 1.0, "hidden");
        assert_eq!(orb.next_wake(at), None);
        assert_eq!(orb.press(rest, at), OrbPress::Missed, "not clickable");
        // A shortcut still brings the second menu in front of it.
        orb.toggle_second();
        assert_eq!(orb.veil_target(), 100.0);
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
    fn a_press_squeezes_the_sphere_and_the_pointer_swells_it() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        orb.config.sway = false;
        let mut now = orb.started;
        assert_eq!(orb.breathe(now), 1.0);
        orb.pointer_moved(orb.rest_center(), now, &mut menu);
        now = settle(&mut orb, &mut menu, now);
        assert!((orb.breathe(now) - (1.0 + HOVER_GROW)).abs() < 1e-3);
        orb.press(orb.rest_center(), now);
        settle(&mut orb, &mut menu, now);
        assert!((orb.breathe(now) - PRESS_SCALE).abs() < 1e-3);
    }

    #[test]
    fn a_click_on_the_sphere_opens_the_second_menu_and_runs_an_item() {
        let items = vec![OrbItem {
            label: "Terminal".to_string(),
            action: "terminal".to_string(),
        }];
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, items);
        orb.config.sway = false;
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
        orb.config.sway = false;
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        let now = rest_on(&mut orb, &mut menu, Point::from((cx + cw / 2.0, 10.0)), now);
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
    fn hibernate_asks_twice_like_restart() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        orb.config.sway = false;
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        let now = rest_on(&mut orb, &mut menu, Point::from((cx + cw / 2.0, 10.0)), now);
        assert!(orb.power.open);
        let now = settle(&mut orb, &mut menu, now);
        let (px, _, _, _) = orb.power_rect();
        let hibernate = Point::from((px + 60.0, f64::from(POWER_HEADER + 2 * ROW + ROW / 2)));
        orb.pointer_moved(hibernate, now, &mut menu);
        assert_eq!(orb.power_hover, Some(MenuAction::Hibernate));
        orb.press(hibernate, now);
        assert_eq!(orb.release(hibernate, now), None, "first click asks");
        orb.press(hibernate, now);
        assert_eq!(
            orb.release(hibernate, now),
            Some(OrbOutput::Power(MenuAction::Hibernate))
        );
    }

    #[test]
    fn collapsing_the_shell_clears_a_pending_confirmation() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        orb.config.sway = false;
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        let now = rest_on(&mut orb, &mut menu, Point::from((cx + cw / 2.0, 10.0)), now);
        assert!(orb.power.open);
        let now = settle(&mut orb, &mut menu, now);
        let (px, _, _, _) = orb.power_rect();
        let restart = Point::from((px + 60.0, f64::from(POWER_HEADER + ROW + ROW / 2)));
        orb.pointer_moved(restart, now, &mut menu);
        orb.press(restart, now);
        assert_eq!(orb.release(restart, now), None, "first click asks");
        // Fold the shell and open it again inside the confirmation
        // window: one click must ask again, not restart.
        orb.toggle_expanded(&mut menu);
        orb.toggle_expanded(&mut menu);
        let now = settle(&mut orb, &mut menu, now);
        let now = rest_on(&mut orb, &mut menu, Point::from((cx + cw / 2.0, 10.0)), now);
        assert!(orb.power.open);
        let now = settle(&mut orb, &mut menu, now);
        orb.pointer_moved(restart, now, &mut menu);
        orb.press(restart, now);
        assert_eq!(orb.release(restart, now), None, "asks again after folding");
    }

    #[test]
    fn hovering_the_centre_opens_the_dashboard_and_leaving_folds_it() {
        let (mut orb, mut menu) = orb_with(MenuMode::Normal, Vec::new());
        orb.config.sway = false;
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (x, _, w, _) = orb.center_rect();
        let now = rest_on(&mut orb, &mut menu, Point::from((x + w / 2.0, 10.0)), now);
        assert!(orb.dash.open);
        assert!(!menu.is_open(), "the old bars stay shut");
        // Moving down into the panel keeps it.
        orb.pointer_moved(Point::from((683.0, 150.0)), now, &mut menu);
        orb.tick(now + LEAVE_DELAY + Duration::from_millis(1), &mut menu);
        assert!(orb.dash.open);
        orb.pointer_moved(Point::from((683.0, 700.0)), now, &mut menu);
        orb.tick(now + LEAVE_DELAY * 3, &mut menu);
        assert!(!orb.dash.open);
    }

    #[test]
    fn holding_the_sphere_no_longer_enters_the_edit_mode() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        let now = orb.started;
        orb.press(orb.rest_center(), now);
        orb.tick(now + LONG_PRESS * 2, &mut menu);
        assert!(!menu.is_open());
        assert_eq!(orb.release(orb.rest_center(), now + LONG_PRESS * 2), None);
        assert!(!orb.second.open, "a long hold is not a click");
    }

    #[test]
    fn compact_shows_only_the_sphere() {
        let (mut orb, mut menu) = orb_with(MenuMode::Compact, Vec::new());
        orb.config.sway = false;
        let now = settle(&mut orb, &mut menu, Instant::now());
        let (cx, _, cw, _) = orb.clock_rect();
        orb.pointer_moved(Point::from((cx + cw / 2.0, 10.0)), now, &mut menu);
        assert!(!orb.power.open);
        assert_eq!(orb.expand_progress(), 0.0);
        orb.toggle_expanded(&mut menu);
        let now = settle(&mut orb, &mut menu, now);
        assert!(orb.pieces_down());
        rest_on(&mut orb, &mut menu, Point::from((cx + cw / 2.0, 10.0)), now);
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

/// Pictures of the shell for a look at the design:
/// `VERYON_PREVIEW=/some/dir cargo test -p veryon preview -- --ignored`.
#[cfg(test)]
mod preview {
    use super::*;

    fn save(buffer: &mut MemoryRenderBuffer, (w, h): (i32, i32), name: &str) {
        let Ok(dir) = std::env::var("VERYON_PREVIEW") else {
            return;
        };
        let mut rgba = Vec::new();
        let mut context = buffer.render();
        let _ = context.draw(|memory| {
            for pixel in memory.as_chunks::<4>().0.iter().take((w * h) as usize) {
                let a = pixel[3];
                // Over a dark wallpaper-ish grey, so the shapes show.
                let bg = [38u16, 40, 48];
                let over =
                    |c: u8, b: u16| (u16::from(c) + b * u16::from(255 - a) / 255).min(255) as u8;
                rgba.extend([
                    over(pixel[2], bg[0]),
                    over(pixel[1], bg[1]),
                    over(pixel[0], bg[2]),
                    255,
                ]);
            }
            Ok::<_, ()>(Vec::new())
        });
        drop(context);
        image::save_buffer(
            format!("{dir}/{name}.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }

    #[test]
    #[ignore]
    fn preview() {
        let (mut orb, mut menu) = super::tests::orb_with_for_preview();
        let now = Instant::now();
        orb.clock = ("14:07".into(), "seg 07 dez".into());
        orb.clock_minute = Some(u64::MAX);
        orb.redraw_pills();
        let pill = (CLOCK_WIDTH + RADIUS as i32 + 2 * FILLET as i32, PILL_HEIGHT);
        save(&mut orb.clock_pill, pill, "clock");
        let center = (CENTER_WIDTH + 2 * FILLET as i32, PILL_HEIGHT);
        save(&mut orb.center_pill, center, "center");
        orb.power.open = true;
        orb.power.grow.set_position(100.0);
        orb.power_glide.aim(Some(POWER_HEADER + ROW));
        orb.power_glide.shown.set_position(100.0);
        orb.redraw_power();
        let size = (
            POWER_WIDTH + RADIUS as i32 + 2 * FILLET as i32,
            orb.power.size.1,
        );
        save(&mut orb.power.buffer, size, "power");
        orb.dashboard.opening(now);
        let mut at = now;
        for _ in 0..100 {
            at += Duration::from_millis(16);
            orb.dashboard.tick(at, 0.016);
        }
        orb.dashboard.note("Download concluído", at);
        orb.dashboard.feeds.media = Some(feeds::Media {
            player: "org.mpris.MediaPlayer2.preview".into(),
            title: "Clair de Lune".into(),
            artist: "Claude Debussy".into(),
            playing: true,
        });
        orb.dashboard.feeds.weather = Some(feeds::Weather {
            icon: "⛅".into(),
            temperature: "24°C".into(),
            condition: "Parcialmente nublado".into(),
        });
        orb.dashboard.feeds.weather_known = true;
        orb.dashboard
            .set_month_for_preview(feeds::Month::of(2026, 12, 12));
        let colors = orb.colors();
        orb.dashboard.redraw(&colors, true, 1.0, at);
        let size = (
            orb.dashboard.width() + 2 * FILLET as i32,
            orb.dashboard.height(),
        );
        save(&mut orb.dashboard.buffer, size, "dashboard");
        // In the colours of the configuration in use, when there is one.
        let theme = veryon_core::Config::load_or_default(&veryon_core::Config::default_path())
            .map(|config| config.theme)
            .unwrap_or_default();
        orb.restyle(&theme.palette());
        let side = orb.sphere_side();
        for style in [
            veryon_core::SphereStyle::Siri,
            veryon_core::SphereStyle::Pearl,
            veryon_core::SphereStyle::Flat,
            veryon_core::SphereStyle::Liquid,
            veryon_core::SphereStyle::Classic,
        ] {
            orb.config.style = style;
            orb.config.radius = 40.0;
            let side = orb.sphere_side();
            orb.redraw_sphere(now);
            save(
                &mut orb.sphere,
                (side, side),
                &format!("sphere-{style:?}-big"),
            );
            orb.config.radius = 16.0;
            let side = orb.sphere_side();
            orb.redraw_sphere(now);
            save(&mut orb.sphere, (side, side), &format!("sphere-{style:?}"));
        }
        let _ = side;
        // The four side by side, big and at their real size, to compare.
        if let Ok(dir) = std::env::var("VERYON_PREVIEW") {
            let names = ["Pearl", "Flat", "Liquid", "Classic"];
            let open =
                |name: String| image::open(format!("{dir}/{name}.png")).map(|i| i.to_rgba8());
            if let Ok(pictures) = names
                .iter()
                .map(|name| {
                    Ok((
                        open(format!("sphere-{name}-big"))?,
                        open(format!("sphere-{name}"))?,
                    ))
                })
                .collect::<Result<Vec<_>, image::ImageError>>()
            {
                let cell = pictures[0].0.width() + 16;
                let height = pictures[0].0.height() + pictures[0].1.height() + 24;
                let mut sheet = image::RgbaImage::from_pixel(
                    cell * 4 + 16,
                    height,
                    image::Rgba([38, 40, 48, 255]),
                );
                for (index, (big, small)) in pictures.iter().enumerate() {
                    let x = 16 + cell * index as u32;
                    image::imageops::overlay(&mut sheet, big, i64::from(x), 8);
                    let sx = x + (big.width() - small.width()) / 2;
                    image::imageops::overlay(
                        &mut sheet,
                        small,
                        i64::from(sx),
                        i64::from(big.height() + 12),
                    );
                }
                sheet.save(format!("{dir}/esferas.png")).ok();
            }
        }
        let _ = &mut menu;
    }
}

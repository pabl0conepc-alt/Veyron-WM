//! The Fluent shell's taskbar: a strip along the bottom edge over a tint of
//! the wallpaper. The start button and the apps sit in the middle (or at
//! the left end); quick settings and the clock at the right end. A running
//! app has a short mark under it, stretched and coloured while it has the
//! focus.
//!
//! The strip is drawn on the CPU only when something on it changes; the app
//! icons are separate pictures scaled on the GPU.

use std::{collections::HashMap, time::Duration};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veyron_core::{DesktopEntry, Spring, SpringConfig, TaskbarAlign};

use super::super::menu::{buffer_from, empty_buffer, Colors};
use super::super::orb::icons::{Icon, ICON_SIZE};
use super::super::orb::launcher::initial_tile;
use super::super::orb::{push, upload};
use super::super::ZoomElement;
use super::{paint_through, Through};
use crate::ui::kit::{self, fill_rounded, Interaction, Rect};
use crate::ui::tokens::{radius, with_alpha, Ink};
use crate::ui::{font, Canvas};

/// Height of the taskbar.
pub const HEIGHT: i32 = 48;
/// The square a button's highlight fills.
const SLOT: f32 = 40.0;
const GAP: f32 = 4.0;
/// An app icon's drawn size.
const ICON: f64 = 24.0;
/// The start button's mark.
const LOGO: u32 = 24;
/// Distance from the screen's edges to the outermost buttons.
const EDGE: f32 = 12.0;
const TRAY_W: f32 = 96.0;
const CLOCK_W: f32 = 86.0;

/// The pill's stretch when an app gains or loses the focus.
const PILL: SpringConfig = SpringConfig::QUICK;

/// An app on the taskbar.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskApp {
    /// The app id (what a new pin is saved as).
    pub key: String,
    pub name: String,
    pub entry: Option<DesktopEntry>,
    /// The app id its windows carry, when it has some.
    pub window_app: Option<String>,
}

impl TaskApp {
    pub fn running(&self) -> bool {
        self.window_app.is_some()
    }
}

/// A place on the taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Start,
    App(usize),
    /// Network, sound and battery: quick settings.
    Tray,
    Clock,
}

/// What a click on the taskbar asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskbarOutput {
    Start,
    Launch(DesktopEntry),
    /// Bring forward a window of this app (its app id).
    Focus(String),
    Tray,
    Clock,
}

#[derive(Debug)]
pub struct Taskbar {
    output: (i32, i32),
    align: TaskbarAlign,
    apps: Vec<TaskApp>,
    /// The app id of the window in focus.
    focused: Option<String>,
    /// Each app's mark: 0 running, 1 focused.
    pills: HashMap<String, Spring>,
    clock: (String, String),
    battery: Option<(u8, bool)>,
    /// Notifications not seen yet: a count beside the clock.
    unread: u32,
    hover: Option<Spot>,
    held: Option<Spot>,
    /// Which flyout is open, so its button stays lit.
    open: Option<Spot>,
    hidden: bool,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
    icons: IconCache,
}

impl Default for Taskbar {
    fn default() -> Self {
        Self {
            output: (1, 1),
            align: TaskbarAlign::Center,
            apps: Vec::new(),
            focused: None,
            pills: HashMap::new(),
            clock: (String::new(), String::new()),
            battery: None,
            unread: 0,
            hover: None,
            held: None,
            open: None,
            hidden: false,
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
            icons: IconCache::default(),
        }
    }
}

impl Taskbar {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width, height) != self.output {
            self.output = (width.max(1), height.max(1));
            self.dirty = true;
        }
    }

    pub fn set_align(&mut self, align: TaskbarAlign) {
        if align != self.align {
            self.align = align;
            self.dirty = true;
        }
    }

    /// The apps (pinned, then running) and the app in focus.
    pub fn set_apps(&mut self, apps: Vec<TaskApp>, focused: Option<String>) {
        if apps != self.apps || focused != self.focused {
            self.pills
                .retain(|key, _| apps.iter().any(|app| &app.key == key));
            for app in &apps {
                self.pills.entry(app.key.clone()).or_insert_with(|| {
                    // A newly running app starts with the plain mark.
                    Spring::new(0.0)
                });
            }
            self.apps = apps;
            self.focused = focused;
            self.dirty = true;
        }
    }

    pub fn set_clock(&mut self, clock: (String, String), battery: Option<(u8, bool)>) {
        if clock != self.clock || battery != self.battery {
            self.clock = clock;
            self.battery = battery;
            self.dirty = true;
        }
    }

    pub fn set_unread(&mut self, unread: u32) {
        if unread != self.unread {
            self.unread = unread;
            self.dirty = true;
        }
    }

    /// The flyout that is open (its button stays lit).
    pub fn set_open(&mut self, open: Option<Spot>) {
        if open != self.open {
            self.open = open;
            self.dirty = true;
        }
    }

    /// A fullscreen window covers the taskbar.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    pub fn restyle(&mut self) {
        self.icons = IconCache::default();
        self.dirty = true;
    }

    fn top(&self) -> f32 {
        (self.output.1 - HEIGHT) as f32
    }

    /// Whether the app `index` has the focus.
    fn is_focused(&self, app: &TaskApp) -> bool {
        match (&self.focused, &app.window_app) {
            (Some(focused), Some(window)) => focused == window,
            _ => false,
        }
    }

    /// Every spot and its rectangle, in taskbar pixels (y 0 at its top).
    pub fn layout(&self) -> Vec<(Spot, Rect)> {
        let w = self.output.0 as f32;
        let y = (HEIGHT as f32 - SLOT) / 2.0;
        let count = 1 + self.apps.len();
        let group = count as f32 * (SLOT + GAP) - GAP;
        let tray_x = w - EDGE - CLOCK_W - GAP - TRAY_W;
        let mut x = match self.align {
            TaskbarAlign::Center => ((w - group) / 2.0).max(EDGE),
            TaskbarAlign::Left => EDGE,
        };
        let mut spots = Vec::with_capacity(count + 2);
        for index in 0..count {
            // Apps that would run into the tray are left out.
            if x + SLOT > tray_x - GAP {
                break;
            }
            let spot = if index == 0 {
                Spot::Start
            } else {
                Spot::App(index - 1)
            };
            spots.push((spot, Rect::new(x, y, SLOT, SLOT)));
            x += SLOT + GAP;
        }
        spots.push((Spot::Tray, Rect::new(tray_x, y, TRAY_W, SLOT)));
        spots.push((Spot::Clock, Rect::new(w - EDGE - CLOCK_W, y, CLOCK_W, SLOT)));
        spots
    }

    /// The spot under a point on screen.
    pub fn spot_at(&self, point: Point<f64, Logical>) -> Option<Spot> {
        if self.hidden {
            return None;
        }
        let (x, y) = (point.x as f32, point.y as f32 - self.top());
        if y < 0.0 {
            return None;
        }
        self.layout()
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(spot, _)| spot)
    }

    /// Whether the point falls on the visible taskbar.
    pub fn covers(&self, point: Point<f64, Logical>) -> bool {
        !self.hidden && point.y >= f64::from(self.top()) && point.y < f64::from(self.output.1)
    }

    /// The app under the point, with the centre and the top of its button on
    /// screen (for its menu).
    pub fn app_at(&self, point: Point<f64, Logical>) -> Option<(TaskApp, f64, f64)> {
        let Spot::App(index) = self.spot_at(point)? else {
            return None;
        };
        let (_, rect) = self
            .layout()
            .into_iter()
            .find(|(spot, _)| *spot == Spot::App(index))?;
        let (cx, _) = rect.center();
        Some((
            self.apps.get(index)?.clone(),
            f64::from(cx),
            f64::from(self.top() + rect.y - 6.0),
        ))
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        let hover = self.spot_at(point);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
            return true;
        }
        false
    }

    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.covers(point) {
            return false;
        }
        self.held = self.spot_at(point);
        self.dirty = true;
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(&mut self, point: Point<f64, Logical>) -> Option<TaskbarOutput> {
        let held = self.held.take()?;
        self.dirty = true;
        if self.spot_at(point) != Some(held) {
            return None;
        }
        match held {
            Spot::Start => Some(TaskbarOutput::Start),
            Spot::Tray => Some(TaskbarOutput::Tray),
            Spot::Clock => Some(TaskbarOutput::Clock),
            Spot::App(index) => {
                let app = self.apps.get(index)?;
                match (&app.window_app, &app.entry) {
                    (Some(window), _) => Some(TaskbarOutput::Focus(window.clone())),
                    (None, Some(entry)) => Some(TaskbarOutput::Launch(entry.clone())),
                    (None, None) => None,
                }
            }
        }
    }

    /// Move the marks; returns whether the picture changes.
    pub fn tick(&mut self, dt: f64) -> bool {
        let mut moving = false;
        for app in &self.apps {
            let target = if self.is_focused(app) { 1.0 } else { 0.0 };
            if let Some(spring) = self.pills.get_mut(&app.key) {
                if !spring.is_settled(target * 100.0, &PILL) {
                    spring.step(target * 100.0, dt, &PILL);
                    if spring.is_settled(target * 100.0, &PILL) {
                        spring.set_position(target * 100.0);
                    }
                    moving = true;
                }
            }
        }
        if moving {
            self.dirty = true;
        }
        moving
    }

    pub fn moving(&self) -> bool {
        self.apps.iter().any(|app| {
            let target = if self.is_focused(app) { 100.0 } else { 0.0 };
            self.pills
                .get(&app.key)
                .is_some_and(|spring| !spring.is_settled(target, &PILL))
        })
    }

    pub fn next_wake(&self) -> Option<Duration> {
        (self.moving() || self.dirty).then_some(Duration::from_millis(16))
    }

    /// Read the icons it needs and draw the strip again if it changed.
    pub fn prepare(
        &mut self,
        icons: &HashMap<String, Icon>,
        colors: &Colors,
        ink: &Ink,
        through: Option<Through>,
    ) -> bool {
        for app in &self.apps {
            self.icons
                .prepare(&app.key, &app.name, app.entry.as_ref(), icons, colors);
        }
        if !self.dirty {
            return false;
        }
        self.dirty = false;
        let canvas = self.draw(ink, through);
        upload(&mut self.buffer, &mut self.drawn, &canvas);
        true
    }

    fn state_of(&self, spot: Spot) -> Interaction {
        Interaction {
            hover: self.hover == Some(spot),
            pressed: self.held == Some(spot) && self.hover == Some(spot),
            disabled: false,
            focused: false,
        }
    }

    /// The strip: the tint, the highlights, the marks, the tray and the
    /// clock. Icons are drawn over it on the GPU.
    pub fn draw(&self, ink: &Ink, through: Option<Through>) -> Canvas {
        let (w, h) = (self.output.0, HEIGHT);
        let mut canvas = Canvas::new(w, h);
        let full = (0.0, 0.0, w as f32, h as f32);
        // Mica: the frosted wallpaper under a strong tint of the surface.
        let tint = if let Some(through) = through {
            paint_through(&mut canvas, full, through, |_, _| 1.0);
            with_alpha(ink.surface, 0.82)
        } else {
            with_alpha(ink.surface, 0.96)
        };
        fill_rounded(
            &mut canvas,
            Rect::new(0.0, 0.0, w as f32, h as f32),
            0.0,
            tint,
        );
        fill_rounded(
            &mut canvas,
            Rect::new(0.0, 0.0, w as f32, 1.0),
            0.0,
            with_alpha(ink.outline, 0.7),
        );
        let Some(font) = font() else {
            return canvas;
        };
        for (spot, rect) in self.layout() {
            let state = self.state_of(spot);
            let lit = self.open == Some(spot);
            let mut fill = [0.0; 4];
            if lit {
                fill = with_alpha(ink.text, 0.10);
            }
            if state.pressed {
                fill = with_alpha(ink.text, 0.06);
            } else if state.hover {
                fill = with_alpha(ink.text, if lit { 0.14 } else { 0.08 });
            }
            fill_rounded(&mut canvas, rect, radius::SMALL, fill);
            let (cx, cy) = rect.center();
            match spot {
                Spot::Start => self.draw_logo(&mut canvas, cx, cy, state.pressed),
                Spot::App(index) => {
                    let Some(app) = self.apps.get(index) else {
                        continue;
                    };
                    if app.running() {
                        let focus = self
                            .pills
                            .get(&app.key)
                            .map_or(0.0, |spring| spring.position() / 100.0)
                            as f32;
                        kit::pill(&mut canvas, cx, rect.bottom() - 3.0, focus, ink);
                    }
                }
                Spot::Tray => {
                    let ink_icon = ink.text;
                    wifi(&mut canvas, rect.x + 20.0, cy + 1.0, ink_icon);
                    speaker(&mut canvas, rect.x + 46.0, cy, ink_icon);
                    if let Some((percent, charging)) = self.battery {
                        battery(&mut canvas, rect.x + 62.0, cy, percent, charging, ink);
                    }
                }
                Spot::Clock => {
                    let (time, date) = &self.clock;
                    let face = font.label();
                    let small = &font.faces[0];
                    let right = rect.right() - 8.0;
                    let tw = face.measure(time) as f32;
                    let dw = small.measure(date) as f32;
                    canvas.text(
                        face,
                        time,
                        (right - tw).round() as i32,
                        (rect.y + 4.0) as i32 + face.ascent,
                        ink.text,
                        font.coverage,
                    );
                    canvas.text(
                        small,
                        date,
                        (right - dw).round() as i32,
                        (rect.y + 21.0) as i32 + small.ascent,
                        ink.muted,
                        font.coverage,
                    );
                    if self.unread > 0 {
                        let left = right - tw.max(dw);
                        kit::badge(&mut canvas, font, left - 14.0, cy, self.unread, ink);
                    }
                }
            }
        }
        canvas
    }

    fn draw_logo(&self, canvas: &mut Canvas, cx: f32, cy: f32, pressed: bool) {
        static PIXELS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let pixels = PIXELS
            .get_or_init(|| veyron_core::logo::render(LOGO, veyron_core::logo::LogoStyle::Orb));
        // Pressed, the mark sinks a little, like a key.
        let shrink = if pressed { 2 } else { 0 };
        let side = LOGO as i32;
        let (x0, y0) = (
            (cx - side as f32 / 2.0).round() as i32,
            (cy - side as f32 / 2.0).round() as i32,
        );
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = ((index as i32) % side, (index as i32) / side);
            if shrink > 0
                && (x < shrink / 2
                    || y < shrink / 2
                    || x >= side - shrink / 2
                    || y >= side - shrink / 2)
            {
                continue;
            }
            let color = [
                f32::from(pixel[0]) / 255.0,
                f32::from(pixel[1]) / 255.0,
                f32::from(pixel[2]) / 255.0,
                1.0,
            ];
            canvas.blend(x0 + x, y0 + y, color, f32::from(pixel[3]) / 255.0);
        }
    }

    /// The strip and the icons over it.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if self.hidden {
            return elements;
        }
        let top = f64::from(self.top());
        // The icons first: in front of the strip.
        for (spot, rect) in self.layout() {
            let Spot::App(index) = spot else {
                continue;
            };
            let Some(buffer) = self
                .apps
                .get(index)
                .and_then(|app| self.icons.get(&app.key, app.entry.as_ref()))
            else {
                continue;
            };
            let pressed = self.state_of(spot).pressed;
            let size = if pressed { ICON * 0.86 } else { ICON };
            let (cx, cy) = rect.center();
            let location = Point::from((
                f64::from(cx) - size / 2.0,
                top + f64::from(cy) - size / 2.0 - 1.0,
            ));
            push(
                &mut elements,
                renderer,
                buffer,
                location,
                1.0,
                location,
                (size / f64::from(ICON_SIZE), size / f64::from(ICON_SIZE)),
            );
        }
        push(
            &mut elements,
            renderer,
            &self.buffer,
            Point::from((0.0, top)),
            1.0,
            Point::from((0.0, top)),
            (1.0, 1.0),
        );
        elements
    }
}

/// App icons as GPU pictures: by icon name, or a letter tile by app key
/// for an app without one.
#[derive(Debug, Default)]
pub struct IconCache {
    map: HashMap<String, MemoryRenderBuffer>,
}

impl IconCache {
    /// Make the picture for this app if it is not there yet.
    pub fn prepare(
        &mut self,
        key: &str,
        name: &str,
        entry: Option<&DesktopEntry>,
        icons: &HashMap<String, Icon>,
        colors: &Colors,
    ) {
        let icon_name = entry.and_then(|entry| entry.icon.as_deref());
        if let Some((icon_name, icon)) =
            icon_name.and_then(|icon_name| icons.get(icon_name).map(|icon| (icon_name, icon)))
        {
            if !self.map.contains_key(icon_name) {
                self.map.insert(
                    icon_name.to_string(),
                    MemoryRenderBuffer::from_slice(
                        &icon.pixels,
                        smithay::backend::allocator::Fourcc::Argb8888,
                        (ICON_SIZE as i32, ICON_SIZE as i32),
                        1,
                        smithay::utils::Transform::Normal,
                        None,
                    ),
                );
            }
            return;
        }
        let letter = format!("letter:{key}");
        self.map.entry(letter).or_insert_with(|| {
            let side = ICON_SIZE as i32;
            let mut canvas = Canvas::new(side, side);
            canvas.pixels = initial_tile(name, colors);
            buffer_from(&canvas)
        });
    }

    pub fn get(&self, key: &str, entry: Option<&DesktopEntry>) -> Option<&MemoryRenderBuffer> {
        entry
            .and_then(|entry| entry.icon.as_deref())
            .and_then(|name| self.map.get(name))
            .or_else(|| self.map.get(&format!("letter:{key}")))
    }
}

/// Wi-Fi: three arcs over a dot, opening upwards.
fn wifi(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let base = cy + 6.0;
    let reach = 10;
    for y in cy as i32 - reach..=cy as i32 + reach {
        for x in cx as i32 - reach..=cx as i32 + reach {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - cx, py - base);
            let distance = dx.hypot(dy);
            // Only the wedge above the dot, 45° each side.
            let inside_wedge = dy < 0.0 && dx.abs() <= -dy * 1.05;
            let mut coverage: f32 = 0.0;
            if inside_wedge {
                for r in [4.5_f32, 8.5, 12.5] {
                    coverage = coverage.max((1.0 - ((distance - r).abs() - 0.6)).clamp(0.0, 1.0));
                }
            }
            coverage = coverage.max((1.6 - distance).clamp(0.0, 1.0));
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A speaker with two sound waves.
fn speaker(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let reach = 10;
    for y in cy as i32 - reach..=cy as i32 + reach {
        for x in cx as i32 - reach..=cx as i32 + reach {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - cx, py - cy);
            // The body: a small box and a cone widening to the right.
            let box_ = (dx + 5.0).abs().max(0.0) <= 2.0 && dy.abs() <= 2.5;
            let cone = (-3.0..=1.5).contains(&dx) && dy.abs() <= 2.5 + (dx + 3.0) * 1.0;
            let mut coverage: f32 = if box_ || cone { 1.0 } else { 0.0 };
            if dx > 2.5 {
                let distance = (dx - 0.5).hypot(dy);
                for r in [4.5_f32, 7.5] {
                    if dy.abs() < (dx - 0.5) * 1.2 {
                        coverage =
                            coverage.max((1.0 - ((distance - r).abs() - 0.55)).clamp(0.0, 1.0));
                    }
                }
            }
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
}

/// A small battery lying on its side, filled to its charge.
pub(super) fn battery(
    canvas: &mut Canvas,
    x: f32,
    cy: f32,
    percent: u8,
    charging: bool,
    ink: &Ink,
) {
    let body = Rect::new(x, cy - 5.5, 22.0, 11.0);
    kit::stroke_rounded(canvas, body, 3.0, 1.2, with_alpha(ink.text, 0.8));
    fill_rounded(
        canvas,
        Rect::new(body.right() + 0.5, cy - 2.5, 2.0, 5.0),
        1.0,
        with_alpha(ink.text, 0.8),
    );
    let level = f32::from(percent.min(100)) / 100.0;
    let color = if percent <= 15 && !charging {
        ink.danger
    } else if charging {
        [0.30, 0.78, 0.40, 1.0]
    } else {
        ink.text
    };
    fill_rounded(
        canvas,
        Rect::new(
            body.x + 2.5,
            body.y + 2.5,
            (body.w - 5.0) * level,
            body.h - 5.0,
        ),
        1.5,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(app_id: &str, name: &str) -> DesktopEntry {
        DesktopEntry {
            app_id: app_id.into(),
            name: name.into(),
            argv: vec![app_id.into()],
            terminal: false,
            icon: None,
        }
    }

    fn app(key: &str, running: bool) -> TaskApp {
        TaskApp {
            key: key.into(),
            name: key.into(),
            entry: Some(entry(key, key)),
            window_app: running.then(|| key.to_string()),
        }
    }

    fn taskbar(align: TaskbarAlign) -> Taskbar {
        let mut taskbar = Taskbar::default();
        taskbar.set_output(1366, 768);
        taskbar.set_align(align);
        taskbar.set_apps(
            vec![app("firefox", true), app("kitty", false)],
            Some("firefox".into()),
        );
        taskbar
    }

    fn at(taskbar: &Taskbar, spot: Spot) -> Point<f64, Logical> {
        let (_, rect) = taskbar
            .layout()
            .into_iter()
            .find(|(s, _)| *s == spot)
            .expect("spot laid out");
        let (cx, cy) = rect.center();
        Point::from((f64::from(cx), f64::from(768 - HEIGHT) + f64::from(cy)))
    }

    #[test]
    fn centred_the_group_sits_in_the_middle_and_left_at_the_edge() {
        let centre = taskbar(TaskbarAlign::Center);
        let spots = centre.layout();
        let first = spots[0].1;
        let last_app = spots[2].1;
        let middle = (first.x + last_app.right()) / 2.0;
        assert!((middle - 683.0).abs() < 1.0, "group centred: {middle}");
        let left = taskbar(TaskbarAlign::Left);
        assert_eq!(left.layout()[0].1.x, EDGE);
        // The tray and the clock stay at the right end either way.
        let clock = spots
            .iter()
            .find(|(s, _)| *s == Spot::Clock)
            .expect("clock")
            .1;
        assert!((clock.right() - (1366.0 - EDGE)).abs() < 0.5);
    }

    #[test]
    fn a_click_focuses_a_running_app_and_starts_a_pinned_one() {
        let mut taskbar = taskbar(TaskbarAlign::Center);
        let firefox = at(&taskbar, Spot::App(0));
        assert!(taskbar.press(firefox));
        assert_eq!(
            taskbar.release(firefox),
            Some(TaskbarOutput::Focus("firefox".into()))
        );
        let kitty = at(&taskbar, Spot::App(1));
        taskbar.press(kitty);
        assert_eq!(
            taskbar.release(kitty),
            Some(TaskbarOutput::Launch(entry("kitty", "kitty")))
        );
        let start = at(&taskbar, Spot::Start);
        taskbar.press(start);
        assert_eq!(taskbar.release(start), Some(TaskbarOutput::Start));
        // Released elsewhere: nothing.
        taskbar.press(start);
        assert_eq!(taskbar.release(kitty), None);
    }

    #[test]
    fn the_tray_and_the_clock_answer_and_the_desktop_above_does_not() {
        let mut taskbar = taskbar(TaskbarAlign::Center);
        let tray = at(&taskbar, Spot::Tray);
        taskbar.press(tray);
        assert_eq!(taskbar.release(tray), Some(TaskbarOutput::Tray));
        let clock = at(&taskbar, Spot::Clock);
        taskbar.press(clock);
        assert_eq!(taskbar.release(clock), Some(TaskbarOutput::Clock));
        assert!(!taskbar.press(Point::from((683.0, 300.0))));
        taskbar.set_hidden(true);
        assert!(!taskbar.press(tray));
    }

    #[test]
    fn the_focused_apps_mark_stretches_and_moves_with_the_focus() {
        let mut taskbar = taskbar(TaskbarAlign::Center);
        for _ in 0..60 {
            taskbar.tick(1.0 / 60.0);
        }
        assert!(!taskbar.moving());
        assert_eq!(taskbar.pills["firefox"].position(), 100.0);
        assert_eq!(taskbar.pills["kitty"].position(), 0.0);
        taskbar.set_apps(
            vec![app("firefox", true), app("kitty", true)],
            Some("kitty".into()),
        );
        assert!(taskbar.moving());
        for _ in 0..60 {
            taskbar.tick(1.0 / 60.0);
        }
        assert_eq!(taskbar.pills["kitty"].position(), 100.0);
        assert_eq!(taskbar.pills["firefox"].position(), 0.0);
    }

    #[test]
    fn a_right_click_finds_the_app_and_where_its_menu_goes() {
        let taskbar = taskbar(TaskbarAlign::Center);
        let (app, center, top) = taskbar.app_at(at(&taskbar, Spot::App(1))).expect("an app");
        assert_eq!(app.key, "kitty");
        assert!(!app.running());
        assert!(top < f64::from(768 - HEIGHT));
        assert!(center > 600.0 && center < 800.0);
    }
}

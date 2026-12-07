//! The sphere's app launcher: a tall panel down the left side of the screen
//! that unrolls out of the sphere (the magic lamp) with the installed
//! applications as a column of icons. Icons under the pointer grow and rise
//! out of the panel like the macOS Dock; the one clicked recoils, the panel
//! rolls back into the sphere and the application starts.
//!
//! Applications and icons are read on a thread of their own the first time
//! the launcher opens (and again when it opens after a while), so opening
//! never waits for the disk. Until an icon arrives the app shows its
//! initial.

use std::{
    collections::HashMap,
    sync::{
        mpsc::{channel, Receiver, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};

use smithay::{
    backend::allocator::Fourcc,
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
            Kind,
        },
        gles::GlesRenderer,
    },
    utils::{Logical, Physical, Point, Rectangle, Scale, Transform},
};
use veyron_core::{
    motion::{Spring, SpringConfig},
    DesktopEntry,
};

use super::super::menu::{buffer_from, empty_buffer, Colors};
use super::super::menu_layout::MARGIN;
use super::super::{SceneElement, ZoomElement};
use super::icons::{self, Icon, ICON_SIZE};
use super::lamp;
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// Panel width; icons at rest, the space each takes, and the padding.
pub const PANEL_WIDTH: i32 = 92;
const ICON: f64 = 46.0;
const SLOT: f64 = 58.0;
const PAD: f64 = 14.0;
const RADIUS: f32 = 26.0;
/// The Dock: how much an icon grows at most, how far the growth reaches
/// (pixels), and how much of its growth it rises out of the panel.
const MAGNIFY: f64 = 0.5;
const REACH: f64 = 68.0;
const RISE: f64 = 0.55;
/// The clicked icon recoils to this size, this quickly.
const RECOIL_SCALE: f64 = 0.8;
const RECOIL: Duration = Duration::from_millis(110);
/// Applications are read again when the launcher opens after this long.
const RESCAN: Duration = Duration::from_secs(30);
const FRAME: Duration = Duration::from_millis(16);
const POLL: Duration = Duration::from_millis(50);

/// Unrolling out of the sphere.
const OPEN: SpringConfig = SpringConfig {
    stiffness: 210.0,
    damping: 24.0,
    mass: 1.0,
};
/// Rolling back quickly after a click.
const SNAP: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 42.0,
    mass: 1.0,
};
/// The Dock's growth as the pointer comes and goes.
const HOVER: SpringConfig = SpringConfig {
    stiffness: 420.0,
    damping: 38.0,
    mass: 1.0,
};

enum Message {
    Apps(Vec<DesktopEntry>),
    Icon(String, Icon),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Message::Apps(apps) => write!(f, "Apps({})", apps.len()),
            Message::Icon(name, _) => write!(f, "Icon({name})"),
        }
    }
}

/// An application's picture: premultiplied BGRA, `ICON_SIZE` square.
#[derive(Debug)]
struct Tile {
    buffer: MemoryRenderBuffer,
    /// Shared with the decoded icon: no copy per tile.
    pixels: Arc<[u8]>,
}

/// The panel with its icons at rest, as one picture for the lamp.
struct Snapshot(Canvas);

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Snapshot({}×{})", self.0.width, self.0.height)
    }
}

/// Where an icon is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    index: usize,
    center: (f64, f64),
    size: f64,
}

#[derive(Debug)]
pub struct Launcher {
    open: bool,
    /// Opened by the pointer resting on the sphere's corner: leaving closes it.
    pub(super) by_hover: bool,
    grow: Spring,
    snap: bool,
    /// Opened or closed from the keyboard (a super tap): a shortcut used all
    /// day must not wait for a show, so the lamp runs at the snap's pace.
    quick: bool,
    apps: Vec<DesktopEntry>,
    icons: HashMap<String, Icon>,
    tiles: HashMap<String, Tile>,
    receiver: Option<Receiver<Message>>,
    scanned: Option<Instant>,
    /// First app shown (the list scrolls a whole icon at a time).
    first: usize,
    /// Scrolling not yet worth a whole icon.
    scroll_rest: f64,
    pointer: Option<Point<f64, Logical>>,
    hover: Spring,
    pressed: Option<usize>,
    recoil: Option<(usize, Instant)>,
    output: (i32, i32),
    top: f64,
    origin: (f64, f64),
    colors: Option<Colors>,
    background: MemoryRenderBuffer,
    background_dirty: bool,
    snapshot: Option<Snapshot>,
    warped: MemoryRenderBuffer,
    /// The lamp's picture, kept between frames (see [`lamp::genie_into`]).
    warp_canvas: Snapshot,
    warped_size: (i32, i32),
    warped_frame: lamp::Frame,
    warped_at: f64,
    tooltip: Option<(usize, MemoryRenderBuffer, (i32, i32))>,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            open: false,
            by_hover: false,
            grow: Spring::new(0.0),
            snap: false,
            quick: false,
            apps: Vec::new(),
            icons: HashMap::new(),
            tiles: HashMap::new(),
            receiver: None,
            scanned: None,
            first: 0,
            scroll_rest: 0.0,
            pointer: None,
            hover: Spring::new(0.0),
            pressed: None,
            recoil: None,
            output: (1920, 1080),
            top: 60.0,
            origin: (20.0, 20.0),
            colors: None,
            background: empty_buffer(),
            background_dirty: true,
            snapshot: None,
            warped: empty_buffer(),
            warp_canvas: Snapshot(Canvas::new(1, 1)),
            warped_size: (0, 0),
            warped_frame: lamp::Frame { x: 0.0, y: 0.0 },
            warped_at: -1.0,
            tooltip: None,
        }
    }
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Launcher {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn restyle(&mut self, colors: Colors) {
        self.colors = Some(colors);
        self.background_dirty = true;
        self.tiles.clear();
        self.snapshot = None;
    }

    /// The screen size, where the panel starts (below the sphere) and the
    /// point it unrolls out of.
    pub fn place(&mut self, output: (i32, i32), top: f64, origin: (f64, f64)) {
        if output != self.output || (top - self.top).abs() > 0.5 {
            self.output = output;
            self.top = top;
            self.background_dirty = true;
            self.snapshot = None;
        }
        self.origin = origin;
    }

    /// Open (re-reading the applications when it is time) or close.
    pub fn set_open(&mut self, open: bool, by_hover: bool, now: Instant) {
        if open == self.open {
            if open && !by_hover {
                self.by_hover = false;
            }
            return;
        }
        self.open = open;
        self.by_hover = open && by_hover;
        self.quick = false;
        self.pressed = None;
        if open {
            self.snap = false;
            self.recoil = None;
            self.hover.set_position(0.0);
            self.snapshot = None;
            if self
                .scanned
                .is_none_or(|at| now.duration_since(at) >= RESCAN)
            {
                self.rescan(now);
            }
        }
    }

    pub fn toggle(&mut self, now: Instant) {
        self.set_open(!self.open, false, now);
        self.quick = true;
    }

    /// Read the applications and their icons on a thread of their own.
    fn rescan(&mut self, now: Instant) {
        if self.receiver.is_some() {
            return;
        }
        self.scanned = Some(now);
        let known: Vec<String> = self.icons.keys().cloned().collect();
        let (sender, receiver) = channel();
        self.receiver = Some(receiver);
        let spawned = std::thread::Builder::new()
            .name("veyron-apps".to_string())
            .spawn(move || {
                let apps: Vec<DesktopEntry> = crate::apps::installed()
                    .into_iter()
                    .filter(|entry| !entry.terminal)
                    .collect();
                let names: Vec<String> = apps
                    .iter()
                    .filter_map(|entry| entry.icon.clone())
                    .filter(|name| !known.contains(name))
                    .collect();
                if sender.send(Message::Apps(apps)).is_err() {
                    return;
                }
                icons::load_all(names, |name, icon| {
                    sender.send(Message::Icon(name, icon)).is_ok()
                });
            });
        if spawned.is_err() {
            self.receiver = None;
        }
    }

    fn progress(&self) -> f64 {
        (self.grow.position() / 100.0).clamp(0.0, 1.05)
    }

    fn config(&self) -> &'static SpringConfig {
        if self.snap || self.quick {
            &SNAP
        } else {
            &OPEN
        }
    }

    fn target(&self) -> f64 {
        if self.open {
            100.0
        } else {
            0.0
        }
    }

    /// Fully out and not on its way back: icons are live.
    fn settled_open(&self) -> bool {
        self.open && self.grow.is_settled(100.0, self.config())
    }

    pub fn panel_rect(&self) -> (f64, f64, f64, f64) {
        let height = (f64::from(self.output.1) - self.top - MARGIN).max(SLOT + 2.0 * PAD);
        (MARGIN, self.top, f64::from(PANEL_WIDTH), height)
    }

    /// How many icons fit, and the most the list can scroll.
    fn rows(&self) -> usize {
        let (_, _, _, h) = self.panel_rect();
        (((h - 2.0 * PAD) / SLOT).floor() as usize).max(1)
    }

    fn last_first(&self) -> usize {
        self.apps.len().saturating_sub(self.rows())
    }

    /// Whether `point` is on the panel (once it is mostly out).
    pub fn contains(&self, point: Point<f64, Logical>) -> bool {
        if self.progress() < 0.5 {
            return false;
        }
        let (x, y, w, h) = self.panel_rect();
        point.x >= x && point.y >= y && point.x < x + w && point.y < y + h
    }

    /// Where every visible icon is drawn: the Dock's growth around the
    /// pointer pushes its neighbours apart while the icon under the pointer
    /// stays under it.
    fn spots(&self, now: Instant) -> Vec<Spot> {
        let (x, y, w, _) = self.panel_rect();
        let strength = self.hover.position().clamp(0.0, 1.0);
        let last = (self.first + self.rows()).min(self.apps.len());
        let centers: Vec<f64> = (self.first..last)
            .map(|index| y + PAD + SLOT / 2.0 + (index - self.first) as f64 * SLOT)
            .collect();
        let pointer_y = self.pointer.map(|point| point.y);
        let extras: Vec<f64> = centers
            .iter()
            .map(|center| match pointer_y {
                Some(py) if strength > 0.0 => {
                    let distance = (py - center) / REACH;
                    strength * MAGNIFY * (-distance * distance).exp()
                }
                _ => 0.0,
            })
            .collect();
        // Extra height of each icon, and the shift that keeps the icon under
        // the pointer in place.
        let heights: Vec<f64> = extras.iter().map(|extra| extra * ICON).collect();
        let anchor: f64 = match pointer_y {
            Some(py) => centers
                .iter()
                .zip(&heights)
                .map(|(center, height)| {
                    height * ((py - (center - SLOT / 2.0)) / SLOT).clamp(0.0, 1.0)
                })
                .sum(),
            None => 0.0,
        };
        let mut before = 0.0;
        let mut spots = Vec::with_capacity(centers.len());
        for (offset, ((center, extra), height)) in
            centers.iter().zip(&extras).zip(&heights).enumerate()
        {
            let index = self.first + offset;
            let mut scale = 1.0 + extra;
            if let Some((clicked, at)) = self.recoil {
                if clicked == index {
                    let t = smooth(now.duration_since(at).as_secs_f64() / RECOIL.as_secs_f64());
                    scale = scale + (RECOIL_SCALE - scale) * t;
                }
            }
            let shift = before + height / 2.0 - anchor;
            before += height;
            spots.push(Spot {
                index,
                center: (x + w / 2.0 + extra * ICON * RISE, center + shift),
                size: ICON * scale,
            });
        }
        spots
    }

    fn icon_at(&self, point: Point<f64, Logical>, now: Instant) -> Option<usize> {
        if !self.settled_open() {
            return None;
        }
        let (x, _, w, _) = self.panel_rect();
        if point.x < x || point.x >= x + w + ICON * MAGNIFY * RISE + 8.0 {
            return None;
        }
        self.spots(now)
            .into_iter()
            .filter(|spot| (point.y - spot.center.1).abs() <= spot.size.max(SLOT) / 2.0)
            .min_by(|a, b| {
                (point.y - a.center.1)
                    .abs()
                    .total_cmp(&(point.y - b.center.1).abs())
            })
            .map(|spot| spot.index)
    }

    /// The pointer moved. Returns whether a frame must be drawn.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        if !self.open {
            return false;
        }
        let inside = self.contains(point);
        let was = self.pointer;
        self.pointer = inside.then_some(point);
        let hovered = self.icon_at(point, now);
        if hovered != self.tooltip.as_ref().map(|(index, _, _)| *index) {
            self.tooltip = hovered.and_then(|index| self.tooltip_for(index));
        }
        inside || was.is_some()
    }

    /// Scroll the list by wheel `notches` or touchpad `pixels` (positive:
    /// down), a whole icon at a time. Returns whether the launcher took it.
    pub fn scroll(&mut self, point: Point<f64, Logical>, notches: f64, pixels: f64) -> bool {
        if !self.settled_open() || !self.contains(point) {
            return false;
        }
        self.scroll_rest += if notches != 0.0 {
            notches
        } else {
            pixels / SLOT
        };
        let step = self.scroll_rest.trunc();
        if step == 0.0 {
            return true;
        }
        self.scroll_rest -= step;
        let step = step as isize;
        let first = (self.first as isize + step).clamp(0, self.last_first() as isize) as usize;
        if first != self.first {
            self.first = first;
            self.snapshot = None;
            self.tooltip = None;
        }
        true
    }

    pub fn press(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        if !self.open || !self.contains(point) {
            return false;
        }
        self.pressed = self.icon_at(point, now);
        true
    }

    /// A release: the application to start, if an icon was clicked. It
    /// recoils and the panel rolls back into the sphere.
    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<DesktopEntry> {
        let pressed = self.pressed.take()?;
        if self.icon_at(point, now) != Some(pressed) {
            return None;
        }
        self.recoil = Some((pressed, now));
        self.tooltip = None;
        self.apps.get(pressed).cloned()
    }

    pub fn holding(&self) -> bool {
        self.pressed.is_some()
    }

    pub fn moving(&self) -> bool {
        !self.grow.is_settled(self.target(), self.config())
            || !self.hover.is_settled(self.hover_target(), &HOVER)
            || self.recoil.is_some()
    }

    fn hover_target(&self) -> f64 {
        if self.pointer.is_some() && self.settled_open() && self.recoil.is_none() {
            1.0
        } else {
            0.0
        }
    }

    pub fn next_wake(&self) -> Option<Duration> {
        if self.moving() {
            Some(FRAME)
        } else if self.receiver.is_some() && self.open {
            Some(POLL)
        } else {
            None
        }
    }

    /// Advance. Returns whether a frame must be drawn.
    pub fn tick(&mut self, now: Instant, dt: f64) -> bool {
        let mut redraw = self.receive();

        if let Some((_, at)) = self.recoil {
            redraw = true;
            if now.duration_since(at) >= RECOIL && self.open {
                // Recoiled: the panel rolls back quickly.
                self.open = false;
                self.snap = true;
                self.snapshot = None;
            }
        }
        let target = self.target();
        let config = *self.config();
        if !self.grow.is_settled(target, &config) {
            self.grow.step(target, dt, &config);
            if self.grow.is_settled(target, &config) {
                self.grow.set_position(target);
                if !self.open {
                    self.recoil = None;
                    self.snap = false;
                    self.pointer = None;
                    self.tooltip = None;
                }
            }
            redraw = true;
        }
        let hover = self.hover_target();
        if !self.hover.is_settled(hover, &HOVER) {
            self.hover.step(hover, dt, &HOVER);
            if self.hover.is_settled(hover, &HOVER) {
                self.hover.set_position(hover);
            }
            redraw = true;
        }

        let visible = self.open || self.progress() > 0.0;
        if !visible {
            return redraw;
        }
        if self.background_dirty {
            self.redraw_background();
            self.snapshot = None;
            redraw = true;
        }
        self.ensure_tiles();
        if !self.settled_open() {
            let progress = self.progress().min(1.0);
            if self.snapshot.is_none() {
                self.snapshot = Some(Snapshot(self.compose_snapshot()));
                self.warped_at = -1.0;
            }
            if (progress - self.warped_at).abs() > 1e-4 {
                if let Some(Snapshot(snapshot)) = &self.snapshot {
                    let (x, y, _, _) = self.panel_rect();
                    let frame = lamp::genie_into(
                        &mut self.warp_canvas.0,
                        snapshot,
                        (x, y),
                        self.origin,
                        progress,
                    );
                    let size = (self.warp_canvas.0.width, self.warp_canvas.0.height);
                    if size == self.warped_size {
                        upload(&mut self.warped, &self.warp_canvas.0);
                    } else {
                        self.warped = buffer_from(&self.warp_canvas.0);
                        self.warped_size = size;
                    }
                    self.warped_frame = frame;
                    self.warped_at = progress;
                    redraw = true;
                }
            }
        }
        redraw
    }

    /// Take what the loading thread sent. Returns whether anything changed.
    fn receive(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        let mut changed = false;
        loop {
            match receiver.try_recv() {
                Ok(Message::Apps(apps)) => {
                    self.tiles
                        .retain(|app_id, _| apps.iter().any(|app| &app.app_id == app_id));
                    self.apps = apps;
                    self.first = self.first.min(self.last_first());
                    changed = true;
                }
                Ok(Message::Icon(name, icon)) => {
                    for app in &self.apps {
                        if app.icon.as_deref() == Some(name.as_str()) {
                            self.tiles.remove(&app.app_id);
                        }
                    }
                    self.icons.insert(name, icon);
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.receiver = None;
                    break;
                }
            }
        }
        if changed {
            self.snapshot = None;
        }
        changed
    }

    fn colors(&self) -> Colors {
        self.colors.unwrap_or_else(|| Colors::from_palette(None))
    }

    /// A picture for every app on screen.
    fn ensure_tiles(&mut self) {
        let last = (self.first + self.rows()).min(self.apps.len());
        for index in self.first..last {
            let app = &self.apps[index];
            if self.tiles.contains_key(&app.app_id) {
                continue;
            }
            let pixels: Arc<[u8]> = match app.icon.as_ref().and_then(|name| self.icons.get(name)) {
                Some(icon) => Arc::clone(&icon.pixels),
                None => initial_tile(&app.name, &self.colors()).into(),
            };
            let buffer = MemoryRenderBuffer::from_slice(
                &pixels,
                Fourcc::Argb8888,
                (ICON_SIZE as i32, ICON_SIZE as i32),
                1,
                Transform::Normal,
                None,
            );
            self.tiles
                .insert(app.app_id.clone(), Tile { buffer, pixels });
        }
    }

    fn redraw_background(&mut self) {
        self.background_dirty = false;
        self.background = buffer_from(&self.panel_canvas());
    }

    /// The empty panel: rounded, with a hairline edge so it stays apart
    /// from a dark wallpaper or window behind it.
    fn panel_canvas(&self) -> Canvas {
        let (_, _, w, h) = self.panel_rect();
        let mut canvas = Canvas::new(w as i32, h as i32);
        let (fw, fh) = (w as f32, h as f32);
        let colors = self.colors();
        let mut edge = colors.border;
        edge[3] *= 0.55;
        for y in 0..canvas.height {
            for x in 0..canvas.width {
                let distance =
                    rounded_rect(x as f32 + 0.5, y as f32 + 0.5, 0.0, 0.0, fw, fh, RADIUS);
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    canvas.blend(x, y, colors.background, coverage);
                    // One pixel inside the outline.
                    let line = (1.0 - (distance + 0.75).abs()).clamp(0.0, 1.0) * coverage;
                    if line > 0.0 {
                        canvas.blend(x, y, edge, line);
                    }
                }
            }
        }
        canvas
    }

    /// The panel with its icons at rest, as one picture for the lamp.
    fn compose_snapshot(&self) -> Canvas {
        let (_, _, w, _) = self.panel_rect();
        let mut canvas = self.panel_canvas();
        let last = (self.first + self.rows()).min(self.apps.len());
        for index in self.first..last {
            let Some(tile) = self.tiles.get(&self.apps[index].app_id) else {
                continue;
            };
            let center_y = PAD + SLOT / 2.0 + (index - self.first) as f64 * SLOT;
            let left = w / 2.0 - ICON / 2.0;
            blit_scaled(
                &mut canvas,
                &tile.pixels,
                ICON_SIZE,
                left,
                center_y - ICON / 2.0,
                ICON,
            );
        }
        canvas
    }

    fn tooltip_for(&self, index: usize) -> Option<(usize, MemoryRenderBuffer, (i32, i32))> {
        let font = font()?;
        let body = &font.faces[0];
        let colors = self.colors();
        let name = ellipsize(body, &self.apps.get(index)?.name, 260);
        let width = body.measure(&name) + 24;
        let height = body.line_height + 14;
        let mut canvas = Canvas::new(width, height);
        let (fw, fh) = (width as f32, height as f32);
        for y in 0..height {
            for x in 0..width {
                let coverage = (0.5
                    - rounded_rect(x as f32 + 0.5, y as f32 + 0.5, 0.0, 0.0, fw, fh, fh / 2.0))
                .clamp(0.0, 1.0);
                if coverage > 0.0 {
                    canvas.blend(x, y, colors.background, coverage);
                }
            }
        }
        canvas.text(
            body,
            &name,
            12,
            (height + body.ascent) / 2 - 2,
            colors.text,
            font.coverage,
        );
        Some((index, buffer_from(&canvas), (width, height)))
    }

    /// Render elements, front to back.
    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if !self.open && self.progress() <= 0.0 {
            return elements;
        }
        let mut place = |buffer: &MemoryRenderBuffer,
                         location: Point<f64, Logical>,
                         origin: Point<f64, Logical>,
                         scale: f64| {
            let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                location.to_physical(1.0),
                buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            ) else {
                return;
            };
            let origin: Point<i32, Physical> = origin.to_physical_precise_round(1.0);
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
        if !self.settled_open() {
            let frame = self.warped_frame;
            place(
                &self.warped,
                Point::from((frame.x, frame.y)),
                Point::from((frame.x, frame.y)),
                1.0,
            );
            return elements;
        }
        let spots = self.spots(now);
        if let Some((index, buffer, (_, height))) = &self.tooltip {
            if let Some(spot) = spots.iter().find(|spot| spot.index == *index) {
                let (x, _, w, _) = self.panel_rect();
                let at = Point::from((
                    x + w + ICON * MAGNIFY * RISE + 14.0,
                    spot.center.1 - f64::from(*height) / 2.0,
                ));
                place(buffer, at, at, 1.0);
            }
        }
        // The icon under the pointer in front of its neighbours.
        let mut ordered = spots.clone();
        ordered.sort_by(|a, b| b.size.total_cmp(&a.size));
        let half = f64::from(ICON_SIZE) / 2.0;
        for spot in ordered {
            let Some(tile) = self.tiles.get(&self.apps[spot.index].app_id) else {
                continue;
            };
            let center = Point::from(spot.center);
            place(
                &tile.buffer,
                Point::from((spot.center.0 - half, spot.center.1 - half)),
                center,
                spot.size / f64::from(ICON_SIZE),
            );
        }
        let (x, y, _, _) = self.panel_rect();
        place(
            &self.background,
            Point::from((x, y)),
            Point::from((x, y)),
            1.0,
        );
        elements
    }
}

/// Copy `canvas` into `buffer` of the same size, keeping its texture: a new
/// buffer each frame would make a new texture each frame.
fn upload(buffer: &mut MemoryRenderBuffer, canvas: &Canvas) {
    let size = (canvas.width, canvas.height);
    let mut context = buffer.render();
    let _ = context.draw(|memory| {
        let n = memory.len().min(canvas.pixels.len());
        memory[..n].copy_from_slice(&canvas.pixels[..n]);
        Ok::<_, ()>(vec![Rectangle::from_size(size.into())])
    });
}

/// The smallest square around what is drawn on `canvas`, centred on it,
/// and the height of what is drawn (for sizing).
fn ink_square(canvas: &Canvas) -> (Canvas, i32) {
    let (mut x0, mut y0, mut x1, mut y1) = (canvas.width, canvas.height, -1, -1);
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            if canvas.pixels[((y * canvas.width + x) * 4 + 3) as usize] > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < x0 {
        let copy = Canvas {
            width: canvas.width,
            height: canvas.height,
            pixels: canvas.pixels.clone(),
        };
        return (copy, canvas.height);
    }
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let side = w.max(h) + 2;
    let mut square = Canvas::new(side, side);
    let (ox, oy) = ((side - w) / 2, (side - h) / 2);
    for y in 0..h {
        let from = (((y0 + y) * canvas.width + x0) * 4) as usize;
        let to = (((oy + y) * side + ox) * 4) as usize;
        square.pixels[to..to + (w * 4) as usize]
            .copy_from_slice(&canvas.pixels[from..from + (w * 4) as usize]);
    }
    (square, h)
}

/// A placeholder icon: the app's initial on a disc.
fn initial_tile(name: &str, colors: &Colors) -> Vec<u8> {
    let side = ICON_SIZE as i32;
    let mut canvas = Canvas::new(side, side);
    let center = side as f32 / 2.0;
    canvas.disc(center, center, center - 4.0, colors.dot);
    if let Some(font) = font() {
        // The built-in font is small: draw the letter on a small square and
        // scale it up.
        let title = &font.faces[font.faces.len() - 1];
        let initial: String = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".to_string());
        let small_side = title.line_height + 4;
        let mut small = Canvas::new(small_side, small_side);
        let x = (small_side - title.measure(&initial)) / 2;
        let baseline = (small_side + title.ascent) / 2 - 1;
        small.text(title, &initial, x, baseline, colors.text, font.coverage);
        // Scale the letter's ink, not its line box: the cap fills about
        // 40% of the tile, like the glyph on an app icon.
        let (ink, ink_height) = ink_square(&small);
        let size = f64::from(side) * 0.42 * f64::from(ink.width) / f64::from(ink_height.max(1));
        let at = (f64::from(side) - size) / 2.0;
        blit_scaled(&mut canvas, &ink.pixels, ink.width as u32, at, at, size);
    }
    canvas.pixels
}

/// Draw a square premultiplied BGRA picture `side` pixels wide, scaled to
/// `size`, with its top-left corner at (`x`, `y`): bilinear, composited
/// over what is there.
fn blit_scaled(canvas: &mut Canvas, pixels: &[u8], side: u32, x: f64, y: f64, size: f64) {
    let source = f64::from(side);
    let scale = source / size;
    let last = i64::from(side) - 1;
    let sample = |sx: i64, sy: i64, channel: usize| -> f64 {
        let (sx, sy) = (sx.clamp(0, last), sy.clamp(0, last));
        f64::from(pixels[((sy * i64::from(side) + sx) * 4) as usize + channel])
    };
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let side = size.ceil() as i32 + 1;
    for dy in 0..side {
        for dx in 0..side {
            let (px, py) = (x0 + dx, y0 + dy);
            if px < 0 || py < 0 || px >= canvas.width || py >= canvas.height {
                continue;
            }
            let u = (f64::from(px) + 0.5 - x) * scale - 0.5;
            let v = (f64::from(py) + 0.5 - y) * scale - 0.5;
            if u < -0.5 || v < -0.5 || u > source - 0.5 || v > source - 0.5 {
                continue;
            }
            let (fu, fv) = (u.floor(), v.floor());
            let (tu, tv) = (u - fu, v - fv);
            let (iu, iv) = (fu as i64, fv as i64);
            let mut out = [0.0; 4];
            for (channel, value) in out.iter_mut().enumerate() {
                let top = sample(iu, iv, channel) * (1.0 - tu) + sample(iu + 1, iv, channel) * tu;
                let bottom =
                    sample(iu, iv + 1, channel) * (1.0 - tu) + sample(iu + 1, iv + 1, channel) * tu;
                *value = top * (1.0 - tv) + bottom * tv;
            }
            let alpha = out[3] / 255.0;
            if alpha <= 0.0 {
                continue;
            }
            let index = ((py * canvas.width + px) * 4) as usize;
            let destination = &mut canvas.pixels[index..index + 4];
            for channel in 0..4 {
                let below = f64::from(destination[channel]);
                destination[channel] =
                    (out[channel] + below * (1.0 - alpha)).round().min(255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> DesktopEntry {
        DesktopEntry {
            app_id: name.to_lowercase(),
            name: name.to_string(),
            argv: vec![name.to_lowercase()],
            terminal: false,
            icon: None,
        }
    }

    /// An open launcher with `count` apps on a 1366×768 screen.
    fn open_launcher(count: usize) -> (Launcher, Instant) {
        let mut launcher = Launcher::default();
        launcher.place((1366, 768), 60.0, (26.0, 26.0));
        launcher.apps = (0..count).map(|i| entry(&format!("App{i:02}"))).collect();
        // Opened as if the scan had just run, so no thread starts.
        launcher.scanned = Some(Instant::now());
        let now = Instant::now();
        launcher.set_open(true, false, now);
        let mut at = now;
        for _ in 0..200 {
            at += Duration::from_millis(16);
            launcher.tick(at, 0.016);
        }
        (launcher, at)
    }

    fn center_of(launcher: &Launcher, index: usize, now: Instant) -> Point<f64, Logical> {
        let spot = launcher
            .spots(now)
            .into_iter()
            .find(|spot| spot.index == index)
            .expect("visible");
        Point::from(spot.center)
    }

    #[test]
    fn the_icon_under_the_pointer_grows_rises_and_stays_put() {
        let (mut launcher, mut now) = open_launcher(12);
        assert!(launcher.settled_open());
        let rest = center_of(&launcher, 4, now);
        launcher.pointer_moved(rest, now);
        for _ in 0..60 {
            now += Duration::from_millis(16);
            launcher.tick(now, 0.016);
        }
        let spots = launcher.spots(now);
        let hovered = spots.iter().find(|spot| spot.index == 4).expect("hovered");
        let neighbour = spots.iter().find(|spot| spot.index == 5).expect("next");
        let far = spots.iter().find(|spot| spot.index == 10).expect("far");
        assert!(
            (hovered.size - ICON * (1.0 + MAGNIFY)).abs() < 0.5,
            "{}",
            hovered.size
        );
        assert!(neighbour.size > ICON && neighbour.size < hovered.size);
        assert!((far.size - ICON).abs() < 0.5);
        assert!(hovered.center.0 > rest.x + 5.0, "it rises out of the panel");
        assert!(
            (hovered.center.1 - rest.y).abs() < 1.0,
            "it stays under the pointer"
        );
        assert!(
            neighbour.center.1 - hovered.center.1 > SLOT,
            "its neighbours make room"
        );
    }

    #[test]
    fn a_click_recoils_the_icon_and_rolls_the_panel_back() {
        let (mut launcher, mut now) = open_launcher(6);
        let point = center_of(&launcher, 2, now);
        launcher.pointer_moved(point, now);
        assert!(launcher.press(point, now));
        let started = launcher.release(point, now).expect("an app");
        assert_eq!(started.name, "App02");
        // Half-way through the recoil it is smaller than at rest.
        launcher.tick(now + RECOIL / 2, 0.016);
        let spot = launcher.spots(now + RECOIL / 2)[2];
        assert!(spot.size < ICON * (1.0 + MAGNIFY));
        // Then the panel goes back into the sphere.
        for _ in 0..80 {
            now += Duration::from_millis(16);
            launcher.tick(now, 0.016);
        }
        assert!(!launcher.is_open());
        assert_eq!(launcher.progress(), 0.0);
        assert!(launcher.recoil.is_none());
    }

    #[test]
    fn the_list_scrolls_a_whole_icon_at_a_time_and_stops_at_its_ends() {
        let (mut launcher, _) = open_launcher(40);
        let point = Point::from((40.0, 300.0));
        assert!(launcher.scroll(point, 1.0, 0.0));
        assert_eq!(launcher.first, 1);
        assert!(launcher.scroll(point, -5.0, 0.0));
        assert_eq!(launcher.first, 0);
        launcher.scroll(point, 100.0, 0.0);
        assert_eq!(launcher.first, 40 - launcher.rows());
        assert!(!launcher.scroll(Point::from((700.0, 300.0)), 1.0, 0.0));
        // A touchpad moves a whole icon once it has scrolled that far.
        launcher.scroll(point, 0.0, -SLOT * 0.6);
        assert_eq!(launcher.first, 40 - launcher.rows());
        launcher.scroll(point, 0.0, -SLOT * 0.6);
        assert_eq!(launcher.first, 40 - launcher.rows() - 1);
    }

    #[test]
    fn apps_without_an_icon_show_their_initial() {
        let colors = Colors::from_palette(None);
        let pixels = initial_tile("firefox", &colors);
        assert_eq!(pixels.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        let center = ((ICON_SIZE / 2 * ICON_SIZE + 6) * 4 + 3) as usize;
        assert_eq!(pixels[center], 255, "a disc");
        assert_eq!(pixels[3], 0, "transparent corner");
    }

    #[test]
    fn the_lamp_draws_while_it_unrolls() {
        let mut launcher = Launcher::default();
        launcher.place((1366, 768), 60.0, (26.0, 26.0));
        launcher.apps = vec![entry("One")];
        launcher.scanned = Some(Instant::now());
        let now = Instant::now();
        launcher.set_open(true, false, now);
        launcher.tick(now + Duration::from_millis(16), 0.016);
        launcher.tick(now + Duration::from_millis(80), 0.064);
        assert!(launcher.progress() > 0.0 && !launcher.settled_open());
        assert!(launcher.warped_at > 0.0);
        assert_eq!(launcher.warped_frame.y, 26.0, "it spans up to the sphere");
    }
}

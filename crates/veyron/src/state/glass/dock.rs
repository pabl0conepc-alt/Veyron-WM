//! The glass shell's dock: the apps kept in it (`[shell] dock`) and the
//! running ones, in a glass shelf centred along the bottom edge. Icons grow
//! under the pointer and push their neighbours aside, a dot marks the apps
//! that have a window, the name shows above the icon under the pointer. A
//! click starts the app, or brings its window forward when it has one. The
//! last tile opens the apps.
//!
//! Icons come from the icon theme on a thread of their own (the launcher's
//! loader). Each icon is one picture the GPU scales: growing and moving
//! costs no drawing. The shelf is three slices (two ends and a one pixel
//! middle stretched to the width), so it widens for free too.

use std::{
    collections::HashMap,
    sync::{
        mpsc::{channel, Receiver, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    },
    utils::{Logical, Point, Transform},
};
use veyron_core::{
    motion::{Spring, SpringConfig},
    DesktopEntry, ShellConfig,
};

use super::super::menu::{buffer_from, empty_buffer, Colors};
use super::super::orb::icons::{self, Icon, ICON_SIZE};
use super::super::orb::launcher::initial_tile;
use super::super::orb::{fill_in, push};
use super::super::wallpaper::{Backdrop, FROST};
use super::super::ZoomElement;
use super::tile::squircle;
use super::{glass_panel, glass_panel_over, push_crop, Through, SHADOW};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// The shelf: the space around the icons, between them, below it and its
/// corner radius.
const PAD: i32 = 8;
const GAP: i32 = 6;
const MARGIN: i32 = 8;
const RADIUS: i32 = 18;
/// The separator before the apps tile.
const SEPARATOR: i32 = 13;
/// How much an icon grows at most, and how far (in icons) the growth
/// reaches either side of the pointer.
const MAGNIFY: f64 = 1.6;
const REACH: f64 = 2.2;
/// A launched app's icon hops this high, this many times.
const HOP: f64 = 14.0;
const HOP_FOR: Duration = Duration::from_millis(900);
/// The hidden dock comes back with the pointer this close to the bottom...
const EDGE: f64 = 2.0;
/// ...and leaves again this long after the pointer leaves it.
const LEAVE: Duration = Duration::from_millis(500);

/// Icons grow and shrink quickly, without wobble.
const GROW: SpringConfig = SpringConfig {
    stiffness: 520.0,
    damping: 42.0,
    mass: 1.0,
};
/// The hidden dock sliding in and out.
const SLIDE: SpringConfig = SpringConfig {
    stiffness: 320.0,
    damping: 32.0,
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

/// What a click on the dock does.
#[derive(Debug, Clone, PartialEq)]
pub enum DockOutput {
    /// Start the app.
    Launch(DesktopEntry),
    /// Bring the app's window forward (its app id).
    Focus(String),
    /// The apps tile.
    Apps,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    App(Option<DesktopEntry>),
    Separator,
    Apps,
}

/// An app in the dock, as its context menu needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct DockApp {
    /// The app id (what a new pin is saved as).
    pub key: String,
    pub entry: Option<DesktopEntry>,
    /// The app id its windows carry, when it has some.
    pub window_app: Option<String>,
    /// Where the menu goes: above the icon's centre.
    pub center: f64,
    pub top: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    /// The app id (or `apps` for the apps tile).
    key: String,
    name: String,
    kind: Kind,
    running: bool,
}

impl Item {
    fn is_icon(&self) -> bool {
        self.kind != Kind::Separator
    }
}

#[derive(Debug)]
pub struct Dock {
    pinned: Vec<String>,
    size: i32,
    magnify: bool,
    autohide: bool,
    output: (i32, i32),
    colors: Option<Colors>,
    pub(super) apps: Vec<DesktopEntry>,
    pub(super) icons: HashMap<String, Icon>,
    receiver: Option<Receiver<Message>>,
    scanned: bool,
    /// The installed apps arrived: pinned ones not among them are left out.
    apps_known: bool,
    running: Vec<String>,
    items: Vec<Item>,
    scales: Vec<Spring>,
    tiles: HashMap<String, MemoryRenderBuffer>,
    labels: HashMap<String, (MemoryRenderBuffer, (i32, i32))>,
    hops: HashMap<String, Instant>,
    pointer: Option<Point<f64, Logical>>,
    /// The shelf's left end, middle column and right end.
    shelf: Option<[MemoryRenderBuffer; 3]>,
    /// The frosted wallpaper behind the glass, as a picture to crop.
    backdrop: Option<(Backdrop, MemoryRenderBuffer)>,
    /// With a backdrop, the ends are drawn over the part of it they sit
    /// on: for the shelf's left edge, right end and top, in whole pixels.
    caps: Option<((i32, i32, i32), [MemoryRenderBuffer; 2])>,
    dot: MemoryRenderBuffer,
    /// One pixel of the separator's colour, stretched into a line.
    line: MemoryRenderBuffer,
    /// What each icon's size is heading for.
    targets: Vec<f64>,
    /// How much the icons are magnified: 0 with the pointer away, 100 over
    /// the dock. Only this eases; within it the sizes follow the pointer.
    presence: Spring,
    /// Where the magnification is centred (the last pointer x over the
    /// dock, kept while it shrinks back).
    focus: Option<f64>,
    /// 0: hidden below the edge, 100: shown.
    reveal: Spring,
    revealed_until: Option<Instant>,
    fullscreen: bool,
    /// A maximized window is on screen: it takes the dock's place.
    maximized: bool,
    held: Option<usize>,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            size: 52,
            magnify: true,
            autohide: false,
            output: (1, 1),
            colors: None,
            apps: Vec::new(),
            icons: HashMap::new(),
            receiver: None,
            scanned: false,
            apps_known: false,
            running: Vec::new(),
            items: Vec::new(),
            scales: Vec::new(),
            tiles: HashMap::new(),
            labels: HashMap::new(),
            hops: HashMap::new(),
            pointer: None,
            shelf: None,
            backdrop: None,
            caps: None,
            dot: empty_buffer(),
            line: empty_buffer(),
            targets: Vec::new(),
            presence: Spring::new(0.0),
            focus: None,
            reveal: Spring::new(100.0),
            revealed_until: None,
            fullscreen: false,
            maximized: false,
            held: None,
        }
    }
}

/// Whether a desktop entry is the app `name` from `[shell] dock` or a
/// window's app id: the same id, the id's last part, or the same name.
/// How far to move the magnified layout so the spot at `focus` (in the
/// layout at rest) stays under it: the same item, the same fraction across.
fn anchor_shift(rest: &[(f64, f64)], magnified: &[(f64, f64)], focus: f64) -> f64 {
    let index = rest
        .iter()
        .position(|(x, w)| focus < x + w)
        .unwrap_or(rest.len().saturating_sub(1));
    let (Some((rx, rw)), Some((mx, mw))) = (rest.get(index), magnified.get(index)) else {
        return 0.0;
    };
    let fraction = ((focus - rx) / rw.max(1.0)).clamp(0.0, 1.0);
    focus - (mx + fraction * mw)
}

fn matches(entry: &DesktopEntry, name: &str) -> bool {
    let name = name.trim().trim_end_matches(".desktop");
    let id = entry.app_id.trim_end_matches(".desktop");
    id.eq_ignore_ascii_case(name)
        || id
            .rsplit('.')
            .next()
            .is_some_and(|last| last.eq_ignore_ascii_case(name))
        || entry.name.eq_ignore_ascii_case(name)
}

impl Dock {
    pub fn configure(&mut self, config: &ShellConfig) {
        self.pinned = config.dock.clone();
        self.size = config.dock_size as i32;
        self.magnify = config.magnify;
        self.autohide = config.dock_autohide;
        self.rebuild();
    }

    /// The wallpaper changed: the shelf shows its frosted copy.
    pub fn set_backdrop(&mut self, backdrop: Option<Backdrop>) {
        self.backdrop = backdrop.map(|backdrop| {
            let buffer = backdrop.buffer();
            (backdrop, buffer)
        });
        self.shelf = None;
        self.caps = None;
    }

    pub fn restyle(&mut self, colors: Colors) {
        self.colors = Some(colors);
        self.shelf = None;
        self.caps = None;
        self.tiles.clear();
        self.labels.clear();
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        self.output = (width, height);
        self.caps = None;
    }

    fn colors(&self) -> Colors {
        self.colors.unwrap_or_else(|| Colors::from_palette(None))
    }

    /// The shelf's height (without its margin).
    fn shelf_height(&self) -> i32 {
        self.size + 2 * PAD
    }

    /// The strip the dock covers when shown.
    pub fn strip(&self) -> i32 {
        self.shelf_height() + MARGIN
    }

    /// Whether the dock stays hidden until the pointer reaches the bottom
    /// edge: by choice, or while a maximized window uses its place.
    fn hides(&self) -> bool {
        self.autohide || self.maximized
    }

    /// The strip windows keep free along the bottom edge.
    pub fn reserve(&self) -> i32 {
        if self.hides() {
            0
        } else {
            self.shelf_height() + MARGIN
        }
    }

    /// Read the apps and their icons, once, on a thread of their own.
    fn scan(&mut self) {
        if self.scanned {
            return;
        }
        self.scanned = true;
        let (sender, receiver) = channel();
        self.receiver = Some(receiver);
        let spawned = std::thread::Builder::new()
            .name("veyron-dock".to_string())
            .spawn(move || {
                let apps = crate::apps::installed();
                let names: Vec<String> = apps.iter().filter_map(|app| app.icon.clone()).collect();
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

    /// The apps pinned to the dock, as the config names them.
    #[cfg(test)]
    pub fn pinned(&self) -> &[String] {
        &self.pinned
    }

    /// Pin these apps (a new list from the context menu).
    pub fn set_pinned(&mut self, pinned: Vec<String>) {
        if pinned != self.pinned {
            self.pinned = pinned;
            self.rebuild();
        }
    }

    /// Whether the config's `name` stands for the app `key`.
    fn names(&self, name: &str, key: &str) -> bool {
        name.eq_ignore_ascii_case(key)
            || self
                .apps
                .iter()
                .find(|entry| matches(entry, name))
                .is_some_and(|entry| entry.app_id == key)
    }

    /// The pinned list with the app `key` added (at the end) or taken out.
    pub fn with_pin(&self, key: &str, pin: bool) -> Vec<String> {
        let mut list: Vec<String> = self
            .pinned
            .iter()
            .filter(|name| !self.names(name, key))
            .cloned()
            .collect();
        if pin {
            list.push(key.to_string());
        }
        list
    }

    /// Whether the app `key` is pinned.
    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned.iter().any(|name| self.names(name, key))
    }

    /// The app under `point`, for its context menu.
    pub fn app_at(&self, point: Point<f64, Logical>) -> Option<DockApp> {
        if self.reveal.position() < 50.0 {
            return None;
        }
        let index = self.item_at(point)?;
        let item = self.items.get(index)?;
        let Kind::App(entry) = &item.kind else {
            return None;
        };
        let (slots, ..) = self.layout();
        let (x, w) = slots[index];
        let window_app = self
            .running
            .iter()
            .find(|app| match entry {
                Some(entry) => matches(entry, app),
                None => app.eq_ignore_ascii_case(&item.key),
            })
            .cloned();
        Some(DockApp {
            key: item.key.clone(),
            entry: entry.clone(),
            window_app,
            center: x + (w - f64::from(GAP)) / 2.0,
            top: self.shelf_top() - 6.0,
        })
    }

    /// The icon theme changed: the apps and their icons are read again.
    pub fn reload_icons(&mut self) {
        self.receiver = None;
        self.scanned = false;
        self.icons.clear();
        self.tiles.clear();
    }

    fn receive(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        let mut changed = false;
        loop {
            match receiver.try_recv() {
                Ok(Message::Apps(apps)) => {
                    self.apps = apps;
                    self.apps_known = true;
                    changed = true;
                }
                Ok(Message::Icon(name, icon)) => {
                    // Only icons the dock shows are kept.
                    let wanted = self.items.iter().any(|item| match &item.kind {
                        Kind::App(Some(entry)) => entry.icon.as_deref() == Some(name.as_str()),
                        _ => false,
                    });
                    if wanted {
                        self.tiles.retain(|key, _| {
                            !self.items.iter().any(|item| {
                                &item.key == key
                                    && matches!(&item.kind, Kind::App(Some(entry)) if entry.icon.as_deref() == Some(name.as_str()))
                            })
                        });
                        self.icons.insert(name, icon);
                        changed = true;
                    } else {
                        self.icons.insert(name, icon);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.receiver = None;
                    break;
                }
            }
        }
        if changed {
            self.rebuild();
        }
        changed
    }

    /// The items: the pinned apps, the running ones not pinned, a
    /// separator and the apps tile.
    fn rebuild(&mut self) {
        let mut items = Vec::new();
        let entry_for = |name: &str| self.apps.iter().find(|entry| matches(entry, name)).cloned();
        let running_of = |entry: &Option<DesktopEntry>, name: &str| {
            self.running.iter().any(|app| match entry {
                Some(entry) => matches(entry, app),
                None => app.eq_ignore_ascii_case(name),
            })
        };
        for name in &self.pinned {
            let entry = entry_for(name);
            if self.apps_known && entry.is_none() {
                // Not installed: left out once the apps are known.
                continue;
            }
            items.push(Item {
                key: entry
                    .as_ref()
                    .map_or_else(|| name.clone(), |entry| entry.app_id.clone()),
                name: entry
                    .as_ref()
                    .map_or_else(|| name.clone(), |entry| entry.name.clone()),
                running: running_of(&entry, name),
                kind: Kind::App(entry),
            });
        }
        for app in &self.running {
            let entry = entry_for(app);
            let key = entry
                .as_ref()
                .map_or_else(|| app.clone(), |entry| entry.app_id.clone());
            if items.iter().any(|item: &Item| item.key == key) {
                continue;
            }
            items.push(Item {
                key,
                name: entry
                    .as_ref()
                    .map_or_else(|| super::app_name(app), |entry| entry.name.clone()),
                kind: Kind::App(entry),
                running: true,
            });
        }
        items.push(Item {
            key: "separator".into(),
            name: String::new(),
            kind: Kind::Separator,
            running: false,
        });
        items.push(Item {
            key: "apps".into(),
            name: if super::pt() { "Aplicativos" } else { "Apps" }.into(),
            kind: Kind::Apps,
            running: false,
        });
        if items != self.items {
            // Keep each icon's size across the change.
            let old: HashMap<String, f64> = self
                .items
                .iter()
                .zip(&self.scales)
                .map(|(item, scale)| (item.key.clone(), scale.position()))
                .collect();
            self.scales = items
                .iter()
                .map(|item| Spring::new(old.get(&item.key).copied().unwrap_or(1.0)))
                .collect();
            self.items = items;
        }
    }

    /// The apps that have a window, by app id.
    pub fn set_running(&mut self, running: Vec<String>, fullscreen: bool, maximized: bool) {
        self.fullscreen = fullscreen;
        self.maximized = maximized;
        if running != self.running {
            self.running = running;
            self.rebuild();
        }
    }

    fn slot_width(&self, index: usize, scale: f64) -> f64 {
        if self.items[index].is_icon() {
            f64::from(self.size) * scale + f64::from(GAP)
        } else {
            f64::from(SEPARATOR)
        }
    }

    /// Each item's left edge and width, with each icon at `scales`, and the
    /// shelf's left edge and width.
    fn layout_with(&self, scales: &[f64]) -> (Vec<(f64, f64)>, f64, f64) {
        let widths: Vec<f64> = (0..self.items.len())
            .map(|index| self.slot_width(index, scales[index]))
            .collect();
        let inner = widths.iter().sum::<f64>() - f64::from(GAP);
        let shelf_w = inner + 2.0 * f64::from(PAD);
        let left = (f64::from(self.output.0) - shelf_w) / 2.0;
        let mut x = left + f64::from(PAD);
        let mut slots = Vec::new();
        for width in widths {
            slots.push((x, width));
            x += width;
        }
        (slots, left, shelf_w)
    }

    /// The layout on screen. Magnified, it grows out from the pointer: the
    /// spot under the pointer stays where it was at rest, so the icons do not
    /// slide under it.
    fn layout(&self) -> (Vec<(f64, f64)>, f64, f64) {
        let scales: Vec<f64> = self.scales.iter().map(Spring::position).collect();
        let (mut slots, mut left, width) = self.layout_with(&scales);
        if let Some(focus) = self.focus {
            let rest: Vec<f64> = vec![1.0; self.items.len()];
            let (rest_slots, ..) = self.layout_with(&rest);
            let shift = anchor_shift(&rest_slots, &slots, focus);
            for slot in &mut slots {
                slot.0 += shift;
            }
            left += shift;
        }
        (slots, left, width)
    }

    /// How far the dock has slid down out of view, in pixels.
    fn drop(&self) -> f64 {
        let reveal = (self.reveal.position() / 100.0).clamp(0.0, 1.0);
        (1.0 - reveal) * f64::from(self.shelf_height() + MARGIN + 6)
    }

    /// The shelf's top edge on screen.
    fn shelf_top(&self) -> f64 {
        f64::from(self.output.1 - MARGIN - self.shelf_height()) + self.drop()
    }

    /// The item under `point`, if any.
    fn item_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        let (slots, left, width) = self.layout();
        let top = self.shelf_top();
        let tallest = self.scales.iter().map(Spring::position).fold(1.0, f64::max);
        let reach_top = top - f64::from(self.size) * (tallest - 1.0);
        if point.y < reach_top
            || point.y >= f64::from(self.output.1)
            || point.x < left
            || point.x >= left + width
        {
            return None;
        }
        slots
            .iter()
            .position(|(x, w)| point.x >= *x && point.x < x + w)
            .filter(|index| self.items[*index].is_icon())
    }

    /// Whether the pointer is over the dock (the shelf or a grown icon).
    fn over(&self, point: Point<f64, Logical>) -> bool {
        let (_, left, width) = self.layout();
        let top = self.shelf_top() - f64::from(self.size) * (MAGNIFY - 1.0);
        point.x >= left - 10.0 && point.x < left + width + 10.0 && point.y >= top
    }

    fn shown_target(&self, now: Instant) -> f64 {
        if self.fullscreen && self.revealed_until.is_none_or(|until| now >= until) {
            return 0.0;
        }
        if !self.hides() {
            return 100.0;
        }
        if self.revealed_until.is_some_and(|until| now < until) || self.held.is_some() {
            100.0
        } else {
            0.0
        }
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        let was_over = self.pointer.is_some_and(|before| self.over(before));
        let at_edge = point.y >= f64::from(self.output.1) - EDGE;
        let shown = self.reveal.position() > 50.0;
        if at_edge || (shown && self.over(point)) {
            self.revealed_until = Some(now + LEAVE);
        }
        self.pointer = Some(point);
        was_over || self.over(point) || at_edge
    }

    /// A button went down. Returns whether the dock took it.
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if self.reveal.position() < 50.0 {
            return false;
        }
        if let Some(index) = self.item_at(point) {
            self.held = Some(index);
            return true;
        }
        let (_, left, width) = self.layout();
        let top = self.shelf_top();
        point.x >= left && point.x < left + width && point.y >= top
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<DockOutput> {
        let held = self.held.take()?;
        if self.item_at(point) != Some(held) {
            return None;
        }
        let item = self.items.get(held)?.clone();
        match item.kind {
            Kind::Apps => Some(DockOutput::Apps),
            Kind::Separator => None,
            Kind::App(entry) => {
                if item.running {
                    let app = self
                        .running
                        .iter()
                        .find(|app| match &entry {
                            Some(entry) => matches(entry, app),
                            None => app.eq_ignore_ascii_case(&item.key),
                        })
                        .cloned()?;
                    Some(DockOutput::Focus(app))
                } else {
                    let entry = entry?;
                    self.hops.insert(item.key.clone(), now);
                    Some(DockOutput::Launch(entry))
                }
            }
        }
    }

    /// Advance. Returns whether the picture changed.
    pub fn tick(&mut self, now: Instant, dt: f64) -> bool {
        self.scan();
        let mut changed = self.receive();
        let reveal = self.shown_target(now);
        if !self.reveal.is_settled(reveal, &SLIDE) {
            self.reveal.step(reveal, dt, &SLIDE);
            if self.reveal.is_settled(reveal, &SLIDE) {
                self.reveal.set_position(reveal);
            }
            changed = true;
        }
        if self.revealed_until.is_some_and(|until| now >= until) && self.hides() {
            // Let it fall back once the time is up.
            changed = true;
        }
        // Each icon grows by how close the pointer is to its resting place,
        // at once; only the magnification as a whole eases in and out.
        let rest: Vec<f64> = vec![1.0; self.items.len()];
        let (slots, left, width) = self.layout_with(&rest);
        let pointer = self
            .pointer
            .filter(|point| self.magnify && self.reveal.position() > 50.0 && self.over(*point));
        if let Some(point) = pointer {
            self.focus = Some(point.x.clamp(left, left + width - 1.0));
        }
        let presence = self.presence_target();
        if !self.presence.is_settled(presence, &GROW) {
            self.presence.step(presence, dt, &GROW);
            if self.presence.is_settled(presence, &GROW) {
                self.presence.set_position(presence);
            }
            changed = true;
        }
        let amount = (self.presence.position() / 100.0).max(0.0);
        if amount <= 0.0 && pointer.is_none() {
            self.focus = None;
        }
        self.targets.resize(self.scales.len(), 1.0);
        for (index, scale) in self.scales.iter_mut().enumerate() {
            let target = match self.focus {
                Some(focus) if self.items[index].is_icon() => {
                    let (x, w) = slots[index];
                    let center = x + (w - f64::from(GAP)) / 2.0;
                    let distance = (focus - center).abs() / (f64::from(self.size) * REACH);
                    if distance < 1.0 {
                        let falloff = (distance * std::f64::consts::FRAC_PI_2).cos();
                        1.0 + (MAGNIFY - 1.0) * falloff * falloff * amount
                    } else {
                        1.0
                    }
                }
                _ => 1.0,
            };
            self.targets[index] = target;
            if (scale.position() - target).abs() > 1e-4 {
                scale.set_position(target);
                changed = true;
            }
        }
        let before = self.hops.len();
        self.hops.retain(|_, at| now.duration_since(*at) < HOP_FOR);
        if !self.hops.is_empty() || self.hops.len() != before {
            changed = true;
        }
        changed
    }

    /// 100 with the pointer over the dock (and magnifying on), else 0.
    fn presence_target(&self) -> f64 {
        let over = self
            .pointer
            .is_some_and(|point| self.magnify && self.reveal.position() > 50.0 && self.over(point));
        if over {
            100.0
        } else {
            0.0
        }
    }

    /// Whether something moves (the loop then wakes every frame).
    pub fn moving(&self, now: Instant) -> bool {
        let reveal = self.shown_target(now);
        !self.reveal.is_settled(reveal, &SLIDE)
            || !self.hops.is_empty()
            || self.receiver.is_some()
            || !self.presence.is_settled(self.presence_target(), &GROW)
    }

    /// When the hidden dock is due to leave.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        self.revealed_until
            .filter(|until| *until > now && self.hides())
            .map(|until| until - now)
    }

    fn tile(&mut self, index: usize) -> Option<&MemoryRenderBuffer> {
        let item = self.items.get(index)?.clone();
        if !self.tiles.contains_key(&item.key) {
            let colors = self.colors();
            let pixels: Arc<[u8]> = match &item.kind {
                Kind::App(entry) => match entry
                    .as_ref()
                    .and_then(|entry| entry.icon.as_ref())
                    .and_then(|name| self.icons.get(name))
                {
                    Some(icon) => squircle(&icon.pixels, ICON_SIZE as usize).into(),
                    None => squircle(&initial_tile(&item.name, &colors), ICON_SIZE as usize).into(),
                },
                Kind::Apps => apps_tile(&colors).into(),
                Kind::Separator => return None,
            };
            let buffer = MemoryRenderBuffer::from_slice(
                &pixels,
                Fourcc::Argb8888,
                (ICON_SIZE as i32, ICON_SIZE as i32),
                1,
                Transform::Normal,
                None,
            );
            self.tiles.insert(item.key.clone(), buffer);
        }
        self.tiles.get(&item.key)
    }

    fn label(&mut self, index: usize) -> Option<&(MemoryRenderBuffer, (i32, i32))> {
        let item = self.items.get(index)?.clone();
        if !self.labels.contains_key(&item.key) {
            let font = font()?;
            let face = font.label();
            let colors = self.colors();
            let text = ellipsize(face, &item.name, 260);
            let (w, h) = (face.measure(&text) + 24 + 2 * SHADOW, 28 + 2 * SHADOW);
            let mut canvas = Canvas::new(w, h);
            let (x0, y0) = (SHADOW as f32, SHADOW as f32);
            let (x1, y1) = ((w - SHADOW) as f32, (h - SHADOW) as f32);
            glass_panel(&mut canvas, (x0, y0, x1, y1), 9.0, &colors);
            canvas.text(
                face,
                &text,
                SHADOW + 12,
                SHADOW + (28 + face.ascent) / 2 - 1,
                colors.text,
                font.coverage,
            );
            self.labels
                .insert(item.key.clone(), (buffer_from(&canvas), (w, h)));
        }
        self.labels.get(&item.key)
    }

    fn ensure_shelf(&mut self) {
        if self.shelf.is_some() {
            return;
        }
        let colors = self.colors();
        let height = self.shelf_height();
        let radius = RADIUS;
        let width = 2 * radius + 1;
        let mut canvas = Canvas::new(width + 2 * SHADOW, height + 2 * SHADOW);
        let (x0, y0) = (SHADOW as f32, SHADOW as f32);
        // Over a backdrop, the middle is lighter: the frosted wallpaper is
        // placed behind it on its own.
        glass_panel_over(
            &mut canvas,
            (x0, y0, x0 + width as f32, y0 + height as f32),
            radius as f32,
            &colors,
            None,
            self.backdrop.is_some(),
        );
        let cut = |from: i32, to: i32| {
            let mut slice = Canvas::new(to - from, canvas.height);
            for y in 0..canvas.height {
                let row = (y * canvas.width) as usize * 4;
                let at = row + from as usize * 4;
                let into = (y * slice.width) as usize * 4;
                slice.pixels[into..into + (to - from) as usize * 4]
                    .copy_from_slice(&canvas.pixels[at..at + (to - from) as usize * 4]);
            }
            buffer_from(&slice)
        };
        let middle = SHADOW + radius;
        self.shelf = Some([
            cut(0, middle),
            cut(middle, middle + 1),
            cut(middle + 1, canvas.width),
        ]);
        let mut dot = Canvas::new(6, 6);
        let mut ink = colors.text;
        ink[3] = 0.85;
        fill_in(&mut dot, (0.0, 0.0, 6.0, 6.0), ink, |px, py| {
            0.5 - ((px - 3.0).hypot(py - 3.0) - 2.2)
        });
        self.dot = buffer_from(&dot);
        let mut line = Canvas::new(1, 1);
        let mut ink = colors.text;
        ink[3] = 0.22;
        fill_in(&mut line, (0.0, 0.0, 1.0, 1.0), ink, |_, _| 1.0);
        self.line = buffer_from(&line);
    }

    /// Where the shelf's ends go on screen: the left end's left edge, the
    /// right end's left edge and the top (without the shadow).
    fn ends(&self) -> (f64, f64, f64) {
        let (_, left, width) = self.layout();
        let radius = f64::from(RADIUS);
        let stretch = (width - 2.0 * radius).max(1.0);
        (
            left - f64::from(SHADOW),
            left + radius + stretch,
            self.shelf_top() - f64::from(SHADOW),
        )
    }

    /// Over a backdrop, the shelf's ends with the frosted wallpaper they
    /// sit on, drawn again when they move.
    fn ensure_caps(&mut self) {
        let Some((backdrop, _)) = &self.backdrop else {
            return;
        };
        if self.reveal.position() < 0.5 {
            return;
        }
        // The ends are drawn again only once they have moved a frosted
        // pixel: the blur hides less, and most frames of magnifying then
        // cost no drawing.
        let (left, right, top) = self.ends();
        let step = f64::from(FROST);
        let snap = |value: f64| ((value / step).round() * step) as i32;
        let key = (snap(left), snap(right), snap(top));
        if self.caps.as_ref().is_some_and(|(drawn, _)| *drawn == key) {
            return;
        }
        let colors = self.colors();
        let radius = RADIUS;
        let height = self.shelf_height();
        let middle = SHADOW + radius;
        let width = 2 * radius + 1;
        let draw = |origin_x: f32| {
            let mut canvas = Canvas::new(width + 2 * SHADOW, height + 2 * SHADOW);
            let (x0, y0) = (SHADOW as f32, SHADOW as f32);
            let through = Through {
                backdrop,
                origin: (origin_x, key.2 as f32),
            };
            glass_panel_over(
                &mut canvas,
                (x0, y0, x0 + width as f32, y0 + height as f32),
                radius as f32,
                &colors,
                Some(through),
                false,
            );
            canvas
        };
        let cut = |canvas: &Canvas, from: i32, to: i32| {
            let mut slice = Canvas::new(to - from, canvas.height);
            for y in 0..canvas.height {
                let at = ((y * canvas.width + from) * 4) as usize;
                let into = (y * slice.width) as usize * 4;
                slice.pixels[into..into + (to - from) as usize * 4]
                    .copy_from_slice(&canvas.pixels[at..at + (to - from) as usize * 4]);
            }
            buffer_from(&slice)
        };
        let left_cap = cut(&draw(key.0 as f32), 0, middle);
        let right_canvas = draw((key.1 - middle - 1) as f32);
        let right_cap = cut(&right_canvas, middle + 1, right_canvas.width);
        self.caps = Some((key, [left_cap, right_cap]));
    }

    /// Prepare the pictures the next frame needs.
    pub fn prepare(&mut self) {
        self.ensure_shelf();
        self.ensure_caps();
        for index in 0..self.items.len() {
            let _ = self.tile(index);
        }
        if let Some(hovered) = self.pointer.and_then(|point| self.item_at(point)) {
            let _ = self.label(hovered);
        }
    }

    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if self.reveal.position() < 0.5 {
            return elements;
        }
        let Some(shelf) = &self.shelf else {
            return elements;
        };
        let (slots, left, width) = self.layout();
        let top = self.shelf_top();
        let size = f64::from(self.size);
        let bottom = top + f64::from(PAD) + size;
        // The name above the icon under the pointer.
        if let Some(hovered) = self.pointer.and_then(|point| self.item_at(point)) {
            if let Some((buffer, (w, h))) = self.labels.get(&self.items[hovered].key) {
                let (x, slot) = slots[hovered];
                let scale = self.scales[hovered].position();
                let center = x + (slot - f64::from(GAP)) / 2.0;
                let y = bottom - size * scale - 10.0 - f64::from(*h - SHADOW);
                let at = Point::from((center - f64::from(*w) / 2.0, y));
                push(&mut elements, renderer, buffer, at, 1.0, at, (1.0, 1.0));
            }
        }
        // The icons, standing on the shelf's floor, and their dots.
        for (index, item) in self.items.iter().enumerate() {
            if !item.is_icon() {
                continue;
            }
            let Some(tile) = self.tiles.get(&item.key) else {
                continue;
            };
            let (x, _) = slots[index];
            let scale = self.scales[index].position();
            let side = size * scale;
            let hop = self.hops.get(&item.key).map_or(0.0, |at| {
                let t = now.duration_since(*at).as_secs_f64() / HOP_FOR.as_secs_f64();
                // Two hops, the second lower.
                let phase = (t * 2.0).fract();
                let height = if t < 0.5 { HOP } else { HOP * 0.5 };
                (phase * std::f64::consts::PI).sin() * height
            });
            let at = Point::from((x, bottom - side - hop));
            push(
                &mut elements,
                renderer,
                tile,
                at,
                1.0,
                at,
                (side / f64::from(ICON_SIZE), side / f64::from(ICON_SIZE)),
            );
            if item.running {
                let dot_at =
                    Point::from((x + side / 2.0 - 3.0, bottom + f64::from(PAD) / 2.0 - 3.0));
                push(
                    &mut elements,
                    renderer,
                    &self.dot,
                    dot_at,
                    1.0,
                    dot_at,
                    (1.0, 1.0),
                );
            }
        }
        // The shelf: two ends and the middle stretched between them; over
        // a backdrop, the ends drawn where they are and the frosted
        // wallpaper behind the middle.
        let radius = f64::from(RADIUS);
        let shadow = f64::from(SHADOW);
        let y = top - shadow;
        let stretch = (width - 2.0 * radius).max(1.0);
        let caps = self.caps.as_ref().map(|(_, caps)| caps);
        let left_at = Point::from((left - shadow, y));
        let right_at = Point::from((left + radius + stretch, y));
        let ends = match caps {
            Some(caps) => [&caps[0], &caps[1]],
            None => [&shelf[0], &shelf[2]],
        };
        push(
            &mut elements,
            renderer,
            ends[0],
            left_at,
            1.0,
            left_at,
            (1.0, 1.0),
        );
        // The middle runs from the left end's edge to the right end's.
        let middle_x = left_at.x + shadow + radius;
        let middle_w = (right_at.x - middle_x).max(1.0);
        let middle_at = Point::from((middle_x, left_at.y));
        push(
            &mut elements,
            renderer,
            &shelf[1],
            middle_at,
            1.0,
            middle_at,
            (middle_w, 1.0),
        );
        push(
            &mut elements,
            renderer,
            ends[1],
            right_at,
            1.0,
            right_at,
            (1.0, 1.0),
        );
        if let (Some((_, frost)), true) = (&self.backdrop, caps.is_some()) {
            let frost_top = left_at.y + shadow;
            let height = f64::from(self.shelf_height());
            let scale = f64::from(FROST);
            push_crop(
                &mut elements,
                renderer,
                frost,
                (
                    middle_x / scale,
                    frost_top / scale,
                    middle_w / scale,
                    height / scale,
                ),
                (middle_x, frost_top, middle_w, height),
                1.0,
            );
        }
        // The separator before the apps tile, in front of the shelf.
        if let Some(index) = self
            .items
            .iter()
            .position(|item| item.kind == Kind::Separator)
        {
            let (x, w) = slots[index];
            let at = Point::from((
                (x + w / 2.0 - f64::from(GAP) / 2.0).round(),
                top + f64::from(PAD) + size * 0.15,
            ));
            elements.insert(elements.len() - 3, {
                let mut line = Vec::new();
                push(
                    &mut line,
                    renderer,
                    &self.line,
                    at,
                    1.0,
                    at,
                    (1.0, size * 0.7),
                );
                match line.pop() {
                    Some(line) => line,
                    None => return elements,
                }
            });
        }
        elements
    }

    /// The apps as the Fluent taskbar shows them: pinned, then running,
    /// without the apps tile.
    pub fn task_apps(&self) -> Vec<super::taskbar::TaskApp> {
        self.items
            .iter()
            .filter_map(|item| {
                let Kind::App(entry) = &item.kind else {
                    return None;
                };
                let window_app = self
                    .running
                    .iter()
                    .find(|app| match entry {
                        Some(entry) => matches(entry, app),
                        None => app.eq_ignore_ascii_case(&item.key),
                    })
                    .cloned();
                Some(super::taskbar::TaskApp {
                    key: item.key.clone(),
                    name: item.name.clone(),
                    entry: entry.clone(),
                    window_app,
                })
            })
            .collect()
    }

    #[cfg(test)]
    fn keys(&self) -> Vec<String> {
        self.items.iter().map(|item| item.key.clone()).collect()
    }
}

/// The apps tile: a grid of dots on a rounded square.
fn apps_tile(colors: &Colors) -> Vec<u8> {
    let side = ICON_SIZE as i32;
    let mut canvas = Canvas::new(side, side);
    let s = side as f32;
    let mut base = colors.text;
    base[3] = 0.16;
    fill_in(&mut canvas, (0.0, 0.0, s, s), base, |px, py| {
        0.5 - rounded_rect(px, py, 4.0, 4.0, s - 4.0, s - 4.0, 16.0)
    });
    for row in 0..3 {
        for column in 0..3 {
            let cx = s * (0.3 + 0.2 * column as f32);
            let cy = s * (0.3 + 0.2 * row as f32);
            fill_in(
                &mut canvas,
                (cx - 6.0, cy - 6.0, cx + 6.0, cy + 6.0),
                colors.accent,
                |px, py| 0.5 - ((px - cx).hypot(py - cy) - 4.6),
            );
        }
    }
    canvas.pixels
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

    fn dock() -> Dock {
        let mut dock = Dock {
            scanned: true,
            apps_known: true,
            apps: vec![
                entry("firefox", "Firefox"),
                entry("kitty", "kitty"),
                entry("org.kde.dolphin", "Dolphin"),
            ],
            ..Dock::default()
        };
        dock.configure(&ShellConfig {
            dock: vec!["firefox".into(), "dolphin".into(), "missing".into()],
            ..ShellConfig::default()
        });
        dock.set_output(1366, 768);
        dock
    }

    #[test]
    fn a_running_app_is_kept_and_a_pinned_one_removed_by_its_app_id() {
        let mut dock = dock();
        dock.set_running(vec!["kitty".into()], false, false);
        assert!(!dock.is_pinned("kitty"));
        let pinned = dock.with_pin("kitty", true);
        assert_eq!(pinned, ["firefox", "dolphin", "missing", "kitty"]);
        dock.set_pinned(pinned);
        assert!(dock.is_pinned("kitty"));
        // "dolphin" in the config stands for org.kde.dolphin.
        assert!(dock.is_pinned("org.kde.dolphin"));
        let pinned = dock.with_pin("org.kde.dolphin", false);
        assert_eq!(pinned, ["firefox", "missing", "kitty"]);
        dock.set_pinned(pinned);
        assert_eq!(dock.pinned(), ["firefox", "missing", "kitty"]);
        let (slots, ..) = dock.layout();
        let y = dock.shelf_top() + 20.0;
        let app = dock
            .app_at(Point::from((slots[1].0 + 20.0, y)))
            .expect("kitty");
        assert_eq!(app.key, "kitty");
        assert_eq!(app.window_app.as_deref(), Some("kitty"));
    }

    #[test]
    fn a_maximized_window_takes_the_docks_place_until_the_bottom_edge() {
        let mut dock = dock();
        let now = Instant::now();
        assert!(dock.reserve() > 0);
        assert_eq!(dock.shown_target(now), 100.0);
        dock.set_running(vec!["kitty".into()], false, true);
        assert_eq!(dock.reserve(), 0, "the window gets the strip");
        assert_eq!(dock.shown_target(now), 0.0);
        // The pointer at the bottom edge still brings it up.
        dock.pointer_moved(Point::from((600.0, 767.5)), now);
        assert_eq!(dock.shown_target(now), 100.0);
        dock.set_running(vec!["kitty".into()], false, false);
        assert!(dock.reserve() > 0);
    }

    #[test]
    fn pinned_apps_then_running_ones_then_the_apps_tile() {
        let mut dock = dock();
        dock.set_running(vec!["kitty".into(), "org.kde.dolphin".into()], false, false);
        assert_eq!(
            dock.keys(),
            ["firefox", "org.kde.dolphin", "kitty", "separator", "apps"]
        );
        assert!(!dock.items[0].running);
        assert!(dock.items[1].running, "dolphin is pinned and running");
        assert!(dock.items[2].running);
    }

    #[test]
    fn a_click_starts_an_app_or_brings_its_window() {
        let mut dock = dock();
        dock.set_running(vec!["org.kde.dolphin".into()], false, false);
        let now = Instant::now();
        let (slots, _, _) = dock.layout();
        let y = dock.shelf_top() + 20.0;
        let at = |index: usize| Point::from((slots[index].0 + 10.0, y));
        assert!(dock.press(at(0)));
        assert!(
            matches!(dock.release(at(0), now), Some(DockOutput::Launch(entry)) if entry.app_id == "firefox")
        );
        assert!(dock.press(at(1)));
        assert_eq!(
            dock.release(at(1), now),
            Some(DockOutput::Focus("org.kde.dolphin".into()))
        );
        let apps = dock.items.len() - 1;
        assert!(dock.press(at(apps)));
        assert_eq!(dock.release(at(apps), now), Some(DockOutput::Apps));
    }

    #[test]
    fn icons_grow_under_the_pointer_and_settle_when_it_leaves() {
        let mut dock = dock();
        let now = Instant::now();
        let (slots, _, _) = dock.layout();
        let y = dock.shelf_top() + 20.0;
        dock.pointer_moved(Point::from((slots[0].0 + 26.0, y)), now);
        for _ in 0..120 {
            dock.tick(now, 1.0 / 60.0);
        }
        let first = dock.scales[0].position();
        let last = dock.scales[dock.items.len() - 1].position();
        assert!(first > 1.4, "the icon under the pointer grows: {first}");
        assert!(first > last, "far icons grow less");
        dock.pointer_moved(Point::from((683.0, 200.0)), now);
        for _ in 0..120 {
            dock.tick(now, 1.0 / 60.0);
        }
        assert!((dock.scales[0].position() - 1.0).abs() < 0.01);
    }

    #[test]
    fn the_spot_under_the_pointer_stays_put_as_icons_grow() {
        let mut dock = dock();
        let now = Instant::now();
        let (slots, _, _) = dock.layout();
        let y = dock.shelf_top() + 20.0;
        let x = slots[1].0 + 10.0;
        dock.pointer_moved(Point::from((x, y)), now);
        for _ in 0..120 {
            dock.tick(now, 1.0 / 60.0);
        }
        let (grown, ..) = dock.layout();
        let (left, width) = grown[1];
        let fraction = (x - left) / width;
        let rest_fraction = 10.0 / slots[1].1;
        assert!(
            (fraction - rest_fraction).abs() < 0.01,
            "{fraction} vs {rest_fraction}"
        );
        assert!(dock.item_at(Point::from((x, y))) == Some(1));
    }

    #[test]
    fn the_hidden_dock_comes_back_at_the_bottom_edge() {
        let mut dock = dock();
        dock.configure(&ShellConfig {
            dock_autohide: true,
            ..ShellConfig::default()
        });
        let now = Instant::now();
        for _ in 0..120 {
            dock.tick(now, 1.0 / 60.0);
        }
        assert!(dock.reveal.position() < 1.0, "hidden");
        assert_eq!(dock.reserve(), 0);
        dock.pointer_moved(Point::from((683.0, 767.5)), now);
        for _ in 0..120 {
            dock.tick(now, 1.0 / 60.0);
        }
        assert!(dock.reveal.position() > 99.0, "shown");
    }
}

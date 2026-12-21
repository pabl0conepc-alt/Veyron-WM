//! The glass shell's app grid: every installed app over a darkened screen,
//! in pages. Typing filters it (accents and case ignored), the arrows move
//! the selection, Enter starts it; the wheel or a swipe turns the page, a
//! click on an app starts it, a click elsewhere or Escape closes it.
//!
//! The apps and their icons are the dock's (read once, on its thread).
//! Each icon and name is a picture of its own the GPU places; the grid
//! zooms in a little as it opens.

use std::collections::HashMap;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    },
    utils::{Logical, Point, Transform},
};
use veryon_core::{
    motion::{Spring, SpringConfig},
    DesktopEntry,
};

use super::super::menu::{buffer_from, empty_buffer, Colors};
use super::super::orb::icons::{Icon, ICON_SIZE};
use super::super::orb::launcher::initial_tile;
use super::super::orb::{fill_in, push};
use super::super::ZoomElement;
use super::tile::squircle;
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// A cell of the grid and the icon in it.
const CELL_W: i32 = 132;
const CELL_H: i32 = 128;
const ICON: f64 = 72.0;
const SEARCH_W: i32 = 260;
const SEARCH_H: i32 = 34;
const SEARCH_TOP: i32 = 46;
const GRID_TOP: i32 = 120;

/// Opening and closing: quick, no wobble.
const OPEN: SpringConfig = SpringConfig {
    stiffness: 460.0,
    damping: 40.0,
    mass: 1.0,
};
/// The pages sliding.
const PAGE: SpringConfig = SpringConfig {
    stiffness: 300.0,
    damping: 32.0,
    mass: 1.0,
};

/// What a key or a click asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchpadOutput {
    Launch(DesktopEntry),
}

/// A key the grid understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug)]
pub struct Launchpad {
    pub open: bool,
    show: Spring,
    query: String,
    selected: usize,
    page: usize,
    slide: Spring,
    output: (i32, i32),
    colors: Option<Colors>,
    /// The apps matching the query, in order.
    shown: Vec<DesktopEntry>,
    tiles: HashMap<String, MemoryRenderBuffer>,
    labels: HashMap<String, (MemoryRenderBuffer, (i32, i32))>,
    search: MemoryRenderBuffer,
    search_dirty: bool,
    shade: MemoryRenderBuffer,
    highlight: MemoryRenderBuffer,
    dots: MemoryRenderBuffer,
    dots_size: (i32, i32),
    dots_for: (usize, usize),
    held: Option<Option<usize>>,
    /// A wheel or swipe in progress, in notches.
    wheel: f64,
    /// The shade and the highlight are made (until the colours change).
    made: bool,
    /// Apps whose tile is a letter, waiting for their icon.
    lettered: std::collections::HashSet<String>,
    /// The arrows moved the selection: it shows.
    keyed: bool,
    /// The strip the dock keeps along the bottom.
    bottom: i32,
    /// The frosted wallpaper, shown behind the grid.
    backdrop: Option<MemoryRenderBuffer>,
}

impl Default for Launchpad {
    fn default() -> Self {
        Self {
            open: false,
            show: Spring::new(0.0),
            query: String::new(),
            selected: 0,
            page: 0,
            slide: Spring::new(0.0),
            output: (1, 1),
            colors: None,
            shown: Vec::new(),
            tiles: HashMap::new(),
            labels: HashMap::new(),
            search: empty_buffer(),
            search_dirty: true,
            shade: empty_buffer(),
            highlight: empty_buffer(),
            dots: empty_buffer(),
            dots_size: (1, 1),
            dots_for: (usize::MAX, 0),
            held: None,
            wheel: 0.0,
            made: false,
            lettered: std::collections::HashSet::new(),
            keyed: false,
            bottom: 0,
            backdrop: None,
        }
    }
}

/// Lower case without accents, for matching what is typed.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'ê' | 'è' | 'ë' => 'e',
            'í' | 'î' | 'ì' | 'ï' => 'i',
            'ó' | 'ô' | 'õ' | 'ö' | 'ò' => 'o',
            'ú' | 'ü' | 'ù' | 'û' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// The apps that match `query`: names starting with it first, then names
/// and ids containing it; all of them, by name, for an empty query.
pub fn filter(apps: &[DesktopEntry], query: &str) -> Vec<DesktopEntry> {
    let mut apps: Vec<DesktopEntry> = apps.iter().filter(|app| !app.terminal).cloned().collect();
    apps.sort_by_key(|app| fold(&app.name));
    apps.dedup_by(|a, b| a.app_id == b.app_id);
    let query = fold(query.trim());
    if query.is_empty() {
        return apps;
    }
    let mut starts = Vec::new();
    let mut contains = Vec::new();
    for app in apps {
        let name = fold(&app.name);
        if name.starts_with(&query) || name.split_whitespace().any(|word| word.starts_with(&query))
        {
            starts.push(app);
        } else if name.contains(&query) || fold(&app.app_id).contains(&query) {
            contains.push(app);
        }
    }
    starts.extend(contains);
    starts
}

impl Launchpad {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width, height) != self.output {
            self.output = (width, height);
            self.search_dirty = true;
        }
    }

    pub fn restyle(&mut self, colors: Colors) {
        self.colors = Some(colors);
        self.tiles.clear();
        self.lettered.clear();
        self.labels.clear();
        self.search_dirty = true;
        self.dots_for = (usize::MAX, 0);
        self.made = false;
    }

    fn colors(&self) -> Colors {
        self.colors.unwrap_or_else(|| Colors::from_palette(None))
    }

    /// The frosted wallpaper behind the grid.
    pub fn set_backdrop(&mut self, backdrop: Option<MemoryRenderBuffer>) {
        self.backdrop = backdrop;
    }

    /// The dock's strip along the bottom: the grid and its page dots stay
    /// above it.
    pub fn set_bottom(&mut self, bottom: i32) {
        self.bottom = bottom.max(0);
    }

    /// Columns and rows on a page.
    fn grid(&self) -> (usize, usize) {
        let (w, h) = self.output;
        let columns = ((w - 120) / CELL_W).clamp(3, 7) as usize;
        let rows = ((h - GRID_TOP - self.bottom - 50) / CELL_H).clamp(2, 5) as usize;
        (columns, rows)
    }

    fn per_page(&self) -> usize {
        let (columns, rows) = self.grid();
        columns * rows
    }

    fn pages(&self) -> usize {
        self.shown.len().div_ceil(self.per_page()).max(1)
    }

    pub fn set_open(&mut self, open: bool, apps: &[DesktopEntry]) {
        if open == self.open {
            return;
        }
        self.open = open;
        self.held = None;
        if open {
            self.query.clear();
            self.selected = 0;
            self.keyed = false;
            self.page = 0;
            self.slide.set_position(0.0);
            self.shown = filter(apps, "");
            self.search_dirty = true;
        }
    }

    /// The installed apps changed (they arrive after the first open).
    pub fn set_apps(&mut self, apps: &[DesktopEntry]) {
        if self.open {
            self.shown = filter(apps, &self.query);
            self.selected = self.selected.min(self.shown.len().saturating_sub(1));
        }
    }

    pub fn visible(&self) -> bool {
        self.open || self.show.position() > 0.5
    }

    /// Where the cell `index` (of all the shown apps) is: its left edge
    /// and top, the page slide not counted.
    fn cell(&self, index: usize) -> (f64, f64) {
        let (columns, _) = self.grid();
        let per_page = self.per_page();
        let (page, at) = (index / per_page, index % per_page);
        let (column, row) = (at % columns, at / columns);
        let grid_w = columns as i32 * CELL_W;
        let left = (self.output.0 - grid_w) / 2;
        (
            f64::from(left + column as i32 * CELL_W) + page as f64 * f64::from(self.output.0),
            f64::from(GRID_TOP + row as i32 * CELL_H),
        )
    }

    fn index_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        let first = self.page * self.per_page();
        let last = (first + self.per_page()).min(self.shown.len());
        let offset = self.page as f64 * f64::from(self.output.0);
        (first..last).find(|index| {
            let (x, y) = self.cell(*index);
            let x = x - offset;
            // The icon and its name, not the whole cell.
            point.x >= x + 14.0
                && point.x < x + f64::from(CELL_W) - 14.0
                && point.y >= y
                && point.y < y + f64::from(CELL_H) - 8.0
        })
    }

    /// The app under `point` (for its context menu), and where the menu
    /// goes: the cell's centre and top.
    pub fn app_at(&self, point: Point<f64, Logical>) -> Option<(DesktopEntry, f64, f64)> {
        if !self.open {
            return None;
        }
        let index = self.index_at(point)?;
        let (x, y) = self.cell(index);
        let x = x - self.page as f64 * f64::from(self.output.0);
        Some((
            self.shown.get(index)?.clone(),
            x + f64::from(CELL_W) / 2.0,
            y,
        ))
    }

    fn turn(&mut self, page: usize) {
        let page = page.min(self.pages() - 1);
        if page != self.page {
            self.page = page;
            let first = page * self.per_page();
            if self.selected / self.per_page() != page {
                self.selected = first;
            }
        }
    }

    /// A key while it is open. Returns what to do, if anything.
    pub fn key(&mut self, key: Key, apps: &[DesktopEntry]) -> Option<LaunchpadOutput> {
        let (columns, _) = self.grid();
        let count = self.shown.len();
        match key {
            Key::Char(c) if !c.is_control() => {
                self.query.push(c);
                self.refilter(apps);
            }
            Key::Char(_) => {}
            Key::Backspace => {
                self.query.pop();
                self.refilter(apps);
            }
            Key::Escape => {
                if self.query.is_empty() {
                    self.set_open(false, apps);
                } else {
                    self.query.clear();
                    self.refilter(apps);
                }
            }
            Key::Enter => {
                let app = self.shown.get(self.selected).cloned()?;
                self.set_open(false, apps);
                return Some(LaunchpadOutput::Launch(app));
            }
            Key::Left | Key::Right | Key::Up | Key::Down if !self.keyed => {
                // The first arrow only shows where the selection is.
                self.keyed = true;
            }
            Key::Left => self.selected = self.selected.saturating_sub(1),
            Key::Right => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
            Key::Up => self.selected = self.selected.saturating_sub(columns),
            Key::Down => {
                if self.selected + columns < count {
                    self.selected += columns;
                }
            }
        }
        let page = self.selected / self.per_page();
        if page != self.page {
            self.page = page;
        }
        None
    }

    fn refilter(&mut self, apps: &[DesktopEntry]) {
        self.shown = filter(apps, &self.query);
        self.selected = 0;
        self.page = 0;
        self.search_dirty = true;
    }

    /// The wheel or a swipe: a page per notch, gathered.
    pub fn scroll(&mut self, notches: f64) -> bool {
        if !self.open {
            return false;
        }
        self.wheel += notches;
        if self.wheel.abs() >= 1.0 {
            let forward = self.wheel > 0.0;
            self.wheel = 0.0;
            let page = if forward {
                self.page + 1
            } else {
                self.page.saturating_sub(1)
            };
            self.turn(page);
        }
        true
    }

    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.open {
            return false;
        }
        self.held = Some(self.index_at(point));
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(
        &mut self,
        point: Point<f64, Logical>,
        apps: &[DesktopEntry],
    ) -> Option<LaunchpadOutput> {
        let held = self.held.take()?;
        let now = self.index_at(point);
        match (held, now) {
            (Some(held), Some(now)) if held == now => {
                let app = self.shown.get(held).cloned()?;
                self.set_open(false, apps);
                Some(LaunchpadOutput::Launch(app))
            }
            (None, None) => {
                // A page dot, or empty space: that closes it.
                if let Some(page) = self.dot_at(point) {
                    self.turn(page);
                } else {
                    self.set_open(false, apps);
                }
                None
            }
            _ => None,
        }
    }

    fn dots_rect(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.dots_size;
        (
            f64::from((self.output.0 - w) / 2),
            f64::from(self.output.1 - self.bottom - 30),
            f64::from(w),
            f64::from(h),
        )
    }

    fn dot_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        let pages = self.pages();
        if pages < 2 {
            return None;
        }
        let (x, y, w, h) = self.dots_rect();
        if point.x < x || point.x >= x + w || point.y < y - 6.0 || point.y >= y + h + 6.0 {
            return None;
        }
        Some((((point.x - x) / 18.0) as usize).min(pages - 1))
    }

    /// Advance. Returns whether the picture changed.
    pub fn tick(&mut self, dt: f64) -> bool {
        let mut changed = false;
        let target = if self.open { 100.0 } else { 0.0 };
        if !self.show.is_settled(target, &OPEN) {
            self.show.step(target, dt, &OPEN);
            if self.show.is_settled(target, &OPEN) {
                self.show.set_position(target);
            }
            changed = true;
        }
        let page = self.page as f64;
        if !self.slide.is_settled(page, &PAGE) {
            self.slide.step(page, dt, &PAGE);
            if self.slide.is_settled(page, &PAGE) {
                self.slide.set_position(page);
            }
            changed = true;
        }
        changed
    }

    pub fn moving(&self) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
        !self.show.is_settled(target, &OPEN) || !self.slide.is_settled(self.page as f64, &PAGE)
    }

    /// Make the pictures the next frame needs.
    pub fn prepare(&mut self, icons: &HashMap<String, Icon>) {
        if !self.visible() {
            return;
        }
        let colors = self.colors();
        if self.search_dirty {
            self.search_dirty = false;
            self.draw_search(&colors);
        }
        let pages = self.pages();
        if self.dots_for != (pages, self.page) {
            self.dots_for = (pages, self.page);
            self.draw_dots(&colors, pages);
        }
        // The icons and names of the pages on screen (and the next ones).
        let per_page = self.per_page();
        let first = self.page.saturating_sub(1) * per_page;
        let last = ((self.page + 2) * per_page).min(self.shown.len());
        for app in &self.shown[first.min(last)..last] {
            let icon = app.icon.as_ref().and_then(|name| icons.get(name));
            // An icon that came in after its letter tile was made.
            if icon.is_some() && self.lettered.remove(&app.app_id) {
                self.tiles.remove(&app.app_id);
            }
            if !self.tiles.contains_key(&app.app_id) {
                let pixels: std::sync::Arc<[u8]> = match icon {
                    Some(icon) => squircle(&icon.pixels, ICON_SIZE as usize).into(),
                    None => {
                        self.lettered.insert(app.app_id.clone());
                        squircle(&initial_tile(&app.name, &colors), ICON_SIZE as usize).into()
                    }
                };
                let buffer = MemoryRenderBuffer::from_slice(
                    &pixels,
                    Fourcc::Argb8888,
                    (ICON_SIZE as i32, ICON_SIZE as i32),
                    1,
                    Transform::Normal,
                    None,
                );
                self.tiles.insert(app.app_id.clone(), buffer);
            }
            if !self.labels.contains_key(&app.app_id) {
                if let Some(label) = name_label(&app.name) {
                    self.labels.insert(app.app_id.clone(), label);
                }
            }
        }
        if !self.made {
            self.made = true;
            let mut shade = Canvas::new(1, 1);
            fill_in(
                &mut shade,
                (0.0, 0.0, 1.0, 1.0),
                [0.02, 0.02, 0.04, 0.62],
                |_, _| 1.0,
            );
            self.shade = buffer_from(&shade);
            let side = CELL_W - 24;
            let mut highlight = Canvas::new(side, CELL_H - 10);
            let mut fill = colors.text;
            fill[3] = 0.16;
            let (w, h) = (side as f32, (CELL_H - 10) as f32);
            fill_in(&mut highlight, (0.0, 0.0, w, h), fill, |px, py| {
                0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, 18.0)
            });
            self.highlight = buffer_from(&highlight);
        }
    }

    fn draw_search(&mut self, colors: &Colors) {
        let Some(font) = font() else {
            return;
        };
        let body = font.label();
        let mut canvas = Canvas::new(SEARCH_W, SEARCH_H);
        let (w, h) = (SEARCH_W as f32, SEARCH_H as f32);
        let mut fill = [1.0, 1.0, 1.0, 0.14];
        fill_in(&mut canvas, (0.0, 0.0, w, h), fill, |px, py| {
            0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, h / 2.0)
        });
        fill[3] = 0.22;
        fill_in(&mut canvas, (0.0, 0.0, w, h), fill, |px, py| {
            let d = rounded_rect(px, py, 0.0, 0.0, w, h, h / 2.0);
            (1.0 - (d + 0.75).abs() / 0.75).clamp(0.0, 1.0)
        });
        // A magnifying glass.
        let (cx, cy) = (16.0, h / 2.0 - 1.0);
        let ink = [1.0, 1.0, 1.0, 0.75];
        fill_in(&mut canvas, (6.0, 6.0, 28.0, h - 4.0), ink, |px, py| {
            let lens = ((px - cx).hypot(py - cy) - 5.0).abs() - 0.9;
            let (vx, vy) = (px - (cx + 3.6), py - (cy + 3.6));
            let t = ((vx + vy) / 2.0).clamp(0.0, 3.5);
            let handle = (vx - t).hypot(vy - t) - 1.1;
            0.5 - lens.min(handle)
        });
        let pt = super::pt();
        let (text, color) = if self.query.is_empty() {
            (
                if pt { "Buscar" } else { "Search" }.to_string(),
                [1.0, 1.0, 1.0, 0.55],
            )
        } else {
            (format!("{}|", self.query), [1.0, 1.0, 1.0, 0.95])
        };
        let text = ellipsize(body, &text, SEARCH_W - 46);
        canvas.text(
            body,
            &text,
            32,
            (SEARCH_H + body.ascent) / 2 - 1,
            color,
            font.coverage,
        );
        let _ = colors;
        self.search = buffer_from(&canvas);
    }

    fn draw_dots(&mut self, colors: &Colors, pages: usize) {
        let _ = colors;
        let w = (pages as i32 * 18).max(1);
        let mut canvas = Canvas::new(w, 10);
        if pages > 1 {
            for page in 0..pages {
                let cx = page as f32 * 18.0 + 9.0;
                let alpha = if page == self.page { 0.95 } else { 0.35 };
                fill_in(
                    &mut canvas,
                    (cx - 5.0, 0.0, cx + 5.0, 10.0),
                    [1.0, 1.0, 1.0, alpha],
                    |px, py| 0.5 - ((px - cx).hypot(py - 5.0) - 3.6),
                );
            }
        }
        self.dots_size = (w, 10);
        self.dots = buffer_from(&canvas);
    }

    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.show.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.005 {
            return elements;
        }
        let alpha = shown as f32;
        let (w, h) = (f64::from(self.output.0), f64::from(self.output.1));
        let center: Point<f64, Logical> = Point::from((w / 2.0, h / 2.0));
        // The grid zooms from a little larger as it opens.
        let zoom = 1.0 + 0.08 * (1.0 - shown);
        let place = |x: f64, y: f64| {
            Point::from((
                center.x + (x - center.x) * zoom,
                center.y + (y - center.y) * zoom,
            ))
        };
        let search_at = Point::from((
            f64::from((self.output.0 - SEARCH_W) / 2),
            f64::from(SEARCH_TOP),
        ));
        push(
            &mut elements,
            renderer,
            &self.search,
            search_at,
            alpha,
            search_at,
            (1.0, 1.0),
        );
        if self.pages() > 1 {
            let (x, y, ..) = self.dots_rect();
            let at = Point::from((x, y));
            push(
                &mut elements,
                renderer,
                &self.dots,
                at,
                alpha,
                at,
                (1.0, 1.0),
            );
        }
        let offset = self.slide.position() * w;
        let per_page = self.per_page();
        let first = self.page.saturating_sub(1) * per_page;
        let last = ((self.page + 2) * per_page).min(self.shown.len());
        let icon_scale = ICON / f64::from(ICON_SIZE);
        for index in first.min(last)..last {
            let app = &self.shown[index];
            let (x, y) = self.cell(index);
            let x = x - offset;
            if x + f64::from(CELL_W) < 0.0 || x > w {
                continue;
            }
            if let Some((label, (lw, _))) = self.labels.get(&app.app_id) {
                let at = place(
                    x + (f64::from(CELL_W) - f64::from(*lw)) / 2.0,
                    y + ICON + 14.0,
                );
                push(&mut elements, renderer, label, at, alpha, at, (zoom, zoom));
            }
            if let Some(tile) = self.tiles.get(&app.app_id) {
                let at = place(x + (f64::from(CELL_W) - ICON) / 2.0, y + 6.0);
                let scale = icon_scale * zoom;
                push(&mut elements, renderer, tile, at, alpha, at, (scale, scale));
            }
            if index == self.selected && (self.keyed || !self.query.is_empty()) {
                let at = place(x + 12.0, y);
                push(
                    &mut elements,
                    renderer,
                    &self.highlight,
                    at,
                    alpha,
                    at,
                    (zoom, zoom),
                );
            }
        }
        // The darkened screen behind everything; over the frosted
        // wallpaper, lighter.
        let origin = Point::from((0.0, 0.0));
        let shade = if self.backdrop.is_some() { 0.55 } else { 1.0 };
        push(
            &mut elements,
            renderer,
            &self.shade,
            origin,
            alpha * shade,
            origin,
            (w, h),
        );
        if let Some(backdrop) = &self.backdrop {
            let scale = f64::from(super::super::wallpaper::FROST);
            push(
                &mut elements,
                renderer,
                backdrop,
                origin,
                alpha,
                origin,
                (scale, scale),
            );
        }
        elements
    }
}

/// An app's name under its icon: light text with a soft shadow, two lines
/// at most.
fn name_label(name: &str) -> Option<(MemoryRenderBuffer, (i32, i32))> {
    let font = font()?;
    let face = &font.faces[0];
    let text = ellipsize(face, name, CELL_W - 12);
    let w = face.measure(&text) + 4;
    let h = face.line_height + 4;
    let mut canvas = Canvas::new(w, h);
    canvas.text(
        face,
        &text,
        2,
        face.ascent + 3,
        [0.0, 0.0, 0.0, 0.55],
        font.coverage,
    );
    canvas.text(
        face,
        &text,
        2,
        face.ascent + 2,
        [1.0, 1.0, 1.0, 0.96],
        font.coverage,
    );
    Some((buffer_from(&canvas), (w, h)))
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

    fn apps() -> Vec<DesktopEntry> {
        vec![
            entry("org.kde.dolphin", "Dolphin"),
            entry("firefox", "Firefox"),
            entry("veryon-settings", "Configurações do Veryon"),
            entry("org.gnome.Calculator", "Calculadora"),
            entry("kitty", "kitty"),
        ]
    }

    #[test]
    fn typing_filters_by_name_ignoring_accents() {
        let names = |query: &str| -> Vec<String> {
            filter(&apps(), query)
                .into_iter()
                .map(|app| app.name)
                .collect()
        };
        assert_eq!(names("").len(), 5);
        assert_eq!(names("")[0], "Calculadora", "sorted by name");
        assert_eq!(names("CONFIGURACOES"), ["Configurações do Veryon"]);
        assert_eq!(
            names("veryon"),
            ["Configurações do Veryon"],
            "a word of the name"
        );
        assert_eq!(names("gnome"), ["Calculadora"], "the id too");
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn enter_starts_the_first_match_and_escape_clears_then_closes() {
        let mut pad = Launchpad::default();
        pad.set_output(1366, 768);
        let apps = apps();
        pad.set_open(true, &apps);
        for c in "dol".chars() {
            pad.key(Key::Char(c), &apps);
        }
        assert_eq!(
            pad.key(Key::Enter, &apps),
            Some(LaunchpadOutput::Launch(entry("org.kde.dolphin", "Dolphin")))
        );
        assert!(!pad.open);
        pad.set_open(true, &apps);
        pad.key(Key::Char('x'), &apps);
        pad.key(Key::Escape, &apps);
        assert!(pad.open, "the first Escape clears the search");
        pad.key(Key::Escape, &apps);
        assert!(!pad.open);
    }

    #[test]
    fn a_click_on_an_app_starts_it_and_elsewhere_closes() {
        let mut pad = Launchpad::default();
        pad.set_output(1366, 768);
        let apps = apps();
        pad.set_open(true, &apps);
        let (x, y) = pad.cell(1);
        let on_app = Point::from((x + 60.0, y + 30.0));
        assert!(pad.press(on_app));
        assert!(matches!(
            pad.release(on_app, &apps),
            Some(LaunchpadOutput::Launch(_))
        ));
        pad.set_open(true, &apps);
        let empty = Point::from((5.0, 700.0));
        pad.press(empty);
        assert_eq!(pad.release(empty, &apps), None);
        assert!(!pad.open);
    }

    #[test]
    fn the_wheel_turns_the_pages() {
        let mut pad = Launchpad::default();
        pad.set_output(800, 600);
        let many: Vec<DesktopEntry> = (0..40)
            .map(|n| entry(&format!("app{n:02}"), &format!("App {n:02}")))
            .collect();
        pad.set_open(true, &many);
        assert!(pad.pages() > 1);
        pad.scroll(1.0);
        assert_eq!(pad.page, 1);
        pad.scroll(-1.0);
        assert_eq!(pad.page, 0);
    }
}

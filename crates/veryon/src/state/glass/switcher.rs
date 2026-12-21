//! The window switcher of the glass and Fluent shells, in two forms:
//!
//! - a strip over the middle of the screen while alt-tab steps the focus
//!   (it goes when alt is let go), the window in focus lit;
//! - the task view (super+tab): the workspace's windows in a grid over a
//!   dimmed screen, and the workspaces in a row under them.
//!
//! This panel draws the frames and the names; the compositor draws each
//! window's live picture into the box `thumbnails` gives it.

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veryon_core::{Spring, SpringConfig};

use super::super::menu::empty_buffer;
use super::super::orb::{push, upload};
use super::super::ZoomElement;
use super::launchpad::Key;
use super::{paint_through, Through};
use crate::ui::kit::{self, fill_rounded, Rect};
use crate::ui::tokens::{radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

const MARGIN: f32 = 28.0;
const PAD: f32 = 16.0;
const GAP: f32 = 12.0;
const NAME_H: f32 = 32.0;
/// A strip slot's picture area.
const STRIP_W: f32 = 208.0;
const STRIP_H: f32 = 128.0;
/// The task view's widest cell, the room around it and the workspace row.
const GRID_W: f32 = 340.0;
const GRID_GAP: f32 = 28.0;
const DESK_W: f32 = 168.0;
const DESK_H: f32 = 44.0;
const DESKS_BOTTOM: f32 = 28.0;
const OPEN: SpringConfig = SpringConfig::QUICK;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Alt-tab.
    Strip,
    /// Super+tab.
    Grid,
}

/// A window the switcher shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub app: String,
    /// The window's size, for its picture's shape.
    pub size: (i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Window(usize),
    Workspace(usize),
}

/// What a click or a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherOutput {
    Focus(u64),
    /// Switch to this workspace (from 0).
    Workspace(usize),
}

#[derive(Debug)]
pub struct Switcher {
    mode: Option<Mode>,
    /// The mode last shown, kept while it fades out.
    drawn_mode: Mode,
    output: (i32, i32),
    /// The room the shell's bars take at the top and the bottom.
    reserve: (i32, i32),
    entries: Vec<Entry>,
    selected: usize,
    /// The active workspace and how many there are.
    workspaces: (usize, usize),
    hover: Option<Target>,
    held: Option<Target>,
    shown: Spring,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for Switcher {
    fn default() -> Self {
        Self {
            mode: None,
            drawn_mode: Mode::Strip,
            output: (1, 1),
            reserve: (0, 0),
            entries: Vec::new(),
            selected: 0,
            workspaces: (0, 1),
            hover: None,
            held: None,
            shown: Spring::new(0.0),
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
        }
    }
}

fn pt() -> bool {
    crate::notify::portuguese()
}

impl Switcher {
    pub fn set_output(&mut self, width: i32, height: i32, reserve: (i32, i32)) {
        if (width, height) != self.output || reserve != self.reserve {
            self.output = (width.max(1), height.max(1));
            self.reserve = reserve;
            self.dirty = true;
        }
    }

    pub fn mode(&self) -> Option<Mode> {
        self.mode
    }

    /// Show `mode` with these windows, `selected` lit, and the workspaces.
    pub fn show(
        &mut self,
        mode: Mode,
        entries: Vec<Entry>,
        selected: usize,
        workspaces: (usize, usize),
    ) {
        if self.mode != Some(mode) {
            self.hover = None;
            self.held = None;
        }
        self.mode = Some(mode);
        self.drawn_mode = mode;
        self.selected = selected.min(entries.len().saturating_sub(1));
        self.entries = entries;
        self.workspaces = (workspaces.0, workspaces.1.max(1));
        self.dirty = true;
    }

    pub fn close(&mut self) {
        if self.mode.take().is_some() {
            self.hover = None;
            self.held = None;
            self.dirty = true;
        }
    }

    pub fn restyle(&mut self) {
        self.dirty = true;
    }

    fn visible(&self) -> bool {
        self.mode.is_some() || self.shown.position() > 0.5
    }

    /// The area the task view lays out in: the screen less the bars.
    fn area(&self) -> Rect {
        let (top, bottom) = self.reserve;
        Rect::new(
            0.0,
            top as f32,
            self.output.0 as f32,
            (self.output.1 - top - bottom) as f32,
        )
    }

    /// The strip's panel and each slot (picture and name).
    fn strip(&self) -> (Rect, Vec<Rect>) {
        let count = self.entries.len().max(1) as f32;
        let room = self.output.0 as f32 - 48.0 - 2.0 * PAD;
        let slot_w = ((room - (count - 1.0) * GAP) / count).clamp(96.0, STRIP_W);
        let slot_h = slot_w * STRIP_H / STRIP_W;
        let w = 2.0 * PAD + count * slot_w + (count - 1.0) * GAP;
        let h = 2.0 * PAD + slot_h + NAME_H;
        let area = self.area();
        let panel = Rect::new(
            ((self.output.0 as f32 - w) / 2.0).round(),
            (area.y + (area.h - h) / 2.0).round(),
            w,
            h,
        );
        let slots = (0..self.entries.len())
            .map(|index| {
                Rect::new(
                    panel.x + PAD + index as f32 * (slot_w + GAP),
                    panel.y + PAD,
                    slot_w,
                    slot_h + NAME_H,
                )
            })
            .collect();
        (panel, slots)
    }

    /// The task view's columns for `count` windows.
    fn columns(count: usize) -> usize {
        match count {
            0..=1 => 1,
            2 => 2,
            3..=6 => 3,
            _ => 4,
        }
    }

    /// The task view's window cells and workspace chips.
    fn grid(&self) -> (Vec<Rect>, Vec<Rect>) {
        let area = self.area();
        let count = self.entries.len();
        let columns = Self::columns(count) as f32;
        let rows = count.div_ceil(Self::columns(count)).max(1) as f32;
        let desks_top = area.bottom() - DESKS_BOTTOM - DESK_H;
        let room_w = area.w - 2.0 * 48.0;
        let room_h = desks_top - area.y - 2.0 * 36.0;
        let by_width = (room_w - (columns - 1.0) * GRID_GAP) / columns;
        // A cell is a 16:10 picture over its name.
        let by_height = ((room_h - (rows - 1.0) * GRID_GAP) / rows - NAME_H) * 1.6;
        let cell_w = by_width.min(by_height).clamp(80.0, GRID_W);
        let cell_h = cell_w / 1.6 + NAME_H;
        let total_h = rows * cell_h + (rows - 1.0) * GRID_GAP;
        let top = area.y + 36.0 + ((room_h - total_h) / 2.0).max(0.0);
        let mut cells = Vec::with_capacity(count);
        for index in 0..count {
            let row = index / Self::columns(count);
            let in_row = (count - row * Self::columns(count)).min(Self::columns(count)) as f32;
            let row_w = in_row * cell_w + (in_row - 1.0) * GRID_GAP;
            let column = (index % Self::columns(count)) as f32;
            cells.push(Rect::new(
                ((area.w - row_w) / 2.0 + column * (cell_w + GRID_GAP)).round(),
                (top + row as f32 * (cell_h + GRID_GAP)).round(),
                cell_w,
                cell_h,
            ));
        }
        let desks = self.workspaces.1 as f32;
        let desks_w = desks * DESK_W + (desks - 1.0) * GAP;
        let desks = (0..self.workspaces.1)
            .map(|index| {
                Rect::new(
                    ((area.w - desks_w) / 2.0 + index as f32 * (DESK_W + GAP)).round(),
                    desks_top,
                    DESK_W,
                    DESK_H,
                )
            })
            .collect();
        (cells, desks)
    }

    fn slots(&self) -> Vec<Rect> {
        match self.drawn_mode {
            Mode::Strip => self.strip().1,
            Mode::Grid => self.grid().0,
        }
    }

    /// The box of a window's picture in its slot, keeping its shape.
    fn picture(slot: Rect, size: (i32, i32)) -> Rect {
        let area = Rect::new(
            slot.x + 6.0,
            slot.y + 6.0,
            slot.w - 12.0,
            slot.h - NAME_H - 6.0,
        );
        let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
        let scale = (area.w / w).min(area.h / h);
        let (pw, ph) = (w * scale, h * scale);
        Rect::new(
            (area.x + (area.w - pw) / 2.0).round(),
            (area.y + (area.h - ph) / 2.0).round(),
            pw.round(),
            ph.round(),
        )
    }

    /// Where each window's live picture goes on screen, and its alpha.
    pub fn thumbnails(&self) -> Vec<(u64, Rect, f32)> {
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0) as f32;
        if shown < 0.01 {
            return Vec::new();
        }
        self.slots()
            .into_iter()
            .zip(&self.entries)
            .map(|(slot, entry)| (entry.id, Self::picture(slot, entry.size), shown))
            .collect()
    }

    fn target_at(&self, point: Point<f64, Logical>) -> Option<Target> {
        let (x, y) = (point.x as f32, point.y as f32);
        if let Some(index) = self.slots().iter().position(|slot| slot.contains(x, y)) {
            return Some(Target::Window(index));
        }
        if self.mode == Some(Mode::Grid) {
            let (_, desks) = self.grid();
            if let Some(index) = desks.iter().position(|desk| desk.contains(x, y)) {
                return Some(Target::Workspace(index));
            }
        }
        None
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        if self.mode.is_none() {
            return false;
        }
        let hover = self.target_at(point);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
            return true;
        }
        false
    }

    /// A button went down while the switcher shows: always taken (a press
    /// beside the windows closes the task view).
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if self.mode.is_none() {
            return false;
        }
        match self.target_at(point) {
            Some(target) => self.held = Some(target),
            None => self.close(),
        }
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(&mut self, point: Point<f64, Logical>) -> Option<SwitcherOutput> {
        let held = self.held.take()?;
        if self.target_at(point) != Some(held) {
            return None;
        }
        let output = match held {
            Target::Window(index) => SwitcherOutput::Focus(self.entries.get(index)?.id),
            Target::Workspace(index) => SwitcherOutput::Workspace(index),
        };
        self.close();
        Some(output)
    }

    /// A key in the task view: the arrows move the light, Enter picks.
    pub fn key(&mut self, key: Key) -> Option<SwitcherOutput> {
        let count = self.entries.len();
        let columns = Self::columns(count);
        match key {
            Key::Escape => {
                self.close();
                None
            }
            Key::Enter => {
                let id = self.entries.get(self.selected)?.id;
                self.close();
                Some(SwitcherOutput::Focus(id))
            }
            Key::Left | Key::Right | Key::Up | Key::Down if count > 0 => {
                self.selected = match key {
                    Key::Left => (self.selected + count - 1) % count,
                    Key::Right => (self.selected + 1) % count,
                    Key::Up => self.selected.saturating_sub(columns),
                    _ => (self.selected + columns).min(count - 1),
                };
                self.dirty = true;
                None
            }
            _ => None,
        }
    }

    pub fn tick(&mut self, dt: f64) -> bool {
        let target = if self.mode.is_some() { 100.0 } else { 0.0 };
        if self.shown.is_settled(target, &OPEN) {
            return false;
        }
        self.shown.step(target, dt, &OPEN);
        if self.shown.is_settled(target, &OPEN) {
            self.shown.set_position(target);
        }
        true
    }

    pub fn moving(&self) -> bool {
        let target = if self.mode.is_some() { 100.0 } else { 0.0 };
        !self.shown.is_settled(target, &OPEN) || (self.dirty && self.visible())
    }

    /// Where the canvas sits on screen.
    pub fn canvas_origin(&self) -> (f32, f32) {
        match self.drawn_mode {
            Mode::Strip => {
                let (panel, _) = self.strip();
                (panel.x - MARGIN, panel.y - MARGIN)
            }
            Mode::Grid => (0.0, 0.0),
        }
    }

    pub fn prepare(&mut self, ink: &Ink, through: Option<Through>) -> bool {
        if !self.visible() || !self.dirty {
            return false;
        }
        self.dirty = false;
        let canvas = self.draw(ink, through);
        upload(&mut self.buffer, &mut self.drawn, &canvas);
        true
    }

    pub fn draw(&self, ink: &Ink, through: Option<Through>) -> Canvas {
        let (ox, oy) = self.canvas_origin();
        let at = |r: Rect| Rect::new(r.x - ox, r.y - oy, r.w, r.h);
        let mut canvas = match self.drawn_mode {
            Mode::Strip => {
                let (panel, _) = self.strip();
                let mut canvas = Canvas::new(
                    (panel.w + 2.0 * MARGIN) as i32,
                    (panel.h + 2.0 * MARGIN) as i32,
                );
                let panel = at(panel);
                kit::shadow(&mut canvas, panel, radius::LARGE, Elevation::Overlay, ink);
                let tint = if let Some(through) = through {
                    let shape = |px: f32, py: f32| {
                        0.5 - rounded_rect(
                            px,
                            py,
                            panel.x,
                            panel.y,
                            panel.right(),
                            panel.bottom(),
                            radius::LARGE,
                        )
                    };
                    paint_through(
                        &mut canvas,
                        (panel.x, panel.y, panel.right(), panel.bottom()),
                        through,
                        shape,
                    );
                    with_alpha(ink.surface, 0.86)
                } else {
                    with_alpha(ink.surface, 0.97)
                };
                fill_rounded(&mut canvas, panel, radius::LARGE, tint);
                kit::stroke_rounded(
                    &mut canvas,
                    panel,
                    radius::LARGE,
                    1.0,
                    with_alpha(ink.outline, 0.8),
                );
                canvas
            }
            Mode::Grid => {
                // The whole screen, dimmed (the frosted wallpaper under a
                // dark veil when there is one).
                let (w, h) = self.output;
                let mut canvas = Canvas::new(w, h);
                let full = (0.0, 0.0, w as f32, h as f32);
                if let Some(through) = through {
                    paint_through(&mut canvas, full, through, |_, _| 1.0);
                }
                let veil = with_alpha(ink.shadow, if through.is_some() { 0.45 } else { 0.6 });
                fill_rounded(
                    &mut canvas,
                    Rect::new(0.0, 0.0, w as f32, h as f32),
                    0.0,
                    veil,
                );
                canvas
            }
        };
        let Some(font) = font() else {
            return canvas;
        };
        let body = &font.faces[0];
        let label = font.label();
        let grid = self.drawn_mode == Mode::Grid;
        let name_ink = if grid { [1.0, 1.0, 1.0, 1.0] } else { ink.text };
        for (index, (slot, entry)) in self.slots().into_iter().zip(&self.entries).enumerate() {
            let rect = at(slot);
            let lit = index == self.selected;
            let hovered = self.hover == Some(Target::Window(index));
            let fill = if grid {
                with_alpha(ink.surface, if hovered || lit { 0.92 } else { 0.78 })
            } else if hovered {
                with_alpha(ink.text, 0.10)
            } else {
                with_alpha(ink.text, 0.05)
            };
            fill_rounded(&mut canvas, rect, radius::MEDIUM, fill);
            if lit {
                kit::stroke_rounded(
                    &mut canvas,
                    rect.inset(-2.0),
                    radius::MEDIUM + 2.0,
                    2.5,
                    ink.accent,
                );
            }
            // Behind the live picture: shows while a window has none yet.
            let picture = at(Self::picture(slot, entry.size));
            fill_rounded(&mut canvas, picture, 4.0, with_alpha(ink.text, 0.08));
            let name_ink = if grid { ink.text } else { name_ink };
            let words = if entry.title.is_empty() {
                &entry.app
            } else {
                &entry.title
            };
            let name = ellipsize(body, words, (rect.w - 16.0) as i32);
            let row = Rect::new(rect.x, rect.bottom() - NAME_H, rect.w, NAME_H - 2.0);
            kit::text_centered(&mut canvas, font, body, &name, row, name_ink);
        }
        if self.entries.is_empty() {
            let words = if pt() {
                "Nenhuma janela nesta área de trabalho"
            } else {
                "No windows on this workspace"
            };
            let rect = match self.drawn_mode {
                Mode::Strip => at(self.strip().0),
                Mode::Grid => self.area(),
            };
            kit::text_centered(&mut canvas, font, label, words, rect, name_ink);
        }
        if grid {
            let (_, desks) = self.grid();
            for (index, desk) in desks.into_iter().enumerate() {
                let rect = at(desk);
                let active = index == self.workspaces.0;
                let hovered = self.hover == Some(Target::Workspace(index));
                kit::shadow(&mut canvas, rect, radius::MEDIUM, Elevation::Raised, ink);
                let fill = with_alpha(ink.surface, if hovered { 0.98 } else { 0.9 });
                fill_rounded(&mut canvas, rect, radius::MEDIUM, fill);
                if active {
                    kit::stroke_rounded(&mut canvas, rect, radius::MEDIUM, 2.0, ink.accent);
                }
                let words = if pt() {
                    format!("Área de trabalho {}", index + 1)
                } else {
                    format!("Desktop {}", index + 1)
                };
                let words = ellipsize(body, &words, (rect.w - 16.0) as i32);
                kit::text_centered(&mut canvas, font, body, &words, rect, ink.text);
            }
        }
        canvas
    }

    /// The panel; the strip grows a little as it fades in.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.01 {
            return elements;
        }
        let (ox, oy) = self.canvas_origin();
        let location = Point::from((f64::from(ox), f64::from(oy)));
        push(
            &mut elements,
            renderer,
            &self.buffer,
            location,
            shown as f32,
            location,
            (1.0, 1.0),
        );
        elements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(count: usize) -> Vec<Entry> {
        (0..count)
            .map(|index| Entry {
                id: index as u64 + 1,
                title: format!("Janela {index}"),
                app: "kitty".into(),
                size: (800, 600),
            })
            .collect()
    }

    fn switcher(mode: Mode, count: usize) -> Switcher {
        let mut switcher = Switcher::default();
        switcher.set_output(1366, 768, (0, 48));
        switcher.show(mode, entries(count), 1, (0, 3));
        switcher
    }

    fn point(rect: Rect) -> Point<f64, Logical> {
        let (x, y) = rect.center();
        Point::from((f64::from(x), f64::from(y)))
    }

    #[test]
    fn the_strip_is_centred_and_fits_the_screen() {
        let switcher = switcher(Mode::Strip, 3);
        let (panel, slots) = switcher.strip();
        assert!((panel.x + panel.w / 2.0 - 683.0).abs() <= 1.0);
        assert_eq!(slots.len(), 3);
        let many = super::tests::switcher(Mode::Strip, 12);
        let (panel, _) = many.strip();
        assert!(panel.x >= 0.0 && panel.right() <= 1366.0);
    }

    #[test]
    fn pictures_keep_the_window_shape_inside_their_slot() {
        let slot = Rect::new(0.0, 0.0, 208.0, 160.0);
        let picture = Switcher::picture(slot, (1600, 400));
        assert!((picture.w / picture.h - 4.0).abs() < 0.1);
        assert!(picture.x >= slot.x && picture.right() <= slot.right());
        assert!(picture.bottom() <= slot.bottom() - NAME_H);
    }

    #[test]
    fn a_click_on_a_window_focuses_it_and_closes() {
        let mut switcher = switcher(Mode::Grid, 4);
        let (cells, _) = switcher.grid();
        let third = point(cells[2]);
        assert!(switcher.press(third));
        assert_eq!(switcher.release(third), Some(SwitcherOutput::Focus(3)));
        assert_eq!(switcher.mode(), None);
    }

    #[test]
    fn a_click_on_a_workspace_switches_to_it() {
        let mut switcher = switcher(Mode::Grid, 2);
        let (_, desks) = switcher.grid();
        assert_eq!(desks.len(), 3);
        let second = point(desks[1]);
        switcher.press(second);
        assert_eq!(switcher.release(second), Some(SwitcherOutput::Workspace(1)));
    }

    #[test]
    fn a_press_beside_the_windows_closes_the_task_view() {
        let mut switcher = switcher(Mode::Grid, 2);
        assert!(switcher.press(Point::from((5.0, 5.0))));
        assert_eq!(switcher.mode(), None);
    }

    #[test]
    fn arrows_move_the_light_and_enter_picks() {
        let mut switcher = switcher(Mode::Grid, 5);
        // Five windows: three columns.
        switcher.key(Key::Down);
        assert_eq!(switcher.selected, 4);
        switcher.key(Key::Right);
        assert_eq!(switcher.selected, 0);
        switcher.key(Key::Left);
        assert_eq!(switcher.key(Key::Enter), Some(SwitcherOutput::Focus(5)));
    }

    #[test]
    fn the_grid_stays_above_the_workspaces() {
        for count in [1, 2, 4, 7, 12] {
            let switcher = switcher(Mode::Grid, count);
            let (cells, desks) = switcher.grid();
            let lowest = cells.iter().map(Rect::bottom).fold(0.0, f32::max);
            assert!(lowest < desks[0].y, "{count} windows");
            assert!(cells
                .iter()
                .all(|cell| cell.x >= 0.0 && cell.right() <= 1366.0));
        }
    }

    /// Writes the strip and the task view to `$VERYON_PREVIEW/fluent-switcher.png`
    /// (grey boxes where the live pictures go).
    #[test]
    #[ignore = "writes a picture; run with VERYON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VERYON_PREVIEW") else {
            return;
        };
        let theme = veryon_core::ThemeConfig {
            seed: "#0067c0".into(),
            mode: veryon_core::ThemeMode::Dark,
            ..veryon_core::ThemeConfig::default()
        };
        let ink = Ink::from_palette(Some(&theme.palette()));
        let (w, h) = (1366, 768);
        let mut scene = Canvas::new(w, 2 * h);
        for y in 0..2 * h {
            for x in 0..w {
                let (t, s) = (x as f32 / w as f32, (y % h) as f32 / h as f32);
                scene.blend(
                    x,
                    y,
                    [0.10 + 0.35 * t, 0.25 + 0.25 * s, 0.55 - 0.15 * t, 1.0],
                    1.0,
                );
            }
        }
        let names = [
            "Firefox — Veryon 0.5",
            "kitty — ~/repos/Veryon-WM",
            "Dolphin — Imagens",
            "Configurações do Veryon",
            "Kate — notas.md",
        ];
        let entries: Vec<Entry> = names
            .iter()
            .enumerate()
            .map(|(index, name)| Entry {
                id: index as u64,
                title: (*name).into(),
                app: "app".into(),
                size: if index == 1 { (900, 500) } else { (1200, 760) },
            })
            .collect();
        for (row, mode) in [Mode::Strip, Mode::Grid].into_iter().enumerate() {
            let mut switcher = Switcher::default();
            switcher.set_output(w, h, (0, 48));
            switcher.show(mode, entries.clone(), 1, (0, 3));
            switcher.hover = Some(Target::Window(3));
            let picture = switcher.draw(&ink, None);
            let (ox, oy) = switcher.canvas_origin();
            for y in 0..picture.height {
                for x in 0..picture.width {
                    let i = ((y * picture.width + x) * 4) as usize;
                    let alpha = f32::from(picture.pixels[i + 3]) / 255.0;
                    if alpha > 0.0 {
                        let color = [
                            f32::from(picture.pixels[i + 2]) / 255.0 / alpha,
                            f32::from(picture.pixels[i + 1]) / 255.0 / alpha,
                            f32::from(picture.pixels[i]) / 255.0 / alpha,
                            1.0,
                        ];
                        scene.blend(ox as i32 + x, row as i32 * h + oy as i32 + y, color, alpha);
                    }
                }
            }
        }
        let rgba: Vec<u8> = scene
            .pixels
            .chunks(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        image::save_buffer(
            std::path::PathBuf::from(dir).join("fluent-switcher.png"),
            &rgba,
            w as u32,
            2 * h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }
}

//! Snap layouts (the glass and Fluent shells): super+z opens six small
//! screens, each cut into zones; a click on a zone snaps the focused window
//! there (the `snap` action, which floats it when needed).

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veyron_core::{SnapZone, Spring, SpringConfig};

use super::super::menu::empty_buffer;
use super::super::orb::{push, upload};
use super::super::ZoomElement;
use super::{paint_through, Through};
use crate::ui::kit::{self, fill_rounded, Rect};
use crate::ui::tokens::{mix, radius, with_alpha, Elevation, Ink};
use crate::ui::{font, rounded_rect, Canvas};

const MARGIN: f32 = 28.0;
const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const TITLE_H: f32 = 30.0;
const CELL_W: f32 = 104.0;
const CELL_H: f32 = 66.0;
/// The space between zones inside a small screen.
const SPLIT: f32 = 3.0;
const COLUMNS: usize = 3;
const OPEN: SpringConfig = SpringConfig::QUICK;

/// Each layout's zones, as fractions of the screen (x0, y0, x1, y1).
type Zones = &'static [(SnapZone, [f32; 4])];

const LAYOUTS: [Zones; 6] = [
    &[
        (SnapZone::Left, [0.0, 0.0, 0.5, 1.0]),
        (SnapZone::Right, [0.5, 0.0, 1.0, 1.0]),
    ],
    &[
        (SnapZone::LeftThird, [0.0, 0.0, 1.0 / 3.0, 1.0]),
        (SnapZone::CenterThird, [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0]),
        (SnapZone::RightThird, [2.0 / 3.0, 0.0, 1.0, 1.0]),
    ],
    &[
        (SnapZone::Left, [0.0, 0.0, 0.5, 1.0]),
        (SnapZone::TopRight, [0.5, 0.0, 1.0, 0.5]),
        (SnapZone::BottomRight, [0.5, 0.5, 1.0, 1.0]),
    ],
    &[
        (SnapZone::TopLeft, [0.0, 0.0, 0.5, 0.5]),
        (SnapZone::TopRight, [0.5, 0.0, 1.0, 0.5]),
        (SnapZone::BottomLeft, [0.0, 0.5, 0.5, 1.0]),
        (SnapZone::BottomRight, [0.5, 0.5, 1.0, 1.0]),
    ],
    &[
        (SnapZone::Top, [0.0, 0.0, 1.0, 0.5]),
        (SnapZone::Bottom, [0.0, 0.5, 1.0, 1.0]),
    ],
    &[
        (SnapZone::Maximize, [0.0, 0.0, 1.0, 1.0]),
        (SnapZone::Center, [0.2, 0.2, 0.8, 0.8]),
    ],
];

#[derive(Debug)]
pub struct Layouts {
    pub open: bool,
    output: (i32, i32),
    /// The top of the room under the shell's bar.
    top: i32,
    /// The zone under the pointer: layout and zone index.
    hover: Option<(usize, usize)>,
    held: Option<Option<(usize, usize)>>,
    shown: Spring,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for Layouts {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            top: 0,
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

impl Layouts {
    pub fn set_output(&mut self, width: i32, height: i32, top: i32) {
        if (width, height, top) != (self.output.0, self.output.1, self.top) {
            self.output = (width.max(1), height.max(1));
            self.top = top;
            self.dirty = true;
        }
    }

    pub fn set_open(&mut self, open: bool) {
        if open != self.open {
            self.open = open;
            self.hover = None;
            self.held = None;
            self.dirty = true;
        }
    }

    pub fn restyle(&mut self) {
        self.dirty = true;
    }

    fn visible(&self) -> bool {
        self.open || self.shown.position() > 0.5
    }

    /// The panel on screen: centred at the top, under the bar.
    fn rect(&self) -> Rect {
        let rows = LAYOUTS.len().div_ceil(COLUMNS) as f32;
        let w = 2.0 * PAD + COLUMNS as f32 * CELL_W + (COLUMNS as f32 - 1.0) * GAP;
        let h = PAD + TITLE_H + rows * CELL_H + (rows - 1.0) * GAP + PAD;
        let x = ((self.output.0 as f32 - w) / 2.0).round();
        Rect::new(x, self.top as f32 + 12.0, w, h)
    }

    fn cell(&self, index: usize) -> Rect {
        let panel = self.rect();
        Rect::new(
            panel.x + PAD + (index % COLUMNS) as f32 * (CELL_W + GAP),
            panel.y + PAD + TITLE_H + (index / COLUMNS) as f32 * (CELL_H + GAP),
            CELL_W,
            CELL_H,
        )
    }

    /// Zone `zone` of layout `layout` on screen.
    fn zone(&self, layout: usize, zone: usize) -> Rect {
        let cell = self.cell(layout);
        let [x0, y0, x1, y1] = LAYOUTS[layout][zone].1;
        let half = SPLIT / 2.0;
        let left = cell.x + x0 * cell.w + if x0 > 0.0 { half } else { 0.0 };
        let top = cell.y + y0 * cell.h + if y0 > 0.0 { half } else { 0.0 };
        let right = cell.x + x1 * cell.w - if x1 < 1.0 { half } else { 0.0 };
        let bottom = cell.y + y1 * cell.h - if y1 < 1.0 { half } else { 0.0 };
        Rect::new(left, top, right - left, bottom - top)
    }

    pub fn contains(&self, point: Point<f64, Logical>) -> bool {
        self.open && self.rect().contains(point.x as f32, point.y as f32)
    }

    /// The zone under `point`; the last zone of a layout wins, so the small
    /// centred one sits over the whole screen.
    fn zone_at(&self, point: Point<f64, Logical>) -> Option<(usize, usize)> {
        let (x, y) = (point.x as f32, point.y as f32);
        (0..LAYOUTS.len()).find_map(|layout| {
            (0..LAYOUTS[layout].len())
                .rev()
                .find(|zone| self.zone(layout, *zone).contains(x, y))
                .map(|zone| (layout, zone))
        })
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.open {
            return false;
        }
        let hover = self.zone_at(point);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
            return true;
        }
        false
    }

    /// A button went down: taken on the panel. A press elsewhere closes it
    /// (and is taken too, so it does not reach a window).
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.contains(point) {
            self.set_open(false);
            return false;
        }
        self.held = Some(self.zone_at(point));
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// The zone let go on, which closes the panel.
    pub fn release(&mut self, point: Point<f64, Logical>) -> Option<SnapZone> {
        let held = self.held.take()??;
        if self.zone_at(point) != Some(held) {
            return None;
        }
        self.set_open(false);
        Some(LAYOUTS[held.0][held.1].0)
    }

    pub fn tick(&mut self, dt: f64) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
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
        let target = if self.open { 100.0 } else { 0.0 };
        !self.shown.is_settled(target, &OPEN) || (self.dirty && self.visible())
    }

    pub fn canvas_origin(&self) -> (f32, f32) {
        let rect = self.rect();
        (rect.x - MARGIN, rect.y - MARGIN)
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
        let rect = self.rect();
        let (ox, oy) = self.canvas_origin();
        let at = |r: Rect| Rect::new(r.x - ox, r.y - oy, r.w, r.h);
        let mut canvas = Canvas::new(
            (rect.w + 2.0 * MARGIN) as i32,
            (rect.h + 2.0 * MARGIN) as i32,
        );
        let panel = at(rect);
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
        if let Some(font) = font() {
            let title = Rect::new(panel.x + PAD + 2.0, panel.y + PAD - 4.0, panel.w, TITLE_H);
            let words = if pt() {
                "Encaixar a janela"
            } else {
                "Snap the window"
            };
            let label = font.label();
            canvas.text(
                label,
                words,
                title.x as i32,
                kit::baseline_in(label, title),
                ink.text,
                font.coverage,
            );
        }
        for (layout, zones) in LAYOUTS.iter().enumerate() {
            let cell = at(self.cell(layout));
            fill_rounded(&mut canvas, cell, radius::SMALL, with_alpha(ink.text, 0.05));
            let pressed = self.held == Some(self.hover) && self.hover.is_some();
            for zone in 0..zones.len() {
                let rect = at(self.zone(layout, zone));
                let lit = self.hover == Some((layout, zone));
                let fill = if lit {
                    if pressed {
                        mix(ink.accent, ink.surface, 0.2)
                    } else {
                        ink.accent
                    }
                } else {
                    // A zone floating inside another stands out from it.
                    let [x0, y0, x1, y1] = zones[zone].1;
                    let floating = x0 > 0.0 && y0 > 0.0 && x1 < 1.0 && y1 < 1.0;
                    mix(ink.surface, ink.text, if floating { 0.28 } else { 0.14 })
                };
                fill_rounded(&mut canvas, rect, 4.0, fill);
                kit::stroke_rounded(&mut canvas, rect, 4.0, 1.0, with_alpha(ink.outline, 0.9));
            }
        }
        canvas
    }

    /// The panel, dropping in from a little above as it fades in.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.01 {
            return elements;
        }
        let (ox, oy) = self.canvas_origin();
        let location = Point::from((f64::from(ox), f64::from(oy) - (1.0 - shown) * 10.0));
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

    fn layouts() -> Layouts {
        let mut layouts = Layouts::default();
        layouts.set_output(1366, 768, 0);
        layouts.set_open(true);
        layouts
    }

    fn point(rect: Rect) -> Point<f64, Logical> {
        let (x, y) = rect.center();
        Point::from((f64::from(x), f64::from(y)))
    }

    #[test]
    fn a_click_on_a_zone_snaps_there_and_closes() {
        let mut layouts = layouts();
        let right_third = point(layouts.zone(1, 2));
        layouts.pointer_moved(right_third);
        assert!(layouts.press(right_third));
        assert_eq!(layouts.release(right_third), Some(SnapZone::RightThird));
        assert!(!layouts.open);
    }

    #[test]
    fn the_centred_zone_wins_over_the_whole_screen() {
        let layouts = layouts();
        assert_eq!(layouts.zone_at(point(layouts.zone(5, 1))), Some((5, 1)));
        let corner = layouts.zone(5, 0);
        let near_corner = Point::from((f64::from(corner.x + 3.0), f64::from(corner.y + 3.0)));
        assert_eq!(layouts.zone_at(near_corner), Some((5, 0)));
    }

    #[test]
    fn zones_leave_a_split_between_them() {
        let layouts = layouts();
        let (left, right) = (layouts.zone(0, 0), layouts.zone(0, 1));
        assert!((right.x - left.right() - SPLIT).abs() < 0.01);
        let cell = layouts.cell(0);
        assert_eq!(left.x, cell.x);
        assert_eq!(right.right(), cell.right());
    }

    #[test]
    fn a_press_outside_closes_without_snapping() {
        let mut layouts = layouts();
        assert!(!layouts.press(Point::from((5.0, 700.0))));
        assert!(!layouts.open);
    }

    #[test]
    fn it_sits_centred_under_the_bar() {
        let mut layouts = layouts();
        layouts.set_output(1366, 768, 26);
        let rect = layouts.rect();
        assert!((rect.x + rect.w / 2.0 - 683.0).abs() <= 1.0);
        assert_eq!(rect.y, 26.0 + 12.0);
    }

    /// Writes the panel with a zone lit to `$VEYRON_PREVIEW/fluent-layouts.png`.
    #[test]
    #[ignore = "writes a picture; run with VEYRON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let mut pictures = Vec::new();
        for mode in [veyron_core::ThemeMode::Dark, veyron_core::ThemeMode::Light] {
            let theme = veyron_core::ThemeConfig {
                seed: "#0067c0".into(),
                mode,
                ..veyron_core::ThemeConfig::default()
            };
            let ink = Ink::from_palette(Some(&theme.palette()));
            let mut layouts = layouts();
            layouts.hover = Some((2, 0));
            pictures.push(layouts.draw(&ink, None));
        }
        let (pw, ph) = (pictures[0].width, pictures[0].height);
        let (w, h) = (pw, 2 * ph);
        let mut scene = Canvas::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (t, s) = (x as f32 / w as f32, y as f32 / h as f32);
                scene.blend(
                    x,
                    y,
                    [0.10 + 0.35 * t, 0.25 + 0.25 * s, 0.55 - 0.15 * t, 1.0],
                    1.0,
                );
            }
        }
        for (index, picture) in pictures.iter().enumerate() {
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
                        scene.blend(x, index as i32 * ph + y, color, alpha);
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
            std::path::PathBuf::from(dir).join("fluent-layouts.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }
}

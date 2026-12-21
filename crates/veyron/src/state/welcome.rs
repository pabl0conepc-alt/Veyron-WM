//! The welcome screen: shown once, on the first login, and again with
//! `veyronctl welcome`. It offers the built-in rices as pictures (a click
//! applies one at once, so the desktop changes behind the screen) and the
//! handful of shortcuts worth knowing on day one, read from the real
//! bindings.
//!
//! ← → ↑ ↓ choose a look; Enter applies it; Tab reaches the buttons;
//! Escape closes.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veyron_core::{rice, Action, Binding, Palette, Spring, SpringConfig};

use super::keys::{chord_caps, keycaps, SheetKey};
use super::menu::empty_buffer;
use super::orb::{push, upload};
use super::ZoomElement;
use crate::ui::kit::{self, fill_rounded, ButtonKind, Interaction, Rect};
use crate::ui::tokens::{radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

const OPEN: SpringConfig = SpringConfig::QUICK;
const PANEL_W: f32 = 940.0;
const PANEL_H: f32 = 680.0;
const PAD: f32 = 32.0;
/// Where the cards start, below the title and the line under it.
const CARDS_Y: f32 = 112.0;
const THUMB_H: f32 = 120.0;
const NAME_H: f32 = 34.0;
const CARD_GAP: f32 = 14.0;
const SHORTCUT_LINE: f32 = 32.0;
const BUTTON_W: f32 = 168.0;
const BUTTON_H: f32 = 44.0;

/// The shortcuts shown, by the action they run.
const SHORTCUTS: [(&str, &str, &str); 6] = [
    ("launcher", "Abrir os apps", "Open apps"),
    ("terminal", "Terminal", "Terminal"),
    ("close", "Fechar a janela", "Close the window"),
    ("task-view", "Visão de tarefas", "Task view"),
    ("clipboard", "Área de transferência", "Clipboard history"),
    ("keys", "Todos os atalhos", "Every shortcut"),
];

/// What a key or click on the welcome screen asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WelcomeOutput {
    /// Apply this rice (its slug).
    Rice(String),
    /// Open the settings app (the screen has closed).
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Card(usize),
    Settings,
    Start,
}

/// One rice card: its slug, name and picture at card size (premultiplied
/// BGRA), once decoded.
#[derive(Debug)]
struct Card {
    slug: String,
    name: String,
    picture: Option<(u32, u32, Vec<u8>)>,
}

#[derive(Debug)]
pub struct Welcome {
    pub open: bool,
    output: (i32, i32),
    cards: Vec<Card>,
    /// The rice applied now, marked on its card.
    current: Option<String>,
    focus: Focus,
    hover: Option<Focus>,
    /// `(caps, words)` of each shortcut the bindings have.
    shortcuts: Vec<(Vec<String>, &'static str)>,
    shown: Spring,
    last_tick: Option<Instant>,
    ink: Ink,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for Welcome {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            cards: Vec::new(),
            current: None,
            focus: Focus::Card(0),
            hover: None,
            shortcuts: Vec::new(),
            shown: Spring::new(0.0),
            last_tick: None,
            ink: Ink::from_palette(None),
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
        }
    }
}

fn pt() -> bool {
    crate::notify::portuguese()
}

/// The file whose presence means the welcome screen was shown.
fn seen_file() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    state.join("veyron").join("welcomed")
}

/// Whether this is the first login: the welcome screen was never shown.
/// Marks it shown, so it comes once.
pub fn first_login() -> bool {
    let file = seen_file();
    if file.exists() {
        return false;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(error) = std::fs::write(&file, "") {
        tracing::debug!(%error, "welcome: could not note that it was shown");
    }
    true
}

/// The shortcuts worth knowing, as the bindings (and the super tap) have
/// them.
fn shortcuts(bindings: &[Binding], super_tap: Option<&Action>) -> Vec<(Vec<String>, &'static str)> {
    let pt = pt();
    SHORTCUTS
        .iter()
        .filter_map(|(action, words_pt, words_en)| {
            let words = if pt { *words_pt } else { *words_en };
            let caps = if super_tap.is_some_and(|tap| tap.to_string() == *action) {
                vec!["Super".to_string()]
            } else {
                chord_caps(
                    bindings
                        .iter()
                        .find(|binding| binding.action.to_string() == *action)?,
                )
            };
            Some((caps, words))
        })
        .collect()
}

impl Welcome {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width.max(1), height.max(1)) != self.output {
            self.output = (width.max(1), height.max(1));
            for card in &mut self.cards {
                card.picture = None;
            }
            self.dirty = true;
        }
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.ink = Ink::from_palette(Some(palette));
        self.dirty = true;
    }

    pub fn show(&mut self, bindings: &[Binding], super_tap: Option<&Action>) {
        self.cards = rice::list()
            .into_iter()
            .filter(|info| info.builtin)
            .map(|info| Card {
                slug: info.slug,
                name: info.name,
                picture: None,
            })
            .collect();
        self.shortcuts = shortcuts(bindings, super_tap);
        self.current = rice::current();
        self.focus = Focus::Card(
            self.current
                .as_ref()
                .and_then(|current| self.cards.iter().position(|card| card.slug == *current))
                .unwrap_or(0),
        );
        self.open = true;
        self.dirty = true;
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.dirty = true;
        }
    }

    /// The rice is in: mark its card.
    pub fn applied(&mut self, slug: &str) {
        self.current = Some(slug.to_string());
        self.dirty = true;
    }

    fn visible(&self) -> bool {
        self.open || self.shown.position() > 0.5
    }

    fn panel(&self) -> Rect {
        let w = PANEL_W.min(self.output.0 as f32 - 32.0);
        let h = PANEL_H.min(self.output.1 as f32 - 32.0);
        Rect::new(
            ((self.output.0 as f32 - w) / 2.0).round(),
            ((self.output.1 as f32 - h) / 2.0).round(),
            w,
            h,
        )
    }

    /// The cards' size: three to a row, the picture 16:9.
    fn card_size(&self) -> (f32, f32) {
        let panel = self.panel();
        let room = (panel.w - 2.0 * PAD - 2.0 * CARD_GAP) / 3.0;
        let w = room.min(THUMB_H * 16.0 / 9.0).floor();
        (w, (w * 9.0 / 16.0).round() + NAME_H)
    }

    fn card_rect(&self, index: usize) -> Rect {
        let panel = self.panel();
        let (w, h) = self.card_size();
        let row_w = 3.0 * w + 2.0 * CARD_GAP;
        let x0 = panel.x + ((panel.w - row_w) / 2.0).round();
        let (column, row) = ((index % 3) as f32, (index / 3) as f32);
        Rect::new(
            x0 + column * (w + CARD_GAP),
            panel.y + CARDS_Y + row * (h + CARD_GAP),
            w,
            h,
        )
    }

    fn button_rect(&self, which: Focus) -> Rect {
        let panel = self.panel();
        let y = panel.bottom() - PAD - BUTTON_H;
        let start = Rect::new(panel.right() - PAD - BUTTON_W, y, BUTTON_W, BUTTON_H);
        match which {
            Focus::Settings => Rect::new(start.x - 12.0 - BUTTON_W, y, BUTTON_W, BUTTON_H),
            _ => start,
        }
    }

    fn target_at(&self, x: f32, y: f32) -> Option<Focus> {
        (0..self.cards.len())
            .map(Focus::Card)
            .chain([Focus::Settings, Focus::Start])
            .find(|focus| {
                let rect = match focus {
                    Focus::Card(index) => self.card_rect(*index),
                    other => self.button_rect(*other),
                };
                rect.contains(x, y)
            })
    }

    fn activate(&mut self, focus: Focus) -> Option<WelcomeOutput> {
        self.focus = focus;
        self.dirty = true;
        match focus {
            Focus::Card(index) => self
                .cards
                .get(index)
                .map(|card| WelcomeOutput::Rice(card.slug.clone())),
            Focus::Settings => {
                self.close();
                Some(WelcomeOutput::Settings)
            }
            Focus::Start => {
                self.close();
                None
            }
        }
    }

    pub fn key(&mut self, key: SheetKey) -> Option<WelcomeOutput> {
        if !self.open {
            return None;
        }
        let count = self.cards.len().max(1);
        self.dirty = true;
        match key {
            SheetKey::Escape => self.close(),
            SheetKey::Enter => return self.activate(self.focus),
            SheetKey::Tab => {
                self.focus = match self.focus {
                    Focus::Card(_) => Focus::Settings,
                    Focus::Settings => Focus::Start,
                    Focus::Start => Focus::Card(0),
                };
            }
            SheetKey::Left | SheetKey::Right | SheetKey::Up | SheetKey::Down => {
                let step: isize = match key {
                    SheetKey::Left => -1,
                    SheetKey::Right => 1,
                    SheetKey::Up => -3,
                    _ => 3,
                };
                self.focus = match self.focus {
                    Focus::Card(index) => {
                        let next = index as isize + step;
                        Focus::Card(if (0..count as isize).contains(&next) {
                            next as usize
                        } else {
                            index
                        })
                    }
                    Focus::Settings if step == 1 => Focus::Start,
                    Focus::Start if step == -1 => Focus::Settings,
                    Focus::Settings | Focus::Start if step < 0 => Focus::Card(count - 1),
                    other => other,
                };
            }
            _ => {}
        }
        None
    }

    /// A button went down while open: always taken.
    pub fn press(&mut self, point: Point<f64, Logical>) -> Option<Option<WelcomeOutput>> {
        if !self.open {
            return None;
        }
        let target = self.target_at(point.x as f32, point.y as f32);
        Some(target.and_then(|focus| self.activate(focus)))
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) {
        if !self.open {
            return;
        }
        let hover = self.target_at(point.x as f32, point.y as f32);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let dt = self
            .last_tick
            .replace(now)
            .map_or(0.0, |last| now.duration_since(last).as_secs_f64().min(0.05));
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

    pub fn next_wake(&self) -> Option<Duration> {
        let target = if self.open { 100.0 } else { 0.0 };
        let moving = !self.shown.is_settled(target, &OPEN) || (self.dirty && self.visible());
        moving.then_some(Duration::from_millis(16))
    }

    pub fn prepare(&mut self) -> bool {
        if !self.visible() || !self.dirty {
            return false;
        }
        self.dirty = false;
        self.decode_pictures();
        let canvas = self.draw();
        upload(&mut self.buffer, &mut self.drawn, &canvas);
        true
    }

    /// Decode the card pictures at card size, once per size.
    fn decode_pictures(&mut self) {
        let (w, h) = self.card_size();
        let (w, h) = (w as u32, (h - NAME_H) as u32);
        for card in &mut self.cards {
            if card
                .picture
                .as_ref()
                .is_some_and(|(pw, ph, _)| (*pw, *ph) == (w, h))
            {
                continue;
            }
            card.picture = rice::builtin_picture(&card.slug)
                .and_then(|bytes| image::load_from_memory(bytes).ok())
                .map(|picture| {
                    let rgba = image::imageops::resize(
                        &picture.to_rgba8(),
                        w,
                        h,
                        image::imageops::FilterType::Triangle,
                    );
                    let bgra = rgba
                        .pixels()
                        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
                        .collect();
                    (w, h, bgra)
                });
        }
    }

    fn interaction(&self, focus: Focus) -> Interaction {
        Interaction {
            hover: self.hover == Some(focus),
            focused: self.focus == focus,
            ..Interaction::default()
        }
    }

    fn draw(&self) -> Canvas {
        let ink = &self.ink;
        let mut canvas = Canvas::new(self.output.0, self.output.1);
        for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
            *pixel = [0, 0, 0, 110];
        }
        let panel = self.panel();
        kit::shadow(&mut canvas, panel, radius::LARGE, Elevation::Overlay, ink);
        fill_rounded(
            &mut canvas,
            panel,
            radius::LARGE,
            with_alpha(ink.surface, 0.98),
        );
        kit::stroke_rounded(
            &mut canvas,
            panel,
            radius::LARGE,
            1.0,
            with_alpha(ink.outline, 0.8),
        );
        let Some(font) = font() else {
            return canvas;
        };
        let label = font.label();
        let display = font.display();
        let pt = pt();

        let title = Rect::new(panel.x + PAD, panel.y + PAD - 6.0, panel.w, 34.0);
        canvas.text(
            display,
            if pt {
                "Bem-vindo ao Veyron"
            } else {
                "Welcome to Veyron"
            },
            title.x as i32,
            kit::baseline_in(display, title),
            ink.text,
            font.coverage,
        );
        let line = Rect::new(panel.x + PAD, title.bottom() + 4.0, panel.w, 24.0);
        canvas.text(
            label,
            if pt {
                "Escolha um visual: um clique aplica na hora. Dá para trocar depois em Configurações → Temas."
            } else {
                "Pick a look: one click applies it. Change it later in Settings → Themes."
            },
            line.x as i32,
            kit::baseline_in(label, line),
            ink.muted,
            font.coverage,
        );

        // The rices.
        for (index, card) in self.cards.iter().enumerate() {
            let rect = self.card_rect(index);
            let focus = Focus::Card(index);
            let chosen = self.current.as_deref() == Some(card.slug.as_str());
            let hovered = self.hover == Some(focus);
            let fill = if hovered { ink.hover } else { ink.raised };
            fill_rounded(&mut canvas, rect, radius::MEDIUM, fill);
            let thumb = Rect::new(rect.x, rect.y, rect.w, rect.h - NAME_H);
            if let Some((w, h, pixels)) = &card.picture {
                blit_rounded(&mut canvas, thumb, *w, *h, pixels, radius::MEDIUM);
            }
            let name_rect = Rect::new(rect.x + 12.0, thumb.bottom(), rect.w - 24.0, NAME_H);
            let name = ellipsize(label, &card.name, (name_rect.w - 28.0) as i32);
            canvas.text(
                label,
                &name,
                name_rect.x as i32,
                kit::baseline_in(label, name_rect),
                ink.text,
                font.coverage,
            );
            if chosen {
                // A check in a disc: the look in use.
                let (cx, cy) = (name_rect.right() - 8.0, name_rect.y + NAME_H / 2.0);
                canvas.disc(cx, cy, 9.0, ink.accent);
                check(&mut canvas, cx, cy, ink.on_accent);
            }
            if self.focus != focus && !chosen {
                kit::stroke_rounded(
                    &mut canvas,
                    rect,
                    radius::MEDIUM,
                    1.0,
                    with_alpha(ink.outline, 0.8),
                );
            }
            if self.focus == focus || chosen {
                let width = if self.focus == focus { 2.5 } else { 1.5 };
                kit::stroke_rounded(&mut canvas, rect, radius::MEDIUM, width, ink.accent);
            }
        }

        // The shortcuts, two columns.
        let last_card = self.card_rect(self.cards.len().saturating_sub(1));
        let heading = Rect::new(panel.x + PAD, last_card.bottom() + 18.0, panel.w, 24.0);
        canvas.text(
            label,
            if pt {
                "Atalhos para o primeiro dia"
            } else {
                "Shortcuts for day one"
            },
            heading.x as i32,
            kit::baseline_in(label, heading),
            ink.accent,
            font.coverage,
        );
        let column_w = (panel.w - 2.0 * PAD) / 2.0;
        let rows = self.shortcuts.len().div_ceil(2);
        for (index, (caps, words)) in self.shortcuts.iter().enumerate() {
            let (column, row) = ((index / rows) as f32, (index % rows) as f32);
            let x = panel.x + PAD + column * column_w;
            let cy = heading.bottom() + 4.0 + row * SHORTCUT_LINE + SHORTCUT_LINE / 2.0;
            let end = keycaps(&mut canvas, font, caps, x, cy, ink);
            let words_x = (x + 150.0).max(end + 12.0);
            let words_rect = Rect::new(words_x, cy - SHORTCUT_LINE / 2.0, 1.0, SHORTCUT_LINE);
            canvas.text(
                label,
                words,
                words_x as i32,
                kit::baseline_in(label, words_rect),
                ink.text,
                font.coverage,
            );
        }

        // The way out, and a note on how to come back.
        let settings = self.button_rect(Focus::Settings);
        kit::button(
            &mut canvas,
            font,
            settings,
            if pt { "Configurações" } else { "Settings" },
            ButtonKind::Subtle,
            self.interaction(Focus::Settings),
            ink,
        );
        if self.hover != Some(Focus::Settings) {
            kit::stroke_rounded(
                &mut canvas,
                settings,
                radius::MEDIUM,
                1.0,
                with_alpha(ink.outline, 0.9),
            );
        }
        kit::button(
            &mut canvas,
            font,
            self.button_rect(Focus::Start),
            if pt { "Começar" } else { "Start" },
            ButtonKind::Primary,
            self.interaction(Focus::Start),
            ink,
        );
        let note = Rect::new(panel.x + PAD, settings.y, 1.0, BUTTON_H);
        canvas.text(
            label,
            if pt {
                "Para ver de novo: veyronctl welcome"
            } else {
                "To see it again: veyronctl welcome"
            },
            note.x as i32,
            kit::baseline_in(label, note),
            ink.muted,
            font.coverage,
        );
        canvas
    }

    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.01 {
            return elements;
        }
        let location = Point::from((0.0, 0.0));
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

/// Copy an opaque BGRA picture into `rect`, its top corners rounded.
fn blit_rounded(canvas: &mut Canvas, rect: Rect, w: u32, h: u32, pixels: &[u8], corner: f32) {
    let (x0, y0) = (rect.x.round() as i32, rect.y.round() as i32);
    for py in 0..h as i32 {
        for px in 0..w as i32 {
            let (x, y) = (x0 + px, y0 + py);
            if x < 0 || y < 0 || x >= canvas.width || y >= canvas.height {
                continue;
            }
            // Only the top corners are round: the name sits under it.
            let distance = rounded_rect(
                px as f32 + 0.5,
                py as f32 + 0.5,
                0.0,
                0.0,
                w as f32,
                h as f32 + corner,
                corner,
            );
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let at = ((py as u32 * w + px as u32) * 4) as usize;
            let color = [
                f32::from(pixels[at + 2]) / 255.0,
                f32::from(pixels[at + 1]) / 255.0,
                f32::from(pixels[at]) / 255.0,
                1.0,
            ];
            canvas.blend(x, y, color, coverage);
        }
    }
}

/// A check mark centred on `(cx, cy)`.
fn check(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    // Two strokes, drawn as runs of small discs.
    let strokes = [
        ((cx - 4.5, cy + 0.2), (cx - 1.4, cy + 3.3)),
        ((cx - 1.4, cy + 3.3), (cx + 4.6, cy - 3.2)),
    ];
    for ((ax, ay), (bx, by)) in strokes {
        for step in 0..=12 {
            let t = step as f32 / 12.0;
            canvas.disc(ax + (bx - ax) * t, ay + (by - ay) * t, 1.1, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn welcome() -> Welcome {
        let mut welcome = Welcome::default();
        welcome.set_output(1366, 768);
        let config = veyron_core::Config::default();
        welcome.show(
            &config.bindings,
            config.behavior.super_tap_action().as_ref(),
        );
        welcome
    }

    #[test]
    fn it_offers_every_built_in_rice_and_the_shortcuts_of_the_bindings() {
        let welcome = welcome();
        assert_eq!(welcome.cards.len(), rice::BUILTIN.len());
        let words: Vec<&str> = welcome.shortcuts.iter().map(|(_, words)| *words).collect();
        assert_eq!(words.len(), SHORTCUTS.len(), "{words:?}");
        // The launcher is the lone super tap by default.
        assert_eq!(welcome.shortcuts[0].0, ["Super"]);
    }

    #[test]
    fn a_click_on_a_card_asks_for_its_rice_and_start_closes() {
        let mut welcome = welcome();
        let (x, y) = welcome.card_rect(2).center();
        let picked = welcome.press(Point::from((f64::from(x), f64::from(y))));
        assert_eq!(
            picked,
            Some(Some(WelcomeOutput::Rice(welcome.cards[2].slug.clone())))
        );
        assert!(welcome.open, "it stays open to try another");
        let (x, y) = welcome.button_rect(Focus::Start).center();
        assert_eq!(
            welcome.press(Point::from((f64::from(x), f64::from(y)))),
            Some(None)
        );
        assert!(!welcome.open);
    }

    #[test]
    fn arrows_move_between_cards_and_tab_reaches_the_buttons() {
        let mut welcome = welcome();
        welcome.focus = Focus::Card(0);
        welcome.key(SheetKey::Right);
        welcome.key(SheetKey::Down);
        assert_eq!(welcome.focus, Focus::Card(4));
        welcome.key(SheetKey::Down);
        assert_eq!(welcome.focus, Focus::Card(4), "no row below");
        welcome.key(SheetKey::Tab);
        welcome.key(SheetKey::Tab);
        assert_eq!(welcome.focus, Focus::Start);
        assert_eq!(welcome.key(SheetKey::Enter), None);
        assert!(!welcome.open);
    }

    #[test]
    fn everything_fits_in_a_small_laptop_screen() {
        let welcome = welcome();
        let panel = welcome.panel();
        let last = welcome.card_rect(5);
        let rows = welcome.shortcuts.len().div_ceil(2) as f32;
        let shortcuts_end = last.bottom() + 18.0 + 24.0 + 4.0 + rows * SHORTCUT_LINE;
        assert!(shortcuts_end + 20.0 < welcome.button_rect(Focus::Start).y);
        assert!(panel.bottom() <= 768.0);
    }

    /// Writes the screen to `$VEYRON_PREVIEW/welcome-dark.png` and
    /// `welcome-light.png`.
    #[test]
    #[ignore = "writes a picture; run with VEYRON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        for (name, mode) in [
            ("dark", veyron_core::ThemeMode::Dark),
            ("light", veyron_core::ThemeMode::Light),
        ] {
            let theme = veyron_core::ThemeConfig {
                seed: "#7c5cff".into(),
                mode,
                ..veyron_core::ThemeConfig::default()
            };
            let mut welcome = welcome();
            welcome.restyle(&theme.palette());
            welcome.current = Some("glass-dia".into());
            welcome.focus = Focus::Card(2);
            welcome.hover = Some(Focus::Card(4));
            welcome.decode_pictures();
            let canvas = welcome.draw();
            let rgba: Vec<u8> = canvas
                .pixels
                .chunks(4)
                .flat_map(|pixel| {
                    let alpha = f32::from(pixel[3]) / 255.0;
                    let under = 70.0 * (1.0 - alpha);
                    [
                        (f32::from(pixel[2]) + under) as u8,
                        (f32::from(pixel[1]) + under) as u8,
                        (f32::from(pixel[0]) + under) as u8,
                        255,
                    ]
                })
                .collect();
            image::save_buffer(
                std::path::PathBuf::from(&dir).join(format!("welcome-{name}.png")),
                &rgba,
                canvas.width as u32,
                canvas.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        }
    }
}

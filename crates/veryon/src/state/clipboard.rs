//! The clipboard history (super+v): the last texts copied in any app, kept
//! in memory only (never written to disk) and dropped when Veryon exits.
//! Picking one makes it the clipboard again, ready for ctrl+v. Copies a
//! password manager marks as secret are not kept.
//!
//! Typing searches; ↑ ↓ choose; Enter or a click copies and closes; Delete
//! forgets the chosen one, shift+Delete all of them; Escape clears the
//! search, then closes.

use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veryon_core::{Palette, Spring, SpringConfig};

use super::glass::launchpad::fold;
use super::keys::SheetKey;
use super::menu::empty_buffer;
use super::orb::{push, upload};
use super::ZoomElement;
use crate::ui::kit::{self, fill_rounded, Rect};
use crate::ui::tokens::{mix, radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, Canvas};

const OPEN: SpringConfig = SpringConfig::QUICK;
/// How many copies are kept.
const KEEP: usize = 50;
/// The most of one copy that is read (longer ones are cut).
const LIMIT: usize = 256 * 1024;
const PANEL_W: f32 = 600.0;
const PAD: f32 = 20.0;
const HEADER_H: f32 = 116.0;
const FOOTER_H: f32 = 34.0;
const ITEM_H: f32 = 60.0;
const ITEM_GAP: f32 = 6.0;
const SHOWN_ITEMS: usize = 6;

/// Text types clients offer, best first.
pub const TEXT_TYPES: [&str; 4] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
];

/// Whether a copy offered as `mime_types` is text worth keeping: not one a
/// password manager marks as secret.
pub fn worth_keeping(mime_types: &[String]) -> bool {
    let secret = mime_types
        .iter()
        .any(|mime| mime == "x-kde-passwordManagerHint" || mime.contains("x-secret"));
    !secret
        && mime_types
            .iter()
            .any(|mime| TEXT_TYPES.contains(&mime.as_str()))
}

#[derive(Debug)]
pub struct ClipboardHistory {
    pub open: bool,
    output: (i32, i32),
    /// Newest first.
    items: Vec<Arc<str>>,
    /// Texts read by the reading threads, not yet in `items`.
    arrived: Arc<Mutex<Vec<String>>>,
    query: String,
    /// Index into the matching items.
    selected: usize,
    /// Matching items scrolled past.
    scroll: usize,
    shown: Spring,
    last_tick: Option<Instant>,
    ink: Ink,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for ClipboardHistory {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            items: Vec::new(),
            arrived: Arc::default(),
            query: String::new(),
            selected: 0,
            scroll: 0,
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

impl ClipboardHistory {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width.max(1), height.max(1)) != self.output {
            self.output = (width.max(1), height.max(1));
            self.dirty = true;
        }
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.ink = Ink::from_palette(Some(palette));
        self.dirty = true;
    }

    /// Read a copy from `reader` (the other end is the app's) on a thread,
    /// for at most a second; it joins the history on the next tick.
    pub fn read(&self, reader: OwnedFd) {
        use smithay::reexports::rustix::fs::{fcntl_setfl, OFlags};
        use std::io::Read;
        if fcntl_setfl(&reader, OFlags::NONBLOCK).is_err() {
            return;
        }
        let arrived = self.arrived.clone();
        let spawned = std::thread::Builder::new()
            .name("veryon-clipboard".into())
            .spawn(move || {
                let mut file = std::fs::File::from(reader);
                let deadline = Instant::now() + Duration::from_secs(1);
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 8192];
                while bytes.len() < LIMIT && Instant::now() < deadline {
                    match file.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return,
                    }
                }
                bytes.truncate(LIMIT);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if !text.trim().is_empty() {
                    if let Ok(mut arrived) = arrived.lock() {
                        arrived.push(text);
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "clipboard history: no thread to read the copy");
        }
    }

    /// Put `text` first, once.
    fn remember(&mut self, text: Arc<str>) {
        self.items.retain(|item| **item != *text);
        self.items.insert(0, text);
        self.items.truncate(KEEP);
        self.dirty = true;
    }

    pub fn open_or_close(&mut self) {
        self.open = !self.open;
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.dirty = true;
    }

    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.dirty = true;
        }
    }

    fn visible(&self) -> bool {
        self.open || self.shown.position() > 0.5
    }

    /// Indices of the items matching the search.
    fn matching(&self) -> Vec<usize> {
        let words: Vec<String> = fold(&self.query)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        (0..self.items.len())
            .filter(|index| {
                let text = fold(&self.items[*index]);
                words.iter().all(|word| text.contains(word.as_str()))
            })
            .collect()
    }

    fn panel(&self) -> Rect {
        let rows = SHOWN_ITEMS as f32;
        let h = HEADER_H + rows * ITEM_H + (rows - 1.0) * ITEM_GAP + FOOTER_H + PAD;
        let h = h.min(self.output.1 as f32 - 40.0);
        let w = PANEL_W.min(self.output.0 as f32 - 40.0);
        Rect::new(
            ((self.output.0 as f32 - w) / 2.0).round(),
            ((self.output.1 as f32 - h) / 2.0).round(),
            w,
            h,
        )
    }

    fn item_rect(&self, slot: usize) -> Rect {
        let panel = self.panel();
        Rect::new(
            panel.x + PAD,
            panel.y + HEADER_H + slot as f32 * (ITEM_H + ITEM_GAP),
            panel.w - 2.0 * PAD,
            ITEM_H,
        )
    }

    fn shown_items(&self) -> usize {
        let panel = self.panel();
        let room = panel.h - HEADER_H - FOOTER_H - PAD;
        (((room + ITEM_GAP) / (ITEM_H + ITEM_GAP)).floor() as usize).max(1)
    }

    fn keep_selected_in_view(&mut self) {
        let shown = self.shown_items();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + shown {
            self.scroll = self.selected + 1 - shown;
        }
    }

    /// A key while open: the text to copy, when one was picked.
    pub fn key(&mut self, key: SheetKey) -> Option<Arc<str>> {
        if !self.open {
            return None;
        }
        let matching = self.matching();
        self.dirty = true;
        match key {
            SheetKey::Escape => {
                if self.query.is_empty() {
                    self.close();
                } else {
                    self.query.clear();
                    self.selected = 0;
                    self.scroll = 0;
                }
            }
            SheetKey::Enter => {
                let text = matching
                    .get(self.selected)
                    .map(|index| self.items[*index].clone());
                if let Some(text) = &text {
                    self.remember(text.clone());
                    self.close();
                }
                return text;
            }
            SheetKey::Backspace => {
                self.query.pop();
                self.selected = 0;
                self.scroll = 0;
            }
            SheetKey::Up => self.selected = self.selected.saturating_sub(1),
            SheetKey::Down => {
                self.selected = (self.selected + 1).min(matching.len().saturating_sub(1));
            }
            SheetKey::PageUp => self.selected = self.selected.saturating_sub(self.shown_items()),
            SheetKey::PageDown => {
                self.selected =
                    (self.selected + self.shown_items()).min(matching.len().saturating_sub(1));
            }
            SheetKey::Delete => {
                if let Some(index) = matching.get(self.selected) {
                    self.items.remove(*index);
                    let left = matching.len() - 1;
                    self.selected = self.selected.min(left.saturating_sub(1));
                }
            }
            SheetKey::DeleteAll => {
                self.items.clear();
                self.selected = 0;
                self.scroll = 0;
            }
            SheetKey::Left | SheetKey::Right | SheetKey::Tab => {}
            SheetKey::Char(c) => {
                if self.query.chars().count() < 40 {
                    self.query.push(c);
                    self.selected = 0;
                    self.scroll = 0;
                }
            }
        }
        self.keep_selected_in_view();
        None
    }

    /// A button went down while open: always taken. On an item it is the
    /// text to copy; outside the panel it closes.
    pub fn press(&mut self, point: Point<f64, Logical>) -> Option<Option<Arc<str>>> {
        if !self.open {
            return None;
        }
        let (x, y) = (point.x as f32, point.y as f32);
        if !self.panel().contains(x, y) {
            self.close();
            return Some(None);
        }
        let matching = self.matching();
        for slot in 0..self.shown_items() {
            let Some(index) = matching.get(self.scroll + slot) else {
                break;
            };
            if self.item_rect(slot).contains(x, y) {
                let text = self.items[*index].clone();
                self.remember(text.clone());
                self.close();
                return Some(Some(text));
            }
        }
        Some(None)
    }

    /// The pointer moved over the open panel: the item under it is chosen.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) {
        if !self.open {
            return;
        }
        let (x, y) = (point.x as f32, point.y as f32);
        let count = self.matching().len();
        for slot in 0..self.shown_items() {
            let index = self.scroll + slot;
            if index < count && self.item_rect(slot).contains(x, y) && self.selected != index {
                self.selected = index;
                self.dirty = true;
            }
        }
    }

    /// The wheel over the open panel: one notch, one item.
    pub fn wheel(&mut self, down: bool) {
        if self.open {
            self.key(if down { SheetKey::Down } else { SheetKey::Up });
        }
    }

    /// Take what the threads read, and step the fade; true when the
    /// picture changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let arrived: Vec<String> = self
            .arrived
            .lock()
            .map(|mut arrived| std::mem::take(&mut *arrived))
            .unwrap_or_default();
        for text in arrived {
            self.remember(Arc::from(text));
        }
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
        let canvas = self.draw();
        upload(&mut self.buffer, &mut self.drawn, &canvas);
        true
    }

    fn draw(&self) -> Canvas {
        let ink = &self.ink;
        let mut canvas = Canvas::new(self.output.0, self.output.1);
        for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
            *pixel = [0, 0, 0, 90];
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
        let body = &font.faces[0];
        let pt = pt();
        let title = Rect::new(panel.x + PAD, panel.y + PAD - 4.0, panel.w, 34.0);
        let heading = if pt {
            "Área de transferência"
        } else {
            "Clipboard"
        };
        let title_face = font.display();
        canvas.text(
            title_face,
            heading,
            title.x as i32,
            kit::baseline_in(title_face, title),
            ink.text,
            font.coverage,
        );
        let search = Rect::new(
            panel.x + PAD,
            title.bottom() + 12.0,
            panel.w - 2.0 * PAD,
            36.0,
        );
        kit::search_field(
            &mut canvas,
            font,
            search,
            &self.query,
            if pt {
                "Buscar no que foi copiado"
            } else {
                "Search what was copied"
            },
            true,
            true,
            ink,
        );
        let matching = self.matching();
        if matching.is_empty() {
            let words = match (self.items.is_empty(), pt) {
                (true, true) => "Nada copiado ainda: copie um texto (ctrl+c) e ele aparece aqui.",
                (true, false) => "Nothing copied yet: copy some text (ctrl+c) and it shows here.",
                (false, true) => "Nada com essas palavras.",
                (false, false) => "Nothing with those words.",
            };
            let line = Rect::new(panel.x, panel.y + HEADER_H + 30.0, panel.w, 30.0);
            kit::text_centered(&mut canvas, font, label, words, line, ink.muted);
        }
        for slot in 0..self.shown_items() {
            let index = self.scroll + slot;
            let Some(item) = matching.get(index).map(|at| &self.items[*at]) else {
                break;
            };
            let rect = self.item_rect(slot);
            let chosen = index == self.selected;
            let fill = if chosen {
                mix(ink.raised, ink.accent, 0.16)
            } else {
                ink.raised
            };
            fill_rounded(&mut canvas, rect, radius::MEDIUM, fill);
            if chosen {
                kit::stroke_rounded(&mut canvas, rect, radius::MEDIUM, 1.5, ink.accent);
            }
            // Two lines of the copy: the first in full colour.
            let mut lines = item
                .lines()
                .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|line| !line.is_empty());
            let width = (rect.w - 28.0) as i32;
            let first = lines.next().unwrap_or_default();
            let rest: Vec<String> = lines.collect();
            let second = if rest.is_empty() {
                let chars = item.chars().count();
                if pt {
                    format!("{chars} caracteres")
                } else {
                    format!("{chars} characters")
                }
            } else if rest.len() == 1 {
                rest[0].clone()
            } else {
                let more = rest.len() - 1;
                let word = match (pt, more) {
                    (true, 1) => "linha",
                    (true, _) => "linhas",
                    (false, 1) => "line",
                    (false, _) => "lines",
                };
                format!("{}  · +{more} {word}", rest[0])
            };
            let top = Rect::new(rect.x + 14.0, rect.y + 8.0, rect.w, 22.0);
            canvas.text(
                label,
                &ellipsize(label, &first, width),
                top.x as i32,
                kit::baseline_in(label, top),
                ink.text,
                font.coverage,
            );
            let bottom = Rect::new(rect.x + 14.0, rect.y + 30.0, rect.w, 22.0);
            canvas.text(
                body,
                &ellipsize(body, &second, width),
                bottom.x as i32,
                kit::baseline_in(body, bottom),
                ink.muted,
                font.coverage,
            );
        }
        let footer = Rect::new(panel.x, panel.bottom() - FOOTER_H - 4.0, panel.w, FOOTER_H);
        let hint = if pt {
            "Enter copia  ·  Del apaga  ·  Shift+Del apaga tudo  ·  Esc fecha"
        } else {
            "Enter copies  ·  Del forgets  ·  Shift+Del forgets all  ·  Esc closes"
        };
        kit::text_centered(&mut canvas, font, label, hint, footer, ink.muted);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn history(texts: &[&str]) -> ClipboardHistory {
        let mut history = ClipboardHistory::default();
        history.set_output(1366, 768);
        for text in texts {
            history.remember(Arc::from(*text));
        }
        history
    }

    #[test]
    fn a_copy_comes_first_once_and_the_oldest_go() {
        let mut history = history(&["a", "b", "a"]);
        assert_eq!(history.items, [Arc::from("a"), Arc::from("b")]);
        for n in 0..60 {
            history.remember(Arc::from(n.to_string()));
        }
        assert_eq!(history.items.len(), KEEP);
        assert_eq!(&*history.items[0], "59");
    }

    #[test]
    fn secrets_and_pictures_are_not_kept() {
        let text = vec!["text/plain;charset=utf-8".to_string()];
        assert!(worth_keeping(&text));
        let mut secret = text.clone();
        secret.push("x-kde-passwordManagerHint".to_string());
        assert!(!worth_keeping(&secret));
        assert!(!worth_keeping(&["image/png".to_string()]));
    }

    #[test]
    fn searching_choosing_and_copying() {
        let mut history = history(&["ssh pablo@casa", "pão de queijo", "cargo build"]);
        history.open_or_close();
        for c in "pao".chars() {
            history.key(SheetKey::Char(c));
        }
        assert_eq!(history.matching().len(), 1, "accents do not matter");
        let copied = history.key(SheetKey::Enter).expect("copied");
        assert_eq!(&*copied, "pão de queijo");
        assert!(!history.open);
        assert_eq!(&*history.items[0], "pão de queijo", "the pick comes first");
    }

    #[test]
    fn delete_forgets_the_chosen_one_and_shift_delete_all() {
        let mut history = history(&["one", "two", "three"]);
        history.open_or_close();
        history.key(SheetKey::Down);
        history.key(SheetKey::Delete);
        assert_eq!(history.items, [Arc::from("three"), Arc::from("one")]);
        history.key(SheetKey::DeleteAll);
        assert!(history.items.is_empty());
        assert!(history.key(SheetKey::Enter).is_none());
    }

    #[test]
    fn a_click_on_an_item_copies_it_and_outside_closes() {
        let mut history = history(&["one", "two"]);
        history.open_or_close();
        let (x, y) = history.item_rect(1).center();
        let copied = history.press(Point::from((f64::from(x), f64::from(y))));
        assert_eq!(copied, Some(Some(Arc::from("one"))));
        history.open_or_close();
        assert_eq!(history.press(Point::from((2.0, 2.0))), Some(None));
        assert!(!history.open);
    }

    /// Writes the panel to `$VERYON_PREVIEW/clipboard-dark.png` and
    /// `clipboard-light.png`.
    #[test]
    #[ignore = "writes a picture; run with VERYON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VERYON_PREVIEW") else {
            return;
        };
        for (name, mode) in [
            ("dark", veryon_core::ThemeMode::Dark),
            ("light", veryon_core::ThemeMode::Light),
        ] {
            let theme = veryon_core::ThemeConfig {
                seed: "#7c5cff".into(),
                mode,
                ..veryon_core::ThemeConfig::default()
            };
            let mut history = history(&[
                "fn main() {\n    println!(\"olá\");\n}\n",
                "https://github.com/pablo/Veryon-WM/pull/34",
                "Reunião amanhã às 14h com o pessoal do projeto, levar o notebook",
                "SUDO_ASKPASS=/usr/bin/ksshaskpass sudo -A pacman -Syu",
                "pão de queijo",
            ]);
            history.restyle(&theme.palette());
            history.open_or_close();
            history.key(SheetKey::Down);
            let canvas = history.draw();
            let rgba: Vec<u8> = canvas
                .pixels
                .chunks(4)
                .flat_map(|pixel| {
                    let alpha = f32::from(pixel[3]) / 255.0;
                    let under = 90.0 * (1.0 - alpha);
                    [
                        (f32::from(pixel[2]) + under) as u8,
                        (f32::from(pixel[1]) + under) as u8,
                        (f32::from(pixel[0]) + under) as u8,
                        255,
                    ]
                })
                .collect();
            image::save_buffer(
                std::path::PathBuf::from(&dir).join(format!("clipboard-{name}.png")),
                &rgba,
                canvas.width as u32,
                canvas.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        }
    }
}

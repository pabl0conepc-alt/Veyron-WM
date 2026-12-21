//! The shortcut sheet (super+slash): every binding of the configuration in
//! use, in plain words, grouped, with a search. Bindings that do the same
//! thing in four directions or on numbered workspaces share one line
//! (`Super ←→↑↓  Focar a janela`, `Super 1–5  Ir para o workspace 1–5`).
//! Typing filters by what a shortcut does or by its keys; the arrows, Page
//! Up/Down and the wheel scroll; Escape or a click outside closes it.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veryon_core::{describe, Binding, Palette, Spring, SpringConfig};

use super::glass::launchpad::fold;
use super::menu::empty_buffer;
use super::orb::{push, upload};
use super::ZoomElement;
use crate::ui::kit::{self, fill_rounded, Rect};
use crate::ui::tokens::{radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, Canvas};

const OPEN: SpringConfig = SpringConfig::QUICK;
/// Room around the panel on screen.
const SCREEN_MARGIN: f32 = 40.0;
const PAD: f32 = 28.0;
/// Title, hint and search field.
const HEADER_H: f32 = 76.0;
/// Every line of the list (a group's name or a shortcut) is this tall, so
/// scrolling moves whole lines.
const LINE: f32 = 32.0;
const CAP_H: f32 = 24.0;
const CAP_PAD: f32 = 8.0;
const CAP_GAP: f32 = 4.0;
const COLUMN_GAP: f32 = 32.0;
const SEARCH_W: f32 = 300.0;

/// A key the open sheet takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetKey {
    Escape,
    Enter,
    Backspace,
    Up,
    Down,
    PageUp,
    PageDown,
    Left,
    Right,
    Tab,
    Delete,
    /// shift+Delete.
    DeleteAll,
    Char(char),
}

/// The groups, in the order they are shown.
const GROUPS: [(&str, &str); 5] = [
    ("Windows", "Janelas"),
    ("Workspaces and screens", "Workspaces e telas"),
    ("Layout and view", "Layout e visão"),
    ("Veryon", "Veryon"),
    ("Apps and system", "Apps e sistema"),
];

fn group_of(verb: &str) -> usize {
    match verb {
        "focus" | "move" | "close" | "toggle-fullscreen" | "fullscreen" | "toggle-floating"
        | "floating" | "maximize" | "toggle-maximize" | "minimize" | "minimise" | "center"
        | "center-column" | "center-floating" | "centerwindow" | "snap" | "pin" | "toggle-pin"
        | "sticky" | "group" | "toggle-group" | "group-next" | "group-prev" | "pip"
        | "toggle-pip" | "resize" | "move-floating" | "opacity" | "focus-cycle" | "cycle"
        | "focus-previous" | "focus-last" | "column-width" | "mark" | "focus-mark" => 0,
        "workspace" | "move-to-workspace" | "move-workspace" | "output" | "move-output"
        | "workspace-output" | "special" | "scratchpad" | "toggle-scratchpad" => 1,
        "layout" | "set-layout" | "layout-next" | "gaps" | "zoom" | "infinite" | "canvas"
        | "canvas-pan" | "profile" | "overview" | "orbit-focus" | "orbit-mode" => 2,
        "spawn" | "exec" | "terminal" | "volume" | "reload" | "quit" | "notify" | "launch" => 4,
        _ => 3,
    }
}

/// One line of the sheet.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    keys: Vec<String>,
    about: String,
    group: usize,
    /// Folded words and keys, for the search.
    search: String,
}

/// What a line of a column holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Line {
    Group(usize),
    Row(usize),
}

fn key_label(key: &str) -> String {
    match key {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "return" | "enter" => "Enter".into(),
        "space" => if pt() { "Espaço" } else { "Space" }.into(),
        "tab" => "Tab".into(),
        "escape" => "Esc".into(),
        "backspace" => "⌫".into(),
        "slash" => "/".into(),
        "minus" => "-".into(),
        "equal" => "=".into(),
        "plus" => "+".into(),
        "comma" => ",".into(),
        "period" => ".".into(),
        "bracketleft" => "[".into(),
        "bracketright" => "]".into(),
        "print" => "Print".into(),
        "wheel_up" => if pt() { "Roda ↑" } else { "Wheel ↑" }.into(),
        "wheel_down" => if pt() { "Roda ↓" } else { "Wheel ↓" }.into(),
        "xf86audioraisevolume" => "Vol +".into(),
        "xf86audiolowervolume" => "Vol −".into(),
        "xf86audiomute" => if pt() { "Mudo" } else { "Mute" }.into(),
        other if other.chars().count() == 1 => other.to_uppercase(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

fn modifier_labels(binding: &Binding) -> Vec<String> {
    let modifiers = &binding.modifiers;
    [
        (modifiers.logo, "Super"),
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .map(|(_, name)| name.to_string())
    .collect()
}

fn pt() -> bool {
    crate::notify::portuguese()
}

/// The keys of `binding` as keycap labels: `Super`, `Shift`, `←`.
#[cfg(feature = "rice")]
pub(super) fn chord_caps(binding: &Binding) -> Vec<String> {
    let mut caps = modifier_labels(binding);
    caps.push(key_label(&binding.key));
    caps
}

/// Draw `keys` as keycaps from `x`, centred on `cy`; where the last ends.
pub(super) fn keycaps(
    canvas: &mut Canvas,
    font: &crate::ui::Font,
    keys: &[String],
    x: f32,
    cy: f32,
    ink: &Ink,
) -> f32 {
    let label = font.label();
    let mut cap_x = x;
    for key in keys {
        let w = label.measure(key) as f32 + 2.0 * CAP_PAD;
        let cap = Rect::new(cap_x, cy - CAP_H / 2.0, w, CAP_H);
        fill_rounded(canvas, cap, radius::SMALL, ink.raised);
        kit::stroke_rounded(
            canvas,
            cap,
            radius::SMALL,
            1.0,
            with_alpha(ink.outline, 0.9),
        );
        kit::text_centered(canvas, font, label, key, cap, ink.text);
        cap_x += w + CAP_GAP;
    }
    cap_x - CAP_GAP
}

/// Verbs whose argument says what they do (`volume mute`, `theme toggle`):
/// each binding keeps its own line.
const SAY_THE_ARGUMENT: [&str; 9] = [
    "volume",
    "theme",
    "quiet",
    "night-light",
    "larry",
    "rice",
    "spawn",
    "exec",
    "notify",
];

/// How a binding can share a line with others: the same action in another
/// direction, or on another numbered workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Family {
    Arrows(String),
    Digits(String),
}

fn family(binding: &Binding) -> Option<Family> {
    let action = binding.action.to_string();
    let mut words = action.split_whitespace();
    let verb = words.next()?;
    let arg = words.next();
    let rest: Vec<&str> = words.collect();
    let chord = binding.chord();
    let modifiers = chord
        .rsplit_once('+')
        .map_or("", |(modifiers, _)| modifiers);
    match (binding.key.as_str(), arg) {
        ("left" | "right" | "up" | "down", Some(direction)) if direction == binding.key => Some(
            Family::Arrows(format!("{modifiers}|{verb}|{}", rest.join(" "))),
        ),
        (key, Some(number))
            if key.len() == 1 && key.chars().all(|c| c.is_ascii_digit()) && number == key =>
        {
            Some(Family::Digits(format!("{modifiers}|{verb}")))
        }
        _ => None,
    }
}

/// Left, right, up, down: the order arrows are shown in.
fn arrow_rank(key: &&str) -> u8 {
    match *key {
        "left" => 0,
        "right" => 1,
        "up" => 2,
        _ => 3,
    }
}

/// The sheet's lines for `bindings`, families merged, in binding order.
fn rows(bindings: &[Binding]) -> Vec<Row> {
    let pt = pt();
    let mut rows: Vec<Row> = Vec::new();
    let mut families: Vec<(Family, usize, Vec<&Binding>)> = Vec::new();
    let mut singles: Vec<(usize, &Binding)> = Vec::new();
    for (order, binding) in bindings.iter().enumerate() {
        match family(binding) {
            Some(key) => match families.iter_mut().find(|(known, ..)| *known == key) {
                Some((_, _, members)) => members.push(binding),
                None => families.push((key, order, vec![binding])),
            },
            None => singles.push((order, binding)),
        }
    }
    let mut ordered: Vec<(usize, Row)> = Vec::new();
    for (key, order, members) in families {
        if members.len() < 2 {
            singles.push((order, members[0]));
            continue;
        }
        let first = members[0];
        let action = first.action.to_string();
        let verb = action.split_whitespace().next().unwrap_or_default();
        let mut keys = modifier_labels(first);
        let about = match key {
            Family::Arrows(_) => {
                let mut arrows: Vec<&str> = members.iter().map(|m| m.key.as_str()).collect();
                arrows.sort_by_key(arrow_rank);
                keys.push(arrows.into_iter().map(key_label).collect());
                describe::describe_without_direction(&action, pt)
            }
            Family::Digits(_) => {
                let mut digits: Vec<u32> =
                    members.iter().filter_map(|m| m.key.parse().ok()).collect();
                digits.sort_unstable();
                let contiguous = digits.windows(2).all(|pair| pair[1] == pair[0] + 1);
                let span = if contiguous {
                    format!("{}–{}", digits[0], digits[digits.len() - 1])
                } else {
                    digits
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                };
                keys.push(span.clone());
                let about = describe::describe(&format!("{verb} {span}"), pt);
                if about.is_empty() {
                    format!("{verb} {span}")
                } else {
                    about
                }
            }
        };
        ordered.push((order, row(keys, about, group_of(verb))));
    }
    // The rest: the same verb under the same modifiers shares a line too
    // (zoom in and out, the gaps, the layouts on super+alt+digit), unless
    // what follows the verb changes what it does.
    singles.sort_by_key(|(order, _)| *order);
    let mut kins: Vec<(String, usize, Vec<&Binding>)> = Vec::new();
    for (order, binding) in singles {
        let action = binding.action.to_string();
        let verb = action.split_whitespace().next().unwrap_or_default();
        let chord = binding.chord();
        let modifiers = chord
            .rsplit_once('+')
            .map_or("", |(modifiers, _)| modifiers);
        // The wheel keeps to its own line: it is not a key.
        let wheel = binding.key.starts_with("wheel");
        let key = format!("{modifiers}|{verb}|{wheel}");
        let alone = SAY_THE_ARGUMENT.contains(&verb) || action == verb;
        match kins.iter_mut().find(|(known, ..)| *known == key) {
            Some((_, _, members)) if !alone => members.push(binding),
            _ => kins.push((
                if alone { format!("{order}") } else { key },
                order,
                vec![binding],
            )),
        }
    }
    for (_, order, members) in kins {
        let first = members[0];
        let action = first.action.to_string();
        let verb = action.split_whitespace().next().unwrap_or_default();
        let mut keys = modifier_labels(first);
        let about = if members.len() == 1 {
            keys.push(key_label(&first.key));
            describe::describe(&action, pt)
        } else {
            let mut digits: Vec<u32> = members.iter().filter_map(|m| m.key.parse().ok()).collect();
            digits.sort_unstable();
            let contiguous = digits.windows(2).all(|pair| pair[1] == pair[0] + 1);
            let arrows = members
                .iter()
                .all(|m| matches!(m.key.as_str(), "left" | "right" | "up" | "down"));
            if digits.len() == members.len() && contiguous {
                keys.push(format!("{}–{}", digits[0], digits[digits.len() - 1]));
            } else if arrows {
                let mut arrows: Vec<&str> = members.iter().map(|m| m.key.as_str()).collect();
                arrows.sort_by_key(arrow_rank);
                keys.push(arrows.into_iter().map(key_label).collect());
            } else {
                keys.extend(members.iter().map(|m| key_label(&m.key)));
            }
            describe::describe(verb, pt)
        };
        let about = if about.is_empty() {
            action.clone()
        } else {
            about
        };
        ordered.push((order, row(keys, about, group_of(verb))));
    }
    ordered.sort_by_key(|(order, _)| *order);
    rows.extend(ordered.into_iter().map(|(_, row)| row));
    rows
}

fn row(keys: Vec<String>, about: String, group: usize) -> Row {
    let search = fold(&format!("{about} {}", keys.join(" ")));
    Row {
        keys,
        about,
        group,
        search,
    }
}

#[derive(Debug)]
pub struct KeySheet {
    pub open: bool,
    output: (i32, i32),
    rows: Vec<Row>,
    query: String,
    /// Lines scrolled past.
    scroll: usize,
    shown: Spring,
    last_tick: Option<Instant>,
    wheel_pixels: f64,
    ink: Ink,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for KeySheet {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            rows: Vec::new(),
            query: String::new(),
            scroll: 0,
            shown: Spring::new(0.0),
            last_tick: None,
            wheel_pixels: 0.0,
            ink: Ink::from_palette(None),
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
        }
    }
}

impl KeySheet {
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

    /// Open on `bindings` (read now, so it shows what is in use), or close.
    pub fn toggle(&mut self, bindings: &[Binding]) {
        if self.open {
            self.close();
        } else {
            self.rows = rows(bindings);
            self.query.clear();
            self.scroll = 0;
            self.open = true;
            self.wheel_pixels = 0.0;
            self.dirty = true;
        }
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

    fn panel(&self) -> Rect {
        let (width, height) = (self.output.0 as f32, self.output.1 as f32);
        let w = (width - 2.0 * SCREEN_MARGIN).clamp(320.0, 1120.0);
        let h = (height - 2.0 * SCREEN_MARGIN).clamp(240.0, 760.0);
        Rect::new(
            ((width - w) / 2.0).round(),
            ((height - h) / 2.0).round(),
            w,
            h,
        )
    }

    fn columns(&self) -> usize {
        if self.panel().w >= 1000.0 {
            2
        } else {
            1
        }
    }

    /// The list area, under the header.
    fn list(&self) -> Rect {
        let panel = self.panel();
        let top = panel.y + PAD + HEADER_H;
        Rect::new(
            panel.x + PAD,
            top,
            panel.w - 2.0 * PAD,
            panel.bottom() - PAD - top,
        )
    }

    fn visible_lines(&self) -> usize {
        (self.list().h / LINE).floor().max(1.0) as usize
    }

    /// The rows that match the search.
    fn matching(&self) -> Vec<usize> {
        let words: Vec<String> = fold(&self.query)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        (0..self.rows.len())
            .filter(|index| {
                let row = &self.rows[*index];
                words.iter().all(|word| row.search.contains(word.as_str()))
            })
            .collect()
    }

    /// The lines of each column: whole groups, each into the shortest
    /// column, a blank line between groups.
    fn layout(&self) -> Vec<Vec<Line>> {
        let matching = self.matching();
        let mut columns: Vec<Vec<Line>> = vec![Vec::new(); self.columns()];
        for group in 0..GROUPS.len() {
            let rows: Vec<usize> = matching
                .iter()
                .copied()
                .filter(|index| self.rows[*index].group == group)
                .collect();
            if rows.is_empty() {
                continue;
            }
            let column = (0..columns.len())
                .min_by_key(|index| columns[*index].len())
                .unwrap_or(0);
            columns[column].push(Line::Group(group));
            columns[column].extend(rows.into_iter().map(Line::Row));
        }
        columns
    }

    fn longest(&self) -> usize {
        self.layout().iter().map(Vec::len).max().unwrap_or(0)
    }

    fn scroll_by(&mut self, lines: isize) {
        let last = self.longest().saturating_sub(self.visible_lines());
        let scroll = (self.scroll as isize + lines).clamp(0, last as isize) as usize;
        if scroll != self.scroll {
            self.scroll = scroll;
            self.dirty = true;
        }
    }

    /// A key while open: true when the sheet used it.
    pub fn key(&mut self, key: SheetKey) -> bool {
        if !self.open {
            return false;
        }
        let page = self.visible_lines().saturating_sub(2).max(1) as isize;
        match key {
            SheetKey::Escape => {
                if self.query.is_empty() {
                    self.close();
                } else {
                    self.query.clear();
                    self.scroll = 0;
                    self.dirty = true;
                }
            }
            SheetKey::Enter
            | SheetKey::Delete
            | SheetKey::DeleteAll
            | SheetKey::Left
            | SheetKey::Right
            | SheetKey::Tab => {}
            SheetKey::Backspace => {
                if self.query.pop().is_some() {
                    self.scroll = 0;
                    self.dirty = true;
                }
            }
            SheetKey::Up => self.scroll_by(-1),
            SheetKey::Down => self.scroll_by(1),
            SheetKey::PageUp => self.scroll_by(-page),
            SheetKey::PageDown => self.scroll_by(page),
            SheetKey::Char(c) => {
                if self.query.chars().count() < 40 {
                    self.query.push(c);
                    self.scroll = 0;
                    self.dirty = true;
                }
            }
        }
        true
    }

    /// The wheel or the touchpad over the open sheet, in pixels (down
    /// positive); whole lines scroll as the pixels add up.
    pub fn wheel(&mut self, pixels: f64) -> bool {
        if !self.open {
            return false;
        }
        self.wheel_pixels += pixels;
        let lines = (self.wheel_pixels / f64::from(LINE)).trunc();
        if lines != 0.0 {
            self.wheel_pixels -= lines * f64::from(LINE);
            self.scroll_by(lines as isize);
        }
        true
    }

    /// A button went down: always taken while open; outside the panel it
    /// closes the sheet.
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.open {
            return false;
        }
        if !self.panel().contains(point.x as f32, point.y as f32) {
            self.close();
        }
        true
    }

    /// Step the fade; true when the picture changed.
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

    /// A frame soon while it fades, nothing otherwise.
    pub fn next_wake(&self) -> Option<Duration> {
        self.moving().then_some(Duration::from_millis(16))
    }

    pub fn moving(&self) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
        !self.shown.is_settled(target, &OPEN) || (self.dirty && self.visible())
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
        // The screen dims behind the sheet.
        for pixel in canvas.pixels.as_chunks_mut::<4>().0 {
            *pixel = [0, 0, 0, 120];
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
        // Header: the title, a hint under it and the search on the right.
        let title = Rect::new(panel.x + PAD, panel.y + PAD - 6.0, panel.w, 34.0);
        canvas.text(
            display,
            if pt {
                "Atalhos do teclado"
            } else {
                "Keyboard shortcuts"
            },
            title.x as i32,
            kit::baseline_in(display, title),
            ink.text,
            font.coverage,
        );
        let hint = Rect::new(panel.x + PAD, title.bottom() + 2.0, panel.w, 22.0);
        canvas.text(
            label,
            if pt {
                "Digite para buscar  ·  ↑ ↓ rolam  ·  Esc fecha"
            } else {
                "Type to search  ·  ↑ ↓ scroll  ·  Esc closes"
            },
            hint.x as i32,
            kit::baseline_in(label, hint),
            ink.muted,
            font.coverage,
        );
        let search = Rect::new(
            panel.right() - PAD - SEARCH_W,
            panel.y + PAD,
            SEARCH_W,
            36.0,
        );
        kit::search_field(
            &mut canvas,
            font,
            search,
            &self.query,
            if pt {
                "Buscar atalho"
            } else {
                "Search shortcuts"
            },
            true,
            true,
            ink,
        );

        let list = self.list();
        let columns = self.layout();
        if columns.iter().all(Vec::is_empty) {
            let words = if pt {
                format!("Nenhum atalho com “{}”", self.query)
            } else {
                format!("No shortcut with “{}”", self.query)
            };
            let line = Rect::new(list.x, list.y + 24.0, list.w, LINE);
            kit::text_centered(&mut canvas, font, label, &words, line, ink.muted);
            return canvas;
        }
        let count = columns.len() as f32;
        let column_w = (list.w - (count - 1.0) * COLUMN_GAP) / count;
        let keys_w = (column_w * 0.42).min(230.0);
        let shown_lines = self.visible_lines();
        for (index, lines) in columns.iter().enumerate() {
            let x = list.x + index as f32 * (column_w + COLUMN_GAP);
            for (slot, line) in lines.iter().skip(self.scroll).take(shown_lines).enumerate() {
                let y = list.y + slot as f32 * LINE;
                let rect = Rect::new(x, y, column_w, LINE);
                match *line {
                    Line::Group(group) => {
                        let (en, pt_name) = GROUPS[group];
                        let name = if pt { pt_name } else { en };
                        canvas.text(
                            label,
                            name,
                            x as i32,
                            kit::baseline_in(label, rect) + 2,
                            ink.accent,
                            font.coverage,
                        );
                        let rule = Rect::new(
                            x + label.measure(name) as f32 + 10.0,
                            y + LINE / 2.0 + 1.0,
                            column_w - label.measure(name) as f32 - 10.0,
                            1.0,
                        );
                        fill_rounded(&mut canvas, rule, 0.5, with_alpha(ink.outline, 0.7));
                    }
                    Line::Row(row) => {
                        let row = &self.rows[row];
                        let cap_x =
                            keycaps(&mut canvas, font, &row.keys, x, y + LINE / 2.0, ink) + CAP_GAP;
                        // Long chords push their words right, never lose a key.
                        let about_x = (x + keys_w).max(cap_x - CAP_GAP) + 12.0;
                        let about = ellipsize(label, &row.about, (x + column_w - about_x) as i32);
                        canvas.text(
                            label,
                            &about,
                            about_x as i32,
                            kit::baseline_in(label, rect),
                            ink.text,
                            font.coverage,
                        );
                    }
                }
            }
        }
        // Where the list is, when it does not fit.
        let longest = columns.iter().map(Vec::len).max().unwrap_or(0);
        if longest > shown_lines {
            let track = Rect::new(panel.right() - 12.0, list.y, 4.0, list.h);
            fill_rounded(&mut canvas, track, 2.0, with_alpha(ink.text, 0.06));
            let share = shown_lines as f32 / longest as f32;
            let at = self.scroll as f32 / longest as f32;
            let thumb = Rect::new(
                track.x,
                track.y + at * track.h,
                track.w,
                (share * track.h).max(24.0),
            );
            fill_rounded(&mut canvas, thumb, 2.0, with_alpha(ink.text, 0.35));
        }
        canvas
    }

    /// The sheet over the whole screen, fading in.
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

/// The key an open sheet (the shortcuts, the clipboard) takes for `sym`.
pub fn sheet_key(sym: smithay::input::keyboard::Keysym, shift: bool) -> Option<SheetKey> {
    use smithay::input::keyboard::xkb::keysyms;
    Some(match sym.raw() {
        keysyms::KEY_Escape => SheetKey::Escape,
        keysyms::KEY_Return | keysyms::KEY_KP_Enter => SheetKey::Enter,
        keysyms::KEY_BackSpace => SheetKey::Backspace,
        keysyms::KEY_Up => SheetKey::Up,
        keysyms::KEY_Down => SheetKey::Down,
        keysyms::KEY_Left => SheetKey::Left,
        keysyms::KEY_Right => SheetKey::Right,
        keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab => SheetKey::Tab,
        keysyms::KEY_Page_Up => SheetKey::PageUp,
        keysyms::KEY_Page_Down => SheetKey::PageDown,
        keysyms::KEY_Delete | keysyms::KEY_KP_Delete if shift => SheetKey::DeleteAll,
        keysyms::KEY_Delete | keysyms::KEY_KP_Delete => SheetKey::Delete,
        _ => SheetKey::Char(sym.key_char().filter(|c| !c.is_control())?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> KeySheet {
        let mut sheet = KeySheet::default();
        sheet.set_output(1366, 768);
        sheet.toggle(&veryon_core::Config::default().bindings);
        sheet
    }

    #[test]
    fn directions_and_numbered_workspaces_share_a_line() {
        let sheet = sheet();
        let focus = sheet
            .rows
            .iter()
            .find(|row| row.keys == ["Super", "←→↑↓"])
            .expect("one line for super+arrows");
        assert!(!focus.about.is_empty());
        assert!(
            sheet.rows.iter().any(|row| row.keys == ["Super", "1–5"]),
            "{:?}",
            sheet.rows.iter().map(|row| &row.keys).collect::<Vec<_>>()
        );
        let bindings = veryon_core::Config::default().bindings.len();
        assert!(
            sheet.rows.len() * 5 < bindings * 3,
            "{} of {bindings}",
            sheet.rows.len()
        );
        let volume = sheet
            .rows
            .iter()
            .filter(|row| row.keys.len() == 1 && row.keys[0].starts_with("Vol"))
            .count();
        assert_eq!(volume, 2, "each volume key keeps its line");
    }

    #[test]
    fn typing_filters_by_words_or_keys_and_escape_clears_first() {
        let mut sheet = sheet();
        let all = sheet.matching().len();
        for c in "volume".chars() {
            sheet.key(SheetKey::Char(c));
        }
        let found = sheet.matching();
        assert!(!found.is_empty() && found.len() < all);
        sheet.key(SheetKey::Escape);
        assert!(sheet.open, "the first Escape clears the search");
        assert_eq!(sheet.matching().len(), all);
        sheet.key(SheetKey::Escape);
        assert!(!sheet.open);
    }

    #[test]
    fn scrolling_stops_at_the_ends() {
        let mut sheet = sheet();
        sheet.key(SheetKey::Up);
        assert_eq!(sheet.scroll, 0);
        for _ in 0..500 {
            sheet.key(SheetKey::Down);
        }
        assert_eq!(
            sheet.scroll,
            sheet.longest().saturating_sub(sheet.visible_lines())
        );
    }

    #[test]
    fn a_click_outside_closes_and_is_taken() {
        let mut sheet = sheet();
        assert!(sheet.press(Point::from((2.0, 2.0))));
        assert!(!sheet.open);
        assert!(!sheet.press(Point::from((2.0, 2.0))), "closed: not taken");
    }

    /// Writes the sheet to `$VERYON_PREVIEW/keys-dark.png` and `keys-light.png`.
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
            let mut sheet = sheet();
            sheet.restyle(&theme.palette());
            let canvas = sheet.draw();
            let rgba: Vec<u8> = canvas
                .pixels
                .chunks(4)
                .flat_map(|pixel| {
                    // Over a mid-grey desktop.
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
                std::path::PathBuf::from(&dir).join(format!("keys-{name}.png")),
                &rgba,
                canvas.width as u32,
                canvas.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        }
    }
}

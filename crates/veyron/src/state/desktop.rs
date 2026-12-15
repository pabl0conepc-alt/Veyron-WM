//! Desktop widgets (`[[desktop.widgets]]`, full edition): cards drawn
//! between the wallpaper and the windows, like the widgets on a Plasma
//! desktop. A clock, a clock face, a calendar, processor and memory with
//! their history, the battery, the weather, the music playing, a sticky
//! note and the output of a command.
//!
//! Each card is drawn on the CPU only when what it shows changes (the clock
//! once a minute, the system numbers every two seconds) and uploaded as one
//! texture. A card can be dragged with the left button wherever no window
//! covers it; where it is let go is written back to the configuration.

use std::{
    collections::VecDeque,
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veyron_core::{DesktopWidget, Palette, WidgetKind, WidgetStyle};

use super::glass::centre::{grid, long_date, month_title, HEADS_EN, HEADS_PT};
use super::glass::{paint_through, Through};
use super::menu::{empty_buffer, local_time, parse_cpu, parse_meminfo, read_battery};
use super::orb::feeds::{Control, Feeds, Month};
use super::orb::{fill_in, media_glyph, push, upload};
use super::wallpaper::Backdrop;
use super::ZoomElement;
use crate::ui::kit::{self, fill_rounded, stroke_rounded, text_centered, Rect};
use crate::ui::tokens::{mix, with_alpha, Elevation, Ink};
use crate::ui::{big_font, ellipsize, font, rounded_rect, wrap, Canvas, Face, Font};

/// Room around each card for its shadow.
const MARGIN: f32 = 16.0;
const PAD: f32 = 20.0;
const CORNER: f32 = 18.0;
/// How far the pointer moves before a press on a card becomes a drag.
const DRAG_FROM: f64 = 4.0;
const SYSTEM_EVERY: Duration = Duration::from_secs(2);
/// System samples kept for the graphs (two minutes).
const HISTORY: usize = 60;
const MEDIA_BUTTON: f32 = 40.0;

/// What a release on the desktop asks of the compositor.
#[derive(Debug, Clone, PartialEq)]
pub enum DesktopOutput {
    /// Card `index` was dragged; its new `x`/`y` as the configuration
    /// writes them (negative ones count from the right and bottom edges).
    Moved { index: usize, x: i32, y: i32 },
}

/// A command widget's index and the lines its command printed.
type CommandOutput = (usize, Vec<String>);

/// One card.
struct Slot {
    widget: DesktopWidget,
    /// The top-left corner after a drag, until the configuration says it.
    moved: Option<(i32, i32)>,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
    /// A command widget's last output and when it last ran.
    output: Vec<String>,
    ran: Option<Instant>,
    running: bool,
}

impl Slot {
    fn new(widget: DesktopWidget) -> Self {
        Self {
            widget,
            moved: None,
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
            output: Vec::new(),
            ran: None,
            running: false,
        }
    }
}

/// What the cards show, read by the compositor.
#[derive(Debug, Clone, Default, PartialEq)]
struct Data {
    /// "14:32".
    clock: String,
    month: Option<Month>,
    cpu: Option<f32>,
    /// Used and total memory in KiB.
    memory: Option<(u64, u64)>,
    cpu_history: VecDeque<f32>,
    memory_history: VecDeque<f32>,
    battery: Option<(u8, bool)>,
}

struct Press {
    index: usize,
    at: Point<f64, Logical>,
    /// The card's top-left corner when it was pressed.
    from: (i32, i32),
    control: Option<Control>,
    dragging: bool,
}

pub struct Desktop {
    slots: Vec<Slot>,
    output: (i32, i32),
    palette: Option<Palette>,
    backdrop: Option<Backdrop>,
    backdrop_generation: u64,
    pt: bool,
    data: Data,
    feeds: Feeds,
    /// The minute the clock was last read in.
    read_minute: Option<u64>,
    system_at: Option<Instant>,
    cpu_before: Option<(u64, u64)>,
    commands: (Sender<CommandOutput>, Receiver<CommandOutput>),
    press: Option<Press>,
    hidden: bool,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            output: (0, 0),
            palette: None,
            backdrop: None,
            backdrop_generation: u64::MAX,
            pt: crate::notify::portuguese(),
            data: Data::default(),
            feeds: Feeds::default(),
            read_minute: None,
            system_at: None,
            cpu_before: None,
            commands: channel(),
            press: None,
            hidden: false,
        }
    }
}

impl Desktop {
    /// Apply `[[desktop.widgets]]`. Cards that did not change keep their
    /// pictures; a card the configuration now places where a drag left it
    /// stops remembering the drag.
    pub fn configure(&mut self, widgets: &[DesktopWidget]) {
        let same = self.slots.len() == widgets.len()
            && self.slots.iter().zip(widgets).all(|(slot, widget)| {
                let mut old = slot.widget.clone();
                (old.x, old.y) = (widget.x, widget.y);
                old == *widget
            });
        if same {
            // Only places changed (a saved drag, or an edit): the
            // configuration wins over any drag it has not caught up with.
            for (slot, widget) in self.slots.iter_mut().zip(widgets) {
                if (slot.widget.x, slot.widget.y) != (widget.x, widget.y) {
                    slot.widget = widget.clone();
                    slot.moved = None;
                }
            }
            return;
        }
        self.slots = widgets.iter().cloned().map(Slot::new).collect();
        self.read_minute = None;
        self.system_at = None;
        self.press = None;
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width, height) != self.output {
            self.output = (width, height);
            for slot in &mut self.slots {
                slot.moved = None;
                slot.dirty = true;
            }
        }
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.palette = Some(palette.clone());
        self.mark_all();
    }

    pub fn set_backdrop(&mut self, generation: u64, backdrop: Option<&Backdrop>) {
        if generation == self.backdrop_generation {
            return;
        }
        self.backdrop_generation = generation;
        self.backdrop = backdrop.cloned();
        self.mark_all();
    }

    /// Behind the lock screen nothing shows.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        if hidden {
            self.press = None;
        }
    }

    fn mark_all(&mut self) {
        for slot in &mut self.slots {
            slot.dirty = true;
        }
    }

    fn mark(&mut self, kinds: &[WidgetKind]) {
        for slot in &mut self.slots {
            if kinds.contains(&slot.widget.kind) {
                slot.dirty = true;
            }
        }
    }

    fn has(&self, kind: WidgetKind) -> bool {
        self.slots.iter().any(|slot| slot.widget.kind == kind)
    }

    fn ink(&self) -> Ink {
        Ink::from_palette(self.palette.as_ref())
    }

    /// The card's size, without the shadow's margin.
    fn size(&self, index: usize) -> (f32, f32) {
        let slot = &self.slots[index];
        let Some(font) = font() else {
            return (240.0, 120.0);
        };
        match slot.widget.kind {
            WidgetKind::Clock => {
                let date = self.date_text();
                let wide = font.display().measure(&date) as f32 + 2.0 * PAD;
                (wide.max(300.0).ceil(), 156.0)
            }
            WidgetKind::AnalogClock => (200.0, 200.0),
            WidgetKind::Calendar => (300.0, PAD + 30.0 + 10.0 + 24.0 + 6.0 * 34.0 + PAD - 6.0),
            WidgetKind::System => (320.0, 2.0 * PAD + 2.0 * 66.0 + 14.0),
            WidgetKind::Battery => (240.0, 116.0),
            WidgetKind::Weather => (280.0, 116.0),
            WidgetKind::Media => (340.0, 140.0),
            WidgetKind::Note => {
                let lines = note_lines(font.display(), &slot.widget.text, 280.0 - 2.0 * PAD);
                let lines = lines.len().max(1) as f32;
                (
                    280.0,
                    2.0 * PAD + 6.0 + lines * font.display().line_height as f32,
                )
            }
            WidgetKind::Command => {
                let lines = slot.output.len().clamp(1, 8) as f32;
                (
                    320.0,
                    2.0 * PAD + lines * (font.label().line_height as f32 + 4.0),
                )
            }
        }
    }

    /// Where the configuration puts card `index`: its top-left corner,
    /// kept on screen.
    fn place_of(&self, index: usize) -> (i32, i32) {
        let widget = &self.slots[index].widget;
        let (w, h) = self.size(index);
        let (w, h) = (w as i32, h as i32);
        let (screen_w, screen_h) = self.output;
        let x = if widget.x < 0 {
            screen_w + widget.x - w
        } else {
            widget.x
        };
        let y = if widget.y < 0 {
            screen_h + widget.y - h
        } else {
            widget.y
        };
        (
            x.clamp(0, (screen_w - w).max(0)),
            y.clamp(0, (screen_h - h).max(0)),
        )
    }

    /// Card `index` on screen.
    fn rect(&self, index: usize) -> Rect {
        let (x, y) = self.slots[index]
            .moved
            .unwrap_or_else(|| self.place_of(index));
        let (w, h) = self.size(index);
        Rect::new(x as f32, y as f32, w, h)
    }

    fn date_text(&self) -> String {
        self.data
            .month
            .as_ref()
            .map(|month| long_date(month, self.pt))
            .unwrap_or_default()
    }

    /// Read what is due: the clock and the battery each minute, the system
    /// every two seconds, the music and the weather when their cards show,
    /// and each command at its interval. Returns whether a card changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.slots.is_empty() || self.hidden {
            return false;
        }
        let mut changed = false;
        let minute = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() / 60);
        if self.read_minute != Some(minute) && !cfg!(test) {
            self.read_minute = Some(minute);
            let clock = local_time().0;
            if clock != self.data.clock {
                self.data.clock = clock;
                self.mark(&[WidgetKind::Clock, WidgetKind::AnalogClock]);
                changed = true;
            }
            let month = Month::current();
            if month != self.data.month {
                self.data.month = month;
                self.mark(&[WidgetKind::Clock, WidgetKind::Calendar]);
                changed = true;
            }
            if self.has(WidgetKind::Battery) {
                let battery = read_battery();
                if battery != self.data.battery {
                    self.data.battery = battery;
                    self.mark(&[WidgetKind::Battery]);
                    changed = true;
                }
            }
        }
        if self.has(WidgetKind::System)
            && self
                .system_at
                .is_none_or(|at| now.duration_since(at) >= SYSTEM_EVERY)
            && !cfg!(test)
        {
            self.system_at = Some(now);
            self.read_system();
            self.mark(&[WidgetKind::System]);
            changed = true;
        }
        self.feeds.ask(
            now,
            self.has(WidgetKind::Media),
            self.has(WidgetKind::Weather),
        );
        if self.feeds.receive() {
            self.mark(&[WidgetKind::Media, WidgetKind::Weather]);
            changed = true;
        }
        changed |= self.run_commands(now);
        changed
    }

    fn read_system(&mut self) {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let now = parse_cpu(&read("/proc/stat"));
        if let (Some((total_a, idle_a)), Some((total_b, idle_b))) = (self.cpu_before, now) {
            if total_b > total_a {
                let busy = (total_b - total_a).saturating_sub(idle_b.saturating_sub(idle_a));
                self.data.cpu = Some(busy as f32 * 100.0 / (total_b - total_a) as f32);
            }
        }
        if now.is_some() {
            self.cpu_before = now;
        }
        self.data.memory = parse_meminfo(&read("/proc/meminfo"));
        let memory = self
            .data
            .memory
            .map(|(used, total)| used as f32 * 100.0 / total.max(1) as f32);
        push_sample(&mut self.data.cpu_history, self.data.cpu);
        push_sample(&mut self.data.memory_history, memory);
    }

    /// Start the commands that are due; take the answers that came in.
    fn run_commands(&mut self, now: Instant) -> bool {
        let mut changed = false;
        while let Ok((index, output)) = self.commands.1.try_recv() {
            if let Some(slot) = self.slots.get_mut(index) {
                slot.running = false;
                if slot.output != output {
                    slot.output = output;
                    slot.dirty = true;
                    changed = true;
                }
            }
        }
        if cfg!(test) {
            return changed;
        }
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.widget.kind != WidgetKind::Command
                || slot.running
                || slot.widget.text.trim().is_empty()
            {
                continue;
            }
            let every = Duration::from_secs(u64::from(slot.widget.every.max(1)));
            if slot.ran.is_some_and(|at| now.duration_since(at) < every) {
                continue;
            }
            slot.ran = Some(now);
            slot.running = true;
            let sender = self.commands.0.clone();
            let command = slot.widget.text.clone();
            let _ = std::thread::Builder::new()
                .name("veyron-widget".into())
                .spawn(move || {
                    let output = std::process::Command::new("sh")
                        .arg("-c")
                        .arg(&command)
                        .stdin(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .output();
                    let lines = output
                        .map(|output| {
                            String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .map(str::trim_end)
                                .filter(|line| !line.is_empty())
                                .take(8)
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    let _ = sender.send((index, lines));
                });
        }
        changed
    }

    /// When something is due next.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if self.slots.is_empty() || self.hidden {
            return None;
        }
        if self.slots.iter().any(|slot| slot.dirty) {
            return Some(Duration::ZERO);
        }
        let since_minute = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() % 60_000) as u64;
        let mut wait = Duration::from_millis(60_000 - since_minute + 50);
        if self.has(WidgetKind::System) {
            let due = self.system_at.map_or(Duration::ZERO, |at| {
                SYSTEM_EVERY.saturating_sub(now.duration_since(at))
            });
            wait = wait.min(due);
        }
        if self.has(WidgetKind::Media) {
            wait = wait.min(self.feeds.next_wake(now));
        }
        for slot in &self.slots {
            if slot.widget.kind == WidgetKind::Command {
                let every = Duration::from_secs(u64::from(slot.widget.every.max(1)));
                let due = slot.ran.map_or(Duration::ZERO, |at| {
                    every.saturating_sub(now.duration_since(at))
                });
                wait = wait.min(due.max(Duration::from_millis(250)));
            }
        }
        Some(wait)
    }

    /// The card under `point`, the topmost first.
    fn under(&self, point: Point<f64, Logical>) -> Option<usize> {
        (0..self.slots.len())
            .rev()
            .find(|index| self.rect(*index).contains(point.x as f32, point.y as f32))
    }

    /// The media button under `point` on card `index`.
    fn control_at(&self, index: usize, point: Point<f64, Logical>) -> Option<Control> {
        if self.slots[index].widget.kind != WidgetKind::Media || self.feeds.media.is_none() {
            return None;
        }
        let rect = self.rect(index);
        media_buttons(rect)
            .into_iter()
            .find(|(_, button)| button.contains(point.x as f32, point.y as f32))
            .map(|(control, _)| control)
    }

    /// A left press where no window is. Returns whether a card took it.
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if self.hidden {
            return false;
        }
        let Some(index) = self.under(point) else {
            return false;
        };
        let rect = self.rect(index);
        self.press = Some(Press {
            index,
            at: point,
            from: (rect.x as i32, rect.y as i32),
            control: self.control_at(index, point),
            dragging: false,
        });
        true
    }

    pub fn holding(&self) -> bool {
        self.press.is_some()
    }

    /// The pointer moved; a held card follows it. Returns whether to redraw.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        let Some(press) = &mut self.press else {
            return false;
        };
        let (dx, dy) = (point.x - press.at.x, point.y - press.at.y);
        if !press.dragging && dx.hypot(dy) < DRAG_FROM {
            return false;
        }
        press.dragging = true;
        press.control = None;
        let (index, from) = (press.index, press.from);
        let (w, h) = self.size(index);
        let (screen_w, screen_h) = self.output;
        let x = (f64::from(from.0) + dx).round() as i32;
        let y = (f64::from(from.1) + dy).round() as i32;
        self.slots[index].moved = Some((
            x.clamp(0, (screen_w - w as i32).max(0)),
            y.clamp(0, (screen_h - h as i32).max(0)),
        ));
        true
    }

    /// The button came up: a drag ends where it is, a click on a media
    /// button presses it.
    pub fn release(&mut self, point: Point<f64, Logical>) -> Option<DesktopOutput> {
        let press = self.press.take()?;
        if press.dragging {
            let (x, y) = self.slots[press.index].moved?;
            let widget = &self.slots[press.index].widget;
            let (w, h) = self.size(press.index);
            let (screen_w, screen_h) = self.output;
            // A card kept to the right or the bottom stays kept there.
            let x = match x + w as i32 - screen_w {
                from_right if widget.x < 0 && from_right < 0 => from_right,
                _ => x,
            };
            let y = match y + h as i32 - screen_h {
                from_bottom if widget.y < 0 && from_bottom < 0 => from_bottom,
                _ => y,
            };
            return Some(DesktopOutput::Moved {
                index: press.index,
                x,
                y,
            });
        }
        if let Some(control) = press.control {
            if self.control_at(press.index, point) == Some(control) {
                self.feeds.control(control);
            }
        }
        None
    }

    /// Draw the cards that changed. Returns whether any did.
    pub fn prepare(&mut self) -> bool {
        if self.hidden {
            return false;
        }
        let ink = self.ink();
        let mut changed = false;
        for index in 0..self.slots.len() {
            if !self.slots[index].dirty {
                continue;
            }
            let canvas = self.draw(index, &ink);
            let slot = &mut self.slots[index];
            slot.dirty = false;
            upload(&mut slot.buffer, &mut slot.drawn, &canvas);
            changed = true;
        }
        changed
    }

    /// Card `index` with its shadow's margin around it.
    fn draw(&self, index: usize, ink: &Ink) -> Canvas {
        let rect = self.rect(index);
        let mut canvas = Canvas::new(
            (rect.w + 2.0 * MARGIN) as i32,
            (rect.h + 2.0 * MARGIN) as i32,
        );
        let (Some(font), Some(big)) = (font(), big_font()) else {
            return canvas;
        };
        let card = Rect::new(MARGIN, MARGIN, rect.w, rect.h);
        let style = self.slots[index].widget.style;
        match style {
            WidgetStyle::Glass => {
                kit::shadow(&mut canvas, card, CORNER, Elevation::Raised, ink);
                if let Some(backdrop) = &self.backdrop {
                    let through = Through {
                        backdrop,
                        origin: (rect.x - MARGIN, rect.y - MARGIN),
                    };
                    let shape = |px: f32, py: f32| {
                        0.5 - rounded_rect(
                            px,
                            py,
                            card.x,
                            card.y,
                            card.right(),
                            card.bottom(),
                            CORNER,
                        )
                    };
                    paint_through(
                        &mut canvas,
                        (card.x, card.y, card.right(), card.bottom()),
                        through,
                        shape,
                    );
                    fill_rounded(&mut canvas, card, CORNER, with_alpha(ink.surface, 0.55));
                } else {
                    fill_rounded(&mut canvas, card, CORNER, with_alpha(ink.surface, 0.9));
                }
                stroke_rounded(&mut canvas, card, CORNER, 1.0, with_alpha(ink.text, 0.10));
            }
            WidgetStyle::Solid => {
                kit::shadow(&mut canvas, card, CORNER, Elevation::Raised, ink);
                fill_rounded(&mut canvas, card, CORNER, ink.surface);
            }
            WidgetStyle::None => {}
        }
        let mut pen = Pen {
            canvas: &mut canvas,
            halo: style == WidgetStyle::None,
            ink,
        };
        let slot = &self.slots[index];
        match slot.widget.kind {
            WidgetKind::Clock => self.draw_clock(&mut pen, card, font, big),
            WidgetKind::AnalogClock => self.draw_analog(&mut pen, card),
            WidgetKind::Calendar => self.draw_calendar(&mut pen, card, font),
            WidgetKind::System => self.draw_system(&mut pen, card, font, big),
            WidgetKind::Battery => self.draw_battery(&mut pen, card, font, big),
            WidgetKind::Weather => self.draw_weather(&mut pen, card, font, big),
            WidgetKind::Media => self.draw_media(&mut pen, card, font),
            WidgetKind::Note => draw_note(&mut pen, card, font, &slot.widget.text, self.pt),
            WidgetKind::Command => draw_command(&mut pen, card, font, &slot.output, self.pt),
        }
        canvas
    }

    fn draw_clock(&self, pen: &mut Pen, card: Rect, font: &Font, big: &Font) {
        let time = &big.faces[0];
        let clock = if self.data.clock.is_empty() {
            "--:--"
        } else {
            &self.data.clock
        };
        let baseline = (card.y + PAD + time.ascent as f32 - 8.0) as i32;
        pen.text(
            big,
            time,
            clock,
            (card.x + PAD) as i32,
            baseline,
            pen.ink.text,
        );
        let date = self.date_text();
        let face = font.display();
        pen.text(
            font,
            face,
            &date,
            (card.x + PAD) as i32,
            (card.bottom() - PAD - 4.0) as i32,
            pen.ink.muted,
        );
    }

    fn draw_analog(&self, pen: &mut Pen, card: Rect) {
        let (cx, cy) = card.center();
        let radius = card.w.min(card.h) / 2.0 - PAD;
        let ink = *pen.ink;
        for tick in 0..60 {
            let angle = tick as f32 * std::f32::consts::TAU / 60.0;
            let (sin, cos) = angle.sin_cos();
            let major = tick % 5 == 0;
            let (inner, width, color) = if major {
                (radius - 12.0, 3.0, with_alpha(ink.text, 0.85))
            } else {
                (radius - 5.0, 1.4, with_alpha(ink.text, 0.30))
            };
            line(
                pen.canvas,
                (cx + sin * inner, cy - cos * inner),
                (cx + sin * radius, cy - cos * radius),
                width,
                color,
            );
        }
        let (hours, minutes) = self
            .data
            .clock
            .split_once(':')
            .and_then(|(h, m)| Some((h.trim().parse::<f32>().ok()?, m.trim().parse::<f32>().ok()?)))
            .unwrap_or((10.0, 10.0));
        let hand = |turns: f32, length: f32| {
            let angle = turns * std::f32::consts::TAU;
            (cx + angle.sin() * length, cy - angle.cos() * length)
        };
        let hour = hand(((hours % 12.0) + minutes / 60.0) / 12.0, radius * 0.52);
        let minute = hand(minutes / 60.0, radius * 0.80);
        if pen.halo {
            line(
                pen.canvas,
                (cx, cy + 1.5),
                (hour.0, hour.1 + 1.5),
                8.0,
                with_alpha(ink.shadow, 0.25),
            );
            line(
                pen.canvas,
                (cx, cy + 1.5),
                (minute.0, minute.1 + 1.5),
                6.0,
                with_alpha(ink.shadow, 0.25),
            );
        }
        line(pen.canvas, (cx, cy), hour, 6.0, ink.text);
        line(pen.canvas, (cx, cy), minute, 4.0, ink.accent);
        pen.canvas.disc(cx, cy, 6.0, ink.accent);
        pen.canvas.disc(cx, cy, 2.5, ink.surface);
    }

    fn draw_calendar(&self, pen: &mut Pen, card: Rect, font: &Font) {
        let ink = *pen.ink;
        let Some(month) = self.data.month.as_ref() else {
            let face = font.label();
            pen.text(
                font,
                face,
                "…",
                (card.x + PAD) as i32,
                (card.y + PAD + 20.0) as i32,
                ink.muted,
            );
            return;
        };
        let title = month_title(month, self.pt);
        let title_rect = Rect::new(card.x + PAD, card.y + PAD - 4.0, card.w - 2.0 * PAD, 30.0);
        let display = font.display();
        pen.text(
            font,
            display,
            &capitalize(&title),
            title_rect.x as i32,
            kit::baseline_in(display, title_rect),
            ink.text,
        );
        let cell_w = (card.w - 2.0 * PAD) / 7.0;
        let heads = if self.pt { HEADS_PT } else { HEADS_EN };
        let label = font.label();
        let heads_y = title_rect.bottom() + 10.0;
        for (column, head) in heads.iter().enumerate() {
            let rect = Rect::new(card.x + PAD + column as f32 * cell_w, heads_y, cell_w, 24.0);
            pen.centered(font, label, head, rect, ink.muted);
        }
        for (index, (day, inside)) in grid(month).into_iter().enumerate() {
            let rect = Rect::new(
                card.x + PAD + (index % 7) as f32 * cell_w,
                heads_y + 24.0 + (index / 7) as f32 * 34.0,
                cell_w,
                34.0,
            );
            let today = inside && day == month.today;
            if today {
                let (dx, dy) = rect.center();
                pen.canvas.disc(dx, dy, 15.0, ink.accent);
            }
            let color = if today {
                ink.on_accent
            } else if inside {
                ink.text
            } else {
                with_alpha(ink.muted, 0.45)
            };
            pen.centered(font, label, &day.to_string(), rect, color);
        }
    }

    fn draw_system(&self, pen: &mut Pen, card: Rect, font: &Font, big: &Font) {
        let ink = *pen.ink;
        let value_face = &big.faces[big.faces.len() - 1];
        let label = font.label();
        let rows = [
            (
                if self.pt { "Processador" } else { "Processor" },
                self.data.cpu.map(|cpu| format!("{cpu:.0}%")),
                String::new(),
                &self.data.cpu_history,
                ink.accent,
            ),
            (
                if self.pt { "Memória" } else { "Memory" },
                self.data.memory.map(|(used, total)| {
                    format!("{:.0}%", used as f32 * 100.0 / total.max(1) as f32)
                }),
                self.data
                    .memory
                    .map(|(used, total)| gib(used, total, self.pt))
                    .unwrap_or_default(),
                &self.data.memory_history,
                mix(ink.accent, ink.text, 0.35),
            ),
        ];
        for (row, (name, value, detail, history, color)) in rows.into_iter().enumerate() {
            let top = card.y + PAD + row as f32 * 80.0;
            pen.text(
                font,
                label,
                name,
                (card.x + PAD) as i32,
                (top + 16.0) as i32,
                ink.muted,
            );
            if !detail.is_empty() {
                let x = card.x + PAD + label.measure(name) as f32 + 10.0;
                pen.text(
                    font,
                    label,
                    &detail,
                    x as i32,
                    (top + 16.0) as i32,
                    with_alpha(ink.muted, 0.7),
                );
            }
            let value = value.unwrap_or_else(|| "–".into());
            let width = value_face.measure(&value) as f32;
            pen.text(
                big,
                value_face,
                &value,
                (card.right() - PAD - width) as i32,
                (top + 24.0) as i32,
                ink.text,
            );
            let graph = Rect::new(card.x + PAD, top + 32.0, card.w - 2.0 * PAD, 34.0);
            sparkline(pen.canvas, graph, history, color, &ink);
        }
    }

    fn draw_battery(&self, pen: &mut Pen, card: Rect, font: &Font, big: &Font) {
        let ink = *pen.ink;
        let (cx, cy) = (card.x + PAD + 36.0, card.y + card.h / 2.0);
        let value_face = &big.faces[big.faces.len() - 1];
        let label = font.label();
        let Some((percent, charging)) = self.data.battery else {
            ring(pen.canvas, cx, cy, 34.0, 7.0, 0.0, ink.track, ink.accent);
            let text = if self.pt { "Sem bateria" } else { "No battery" };
            pen.text(
                font,
                font.display(),
                text,
                (cx + 54.0) as i32,
                (cy + 8.0) as i32,
                ink.muted,
            );
            return;
        };
        let low = percent <= 15 && !charging;
        let color = if low { ink.danger } else { ink.accent };
        ring(
            pen.canvas,
            cx,
            cy,
            34.0,
            7.0,
            f32::from(percent) / 100.0,
            ink.track,
            color,
        );
        if charging {
            bolt(pen.canvas, cx, cy, ink.text);
        }
        let x = (cx + 54.0) as i32;
        pen.text(
            big,
            value_face,
            &format!("{percent}%"),
            x,
            (cy + 4.0) as i32,
            ink.text,
        );
        let state = match (charging, self.pt) {
            (true, true) => "carregando",
            (true, false) => "charging",
            (false, true) => "na bateria",
            (false, false) => "on battery",
        };
        pen.text(font, label, state, x, (cy + 28.0) as i32, ink.muted);
    }

    fn draw_weather(&self, pen: &mut Pen, card: Rect, font: &Font, big: &Font) {
        let ink = *pen.ink;
        let value_face = &big.faces[big.faces.len() - 1];
        let (cx, cy) = (card.x + PAD + 34.0, card.y + card.h / 2.0);
        let x = (card.x + PAD + 86.0) as i32;
        let Some(weather) = &self.feeds.weather else {
            weather_glyph(pen.canvas, cx, cy, "", &ink);
            let text = match (self.feeds.weather_known, self.pt) {
                (false, true) => "Buscando o tempo…",
                (false, false) => "Fetching the weather…",
                (true, true) => "Sem previsão",
                (true, false) => "No forecast",
            };
            pen.text(font, font.label(), text, x, (cy + 6.0) as i32, ink.muted);
            return;
        };
        weather_glyph(pen.canvas, cx, cy, &weather.condition, &ink);
        pen.text(
            big,
            value_face,
            &weather.temperature,
            x,
            (cy + 2.0) as i32,
            ink.text,
        );
        let condition = ellipsize(
            font.label(),
            &weather.condition,
            (card.right() - PAD) as i32 - x,
        );
        pen.text(
            font,
            font.label(),
            &condition,
            x,
            (cy + 26.0) as i32,
            ink.muted,
        );
    }

    fn draw_media(&self, pen: &mut Pen, card: Rect, font: &Font) {
        let ink = *pen.ink;
        let width = (card.w - 2.0 * PAD) as i32;
        let Some(media) = &self.feeds.media else {
            let text = if self.pt {
                "Nada tocando"
            } else {
                "Nothing playing"
            };
            pen.text(
                font,
                font.display(),
                text,
                (card.x + PAD) as i32,
                (card.y + PAD + 22.0) as i32,
                ink.muted,
            );
            return;
        };
        let title = ellipsize(font.display(), &media.title, width);
        pen.text(
            font,
            font.display(),
            &title,
            (card.x + PAD) as i32,
            (card.y + PAD + 18.0) as i32,
            ink.text,
        );
        let artist = if media.artist.is_empty() {
            media.player.clone()
        } else {
            media.artist.clone()
        };
        let artist = ellipsize(font.label(), &artist, width);
        pen.text(
            font,
            font.label(),
            &artist,
            (card.x + PAD) as i32,
            (card.y + PAD + 42.0) as i32,
            ink.muted,
        );
        for (control, button) in media_buttons(card) {
            let (bx, by) = button.center();
            let main = control == Control::PlayPause;
            if main {
                pen.canvas.disc(bx, by, button.w / 2.0, ink.accent);
            } else {
                pen.canvas
                    .disc(bx, by, button.w / 2.0, with_alpha(ink.text, 0.08));
            }
            let color = if main { ink.on_accent } else { ink.text };
            media_glyph(pen.canvas, control, media.playing, bx, by, color);
        }
    }

    /// The cards, front first, for the renderer to draw under the windows.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if self.hidden {
            return elements;
        }
        for index in (0..self.slots.len()).rev() {
            let rect = self.rect(index);
            let location = Point::from((f64::from(rect.x - MARGIN), f64::from(rect.y - MARGIN)));
            let alpha = if self
                .press
                .as_ref()
                .is_some_and(|press| press.dragging && press.index == index)
            {
                0.85
            } else {
                1.0
            };
            push(
                &mut elements,
                renderer,
                &self.slots[index].buffer,
                location,
                alpha,
                location,
                (1.0, 1.0),
            );
        }
        elements
    }
}

/// Writes text with a soft halo under it when the card has no background,
/// so it reads on any wallpaper.
struct Pen<'a> {
    canvas: &'a mut Canvas,
    halo: bool,
    ink: &'a Ink,
}

impl Pen<'_> {
    /// Dark under light text, light under dark text.
    fn halo_color(&self) -> [f32; 4] {
        let text = self.ink.text;
        let light = 0.2126 * text[0] + 0.7152 * text[1] + 0.0722 * text[2] > 0.5;
        if light {
            with_alpha(self.ink.shadow, 0.22)
        } else {
            [1.0, 1.0, 1.0, 0.30]
        }
    }

    fn text(
        &mut self,
        font: &Font,
        face: &Face,
        text: &str,
        x: i32,
        baseline: i32,
        color: [f32; 4],
    ) {
        if self.halo {
            let shadow = self.halo_color();
            for (dx, dy) in [(0, 2), (1, 1), (-1, 1), (0, 1)] {
                self.canvas
                    .text(face, text, x + dx, baseline + dy, shadow, font.coverage);
            }
        }
        self.canvas
            .text(face, text, x, baseline, color, font.coverage);
    }

    fn centered(&mut self, font: &Font, face: &Face, text: &str, rect: Rect, color: [f32; 4]) {
        if self.halo {
            let shadow = self.halo_color();
            let below = Rect::new(rect.x, rect.y + 1.0, rect.w, rect.h);
            text_centered(self.canvas, font, face, text, below, shadow);
        }
        text_centered(self.canvas, font, face, text, rect, color);
    }
}

fn draw_note(pen: &mut Pen, card: Rect, font: &Font, text: &str, pt: bool) {
    let ink = *pen.ink;
    let face = font.display();
    // A strip of the accent along the top, like the glue of a sticky note.
    let strip = Rect::new(card.x + PAD, card.y + 10.0, 36.0, 4.0);
    fill_rounded(pen.canvas, strip, 2.0, ink.accent);
    let lines = note_lines(face, text, card.w - 2.0 * PAD);
    if lines.is_empty() {
        let hint = if pt { "Nota vazia" } else { "Empty note" };
        pen.text(
            font,
            face,
            hint,
            (card.x + PAD) as i32,
            (card.y + PAD + 6.0 + face.ascent as f32) as i32,
            ink.muted,
        );
        return;
    }
    for (row, line) in lines.iter().enumerate() {
        let baseline =
            card.y + PAD + 6.0 + face.ascent as f32 + row as f32 * face.line_height as f32;
        pen.text(
            font,
            face,
            line,
            (card.x + PAD) as i32,
            baseline as i32,
            ink.text,
        );
    }
}

fn draw_command(pen: &mut Pen, card: Rect, font: &Font, output: &[String], pt: bool) {
    let ink = *pen.ink;
    let face = font.label();
    let width = (card.w - 2.0 * PAD) as i32;
    if output.is_empty() {
        let hint = if pt { "Sem saída" } else { "No output" };
        pen.text(
            font,
            face,
            hint,
            (card.x + PAD) as i32,
            (card.y + PAD + face.ascent as f32) as i32,
            ink.muted,
        );
        return;
    }
    for (row, line) in output.iter().take(8).enumerate() {
        let baseline =
            card.y + PAD + face.ascent as f32 + row as f32 * (face.line_height as f32 + 4.0);
        let line = ellipsize(face, line, width);
        let color = if row == 0 { ink.text } else { ink.muted };
        pen.text(
            font,
            face,
            &line,
            (card.x + PAD) as i32,
            baseline as i32,
            color,
        );
    }
}

/// A note's lines: its own line breaks kept, long lines wrapped, at most
/// ten in all.
fn note_lines(face: &Face, text: &str, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.trim().lines() {
        if paragraph.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        lines.extend(wrap(face, paragraph.trim(), width as i32, 10));
    }
    lines.truncate(10);
    lines
}

/// The previous, play and next buttons along a media card's bottom.
fn media_buttons(card: Rect) -> [(Control, Rect); 3] {
    let y = card.bottom() - PAD - MEDIA_BUTTON;
    let x = card.x + PAD - 4.0;
    let step = MEDIA_BUTTON + 10.0;
    [Control::Previous, Control::PlayPause, Control::Next].map(|control| {
        let column = match control {
            Control::Previous => 0.0,
            Control::PlayPause => 1.0,
            Control::Next => 2.0,
        };
        (
            control,
            Rect::new(x + column * step, y, MEDIA_BUTTON, MEDIA_BUTTON),
        )
    })
}

fn push_sample(history: &mut VecDeque<f32>, value: Option<f32>) {
    if let Some(value) = value {
        history.push_back(value.clamp(0.0, 100.0));
        while history.len() > HISTORY {
            history.pop_front();
        }
    }
}

/// "2,1 de 3,7 GiB".
fn gib(used: u64, total: u64, pt: bool) -> String {
    let gib = |kib: u64| kib as f64 / 1024.0 / 1024.0;
    let text = if pt {
        format!("{:.1} de {:.1} GiB", gib(used), gib(total))
    } else {
        format!("{:.1} of {:.1} GiB", gib(used), gib(total))
    };
    if pt {
        text.replace('.', ",")
    } else {
        text
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A line from `a` to `b`, `width` thick, with round ends.
fn line(canvas: &mut Canvas, a: (f32, f32), b: (f32, f32), width: f32, color: [f32; 4]) {
    let reach = width / 2.0 + 1.0;
    let bounds = (
        a.0.min(b.0) - reach,
        a.1.min(b.1) - reach,
        a.0.max(b.0) + reach,
        a.1.max(b.1) + reach,
    );
    fill_in(canvas, bounds, color, |px, py| {
        let (vx, vy, wx, wy) = (b.0 - a.0, b.1 - a.1, px - a.0, py - a.1);
        let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy).max(0.001)).clamp(0.0, 1.0);
        let distance = (wx - vx * t).hypot(wy - vy * t) - width / 2.0;
        0.5 - distance
    });
}

/// A ring `fraction` full, clockwise from the top.
#[allow(clippy::too_many_arguments)]
fn ring(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    radius: f32,
    width: f32,
    fraction: f32,
    track: [f32; 4],
    color: [f32; 4],
) {
    let reach = radius + width;
    let bounds = (cx - reach, cy - reach, cx + reach, cy + reach);
    let band =
        move |px: f32, py: f32| 0.5 - (((px - cx).hypot(py - cy)) - radius).abs() + width / 2.0;
    fill_in(canvas, bounds, track, band);
    if fraction <= 0.0 {
        return;
    }
    let sweep = fraction.clamp(0.0, 1.0) * std::f32::consts::TAU;
    fill_in(canvas, bounds, color, |px, py| {
        let angle = (px - cx)
            .atan2(-(py - cy))
            .rem_euclid(std::f32::consts::TAU);
        if angle > sweep {
            return 0.0;
        }
        band(px, py)
    });
    // Round the two ends.
    for angle in [0.0, sweep] {
        let (sin, cos) = angle.sin_cos();
        canvas.disc(cx + sin * radius, cy - cos * radius, width / 2.0, color);
    }
}

/// The lightning bolt of a charging battery.
fn bolt(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let points = [
        (cx + 3.0, cy - 13.0),
        (cx - 7.0, cy + 2.0),
        (cx - 0.5, cy + 2.0),
        (cx - 3.0, cy + 13.0),
        (cx + 7.0, cy - 2.0),
        (cx + 0.5, cy - 2.0),
    ];
    let bounds = (cx - 9.0, cy - 15.0, cx + 9.0, cy + 15.0);
    fill_in(canvas, bounds, color, |px, py| {
        // Even-odd inside test, softened at the edges by sampling.
        let mut inside = 0.0;
        for (sx, sy) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
            if polygon_contains(&points, px + sx, py + sy) {
                inside += 0.25;
            }
        }
        inside
    });
}

fn polygon_contains(points: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// A sun, a cloud, or rain from a cloud, after the words of `condition`.
fn weather_glyph(canvas: &mut Canvas, cx: f32, cy: f32, condition: &str, ink: &Ink) {
    let words = condition.to_lowercase();
    let has = |list: &[&str]| list.iter().any(|word| words.contains(word));
    let sunny = has(&["sun", "clear", "sol", "limpo", "ensolarado", "céu"]);
    let rain = has(&[
        "rain", "chuv", "drizzle", "garoa", "shower", "storm", "tempest", "trovo",
    ]);
    let partly = has(&["partly", "parcial", "few", "pouc"]);
    let sun = [1.0, 0.76, 0.24, 1.0];
    if sunny || partly {
        let (sx, sy) = if partly {
            (cx + 8.0, cy - 8.0)
        } else {
            (cx, cy)
        };
        let radius = if partly { 12.0 } else { 15.0 };
        for ray in 0..8 {
            let angle = ray as f32 * std::f32::consts::TAU / 8.0;
            let (sin, cos) = angle.sin_cos();
            line(
                canvas,
                (sx + sin * (radius + 4.0), sy - cos * (radius + 4.0)),
                (sx + sin * (radius + 9.0), sy - cos * (radius + 9.0)),
                3.0,
                sun,
            );
        }
        canvas.disc(sx, sy, radius, sun);
        if !partly {
            return;
        }
    }
    let cloud = mix(ink.text, [1.0, 1.0, 1.0, 1.0], 0.2);
    let (x, y) = (cx - 4.0, cy + 4.0);
    canvas.disc(x - 12.0, y + 2.0, 10.0, cloud);
    canvas.disc(x + 2.0, y - 6.0, 14.0, cloud);
    canvas.disc(x + 14.0, y + 2.0, 10.0, cloud);
    fill_rounded(canvas, Rect::new(x - 22.0, y + 2.0, 46.0, 10.0), 5.0, cloud);
    if rain {
        let drop = [0.45, 0.70, 1.0, 1.0];
        for dx in [-12.0, 0.0, 12.0] {
            line(
                canvas,
                (x + dx + 2.0, y + 18.0),
                (x + dx - 2.0, y + 28.0),
                3.0,
                drop,
            );
        }
    }
}

/// A filled history graph: the area under the line faint, the line strong.
fn sparkline(canvas: &mut Canvas, rect: Rect, history: &VecDeque<f32>, color: [f32; 4], ink: &Ink) {
    fill_rounded(canvas, rect, 8.0, with_alpha(ink.text, 0.05));
    if history.len() < 2 {
        return;
    }
    let step = rect.w / (HISTORY - 1) as f32;
    let start = rect.right() - step * (history.len() - 1) as f32;
    let point = |index: usize| {
        let value = history[index] / 100.0;
        (
            start + index as f32 * step,
            rect.bottom() - 3.0 - value * (rect.h - 6.0),
        )
    };
    // The area: for each column, how much of it lies under the line.
    let fill = with_alpha(color, 0.22);
    let bottom = rect.bottom();
    fill_in(
        canvas,
        (start, rect.y, rect.right(), bottom),
        fill,
        |px, py| {
            let at = ((px - start) / step).clamp(0.0, (history.len() - 1) as f32);
            let (left, t) = (at.floor() as usize, at.fract());
            let right = (left + 1).min(history.len() - 1);
            let y = point(left).1 + (point(right).1 - point(left).1) * t;
            let inside = rounded_rect(px, py, rect.x, rect.y, rect.right(), bottom, 8.0) < 0.0;
            if inside {
                (py - y + 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            }
        },
    );
    for index in 1..history.len() {
        line(canvas, point(index - 1), point(index), 2.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(kind: WidgetKind, x: i32, y: i32) -> DesktopWidget {
        DesktopWidget {
            kind,
            x,
            y,
            ..DesktopWidget::default()
        }
    }

    fn desktop(widgets: &[DesktopWidget]) -> Desktop {
        let mut desktop = Desktop::default();
        desktop.set_output(1366, 768);
        desktop.configure(widgets);
        desktop
    }

    #[test]
    fn negative_corners_count_from_the_right_and_the_bottom() {
        let desktop = desktop(&[widget(WidgetKind::AnalogClock, -40, -60)]);
        let rect = desktop.rect(0);
        assert_eq!(rect.right() as i32, 1366 - 40);
        assert_eq!(rect.bottom() as i32, 768 - 60);
    }

    #[test]
    fn cards_stay_on_screen() {
        let desktop = desktop(&[widget(WidgetKind::Calendar, 5000, 5000)]);
        let rect = desktop.rect(0);
        assert!(rect.right() <= 1366.0 && rect.bottom() <= 768.0);
        assert!(rect.x >= 0.0 && rect.y >= 0.0);
    }

    #[test]
    fn a_drag_moves_the_card_and_keeps_its_corner() {
        let mut desktop = desktop(&[widget(WidgetKind::AnalogClock, -40, 100)]);
        let rect = desktop.rect(0);
        let start = Point::from((f64::from(rect.x) + 50.0, f64::from(rect.y) + 50.0));
        assert!(desktop.press(start));
        // A small wobble is still a click.
        assert!(!desktop.pointer_moved(Point::from((start.x + 2.0, start.y))));
        assert!(desktop.pointer_moved(Point::from((start.x - 100.0, start.y + 30.0))));
        let moved = desktop.rect(0);
        assert_eq!((moved.x - rect.x, moved.y - rect.y), (-100.0, 30.0));
        let output = desktop.release(Point::from((start.x - 100.0, start.y + 30.0)));
        // Kept to the right: 140 px from the right edge now.
        assert_eq!(
            output,
            Some(DesktopOutput::Moved {
                index: 0,
                x: -140,
                y: 130
            })
        );
        // The configuration saying so keeps the card where it is.
        desktop.configure(&[widget(WidgetKind::AnalogClock, -140, 130)]);
        assert_eq!(desktop.rect(0), moved);
    }

    #[test]
    fn a_click_is_not_a_move_and_empty_desktop_is_not_taken() {
        let mut desktop = desktop(&[widget(WidgetKind::Clock, 48, 64)]);
        assert!(!desktop.press(Point::from((1000.0, 700.0))));
        assert!(desktop.press(Point::from((60.0, 80.0))));
        assert_eq!(desktop.release(Point::from((60.0, 80.0))), None);
    }

    #[test]
    fn a_new_configuration_replaces_the_cards() {
        let mut desktop = desktop(&[widget(WidgetKind::Clock, 48, 64)]);
        desktop.prepare();
        assert!(!desktop.slots[0].dirty);
        desktop.configure(&[widget(WidgetKind::Clock, 48, 64)]);
        assert!(
            !desktop.slots[0].dirty,
            "the same widgets keep their pictures"
        );
        desktop.configure(&[widget(WidgetKind::Note, 48, 64)]);
        assert!(desktop.slots[0].dirty);
    }

    #[test]
    fn notes_keep_their_line_breaks() {
        let font = font().expect("font");
        let lines = note_lines(font.display(), "comprar pão\n\nligar pro João", 240.0);
        assert_eq!(lines, vec!["comprar pão", "", "ligar pro João"]);
    }

    #[test]
    fn memory_reads_in_gib() {
        assert_eq!(gib(2_202_009, 3_879_731, true), "2,1 de 3,7 GiB");
    }

    /// Every card on one picture, dark and light:
    /// `VEYRON_PREVIEW=dir cargo test … desktop::tests::preview -- --ignored`.
    #[test]
    #[ignore]
    fn preview() {
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let note = DesktopWidget {
            kind: WidgetKind::Note,
            text: "Lançar a Veyron 0.5\nTestar o Fluent na sessão real".into(),
            style: WidgetStyle::Solid,
            ..DesktopWidget::default()
        };
        let command = DesktopWidget {
            kind: WidgetKind::Command,
            text: "uptime".into(),
            ..DesktopWidget::default()
        };
        let none_clock = DesktopWidget {
            kind: WidgetKind::Clock,
            style: WidgetStyle::None,
            ..DesktopWidget::default()
        };
        let widgets = [
            none_clock,
            widget(WidgetKind::AnalogClock, 0, 0),
            widget(WidgetKind::Calendar, 0, 0),
            widget(WidgetKind::System, 0, 0),
            widget(WidgetKind::Battery, 0, 0),
            widget(WidgetKind::Weather, 0, 0),
            widget(WidgetKind::Media, 0, 0),
            note,
            command,
        ];
        let (width, height) = (1366, 768);
        let mut sheet = Vec::new();
        for dark in [true, false] {
            let theme = veyron_core::ThemeConfig {
                seed: "#7c5cff".into(),
                mode: if dark {
                    veyron_core::ThemeMode::Dark
                } else {
                    veyron_core::ThemeMode::Light
                },
                ..veyron_core::ThemeConfig::default()
            };
            let palette = theme.palette();
            // A soft gradient wallpaper, frosted as the real one would be.
            let mut wallpaper = vec![0u8; (width * height * 4) as usize];
            for y in 0..height {
                for x in 0..width {
                    let t = x as f32 / width as f32;
                    let s = y as f32 / height as f32;
                    let (r, g, b) = if dark {
                        (0.10 + 0.25 * t, 0.12 + 0.10 * s, 0.30 + 0.20 * (1.0 - t))
                    } else {
                        (0.70 + 0.25 * t, 0.75 + 0.15 * s, 0.90 - 0.15 * t)
                    };
                    let index = ((y * width + x) * 4) as usize;
                    wallpaper[index] = (b * 255.0) as u8;
                    wallpaper[index + 1] = (g * 255.0) as u8;
                    wallpaper[index + 2] = (r * 255.0) as u8;
                    wallpaper[index + 3] = 255;
                }
            }
            let backdrop = Backdrop {
                width,
                height,
                data: wallpaper.clone().into(),
            };
            let mut desktop = Desktop {
                pt: true,
                ..Desktop::default()
            };
            desktop.set_output(width, height);
            desktop.restyle(&palette);
            desktop.set_backdrop(1, Some(&backdrop));
            // Lay the cards out in columns.
            let mut placed = Vec::new();
            let (mut x, mut y, mut column_w) = (40, 40, 0);
            desktop.configure(&widgets);
            desktop.data.clock = "14:32".into();
            desktop.data.month = Some(Month::of(2026, 12, 15));
            desktop.data.cpu = Some(23.0);
            desktop.data.memory = Some((2_202_009, 3_879_731));
            for i in 0..HISTORY {
                let t = i as f32 / 6.0;
                desktop
                    .data
                    .cpu_history
                    .push_back(20.0 + 15.0 * t.sin() + (i % 7) as f32 * 2.0);
                desktop
                    .data
                    .memory_history
                    .push_back(52.0 + 6.0 * (t / 3.0).sin());
            }
            desktop.data.battery = Some((76, true));
            desktop.feeds.weather = Some(super::super::orb::feeds::Weather {
                icon: String::new(),
                temperature: "28°C".into(),
                condition: "Parcialmente nublado".into(),
            });
            desktop.feeds.media = Some(super::super::orb::feeds::Media {
                player: "spotify".into(),
                title: "Midnight City".into(),
                artist: "M83".into(),
                playing: true,
            });
            desktop.slots[8].output = vec![
                " 14:32:07 up 3:41,  1 user".into(),
                "load average: 0,42, 0,51, 0,48".into(),
            ];
            for index in 0..desktop.slots.len() {
                let (w, h) = desktop.size(index);
                if y + h as i32 > height - 40 {
                    x += column_w + 32;
                    y = 40;
                    column_w = 0;
                }
                placed.push((x, y));
                y += h as i32 + 32;
                column_w = column_w.max(w as i32);
            }
            for (index, at) in placed.into_iter().enumerate() {
                desktop.slots[index].moved = Some(at);
            }
            let mut screen = wallpaper;
            let ink = desktop.ink();
            for index in 0..desktop.slots.len() {
                let rect = desktop.rect(index);
                let canvas = desktop.draw(index, &ink);
                let (ox, oy) = ((rect.x - MARGIN) as i32, (rect.y - MARGIN) as i32);
                for cy in 0..canvas.height {
                    for cx in 0..canvas.width {
                        let (sx, sy) = (ox + cx, oy + cy);
                        if sx < 0 || sy < 0 || sx >= width || sy >= height {
                            continue;
                        }
                        let source = ((cy * canvas.width + cx) * 4) as usize;
                        let target = ((sy * width + sx) * 4) as usize;
                        let alpha = f32::from(canvas.pixels[source + 3]) / 255.0;
                        for channel in 0..3 {
                            let over = f32::from(canvas.pixels[source + channel]);
                            let under = f32::from(screen[target + channel]);
                            screen[target + channel] = (over + under * (1.0 - alpha)).round() as u8;
                        }
                    }
                }
            }
            sheet.extend(screen);
        }
        let path = std::path::Path::new(&dir).join("desktop-widgets.png");
        let rgba: Vec<u8> = sheet
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        image::save_buffer(
            &path,
            &rgba,
            width as u32,
            (height * 2) as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write preview");
    }
}

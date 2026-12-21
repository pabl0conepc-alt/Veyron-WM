//! The Fluent shell's notification centre: the clock on the taskbar opens
//! two panels at the right end, Veryon's notifications (newest first, each
//! one dismissable, all clearable) over a month calendar that steps back
//! and forth.
//!
//! The notifications are the compositor's own messages; they are kept here
//! even while "do not disturb" holds them off the screen.

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veryon_core::{Spring, SpringConfig};

use super::super::menu::empty_buffer;
use super::super::orb::feeds::{weekday, Month};
use super::super::orb::{push, upload};
use super::super::ZoomElement;
use super::taskbar::HEIGHT as TASKBAR;
use super::{paint_through, Through};
use crate::ui::kit::{self, fill_rounded, Interaction, Rect};
use crate::ui::tokens::{radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, rounded_rect, wrap, Canvas};

pub const W: f32 = 360.0;
/// Room around the panels for their shadows.
const MARGIN: f32 = 28.0;
const PAD: f32 = 16.0;
/// The space between the two panels, and between them and the screen.
const GAP: f32 = 12.0;
const HEADER_H: f32 = 52.0;
/// A card with no body; each line of body adds a line's height.
const CARD_H: f32 = 48.0;
const CARD_GAP: f32 = 8.0;
const EMPTY_H: f32 = 72.0;
const DATE_H: f32 = 44.0;
const MONTH_H: f32 = 40.0;
const WEEKDAYS_H: f32 = 28.0;
const DAY_H: f32 = 38.0;
const ARROW: f32 = 32.0;
/// How many notifications are kept.
const KEEP: usize = 50;
const OPEN: SpringConfig = SpringConfig::GENTLE;

/// One of Veryon's messages, as the centre lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub title: String,
    pub body: Option<String>,
    /// "14:32", from the clock when it came.
    pub time: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Clear,
    Dismiss(usize),
    Card(usize),
    Previous,
    Next,
    /// The month's name: back to this month.
    Month,
    Panel,
}

#[derive(Debug)]
pub struct Centre {
    pub open: bool,
    output: (i32, i32),
    notes: Vec<Note>,
    /// Notes that came since the centre was last open.
    pub unread: u32,
    /// The month shown and today's.
    shown_month: Option<Month>,
    this_month: Option<Month>,
    hover: Option<Target>,
    held: Option<Target>,
    shown: Spring,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
}

impl Default for Centre {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            notes: Vec::new(),
            unread: 0,
            shown_month: None,
            this_month: None,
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

const MONTHS_PT: [&str; 12] = [
    "janeiro",
    "fevereiro",
    "março",
    "abril",
    "maio",
    "junho",
    "julho",
    "agosto",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
];
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// Monday first, as `weekday` counts.
const DAYS_PT: [&str; 7] = [
    "segunda-feira",
    "terça-feira",
    "quarta-feira",
    "quinta-feira",
    "sexta-feira",
    "sábado",
    "domingo",
];
const DAYS_EN: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
/// The calendar's columns, Sunday first.
pub(in crate::state) const HEADS_PT: [&str; 7] = ["D", "S", "T", "Q", "Q", "S", "S"];
pub(in crate::state) const HEADS_EN: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

/// "segunda-feira, 15 de dezembro" / "Monday, December 15".
pub(in crate::state) fn long_date(month: &Month, pt: bool) -> String {
    let day = weekday(month.year, month.month, month.today) as usize;
    let index = (month.month as usize).saturating_sub(1).min(11);
    if pt {
        format!("{}, {} de {}", DAYS_PT[day], month.today, MONTHS_PT[index])
    } else {
        format!("{}, {} {}", DAYS_EN[day], MONTHS_EN[index], month.today)
    }
}

/// "dezembro de 2026" / "December 2026".
pub(in crate::state) fn month_title(month: &Month, pt: bool) -> String {
    let index = (month.month as usize).saturating_sub(1).min(11);
    if pt {
        format!("{} de {}", MONTHS_PT[index], month.year)
    } else {
        format!("{} {}", MONTHS_EN[index], month.year)
    }
}

/// The month `step` months from `month` (today marked only in `this`).
fn step(month: &Month, by: i32, this: Option<&Month>) -> Month {
    let index = month.year * 12 + month.month as i32 - 1 + by;
    let (year, number) = (index.div_euclid(12), index.rem_euclid(12) as u32 + 1);
    let today = this
        .filter(|this| this.year == year && this.month == number)
        .map_or(0, |this| this.today);
    Month::of(year, number, today)
}

/// The 42 days a month's grid shows, Sunday first: each day's number and
/// whether it belongs to the month.
pub(in crate::state) fn grid(month: &Month) -> Vec<(u32, bool)> {
    let lead = (month.first_weekday + 1) % 7;
    let before = step(month, -1, None).days;
    let mut days = Vec::with_capacity(42);
    for index in 0..lead {
        days.push((before - lead + 1 + index, false));
    }
    for day in 1..=month.days {
        days.push((day, true));
    }
    let mut next = 1;
    while days.len() < 42 {
        days.push((next, false));
        next += 1;
    }
    days
}

impl Centre {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width, height) != self.output {
            self.output = (width.max(1), height.max(1));
            self.dirty = true;
        }
    }

    /// A message came: it leads the list and counts as unread until the
    /// centre opens.
    pub fn push(&mut self, title: &str, body: Option<&str>, time: &str) {
        let note = Note {
            title: title.to_string(),
            body: body.map(str::to_string),
            time: time.to_string(),
        };
        // The same message again (a key pressed twice) replaces the first.
        if self
            .notes
            .first()
            .is_some_and(|first| first.title == note.title && first.body == note.body)
        {
            self.notes[0] = note;
        } else {
            self.notes.insert(0, note);
            self.notes.truncate(KEEP);
            if !self.open {
                self.unread += 1;
            }
        }
        self.dirty = true;
    }

    pub fn set_open(&mut self, open: bool) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.unread = 0;
            self.this_month = Month::current();
            self.shown_month = self.this_month;
        }
        self.hover = None;
        self.held = None;
        self.dirty = true;
    }

    pub fn restyle(&mut self) {
        self.dirty = true;
    }

    pub fn visible(&self) -> bool {
        self.open || self.shown.position() > 0.5
    }

    fn calendar_h() -> f32 {
        PAD + DATE_H + MONTH_H + WEEKDAYS_H + 6.0 * DAY_H + PAD
    }

    /// The bottom of the calendar, on screen.
    fn bottom(&self) -> f32 {
        (self.output.1 - TASKBAR) as f32 - GAP
    }

    /// A note's body in lines, as its card shows it (two at most).
    fn body_lines(note: &Note) -> Vec<String> {
        match (font(), &note.body) {
            (Some(font), Some(body)) => {
                wrap(&font.faces[0], body, (W - 2.0 * PAD - 28.0) as i32, 2)
            }
            _ => Vec::new(),
        }
    }

    fn card_h(note: &Note) -> f32 {
        let lines = Self::body_lines(note).len();
        if lines == 0 {
            return CARD_H;
        }
        let line = font().map_or(18.0, |font| font.faces[0].line_height as f32);
        CARD_H + 8.0 + lines as f32 * line
    }

    /// How many notifications fit over the calendar.
    fn cards_shown(&self) -> usize {
        let room = self.bottom() - Self::calendar_h() - 2.0 * GAP - HEADER_H - PAD;
        let mut used = -CARD_GAP;
        let mut fit = 0;
        for note in &self.notes {
            used += CARD_GAP + Self::card_h(note);
            if used > room {
                break;
            }
            fit += 1;
        }
        fit
    }

    fn notes_h(&self) -> f32 {
        let cards = self.cards_shown();
        let list = if cards == 0 {
            EMPTY_H
        } else {
            self.notes[..cards]
                .iter()
                .map(|note| Self::card_h(note) + CARD_GAP)
                .sum::<f32>()
                - CARD_GAP
        };
        HEADER_H + list + PAD
    }

    /// The two panels on screen: notifications, then the calendar.
    fn panels(&self) -> (Rect, Rect) {
        let x = self.output.0 as f32 - W - GAP;
        let calendar_h = Self::calendar_h();
        let calendar = Rect::new(x, self.bottom() - calendar_h, W, calendar_h);
        let notes_h = self.notes_h();
        let notes = Rect::new(x, calendar.y - GAP - notes_h, W, notes_h);
        (notes, calendar)
    }

    fn card(&self, index: usize) -> Rect {
        let (notes, _) = self.panels();
        let above: f32 = self.notes[..index.min(self.notes.len())]
            .iter()
            .map(|note| Self::card_h(note) + CARD_GAP)
            .sum();
        let height = self.notes.get(index).map_or(CARD_H, Self::card_h);
        Rect::new(
            notes.x + PAD,
            notes.y + HEADER_H + above,
            W - 2.0 * PAD,
            height,
        )
    }

    fn dismiss(&self, index: usize) -> Rect {
        let card = self.card(index);
        Rect::new(card.right() - 38.0, card.y + 10.0, 28.0, 28.0)
    }

    fn clear_rect(&self) -> Rect {
        let (notes, _) = self.panels();
        Rect::new(notes.right() - PAD - 104.0, notes.y + 12.0, 104.0, 30.0)
    }

    fn month_rect(&self) -> Rect {
        let (_, calendar) = self.panels();
        Rect::new(
            calendar.x + PAD - 6.0,
            calendar.y + PAD + DATE_H,
            200.0,
            MONTH_H,
        )
    }

    fn arrow(&self, next: bool) -> Rect {
        let (_, calendar) = self.panels();
        let x = calendar.right() - PAD - if next { ARROW } else { 2.0 * ARROW + 4.0 };
        Rect::new(
            x,
            calendar.y + PAD + DATE_H + (MONTH_H - ARROW) / 2.0,
            ARROW,
            ARROW,
        )
    }

    pub fn contains(&self, point: Point<f64, Logical>) -> bool {
        let (notes, calendar) = self.panels();
        let (x, y) = (point.x as f32, point.y as f32);
        self.open && (notes.contains(x, y) || calendar.contains(x, y))
    }

    fn target_at(&self, point: Point<f64, Logical>) -> Option<Target> {
        if !self.contains(point) {
            return None;
        }
        let (x, y) = (point.x as f32, point.y as f32);
        if !self.notes.is_empty() && self.clear_rect().contains(x, y) {
            return Some(Target::Clear);
        }
        for index in 0..self.cards_shown() {
            if self.dismiss(index).contains(x, y) {
                return Some(Target::Dismiss(index));
            }
            if self.card(index).contains(x, y) {
                return Some(Target::Card(index));
            }
        }
        if self.arrow(false).contains(x, y) {
            return Some(Target::Previous);
        }
        if self.arrow(true).contains(x, y) {
            return Some(Target::Next);
        }
        if self.month_rect().contains(x, y) {
            return Some(Target::Month);
        }
        Some(Target::Panel)
    }

    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.open {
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

    /// A button went down: taken when it is on a panel.
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        let Some(target) = self.target_at(point) else {
            return false;
        };
        self.held = Some(target);
        self.dirty = true;
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(&mut self, point: Point<f64, Logical>) {
        let Some(held) = self.held.take() else {
            return;
        };
        self.dirty = true;
        if self.target_at(point) != Some(held) {
            return;
        }
        match held {
            Target::Clear => self.notes.clear(),
            Target::Dismiss(index) => {
                if index < self.notes.len() {
                    self.notes.remove(index);
                }
            }
            Target::Previous | Target::Next => {
                let by = if held == Target::Next { 1 } else { -1 };
                if let Some(month) = &self.shown_month {
                    self.shown_month = Some(step(month, by, self.this_month.as_ref()));
                }
            }
            Target::Month => self.shown_month = self.this_month,
            Target::Card(_) | Target::Panel => {}
        }
        // The pointer may now be over something else.
        self.hover = self.target_at(point);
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

    /// Where the canvas sits on screen (the panels' area and the margin).
    pub fn canvas_origin(&self) -> (f32, f32) {
        let (notes, _) = self.panels();
        (notes.x - MARGIN, notes.y - MARGIN)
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

    fn state(&self, target: Target) -> Interaction {
        Interaction {
            hover: self.hover == Some(target),
            pressed: self.held == Some(target) && self.hover == Some(target),
            disabled: false,
            focused: false,
        }
    }

    pub fn draw(&self, ink: &Ink, through: Option<Through>) -> Canvas {
        let (notes, calendar) = self.panels();
        let (ox, oy) = self.canvas_origin();
        let width = (W + 2.0 * MARGIN) as i32;
        let height = (calendar.bottom() - oy + MARGIN).ceil() as i32;
        let mut canvas = Canvas::new(width, height);
        // Screen rectangles in canvas pixels.
        let at = |rect: Rect| Rect::new(rect.x - ox, rect.y - oy, rect.w, rect.h);
        for panel in [at(notes), at(calendar)] {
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
        }
        let Some(font) = font() else {
            return canvas;
        };
        let pt = pt();
        let body = &font.faces[0];
        let label = font.label();

        // The notifications.
        let panel = at(notes);
        let title = Rect::new(panel.x + PAD, panel.y + 12.0, 200.0, 30.0);
        canvas.text(
            label,
            if pt {
                "Notificações"
            } else {
                "Notifications"
            },
            title.x as i32,
            kit::baseline_in(label, title),
            ink.text,
            font.coverage,
        );
        if !self.notes.is_empty() {
            let clear = at(self.clear_rect());
            let state = self.state(Target::Clear);
            let fill = if state.pressed {
                with_alpha(ink.text, 0.06)
            } else if state.hover {
                with_alpha(ink.text, 0.10)
            } else {
                with_alpha(ink.text, 0.05)
            };
            fill_rounded(&mut canvas, clear, radius::SMALL, fill);
            let words = if pt { "Limpar tudo" } else { "Clear all" };
            kit::text_centered(&mut canvas, font, body, words, clear, ink.text);
        }
        let shown = self.cards_shown();
        if shown == 0 {
            let rect = Rect::new(panel.x, panel.y + HEADER_H, panel.w, EMPTY_H - 8.0);
            let words = if pt {
                "Sem notificações novas"
            } else {
                "No new notifications"
            };
            kit::text_centered(&mut canvas, font, body, words, rect, ink.muted);
        }
        for (index, note) in self.notes.iter().take(shown).enumerate() {
            let card = at(self.card(index));
            let hovered = matches!(
                self.hover,
                Some(Target::Card(i) | Target::Dismiss(i)) if i == index
            );
            let fill = if hovered {
                with_alpha(ink.text, 0.09)
            } else {
                with_alpha(ink.text, 0.05)
            };
            fill_rounded(&mut canvas, card, radius::MEDIUM, fill);
            let text_x = card.x + 14.0;
            let room = (card.w - 28.0 - 52.0) as i32;
            let name = ellipsize(label, &note.title, room);
            // The title centred in the first 48 px, the body under it.
            let head = Rect::new(card.x, card.y, card.w, CARD_H);
            let first = kit::baseline_in(label, head) as f32;
            canvas.text(
                label,
                &name,
                text_x as i32,
                first as i32,
                ink.text,
                font.coverage,
            );
            if hovered {
                let dismiss = at(self.dismiss(index));
                let state = self.state(Target::Dismiss(index));
                if state.hover {
                    fill_rounded(
                        &mut canvas,
                        dismiss,
                        radius::SMALL,
                        with_alpha(ink.text, 0.10),
                    );
                }
                let (cx, cy) = dismiss.center();
                canvas.cross(cx, cy, 5.0, ink.text);
            } else {
                let time_w = body.measure(&note.time) as f32;
                canvas.text(
                    body,
                    &note.time,
                    (card.right() - 14.0 - time_w) as i32,
                    first as i32,
                    ink.muted,
                    font.coverage,
                );
            }
            {
                let lines = Self::body_lines(note);
                for (line_index, line) in lines.iter().enumerate() {
                    let y = first + 4.0 + (line_index as f32 + 1.0) * body.line_height as f32;
                    canvas.text(
                        body,
                        line,
                        text_x as i32,
                        y as i32,
                        ink.muted,
                        font.coverage,
                    );
                }
            }
        }

        // The calendar.
        let panel = at(calendar);
        let Some(month) = self.shown_month else {
            return canvas;
        };
        if let Some(this) = &self.this_month {
            let row = Rect::new(panel.x + PAD, panel.y + PAD, panel.w - 2.0 * PAD, DATE_H);
            canvas.text(
                label,
                &long_date(this, pt),
                row.x as i32,
                kit::baseline_in(label, row) - 4,
                ink.text,
                font.coverage,
            );
            fill_rounded(
                &mut canvas,
                Rect::new(panel.x, row.bottom() - 1.0, panel.w, 1.0),
                0.0,
                with_alpha(ink.outline, 0.6),
            );
        }
        let month_rect = at(self.month_rect());
        let state = self.state(Target::Month);
        if state.hover && self.shown_month != self.this_month {
            fill_rounded(
                &mut canvas,
                month_rect,
                radius::SMALL,
                with_alpha(ink.text, 0.08),
            );
        }
        canvas.text(
            label,
            &month_title(&month, pt),
            (month_rect.x + 6.0) as i32,
            kit::baseline_in(label, month_rect),
            ink.text,
            font.coverage,
        );
        for next in [false, true] {
            let rect = at(self.arrow(next));
            let state = self.state(if next { Target::Next } else { Target::Previous });
            if state.hover {
                fill_rounded(
                    &mut canvas,
                    rect,
                    radius::SMALL,
                    with_alpha(ink.text, if state.pressed { 0.06 } else { 0.10 }),
                );
            }
            let (cx, cy) = rect.center();
            kit::chevron(&mut canvas, cx, cy, next, ink.text);
        }
        let column = (panel.w - 2.0 * PAD) / 7.0;
        let heads_y = month_rect.bottom();
        let heads = if pt { HEADS_PT } else { HEADS_EN };
        for (index, head) in heads.iter().enumerate() {
            let rect = Rect::new(
                panel.x + PAD + index as f32 * column,
                heads_y,
                column,
                WEEKDAYS_H,
            );
            kit::text_centered(&mut canvas, font, body, head, rect, ink.muted);
        }
        let days_y = heads_y + WEEKDAYS_H;
        for (index, (day, inside)) in grid(&month).into_iter().enumerate() {
            let rect = Rect::new(
                panel.x + PAD + (index % 7) as f32 * column,
                days_y + (index / 7) as f32 * DAY_H,
                column,
                DAY_H,
            );
            let today = inside && month.today == day;
            let color = if today {
                let (cx, cy) = rect.center();
                canvas.disc(cx, cy, 16.0, ink.accent);
                ink.on_accent
            } else if inside {
                ink.text
            } else {
                with_alpha(ink.muted, 0.6)
            };
            let face = if today { label } else { body };
            kit::text_centered(&mut canvas, font, face, &day.to_string(), rect, color);
        }
        canvas
    }

    /// The panels, sliding in from the right as they fade in.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.01 {
            return elements;
        }
        let (ox, oy) = self.canvas_origin();
        let slide = (1.0 - shown) * 24.0;
        let location = Point::from((f64::from(ox) + slide, f64::from(oy)));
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

    fn centre() -> Centre {
        let mut centre = Centre::default();
        centre.set_output(1366, 768);
        centre
    }

    fn point((x, y): (f32, f32)) -> Point<f64, Logical> {
        Point::from((f64::from(x), f64::from(y)))
    }

    #[test]
    fn notes_count_as_unread_until_the_centre_opens() {
        let mut centre = centre();
        centre.push("Tema", Some("Escuro"), "14:30");
        centre.push("Layout", None, "14:31");
        assert_eq!(centre.unread, 2);
        assert_eq!(centre.notes[0].title, "Layout");
        // The same message again replaces the newest.
        centre.push("Layout", None, "14:32");
        assert_eq!(centre.notes.len(), 2);
        assert_eq!(centre.notes[0].time, "14:32");
        centre.set_open(true);
        assert_eq!(centre.unread, 0);
        centre.push("Novo", None, "14:33");
        assert_eq!(centre.unread, 0, "seen as it comes");
    }

    #[test]
    fn the_panels_sit_over_the_taskbar_at_the_right_end() {
        let mut centre = centre();
        centre.set_open(true);
        let (notes, calendar) = centre.panels();
        assert_eq!(calendar.right(), 1366.0 - GAP);
        assert_eq!(calendar.bottom(), (768 - TASKBAR) as f32 - GAP);
        assert!(notes.bottom() < calendar.y);
        assert!(notes.y > 0.0);
    }

    #[test]
    fn only_the_notes_that_fit_are_listed() {
        let mut centre = centre();
        for index in 0..20 {
            centre.push(&format!("Nota {index}"), None, "10:00");
        }
        let shown = centre.cards_shown();
        assert!(shown > 0 && shown < 20);
        let (notes, _) = centre.panels();
        assert!(notes.y >= GAP);
    }

    #[test]
    fn dismiss_and_clear_remove_notes() {
        let mut centre = centre();
        centre.push("Um", None, "10:00");
        centre.push("Dois", None, "10:01");
        centre.set_open(true);
        let dismiss = point(centre.dismiss(0).center());
        assert!(centre.press(dismiss));
        centre.release(dismiss);
        assert_eq!(centre.notes.len(), 1);
        assert_eq!(centre.notes[0].title, "Um");
        let clear = point(centre.clear_rect().center());
        centre.press(clear);
        centre.release(clear);
        assert!(centre.notes.is_empty());
    }

    #[test]
    fn the_arrows_step_through_months_and_the_name_comes_back() {
        let mut centre = centre();
        centre.set_open(true);
        centre.this_month = Some(Month::of(2026, 12, 15));
        centre.shown_month = centre.this_month;
        let next = point(centre.arrow(true).center());
        centre.press(next);
        centre.release(next);
        let shown = centre.shown_month.expect("month");
        assert_eq!((shown.year, shown.month, shown.today), (2027, 1, 0));
        let name = point(centre.month_rect().center());
        centre.press(name);
        centre.release(name);
        assert_eq!(centre.shown_month, centre.this_month);
    }

    #[test]
    fn the_grid_starts_on_sunday_with_the_last_days_before() {
        // December 2026 starts on a Tuesday.
        let days = grid(&Month::of(2026, 12, 15));
        assert_eq!(days.len(), 42);
        assert_eq!(days[0], (29, false));
        assert_eq!(days[2], (1, true));
        assert_eq!(days[32], (31, true));
        assert_eq!(days[33], (1, false));
        assert_eq!(
            long_date(&Month::of(2026, 12, 15), true),
            "terça-feira, 15 de dezembro"
        );
    }

    /// Writes the centre with three notes to `$VERYON_PREVIEW/fluent-centre.png`.
    #[test]
    #[ignore = "writes a picture; run with VERYON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VERYON_PREVIEW") else {
            return;
        };
        let mut panels = Vec::new();
        for mode in [veryon_core::ThemeMode::Dark, veryon_core::ThemeMode::Light] {
            let theme = veryon_core::ThemeConfig {
                seed: "#0067c0".into(),
                mode,
                ..veryon_core::ThemeConfig::default()
            };
            let ink = Ink::from_palette(Some(&theme.palette()));
            let mut centre = centre();
            centre.push(
                "Parte da configuração foi ignorada",
                Some("[layout] gap: invalid type: string \"8\", expected u32"),
                "14:12",
            );
            centre.push("Tema escuro", None, "14:20");
            centre.push(
                "Captura salva",
                Some("~/Imagens/Capturas/2026-12-15 14-31.png"),
                "14:31",
            );
            centre.set_open(true);
            centre.this_month = Some(Month::of(2026, 12, 15));
            centre.shown_month = centre.this_month;
            let (notes, _) = centre.panels();
            centre.hover = Some(Target::Card(1));
            let _ = notes;
            panels.push(centre.draw(&ink, None));
        }
        let (pw, ph) = (panels[0].width, panels[0].height);
        let (w, h) = (2 * pw + 20, ph);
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
        for (index, panel) in panels.iter().enumerate() {
            let x0 = index as i32 * (pw + 20);
            for y in 0..panel.height {
                for x in 0..panel.width {
                    let i = ((y * panel.width + x) * 4) as usize;
                    let alpha = f32::from(panel.pixels[i + 3]) / 255.0;
                    if alpha > 0.0 {
                        let color = [
                            f32::from(panel.pixels[i + 2]) / 255.0 / alpha,
                            f32::from(panel.pixels[i + 1]) / 255.0 / alpha,
                            f32::from(panel.pixels[i]) / 255.0 / alpha,
                            1.0,
                        ];
                        scene.blend(x0 + x, y, color, alpha);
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
            std::path::PathBuf::from(dir).join("fluent-centre.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }
}

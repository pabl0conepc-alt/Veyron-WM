//! The Fluent shell's start menu: a panel over the taskbar with a search
//! field, the pinned apps, the apps opened lately and the user with the
//! power button. Typing searches; "All apps" lists everything by letter.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use smithay::{
    backend::renderer::{element::memory::MemoryRenderBuffer, gles::GlesRenderer},
    utils::{Logical, Point},
};
use veyron_core::{DesktopEntry, Spring, SpringConfig, TaskbarAlign};

use super::super::menu::{empty_buffer, Colors, MenuAction};
use super::super::orb::icons::{Icon, ICON_SIZE};
use super::super::orb::{push, upload};
use super::super::ZoomElement;
use super::launchpad::{filter, fold, Key};
use super::taskbar::{IconCache, HEIGHT as TASKBAR};
use super::{paint_through, Through};
use crate::ui::kit::{self, fill_rounded, ButtonKind, Interaction, Rect};
use crate::ui::tokens::{radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, Canvas};

const W: f32 = 560.0;
const H: f32 = 600.0;
/// Room around the panel for its shadow.
const MARGIN: f32 = 28.0;
const PAD: f32 = 24.0;
const SEARCH_H: f32 = 36.0;
/// Top of the first section, under the search field.
const BODY: f32 = PAD + SEARCH_H + 20.0;
const HEADING_H: f32 = 28.0;
const COLUMNS: usize = 6;
const CELL_H: f32 = 80.0;
const PINNED_ROWS: usize = 3;
const BIG_ICON: f64 = 32.0;
const SMALL_ICON: f64 = 24.0;
const ROW_H: f32 = 40.0;
const LETTER_H: f32 = 30.0;
const RECENT_H: f32 = 48.0;
const RECENT_MAX: usize = 4;
const FOOTER_H: f32 = 60.0;
const POWER_ROW: f32 = 34.0;
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// Three clicks on the power button, each within this of the one before,
/// start the shutdown countdown.
const TRIPLE_GAP: Duration = Duration::from_millis(500);
/// How long the countdown runs before the machine shuts down. Any click on
/// the menu, Escape or closing the menu stops it.
const COUNTDOWN: Duration = Duration::from_secs(3);
const OPEN: SpringConfig = SpringConfig::GENTLE;
const SCROLL: SpringConfig = SpringConfig::QUICK;
const POWER: [MenuAction; 6] = [
    MenuAction::Lock,
    MenuAction::Suspend,
    MenuAction::Logout,
    MenuAction::Hibernate,
    MenuAction::Reboot,
    MenuAction::PowerOff,
];

/// What the menu asks the compositor to do.
#[derive(Debug, Clone, PartialEq)]
pub enum StartOutput {
    Launch(DesktopEntry),
    Power(MenuAction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    All,
}

/// A line of the long lists.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    Letter(char),
    App(DesktopEntry),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Letter(_) => LETTER_H,
            Row::App(_) => ROW_H,
        }
    }
}

/// Something in the menu that answers the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Toggle,
    Pinned(usize),
    Recent(usize),
    Row(usize),
    Power,
    PowerItem(usize),
    /// Inside the panel, on nothing.
    Panel,
}

#[derive(Debug)]
pub struct Start {
    pub open: bool,
    output: (i32, i32),
    align: TaskbarAlign,
    apps: Vec<DesktopEntry>,
    pinned: Vec<DesktopEntry>,
    recent: Vec<DesktopEntry>,
    view: View,
    query: String,
    /// The search result Enter starts.
    selected: usize,
    scroll: f32,
    scroll_spring: Spring,
    hover: Option<Target>,
    held: Option<Target>,
    power_open: bool,
    confirm: Option<(MenuAction, Instant)>,
    /// When the last clicks on the power button came, and how many in a row.
    power_clicks: Option<(u8, Instant)>,
    /// A running shutdown countdown: when it ends.
    shutdown_at: Option<Instant>,
    /// The whole seconds the countdown showed when last drawn.
    shutdown_shown: u64,
    user: String,
    shown: Spring,
    buffer: MemoryRenderBuffer,
    drawn: (i32, i32),
    dirty: bool,
    icons: IconCache,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            open: false,
            output: (1, 1),
            align: TaskbarAlign::Center,
            apps: Vec::new(),
            pinned: Vec::new(),
            recent: Vec::new(),
            view: View::Home,
            query: String::new(),
            selected: 0,
            scroll: 0.0,
            scroll_spring: Spring::new(0.0),
            hover: None,
            held: None,
            power_open: false,
            confirm: None,
            power_clicks: None,
            shutdown_at: None,
            shutdown_shown: 0,
            user: user_name(),
            shown: Spring::new(0.0),
            buffer: empty_buffer(),
            drawn: (0, 0),
            dirty: true,
            icons: IconCache::default(),
        }
    }
}

/// The user's name for the footer: the account's full name when it has
/// one, else the login name with a capital.
fn user_name() -> String {
    let login = std::env::var("USER").unwrap_or_default();
    let full = std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                (fields.first() == Some(&login.as_str()))
                    .then(|| {
                        fields
                            .get(4)
                            .map(|gecos| gecos.split(',').next().unwrap_or("").trim().to_string())
                    })
                    .flatten()
                    .filter(|name| !name.is_empty())
            })
        });
    full.unwrap_or_else(|| {
        let mut chars = login.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    })
}

fn pt() -> bool {
    crate::notify::portuguese()
}

impl Start {
    pub fn set_output(&mut self, width: i32, height: i32) {
        if (width, height) != self.output {
            self.output = (width.max(1), height.max(1));
            self.dirty = true;
        }
    }

    pub fn set_align(&mut self, align: TaskbarAlign) {
        if align != self.align {
            self.align = align;
            self.dirty = true;
        }
    }

    /// Every installed app and the pinned ones.
    pub fn set_apps(&mut self, apps: &[DesktopEntry], pinned: Vec<DesktopEntry>) {
        if apps != self.apps.as_slice() || pinned != self.pinned {
            self.apps = apps.to_vec();
            self.pinned = pinned;
            self.dirty = true;
        }
    }

    /// An app was started: it leads the recent ones.
    pub fn note_launch(&mut self, entry: &DesktopEntry) {
        self.recent.retain(|app| app.app_id != entry.app_id);
        self.recent.insert(0, entry.clone());
        self.recent.truncate(RECENT_MAX);
        self.dirty = true;
    }

    pub fn restyle(&mut self) {
        self.icons = IconCache::default();
        self.dirty = true;
    }

    pub fn set_open(&mut self, open: bool) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.view = View::Home;
            self.query.clear();
            self.selected = 0;
            self.scroll = 0.0;
            self.scroll_spring = Spring::new(0.0);
            self.power_open = false;
            self.confirm = None;
        }
        self.shutdown_at = None;
        self.power_clicks = None;
        self.hover = None;
        self.held = None;
        self.dirty = true;
    }

    pub fn visible(&self) -> bool {
        self.open || self.shown.position() > 0.5
    }

    fn size(&self) -> (f32, f32) {
        let room = (self.output.1 - TASKBAR) as f32 - 24.0;
        (W.min(self.output.0 as f32 - 24.0), H.min(room).max(240.0))
    }

    /// The panel's place on screen (without its shadow).
    fn rect(&self) -> Rect {
        let (w, h) = self.size();
        let x = match self.align {
            TaskbarAlign::Center => (self.output.0 as f32 - w) / 2.0,
            TaskbarAlign::Left => 12.0,
        };
        let y = (self.output.1 - TASKBAR) as f32 - 12.0 - h;
        Rect::new(x.round(), y.round(), w, h)
    }

    /// A point on screen in panel pixels.
    fn local(&self, point: Point<f64, Logical>) -> (f32, f32) {
        let rect = self.rect();
        (point.x as f32 - rect.x, point.y as f32 - rect.y)
    }

    pub fn contains(&self, point: Point<f64, Logical>) -> bool {
        let rect = self.rect();
        self.open && rect.contains(point.x as f32, point.y as f32)
    }

    fn rows(&self) -> Vec<Row> {
        if !self.query.trim().is_empty() {
            return filter(&self.apps, &self.query)
                .into_iter()
                .map(Row::App)
                .collect();
        }
        let mut rows = Vec::new();
        let mut letter = None;
        for app in filter(&self.apps, "") {
            let first = fold(&app.name)
                .chars()
                .next()
                .map(|c| {
                    if c.is_alphabetic() {
                        c.to_ascii_uppercase()
                    } else {
                        '#'
                    }
                })
                .unwrap_or('#');
            if letter != Some(first) {
                letter = Some(first);
                rows.push(Row::Letter(first));
            }
            rows.push(Row::App(app));
        }
        rows
    }

    fn listing(&self) -> bool {
        self.view == View::All || !self.query.trim().is_empty()
    }

    /// Where the long list sits in the panel: its top and bottom.
    fn list_area(&self) -> (f32, f32) {
        let (_, h) = self.size();
        let top = if self.query.trim().is_empty() {
            BODY + HEADING_H + 8.0
        } else {
            BODY
        };
        (top, h - FOOTER_H - 8.0)
    }

    fn content_height(&self) -> f32 {
        self.rows().iter().map(Row::height).sum()
    }

    fn max_scroll(&self) -> f32 {
        let (top, bottom) = self.list_area();
        (self.content_height() - (bottom - top)).max(0.0)
    }

    /// Each row with its top in panel pixels (scrolled).
    fn placed_rows(&self) -> Vec<(Row, f32)> {
        let (top, _) = self.list_area();
        let mut y = top - self.scroll_spring.position() as f32;
        self.rows()
            .into_iter()
            .map(|row| {
                let at = y;
                y += row.height();
                (row, at)
            })
            .collect()
    }

    fn cell(&self, index: usize) -> Rect {
        let (w, _) = self.size();
        let width = (w - 2.0 * PAD) / COLUMNS as f32;
        let (column, row) = (index % COLUMNS, index / COLUMNS);
        Rect::new(
            PAD + column as f32 * width,
            BODY + HEADING_H + 8.0 + row as f32 * CELL_H,
            width,
            CELL_H,
        )
    }

    fn recent_rect(&self, index: usize) -> Rect {
        let (w, _) = self.size();
        let width = (w - 2.0 * PAD) / 2.0;
        let top = BODY + HEADING_H + 8.0 + PINNED_ROWS as f32 * CELL_H + 8.0 + HEADING_H + 4.0;
        Rect::new(
            PAD + (index % 2) as f32 * width,
            top + (index / 2) as f32 * RECENT_H,
            width - 8.0,
            RECENT_H - 4.0,
        )
    }

    fn toggle_rect(&self) -> Rect {
        let (w, _) = self.size();
        Rect::new(w - PAD - 132.0, BODY, 132.0, HEADING_H)
    }

    fn power_rect(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new(w - PAD - 40.0, h - FOOTER_H + 10.0, 40.0, 40.0)
    }

    fn power_menu_rect(&self) -> Rect {
        let power = self.power_rect();
        let height = POWER.len() as f32 * POWER_ROW + 12.0;
        Rect::new(power.right() - 190.0, power.y - height - 6.0, 190.0, height)
    }

    fn power_item_rect(&self, index: usize) -> Rect {
        let menu = self.power_menu_rect();
        Rect::new(
            menu.x + 6.0,
            menu.y + 6.0 + index as f32 * POWER_ROW,
            menu.w - 12.0,
            POWER_ROW,
        )
    }

    fn pinned_shown(&self) -> usize {
        self.pinned.len().min(COLUMNS * PINNED_ROWS)
    }

    fn target_at(&self, point: Point<f64, Logical>) -> Option<Target> {
        if !self.contains(point) {
            return None;
        }
        let (x, y) = self.local(point);
        if self.power_open {
            for index in 0..POWER.len() {
                if self.power_item_rect(index).contains(x, y) {
                    return Some(Target::PowerItem(index));
                }
            }
        }
        if self.power_rect().contains(x, y) {
            return Some(Target::Power);
        }
        if self.query.trim().is_empty() && self.toggle_rect().contains(x, y) {
            return Some(Target::Toggle);
        }
        if self.listing() {
            let (top, bottom) = self.list_area();
            if y >= top && y < bottom {
                let (w, _) = self.size();
                for (index, (row, at)) in self.placed_rows().into_iter().enumerate() {
                    if matches!(row, Row::App(_))
                        && Rect::new(PAD - 8.0, at, w - 2.0 * PAD + 16.0, ROW_H).contains(x, y)
                    {
                        return Some(Target::Row(index));
                    }
                }
            }
            return Some(Target::Panel);
        }
        for index in 0..self.pinned_shown() {
            if self.cell(index).contains(x, y) {
                return Some(Target::Pinned(index));
            }
        }
        for index in 0..self.recent.len() {
            if self.recent_rect(index).contains(x, y) {
                return Some(Target::Recent(index));
            }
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

    /// A button went down: taken when it is on the panel. A press outside
    /// is the caller's to close the menu with.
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

    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<StartOutput> {
        let held = self.held.take()?;
        self.dirty = true;
        if self.target_at(point) != Some(held) {
            return None;
        }
        // During the countdown any click on the menu stops it, and does
        // nothing else.
        if self.shutdown_at.take().is_some() {
            self.power_clicks = None;
            return None;
        }
        match held {
            Target::Toggle => {
                self.view = if self.view == View::Home {
                    View::All
                } else {
                    View::Home
                };
                self.scroll = 0.0;
                self.scroll_spring = Spring::new(0.0);
                None
            }
            Target::Pinned(index) => self.launch(self.pinned.get(index)?.clone()),
            Target::Recent(index) => self.launch(self.recent.get(index)?.clone()),
            Target::Row(index) => match self.rows().get(index)? {
                Row::App(entry) => self.launch(entry.clone()),
                Row::Letter(_) => None,
            },
            Target::Power => {
                let clicks = match self.power_clicks {
                    Some((count, at)) if now.duration_since(at) <= TRIPLE_GAP => count + 1,
                    _ => 1,
                };
                self.confirm = None;
                if clicks >= 3 {
                    self.power_clicks = None;
                    self.power_open = true;
                    self.shutdown_at = Some(now + COUNTDOWN);
                    self.shutdown_shown = COUNTDOWN.as_secs();
                } else {
                    self.power_clicks = Some((clicks, now));
                    self.power_open = !self.power_open;
                }
                None
            }
            Target::PowerItem(index) => {
                let action = *POWER.get(index)?;
                if action.needs_confirmation()
                    && self.confirm.is_none_or(|(asked, at)| {
                        asked != action || now.duration_since(at) > CONFIRM_FOR
                    })
                {
                    self.confirm = Some((action, now));
                    return None;
                }
                self.set_open(false);
                Some(StartOutput::Power(action))
            }
            Target::Panel => {
                if self.power_open {
                    self.power_open = false;
                }
                None
            }
        }
    }

    fn launch(&mut self, entry: DesktopEntry) -> Option<StartOutput> {
        self.note_launch(&entry);
        self.set_open(false);
        Some(StartOutput::Launch(entry))
    }

    /// A key while the menu is open: typing searches.
    pub fn key(&mut self, key: Key) -> Option<StartOutput> {
        self.dirty = true;
        match key {
            Key::Char(c) if !c.is_control() => {
                self.query.push(c);
                self.selected = 0;
                self.scroll_to(0.0, true);
                None
            }
            Key::Char(_) | Key::Left | Key::Right => None,
            Key::Backspace => {
                self.query.pop();
                self.selected = 0;
                self.scroll_to(0.0, true);
                None
            }
            Key::Escape => {
                if self.shutdown_at.take().is_some() {
                    self.power_clicks = None;
                } else if self.power_open {
                    self.power_open = false;
                } else if !self.query.is_empty() {
                    self.query.clear();
                    self.selected = 0;
                } else if self.view == View::All {
                    self.view = View::Home;
                } else {
                    self.set_open(false);
                }
                None
            }
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            Key::Down => {
                let count = self.results().len();
                if count > 0 {
                    self.selected = (self.selected + 1).min(count - 1);
                }
                None
            }
            Key::Enter => {
                let entry = if self.query.trim().is_empty() {
                    self.pinned.first().cloned()
                } else {
                    self.results().get(self.selected).cloned()
                }?;
                self.launch(entry)
            }
        }
    }

    fn results(&self) -> Vec<DesktopEntry> {
        if self.query.trim().is_empty() {
            return Vec::new();
        }
        filter(&self.apps, &self.query)
    }

    /// The wheel scrolls the long lists.
    pub fn scroll(&mut self, notches: f64) -> bool {
        if !self.open || !self.listing() {
            return false;
        }
        self.scroll_to(self.scroll + notches as f32 * ROW_H * 1.5, false);
        true
    }

    fn scroll_to(&mut self, scroll: f32, snap: bool) {
        self.scroll = scroll.clamp(0.0, self.max_scroll());
        if snap {
            self.scroll_spring = Spring::new(f64::from(self.scroll));
        }
        self.dirty = true;
    }

    /// The countdown ran out: close the menu and shut down.
    pub fn due(&mut self, now: Instant) -> Option<StartOutput> {
        let at = self.shutdown_at?;
        if now < at {
            return None;
        }
        self.set_open(false);
        Some(StartOutput::Power(MenuAction::PowerOff))
    }

    /// Whole seconds left on the countdown, rounded up.
    fn shutdown_left(&self, now: Instant) -> Option<u64> {
        let left = self.shutdown_at?.saturating_duration_since(now);
        Some(left.as_millis().div_ceil(1000) as u64)
    }

    pub fn tick(&mut self, dt: f64) -> bool {
        let mut changed = false;
        let target = if self.open { 100.0 } else { 0.0 };
        if !self.shown.is_settled(target, &OPEN) {
            self.shown.step(target, dt, &OPEN);
            if self.shown.is_settled(target, &OPEN) {
                self.shown.set_position(target);
            }
            changed = true;
        }
        let scroll = f64::from(self.scroll);
        if !self.scroll_spring.is_settled(scroll, &SCROLL) {
            self.scroll_spring.step(scroll, dt, &SCROLL);
            if self.scroll_spring.is_settled(scroll, &SCROLL) {
                self.scroll_spring.set_position(scroll);
            }
            self.dirty = true;
            changed = true;
        }
        if self
            .confirm
            .is_some_and(|(_, at)| at.elapsed() > CONFIRM_FOR)
        {
            self.confirm = None;
            self.dirty = true;
        }
        if let Some(left) = self.shutdown_left(Instant::now()) {
            if left != self.shutdown_shown {
                self.shutdown_shown = left;
                self.dirty = true;
            }
        }
        changed
    }

    pub fn moving(&self) -> bool {
        let target = if self.open { 100.0 } else { 0.0 };
        !self.shown.is_settled(target, &OPEN)
            || !self
                .scroll_spring
                .is_settled(f64::from(self.scroll), &SCROLL)
            || (self.dirty && self.visible())
            || self.shutdown_at.is_some()
    }

    pub fn prepare(
        &mut self,
        icons: &HashMap<String, Icon>,
        colors: &Colors,
        ink: &Ink,
        through: Option<Through>,
    ) -> bool {
        if !self.visible() {
            return false;
        }
        let mut entries: Vec<DesktopEntry> = self.pinned.clone();
        entries.extend(self.recent.iter().cloned());
        if self.listing() {
            entries.extend(self.rows().into_iter().filter_map(|row| match row {
                Row::App(entry) => Some(entry),
                Row::Letter(_) => None,
            }));
        }
        for entry in &entries {
            self.icons
                .prepare(&entry.app_id, &entry.name, Some(entry), icons, colors);
        }
        if !self.dirty {
            return false;
        }
        self.dirty = false;
        let canvas = self.draw(ink, through);
        upload(&mut self.buffer, &mut self.drawn, &canvas);
        true
    }

    /// The panel's picture, with room for its shadow.
    pub fn draw(&self, ink: &Ink, through: Option<Through>) -> Canvas {
        let (w, h) = self.size();
        let mut canvas = Canvas::new((w + 2.0 * MARGIN) as i32, (h + 2.0 * MARGIN) as i32);
        let panel = Rect::new(MARGIN, MARGIN, w, h);
        kit::shadow(&mut canvas, panel, radius::LARGE, Elevation::Overlay, ink);
        let tint = if let Some(through) = through {
            let shape = |px: f32, py: f32| {
                0.5 - crate::ui::rounded_rect(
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
        let Some(font) = font() else {
            return canvas;
        };
        // Everything below is in panel pixels; shift by the margin.
        let at = |rect: Rect| Rect::new(rect.x + MARGIN, rect.y + MARGIN, rect.w, rect.h);
        let pt = pt();
        let label = font.label();
        let body = &font.faces[0];

        let search = at(Rect::new(PAD, PAD, w - 2.0 * PAD, SEARCH_H));
        let placeholder = if pt {
            "Pesquisar apps"
        } else {
            "Search for apps"
        };
        kit::search_field(
            &mut canvas,
            font,
            search,
            &self.query,
            placeholder,
            true,
            true,
            ink,
        );

        let state = |target: Target| Interaction {
            hover: self.hover == Some(target),
            pressed: self.held == Some(target) && self.hover == Some(target),
            disabled: false,
            focused: false,
        };
        let heading = |canvas: &mut Canvas, text: &str, y: f32| {
            let rect = at(Rect::new(PAD + 4.0, y, 200.0, HEADING_H));
            canvas.text(
                label,
                text,
                rect.x as i32,
                kit::baseline_in(label, rect),
                ink.text,
                font.coverage,
            );
        };

        if self.query.trim().is_empty() {
            let (title, button) = match (self.view, pt) {
                (View::Home, true) => ("Fixados", "Todos os apps"),
                (View::Home, false) => ("Pinned", "All apps"),
                (View::All, true) => ("Todos os apps", "Voltar"),
                (View::All, false) => ("All apps", "Back"),
            };
            heading(&mut canvas, title, BODY);
            let toggle = at(self.toggle_rect());
            let toggle_state = state(Target::Toggle);
            let fill = if toggle_state.hover {
                with_alpha(ink.text, 0.10)
            } else {
                with_alpha(ink.text, 0.05)
            };
            fill_rounded(&mut canvas, toggle, radius::SMALL, fill);
            // The words and a chevron: after them going forward, before them
            // going back (the font has no arrows of its own).
            let forward = self.view == View::Home;
            let text_w = body.measure(button) as f32;
            let group = text_w + 14.0;
            let left = toggle.x + (toggle.w - group) / 2.0;
            let (text_x, chevron_x) = if forward {
                (left, left + text_w + 9.0)
            } else {
                (left + 14.0, left + 4.0)
            };
            let (_, cy) = toggle.center();
            canvas.text(
                body,
                button,
                text_x.round() as i32,
                kit::baseline_in(body, toggle),
                ink.text,
                font.coverage,
            );
            kit::chevron(&mut canvas, chevron_x, cy, forward, ink.text);
        }

        if self.listing() {
            let (top, bottom) = self.list_area();
            for (index, (row, y)) in self.placed_rows().into_iter().enumerate() {
                if y < top - 1.0 || y + row.height() > bottom + 1.0 {
                    continue;
                }
                match row {
                    Row::Letter(letter) => {
                        let rect = at(Rect::new(PAD + 4.0, y, 40.0, LETTER_H));
                        canvas.text(
                            label,
                            &letter.to_string(),
                            rect.x as i32,
                            kit::baseline_in(label, rect),
                            ink.accent,
                            font.coverage,
                        );
                    }
                    Row::App(entry) => {
                        let rect = at(Rect::new(PAD - 8.0, y, w - 2.0 * PAD + 16.0, ROW_H));
                        let selected = !self.query.trim().is_empty()
                            && self.result_index(index) == Some(self.selected);
                        let row_state = state(Target::Row(index));
                        let fill = if row_state.pressed {
                            with_alpha(ink.text, 0.06)
                        } else if row_state.hover || selected {
                            with_alpha(ink.text, 0.09)
                        } else {
                            [0.0; 4]
                        };
                        fill_rounded(&mut canvas, rect, radius::SMALL, fill);
                        if selected {
                            let bar = Rect::new(rect.x + 2.0, rect.y + 12.0, 3.0, rect.h - 24.0);
                            fill_rounded(&mut canvas, bar, 1.5, ink.accent);
                        }
                        let name = ellipsize(body, &entry.name, (rect.w - 64.0) as i32);
                        canvas.text(
                            body,
                            &name,
                            (rect.x + 52.0) as i32,
                            kit::baseline_in(body, rect),
                            ink.text,
                            font.coverage,
                        );
                    }
                }
            }
            if !self.query.trim().is_empty() && self.results().is_empty() {
                let rect = at(Rect::new(PAD, BODY + 20.0, w - 2.0 * PAD, 30.0));
                let text = if pt {
                    "Nenhum app encontrado"
                } else {
                    "No apps found"
                };
                kit::text_centered(&mut canvas, font, body, text, rect, ink.muted);
            }
        } else {
            for (index, entry) in self.pinned.iter().take(self.pinned_shown()).enumerate() {
                let cell = self.cell(index);
                let rect = at(cell.inset(3.0));
                let cell_state = state(Target::Pinned(index));
                if cell_state.hover {
                    fill_rounded(
                        &mut canvas,
                        rect,
                        radius::MEDIUM,
                        with_alpha(ink.text, if cell_state.pressed { 0.06 } else { 0.09 }),
                    );
                }
                let name = ellipsize(body, &entry.name, (rect.w - 6.0) as i32);
                let text = Rect::new(rect.x, rect.y + 48.0, rect.w, 22.0);
                kit::text_centered(&mut canvas, font, body, &name, text, ink.text);
            }
            if self.pinned.is_empty() {
                let rect = at(Rect::new(PAD, BODY + HEADING_H + 20.0, w - 2.0 * PAD, 40.0));
                let text = if pt {
                    "Fixe apps pelo clique direito na barra"
                } else {
                    "Pin apps with a right click on the taskbar"
                };
                kit::text_centered(&mut canvas, font, body, text, rect, ink.muted);
            }
            let recent_top = BODY + HEADING_H + 8.0 + PINNED_ROWS as f32 * CELL_H + 8.0;
            heading(
                &mut canvas,
                if pt { "Recomendados" } else { "Recommended" },
                recent_top,
            );
            for (index, entry) in self.recent.iter().enumerate() {
                let rect = at(self.recent_rect(index));
                let recent_state = state(Target::Recent(index));
                if recent_state.hover {
                    fill_rounded(
                        &mut canvas,
                        rect,
                        radius::MEDIUM,
                        with_alpha(ink.text, 0.09),
                    );
                }
                let name = ellipsize(body, &entry.name, (rect.w - 60.0) as i32);
                canvas.text(
                    body,
                    &name,
                    (rect.x + 48.0) as i32,
                    kit::baseline_in(body, rect),
                    ink.text,
                    font.coverage,
                );
            }
            if self.recent.is_empty() {
                let rect = at(Rect::new(
                    PAD + 4.0,
                    recent_top + HEADING_H + 4.0,
                    w - 2.0 * PAD,
                    30.0,
                ));
                let text = if pt {
                    "Os apps que você abrir aparecem aqui"
                } else {
                    "Apps you open show up here"
                };
                canvas.text(
                    body,
                    text,
                    rect.x as i32,
                    kit::baseline_in(body, rect),
                    ink.muted,
                    font.coverage,
                );
            }
        }

        // The footer: a band with the user and the power button.
        let footer = at(Rect::new(0.0, h - FOOTER_H, w, FOOTER_H));
        let band = Rect::new(footer.x, footer.y, footer.w, footer.h);
        kit::fill_bottom(&mut canvas, band, radius::LARGE, with_alpha(ink.text, 0.04));
        fill_rounded(
            &mut canvas,
            Rect::new(footer.x, footer.y, footer.w, 1.0),
            0.0,
            with_alpha(ink.outline, 0.6),
        );
        let (_, cy) = footer.center();
        let avatar = (footer.x + PAD + 16.0, cy);
        canvas.disc(avatar.0, avatar.1, 16.0, ink.accent);
        let initial: String = self
            .user
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        kit::text_centered(
            &mut canvas,
            font,
            label,
            &initial,
            Rect::new(avatar.0 - 16.0, avatar.1 - 16.0, 32.0, 32.0),
            ink.on_accent,
        );
        canvas.text(
            body,
            &self.user,
            (avatar.0 + 26.0) as i32,
            kit::baseline_in(body, footer),
            ink.text,
            font.coverage,
        );
        let power = at(self.power_rect());
        let power_state = state(Target::Power);
        let lit = Interaction {
            hover: power_state.hover || self.power_open,
            ..power_state
        };
        kit::button(&mut canvas, font, power, "", ButtonKind::Subtle, lit, ink);
        let (px, py) = power.center();
        power_glyph(&mut canvas, px, py, ink.text);

        if self.power_open {
            let menu = at(self.power_menu_rect());
            kit::shadow(&mut canvas, menu, radius::MEDIUM, Elevation::Raised, ink);
            fill_rounded(&mut canvas, menu, radius::MEDIUM, ink.raised);
            kit::stroke_rounded(
                &mut canvas,
                menu,
                radius::MEDIUM,
                1.0,
                with_alpha(ink.outline, 0.8),
            );
            // The countdown takes the whole menu: a red band with the
            // seconds left, and how to stop it.
            if self.shutdown_at.is_some() {
                let band = Rect::new(menu.x + 6.0, menu.y + 6.0, menu.w - 12.0, menu.h - 12.0);
                fill_rounded(&mut canvas, band, radius::SMALL, ink.danger);
                let seconds = self.shutdown_shown;
                let (title, hint) = if pt {
                    (format!("Desligando em {seconds} s"), "Clique para cancelar")
                } else {
                    (format!("Shutting down in {seconds} s"), "Click to cancel")
                };
                let middle = band.y + band.h / 2.0;
                kit::text_centered(
                    &mut canvas,
                    font,
                    body,
                    &title,
                    Rect::new(band.x, middle - 26.0, band.w, 26.0),
                    ink.on_danger,
                );
                kit::text_centered(
                    &mut canvas,
                    font,
                    label,
                    hint,
                    Rect::new(band.x, middle + 2.0, band.w, 22.0),
                    with_alpha(ink.on_danger, 0.85),
                );
            }
            let rows: &[MenuAction] = if self.shutdown_at.is_some() {
                &[]
            } else {
                &POWER
            };
            for (index, action) in rows.iter().enumerate() {
                let rect = at(self.power_item_rect(index));
                let item_state = state(Target::PowerItem(index));
                let asking = self.confirm.is_some_and(|(asked, _)| asked == *action);
                if asking {
                    fill_rounded(&mut canvas, rect, radius::SMALL, ink.danger);
                } else if item_state.hover {
                    fill_rounded(&mut canvas, rect, radius::SMALL, with_alpha(ink.text, 0.09));
                }
                let text = if asking {
                    if pt {
                        format!("{}? Clique de novo", action.label(true))
                    } else {
                        format!("{}? Click again", action.label(false))
                    }
                } else {
                    action.label(pt).to_string()
                };
                let color = if asking { ink.on_danger } else { ink.text };
                canvas.text(
                    body,
                    &text,
                    (rect.x + 12.0) as i32,
                    kit::baseline_in(body, rect),
                    color,
                    font.coverage,
                );
            }
        }
        canvas
    }

    /// The position among the search results of list row `index`.
    fn result_index(&self, index: usize) -> Option<usize> {
        // With a query the rows are only results, one per app.
        (!self.query.trim().is_empty()).then_some(index)
    }

    /// The panel and the app icons over it.
    pub fn elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let shown = (self.shown.position() / 100.0).clamp(0.0, 1.0);
        if shown < 0.01 {
            return elements;
        }
        let panel = self.rect();
        // It rises a little as it fades in.
        let lift = (1.0 - shown) * 16.0;
        let (x0, y0) = (f64::from(panel.x), f64::from(panel.y) + lift);
        let alpha = shown as f32;
        let icon = |elements: &mut Vec<ZoomElement>,
                    renderer: &mut GlesRenderer,
                    entry: &DesktopEntry,
                    cx: f64,
                    cy: f64,
                    size: f64| {
            if let Some(buffer) = self.icons.get(&entry.app_id, Some(entry)) {
                let location = Point::from((x0 + cx - size / 2.0, y0 + cy - size / 2.0));
                let scale = size / f64::from(ICON_SIZE);
                push(
                    elements,
                    renderer,
                    buffer,
                    location,
                    alpha,
                    location,
                    (scale, scale),
                );
            }
        };
        if self.listing() {
            let (top, bottom) = self.list_area();
            for (row, y) in self.placed_rows() {
                if y < top - 1.0 || y + row.height() > bottom + 1.0 {
                    continue;
                }
                if let Row::App(entry) = &row {
                    let cx = f64::from(PAD - 8.0) + 26.0;
                    icon(
                        &mut elements,
                        renderer,
                        entry,
                        cx,
                        f64::from(y + ROW_H / 2.0),
                        SMALL_ICON,
                    );
                }
            }
        } else {
            for (index, entry) in self.pinned.iter().take(self.pinned_shown()).enumerate() {
                let cell = self.cell(index).inset(3.0);
                let (cx, _) = cell.center();
                let pressed = self.held == Some(Target::Pinned(index))
                    && self.hover == Some(Target::Pinned(index));
                let size = if pressed { BIG_ICON * 0.88 } else { BIG_ICON };
                icon(
                    &mut elements,
                    renderer,
                    entry,
                    f64::from(cx),
                    f64::from(cell.y) + 26.0,
                    size,
                );
            }
            for (index, entry) in self.recent.iter().enumerate() {
                let rect = self.recent_rect(index);
                let (_, cy) = rect.center();
                icon(
                    &mut elements,
                    renderer,
                    entry,
                    f64::from(rect.x) + 24.0,
                    f64::from(cy),
                    SMALL_ICON,
                );
            }
        }
        let location = Point::from((x0 - f64::from(MARGIN), y0 - f64::from(MARGIN)));
        push(
            &mut elements,
            renderer,
            &self.buffer,
            location,
            alpha,
            location,
            (1.0, 1.0),
        );
        elements
    }

    /// Where the panel's canvas sits on screen, for the frosted wallpaper.
    pub fn canvas_origin(&self) -> (f32, f32) {
        let rect = self.rect();
        (rect.x - MARGIN, rect.y - MARGIN)
    }
}

/// The power symbol: a ring open at the top with a bar through the gap.
fn power_glyph(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let reach = 10;
    for y in cy as i32 - reach..=cy as i32 + reach {
        for x in cx as i32 - reach..=cx as i32 + reach {
            let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let distance = px.hypot(py);
            // The ring, without the wedge at the top.
            let open = py < 0.0 && px.abs() < -py * 0.75;
            let ring = if open {
                f32::MAX
            } else {
                (distance - 7.0).abs() - 0.8
            };
            // The bar, from the centre up through the gap.
            let t = py.clamp(-9.0, -1.5);
            let bar = px.hypot(py - t) - 0.9;
            let coverage = (0.5 - ring.min(bar)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend(x, y, color, coverage);
            }
        }
    }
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

    fn start() -> Start {
        let mut start = Start::default();
        start.set_output(1366, 768);
        let apps = vec![
            entry("firefox", "Firefox"),
            entry("kitty", "kitty"),
            entry("org.kde.dolphin", "Dolphin"),
            entry("gimp", "GIMP"),
            entry("blender", "Blender"),
        ];
        start.set_apps(&apps, vec![apps[0].clone(), apps[1].clone()]);
        start.set_open(true);
        start
    }

    fn screen(start: &Start, (x, y): (f32, f32)) -> Point<f64, Logical> {
        let rect = start.rect();
        Point::from((f64::from(rect.x + x), f64::from(rect.y + y)))
    }

    #[test]
    fn it_sits_over_the_taskbar_centred_or_at_the_left() {
        let mut start = start();
        let rect = start.rect();
        assert!((rect.x + rect.w / 2.0 - 683.0).abs() <= 1.0);
        assert_eq!(rect.bottom(), (768 - TASKBAR) as f32 - 12.0);
        start.set_align(TaskbarAlign::Left);
        assert_eq!(start.rect().x, 12.0);
    }

    #[test]
    fn typing_searches_and_enter_starts_the_selected_result() {
        let mut start = start();
        for c in "bl".chars() {
            assert_eq!(start.key(Key::Char(c)), None);
        }
        assert_eq!(start.results(), vec![entry("blender", "Blender")]);
        assert_eq!(
            start.key(Key::Enter),
            Some(StartOutput::Launch(entry("blender", "Blender")))
        );
        assert!(!start.open);
        // The app opened leads the recent ones.
        assert_eq!(start.recent[0].app_id, "blender");
    }

    #[test]
    fn arrows_move_the_selection_and_escape_steps_back() {
        let mut start = start();
        start.key(Key::Char('e'));
        let results = start.results();
        assert!(results.len() >= 2);
        start.key(Key::Down);
        assert_eq!(
            start.key(Key::Enter),
            Some(StartOutput::Launch(results[1].clone()))
        );
        start.set_open(true);
        start.key(Key::Char('x'));
        start.key(Key::Escape);
        assert!(
            start.query.is_empty() && start.open,
            "first escape clears the search"
        );
        start.key(Key::Escape);
        assert!(!start.open, "second escape closes");
    }

    #[test]
    fn a_click_on_a_pinned_app_starts_it() {
        let mut start = start();
        let (cx, cy) = start.cell(1).center();
        let point = screen(&start, (cx, cy));
        assert!(start.press(point));
        assert_eq!(
            start.release(point, Instant::now()),
            Some(StartOutput::Launch(entry("kitty", "kitty")))
        );
    }

    #[test]
    fn all_apps_lists_every_app_under_its_letter() {
        let mut start = start();
        let toggle = screen(&start, start.toggle_rect().center());
        start.press(toggle);
        assert_eq!(start.release(toggle, Instant::now()), None);
        assert_eq!(start.view, View::All);
        let rows = start.rows();
        assert_eq!(rows[0], Row::Letter('B'));
        assert_eq!(rows[1], Row::App(entry("blender", "Blender")));
        assert_eq!(
            rows.iter().filter(|row| matches!(row, Row::App(_))).count(),
            5
        );
    }

    #[test]
    fn shutting_down_asks_twice() {
        let mut start = start();
        let now = Instant::now();
        let power = screen(&start, start.power_rect().center());
        start.press(power);
        start.release(power, now);
        assert!(start.power_open);
        let index = POWER
            .iter()
            .position(|a| *a == MenuAction::PowerOff)
            .expect("power off");
        let item = screen(&start, start.power_item_rect(index).center());
        start.press(item);
        assert_eq!(start.release(item, now), None, "first click asks");
        start.press(item);
        assert_eq!(
            start.release(item, now),
            Some(StartOutput::Power(MenuAction::PowerOff))
        );
        // Lock needs no second click.
        start.set_open(true);
        start.press(power);
        start.release(power, now);
        let lock = screen(&start, start.power_item_rect(0).center());
        start.press(lock);
        assert_eq!(
            start.release(lock, now),
            Some(StartOutput::Power(MenuAction::Lock))
        );
    }

    #[test]
    fn three_quick_clicks_on_power_count_down_to_a_shutdown() {
        let mut start = start();
        let now = Instant::now();
        let power = screen(&start, start.power_rect().center());
        let click = |start: &mut Start, at: Instant| {
            start.press(power);
            start.release(power, at)
        };
        // One click opens the options, as before.
        assert_eq!(click(&mut start, now), None);
        assert!(start.power_open);
        assert!(start.shutdown_at.is_none());
        // Three in a row start the countdown, without shutting down yet.
        let gap = Duration::from_millis(200);
        assert_eq!(click(&mut start, now + gap), None);
        assert_eq!(click(&mut start, now + gap * 2), None);
        assert!(start.power_open, "the countdown shows in the open menu");
        let end = now + gap * 2 + COUNTDOWN;
        assert_eq!(start.due(end - Duration::from_millis(1)), None);
        assert_eq!(
            start.due(end),
            Some(StartOutput::Power(MenuAction::PowerOff))
        );
        assert!(!start.open, "the menu closes as it shuts down");
    }

    #[test]
    fn a_click_or_escape_stops_the_countdown() {
        let mut start = start();
        let now = Instant::now();
        let power = screen(&start, start.power_rect().center());
        let triple = |start: &mut Start, at: Instant| {
            for step in 0..3 {
                start.press(power);
                start.release(power, at + Duration::from_millis(100 * step));
            }
        };
        triple(&mut start, now);
        assert!(start.shutdown_at.is_some());
        // A click anywhere on the menu cancels and does nothing else.
        let lock = screen(&start, start.power_item_rect(0).center());
        start.press(lock);
        assert_eq!(start.release(lock, now + COUNTDOWN), None);
        assert_eq!(start.due(now + COUNTDOWN * 2), None);
        assert!(start.open);

        let later = now + Duration::from_secs(10);
        triple(&mut start, later);
        assert!(start.shutdown_at.is_some());
        assert_eq!(start.key(Key::Escape), None);
        assert_eq!(start.due(later + COUNTDOWN * 2), None);

        // Closing the menu cancels as well.
        let later = later + Duration::from_secs(10);
        triple(&mut start, later);
        start.set_open(false);
        assert_eq!(start.due(later + COUNTDOWN * 2), None);
    }

    #[test]
    fn slow_clicks_only_toggle_the_options() {
        let mut start = start();
        let now = Instant::now();
        let power = screen(&start, start.power_rect().center());
        for step in 0..3u32 {
            start.press(power);
            start.release(power, now + TRIPLE_GAP * 2 * step);
        }
        assert!(start.shutdown_at.is_none());
        assert!(start.power_open, "open, closed, open");
    }

    #[test]
    fn a_press_outside_is_left_to_the_caller() {
        let mut start = start();
        assert!(!start.press(Point::from((5.0, 5.0))));
    }

    /// Writes the taskbar with the start menu open over a gradient, with
    /// the icon theme's real icons, to `$VEYRON_PREVIEW/fluent.png` (and
    /// `fluent-light.png`).
    #[test]
    #[ignore = "writes a picture; run with VEYRON_PREVIEW=<dir>"]
    fn preview() {
        use super::super::taskbar::{Spot, TaskApp, Taskbar, HEIGHT};
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("preview folder");
        let installed = crate::apps::installed();
        let find = |id: &str, name: &str| {
            installed
                .iter()
                .find(|app| {
                    app.app_id.eq_ignore_ascii_case(id) || app.name.eq_ignore_ascii_case(name)
                })
                .cloned()
                .unwrap_or_else(|| entry(id, name))
        };
        let pinned = vec![
            find("firefox", "Firefox"),
            find("kitty", "kitty"),
            find("org.kde.dolphin", "Dolphin"),
            find("veyron-settings", "Veyron Settings"),
            find("code", "Visual Studio Code"),
            find("org.kde.kate", "Kate"),
            find("gimp", "GNU Image Manipulation Program"),
            find("org.gnome.Calculator", "Calculator"),
        ];
        let mut icons = HashMap::new();
        let names: Vec<String> = pinned.iter().filter_map(|app| app.icon.clone()).collect();
        super::super::super::orb::icons::load_all(names, |name, icon| {
            icons.insert(name, icon);
            true
        });
        for (mode, file) in [
            (veyron_core::ThemeMode::Dark, "fluent.png"),
            (veyron_core::ThemeMode::Light, "fluent-light.png"),
        ] {
            let theme = veyron_core::ThemeConfig {
                seed: "#0067c0".into(),
                mode,
                ..veyron_core::ThemeConfig::default()
            };
            let palette = theme.palette();
            let ink = Ink::from_palette(Some(&palette));
            let (w, h) = (1366, 768);
            let mut scene = Canvas::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let t = x as f32 / w as f32;
                    let s = y as f32 / h as f32;
                    scene.blend(
                        x,
                        y,
                        [0.10 + 0.35 * t, 0.25 + 0.25 * s, 0.55 - 0.15 * t, 1.0],
                        1.0,
                    );
                }
            }
            let mut start = Start {
                user: "Pablo".into(),
                ..Start::default()
            };
            start.set_output(w, h);
            start.set_apps(&installed, pinned.clone());
            start.note_launch(&pinned[2]);
            start.note_launch(&pinned[0]);
            start.note_launch(&pinned[1]);
            start.set_open(true);
            start.hover = Some(Target::Pinned(1));
            let mut taskbar = Taskbar::default();
            taskbar.set_output(w, h);
            let apps: Vec<TaskApp> = pinned[..4]
                .iter()
                .enumerate()
                .map(|(index, entry)| TaskApp {
                    key: entry.app_id.clone(),
                    name: entry.name.clone(),
                    entry: Some(entry.clone()),
                    window_app: (index < 2).then(|| entry.app_id.clone()),
                })
                .collect();
            taskbar.set_apps(apps.clone(), Some(pinned[0].app_id.clone()));
            for _ in 0..60 {
                taskbar.tick(1.0 / 60.0);
            }
            taskbar.set_clock(("14:32".into(), "15/12/2026".into()), Some((76, false)));
            taskbar.set_open(Some(Spot::Start));
            // Paint a picture with its alpha over the scene.
            let blit =
                |scene: &mut Canvas, pixels: &[u8], (pw, ph): (i32, i32), (x0, y0): (i32, i32)| {
                    for y in 0..ph {
                        for x in 0..pw {
                            let i = ((y * pw + x) * 4) as usize;
                            let alpha = f32::from(pixels[i + 3]) / 255.0;
                            if alpha > 0.0 {
                                let color = [
                                    f32::from(pixels[i + 2]) / 255.0 / alpha,
                                    f32::from(pixels[i + 1]) / 255.0 / alpha,
                                    f32::from(pixels[i]) / 255.0 / alpha,
                                    1.0,
                                ];
                                scene.blend(x0 + x, y0 + y, color, alpha);
                            }
                        }
                    }
                };
            // An icon, box-filtered down to `size`, centred on (cx, cy).
            let icon_at =
                |scene: &mut Canvas, entry: &DesktopEntry, cx: f32, cy: f32, size: i32| {
                    let side = ICON_SIZE as i32;
                    let pixels: Vec<u8> = match entry.icon.as_ref().and_then(|name| icons.get(name))
                    {
                        Some(icon) => icon.pixels.to_vec(),
                        None => super::super::super::orb::launcher::initial_tile(
                            &entry.name,
                            &Colors::from_palette(Some(&palette)),
                        ),
                    };
                    let mut small = vec![0u8; (size * size * 4) as usize];
                    for y in 0..size {
                        for x in 0..size {
                            let mut sum = [0u32; 4];
                            let mut count = 0;
                            let (sx0, sx1) = (
                                x * side / size,
                                ((x + 1) * side / size).max(x * side / size + 1),
                            );
                            let (sy0, sy1) = (
                                y * side / size,
                                ((y + 1) * side / size).max(y * side / size + 1),
                            );
                            for sy in sy0..sy1 {
                                for sx in sx0..sx1 {
                                    let i = ((sy * side + sx) * 4) as usize;
                                    for c in 0..4 {
                                        sum[c] += u32::from(pixels[i + c]);
                                    }
                                    count += 1;
                                }
                            }
                            let o = ((y * size + x) * 4) as usize;
                            for c in 0..4 {
                                small[o + c] = (sum[c] / count) as u8;
                            }
                        }
                    }
                    let x0 = (cx - size as f32 / 2.0).round() as i32;
                    let y0 = (cy - size as f32 / 2.0).round() as i32;
                    blit(scene, &small, (size, size), (x0, y0));
                };
            let bar = taskbar.draw(&ink, None);
            blit(
                &mut scene,
                &bar.pixels,
                (bar.width, bar.height),
                (0, h - HEIGHT),
            );
            for (spot, rect) in taskbar.layout() {
                if let Spot::App(index) = spot {
                    let (cx, cy) = rect.center();
                    icon_at(
                        &mut scene,
                        apps[index].entry.as_ref().expect("entry"),
                        cx,
                        (h - HEIGHT) as f32 + cy - 1.0,
                        24,
                    );
                }
            }
            let panel = start.draw(&ink, None);
            let (ox, oy) = start.canvas_origin();
            blit(
                &mut scene,
                &panel.pixels,
                (panel.width, panel.height),
                (ox as i32, oy as i32),
            );
            let rect = start.rect();
            for (index, entry) in start.pinned.iter().take(start.pinned_shown()).enumerate() {
                let cell = start.cell(index).inset(3.0);
                icon_at(
                    &mut scene,
                    entry,
                    rect.x + cell.center().0,
                    rect.y + cell.y + 26.0,
                    32,
                );
            }
            for (index, entry) in start.recent.iter().enumerate() {
                let r = start.recent_rect(index);
                icon_at(
                    &mut scene,
                    entry,
                    rect.x + r.x + 24.0,
                    rect.y + r.center().1,
                    24,
                );
            }
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for pixel in scene.pixels.chunks(4) {
                rgba.extend([pixel[2], pixel[1], pixel[0], 255]);
            }
            image::save_buffer(
                dir.join(file),
                &rgba,
                w as u32,
                h as u32,
                image::ColorType::Rgba8,
            )
            .expect("written");
        }
    }
}

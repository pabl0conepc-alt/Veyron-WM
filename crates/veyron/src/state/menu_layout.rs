//! What the menu's bars hold and where they sit: the part of the menu the
//! edit mode changes. Pure data and geometry, so it is tested without a
//! renderer; `menu.rs` draws it.
//!
//! The layout is saved to `$XDG_STATE_HOME/veyron/menu-layout.toml` (or
//! `~/.local/state/veyron/menu-layout.toml`) whenever the edit mode changes
//! it. Until then the default layout follows the output's size.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Distance of the bars from the screen edges, and between docked bars.
pub const MARGIN: f64 = 6.0;
pub const GAP: f64 = 10.0;
/// A bar dragged this close to an edge (of the screen or of another bar)
/// docks to it.
pub const SNAP: f64 = 14.0;
/// The narrowest a bar can be made.
pub const MIN_WIDTH: f64 = 180.0;

/// One piece of information in a bar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Widget {
    System,
    Notifications,
    Clock,
    Processor,
    Memory,
    Battery,
    Load,
    Power,
    /// A `[[menu.widgets]]` entry, by name: a command's output.
    Custom(String),
}

impl Widget {
    pub const BUILT_IN: [Widget; 8] = [
        Widget::System,
        Widget::Notifications,
        Widget::Clock,
        Widget::Processor,
        Widget::Memory,
        Widget::Battery,
        Widget::Load,
        Widget::Power,
    ];

    pub fn name(&self) -> String {
        match self {
            Widget::System => "system".into(),
            Widget::Notifications => "notifications".into(),
            Widget::Clock => "clock".into(),
            Widget::Processor => "processor".into(),
            Widget::Memory => "memory".into(),
            Widget::Battery => "battery".into(),
            Widget::Load => "load".into(),
            Widget::Power => "power".into(),
            Widget::Custom(name) => format!("custom:{name}"),
        }
    }

    pub fn parse(name: &str) -> Option<Widget> {
        Some(match name {
            "system" => Widget::System,
            "notifications" => Widget::Notifications,
            "clock" => Widget::Clock,
            "processor" | "cpu" => Widget::Processor,
            "memory" | "ram" => Widget::Memory,
            "battery" => Widget::Battery,
            "load" => Widget::Load,
            "power" => Widget::Power,
            other => Widget::Custom(other.strip_prefix("custom:")?.to_string()),
        })
    }

    /// The name shown on the widget's chip in the edit mode.
    pub fn label(&self, pt: bool) -> String {
        let text = match (self, pt) {
            (Widget::System, true) => "Sistema",
            (Widget::System, false) => "System",
            (Widget::Notifications, true) => "Notificações",
            (Widget::Notifications, false) => "Notifications",
            (Widget::Clock, true) => "Relógio",
            (Widget::Clock, false) => "Clock",
            (Widget::Processor, true) => "Processador",
            (Widget::Processor, false) => "Processor",
            (Widget::Memory, true) => "Memória",
            (Widget::Memory, false) => "Memory",
            (Widget::Battery, true) => "Bateria",
            (Widget::Battery, false) => "Battery",
            (Widget::Load, true) => "Carga",
            (Widget::Load, false) => "Load",
            (Widget::Power, true) => "Energia",
            (Widget::Power, false) => "Power",
            (Widget::Custom(name), _) => return name.clone(),
        };
        text.to_string()
    }
}

/// A bar: where it sits (logical pixels, top-left corner), how wide it is,
/// a height it was stretched to (0: fit the content) and its widgets.
#[derive(Debug, Clone, PartialEq)]
pub struct BarSpec {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub widgets: Vec<Widget>,
}

/// A rectangle: x, y, width, height.
pub type Rect = (f64, f64, f64, f64);

/// Every bar of the menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub bars: Vec<BarSpec>,
    /// Changed in the edit mode (and saved); otherwise it is the default
    /// for the output and follows its size.
    pub custom: bool,
}

/// Preferred and smallest widths of the three default bars.
const DEFAULT_WIDTHS: [(i32, i32); 3] = [(300, 210), (460, 240), (230, 180)];

impl Layout {
    /// The three bars along the top: the system and notifications, the
    /// dashboard, power. `start` is where the left bar begins (after the
    /// dot).
    pub fn default_for(width: i32, start: f64) -> Layout {
        let geometry = default_geometry(width, start);
        let widgets = [
            vec![Widget::System, Widget::Notifications],
            vec![
                Widget::Clock,
                Widget::Processor,
                Widget::Memory,
                Widget::Battery,
                Widget::Load,
            ],
            vec![Widget::Power],
        ];
        Layout {
            bars: geometry
                .into_iter()
                .zip(widgets)
                .map(|((x, width), widgets)| BarSpec {
                    x,
                    y: MARGIN,
                    width: f64::from(width),
                    height: 0.0,
                    widgets,
                })
                .collect(),
            custom: false,
        }
    }

    /// Widgets in no bar: the built-in ones and the `customs` named.
    pub fn unused(&self, customs: &[String]) -> Vec<Widget> {
        Widget::BUILT_IN
            .iter()
            .cloned()
            .chain(customs.iter().map(|name| Widget::Custom(name.clone())))
            .filter(|widget| !self.bars.iter().any(|bar| bar.widgets.contains(widget)))
            .collect()
    }

    /// Forget custom widgets the config no longer has.
    pub fn retain_customs(&mut self, customs: &[String]) {
        for bar in &mut self.bars {
            bar.widgets.retain(|widget| match widget {
                Widget::Custom(name) => customs.contains(name),
                _ => true,
            });
        }
    }

    /// Take `widget` out of whichever bar holds it.
    pub fn take(&mut self, widget: &Widget) {
        for bar in &mut self.bars {
            bar.widgets.retain(|held| held != widget);
        }
        self.custom = true;
    }

    /// Put `widget` into bar `bar` at `position` (moving it if it was in a
    /// bar already).
    pub fn insert(&mut self, widget: Widget, bar: usize, position: usize) {
        // Taking it out of the same bar above `position` shifts the rest.
        let shift = self.bars.get(bar).map_or(0, |spec| {
            spec.widgets
                .iter()
                .position(|held| *held == widget)
                .filter(|&at| at < position)
                .map_or(0, |_| 1)
        });
        self.take(&widget);
        if let Some(spec) = self.bars.get_mut(bar) {
            let at = position.saturating_sub(shift).min(spec.widgets.len());
            spec.widgets.insert(at, widget);
        }
    }

    /// A new bar at `(x, y)` holding `widgets` (taken from their bars).
    /// Returns its index.
    pub fn new_bar(&mut self, x: f64, y: f64, width: f64, widgets: Vec<Widget>) -> usize {
        for widget in &widgets {
            self.take(widget);
        }
        self.bars.push(BarSpec {
            x,
            y,
            width: width.max(MIN_WIDTH),
            height: 0.0,
            widgets,
        });
        self.custom = true;
        self.bars.len() - 1
    }

    /// Remove a bar; its widgets go back to the tray.
    pub fn remove_bar(&mut self, index: usize) {
        if index < self.bars.len() {
            self.bars.remove(index);
            self.custom = true;
        }
    }

    /// Bars `a` and `b` trade places.
    pub fn swap(&mut self, a: usize, b: usize) {
        if a == b || a >= self.bars.len() || b >= self.bars.len() {
            return;
        }
        let (ax, ay) = (self.bars[a].x, self.bars[a].y);
        self.bars[a].x = self.bars[b].x;
        self.bars[a].y = self.bars[b].y;
        self.bars[b].x = ax;
        self.bars[b].y = ay;
        self.custom = true;
    }

    pub fn place(&mut self, index: usize, x: f64, y: f64) {
        if let Some(bar) = self.bars.get_mut(index) {
            bar.x = x;
            bar.y = y;
            self.custom = true;
        }
    }

    pub fn resize(&mut self, index: usize, width: f64, height: f64) {
        if let Some(bar) = self.bars.get_mut(index) {
            bar.width = width.max(MIN_WIDTH);
            bar.height = height.max(0.0);
            self.custom = true;
        }
    }

    /// The layout as saved on disk.
    pub fn to_toml(&self) -> String {
        let file = LayoutFile {
            bars: self
                .bars
                .iter()
                .map(|bar| BarFile {
                    x: bar.x,
                    y: bar.y,
                    width: bar.width,
                    height: bar.height,
                    widgets: bar.widgets.iter().map(Widget::name).collect(),
                })
                .collect(),
        };
        toml::to_string(&file).unwrap_or_default()
    }

    pub fn from_toml(text: &str) -> Option<Layout> {
        let file: LayoutFile = toml::from_str(text).ok()?;
        Some(Layout {
            bars: file
                .bars
                .into_iter()
                .map(|bar| BarSpec {
                    x: bar.x,
                    y: bar.y,
                    width: bar.width.max(MIN_WIDTH),
                    height: bar.height.max(0.0),
                    widgets: bar
                        .widgets
                        .iter()
                        .filter_map(|name| Widget::parse(name))
                        .collect(),
                })
                .collect(),
            custom: true,
        })
    }

    /// The saved layout, if there is one.
    pub fn load() -> Option<Layout> {
        Layout::from_toml(&std::fs::read_to_string(layout_path()?).ok()?)
    }

    pub fn save(&self) {
        let Some(path) = layout_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = std::fs::write(&path, self.to_toml()) {
            tracing::warn!(%error, path = %path.display(), "menu layout not saved");
        }
    }

    /// Forget the saved layout (back to the default).
    pub fn forget() {
        if let Some(path) = layout_path() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct LayoutFile {
    #[serde(default)]
    bars: Vec<BarFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BarFile {
    x: f64,
    y: f64,
    width: f64,
    #[serde(default)]
    height: f64,
    #[serde(default)]
    widgets: Vec<String>,
}

fn layout_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("veyron").join("menu-layout.toml"))
}

/// Left edge and width of the three default bars on an output `width`
/// pixels wide. The centre bar shrinks first, then the side bars, down to
/// their smallest widths, so the three never overlap.
pub fn default_geometry(width: i32, start: f64) -> [(f64, i32); 3] {
    let end = f64::from(width) - MARGIN;
    let mut widths = DEFAULT_WIDTHS.map(|(preferred, _)| preferred);
    let minimums = DEFAULT_WIDTHS.map(|(_, smallest)| smallest);
    let room = (end - start - 2.0 * GAP).max(0.0) as i32;
    for index in [1, 0, 2] {
        let total: i32 = widths.iter().sum();
        if total <= room {
            break;
        }
        widths[index] = (widths[index] - (total - room)).max(minimums[index]);
    }
    let left = start;
    let right = end - f64::from(widths[2]);
    // The centre bar centres on the screen when it can, else between the
    // other two.
    let centered = (f64::from(width) - f64::from(widths[1])) / 2.0;
    let center = centered
        .max(left + f64::from(widths[0]) + GAP)
        .min(right - GAP - f64::from(widths[1]));
    [(left, widths[0]), (center, widths[1]), (right, widths[2])]
}

/// Dock a bar at `rect` (being dragged) to the screen's edges and centre
/// and to the `others` bars: aligned with an edge, or beside one with
/// `GAP` between, whichever is within `SNAP` and closest, on each axis.
/// The result stays on the screen.
pub fn snap(rect: Rect, others: &[Rect], screen: (f64, f64)) -> (f64, f64) {
    let (x, y, w, h) = rect;
    let (sw, sh) = screen;
    let mut xs = vec![MARGIN, sw - MARGIN - w, (sw - w) / 2.0];
    let mut ys = vec![MARGIN, sh - MARGIN - h];
    for &(ox, oy, ow, oh) in others {
        xs.extend([ox, ox + ow - w, ox + ow + GAP, ox - GAP - w]);
        ys.extend([oy, oy + oh - h, oy + oh + GAP, oy - GAP - h]);
    }
    let nearest = |value: f64, candidates: &[f64]| {
        candidates
            .iter()
            .copied()
            .filter(|candidate| (candidate - value).abs() <= SNAP)
            .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
            .unwrap_or(value)
    };
    let x = nearest(x, &xs).clamp(0.0, (sw - w).max(0.0));
    let y = nearest(y, &ys).clamp(0.0, (sh - h).max(0.0));
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default() -> Layout {
        Layout::default_for(1366, 34.0)
    }

    #[test]
    fn the_default_has_three_bars_and_nothing_left_over() {
        let layout = default();
        assert_eq!(layout.bars.len(), 3);
        assert_eq!(layout.bars[2].widgets, vec![Widget::Power]);
        assert!(layout.unused(&[]).is_empty());
        assert_eq!(
            layout.unused(&["Clima".to_string()]),
            vec![Widget::Custom("Clima".into())]
        );
        for width in [800, 1024, 1366, 1920, 2560] {
            let geometry = default_geometry(width, 34.0);
            for pair in geometry.windows(2) {
                assert!(
                    pair[0].0 + f64::from(pair[0].1) + GAP <= pair[1].0 + 1e-6,
                    "{width}"
                );
            }
            assert!(geometry[2].0 + f64::from(geometry[2].1) <= f64::from(width));
        }
    }

    #[test]
    fn widgets_move_between_bars_and_into_new_ones() {
        let mut layout = default();
        // The clock moves to the left bar, first.
        layout.insert(Widget::Clock, 0, 0);
        assert_eq!(layout.bars[0].widgets[0], Widget::Clock);
        assert!(!layout.bars[1].widgets.contains(&Widget::Clock));
        // Moving down within the same bar keeps the order sensible.
        layout.insert(Widget::Clock, 0, 2);
        assert_eq!(
            layout.bars[0].widgets,
            vec![Widget::System, Widget::Clock, Widget::Notifications]
        );
        // Separating the battery into a bar of its own.
        let index = layout.new_bar(500.0, 300.0, 100.0, vec![Widget::Battery]);
        assert_eq!(layout.bars[index].widgets, vec![Widget::Battery]);
        assert_eq!(layout.bars[index].width, MIN_WIDTH);
        assert!(!layout.bars[1].widgets.contains(&Widget::Battery));
        // Removing a bar sends its widgets back to the tray.
        layout.remove_bar(index);
        assert_eq!(layout.unused(&[]), vec![Widget::Battery]);
        assert!(layout.custom);
    }

    #[test]
    fn bars_swap_places_and_dock_to_neighbours() {
        let mut layout = default();
        let (x0, x2) = (layout.bars[0].x, layout.bars[2].x);
        layout.swap(0, 2);
        assert_eq!((layout.bars[0].x, layout.bars[2].x), (x2, x0));

        let screen = (1366.0, 768.0);
        let other = (100.0, 100.0, 200.0, 150.0);
        // Dropped 8 px right of the other bar's edge: docks beside it, with
        // the gap, and aligns with its top.
        let (x, y) = snap((318.0, 105.0, 200.0, 100.0), &[other], screen);
        assert_eq!((x, y), (310.0, 100.0));
        // Far from everything: stays where it was dropped.
        assert_eq!(
            snap((600.0, 400.0, 200.0, 100.0), &[other], screen),
            (600.0, 400.0)
        );
        // Near the right edge of the screen: docks to it.
        let (x, _) = snap((1150.0, 400.0, 200.0, 100.0), &[], screen);
        assert_eq!(x, 1366.0 - MARGIN - 200.0);
        // Never off the screen.
        assert_eq!(
            snap((-500.0, 900.0, 200.0, 100.0), &[], screen),
            (0.0, 668.0)
        );
    }

    #[test]
    fn the_layout_survives_saving() {
        let mut layout = default();
        layout.new_bar(40.0, 500.0, 260.0, vec![Widget::Custom("Clima".into())]);
        layout.resize(0, 120.0, 300.0);
        let restored = Layout::from_toml(&layout.to_toml()).expect("parses");
        assert_eq!(restored.bars, layout.bars);
        assert_eq!(restored.bars[0].width, MIN_WIDTH);
        assert!(Layout::from_toml("bars = 3").is_none());
    }
}

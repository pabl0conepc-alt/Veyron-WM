//! The glass shell (`[shell] style = "glass"`, full edition): a desktop in
//! the shape people know from other systems, drawn from scratch. A thin menu
//! bar along the top edge holds Veyron's own menus (the system, the window
//! in focus, the layout, the workspaces, the profiles), each entry with its
//! shortcut, and on the right the battery and the date and time.
//!
//! The sphere and the pieces hanging from the top edge stay away while it
//! shows. Everything is drawn on the CPU with the built-in font, in
//! translucent "glass": a tinted body, a sheen along the top and a thin
//! bright rim. The bar is painted again only when what it shows changes
//! (the minute, the window in focus, the open menu), so an idle desktop
//! wakes once a minute.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use smithay::{
    backend::renderer::{
        element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            Kind,
        },
        gles::GlesRenderer,
    },
    utils::{Logical, Point, Rectangle, Size},
};
use veyron_core::{
    motion::{Spring, SpringConfig},
    Action, LayoutKind, Palette, ShellConfig, ShellStyle,
};

pub(in crate::state) mod centre;
mod control;
mod dock;
pub(super) mod launchpad;
mod layouts;
mod start;
pub mod switcher;
pub mod taskbar;
mod tile;
pub mod titlebar;

pub use launchpad::Key as LaunchpadKey;

use super::menu::{empty_buffer, local_time, Colors, MenuAction};
use super::orb::{fill_in, push, upload};
use super::wallpaper::Backdrop;
use super::{SceneElement, ZoomElement};
use crate::ui::tokens::Ink;
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face};

/// The menu bar's height.
pub const BAR: i32 = 26;
/// A menu row, the padding around the rows and a separator's height.
const ROW: i32 = 28;
const MENU_PAD: i32 = 6;
const SEPARATOR: i32 = 11;
const MENU_MIN: i32 = 230;
const MENU_RADIUS: f32 = 12.0;
/// The soft shadow around a menu.
const SHADOW: i32 = 18;
/// The space around a title in the bar.
const TITLE_PAD: i32 = 10;
/// A second click within this time confirms restart, shut down and leaving.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
const FRAME: Duration = Duration::from_millis(16);

/// A menu fades in at once and out a little slower; it never slides.
const FADE: SpringConfig = SpringConfig {
    stiffness: 900.0,
    damping: 60.0,
    mass: 1.0,
};

/// What a click in the shell asks the compositor to do.
#[derive(Debug, Clone, PartialEq)]
pub enum GlassOutput {
    Action(Action),
    Power(MenuAction),
    Spawn(String),
    /// Start an app from the dock.
    Launch(veyron_core::DesktopEntry),
    /// Bring forward a window of this app (its app id).
    Focus(String),
    /// Do not disturb on or off.
    Quiet(bool),
    /// The dock's pinned apps changed: save this list.
    Dock(Vec<String>),
    /// Close every window of this app (its app id).
    Quit(String),
    /// Bring this window forward (its id).
    FocusWindow(u64),
}

/// The menus of the bar, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Title {
    /// The mark: settings, wallpaper, power.
    System,
    /// The window in focus, by its app's name.
    App,
    View,
    Layout,
    Spaces,
    Profiles,
    /// A right click's menu (on the dock or the app grid), not in the bar.
    Context,
}

/// What a menu entry does.
#[derive(Debug, Clone, PartialEq)]
enum Run {
    Action(String),
    Power(MenuAction),
    Spawn(String),
    Launch(veyron_core::DesktopEntry),
    /// Save this list of pinned apps.
    Dock(Vec<String>),
    Quit(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    label: String,
    /// The entry's shortcut, as drawn.
    chord: String,
    /// `None`: a separator.
    run: Option<Run>,
    checked: bool,
}

impl Item {
    fn separator() -> Self {
        Item {
            label: String::new(),
            chord: String::new(),
            run: None,
            checked: false,
        }
    }

    fn height(&self) -> i32 {
        if self.run.is_some() {
            ROW
        } else {
            SEPARATOR
        }
    }
}

/// What the bar shows about the desktop.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Info {
    /// The app id of the window in focus.
    pub app: Option<String>,
    /// The active workspace (0-based) and how many there are.
    pub workspace: usize,
    pub workspaces: usize,
    pub layout: LayoutKind,
    /// The app ids that have a window, in the order they opened.
    pub running: Vec<String>,
    /// A window fills the screen: the dock steps aside.
    pub fullscreen: bool,
    /// A maximized window is on screen: the dock hides (it comes back at
    /// the bottom edge) and the window takes its place.
    pub maximized: bool,
}

#[derive(Debug)]
pub struct Glass {
    config: ShellConfig,
    palette: Option<Palette>,
    output: (i32, i32),
    info: Info,
    /// Each bound action and its key chord.
    bindings: Vec<(Action, String)>,
    profiles: Vec<String>,
    clock: (String, String),
    battery: Option<(u8, bool)>,
    /// When the clock was read (it is read again at the next minute).
    read_at: Option<SystemTime>,
    bar: MemoryRenderBuffer,
    bar_drawn: (i32, i32),
    bar_dirty: bool,
    /// The titles' places in the bar: left and right edges.
    titles: Vec<(Title, i32, i32)>,
    open: Option<Title>,
    items: Vec<Item>,
    /// The open menu's left edge on screen.
    menu_x: i32,
    /// The open menu's top edge (below the bar, or above a right-clicked
    /// icon).
    menu_y: i32,
    /// A context menu's anchor: its centre and its bottom edge.
    anchor: Option<(i32, i32)>,
    context_items: Vec<Item>,
    menu: MemoryRenderBuffer,
    menu_drawn: (i32, i32),
    menu_size: (i32, i32),
    menu_dirty: bool,
    fade: Spring,
    hover: Option<usize>,
    /// The row pressed, released over the same row to run it.
    held: Option<Option<usize>>,
    /// A power entry waiting for its second click.
    confirm: Option<(MenuAction, Instant)>,
    stepped: Option<Instant>,
    dock: dock::Dock,
    /// The dock holds the button (else the bar or a menu does).
    dock_held: bool,
    control: control::ControlCentre,
    control_buffer: MemoryRenderBuffer,
    control_drawn: (i32, i32),
    control_dirty: bool,
    control_fade: Spring,
    /// The control centre's button in the bar: left and right edges.
    control_button: (i32, i32),
    launchpad: launchpad::Launchpad,
    /// How many apps the launchpad was last given.
    launchpad_apps: usize,
    /// The frosted wallpaper behind the glass, and its number.
    backdrop: Option<Backdrop>,
    backdrop_generation: u64,
    /// Fluent: the taskbar and the start menu (the dock and the menu bar
    /// are not shown then; the dock still knows the apps and icons).
    taskbar: taskbar::Taskbar,
    start: start::Start,
    /// Fluent: the notifications and the calendar, from the clock.
    centre: centre::Centre,
    /// The snap layouts (super+z).
    layouts: layouts::Layouts,
    /// Alt-tab's strip and the task view.
    switcher: switcher::Switcher,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            config: ShellConfig::default(),
            palette: None,
            output: (1, 1),
            info: Info::default(),
            bindings: Vec::new(),
            profiles: Vec::new(),
            clock: (String::new(), String::new()),
            battery: None,
            read_at: None,
            bar: empty_buffer(),
            bar_drawn: (0, 0),
            bar_dirty: true,
            titles: Vec::new(),
            open: None,
            items: Vec::new(),
            menu_x: 0,
            menu_y: BAR + 2,
            anchor: None,
            context_items: Vec::new(),
            menu: empty_buffer(),
            menu_drawn: (0, 0),
            menu_size: (1, 1),
            menu_dirty: true,
            fade: Spring::new(0.0),
            hover: None,
            held: None,
            confirm: None,
            stepped: None,
            dock: dock::Dock::default(),
            dock_held: false,
            control: control::ControlCentre::default(),
            control_buffer: empty_buffer(),
            control_drawn: (0, 0),
            control_dirty: true,
            control_fade: Spring::new(0.0),
            control_button: (0, 0),
            launchpad: launchpad::Launchpad::default(),
            launchpad_apps: 0,
            backdrop: None,
            backdrop_generation: 0,
            taskbar: taskbar::Taskbar::default(),
            start: start::Start::default(),
            centre: centre::Centre::default(),
            layouts: layouts::Layouts::default(),
            switcher: switcher::Switcher::default(),
        }
    }
}

fn pt() -> bool {
    crate::notify::portuguese()
}

fn switcher_output(output: switcher::SwitcherOutput) -> GlassOutput {
    match output {
        switcher::SwitcherOutput::Focus(id) => GlassOutput::FocusWindow(id),
        switcher::SwitcherOutput::Workspace(index) => {
            GlassOutput::Action(Action::Workspace { index: index + 1 })
        }
    }
}

fn start_output(output: start::StartOutput) -> GlassOutput {
    match output {
        start::StartOutput::Launch(entry) => GlassOutput::Launch(entry),
        start::StartOutput::Power(action) => GlassOutput::Power(action),
    }
}

/// `kitty` → `Kitty`, `org.kde.dolphin` → `Dolphin`.
fn app_name(app_id: &str) -> String {
    let last = app_id.rsplit('.').next().unwrap_or(app_id);
    let last = last.trim_end_matches(".desktop");
    let mut chars = last.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A key binding as the menus show it: `super+shift+q` → `Super ⇧ Q`
/// where the font has the symbols, else `Super+Shift+Q`.
fn chord_label(face: &Face, chord: &str) -> String {
    let symbols = ['⇧', '⌃', '⌥'].iter().all(|c| face.glyphs.contains_key(c));
    let words: Vec<String> = chord
        .split('+')
        .map(|key| {
            let key = key.trim();
            match key.to_ascii_lowercase().as_str() {
                "shift" if symbols => "⇧".to_string(),
                "ctrl" | "control" if symbols => "⌃".to_string(),
                "alt" if symbols => "⌥".to_string(),
                "super" | "mod4" | "logo" => "Super".to_string(),
                "shift" => "Shift".to_string(),
                "ctrl" | "control" => "Ctrl".to_string(),
                "alt" => "Alt".to_string(),
                "return" | "enter" => "↵".to_string(),
                "space" => if pt() { "Espaço" } else { "Space" }.to_string(),
                other if other.chars().count() == 1 => other.to_uppercase(),
                _ => {
                    let mut chars = key.chars();
                    chars
                        .next()
                        .map(|first| first.to_uppercase().chain(chars).collect())
                        .unwrap_or_default()
                }
            }
        })
        .collect();
    words.join(if symbols { " " } else { "+" })
}

impl Glass {
    pub fn enabled(&self) -> bool {
        matches!(self.config.style, ShellStyle::Glass | ShellStyle::Fluent)
    }

    /// The Fluent layout: taskbar and start menu instead of menu bar and dock.
    pub fn fluent(&self) -> bool {
        self.config.style == ShellStyle::Fluent
    }

    fn ink(&self) -> Ink {
        Ink::from_palette(self.palette.as_ref())
    }

    /// Apply `[shell]`, the key bindings (for the shortcuts in the menus)
    /// and the profiles' names.
    pub fn configure(
        &mut self,
        config: &ShellConfig,
        bindings: Vec<(Action, String)>,
        profiles: Vec<String>,
    ) {
        if *config != self.config || bindings != self.bindings || profiles != self.profiles {
            self.dock.configure(config);
            self.taskbar.set_align(config.taskbar_align);
            self.control.fluent = config.style == ShellStyle::Fluent;
            self.control_dirty = true;
            self.start.set_align(config.taskbar_align);
            if config.style != ShellStyle::Fluent {
                self.start.set_open(false);
                self.centre.set_open(false);
            }
            self.config = config.clone();
            self.bindings = bindings;
            self.profiles = profiles;
            self.close();
            self.bar_dirty = true;
        }
    }

    /// Whether windows get title bars.
    pub fn titlebars(&self) -> bool {
        self.enabled() && self.config.titlebars
    }

    /// The colours title bars are drawn in.
    pub(super) fn title_colors(&self) -> Colors {
        self.colors()
    }

    /// The sound server and the highest level, for the sound slider; and
    /// whether the theme is dark.
    pub fn set_system(&mut self, backend: veyron_core::AudioBackend, max: u32, dark: bool) {
        self.control.set_audio(backend, max);
        if self.control.dark != dark {
            self.control.dark = dark;
            self.control_dirty = true;
        }
    }

    /// The icon theme changed: the dock and the app grid read their icons
    /// again.
    pub fn reload_icons(&mut self) {
        self.dock.reload_icons();
        self.taskbar.restyle();
        self.start.restyle();
        self.centre.restyle();
        self.layouts.restyle();
        self.switcher.restyle();
        self.launchpad.restyle(self.colors());
        self.launchpad_apps = usize::MAX;
    }

    /// The wallpaper changed: the glass shows its frosted copy.
    pub fn set_backdrop(&mut self, generation: u64, backdrop: Option<&Backdrop>) {
        if generation == self.backdrop_generation {
            return;
        }
        self.backdrop_generation = generation;
        self.backdrop = backdrop.cloned();
        self.dock.set_backdrop(self.backdrop.clone());
        self.launchpad
            .set_backdrop(self.backdrop.as_ref().map(Backdrop::buffer));
        self.control.forget();
        self.taskbar.restyle();
        self.start.restyle();
        self.centre.restyle();
        self.layouts.restyle();
        self.switcher.restyle();
        self.bar_dirty = true;
        self.menu_dirty = true;
        self.control_dirty = true;
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.palette = Some(palette.clone());
        self.dock.restyle(self.colors());
        self.launchpad.restyle(self.colors());
        self.taskbar.restyle();
        self.start.restyle();
        self.centre.restyle();
        self.layouts.restyle();
        self.switcher.restyle();
        self.bar_dirty = true;
        self.menu_dirty = true;
        self.control_dirty = true;
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        let output = (width.max(1), height.max(1));
        if output != self.output {
            self.output = output;
            self.dock.set_output(output.0, output.1);
            self.launchpad.set_output(output.0, output.1);
            self.taskbar.set_output(output.0, output.1);
            self.start.set_output(output.0, output.1);
            self.centre.set_output(output.0, output.1);
            self.bar_dirty = true;
        }
    }

    /// The space the shell keeps along the top and bottom edges.
    pub fn reserve(&self) -> (i32, i32) {
        if self.fluent() {
            (0, taskbar::HEIGHT)
        } else if self.enabled() {
            (BAR, self.dock.reserve())
        } else {
            (0, 0)
        }
    }

    fn colors(&self) -> Colors {
        Colors::from_palette(self.palette.as_ref())
    }

    fn chord_of(&self, action: &str) -> String {
        let Some(font) = font() else {
            return String::new();
        };
        let Ok(action) = Action::parse(action) else {
            return String::new();
        };
        self.bindings
            .iter()
            .find(|(bound, _)| *bound == action)
            .map(|(_, chord)| chord_label(&font.faces[0], chord))
            .unwrap_or_default()
    }

    fn title_text(&self, title: Title) -> String {
        let pt = pt();
        match title {
            Title::System => String::new(),
            Title::App => self
                .info
                .app
                .as_deref()
                .map(app_name)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Veyron".to_string()),
            Title::View => if pt { "Exibir" } else { "View" }.to_string(),
            Title::Layout => "Layout".to_string(),
            Title::Spaces => if pt { "Áreas" } else { "Spaces" }.to_string(),
            Title::Profiles => if pt { "Perfis" } else { "Profiles" }.to_string(),
            Title::Context => String::new(),
        }
    }

    fn shown_titles(&self) -> Vec<Title> {
        let mut titles = vec![
            Title::System,
            Title::App,
            Title::View,
            Title::Layout,
            Title::Spaces,
        ];
        if !self.profiles.is_empty() {
            titles.push(Title::Profiles);
        }
        titles
    }

    /// The entries of a menu.
    fn items(&self, title: Title) -> Vec<Item> {
        let pt = pt();
        let word = |pt_text: &str, en_text: &str| if pt { pt_text } else { en_text }.to_string();
        let action = |label: String, action: &str| Item {
            chord: self.chord_of(action),
            label,
            run: Some(Run::Action(action.to_string())),
            checked: false,
        };
        let power = |label: String, power: MenuAction| Item {
            chord: String::new(),
            label,
            run: Some(Run::Power(power)),
            checked: false,
        };
        let spawn = |label: String, command: &str| Item {
            chord: String::new(),
            label,
            run: Some(Run::Spawn(command.to_string())),
            checked: false,
        };
        match title {
            Title::System => vec![
                spawn(word("Configurações…", "Settings…"), "veyron-settings"),
                spawn(
                    word("Atalhos de teclado…", "Keyboard shortcuts…"),
                    "veyron-settings --page shortcuts --search",
                ),
                action(word("Papel de parede…", "Wallpaper…"), "wallpaper-picker"),
                Item::separator(),
                action(word("Recarregar configuração", "Reload settings"), "reload"),
                Item::separator(),
                power(word("Bloquear tela", "Lock screen"), MenuAction::Lock),
                power(word("Suspender", "Sleep"), MenuAction::Suspend),
                power(word("Hibernar", "Hibernate"), MenuAction::Hibernate),
                power(word("Reiniciar…", "Restart…"), MenuAction::Reboot),
                power(word("Desligar…", "Shut down…"), MenuAction::PowerOff),
                Item::separator(),
                power(word("Sair do Veyron…", "Leave Veyron…"), MenuAction::Logout),
            ],
            Title::App => {
                let mut items = vec![
                    action(word("Tela cheia", "Full screen"), "toggle-fullscreen"),
                    action(word("Minimizar", "Minimize"), "minimize"),
                    action(word("Maximizar", "Maximize"), "maximize"),
                    action(
                        word("Flutuar ou encaixar", "Float or tile"),
                        "toggle-floating",
                    ),
                    action(word("Centralizar", "Centre"), "center-floating"),
                    action(word("Imagem no canto", "Picture in picture"), "pip"),
                    action(
                        word("Fixar em todas as áreas", "Show on every space"),
                        "pin",
                    ),
                    Item::separator(),
                    action(word("Fechar janela", "Close window"), "close"),
                ];
                if self.info.app.is_none() {
                    // No window: only what opens things.
                    items = vec![
                        action(word("Abrir terminal", "Open terminal"), "terminal"),
                        action(word("Apps", "Apps"), "launcher"),
                    ];
                }
                items
            }
            Title::View => vec![
                action(word("Apps", "Apps"), "launcher"),
                action(word("Abrir terminal", "Open terminal"), "terminal"),
                Item::separator(),
                action(word("Aproximar", "Zoom in"), "zoom in"),
                action(word("Afastar", "Zoom out"), "zoom out"),
                action(word("Tamanho real", "Actual size"), "zoom reset"),
                Item::separator(),
                action(word("Área especial", "Special space"), "workspace special"),
                action(word("Bloco de rascunho", "Scratchpad"), "scratchpad"),
            ],
            Title::Layout => {
                let mut items: Vec<Item> = LayoutKind::SELECTABLE
                    .iter()
                    .map(|kind| {
                        let mut item =
                            action(layout_name(*kind, pt), &format!("layout {}", kind.as_str()));
                        item.checked = *kind == self.info.layout;
                        item
                    })
                    .collect();
                items.push(Item::separator());
                items.push(action(word("Próximo layout", "Next layout"), "layout-next"));
                items
            }
            Title::Spaces => {
                let count = self.info.workspaces.max(1);
                let mut items: Vec<Item> = (1..=count)
                    .map(|number| {
                        let mut item = action(
                            format!("{} {number}", word("Área", "Space")),
                            &format!("workspace {number}"),
                        );
                        item.checked = number == self.info.workspace + 1;
                        item
                    })
                    .collect();
                items.push(Item::separator());
                items.push(action(word("Próxima área", "Next space"), "workspace next"));
                items.push(action(
                    word("Área anterior", "Previous space"),
                    "workspace prev",
                ));
                items
            }
            Title::Profiles => self
                .profiles
                .iter()
                .map(|name| action(name.clone(), &format!("profile {name}")))
                .collect(),
            Title::Context => self.context_items.clone(),
        }
    }

    /// Update what the bar shows. Returns whether the picture changed.
    pub fn tick(&mut self, now: Instant, info: Info) -> bool {
        if !self.enabled() {
            return false;
        }
        let mut changed = false;
        if info != self.info {
            self.dock
                .set_running(info.running.clone(), info.fullscreen, info.maximized);
            self.info = info;
            self.bar_dirty = true;
            if let Some(open) = self.open {
                self.items = self.items(open);
                self.menu_dirty = true;
            }
        }
        // The clock (and the battery) at each new minute.
        let wall = SystemTime::now();
        let minute = |time: SystemTime| {
            time.duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() / 60)
        };
        if self.read_at.is_none_or(|at| minute(at) != minute(wall)) {
            self.read_at = Some(wall);
            let clock = local_time();
            let battery = super::menu::read_battery();
            if clock != self.clock || battery != self.battery {
                self.clock = clock;
                self.battery = battery;
                self.bar_dirty = true;
            }
        }
        if self
            .confirm
            .is_some_and(|(_, at)| now.duration_since(at) > CONFIRM_FOR)
        {
            self.confirm = None;
            self.menu_dirty = true;
        }
        // The menu's fade.
        let dt = self
            .stepped
            .map_or(1.0 / 60.0, |at| now.duration_since(at).as_secs_f64())
            .clamp(0.0, 0.05);
        self.stepped = Some(now);
        if self.dock.tick(now, dt) {
            changed = true;
        }
        if self.dock.apps.len() != self.launchpad_apps {
            self.launchpad_apps = self.dock.apps.len();
            self.launchpad.set_apps(&self.dock.apps);
            changed = true;
        }
        self.launchpad.set_bottom(self.dock.strip());
        if self.launchpad.tick(dt) {
            changed = true;
        }
        self.launchpad.prepare(&self.dock.icons);
        if self.control.receive(now) {
            self.control_dirty = true;
        }
        let shown = if self.control.open { 100.0 } else { 0.0 };
        if !self.control_fade.is_settled(shown, &FADE) {
            self.control_fade.step(shown, dt, &FADE);
            if self.control_fade.is_settled(shown, &FADE) {
                self.control_fade.set_position(shown);
            }
            changed = true;
        }
        if self.control_dirty && (self.control.open || self.control_fade.position() > 0.5) {
            self.control_dirty = false;
            let (x, y, ..) = self.control_rect();
            let margin = if self.fluent() {
                control::FLUENT_MARGIN
            } else {
                SHADOW
            } as f32;
            let through = self.backdrop.as_ref().map(|backdrop| Through {
                backdrop,
                origin: (x as f32 - margin, y as f32 - margin),
            });
            let canvas = if self.fluent() {
                self.control.draw_fluent(&self.ink(), through)
            } else {
                self.control.draw(&self.colors(), through)
            };
            upload(&mut self.control_buffer, &mut self.control_drawn, &canvas);
            changed = true;
        }
        if self.fluent() && self.tick_fluent(dt) {
            changed = true;
        }
        self.layouts
            .set_output(self.output.0, self.output.1, self.reserve().0);
        changed |= self.layouts.tick(dt);
        let layouts_through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: self.layouts.canvas_origin(),
        });
        changed |= self.layouts.prepare(&self.ink(), layouts_through);
        self.switcher
            .set_output(self.output.0, self.output.1, self.reserve());
        changed |= self.switcher.tick(dt);
        let switcher_through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: self.switcher.canvas_origin(),
        });
        changed |= self.switcher.prepare(&self.ink(), switcher_through);
        self.dock.prepare();
        let target = if self.open.is_some() { 100.0 } else { 0.0 };
        if !self.fade.is_settled(target, &FADE) {
            self.fade.step(target, dt, &FADE);
            if self.fade.is_settled(target, &FADE) {
                self.fade.set_position(target);
            }
            changed = true;
        }
        if self.bar_dirty && !self.fluent() {
            self.redraw_bar();
            changed = true;
        }
        self.bar_dirty &= !self.fluent();
        if self.menu_dirty && (self.open.is_some() || self.fade.position() > 0.5) {
            self.redraw_menu();
            changed = true;
        }
        changed
    }

    /// When something is due: the next frame of a fade, else the next
    /// minute.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if !self.enabled() {
            return None;
        }
        let target = if self.open.is_some() { 100.0 } else { 0.0 };
        let shown = if self.control.open { 100.0 } else { 0.0 };
        if !self.fade.is_settled(target, &FADE)
            || !self.control_fade.is_settled(shown, &FADE)
            || self.bar_dirty
            || self.menu_dirty
            || (self.control_dirty && self.control.open)
            || self.dock.moving(now)
            || self.launchpad.moving()
            || self.layouts.moving()
            || self.switcher.moving()
            || (self.fluent()
                && (self.start.moving()
                    || self.centre.moving()
                    || self.taskbar.next_wake().is_some()))
        {
            return Some(FRAME);
        }
        if self.control.open {
            // The music and the system's answers.
            return Some(Duration::from_millis(250));
        }
        if let Some(wait) = self.dock.next_wake(now) {
            return Some(wait);
        }
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let into_minute = Duration::from_millis((since.as_millis() % 60_000) as u64);
        Some(Duration::from_secs(60).saturating_sub(into_minute) + Duration::from_millis(50))
    }

    /// The top bar shows unless a fullscreen window covers the screen.
    fn bar_shown(&self) -> bool {
        !self.info.fullscreen && !self.fluent()
    }

    /// The point falls on the visible top bar.
    fn on_bar(&self, point: Point<f64, Logical>) -> bool {
        self.bar_shown() && point.y >= 0.0 && point.y < f64::from(BAR)
    }

    fn title_at(&self, point: Point<f64, Logical>) -> Option<Title> {
        if !self.on_bar(point) {
            return None;
        }
        self.titles
            .iter()
            .find(|(_, x0, x1)| point.x >= f64::from(*x0) && point.x < f64::from(*x1))
            .map(|(title, ..)| *title)
    }

    /// The open menu's box on screen (without its shadow).
    fn menu_rect(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.menu_size;
        (
            f64::from(self.menu_x),
            f64::from(self.menu_y),
            f64::from(w - 2 * SHADOW),
            f64::from(h - 2 * SHADOW),
        )
    }

    fn row_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        let (x, y, w, h) = self.menu_rect();
        if self.open.is_none() || point.x < x || point.x >= x + w || point.y < y || point.y >= y + h
        {
            return None;
        }
        let mut top = y + f64::from(MENU_PAD);
        for (index, item) in self.items.iter().enumerate() {
            let bottom = top + f64::from(item.height());
            if point.y >= top && point.y < bottom {
                return item.run.is_some().then_some(index);
            }
            top = bottom;
        }
        None
    }

    fn open_menu(&mut self, title: Title) {
        self.menu_y = BAR + 2;
        self.anchor = None;
        self.open = Some(title);
        self.items = self.items(title);
        self.hover = None;
        self.confirm = None;
        let x0 = self
            .titles
            .iter()
            .find(|(shown, ..)| *shown == title)
            .map_or(0, |(_, x0, _)| *x0);
        self.menu_x = x0;
        self.menu_dirty = true;
        self.bar_dirty = true;
    }

    /// Open a right click's menu with `items`, its bottom centre at
    /// (`center`, `bottom`).
    fn open_context(&mut self, items: Vec<Item>, center: f64, bottom: f64) {
        self.close();
        self.set_control(false, Instant::now());
        self.context_items = items;
        self.anchor = Some((center.round() as i32, bottom.round() as i32));
        self.open = Some(Title::Context);
        self.items = self.items(Title::Context);
        self.hover = None;
        self.confirm = None;
        self.menu_dirty = true;
        self.bar_dirty = true;
    }

    /// The menu of an app in the dock or the app grid.
    fn app_menu(
        &self,
        key: &str,
        entry: Option<&veyron_core::DesktopEntry>,
        window_app: Option<&str>,
    ) -> Vec<Item> {
        let pt = pt();
        let word = |pt_text: &str, en_text: &str| if pt { pt_text } else { en_text }.to_string();
        let item = |label: String, run: Run| Item {
            label,
            chord: String::new(),
            run: Some(run),
            checked: false,
        };
        let mut items = Vec::new();
        if let Some(entry) = entry {
            let label = if window_app.is_some() {
                word("Nova janela", "New window")
            } else {
                word("Abrir", "Open")
            };
            items.push(item(label, Run::Launch(entry.clone())));
        }
        let (unpin, pin) = if self.fluent() {
            (
                word("Desafixar da barra de tarefas", "Unpin from taskbar"),
                word("Fixar na barra de tarefas", "Pin to taskbar"),
            )
        } else {
            (
                word("Remover do dock", "Remove from dock"),
                word("Manter no dock", "Keep in dock"),
            )
        };
        if self.dock.is_pinned(key) {
            items.push(item(unpin, Run::Dock(self.dock.with_pin(key, false))));
        } else {
            items.push(item(pin, Run::Dock(self.dock.with_pin(key, true))));
        }
        if let Some(app) = window_app {
            items.push(Item::separator());
            items.push(item(word("Encerrar", "Quit"), Run::Quit(app.to_string())));
        }
        items
    }

    /// The `launcher` action (a super tap, the dock's apps tile): the app
    /// grid.
    pub fn toggle_launchpad(&mut self) {
        if self.fluent() {
            let open = !self.start.open;
            self.close();
            self.set_control(false, Instant::now());
            self.centre.set_open(false);
            self.start.set_open(open);
            return;
        }
        let open = !self.launchpad.open;
        self.close();
        self.set_control(false, Instant::now());
        self.launchpad.set_open(open, &self.dock.apps);
    }

    pub fn launchpad_open(&self) -> bool {
        if self.switcher.mode() == Some(switcher::Mode::Grid) {
            return true;
        }
        if self.fluent() {
            return self.start.open;
        }
        self.enabled() && self.launchpad.open
    }

    /// A key while the app grid is open.
    pub fn launchpad_key(&mut self, key: LaunchpadKey) -> Option<GlassOutput> {
        if self.switcher.mode() == Some(switcher::Mode::Grid) {
            return self.switcher.key(key).map(switcher_output);
        }
        if self.fluent() {
            return self.start.key(key).map(start_output);
        }
        match self.launchpad.key(key, &self.dock.apps)? {
            launchpad::LaunchpadOutput::Launch(entry) => Some(GlassOutput::Launch(entry)),
        }
    }

    /// The wheel: the app grid's pages. Returns whether it took it.
    pub fn scroll(&mut self, notches: f64) -> bool {
        if self.fluent() {
            return self.start.scroll(notches);
        }
        self.enabled() && self.launchpad.scroll(notches)
    }

    /// The control centre's box on screen (without its shadow).
    fn control_rect(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.control.size();
        if self.fluent() {
            // Quick settings: over the tray, at the right end.
            return (
                f64::from(self.output.0 - w - 12),
                f64::from(self.output.1 - taskbar::HEIGHT - 12 - h),
                f64::from(w),
                f64::from(h),
            );
        }
        (
            f64::from(self.output.0 - w - 8),
            f64::from(BAR + 4),
            f64::from(w),
            f64::from(h),
        )
    }

    fn control_point(&self, point: Point<f64, Logical>) -> (f64, f64) {
        let (x, y, ..) = self.control_rect();
        (point.x - x, point.y - y)
    }

    fn set_control(&mut self, open: bool, now: Instant) {
        if open != self.control.open {
            self.control.set_open(open, now);
            self.control_dirty = true;
            self.bar_dirty = true;
        }
    }

    fn close(&mut self) {
        if self.open.is_some() {
            self.open = None;
            self.hover = None;
            self.held = None;
            self.confirm = None;
            self.bar_dirty = true;
        }
    }

    /// Escape: close the open menu. Returns whether one was open.
    pub fn escape(&mut self) -> bool {
        let open = self.open.is_some()
            || self.control.open
            || self.start.open
            || self.centre.open
            || self.layouts.open
            || self.switcher.mode().is_some();
        self.switcher.close();
        self.layouts.set_open(false);
        self.start.set_open(false);
        self.centre.set_open(false);
        self.close();
        self.set_control(false, Instant::now());
        open
    }

    /// The pointer moved. Returns whether the picture changes.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>, now: Instant) -> bool {
        if !self.enabled() {
            return false;
        }
        if self.switcher.mode().is_some() {
            return self.switcher.pointer_moved(point);
        }
        if self.layouts.open {
            return self.layouts.pointer_moved(point);
        }
        if self.fluent() {
            let mut changed = self.taskbar.pointer_moved(point);
            changed |= self.start.pointer_moved(point);
            changed |= self.centre.pointer_moved(point);
            if self.control.open {
                let inner = self.control_point(point);
                if self.control.pointer_moved(inner) {
                    self.control_dirty = true;
                    changed = true;
                }
            }
            if self.open.is_some() {
                let hover = self.row_at(point);
                if hover != self.hover {
                    self.hover = hover;
                    self.menu_dirty = true;
                    changed = true;
                }
            }
            return changed;
        }
        let dock = self.dock.pointer_moved(point, now);
        if self.control.open {
            let inner = self.control_point(point);
            if self.control.pointer_moved(inner) {
                self.control_dirty = true;
                return true;
            }
            return dock;
        }
        if self.open.is_none() {
            return dock;
        }
        // With a menu open, passing over another title opens that one.
        if let Some(title) = self.title_at(point) {
            if Some(title) != self.open {
                self.open_menu(title);
                return true;
            }
        }
        let hover = self.row_at(point);
        if hover != self.hover {
            self.hover = hover;
            self.menu_dirty = true;
            return true;
        }
        false
    }

    /// A button went down. Returns whether the shell took it.
    pub fn press(&mut self, point: Point<f64, Logical>, secondary: bool) -> bool {
        if !self.enabled() {
            return false;
        }
        let now = Instant::now();
        if self.switcher.press(point) {
            return true;
        }
        if self.layouts.open {
            // A press outside closes them and goes no further.
            self.layouts.press(point);
            return true;
        }
        if self.fluent() {
            return self.press_fluent(point, secondary, now);
        }
        // A right click on an app: its menu.
        if secondary {
            if let Some((entry, center, top)) = self.launchpad.app_at(point) {
                let items = self.app_menu(&entry.app_id, Some(&entry), None);
                self.open_context(items, center, top - 4.0);
                return true;
            }
            if self.open.is_none() {
                if let Some(app) = self.dock.app_at(point) {
                    let items =
                        self.app_menu(&app.key, app.entry.as_ref(), app.window_app.as_deref());
                    self.open_context(items, app.center, app.top);
                    return true;
                }
            }
        }
        // With a context menu open over the app grid, the menu comes first.
        if self.open == Some(Title::Context) {
            let (x, y, w, h) = self.menu_rect();
            if point.x >= x && point.x < x + w && point.y >= y && point.y < y + h {
                self.held = Some(self.row_at(point));
                return true;
            }
            self.close();
            return true;
        }
        if self.launchpad.press(point) {
            return true;
        }
        let on_button = self.on_bar(point)
            && point.x >= f64::from(self.control_button.0)
            && point.x < f64::from(self.control_button.1);
        if on_button {
            self.close();
            let open = !self.control.open;
            self.set_control(open, now);
            return true;
        }
        if self.control.open {
            let (x, y, w, h) = self.control_rect();
            if point.x >= x && point.x < x + w && point.y >= y && point.y < y + h {
                if self.control.press(self.control_point(point)) {
                    self.control_dirty = true;
                }
                return true;
            }
            // A click elsewhere only closes it.
            self.set_control(false, now);
            return true;
        }
        if let Some(title) = self.title_at(point) {
            if self.open == Some(title) {
                self.close();
            } else {
                self.open_menu(title);
            }
            self.held = None;
            return true;
        }
        if self.on_bar(point) {
            self.close();
            return true;
        }
        if self.open.is_some() {
            let (x, y, w, h) = self.menu_rect();
            if point.x >= x && point.x < x + w && point.y >= y && point.y < y + h {
                self.held = Some(self.row_at(point));
                return true;
            }
            // A click elsewhere only closes the menu.
            self.close();
            return true;
        }
        if self.dock.press(point) {
            self.dock_held = self.dock.holding();
            return true;
        }
        false
    }

    /// Whether the shell holds the button.
    pub fn holding(&self) -> bool {
        self.held.is_some()
            || self.dock_held
            || self.control.holding()
            || self.launchpad.holding()
            || self.taskbar.holding()
            || self.start.holding()
            || self.centre.holding()
            || self.layouts.holding()
            || self.switcher.holding()
    }

    /// Something that came due on its own: the Start menu's shutdown
    /// countdown ran out.
    pub fn due(&mut self, now: Instant) -> Option<GlassOutput> {
        self.start.due(now).map(start_output)
    }

    /// The button came up.
    pub fn release(&mut self, point: Point<f64, Logical>, now: Instant) -> Option<GlassOutput> {
        if self.switcher.holding() {
            return self.switcher.release(point).map(switcher_output);
        }
        if self.layouts.holding() {
            return self
                .layouts
                .release(point)
                .map(|zone| GlassOutput::Action(Action::Snap { zone }));
        }
        if self.start.holding() {
            return self.start.release(point, now).map(start_output);
        }
        if self.centre.holding() {
            self.centre.release(point);
            return None;
        }
        if self.taskbar.holding() {
            return match self.taskbar.release(point)? {
                taskbar::TaskbarOutput::Start => {
                    self.toggle_launchpad();
                    None
                }
                taskbar::TaskbarOutput::Tray => {
                    let open = !self.control.open;
                    self.close();
                    self.start.set_open(false);
                    self.centre.set_open(false);
                    self.set_control(open, now);
                    None
                }
                taskbar::TaskbarOutput::Clock => {
                    let open = !self.centre.open;
                    self.close();
                    self.start.set_open(false);
                    self.set_control(false, now);
                    self.centre.set_open(open);
                    None
                }
                taskbar::TaskbarOutput::Launch(entry) => {
                    self.start.note_launch(&entry);
                    Some(GlassOutput::Launch(entry))
                }
                taskbar::TaskbarOutput::Focus(app) => Some(GlassOutput::Focus(app)),
            };
        }
        if self.launchpad.holding() {
            return match self.launchpad.release(point, &self.dock.apps)? {
                launchpad::LaunchpadOutput::Launch(entry) => Some(GlassOutput::Launch(entry)),
            };
        }
        if self.control.holding() {
            let inner = self.control_point(point);
            let output = self.control.release(inner);
            self.control_dirty = true;
            return match output? {
                control::ControlOutput::Quiet(quiet) => Some(GlassOutput::Quiet(quiet)),
                control::ControlOutput::Dark => {
                    Action::parse("theme toggle").ok().map(GlassOutput::Action)
                }
                control::ControlOutput::Open(toggle) => {
                    self.set_control(false, now);
                    let wifi = toggle == control::Toggle::Wifi;
                    let command = if crate::state::on_path("veyron-network") {
                        if wifi {
                            "veyron-network --page wifi"
                        } else {
                            "veyron-network --page bluetooth"
                        }
                    } else if wifi {
                        "nm-connection-editor"
                    } else {
                        "blueman-manager"
                    };
                    Some(GlassOutput::Spawn(command.into()))
                }
                control::ControlOutput::Button(button) => {
                    self.set_control(false, now);
                    match button {
                        control::Button::Layout => {
                            Action::parse("layout-next").ok().map(GlassOutput::Action)
                        }
                        control::Button::Wallpaper => Action::parse("wallpaper-picker")
                            .ok()
                            .map(GlassOutput::Action),
                        control::Button::Lock => Some(GlassOutput::Power(MenuAction::Lock)),
                        control::Button::Settings => {
                            Some(GlassOutput::Spawn("veyron-settings".into()))
                        }
                    }
                }
            };
        }
        if std::mem::take(&mut self.dock_held) {
            return match self.dock.release(point, now)? {
                dock::DockOutput::Launch(entry) => Some(GlassOutput::Launch(entry)),
                dock::DockOutput::Focus(app) => Some(GlassOutput::Focus(app)),
                dock::DockOutput::Apps => Action::parse("launcher").ok().map(GlassOutput::Action),
            };
        }
        let held = self.held.take()??;
        if self.row_at(point) != Some(held) {
            return None;
        }
        let run = self.items.get(held)?.run.clone()?;
        match run {
            Run::Power(action) => {
                if action.needs_confirmation()
                    && self.confirm.is_none_or(|(asked, at)| {
                        asked != action || now.duration_since(at) > CONFIRM_FOR
                    })
                {
                    self.confirm = Some((action, now));
                    self.menu_dirty = true;
                    return None;
                }
                self.close();
                Some(GlassOutput::Power(action))
            }
            Run::Action(text) => {
                self.close();
                Action::parse(&text).ok().map(GlassOutput::Action)
            }
            Run::Spawn(command) => {
                self.close();
                Some(GlassOutput::Spawn(command))
            }
            Run::Launch(entry) => {
                self.close();
                self.launchpad.set_open(false, &self.dock.apps);
                Some(GlassOutput::Launch(entry))
            }
            Run::Dock(list) => {
                self.close();
                self.dock.set_pinned(list.clone());
                Some(GlassOutput::Dock(list))
            }
            Run::Quit(app) => {
                self.close();
                Some(GlassOutput::Quit(app))
            }
        }
    }

    /// Show the switcher in `mode` with the workspace's windows, `selected`
    /// lit (alt-tab calls it again at each step).
    pub fn show_switcher(
        &mut self,
        mode: switcher::Mode,
        entries: Vec<switcher::Entry>,
        selected: usize,
    ) {
        if self.switcher.mode() != Some(mode) {
            self.close();
            self.start.set_open(false);
            self.centre.set_open(false);
            self.layouts.set_open(false);
            self.set_control(false, Instant::now());
        }
        let workspaces = (self.info.workspace, self.info.workspaces);
        self.switcher.show(mode, entries, selected, workspaces);
    }

    pub fn switcher_mode(&self) -> Option<switcher::Mode> {
        self.switcher.mode()
    }

    pub fn close_switcher(&mut self) {
        self.switcher.close();
    }

    /// Where the switcher wants each window's live picture: its id, the
    /// box on screen and the alpha.
    pub fn thumbnails(&self) -> Vec<(u64, crate::ui::kit::Rect, f32)> {
        if !self.enabled() {
            return Vec::new();
        }
        self.switcher.thumbnails()
    }

    /// The `snap-layouts` action: open or close the grids of zones.
    /// Do not disturb changed elsewhere (an action, its timer): the
    /// control centre's tile follows.
    pub fn set_quiet(&mut self, quiet: bool) {
        if self.control.quiet != quiet {
            self.control.quiet = quiet;
            self.control_dirty = true;
        }
    }

    pub fn toggle_snap_layouts(&mut self) {
        let open = !self.layouts.open;
        self.close();
        self.start.set_open(false);
        self.centre.set_open(false);
        self.set_control(false, Instant::now());
        self.layouts.set_open(open);
    }

    /// One of Veyron's messages, for the notification centre (kept even
    /// while do not disturb holds it off the screen).
    pub fn note(&mut self, title: &str, body: Option<&str>) {
        if self.fluent() {
            let time = self.clock.0.clone();
            self.centre.push(title, body, &time);
        }
    }

    /// Fluent: feed the taskbar and the start menu, move and draw them.
    fn tick_fluent(&mut self, dt: f64) -> bool {
        let mut changed = false;
        let apps = self.dock.task_apps();
        let pinned: Vec<veyron_core::DesktopEntry> = apps
            .iter()
            .filter(|app| self.dock.is_pinned(&app.key))
            .filter_map(|app| app.entry.clone())
            .collect();
        self.taskbar.set_apps(apps, self.info.app.clone());
        self.taskbar.set_clock(self.clock.clone(), self.battery);
        if self.control.battery != self.battery {
            self.control.battery = self.battery;
            self.control_dirty = true;
        }
        self.taskbar.set_hidden(self.info.fullscreen);
        let open = if self.start.open {
            Some(taskbar::Spot::Start)
        } else if self.control.open {
            Some(taskbar::Spot::Tray)
        } else if self.centre.open {
            Some(taskbar::Spot::Clock)
        } else {
            None
        };
        self.taskbar.set_open(open);
        self.taskbar.set_unread(self.centre.unread);
        self.start.set_apps(&self.dock.apps, pinned);
        changed |= self.taskbar.tick(dt);
        changed |= self.start.tick(dt);
        changed |= self.centre.tick(dt);
        let (colors, ink) = (self.colors(), self.ink());
        let height = self.output.1;
        let taskbar_through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: (0.0, (height - taskbar::HEIGHT) as f32),
        });
        changed |= self
            .taskbar
            .prepare(&self.dock.icons, &colors, &ink, taskbar_through);
        let start_through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: self.start.canvas_origin(),
        });
        changed |= self
            .start
            .prepare(&self.dock.icons, &colors, &ink, start_through);
        let centre_through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: self.centre.canvas_origin(),
        });
        changed |= self.centre.prepare(&ink, centre_through);
        changed
    }

    /// Fluent: a button went down.
    fn press_fluent(&mut self, point: Point<f64, Logical>, secondary: bool, now: Instant) -> bool {
        // A right click on a taskbar app: its menu above it.
        if secondary {
            if let Some((app, center, top)) = self.taskbar.app_at(point) {
                let items = self.app_menu(&app.key, app.entry.as_ref(), app.window_app.as_deref());
                self.start.set_open(false);
                self.open_context(items, center, top);
                return true;
            }
        }
        if self.open == Some(Title::Context) {
            let (x, y, w, h) = self.menu_rect();
            if point.x >= x && point.x < x + w && point.y >= y && point.y < y + h {
                self.held = Some(self.row_at(point));
                return true;
            }
            self.close();
            return true;
        }
        if self.start.open {
            if self.start.press(point) {
                return true;
            }
            // The start button closes it through the taskbar; elsewhere a
            // click only closes it.
            if self.taskbar.spot_at(point) != Some(taskbar::Spot::Start) {
                self.start.set_open(false);
                if !self.taskbar.covers(point) {
                    return true;
                }
            }
        }
        if self.centre.open {
            if self.centre.press(point) {
                return true;
            }
            if self.taskbar.spot_at(point) != Some(taskbar::Spot::Clock) {
                self.centre.set_open(false);
                if !self.taskbar.covers(point) {
                    return true;
                }
            }
        }
        if self.control.open {
            let (x, y, w, h) = self.control_rect();
            if point.x >= x && point.x < x + w && point.y >= y && point.y < y + h {
                if self.control.press(self.control_point(point)) {
                    self.control_dirty = true;
                }
                return true;
            }
            let on_tray = matches!(self.taskbar.spot_at(point), Some(taskbar::Spot::Tray));
            if !on_tray {
                self.set_control(false, now);
                if !self.taskbar.covers(point) {
                    return true;
                }
            }
        }
        self.taskbar.press(point)
    }

    fn fluent_elements(&self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let fade = (self.fade.position() / 100.0).clamp(0.0, 1.0) as f32;
        if fade > 0.01 {
            let origin = Point::from((f64::from(self.menu_x), f64::from(self.menu_y)));
            push(
                &mut elements,
                renderer,
                &self.menu,
                Point::from((
                    f64::from(self.menu_x - SHADOW),
                    f64::from(self.menu_y - SHADOW),
                )),
                fade,
                origin,
                (1.0, 1.0),
            );
        }
        elements.extend(self.start.elements(renderer));
        elements.extend(self.centre.elements(renderer));
        let shown = (self.control_fade.position() / 100.0).clamp(0.0, 1.0);
        if shown > 0.01 {
            let (x, y, w, h) = self.control_rect();
            // Quick settings rise a little out of the tray as they fade in.
            let lift = (1.0 - shown) * 12.0;
            push(
                &mut elements,
                renderer,
                &self.control_buffer,
                Point::from((
                    x - f64::from(control::FLUENT_MARGIN),
                    y - f64::from(control::FLUENT_MARGIN) + lift,
                )),
                shown as f32,
                Point::from((x + w, y + h)),
                (1.0, 1.0),
            );
        }
        elements.extend(self.taskbar.elements(renderer));
        elements
    }

    fn redraw_bar(&mut self) {
        self.bar_dirty = false;
        let Some(font) = font() else {
            return;
        };
        let colors = self.colors();
        let body = &font.faces[0];
        let label = font.label();
        let title_face = &font.faces[font.faces.len() - 1];
        let (width, height) = (self.output.0, BAR);
        let mut canvas = Canvas::new(width, height);
        let (w, h) = (width as f32, height as f32);
        // The glass: a tinted body, lighter towards the top, a hairline
        // along the bottom.
        let mut tint = colors.background;
        tint[3] = 0.62;
        if let Some(backdrop) = &self.backdrop {
            let through = Through {
                backdrop,
                origin: (0.0, 0.0),
            };
            paint_through(&mut canvas, (0.0, 0.0, w, h), through, |_, _| 1.0);
            tint[3] = 0.42;
        }
        fill_in(&mut canvas, (0.0, 0.0, w, h), tint, |_, _| 1.0);
        fill_in(
            &mut canvas,
            (0.0, 0.0, w, h),
            [1.0, 1.0, 1.0, 0.07],
            |_, py| 1.0 - py / h,
        );
        fill_in(
            &mut canvas,
            (0.0, h - 1.0, w, h),
            [1.0, 1.0, 1.0, 0.10],
            |_, _| 1.0,
        );

        let baseline = (height + label.ascent) / 2 - 1;
        let mut titles = Vec::new();
        let mut x = 8;
        for title in self.shown_titles() {
            let text = self.title_text(title);
            let face = if title == Title::App {
                title_face
            } else {
                label
            };
            let inner = if title == Title::System {
                18
            } else {
                face.measure(&text)
            };
            let (x0, x1) = (x, x + inner + 2 * TITLE_PAD);
            if self.open == Some(title) {
                let mut pill = colors.text;
                pill[3] = 0.16;
                let (a, b) = (x0 as f32 + 2.0, x1 as f32 - 2.0);
                fill_in(&mut canvas, (a, 3.0, b, h - 3.0), pill, |px, py| {
                    0.5 - rounded_rect(px, py, a, 4.0, b, h - 4.0, 7.0)
                });
            }
            if title == Title::System {
                mark(&mut canvas, (x0 + TITLE_PAD + 9) as f32, h / 2.0, &colors);
            } else {
                canvas.text(
                    face,
                    &text,
                    x0 + TITLE_PAD,
                    baseline,
                    colors.text,
                    font.coverage,
                );
            }
            titles.push((title, x0, x1));
            x = x1;
        }
        self.titles = titles;

        // Right side: the date and time, then the battery.
        let mut right = width - 14;
        let (clock, date) = &self.clock;
        let date = match date.split_once(' ') {
            Some((weekday, rest)) => format!("{} {rest}", super::orb::capitalize(weekday)),
            None => date.clone(),
        };
        let when = format!("{date}   {clock}");
        let when_w = label.measure(&when);
        canvas.text(
            label,
            &when,
            right - when_w,
            baseline,
            colors.text,
            font.coverage,
        );
        right -= when_w + 10;
        // The control centre's button: two switches.
        let (b0, b1) = (right - 34, right);
        if self.control.open {
            let mut pill = colors.text;
            pill[3] = 0.16;
            let (a, b) = (b0 as f32 + 2.0, b1 as f32 - 2.0);
            fill_in(&mut canvas, (a, 3.0, b, h - 3.0), pill, |px, py| {
                0.5 - rounded_rect(px, py, a, 4.0, b, h - 4.0, 7.0)
            });
        }
        switches(&mut canvas, (b0 + b1) as f32 / 2.0, h / 2.0, colors.text);
        self.control_button = (b0, b1);
        right = b0 - 8;
        if let Some((percent, charging)) = self.battery {
            let text = format!("{percent}%");
            let text_w = body.measure(&text);
            canvas.text(
                body,
                &text,
                right - text_w,
                baseline,
                colors.text,
                font.coverage,
            );
            right -= text_w + 6;
            battery(
                &mut canvas,
                (right - 26) as f32,
                h / 2.0,
                percent,
                charging,
                &colors,
            );
        }
        upload(&mut self.bar, &mut self.bar_drawn, &canvas);
    }

    fn redraw_menu(&mut self) {
        self.menu_dirty = false;
        let Some(font) = font() else {
            return;
        };
        let colors = self.colors();
        let body = &font.faces[0];
        let pt = pt();
        // The labels, with a confirmation in place of the entry it asks for.
        let labels: Vec<String> = self
            .items
            .iter()
            .map(|item| match (&item.run, self.confirm) {
                (Some(Run::Power(action)), Some((asked, _))) if *action == asked => {
                    if pt {
                        "Clique de novo para confirmar".to_string()
                    } else {
                        "Click again to confirm".to_string()
                    }
                }
                _ => item.label.clone(),
            })
            .collect();
        let check = 22;
        let widest = self
            .items
            .iter()
            .zip(&labels)
            .map(|(item, label)| {
                let chord = if item.chord.is_empty() {
                    0
                } else {
                    body.measure(&item.chord) + 28
                };
                check + body.measure(label) + chord
            })
            .max()
            .unwrap_or(0);
        let inner_w = (widest + 2 * 14).clamp(MENU_MIN, 420);
        let inner_h = self.items.iter().map(Item::height).sum::<i32>() + 2 * MENU_PAD;
        let (width, height) = (inner_w + 2 * SHADOW, inner_h + 2 * SHADOW);
        // A context menu sits centred above what was clicked.
        if let Some((center, bottom)) = self.anchor {
            self.menu_x = center - inner_w / 2;
            self.menu_y = (bottom - inner_h).max(BAR + 2);
        }
        // Keep the menu on screen.
        self.menu_x = self.menu_x.min(self.output.0 - inner_w - 4).max(4);
        self.menu_size = (width, height);

        let mut canvas = Canvas::new(width, height);
        let (x0, y0) = (SHADOW as f32, SHADOW as f32);
        let (x1, y1) = (x0 + inner_w as f32, y0 + inner_h as f32);
        let through = self.backdrop.as_ref().map(|backdrop| Through {
            backdrop,
            origin: ((self.menu_x - SHADOW) as f32, (self.menu_y - SHADOW) as f32),
        });
        glass_panel_over(
            &mut canvas,
            (x0, y0, x1, y1),
            MENU_RADIUS,
            &colors,
            through,
            false,
        );

        let mut top = SHADOW + MENU_PAD;
        for (index, (item, label)) in self.items.iter().zip(&labels).enumerate() {
            let row_h = item.height();
            if item.run.is_none() {
                let line_y = (top + row_h / 2) as f32;
                let mut line = colors.text;
                line[3] = 0.12;
                fill_in(
                    &mut canvas,
                    (x0 + 12.0, line_y - 0.5, x1 - 12.0, line_y + 0.5),
                    line,
                    |_, _| 1.0,
                );
                top += row_h;
                continue;
            }
            let hovered = self.hover == Some(index);
            let asking = matches!((&item.run, self.confirm), (Some(Run::Power(action)), Some((asked, _))) if *action == asked);
            let (ink, muted) = if hovered {
                let (a, b) = (x0 + 6.0, x1 - 6.0);
                let (c, d) = (top as f32 + 1.0, (top + row_h) as f32 - 1.0);
                let fill = if asking { colors.danger } else { colors.accent };
                fill_in(&mut canvas, (a, c, b, d), fill, |px, py| {
                    0.5 - rounded_rect(px, py, a, c, b, d, 7.0)
                });
                let on = if asking {
                    colors.on_danger
                } else {
                    colors.on_accent
                };
                let mut soft = on;
                soft[3] *= 0.75;
                (on, soft)
            } else if asking {
                (colors.danger, colors.muted)
            } else {
                (colors.text, colors.muted)
            };
            let baseline = top + (row_h + body.ascent) / 2 - 1;
            if item.checked {
                tick_mark(
                    &mut canvas,
                    (SHADOW + 14 + 6) as f32,
                    (top + row_h / 2) as f32,
                    ink,
                );
            }
            let text_x = SHADOW + 14 + check;
            let room = inner_w - 28 - check;
            let text = ellipsize(body, label, room);
            canvas.text(body, &text, text_x, baseline, ink, font.coverage);
            if !item.chord.is_empty() && !asking {
                let chord_w = body.measure(&item.chord);
                canvas.text(
                    body,
                    &item.chord,
                    SHADOW + inner_w - 14 - chord_w,
                    baseline,
                    muted,
                    font.coverage,
                );
            }
            top += row_h;
        }
        upload(&mut self.menu, &mut self.menu_drawn, &canvas);
    }

    pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if !self.enabled() {
            return elements;
        }
        // The switcher and the snap layouts lie over everything.
        elements.extend(self.switcher.elements(renderer));
        elements.extend(self.layouts.elements(renderer));
        if self.fluent() {
            elements.extend(self.fluent_elements(renderer));
            return elements;
        }
        // The app grid covers everything else.
        elements.extend(self.launchpad.elements(renderer));
        let shown = (self.control_fade.position() / 100.0).clamp(0.0, 1.0);
        if shown > 0.01 {
            let (x, y, w, _) = self.control_rect();
            // It grows a little out of its button as it fades in.
            let scale = 0.96 + 0.04 * shown;
            push(
                &mut elements,
                renderer,
                &self.control_buffer,
                Point::from((x - f64::from(SHADOW), y - f64::from(SHADOW))),
                shown as f32,
                Point::from((x + w, y)),
                (scale, scale),
            );
        }
        let fade = (self.fade.position() / 100.0).clamp(0.0, 1.0) as f32;
        if fade > 0.01 {
            let origin = Point::from((f64::from(self.menu_x), f64::from(self.menu_y)));
            push(
                &mut elements,
                renderer,
                &self.menu,
                Point::from((
                    f64::from(self.menu_x - SHADOW),
                    f64::from(self.menu_y - SHADOW),
                )),
                fade,
                origin,
                (1.0, 1.0),
            );
        }
        if self.bar_shown() {
            push(
                &mut elements,
                renderer,
                &self.bar,
                Point::from((0.0, 0.0)),
                1.0,
                Point::from((0.0, 0.0)),
                (1.0, 1.0),
            );
        }
        elements.extend(self.dock.elements(renderer, now));
        elements
    }
}

fn layout_name(kind: LayoutKind, pt: bool) -> String {
    let (pt_name, en_name) = match kind {
        LayoutKind::Scroll => ("Colunas rolantes", "Scrolling columns"),
        LayoutKind::MasterStack => ("Mestre e pilha", "Master and stack"),
        LayoutKind::Tree => ("Árvore", "Tree"),
        LayoutKind::Dwindle => ("Divisões", "Dwindle"),
        LayoutKind::Spiral => ("Espiral", "Spiral"),
        LayoutKind::Grid => ("Grade", "Grid"),
        LayoutKind::CenterTile => ("Mestre no centro", "Centred master"),
        LayoutKind::Deck => ("Baralho", "Deck"),
        LayoutKind::Monocle => ("Uma janela", "Monocle"),
        LayoutKind::Floating => ("Flutuante", "Floating"),
        LayoutKind::Auto => ("Automático", "Automatic"),
        LayoutKind::Orbit => ("Canvas dinâmico", "Dynamic canvas"),
    };
    if pt { pt_name } else { en_name }.to_string()
}

/// A glass panel: a soft shadow, a tinted body, a sheen along the top and
/// a thin rim that is brighter where the light falls.
pub(super) fn glass_panel(
    canvas: &mut Canvas,
    rect: (f32, f32, f32, f32),
    radius: f32,
    colors: &Colors,
) {
    glass_panel_over(canvas, rect, radius, colors, None, false);
}

/// Place the part `src` (in the picture's own pixels) of `buffer` on screen
/// over `rect`, stretched to fill it: the frosted wallpaper behind a pane.
pub(super) fn push_crop(
    elements: &mut Vec<ZoomElement>,
    renderer: &mut GlesRenderer,
    buffer: &MemoryRenderBuffer,
    src: (f64, f64, f64, f64),
    rect: (f64, f64, f64, f64),
    alpha: f32,
) {
    let (sx, sy, sw, sh) = src;
    let (x, y, w, h) = rect;
    if sw <= 0.0 || sh <= 0.0 || w < 1.0 || h < 1.0 {
        return;
    }
    let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        Point::<f64, Logical>::from((x, y)).to_physical(1.0),
        buffer,
        Some(alpha.clamp(0.0, 1.0)),
        Some(Rectangle::new((sx, sy).into(), (sw, sh).into())),
        Some(Size::from((w.round() as i32, h.round() as i32))),
        Kind::Unspecified,
    ) else {
        return;
    };
    elements.push(ZoomElement::from(SceneElement::from(element)));
}

/// What shows through the glass: the frosted wallpaper, and where the
/// canvas's top-left corner is on screen.
#[derive(Clone, Copy)]
pub(in crate::state) struct Through<'a> {
    pub backdrop: &'a Backdrop,
    pub origin: (f32, f32),
}

/// Paint the frosted wallpaper where `coverage(px, py)` says.
pub(in crate::state) fn paint_through(
    canvas: &mut Canvas,
    (left, top, right, bottom): (f32, f32, f32, f32),
    through: Through,
    coverage: impl Fn(f32, f32) -> f32,
) {
    let x0 = (left.floor() as i32).max(0);
    let y0 = (top.floor() as i32).max(0);
    let x1 = (right.ceil() as i32).min(canvas.width);
    let y1 = (bottom.ceil() as i32).min(canvas.height);
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let amount = coverage(px, py).clamp(0.0, 1.0);
            if amount > 0.0 {
                let color = through
                    .backdrop
                    .sample(through.origin.0 + px, through.origin.1 + py);
                canvas.blend(x, y, color, amount);
            }
        }
    }
}

/// [`glass_panel`] over the frosted wallpaper (`through`), or tinted for
/// a backdrop drawn behind it separately (`see_through`): the tint is then
/// lighter so the wallpaper shows.
pub(super) fn glass_panel_over(
    canvas: &mut Canvas,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
    radius: f32,
    colors: &Colors,
    through: Option<Through>,
    see_through: bool,
) {
    let reach = SHADOW as f32;
    let shape = |px: f32, py: f32| rounded_rect(px, py, x0, y0, x1, y1, radius);
    // The shadow, a little lower than the panel.
    fill_in(
        canvas,
        (x0 - reach, y0 - reach, x1 + reach, y1 + reach),
        [0.0, 0.0, 0.0, 0.26],
        |px, py| {
            if rounded_rect(px, py, x0, y0, x1, y1, radius) <= 0.0 {
                // Under the panel: the body covers it.
                return 0.0;
            }
            // A blurred copy of the shape, a little lower.
            let d = rounded_rect(px, py - 3.0, x0, y0, x1, y1, radius) + 2.0;
            let t = (1.0 - d.max(0.0) / reach).max(0.0);
            t * t * t
        },
    );
    if let Some(through) = through {
        paint_through(canvas, (x0, y0, x1, y1), through, |px, py| {
            0.5 - shape(px, py)
        });
    }
    let mut tint = colors.background;
    tint[3] = if through.is_some() || see_through {
        0.6
    } else {
        0.86
    };
    fill_in(canvas, (x0, y0, x1, y1), tint, |px, py| 0.5 - shape(px, py));
    let height = y1 - y0;
    fill_in(canvas, (x0, y0, x1, y1), [1.0, 1.0, 1.0, 0.09], |px, py| {
        let inside = (0.5 - shape(px, py)).clamp(0.0, 1.0);
        inside * (1.0 - (py - y0) / (height * 0.45)).max(0.0)
    });
    // The rim: bright at the top, fading towards the bottom.
    fill_in(canvas, (x0, y0, x1, y1), [1.0, 1.0, 1.0, 0.26], |px, py| {
        let d = shape(px, py);
        let ring = (1.0 - (d + 0.75).abs() / 0.75).clamp(0.0, 1.0);
        ring * (1.0 - 0.7 * (py - y0) / height)
    });
}

/// The shell's mark: Veyron's orb of light, drawn once.
fn mark(canvas: &mut Canvas, cx: f32, cy: f32, _colors: &Colors) {
    const SIDE: u32 = 18;
    static PIXELS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let pixels =
        PIXELS.get_or_init(|| veyron_core::logo::render(SIDE, veyron_core::logo::LogoStyle::Orb));
    let (x0, y0) = (
        (cx - SIDE as f32 / 2.0).round() as i32,
        (cy - SIDE as f32 / 2.0).round() as i32,
    );
    for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = ((index as u32 % SIDE) as i32, (index as u32 / SIDE) as i32);
        let color = [
            f32::from(pixel[0]) / 255.0,
            f32::from(pixel[1]) / 255.0,
            f32::from(pixel[2]) / 255.0,
            1.0,
        ];
        canvas.blend(x0 + x, y0 + y, color, f32::from(pixel[3]) / 255.0);
    }
}

/// The control centre's button: two small switches, one on, one off.
fn switches(canvas: &mut Canvas, cx: f32, cy: f32, ink: [f32; 4]) {
    fill_in(
        canvas,
        (cx - 10.0, cy - 9.0, cx + 10.0, cy + 9.0),
        ink,
        |px, py| {
            let pill = |y: f32| rounded_rect(px, py, cx - 8.0, y - 3.5, cx + 8.0, y + 3.5, 3.5);
            let top =
                (pill(cy - 4.5).abs() - 0.7).min((px - (cx + 4.0)).hypot(py - (cy - 4.5)) - 2.2);
            let bottom =
                (pill(cy + 4.5).abs() - 0.7).min((px - (cx - 4.0)).hypot(py - (cy + 4.5)) - 2.2);
            0.5 - top.min(bottom)
        },
    );
}

/// A battery: an outline, the charge filled, a bolt while charging.
fn battery(canvas: &mut Canvas, x: f32, cy: f32, percent: u8, charging: bool, colors: &Colors) {
    let (w, h) = (22.0, 11.0);
    let (x0, y0, x1, y1) = (x, cy - h / 2.0, x + w, cy + h / 2.0);
    let mut outline = colors.text;
    outline[3] *= 0.55;
    fill_in(
        canvas,
        (x0 - 1.0, y0 - 1.0, x1 + 4.0, y1 + 1.0),
        outline,
        |px, py| {
            let d = rounded_rect(px, py, x0, y0, x1, y1, 3.0);
            let ring = 0.5 - (d.abs() - 0.6);
            let nub = 0.5 - rounded_rect(px, py, x1 + 1.0, cy - 2.5, x1 + 2.8, cy + 2.5, 1.0);
            ring.max(nub)
        },
    );
    let level = f32::from(percent.min(100)) / 100.0;
    let fill_to = x0 + 2.0 + (w - 4.0) * level;
    let color = if percent <= 15 && !charging {
        colors.danger
    } else {
        colors.text
    };
    fill_in(
        canvas,
        (x0 + 2.0, y0 + 2.0, fill_to, y1 - 2.0),
        color,
        |px, py| 0.5 - rounded_rect(px, py, x0 + 2.0, y0 + 2.0, fill_to, y1 - 2.0, 1.5),
    );
    if charging {
        let mut bolt = colors.background;
        bolt[3] = 1.0;
        let (bx, by) = (x0 + w / 2.0, cy);
        fill_in(
            canvas,
            (bx - 5.0, by - 6.0, bx + 5.0, by + 6.0),
            bolt,
            |px, py| {
                let upper = (px - bx).abs() + (py - by + 2.0).abs() * 0.5 - 2.2;
                0.5 - upper.min((px - bx + 1.0).abs() * 0.8 + (py - by - 3.0).abs() * 0.6 - 1.6)
            },
        );
    }
}

/// A check mark for the chosen entry.
fn tick_mark(canvas: &mut Canvas, cx: f32, cy: f32, color: [f32; 4]) {
    let segment = |px: f32, py: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32)| {
        let (vx, vy, wx, wy) = (bx - ax, by - ay, px - ax, py - ay);
        let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
        (wx - vx * t).hypot(wy - vy * t) - 1.0
    };
    fill_in(
        canvas,
        (cx - 7.0, cy - 7.0, cx + 7.0, cy + 7.0),
        color,
        |px, py| {
            let d = segment(px, py, (cx - 4.5, cy), (cx - 1.5, cy + 3.5)).min(segment(
                px,
                py,
                (cx - 1.5, cy + 3.5),
                (cx + 4.5, cy - 4.0),
            ));
            0.5 - d
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glass() -> Glass {
        let mut glass = Glass::default();
        glass.configure(
            &ShellConfig {
                style: ShellStyle::Glass,
                ..ShellConfig::default()
            },
            vec![(Action::parse("close").expect("action"), "super+q".into())],
            vec!["work".into()],
        );
        glass.set_output(1366, 768);
        glass.tick(
            Instant::now(),
            Info {
                app: Some("org.kde.dolphin".into()),
                workspace: 1,
                workspaces: 3,
                layout: LayoutKind::Grid,
                ..Info::default()
            },
        );
        glass
    }

    #[test]
    fn fullscreen_hides_the_top_bar() {
        let mut glass = glass();
        let (_, x0, x1) = glass.titles[3];
        let title = Point::from((f64::from(x0 + x1) / 2.0, 10.0));
        let button = Point::from((
            f64::from(glass.control_button.0 + glass.control_button.1) / 2.0,
            10.0,
        ));
        glass.tick(
            Instant::now(),
            Info {
                fullscreen: true,
                ..glass.info.clone()
            },
        );
        // The window under it gets the clicks: nothing of the bar is there.
        assert!(
            !glass.press(title, false),
            "a title under a fullscreen window"
        );
        assert!(!glass.press(button, false), "the control button too");
        assert!(
            !glass.press(Point::from((2.0, 5.0)), false),
            "the bare strip"
        );
        assert!(glass.open.is_none() && !glass.control.open);
    }

    #[test]
    fn app_ids_become_names() {
        assert_eq!(app_name("org.kde.dolphin"), "Dolphin");
        assert_eq!(app_name("kitty"), "Kitty");
        assert_eq!(app_name(""), "");
    }

    #[test]
    fn every_menu_entry_runs_a_real_action() {
        let glass = glass();
        for title in glass.shown_titles() {
            for item in glass.items(title) {
                if let Some(Run::Action(text)) = &item.run {
                    assert!(Action::parse(text).is_ok(), "{text} does not parse");
                }
            }
        }
    }

    #[test]
    fn the_menus_show_the_state_and_the_shortcuts() {
        let glass = glass();
        let layout = glass.items(Title::Layout);
        let checked: Vec<_> = layout.iter().filter(|item| item.checked).collect();
        assert_eq!(checked.len(), 1);
        assert_eq!(checked[0].run, Some(Run::Action("layout grid".into())));
        let spaces = glass.items(Title::Spaces);
        assert!(spaces[1].checked, "the second space is the active one");
        let close = glass
            .items(Title::App)
            .into_iter()
            .find(|item| item.run == Some(Run::Action("close".into())))
            .expect("a close entry");
        assert!(close.chord.contains('Q'), "{}", close.chord);
    }

    #[test]
    fn clicking_a_title_opens_its_menu_and_an_entry_runs() {
        let mut glass = glass();
        let now = Instant::now();
        let (_, x0, x1) = glass.titles[3];
        let title = Point::from((f64::from(x0 + x1) / 2.0, 10.0));
        assert!(glass.press(title, false));
        assert_eq!(glass.open, Some(Title::Layout));
        glass.tick(now, glass.info.clone());
        // The first entry: the first layout.
        let (x, y, ..) = glass.menu_rect();
        let row = Point::from((x + 40.0, y + f64::from(MENU_PAD + ROW / 2)));
        assert!(glass.press(row, false));
        let output = glass.release(row, now);
        assert!(matches!(output, Some(GlassOutput::Action(_))), "{output:?}");
        assert!(glass.open.is_none());
    }

    #[test]
    fn shutting_down_asks_twice() {
        let mut glass = glass();
        let now = Instant::now();
        glass.open_menu(Title::System);
        glass.tick(now, glass.info.clone());
        let index = glass
            .items
            .iter()
            .position(|item| item.run == Some(Run::Power(MenuAction::PowerOff)))
            .expect("shut down");
        let (x, y, ..) = glass.menu_rect();
        let top: i32 = glass.items[..index].iter().map(Item::height).sum();
        let row = Point::from((x + 40.0, y + f64::from(MENU_PAD + top + ROW / 2)));
        glass.press(row, false);
        assert_eq!(glass.release(row, now), None);
        glass.press(row, false);
        assert_eq!(
            glass.release(row, now),
            Some(GlassOutput::Power(MenuAction::PowerOff))
        );
    }

    #[test]
    fn off_it_takes_nothing() {
        let mut glass = Glass::default();
        assert!(!glass.press(Point::from((10.0, 10.0)), false));
        assert_eq!(glass.reserve(), (0, 0));
        assert!(glass.next_wake(Instant::now()).is_none());
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    /// Writes the three logo styles on dark and light grounds, large and
    /// small, to `$VEYRON_PREVIEW/logos.png`.
    #[test]
    #[ignore = "writes a picture; run with VEYRON_PREVIEW=<dir>"]
    fn logos() {
        use veyron_core::logo::{render, LogoStyle};
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("preview folder");
        let (big, small, pad) = (240u32, 32u32, 30u32);
        let cell = big + small + 3 * pad;
        let styles = [LogoStyle::Orb, LogoStyle::Halo, LogoStyle::Bloom];
        let grounds = [[18u8, 18, 24], [236, 236, 240]];
        let (w, h) = (cell * 3, (big + 2 * pad) * 2);
        let mut sheet = image::RgbImage::new(w, h);
        for (row, ground) in grounds.iter().enumerate() {
            for x in 0..w {
                for y in 0..big + 2 * pad {
                    sheet.put_pixel(x, row as u32 * (big + 2 * pad) + y, image::Rgb(*ground));
                }
            }
            for (column, style) in styles.iter().enumerate() {
                let x0 = column as u32 * cell + pad;
                let y0 = row as u32 * (big + 2 * pad) + pad;
                for (size, dx, dy) in [(big, 0, 0), (small, big + pad, (big - small) / 2)] {
                    let pixels = render(size, *style);
                    for y in 0..size {
                        for x in 0..size {
                            let i = ((y * size + x) * 4) as usize;
                            let a = f32::from(pixels[i + 3]) / 255.0;
                            let at = (x0 + dx + x, y0 + dy + y);
                            let under = sheet.get_pixel(at.0, at.1).0;
                            let mix = |c: usize| {
                                (f32::from(pixels[i + c]) * a + f32::from(under[c]) * (1.0 - a))
                                    .round() as u8
                            };
                            sheet.put_pixel(at.0, at.1, image::Rgb([mix(0), mix(1), mix(2)]));
                        }
                    }
                }
            }
        }
        sheet.save(dir.join("logos.png")).expect("written");
    }

    /// Writes the bar with a menu open to `$VEYRON_PREVIEW/glass-bar.png`.
    #[test]
    #[ignore = "writes a picture; run with VEYRON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("preview folder");
        let mut glass = Glass::default();
        glass.configure(
            &ShellConfig {
                style: ShellStyle::Glass,
                ..ShellConfig::default()
            },
            [
                ("close", "super+q"),
                ("toggle-fullscreen", "super+f"),
                ("toggle-floating", "super+shift+space"),
                ("pip", "super+p"),
            ]
            .into_iter()
            .map(|(action, chord)| (Action::parse(action).expect("action"), chord.to_string()))
            .collect(),
            vec![],
        );
        glass.set_output(900, 420);
        let info = Info {
            app: Some("org.kde.dolphin".into()),
            workspace: 0,
            workspaces: 4,
            layout: LayoutKind::Scroll,
            ..Info::default()
        };
        let now = Instant::now();
        glass.tick(now, info.clone());
        glass.open_menu(Title::App);
        glass.hover = Some(1);
        glass.tick(now, info);
        // Compose: a wallpaper-like gradient, the bar, the menu.
        let (w, h) = glass.output;
        let mut scene = Canvas::new(w, h);
        fill_in(
            &mut scene,
            (0.0, 0.0, w as f32, h as f32),
            [1.0; 4],
            |_, _| 1.0,
        );
        for y in 0..h {
            for x in 0..w {
                let t = x as f32 / w as f32;
                let s = y as f32 / h as f32;
                scene.blend(
                    x,
                    y,
                    [0.18 + 0.5 * t, 0.22 + 0.2 * s, 0.55 - 0.2 * t, 1.0],
                    1.0,
                );
            }
        }
        let paint = |scene: &mut Canvas,
                     buffer: &mut MemoryRenderBuffer,
                     (w, h): (i32, i32),
                     at: (i32, i32)| {
            let mut pixels = Vec::new();
            let mut context = buffer.render();
            let _ = context.draw(|memory| {
                pixels.extend_from_slice(&memory[..(w * h * 4) as usize]);
                Ok::<_, ()>(Vec::new())
            });
            drop(context);
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let px = &pixels[i..i + 4];
                    let alpha = f32::from(px[3]) / 255.0;
                    if alpha > 0.0 {
                        let color = [
                            f32::from(px[2]) / 255.0 / alpha,
                            f32::from(px[1]) / 255.0 / alpha,
                            f32::from(px[0]) / 255.0 / alpha,
                            1.0,
                        ];
                        scene.blend(at.0 + x, at.1 + y, color, alpha);
                    }
                }
            }
        };
        let (bar_size, menu_size) = (glass.bar_drawn, glass.menu_drawn);
        let menu_at = (glass.menu_x - SHADOW, glass.menu_y - SHADOW);
        paint(&mut scene, &mut glass.bar, bar_size, (0, 0));
        paint(&mut scene, &mut glass.menu, menu_size, menu_at);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for pixel in scene.pixels.chunks(4) {
            rgba.extend([pixel[2], pixel[1], pixel[0], 255]);
        }
        image::save_buffer(
            dir.join("glass-bar.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }
}

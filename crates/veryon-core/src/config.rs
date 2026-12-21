//! Configuration model, parser and validation.
//!
//! Veryon uses TOML because it is easy to read and merge, and because a typo in
//! an unknown key is reported as an error instead of being silently ignored.
//! Every value is validated before the compositor starts using it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use crate::{
    action::{Action, ActionParseError},
    input::InputConfig,
    layout::LayoutConfig,
    motion::MotionConfig,
    profiles::{Profile, Profiles},
    rules::{RuleSet, WindowRule},
    theme::ThemeConfig,
    tiling::LayoutKind,
};

/// Modifiers that can be part of a keybinding chord.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Modifiers {
    /// Case-insensitive match used by the input layer.
    pub fn matches(&self, ctrl: bool, alt: bool, shift: bool, logo: bool) -> bool {
        self.ctrl == ctrl && self.alt == alt && self.shift == shift && self.logo == logo
    }
}

/// A named workspace that exists as soon as the compositor starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspacePreset {
    /// Label also used by `workspace <name>` and window rules.
    pub name: String,
    /// Sparse grid coordinate. Set both `x` and `y`, or neither.
    pub x: Option<i64>,
    pub y: Option<i64>,
    /// Layout selected when the workspace is created.
    pub layout: Option<LayoutKind>,
}

impl WorkspacePreset {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("workspace name cannot be empty".to_string());
        }
        if self.name.len() > 64 {
            return Err("workspace name cannot be longer than 64 bytes".to_string());
        }
        if self.x.is_some() != self.y.is_some() {
            return Err(format!(
                "workspace '{}' needs both x and y, or neither",
                self.name
            ));
        }
        Ok(())
    }

    /// Pinned grid position, when the preset sets one.
    pub fn position(&self) -> Option<(i64, i64)> {
        self.x.zip(self.y)
    }
}

/// A chord bound to an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub modifiers: Modifiers,
    /// Lowercase keysym name, e.g. `return`, `left`, `1`.
    pub key: String,
    pub action: Action,
}

impl Binding {
    /// Parse a chord such as `super+shift+left`.
    ///
    /// The last `+`-separated token is the key, so names that need a literal
    /// `+` use `plus`.
    pub fn parse(chord: &str, action: Action) -> Result<Binding, ConfigError> {
        let mut parts: Vec<&str> = chord
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();

        let key = parts
            .pop()
            .ok_or_else(|| ConfigError::Invalid(format!("empty keybinding chord '{chord}'")))?
            .to_ascii_lowercase();

        let mut modifiers = Modifiers::default();
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "super" | "logo" | "mod" | "win" | "meta" => modifiers.logo = true,
                "ctrl" | "control" => modifiers.ctrl = true,
                "alt" | "mod1" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                other => {
                    return Err(ConfigError::UnknownModifier {
                        chord: chord.to_string(),
                        modifier: other.to_string(),
                    })
                }
            }
        }

        if key.is_empty() {
            return Err(ConfigError::Invalid(format!(
                "empty key in keybinding chord '{chord}'"
            )));
        }

        Ok(Binding {
            modifiers,
            key,
            action,
        })
    }

    /// Canonical chord text, used when writing a configuration file back out.
    pub fn chord(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.logo {
            parts.push("super");
        }
        if self.modifiers.ctrl {
            parts.push("ctrl");
        }
        if self.modifiers.alt {
            parts.push("alt");
        }
        if self.modifiers.shift {
            parts.push("shift");
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

/// Visual configuration (phase 1 keeps the surface intentionally small).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    /// Desktop background colour, `#rgb`, `#rrggbb` or `#rrggbbaa`.
    pub background: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            background: "#101014".to_string(),
        }
    }
}

impl Appearance {
    /// Background colour as linear-ish RGBA floats for the renderer.
    /// Falls back to the default colour if the stored value is invalid, which
    /// cannot happen for a config produced through [`Config::from_toml_str`].
    pub fn background_rgba(&self) -> [f32; 4] {
        parse_hex_color(&self.background).unwrap_or([0.063, 0.063, 0.078, 1.0])
    }
}

/// Behaviour that is not visual and not tiling geometry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Behavior {
    /// Remember the last floating geometry per app id and restore it for the
    /// next window of that application.
    pub remember_geometry: bool,
    /// Open a new window on the output and workspace where the same application
    /// already lives. Rules that pin a workspace always win over it.
    pub smart_workspace: bool,
    /// Focus the window under the pointer without clicking. Windows only
    /// partly on screen still need a click, so focusing never scrolls the
    /// layout out from under the pointer.
    pub focus_follows_mouse: bool,
    /// Hide the pointer after this many seconds without motion (0: never).
    pub cursor_hide_after: u32,
    /// Remove a workspace once it is empty and no longer active, so walking
    /// the grid does not leave empty cells behind. The origin cell, the
    /// `[[workspaces]]` presets and the special workspace always stay.
    pub remove_empty_workspaces: bool,
    /// Run X11 applications through `xwayland-satellite` when it is
    /// installed. Has no effect in the lite edition.
    pub xwayland: bool,
    /// Three- and four-finger touchpad swipes move between columns and
    /// workspaces in a standalone session; other gestures reach clients.
    pub touchpad_gestures: bool,
    /// Action run when the super key is pressed and released on its own
    /// (nothing else typed, clicked or scrolled meanwhile). Empty: none.
    pub super_tap: String,
    /// Action run when super and shift are pressed together and released
    /// with nothing else typed (full edition only; the lite edition reads
    /// and ignores it). Empty: none.
    pub super_shift_tap: String,
    /// App launcher command. Empty: the first installed of fuzzel (in the
    /// theme's colours), wofi, rofi and bemenu.
    pub launcher: String,
    /// Show Veryon's own notifications in the top-left corner (theme and
    /// layout changes, the infinite canvas, configuration errors).
    pub notifications: bool,
    /// Seconds a notification stays before it rises and fades away
    /// (1–60; one with a description stays two seconds longer).
    pub notification_timeout: u32,
}

impl Behavior {
    /// The action of a lone super tap, if one is configured.
    pub fn super_tap_action(&self) -> Option<Action> {
        let text = self.super_tap.trim();
        (!text.is_empty())
            .then(|| Action::parse(text).ok())
            .flatten()
    }

    /// The action of a lone super+shift tap, if one is configured.
    pub fn super_shift_tap_action(&self) -> Option<Action> {
        let text = self.super_shift_tap.trim();
        (!text.is_empty())
            .then(|| Action::parse(text).ok())
            .flatten()
    }
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            remember_geometry: true,
            smart_workspace: false,
            focus_follows_mouse: false,
            cursor_hide_after: 0,
            remove_empty_workspaces: true,
            xwayland: true,
            touchpad_gestures: true,
            super_tap: "launcher".to_string(),
            super_shift_tap: "orb-menu".to_string(),
            launcher: String::new(),
            notifications: true,
            notification_timeout: 4,
        }
    }
}

/// How Veryon's own menu is shown (`[menu]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MenuMode {
    /// A small dot in the top-left corner; clicking it opens the menu.
    #[default]
    Compact,
    /// The menu's bars stay open along the top of the screen.
    Normal,
    /// No menu.
    Off,
}

/// `[menu]`: Veryon's menu (the dot, the dashboard and its bars).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MenuConfig {
    pub mode: MenuMode,
    /// The open bars float up and down a little.
    pub float: bool,
    /// Full edition: in the expanded state the pieces along the top edge
    /// slide away while a window touches them, and come back while the
    /// pointer is at the top edge. In the compact state they are always
    /// hidden that way.
    pub autohide: bool,
    /// Widgets of your own (`[[menu.widgets]]`): a command whose output the
    /// menu shows. The edit mode places them in bars.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub widgets: Vec<CustomWidget>,
    /// `[menu.orb]`: the floating sphere of the full edition. The lite
    /// edition reads and ignores it, so one file serves both.
    pub orb: OrbConfig,
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            mode: MenuMode::Compact,
            float: true,
            autohide: true,
            widgets: Vec::new(),
            orb: OrbConfig::default(),
        }
    }
}

/// How the sphere in the top-left corner looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SphereStyle {
    /// Veryon's mark: a dark glass orb with ribbons of coloured light
    /// inside, like a voice assistant's.
    #[default]
    Siri,
    /// Glass: the colour inside, a bright rim and a soft highlight.
    Pearl,
    /// A flat disc in the accent colour with a soft halo.
    Flat,
    /// A glossy drop flowing through three colours of the theme.
    Liquid,
    /// The shaded ball of earlier versions.
    Classic,
}

/// `[menu.orb]`: the sphere in the top-left corner (full edition), the
/// panels that grow out of it and the second menu it opens when clicked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrbConfig {
    /// Radius of the sphere at rest, in pixels (8–40).
    pub radius: f64,
    /// Its look: `siri` (default), `liquid`, `pearl`, `flat` or `classic`.
    pub style: SphereStyle,
    /// The sphere sways and breathes gently.
    pub sway: bool,
    /// The dashboard's cards: the time, the rings (processor, memory,
    /// battery) and the system with the latest notifications.
    pub clock_card: bool,
    pub meters_card: bool,
    pub system_card: bool,
    /// The second row: the music playing (MPRIS), the month, the weather
    /// (wttr.in, fetched every 30 minutes while the dashboard opens).
    pub media_card: bool,
    pub calendar_card: bool,
    pub weather_card: bool,
    /// The second menu (a click on the sphere, or a super+shift tap):
    /// `[[menu.orb.items]]` with a label and an action.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<OrbItem>,
}

impl Default for OrbConfig {
    fn default() -> Self {
        Self {
            radius: 16.0,
            style: SphereStyle::default(),
            sway: true,
            clock_card: true,
            meters_card: true,
            system_card: true,
            media_card: true,
            calendar_card: true,
            weather_card: true,
            items: Vec::new(),
        }
    }
}

impl OrbConfig {
    fn validate(&self) -> Result<(), String> {
        if !(8.0..=40.0).contains(&self.radius) {
            return Err(format!(
                "menu.orb.radius must be between 8 and 40, got {}",
                self.radius
            ));
        }
        if self.items.len() > 16 {
            return Err("menu.orb.items holds at most 16 entries".to_string());
        }
        for item in &self.items {
            if item.label.trim().is_empty() {
                return Err("menu.orb.items: every entry needs a label".to_string());
            }
            Action::parse(item.action.trim())
                .map_err(|error| format!("menu.orb.items '{}': {error}", item.label))?;
        }
        Ok(())
    }
}

/// `[[menu.orb.items]]`: one entry of the sphere's second menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrbItem {
    pub label: String,
    /// Any action, as in `[bindings]`.
    pub action: String,
}

impl OrbItem {
    /// The entry's action (validated when the configuration was read).
    pub fn parsed_action(&self) -> Option<Action> {
        Action::parse(self.action.trim()).ok()
    }
}

/// `[[menu.widgets]]`: a widget showing the first lines a command prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomWidget {
    /// Title shown above the output; also the widget's name in the layout.
    pub name: String,
    /// Run with `sh -c` while the menu is open.
    pub command: String,
    /// Seconds between runs.
    #[serde(default = "default_widget_every")]
    pub every: u64,
}

fn default_widget_every() -> u64 {
    30
}

/// `[wallpaper]`: the picture Veryon draws behind the windows, and where the
/// wallpaper picker looks for pictures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WallpaperConfig {
    /// The picture (PNG, JPEG or WebP; `~/` is the home directory). Empty:
    /// the plain `appearance.background` colour.
    pub image: String,
    /// Folders the picker lists. Empty: `~/Imagens/Wallpapers`,
    /// `~/Pictures/Wallpapers`, `~/.local/share/wallpapers`,
    /// `/usr/share/backgrounds` and `/usr/share/wallpapers`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// A video played in a loop, without sound, in place of the picture
    /// (decoded by `ffmpeg`, on the GPU when it can). Wins over `shader`.
    pub video: String,
    /// An animated wallpaper drawn on the GPU: `aurora`, `flow`, `waves`,
    /// or the path of a GLSL ES fragment shader. Wins over the picture.
    pub shader: String,
    /// Frames per second for the video and the shader (1–60).
    pub fps: u32,
    /// Hold the video and the shader still while on battery.
    pub pause_on_battery: bool,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            image: String::new(),
            folders: Vec::new(),
            video: String::new(),
            shader: String::new(),
            fps: 30,
            pause_on_battery: true,
        }
    }
}

/// The animated wallpapers built in, for `[wallpaper] shader`.
pub const WALLPAPER_SHADERS: [&str; 3] = ["aurora", "flow", "waves"];

impl WallpaperConfig {
    /// The picture's path with `~/` expanded, if one is set.
    pub fn image_path(&self) -> Option<PathBuf> {
        (!self.image.trim().is_empty()).then(|| expand_home(self.image.trim()))
    }

    /// The video's path with `~/` expanded, if one is set.
    pub fn video_path(&self) -> Option<PathBuf> {
        (!self.video.trim().is_empty()).then(|| expand_home(self.video.trim()))
    }

    /// The shader: a built-in name as it is, a file with `~/` expanded.
    pub fn shader_source(&self) -> Option<String> {
        let shader = self.shader.trim();
        if shader.is_empty() {
            None
        } else if WALLPAPER_SHADERS.contains(&shader) {
            Some(shader.to_string())
        } else {
            Some(expand_home(shader).to_string_lossy().into_owned())
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=60).contains(&self.fps) {
            return Err(format!("wallpaper.fps is 1 to 60, got {}", self.fps));
        }
        Ok(())
    }

    /// The folders the picker lists, with `~/` expanded.
    pub fn folder_paths(&self) -> Vec<PathBuf> {
        if !self.folders.is_empty() {
            return self
                .folders
                .iter()
                .map(|folder| expand_home(folder))
                .collect();
        }
        let mut folders = Vec::new();
        if let Some(pictures) = std::env::var_os("XDG_PICTURES_DIR").filter(|dir| !dir.is_empty()) {
            folders.push(PathBuf::from(pictures).join("Wallpapers"));
        }
        for folder in [
            "~/Imagens/Wallpapers",
            "~/Pictures/Wallpapers",
            "~/.local/share/wallpapers",
            "/usr/share/backgrounds",
            "/usr/share/wallpapers",
        ] {
            let path = expand_home(folder);
            if !folders.contains(&path) {
                folders.push(path);
            }
        }
        folders
    }
}

/// How the volume shows on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum OsdStyle {
    /// A thin bar hanging from the top edge of the screen.
    #[default]
    Compact,
    /// A square with a speaker and a row of segments, low in the middle of
    /// the screen.
    Expanded,
}

/// Which sound server the volume keys talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AudioBackend {
    /// PipeWire (`wpctl`) when installed, PulseAudio (`pactl`) otherwise.
    #[default]
    Auto,
    Pipewire,
    Pulseaudio,
}

/// `[osd]`: the volume shown on screen by the `volume` actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OsdConfig {
    pub style: OsdStyle,
    pub backend: AudioBackend,
    /// Percent per key press (1–25).
    pub step: u32,
    /// Highest volume in percent (100–500). Above 100 the bar turns red.
    pub max: u32,
    /// Seconds the volume stays on screen after the last change (0.3–10).
    pub timeout: f64,
}

impl Default for OsdConfig {
    fn default() -> Self {
        Self {
            style: OsdStyle::Compact,
            backend: AudioBackend::Auto,
            step: 5,
            max: 150,
            timeout: 1.5,
        }
    }
}

impl OsdConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=25).contains(&self.step) {
            return Err(format!("osd.step is 1 to 25 percent, got {}", self.step));
        }
        if !(100..=500).contains(&self.max) {
            return Err(format!("osd.max is 100 to 500 percent, got {}", self.max));
        }
        if !(0.3..=10.0).contains(&self.timeout) {
            return Err(format!(
                "osd.timeout is 0.3 to 10 seconds, got {}",
                self.timeout
            ));
        }
        Ok(())
    }
}

/// Which desktop shell the full edition shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ShellStyle {
    /// The sphere and the pieces hanging from the top edge.
    #[default]
    Veryon,
    /// A menu bar along the top, a dock along the bottom, a control centre
    /// and an app grid, all in translucent glass.
    Glass,
    /// A taskbar along the bottom with a start menu, quick settings and the
    /// clock, over a tint of the wallpaper.
    Fluent,
}

/// Where the Fluent taskbar puts the start button and the apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TaskbarAlign {
    #[default]
    Center,
    Left,
}

/// `[shell]`: the full edition's desktop shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShellConfig {
    pub style: ShellStyle,
    /// Glass: the apps kept in the dock, by desktop file name or name
    /// (`firefox`, `org.kde.dolphin`). Running apps join them.
    pub dock: Vec<String>,
    /// Glass: the dock's icon size in pixels (32–96).
    pub dock_size: u32,
    /// Glass: icons grow under the pointer.
    pub magnify: bool,
    /// Glass: the dock slides away and comes back at the bottom edge.
    pub dock_autohide: bool,
    /// Glass and Fluent: a title bar over each window, with close, minimize
    /// and maximize buttons (on the left in Glass, on the right in Fluent).
    pub titlebars: bool,
    /// Fluent: the start button and the apps in the middle of the taskbar
    /// or at its left end.
    pub taskbar_align: TaskbarAlign,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            style: ShellStyle::Veryon,
            dock: ["firefox", "kitty", "org.kde.dolphin", "veryon-settings"]
                .map(String::from)
                .to_vec(),
            dock_size: 46,
            magnify: true,
            dock_autohide: false,
            titlebars: true,
            taskbar_align: TaskbarAlign::Center,
        }
    }
}

impl ShellConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(32..=96).contains(&self.dock_size) {
            return Err(format!(
                "shell.dock_size is 32 to 96 pixels, got {}",
                self.dock_size
            ));
        }
        Ok(())
    }
}

/// `[desktop]`: widgets on the desktop, between the wallpaper and the
/// windows (full edition).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopConfig {
    /// `[[desktop.widgets]]`, drawn in this order (later ones on top).
    pub widgets: Vec<DesktopWidget>,
}

/// `[night_light]`: warmer colours in the evening, through the screen's
/// gamma table (no GPU work). Standalone sessions only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NightLightConfig {
    /// Follow the schedule below (the `night-light` action overrides it
    /// until `night-light auto`).
    pub enabled: bool,
    /// Colour temperature at night, in kelvin (1500–6500; 6500 is neutral).
    pub temperature: u32,
    /// When it starts and ends, `HH:MM` local time; it may cross midnight.
    pub start: String,
    pub end: String,
}

impl Default for NightLightConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature: 4500,
            start: "20:00".to_string(),
            end: "06:30".to_string(),
        }
    }
}

/// `[output]`: the screen's mode. Standalone sessions only; nested and
/// headless sessions take the size they are given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConfig {
    /// `auto` (the screen's preferred mode), `WIDTHxHEIGHT` (the fastest
    /// refresh at that size) or `WIDTHxHEIGHT@HZ`, e.g. `1920x1080@59.94`.
    pub mode: String,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            mode: "auto".to_string(),
        }
    }
}

impl OutputConfig {
    fn validate(&self) -> Result<(), String> {
        if self.mode.trim() == "auto" || ModeWish::parse(&self.mode).is_some() {
            Ok(())
        } else {
            Err(format!(
                "output.mode is \"auto\", WIDTHxHEIGHT or WIDTHxHEIGHT@HZ, got {:?}",
                self.mode
            ))
        }
    }

    /// The mode asked for; `None` for `auto`.
    pub fn wish(&self) -> Option<ModeWish> {
        ModeWish::parse(&self.mode)
    }
}

/// A mode asked for by size, and by refresh rate when given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeWish {
    pub width: i32,
    pub height: i32,
    /// Millihertz; `None`: the fastest at that size.
    pub refresh_mhz: Option<i32>,
}

impl ModeWish {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (size, refresh) = match text.split_once('@') {
            Some((size, refresh)) => (size, Some(refresh)),
            None => (text, None),
        };
        let (width, height) = size.split_once('x')?;
        let (width, height): (i32, i32) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return None;
        }
        let refresh_mhz = match refresh {
            Some(hz) => {
                let hz: f64 = hz.trim().trim_end_matches("Hz").trim().parse().ok()?;
                if !(1.0..=1000.0).contains(&hz) {
                    return None;
                }
                Some((hz * 1000.0).round() as i32)
            }
            None => None,
        };
        Some(Self {
            width,
            height,
            refresh_mhz,
        })
    }

    /// Which of `modes` (`width`, `height`, refresh in millihertz) it means:
    /// the same size, and the refresh nearest the one asked for (within
    /// 1 Hz) or else the fastest.
    pub fn pick(&self, modes: &[(i32, i32, i32)]) -> Option<usize> {
        let sized = modes
            .iter()
            .enumerate()
            .filter(|(_, (w, h, _))| *w == self.width && *h == self.height);
        match self.refresh_mhz {
            Some(wanted) => sized
                .filter(|(_, (_, _, mhz))| (mhz - wanted).abs() <= 1000)
                .min_by_key(|(_, (_, _, mhz))| (mhz - wanted).abs())
                .map(|(index, _)| index),
            None => sized
                .max_by_key(|(index, (_, _, mhz))| (*mhz, std::cmp::Reverse(*index)))
                .map(|(index, _)| index),
        }
    }
}

/// How a mode is written in `[output] mode`: `1366x768@60` or
/// `1920x1080@59.94`.
pub fn mode_text(width: i32, height: i32, refresh_mhz: i32) -> String {
    let hz = f64::from(refresh_mhz) / 1000.0;
    let hz = format!("{hz:.2}");
    let hz = hz.trim_end_matches('0').trim_end_matches('.');
    format!("{width}x{height}@{hz}")
}

/// `HH:MM` as minutes after midnight.
pub fn parse_clock(text: &str) -> Option<u32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let (hours, minutes): (u32, u32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

impl NightLightConfig {
    fn validate(&self) -> Result<(), String> {
        if !(1500..=6500).contains(&self.temperature) {
            return Err(format!(
                "night_light.temperature must be 1500–6500 kelvin, got {}",
                self.temperature
            ));
        }
        for (key, value) in [("start", &self.start), ("end", &self.end)] {
            if parse_clock(value).is_none() {
                return Err(format!("night_light.{key} must be HH:MM, got {value:?}"));
            }
        }
        Ok(())
    }

    /// Whether `minute` (after midnight) falls in the night.
    pub fn is_night(&self, minute: u32) -> bool {
        let (Some(start), Some(end)) = (parse_clock(&self.start), parse_clock(&self.end)) else {
            return false;
        };
        if start <= end {
            (start..end).contains(&minute)
        } else {
            minute >= start || minute < end
        }
    }
}

/// The white of a light at `kelvin` (1000–6500), as red, green and blue
/// multipliers, 6500 K being plain white. Tanner Helland's fit of the
/// blackbody curve, scaled so 6500 K is exactly (1, 1, 1).
pub fn kelvin_to_rgb(kelvin: f32) -> [f32; 3] {
    fn raw(kelvin: f32) -> [f32; 3] {
        let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
        let red = if t <= 66.0 {
            255.0
        } else {
            329.698_73 * (t - 60.0).powf(-0.133_204_76)
        };
        let green = if t <= 66.0 {
            99.470_8 * t.ln() - 161.119_57
        } else {
            288.122_17 * (t - 60.0).powf(-0.075_514_85)
        };
        let blue = if t >= 66.0 {
            255.0
        } else if t <= 19.0 {
            0.0
        } else {
            138.517_73 * (t - 10.0).ln() - 305.044_8
        };
        [red, green, blue].map(|channel| (channel / 255.0).clamp(0.0, 1.0))
    }
    let white = raw(6500.0);
    let light = raw(kelvin.min(6500.0));
    [0, 1, 2].map(|channel| (light[channel] / white[channel]).clamp(0.0, 1.0))
}

/// What a desktop widget shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WidgetKind {
    /// The time in big digits and the date.
    #[default]
    Clock,
    /// A clock face with hands.
    AnalogClock,
    /// This month, today marked.
    Calendar,
    /// Processor and memory, with their recent history.
    System,
    /// The battery's charge.
    Battery,
    /// The weather where you are (wttr.in).
    Weather,
    /// The music playing (MPRIS), with its buttons.
    Media,
    /// A sticky note with `text`.
    Note,
    /// The output of the command in `text`, run every `every` seconds.
    Command,
}

impl WidgetKind {
    pub const ALL: [WidgetKind; 9] = [
        WidgetKind::Clock,
        WidgetKind::AnalogClock,
        WidgetKind::Calendar,
        WidgetKind::System,
        WidgetKind::Battery,
        WidgetKind::Weather,
        WidgetKind::Media,
        WidgetKind::Note,
        WidgetKind::Command,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WidgetKind::Clock => "clock",
            WidgetKind::AnalogClock => "analog-clock",
            WidgetKind::Calendar => "calendar",
            WidgetKind::System => "system",
            WidgetKind::Battery => "battery",
            WidgetKind::Weather => "weather",
            WidgetKind::Media => "media",
            WidgetKind::Note => "note",
            WidgetKind::Command => "command",
        }
    }
}

/// How a desktop widget's card looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WidgetStyle {
    /// Frosted glass over the wallpaper.
    #[default]
    Glass,
    /// An opaque card in the theme's colours.
    Solid,
    /// No card: the content alone, with a soft shadow under the text.
    None,
}

/// One `[[desktop.widgets]]` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopWidget {
    pub kind: WidgetKind,
    /// The card's left edge from the screen's left (negative: its right
    /// edge from the screen's right).
    pub x: i32,
    /// Its top from the screen's top (negative: its bottom from the bottom).
    pub y: i32,
    pub style: WidgetStyle,
    /// A note's words, or the command a command widget runs.
    pub text: String,
    /// How often a command widget runs its command, in seconds.
    pub every: u32,
    /// How big the card is drawn, 0.5 to 3 (1 is its own size).
    pub scale: f32,
}

impl Default for DesktopWidget {
    fn default() -> Self {
        Self {
            kind: WidgetKind::Clock,
            x: 48,
            y: 64,
            style: WidgetStyle::Glass,
            text: String::new(),
            every: 60,
            scale: 1.0,
        }
    }
}

impl DesktopConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (index, widget) in self.widgets.iter().enumerate() {
            if !(0.5..=3.0).contains(&widget.scale) {
                return Err(format!(
                    "desktop.widgets[{index}].scale is 0.5 to 3, got {}",
                    widget.scale
                ));
            }
            if widget.every == 0 {
                return Err(format!(
                    "desktop.widgets[{index}].every is at least 1 second"
                ));
            }
        }
        Ok(())
    }
}

/// `~/` is the home directory.
fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

/// Fully validated compositor configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub layout: LayoutConfig,
    pub appearance: Appearance,
    /// Material You scheme for borders and exported desktop colours.
    pub theme: ThemeConfig,
    pub motion: MotionConfig,
    pub behavior: Behavior,
    /// Keyboard layout and repeat, pointer and touchpad settings.
    pub input: InputConfig,
    pub menu: MenuConfig,
    pub wallpaper: WallpaperConfig,
    /// The volume on screen and the sound server behind it.
    pub osd: OsdConfig,
    /// The desktop shell of the full edition.
    pub shell: ShellConfig,
    pub desktop: DesktopConfig,
    pub night_light: NightLightConfig,
    /// The screen's mode.
    pub output: OutputConfig,
    pub rules: RuleSet,
    pub bindings: Vec<Binding>,
    /// Commands started once when the compositor comes up.
    pub startup: Vec<String>,
    /// Named layout/motion presets usable with `profile <name>`.
    pub profiles: Profiles,
    /// Actions run when the pointer is pushed into an output corner.
    pub hot_corners: crate::hotcorner::HotCorners,
    /// Files this configuration was read from: the main file first, then
    /// every `include` in load order. Empty when parsed from a string.
    pub sources: Vec<PathBuf>,
    /// Profile applied when the compositor starts.
    pub default_profile: Option<String>,
    /// Named workspaces created at startup on the primary output.
    pub workspaces: Vec<WorkspacePreset>,
}

/// Default chords. Kept in one place so the documentation, the default config
/// and the tests cannot disagree.
const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("super+return", "terminal"),
    ("super+q", "close"),
    ("super+left", "focus left"),
    ("super+right", "focus right"),
    ("super+up", "focus up"),
    ("super+down", "focus down"),
    ("super+shift+left", "move left"),
    ("super+shift+right", "move right"),
    ("super+shift+up", "move up"),
    ("super+shift+down", "move down"),
    ("super+minus", "column-width -10"),
    ("super+equal", "column-width 10"),
    ("super+c", "center-column"),
    ("super+a", "orbit-focus"),
    ("super+shift+a", "orbit-mode"),
    ("super+f", "toggle-fullscreen"),
    ("super+space", "toggle-floating"),
    ("super+shift+l", "layout next"),
    ("super+shift+s", "scratchpad"),
    ("super+1", "workspace 1"),
    ("super+2", "workspace 2"),
    ("super+3", "workspace 3"),
    ("super+4", "workspace 4"),
    ("super+5", "workspace 5"),
    ("super+bracketright", "workspace next"),
    ("super+bracketleft", "workspace prev"),
    ("super+ctrl+left", "workspace left"),
    ("super+ctrl+right", "workspace right"),
    ("super+ctrl+up", "workspace up"),
    ("super+ctrl+down", "workspace down"),
    ("super+ctrl+shift+left", "move-workspace left"),
    ("super+ctrl+shift+right", "move-workspace right"),
    ("super+ctrl+shift+up", "move-workspace up"),
    ("super+ctrl+shift+down", "move-workspace down"),
    ("super+alt+left", "resize width -32"),
    ("super+alt+right", "resize width 32"),
    ("super+alt+up", "resize height -32"),
    ("super+alt+down", "resize height 32"),
    ("super+alt+shift+left", "move-floating left 32"),
    ("super+alt+shift+right", "move-floating right 32"),
    ("super+alt+shift+up", "move-floating up 32"),
    ("super+alt+shift+down", "move-floating down 32"),
    ("super+tab", "task-view"),
    ("super+z", "snap-layouts"),
    ("super+slash", "keys"),
    ("super+v", "clipboard"),
    ("super+shift+w", "desktop-edit"),
    ("super+n", "quiet toggle"),
    ("super+shift+g", "group"),
    ("super+shift+n", "group next"),
    ("super+shift+p", "pip"),
    ("super+ctrl+alt+left", "snap left"),
    ("super+ctrl+alt+right", "snap right"),
    ("super+ctrl+alt+up", "snap top"),
    ("super+ctrl+alt+down", "snap bottom"),
    ("super+comma", "output left"),
    ("super+period", "output right"),
    ("super+shift+comma", "move-output left"),
    ("super+shift+period", "move-output right"),
    ("super+ctrl+comma", "workspace-output left"),
    ("super+ctrl+period", "workspace-output right"),
    ("super+p", "profile next"),
    ("alt+tab", "focus-cycle next"),
    ("alt+shift+tab", "focus-cycle prev"),
    ("super+shift+1", "move-to-workspace 1"),
    ("super+shift+2", "move-to-workspace 2"),
    ("super+shift+3", "move-to-workspace 3"),
    ("super+shift+4", "move-to-workspace 4"),
    ("super+shift+5", "move-to-workspace 5"),
    ("super+shift+c", "center-floating"),
    ("super+shift+equal", "zoom in"),
    ("super+shift+minus", "zoom out"),
    ("super+0", "zoom reset"),
    ("super+ctrl+minus", "gaps -4"),
    ("super+ctrl+equal", "gaps 4"),
    ("super+alt+minus", "opacity -10"),
    ("super+alt+equal", "opacity 10"),
    ("super+t", "theme toggle"),
    ("super+shift+t", "theme next"),
    ("super+ctrl+t", "theme variant next"),
    ("super+alt+t", "theme design next"),
    // Window arrangement: the infinite canvas, or one of the automatic
    // layouts (`super+alt+0` is the pointer-driven tree, the default).
    ("super+s", "spawn veryon-settings"),
    ("super+alt+i", "infinite"),
    ("super+alt+1", "layout spiral"),
    ("super+alt+2", "layout dwindle"),
    ("super+alt+3", "layout master-stack"),
    ("super+alt+4", "layout center-tile"),
    ("super+alt+5", "layout grid"),
    ("super+alt+6", "layout deck"),
    ("super+alt+7", "layout monocle"),
    ("super+alt+8", "layout scroll"),
    ("super+alt+9", "layout orbit"),
    ("super+alt+0", "layout tree"),
    ("super+m", "maximize"),
    // The wallpaper picker opens only with this shortcut.
    ("super+w", "wallpaper-picker"),
    // Media keys: the volume of the default output, shown on screen.
    ("xf86audioraisevolume", "volume up"),
    ("xf86audiolowervolume", "volume down"),
    ("xf86audiomute", "volume mute"),
    // The menu: compact (only the dot or sphere) or expanded.
    ("super+shift+m", "menu"),
    ("super+o", "pin"),
    ("super+wheel_up", "zoom in"),
    ("super+wheel_down", "zoom out"),
    ("super+ctrl+wheel_down", "workspace next"),
    ("super+ctrl+wheel_up", "workspace prev"),
    ("super+r", "reload"),
    ("super+shift+e", "quit"),
];

impl Default for Config {
    fn default() -> Self {
        let mut config = Self {
            layout: LayoutConfig::default(),
            appearance: Appearance::default(),
            theme: ThemeConfig::default(),
            motion: MotionConfig::default(),
            behavior: Behavior::default(),
            input: InputConfig::default(),
            menu: MenuConfig::default(),
            wallpaper: WallpaperConfig::default(),
            osd: OsdConfig::default(),
            shell: ShellConfig::default(),
            desktop: DesktopConfig::default(),
            night_light: NightLightConfig::default(),
            output: OutputConfig::default(),
            rules: RuleSet::default(),
            bindings: Vec::new(),
            startup: Vec::new(),
            profiles: Profiles::default(),
            default_profile: None,
            workspaces: Vec::new(),
            hot_corners: Default::default(),
            sources: Vec::new(),
        };
        for (chord, action) in DEFAULT_BINDINGS {
            let binding = Binding::parse(
                chord,
                Action::parse(action).expect("default binding has a valid action"),
            )
            .expect("default binding has a valid chord");
            config.bindings.push(binding);
        }
        config
    }
}

impl Config {
    /// Parse and validate TOML text.
    ///
    /// A missing table means "use the default"; an explicitly present table is
    /// validated strictly. If `[bindings]` is present it replaces the default
    /// bindings as a whole.
    pub fn from_toml_str(text: &str) -> Result<Config, ConfigError> {
        let raw: RawConfig = toml::from_str(text)?;
        if raw.include.is_some() || raw.include_optional.is_some() {
            return Err(ConfigError::Invalid(
                "`include` works only in a configuration file, where paths have a base directory"
                    .to_string(),
            ));
        }
        Config::from_raw(raw)
    }

    fn from_raw(raw: RawConfig) -> Result<Config, ConfigError> {
        let layout = raw.layout.unwrap_or_default();
        layout.validate().map_err(ConfigError::Invalid)?;

        let appearance = raw.appearance.unwrap_or_default();
        if parse_hex_color(&appearance.background).is_none() {
            return Err(ConfigError::InvalidColor(appearance.background));
        }

        let theme = raw.theme.unwrap_or_default();
        theme.validate().map_err(ConfigError::Invalid)?;

        let motion = raw.motion.unwrap_or_default();
        motion.validate().map_err(ConfigError::Invalid)?;

        let rules = RuleSet::new(raw.rules.unwrap_or_default()).map_err(ConfigError::Invalid)?;

        let mut bindings = Vec::new();
        let mut seen: BTreeMap<(bool, bool, bool, bool, String), ()> = BTreeMap::new();
        match raw.bindings {
            Some(table) => {
                for (chord, action) in table {
                    let parsed = Action::parse(&action)?;
                    let binding = Binding::parse(&chord, parsed)?;
                    let key = (
                        binding.modifiers.ctrl,
                        binding.modifiers.alt,
                        binding.modifiers.shift,
                        binding.modifiers.logo,
                        binding.key.clone(),
                    );
                    if seen.insert(key, ()).is_some() {
                        return Err(ConfigError::DuplicateBinding(chord));
                    }
                    bindings.push(binding);
                }
            }
            None => bindings = Config::default().bindings,
        }

        let workspaces = raw.workspaces.unwrap_or_default();
        if workspaces.len() > 32 {
            return Err(ConfigError::Invalid(
                "at most 32 workspaces can be predefined".to_string(),
            ));
        }
        let mut workspace_names = BTreeSet::new();
        for preset in &workspaces {
            preset.validate().map_err(ConfigError::Invalid)?;
            if !workspace_names.insert(preset.name.clone()) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate workspace name '{}'",
                    preset.name
                )));
            }
        }

        let profiles =
            Profiles::new(raw.profiles.unwrap_or_default()).map_err(ConfigError::Invalid)?;
        let default_profile = raw.default_profile;
        if let Some(name) = &default_profile {
            if profiles.get(name).is_none() {
                return Err(ConfigError::Invalid(format!(
                    "default_profile '{name}' is not defined in [[profiles]]"
                )));
            }
        }

        let behavior = raw.behavior.unwrap_or_default();
        if behavior.cursor_hide_after > 3600 {
            return Err(ConfigError::Invalid(format!(
                "behavior.cursor_hide_after is in seconds, at most 3600, got {}",
                behavior.cursor_hide_after
            )));
        }
        if !behavior.super_tap.trim().is_empty() {
            Action::parse(behavior.super_tap.trim())
                .map_err(|error| ConfigError::Invalid(format!("behavior.super_tap: {error}")))?;
        }
        if !behavior.super_shift_tap.trim().is_empty() {
            Action::parse(behavior.super_shift_tap.trim()).map_err(|error| {
                ConfigError::Invalid(format!("behavior.super_shift_tap: {error}"))
            })?;
        }
        let menu = raw.menu.unwrap_or_default();
        menu.orb.validate().map_err(ConfigError::Invalid)?;
        let hot_corners = raw.hot_corners.unwrap_or_default().validate()?;
        let input = raw.input.unwrap_or_default();
        input.validate().map_err(ConfigError::Invalid)?;
        let osd = raw.osd.unwrap_or_default();
        osd.validate().map_err(ConfigError::Invalid)?;
        let shell = raw.shell.unwrap_or_default();
        shell.validate().map_err(ConfigError::Invalid)?;
        let wallpaper = raw.wallpaper.unwrap_or_default();
        wallpaper.validate().map_err(ConfigError::Invalid)?;
        let desktop = raw.desktop.unwrap_or_default();
        desktop.validate().map_err(ConfigError::Invalid)?;
        let night_light = raw.night_light.unwrap_or_default();
        night_light.validate().map_err(ConfigError::Invalid)?;
        let output = raw.output.unwrap_or_default();
        output.validate().map_err(ConfigError::Invalid)?;

        Ok(Config {
            layout,
            appearance,
            theme,
            motion,
            behavior,
            input,
            menu,
            wallpaper,
            osd,
            shell,
            desktop,
            night_light,
            output,
            rules,
            bindings,
            startup: raw.startup.unwrap_or_default(),
            profiles,
            default_profile,
            workspaces,
            hot_corners,
            sources: Vec::new(),
        })
    }

    /// Load a configuration file and everything it includes.
    ///
    /// `include = ["keys.toml"]` and `include_optional = ["local.toml"]` name
    /// files relative to the including file (`~/` is the home directory).
    /// Included files are read first, in order, and the including file is
    /// merged on top: tables merge key by key (later wins), arrays of tables
    /// such as `[[rules]]` are appended. A missing optional file is skipped.
    pub fn load(path: &std::path::Path) -> Result<Config, ConfigError> {
        let mut sources = Vec::new();
        let table = load_table(path, &mut Vec::new(), &mut sources)?;
        let raw: RawConfig = table.try_into()?;
        let mut config = Config::from_raw(raw)?;
        config.sources = sources;
        Ok(config)
    }

    /// Load the configuration, falling back to defaults when the file is absent.
    /// Other errors (syntax, invalid values, permissions) are reported: silently
    /// ignoring a broken configuration is a security and UX hazard.
    pub fn load_or_default(path: &std::path::Path) -> Result<Config, ConfigError> {
        match Config::load(path) {
            Ok(config) => Ok(config),
            Err(ConfigError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(Config::default())
            }
            Err(error) => Err(error),
        }
    }

    /// Parse TOML text, keeping every part that is valid.
    ///
    /// A key or table that fails validation is left out, so its default
    /// applies, and is named in the returned warnings; its neighbours stay.
    /// Only a syntax error fails the whole text.
    pub fn from_toml_str_tolerant(text: &str) -> Result<(Config, Vec<ConfigWarning>), ConfigError> {
        let table: toml::Table = toml::from_str(text)?;
        if table.contains_key("include") || table.contains_key("include_optional") {
            return Err(ConfigError::Invalid(
                "`include` works only in a configuration file, where paths have a base directory"
                    .to_string(),
            ));
        }
        Ok(Config::from_table_tolerant(table))
    }

    /// [`Config::load`] that keeps every valid part of the files, as
    /// [`Config::from_toml_str_tolerant`] does. Unreadable files, syntax
    /// errors and broken includes still fail.
    pub fn load_tolerant(
        path: &std::path::Path,
    ) -> Result<(Config, Vec<ConfigWarning>), ConfigError> {
        let mut sources = Vec::new();
        let table = load_table(path, &mut Vec::new(), &mut sources)?;
        let (mut config, warnings) = Config::from_table_tolerant(table);
        config.sources = sources;
        Ok((config, warnings))
    }

    /// [`Config::load_tolerant`], with the defaults when the file is absent.
    pub fn load_or_default_tolerant(
        path: &std::path::Path,
    ) -> Result<(Config, Vec<ConfigWarning>), ConfigError> {
        match Config::load_tolerant(path) {
            Ok(loaded) => Ok(loaded),
            Err(ConfigError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok((Config::default(), Vec::new()))
            }
            Err(error) => Err(error),
        }
    }

    fn from_table_tolerant(table: toml::Table) -> (Config, Vec<ConfigWarning>) {
        if let Ok(config) = build_from_table(&table) {
            return (config, Vec::new());
        }
        // Sections that others refer to come first: `default_profile` needs
        // `profiles`. Unknown sections come last and are reported.
        let mut keys: Vec<String> = TOLERANT_ORDER
            .iter()
            .filter(|key| table.contains_key(**key))
            .map(|key| key.to_string())
            .collect();
        let mut rest: Vec<String> = table
            .keys()
            .filter(|key| !TOLERANT_ORDER.contains(&key.as_str()))
            .cloned()
            .collect();
        rest.sort();
        keys.extend(rest);

        let mut table = table;
        let mut accepted = toml::Table::new();
        let mut warnings = Vec::new();
        for key in keys {
            let value = table.remove(&key).expect("key listed from the table");
            keep_valid(&mut accepted, &mut vec![key], value, &mut warnings);
        }
        let config = build_from_table(&accepted).unwrap_or_else(|error| {
            // Every part was checked on its own; this only guards against a
            // rule spanning parts that no single part breaks.
            warnings.push(ConfigWarning {
                key: String::new(),
                message: short_message(&error),
            });
            Config::default()
        });
        (config, warnings)
    }

    /// `$XDG_CONFIG_HOME/veryon/veryon.toml`, or the home-directory equivalent.
    pub fn default_path() -> PathBuf {
        if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
            return PathBuf::from(dir).join("veryon").join("veryon.toml");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            return PathBuf::from(home)
                .join(".config")
                .join("veryon")
                .join("veryon.toml");
        }
        PathBuf::from("veryon.toml")
    }

    /// Render the configuration back to TOML, used to seed a user config file.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        let mut bindings = BTreeMap::new();
        for binding in &self.bindings {
            bindings.insert(binding.chord(), binding.action.to_string());
        }

        #[derive(Serialize)]
        struct Serializable<'a> {
            layout: &'a LayoutConfig,
            appearance: &'a Appearance,
            theme: &'a ThemeConfig,
            motion: &'a MotionConfig,
            behavior: &'a Behavior,
            input: &'a InputConfig,
            menu: &'a MenuConfig,
            wallpaper: &'a WallpaperConfig,
            osd: &'a OsdConfig,
            shell: &'a ShellConfig,
            desktop: &'a DesktopConfig,
            night_light: &'a NightLightConfig,
            output: &'a OutputConfig,
            default_profile: &'a Option<String>,
            rules: &'a [WindowRule],
            bindings: BTreeMap<String, String>,
            startup: &'a Vec<String>,
            profiles: &'a [Profile],
            workspaces: &'a [WorkspacePreset],
        }

        let serializable = Serializable {
            layout: &self.layout,
            appearance: &self.appearance,
            theme: &self.theme,
            motion: &self.motion,
            behavior: &self.behavior,
            input: &self.input,
            menu: &self.menu,
            wallpaper: &self.wallpaper,
            osd: &self.osd,
            shell: &self.shell,
            desktop: &self.desktop,
            night_light: &self.night_light,
            output: &self.output,
            default_profile: &self.default_profile,
            rules: self.rules.rules(),
            bindings,
            startup: &self.startup,
            profiles: self.profiles.as_slice(),
            workspaces: &self.workspaces,
        };
        Ok(toml::to_string_pretty(&serializable)?)
    }

    /// Find the action bound to an exact modifier/key combination.
    pub fn lookup(&self, modifiers: Modifiers, key: &str) -> Option<&Action> {
        self.bindings
            .iter()
            .find(|binding| {
                binding.key == key
                    && binding.modifiers.ctrl == modifiers.ctrl
                    && binding.modifiers.alt == modifiers.alt
                    && binding.modifiers.shift == modifiers.shift
                    && binding.modifiers.logo == modifiers.logo
            })
            .map(|binding| &binding.action)
    }
}

/// Raw, not yet validated configuration.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    layout: Option<LayoutConfig>,
    appearance: Option<Appearance>,
    theme: Option<ThemeConfig>,
    motion: Option<MotionConfig>,
    behavior: Option<Behavior>,
    input: Option<InputConfig>,
    menu: Option<MenuConfig>,
    wallpaper: Option<WallpaperConfig>,
    osd: Option<OsdConfig>,
    shell: Option<ShellConfig>,
    desktop: Option<DesktopConfig>,
    night_light: Option<NightLightConfig>,
    output: Option<OutputConfig>,
    rules: Option<Vec<WindowRule>>,
    bindings: Option<BTreeMap<String, String>>,
    startup: Option<Vec<String>>,
    profiles: Option<Vec<Profile>>,
    default_profile: Option<String>,
    workspaces: Option<Vec<WorkspacePreset>>,
    hot_corners: Option<crate::hotcorner::RawHotCorners>,
    /// Files merged under this one; resolved by [`Config::load`].
    include: Option<Vec<String>>,
    include_optional: Option<Vec<String>>,
}

/// A part of the configuration that was left out because it is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    /// Where it is: `shell.dock_size`, `bindings.super+x`, `rules[2]`.
    /// Empty when no single part could be blamed.
    pub key: String,
    /// Why it was left out.
    pub message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.key, self.message)
        }
    }
}

/// The order [`Config::from_toml_str_tolerant`] accepts sections in.
const TOLERANT_ORDER: &[&str] = &[
    "layout",
    "appearance",
    "theme",
    "motion",
    "behavior",
    "input",
    "menu",
    "wallpaper",
    "osd",
    "shell",
    "desktop",
    "night_light",
    "output",
    "rules",
    "bindings",
    "startup",
    "profiles",
    "default_profile",
    "workspaces",
    "hot_corners",
];

/// An error as one line, without the "invalid configuration" prefix and
/// the TOML library's trailing "in `key`" (the warning names the key).
fn short_message(error: &ConfigError) -> String {
    let text = error.to_string();
    let text = text
        .strip_prefix("invalid configuration: ")
        .unwrap_or(&text);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn build_from_table(table: &toml::Table) -> Result<Config, ConfigError> {
    let raw: RawConfig = toml::Value::Table(table.clone()).try_into()?;
    Config::from_raw(raw)
}

/// The value at `path` (a chain of table keys) inside `root`.
fn value_at<'a>(root: &'a mut toml::Table, path: &[String]) -> Option<&'a mut toml::Value> {
    let (first, rest) = path.split_first()?;
    let mut value = root.get_mut(first)?;
    for key in rest {
        value = value.as_table_mut()?.get_mut(key)?;
    }
    Some(value)
}

/// Set `value` at `path`, creating no tables: the parent must exist.
fn set_at(root: &mut toml::Table, path: &[String], value: toml::Value) {
    let (last, parent) = path.split_last().expect("a path names a key");
    let table = if parent.is_empty() {
        root
    } else {
        match value_at(root, parent).and_then(toml::Value::as_table_mut) {
            Some(table) => table,
            None => return,
        }
    };
    table.insert(last.clone(), value);
}

fn remove_at(root: &mut toml::Table, path: &[String]) {
    let (last, parent) = path.split_last().expect("a path names a key");
    if parent.is_empty() {
        root.remove(last);
    } else if let Some(table) = value_at(root, parent).and_then(toml::Value::as_table_mut) {
        table.remove(last);
    }
}

/// Would the configuration build with `value` at `path`?
fn builds_with(
    root: &toml::Table,
    path: &[String],
    value: &toml::Value,
) -> Result<(), ConfigError> {
    let mut candidate = root.clone();
    set_at(&mut candidate, path, value.clone());
    build_from_table(&candidate).map(|_| ())
}

/// Put as much of `value` at `path` in `root` as keeps the configuration
/// valid. A table that fails is tried key by key, an array item by item;
/// whatever still fails is left out and named in `warnings`.
fn keep_valid(
    root: &mut toml::Table,
    path: &mut Vec<String>,
    value: toml::Value,
    warnings: &mut Vec<ConfigWarning>,
) {
    let error = match builds_with(root, path, &value) {
        Ok(()) => {
            set_at(root, path, value);
            return;
        }
        Err(error) => error,
    };
    let name = path.join(".");
    match value {
        toml::Value::Table(table) if !table.is_empty() => {
            let empty = toml::Value::Table(toml::Table::new());
            if builds_with(root, path, &empty).is_err() {
                warnings.push(ConfigWarning {
                    key: name,
                    message: short_message(&error),
                });
                return;
            }
            set_at(root, path, empty);
            for (key, inner) in table {
                path.push(key);
                keep_valid(root, path, inner, warnings);
                path.pop();
            }
        }
        toml::Value::Array(items) if !items.is_empty() => {
            let mut kept = Vec::new();
            for (index, item) in items.into_iter().enumerate() {
                let mut candidate = kept.clone();
                candidate.push(item);
                let candidate = toml::Value::Array(candidate);
                match builds_with(root, path, &candidate) {
                    Ok(()) => {
                        let toml::Value::Array(items) = candidate else {
                            unreachable!()
                        };
                        kept = items;
                    }
                    Err(error) => warnings.push(ConfigWarning {
                        key: format!("{name}[{index}]"),
                        message: short_message(&error),
                    }),
                }
            }
            if kept.is_empty() {
                remove_at(root, path);
            } else {
                set_at(root, path, toml::Value::Array(kept));
            }
        }
        _ => warnings.push(ConfigWarning {
            key: name,
            message: short_message(&error),
        }),
    }
}

/// How deep `include` may nest before it is treated as a mistake.
const MAX_INCLUDE_DEPTH: usize = 8;

/// Read `path` and the files it includes into one merged TOML table.
/// `stack` holds the files being read, to report include cycles; every file
/// read is appended to `sources` so callers can watch them all.
fn load_table(
    path: &std::path::Path,
    stack: &mut Vec<PathBuf>,
    sources: &mut Vec<PathBuf>,
) -> Result<toml::Table, ConfigError> {
    if stack.len() > MAX_INCLUDE_DEPTH {
        return Err(ConfigError::Invalid(format!(
            "includes nest deeper than {MAX_INCLUDE_DEPTH} files at {}",
            path.display()
        )));
    }
    let identity = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if stack.contains(&identity) {
        return Err(ConfigError::Invalid(format!(
            "{} includes itself",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut table: toml::Table = toml::from_str(&text).map_err(|error| ConfigError::InFile {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    sources.push(path.to_path_buf());

    let base = path.parent().unwrap_or(std::path::Path::new("."));
    let mut merged = toml::Table::new();
    stack.push(identity);
    for (key, optional) in [("include", false), ("include_optional", true)] {
        let Some(value) = table.remove(key) else {
            continue;
        };
        let entries: Vec<String> = value.try_into().map_err(|_| {
            ConfigError::Invalid(format!(
                "`{key}` in {} must be a list of file names",
                path.display()
            ))
        })?;
        for entry in entries {
            let included = resolve_include(base, &entry);
            match load_table(&included, stack, sources) {
                Ok(table) => merge_tables(&mut merged, table),
                Err(ConfigError::Io { source, .. })
                    if optional && source.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    stack.pop();
                    return Err(error);
                }
            }
        }
    }
    stack.pop();
    merge_tables(&mut merged, table);
    Ok(merged)
}

/// An include path: `~/` is the home directory, relative paths start at the
/// including file's directory.
fn resolve_include(base: &std::path::Path, entry: &str) -> PathBuf {
    if let Some(rest) = entry.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
            return PathBuf::from(home).join(rest);
        }
    }
    base.join(entry)
}

/// Merge `top` into `base`: tables merge recursively, arrays of tables (such
/// as `[[rules]]`) are appended, anything else in `top` replaces `base`.
fn merge_tables(base: &mut toml::Table, top: toml::Table) {
    for (key, value) in top {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(existing)), toml::Value::Table(table)) => {
                merge_tables(existing, table);
            }
            (Some(toml::Value::Array(existing)), toml::Value::Array(array))
                if array.iter().all(toml::Value::is_table)
                    && existing.iter().all(toml::Value::is_table) =>
            {
                existing.extend(array);
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Configuration failures.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read configuration at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid configuration: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid configuration in {path}: {message}")]
    InFile { path: PathBuf, message: String },
    #[error("invalid configuration: {0}")]
    Invalid(String),
    #[error("invalid colour '{0}' (expected #rgb, #rrggbb or #rrggbbaa)")]
    InvalidColor(String),
    #[error("unknown modifier '{modifier}' in chord '{chord}'")]
    UnknownModifier { chord: String, modifier: String },
    #[error("duplicate keybinding for '{0}'")]
    DuplicateBinding(String),
    #[error(transparent)]
    Action(#[from] ActionParseError),
    #[error("could not serialize configuration: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// Parse `#rgb`, `#rrggbb` or `#rrggbbaa` into RGBA floats.
pub fn parse_hex_color(input: &str) -> Option<[f32; 4]> {
    let hex = input.trim().trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }

    let (r, g, b, a) = match hex.len() {
        3 => {
            let expand = |c: u8| c * 17;
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            (expand(r), expand(g), expand(b), 255)
        }
        6 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
            255,
        ),
        8 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
            u8::from_str_radix(&hex[6..8], 16).ok()?,
        ),
        _ => return None,
    };

    Some([
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_have_bindings() {
        let config = Config::default();
        config.layout.validate().expect("default layout is valid");
        assert!(config.bindings.len() >= 10);
        assert!(config
            .bindings
            .iter()
            .any(|binding| binding.key == "return" && binding.modifiers.logo));
    }

    #[test]
    fn empty_document_yields_defaults() {
        let config = Config::from_toml_str("").expect("empty config is valid");
        assert_eq!(config.bindings.len(), Config::default().bindings.len());
        assert_eq!(config.layout.gap, 8);
    }

    #[test]
    fn the_shell_section_parses_validates_and_round_trips() {
        assert_eq!(Config::default().shell.style, ShellStyle::Veryon);
        let config = Config::from_toml_str(
            "[shell]\nstyle = \"glass\"\ndock = [\"kitty\"]\ndock_size = 64\n",
        )
        .expect("valid shell section");
        assert_eq!(config.shell.style, ShellStyle::Glass);
        assert_eq!(config.shell.dock, vec!["kitty".to_string()]);
        let reparsed = Config::from_toml_str(&config.to_toml_string().expect("serializes"))
            .expect("round trip");
        assert_eq!(reparsed.shell, config.shell);
        assert!(Config::from_toml_str("[shell]\ndock_size = 10\n").is_err());
        assert!(Config::from_toml_str("[shell]\nstyle = \"aqua\"\n").is_err());
        let fluent =
            Config::from_toml_str("[shell]\nstyle = \"fluent\"\ntaskbar_align = \"left\"\n")
                .expect("fluent parses");
        assert_eq!(fluent.shell.style, ShellStyle::Fluent);
        assert_eq!(fluent.shell.taskbar_align, TaskbarAlign::Left);
    }

    #[test]
    fn the_osd_section_parses_validates_and_round_trips() {
        assert_eq!(Config::default().osd, OsdConfig::default());
        let config = Config::from_toml_str(
            "[osd]\nstyle = \"expanded\"\nbackend = \"pulseaudio\"\nstep = 10\nmax = 120\n",
        )
        .expect("valid osd section");
        assert_eq!(config.osd.style, OsdStyle::Expanded);
        assert_eq!(config.osd.backend, AudioBackend::Pulseaudio);
        assert_eq!((config.osd.step, config.osd.max), (10, 120));
        let reparsed = Config::from_toml_str(&config.to_toml_string().expect("serializes"))
            .expect("round trip");
        assert_eq!(reparsed.osd, config.osd);
        for bad in [
            "step = 0",
            "step = 30",
            "max = 99",
            "max = 501",
            "timeout = 0.1",
        ] {
            assert!(
                Config::from_toml_str(&format!("[osd]\n{bad}\n")).is_err(),
                "should reject {bad}"
            );
        }
        let volume = Config::default()
            .lookup(Modifiers::default(), "xf86audioraisevolume")
            .cloned();
        assert_eq!(
            volume,
            Some(Action::Volume {
                op: crate::action::VolumeOp::Up
            })
        );
    }

    #[test]
    fn the_wallpaper_section_parses_and_round_trips() {
        assert_eq!(Config::default().wallpaper.image_path(), None);
        assert!(!Config::default().wallpaper.folder_paths().is_empty());
        let config = Config::from_toml_str(
            "[wallpaper]\nimage = \"/usr/share/wallpapers/Next/a.png\"\nfolders = [\"/srv/walls\"]\n",
        )
        .expect("valid wallpaper section");
        assert_eq!(
            config.wallpaper.image_path(),
            Some(PathBuf::from("/usr/share/wallpapers/Next/a.png"))
        );
        assert_eq!(
            config.wallpaper.folder_paths(),
            vec![PathBuf::from("/srv/walls")]
        );
        let reparsed = Config::from_toml_str(&config.to_toml_string().expect("serializes"))
            .expect("round trip");
        assert_eq!(reparsed.wallpaper, config.wallpaper);
        assert!(Config::from_toml_str("[wallpaper]\nfit = \"cover\"\n").is_err());
    }

    #[test]
    fn the_orb_section_and_the_super_shift_tap_parse() {
        let config = Config::default();
        assert_eq!(config.menu.orb.radius, 16.0);
        assert!(config.menu.orb.sway);
        assert!(config.menu.orb.items.is_empty());
        assert_eq!(
            config.behavior.super_shift_tap_action(),
            Some(Action::OrbMenu)
        );
        let custom = Config::from_toml_str(
            "[menu.orb]\nradius = 22\nsway = false\n\n[[menu.orb.items]]\nlabel = \"Terminal\"\naction = \"terminal\"\n",
        )
        .expect("valid orb section");
        assert_eq!(custom.menu.orb.radius, 22.0);
        assert!(!custom.menu.orb.sway);
        assert_eq!(
            custom.menu.orb.items[0].parsed_action(),
            Some(Action::Terminal)
        );
        let reparsed = Config::from_toml_str(&custom.to_toml_string().expect("serializes"))
            .expect("round trip");
        assert_eq!(reparsed.menu.orb, custom.menu.orb);
        assert!(Config::from_toml_str("[menu.orb]\nradius = 90\n").is_err());
        assert!(Config::from_toml_str(
            "[[menu.orb.items]]\nlabel = \"X\"\naction = \"fly away\"\n"
        )
        .is_err());
        assert!(Config::from_toml_str("[behavior]\nsuper_shift_tap = \"nope nope\"\n").is_err());
        let off = Config::from_toml_str("[behavior]\nsuper_shift_tap = \"\"\n").expect("empty");
        assert_eq!(off.behavior.super_shift_tap_action(), None);
    }

    #[test]
    fn the_menu_section_parses_with_defaults() {
        assert_eq!(Config::default().menu.mode, MenuMode::Compact);
        let config = Config::from_toml_str("[menu]\nmode = \"normal\"\nfloat = false\n")
            .expect("valid menu section");
        assert_eq!(config.menu.mode, MenuMode::Normal);
        assert!(!config.menu.float);
        let reparsed = Config::from_toml_str(&config.to_toml_string().expect("serializes"))
            .expect("round trips");
        assert_eq!(reparsed.menu, config.menu);
        assert!(Config::from_toml_str("[menu]\nmode = \"huge\"\n").is_err());
        let custom = Config::from_toml_str(
            "[[menu.widgets]]\nname = \"Clima\"\ncommand = \"curl -s wttr.in?format=3\"\n",
        )
        .expect("custom widget");
        assert_eq!(custom.menu.widgets[0].name, "Clima");
        assert_eq!(custom.menu.widgets[0].every, 30);
        let reparsed = Config::from_toml_str(&custom.to_toml_string().expect("serializes"))
            .expect("round trip");
        assert_eq!(reparsed.menu, custom.menu);
    }

    #[test]
    fn parses_and_round_trips_the_input_section() {
        let config = Config::from_toml_str(
            r#"
            [input]
            keyboard_layout = "br"
            keyboard_variant = "abnt2"
            keyboard_options = "caps:escape"
            repeat_rate = 40
            natural_scroll = true
            pointer_speed = -0.25
            "#,
        )
        .expect("valid input section");
        assert_eq!(config.input.keyboard_layout, "br");
        assert_eq!(config.input.keyboard_variant, "abnt2");
        assert_eq!(config.input.repeat_rate, 40);
        assert_eq!(config.input.repeat_delay, 200, "unset keys keep defaults");
        assert!(config.input.natural_scroll);
        assert!(config.input.tap_to_click);

        let text = config.to_toml_string().expect("serializable");
        let reparsed = Config::from_toml_str(&text).expect("printed config parses");
        assert_eq!(reparsed.input, config.input);

        assert!(Config::from_toml_str("[input]\npointer_speed = 2.0\n").is_err());
        assert!(Config::from_toml_str("[input]\nlayout = \"br\"\n").is_err());
        assert_eq!(
            Config::from_toml_str("").expect("empty").input,
            InputConfig::default()
        );
    }

    #[test]
    fn parses_layout_and_appearance() {
        let config = Config::from_toml_str(
            r##"
            [layout]
            gap = 4
            outer_margin = 0
            default_column_ratio = 0.6

            [appearance]
            background = "#1a1a22"
            "##,
        )
        .expect("valid config");

        assert_eq!(config.layout.gap, 4);
        assert_eq!(config.layout.outer_margin, 0);
        assert_eq!(config.layout.default_column_ratio, 0.6);
        let rgba = config.appearance.background_rgba();
        assert!((rgba[0] - 0.101_960_78).abs() < 1e-6);
        assert_eq!(rgba[3], 1.0);
    }

    #[test]
    fn focus_follows_mouse_is_off_by_default_and_can_be_enabled() {
        assert_eq!(
            Config::default().behavior.super_tap_action(),
            Some(Action::Launcher),
            "a super tap opens the launcher by default"
        );
        let off = Config::from_toml_str("[behavior]\nsuper_tap = \"\"\n").expect("empty");
        assert_eq!(off.behavior.super_tap_action(), None);
        let error = Config::from_toml_str("[behavior]\nsuper_tap = \"fly away\"\n")
            .expect_err("unknown action");
        assert!(error.to_string().contains("super_tap"), "{error}");
        assert!(!Config::default().behavior.focus_follows_mouse);
        let config = Config::from_toml_str("[behavior]\nfocus_follows_mouse = true\n")
            .expect("valid configuration");
        assert!(config.behavior.focus_follows_mouse);
    }

    #[test]
    fn absurd_gaps_and_margins_are_rejected() {
        // Such values overflowed the i32 geometry math (a panic in debug
        // builds, wrapped garbage rectangles in release builds).
        for text in [
            "[layout]\ngap = 2000000000\n",
            "[layout]\nouter_margin = 2000000000\n",
        ] {
            assert!(Config::from_toml_str(text).is_err(), "{text}");
        }
        Config::from_toml_str("[layout]\ngap = 64\nouter_margin = 64\n")
            .expect("ordinary values stay valid");
    }

    #[test]
    fn bindings_replace_defaults_when_present() {
        let config = Config::from_toml_str(
            r#"
            [bindings]
            "super+t" = "spawn foot"
            "super+shift+q" = "quit"
            "#,
        )
        .expect("valid config");

        assert_eq!(config.bindings.len(), 2);
        assert_eq!(
            config.lookup(
                Modifiers {
                    logo: true,
                    ..Default::default()
                },
                "t"
            ),
            Some(&Action::Spawn {
                command: "foot".into()
            })
        );
        assert_eq!(
            config.lookup(
                Modifiers {
                    logo: true,
                    shift: true,
                    ..Default::default()
                },
                "q"
            ),
            Some(&Action::Quit)
        );
        assert_eq!(
            config.lookup(
                Modifiers {
                    logo: true,
                    ..Default::default()
                },
                "q"
            ),
            None
        );
    }

    #[test]
    fn rejects_unknown_keys_and_bad_values() {
        assert!(matches!(
            Config::from_toml_str("[layout]\ngap = -1\n"),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[layout]\nunknown = 3\n"),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[appearance]\nbackground = \"not-a-colour\"\n"),
            Err(ConfigError::InvalidColor(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[bindings]\n\"hyper+x\" = \"close\"\n"),
            Err(ConfigError::UnknownModifier { .. })
        ));
        assert!(matches!(
            Config::from_toml_str("[bindings]\n\"super+x\" = \"explode\"\n"),
            Err(ConfigError::Action(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[bindings]\n\"super+x\" = \"close\"\n\"super+x\" = \"quit\"\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn duplicate_chords_are_rejected() {
        let error =
            Config::from_toml_str("[bindings]\n\"super+x\" = \"close\"\n\"super+X\" = \"quit\"\n");
        assert!(matches!(error, Err(ConfigError::DuplicateBinding(_))));
    }

    #[test]
    fn colour_parsing_handles_all_accepted_forms() {
        assert_eq!(parse_hex_color("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(parse_hex_color("000000"), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(
            parse_hex_color("#00ff0080"),
            Some([0.0, 1.0, 0.0, 128.0 / 255.0])
        );
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
    }

    #[test]
    fn parses_layout_mode_motion_and_rules() {
        let config = Config::from_toml_str(
            r##"
            [layout]
            mode = "auto"
            smart_gaps = true
            master_ratio = 0.65

            [motion]
            enabled = true
            duration_ms = 120
            reduce_motion = true

            [[rules]]
            app_id = "org.mozilla.firefox"
            title = "Picture-in-Picture"
            floating = true
            opacity = 0.85

            [[rules]]
            app_id = "signal"
            workspace = "chat"
            layout = "dwindle"
            "##,
        )
        .expect("valid config");

        assert_eq!(config.layout.mode, crate::tiling::LayoutKind::Auto);
        assert!(config.layout.smart_gaps);
        assert_eq!(config.layout.master_ratio, 0.65);
        assert!(config.motion.enabled);
        assert_eq!(config.motion.duration_ms, 120);
        assert!(config.motion.reduce_motion);
        assert_eq!(config.rules.rules().len(), 2);

        let policy = config
            .rules
            .resolve("org.mozilla.firefox", "Picture-in-Picture");
        assert!(policy.floating);
        assert_eq!(policy.opacity, 0.85);
    }

    #[test]
    fn invalid_motion_and_rules_are_rejected() {
        assert!(matches!(
            Config::from_toml_str("[motion]\nduration_ms = 60_000\n"),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[[rules]]\nfloating = true\n"),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[[rules]]\napp_id = \"foot\"\nopacity = 2.0\n"),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            Config::from_toml_str("[layout]\nmaster_ratio = 0.95\n"),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn config_round_trips_through_toml() {
        let config = Config::default();
        let text = config.to_toml_string().expect("serializable");
        let reparsed = Config::from_toml_str(&text).expect("reparse");
        assert_eq!(reparsed.bindings.len(), config.bindings.len());
        assert_eq!(reparsed.layout.gap, config.layout.gap);
        assert_eq!(reparsed.workspaces, config.workspaces);
    }

    #[test]
    fn workspace_presets_are_parsed_and_validated() {
        let config = Config::from_toml_str(
            "[[workspaces]]\nname = \"code\"\nx = 2\ny = 0\nlayout = \"dwindle\"\n\n\
             [[workspaces]]\nname = \"chat\"\n",
        )
        .expect("valid config");
        assert_eq!(config.workspaces.len(), 2);
        assert_eq!(config.workspaces[0].position(), Some((2, 0)));
        assert_eq!(config.workspaces[0].layout, Some(LayoutKind::Dwindle));
        assert_eq!(config.workspaces[1].position(), None);

        assert!(Config::from_toml_str("[[workspaces]]\nname = \"x\"\nx = 1\n").is_err());
        assert!(Config::from_toml_str("[[workspaces]]\nname = \"  \"\n").is_err());
        assert!(Config::from_toml_str(
            "[[workspaces]]\nname = \"a\"\n\n[[workspaces]]\nname = \"a\"\n"
        )
        .is_err());
        assert!(Config::from_toml_str("[[workspaces]]\nname = \"a\"\ncolour = 1\n").is_err());
    }

    #[test]
    fn every_layout_name_parses_in_mode_rules_presets_and_profiles() {
        for kind in LayoutKind::SELECTABLE {
            let name = kind.as_str();
            let config = Config::from_toml_str(&format!(
                "[layout]\nmode = \"{name}\"\n\n\
                 [[rules]]\napp_id = \"app\"\nlayout = \"{name}\"\n\n\
                 [[workspaces]]\nname = \"w\"\nlayout = \"{name}\"\n\n\
                 [[profiles]]\nname = \"p\"\n[profiles.layout]\nmode = \"{name}\"\n"
            ))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(config.layout.mode, kind);
            assert_eq!(config.rules.resolve("app", "").layout, Some(kind));
            assert_eq!(config.workspaces[0].layout, Some(kind));
            assert_eq!(
                config.profiles.get("p").expect("profile").layout.mode,
                Some(kind)
            );
        }
    }

    #[test]
    fn unknown_layout_names_are_rejected() {
        for text in [
            "[layout]\nmode = \"tabbed\"\n",
            "[layout]\nmode = \"center_tile\"\n",
            "[[rules]]\napp_id = \"a\"\nlayout = \"stacking\"\n",
            "[[workspaces]]\nname = \"w\"\nlayout = \"monocle-ish\"\n",
        ] {
            assert!(Config::from_toml_str(text).is_err(), "{text}");
        }
    }

    #[test]
    fn center_focused_column_is_parsed_and_validated() {
        use crate::layout::CenterFocusedColumn;

        assert_eq!(
            Config::default().layout.center_focused_column,
            CenterFocusedColumn::Never
        );
        for (text, expected) in [
            ("never", CenterFocusedColumn::Never),
            ("always", CenterFocusedColumn::Always),
            ("on-overflow", CenterFocusedColumn::OnOverflow),
        ] {
            let config =
                Config::from_toml_str(&format!("[layout]\ncenter_focused_column = \"{text}\"\n"))
                    .expect("valid mode");
            assert_eq!(config.layout.center_focused_column, expected);
        }
        assert!(
            Config::from_toml_str("[layout]\ncenter_focused_column = \"on_overflow\"\n").is_err()
        );
        assert!(Config::from_toml_str("[layout]\ncenter_focused_column = true\n").is_err());

        let config = Config::from_toml_str(
            "[[profiles]]\nname = \"focus\"\n[profiles.layout]\ncenter_focused_column = \"always\"\n",
        )
        .expect("profile patch");
        assert_eq!(
            config
                .profiles
                .get("focus")
                .expect("profile")
                .layout
                .center_focused_column,
            Some(CenterFocusedColumn::Always)
        );

        // The option survives a print-config round trip.
        let mut original = Config::default();
        original.layout.center_focused_column = CenterFocusedColumn::OnOverflow;
        let text = original.to_toml_string().expect("serializable");
        let reparsed = Config::from_toml_str(&text).expect("reparse");
        assert_eq!(
            reparsed.layout.center_focused_column,
            CenterFocusedColumn::OnOverflow
        );
    }

    #[test]
    fn default_focus_chord_resolves_to_the_left_direction() {
        let config = Config::default();
        let action = config.lookup(
            Modifiers {
                logo: true,
                ..Default::default()
            },
            "left",
        );
        assert_eq!(
            action,
            Some(&Action::Focus {
                direction: crate::action::Direction::Left
            })
        );
    }

    /// A fresh directory for include tests.
    fn include_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veryon-include-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test directory");
        dir
    }

    #[test]
    fn includes_merge_tables_append_rules_and_let_the_includer_win() {
        let dir = include_dir("merge");
        std::fs::create_dir_all(dir.join("parts")).expect("parts directory");
        std::fs::write(
            dir.join("parts/look.toml"),
            "[layout]\ngap = 20\nouter_margin = 4\n\n[[rules]]\napp_id = \"mpv\"\nfloating = true\n",
        )
        .expect("write include");
        std::fs::write(
            dir.join("veryon.toml"),
            "include = [\"parts/look.toml\"]\ninclude_optional = [\"missing.toml\"]\n\n\
             [layout]\ngap = 6\n\n[[rules]]\napp_id = \"signal\"\nworkspace = \"chat\"\n",
        )
        .expect("write main file");

        let config = Config::load(&dir.join("veryon.toml")).expect("loads with includes");
        assert_eq!(config.layout.gap, 6, "the including file wins");
        assert_eq!(
            config.layout.outer_margin, 4,
            "untouched keys come from the include"
        );
        assert_eq!(
            config.rules.rules().len(),
            2,
            "rules from both files are kept"
        );
        assert!(config.rules.resolve("mpv", "").floating);
        assert_eq!(
            config.sources,
            vec![dir.join("veryon.toml"), dir.join("parts/look.toml")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_required_includes_and_cycles_are_errors() {
        let dir = include_dir("errors");
        std::fs::write(dir.join("a.toml"), "include = [\"gone.toml\"]\n").expect("write");
        assert!(matches!(
            Config::load(&dir.join("a.toml")),
            Err(ConfigError::Io { .. })
        ));

        std::fs::write(dir.join("b.toml"), "include = [\"c.toml\"]\n").expect("write");
        std::fs::write(dir.join("c.toml"), "include = [\"b.toml\"]\n").expect("write");
        match Config::load(&dir.join("b.toml")) {
            Err(ConfigError::Invalid(message)) => assert!(message.contains("includes itself")),
            other => panic!("a cycle must be reported: {other:?}"),
        }

        std::fs::write(dir.join("d.toml"), "include = [\"e.toml\"]\n").expect("write");
        std::fs::write(dir.join("e.toml"), "[layout\n").expect("write");
        match Config::load(&dir.join("d.toml")) {
            Err(ConfigError::InFile { path, .. }) => assert_eq!(path, dir.join("e.toml")),
            other => panic!("a broken include must name its file: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn includes_need_a_file_to_be_relative_to() {
        assert!(Config::from_toml_str("include = [\"keys.toml\"]\n").is_err());
    }

    #[test]
    fn tolerant_valid_file_has_no_warnings() {
        let (config, warnings) =
            Config::from_toml_str_tolerant("[shell]\nstyle = \"glass\"\n").expect("parses");
        assert!(warnings.is_empty());
        assert_eq!(config.shell.style, ShellStyle::Glass);
    }

    #[test]
    fn tolerant_bad_binding_drops_only_that_binding() {
        let text =
            "[bindings]\n\"super+return\" = \"terminal\"\n\"super+x\" = \"no-such-action\"\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].key, "bindings.super+x");
        assert_eq!(config.bindings.len(), 1);
        assert_eq!(config.bindings[0].key, "return");
    }

    #[test]
    fn tolerant_bad_nested_key_keeps_its_neighbours() {
        let text = "[menu]\nfloat = false\n[menu.orb]\nstyle = \"aqua\"\nradius = 20.0\n[shell]\nstyle = \"glass\"\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].key, "menu.orb.style");
        assert!(!config.menu.float);
        assert_eq!(config.menu.orb.radius, 20.0);
        assert_eq!(config.menu.orb.style, SphereStyle::default());
        assert_eq!(config.shell.style, ShellStyle::Glass);
    }

    #[test]
    fn tolerant_unknown_section_and_key_are_reported() {
        let text = "[nonsense]\na = 1\n[shell]\nbogus = 1\ndock_size = 64\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        let keys: Vec<_> = warnings
            .iter()
            .map(|warning| warning.key.as_str())
            .collect();
        assert!(keys.contains(&"nonsense"), "{keys:?}");
        assert!(keys.contains(&"shell.bogus"), "{keys:?}");
        assert_eq!(config.shell.dock_size, 64);
    }

    #[test]
    fn tolerant_out_of_range_value_falls_back_for_that_key() {
        let text = "[shell]\ndock_size = 500\nmagnify = false\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].key, "shell.dock_size");
        assert_eq!(config.shell.dock_size, ShellConfig::default().dock_size);
        assert!(!config.shell.magnify);
    }

    #[test]
    fn tolerant_bad_array_entry_drops_only_that_entry() {
        let text =
            "[[menu.widgets]]\nname = \"a\"\ncommand = \"date\"\n[[menu.widgets]]\nname = \"b\"\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].key, "menu.widgets[1]");
        assert_eq!(config.menu.widgets.len(), 1);
    }

    #[test]
    fn tolerant_default_profile_sees_profiles() {
        let text = "default_profile = \"calm\"\n[[profiles]]\nname = \"calm\"\n";
        let (config, warnings) = Config::from_toml_str_tolerant(text).expect("parses");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.default_profile.as_deref(), Some("calm"));
    }

    #[test]
    fn tolerant_syntax_error_is_still_an_error() {
        assert!(Config::from_toml_str_tolerant("[shell\n").is_err());
    }

    #[test]
    fn tolerant_load_reads_includes_and_skips_bad_keys() {
        let dir = std::env::temp_dir().join(format!("veryon-tolerant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("veryon.toml");
        std::fs::write(&path, "[osd]\nstep = 99\nmax = 120\n").expect("write");
        let (config, warnings) = Config::load_or_default_tolerant(&path).expect("loads");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].key, "osd.step");
        assert_eq!(config.osd.max, 120);
        assert_eq!(config.sources, vec![path.clone()]);
        let (_, none) =
            Config::load_or_default_tolerant(&dir.join("absent.toml")).expect("default");
        assert!(none.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_output_mode_parses_and_picks_the_mode_meant() {
        assert_eq!(Config::default().output.wish(), None);
        let config = Config::from_toml_str("[output]\nmode = \"1920x1080@59.94\"\n")
            .expect("valid output section");
        let wish = config.output.wish().expect("a mode");
        assert_eq!(
            (wish.width, wish.height, wish.refresh_mhz),
            (1920, 1080, Some(59_940))
        );
        let reparsed =
            Config::from_toml_str(&config.to_toml_string().expect("toml")).expect("reparse");
        assert_eq!(reparsed.output, config.output);
        for bad in [
            "\"big\"",
            "\"1920x\"",
            "\"0x0\"",
            "\"1920x1080@0\"",
            "\"1920x1080@fast\"",
        ] {
            assert!(
                Config::from_toml_str(&format!("[output]\nmode = {bad}\n")).is_err(),
                "{bad}"
            );
        }

        let modes = [
            (1920, 1080, 60_000),
            (1920, 1080, 59_940),
            (1920, 1080, 75_000),
            (1280, 720, 60_000),
        ];
        let pick = |text: &str| ModeWish::parse(text).expect("wish").pick(&modes);
        assert_eq!(pick("1920x1080"), Some(2), "the fastest at that size");
        assert_eq!(pick("1920x1080@59.94"), Some(1));
        assert_eq!(pick("1920x1080@60"), Some(0));
        assert_eq!(pick("1920x1080@144"), None, "no such refresh");
        assert_eq!(pick("1280x720@60.2"), Some(3), "within 1 Hz");
        assert_eq!(pick("800x600"), None);
        assert_eq!(mode_text(1920, 1080, 59_940), "1920x1080@59.94");
        assert_eq!(mode_text(1366, 768, 60_000), "1366x768@60");
        assert_eq!(mode_text(1366, 768, 60_020), "1366x768@60.02");
    }

    #[test]
    fn night_light_parses_and_knows_the_night_across_midnight() {
        let config = Config::from_toml_str(
            "[night_light]\nenabled = true\ntemperature = 3800\nstart = \"21:30\"\nend = \"06:00\"\n",
        )
        .expect("parses");
        let night = &config.night_light;
        assert!(night.enabled);
        assert!(night.is_night(22 * 60));
        assert!(night.is_night(5 * 60 + 59));
        assert!(!night.is_night(6 * 60));
        assert!(!night.is_night(12 * 60));
        let day = NightLightConfig {
            start: "13:00".into(),
            end: "14:00".into(),
            ..NightLightConfig::default()
        };
        assert!(day.is_night(13 * 60 + 30) && !day.is_night(14 * 60));
        assert!(Config::from_toml_str("[night_light]\ntemperature = 900\n").is_err());
        assert!(Config::from_toml_str("[night_light]\nstart = \"25:00\"\n").is_err());
    }

    #[test]
    fn warm_light_keeps_red_and_drops_blue_first() {
        assert_eq!(kelvin_to_rgb(6500.0), [1.0, 1.0, 1.0]);
        let [red, green, blue] = kelvin_to_rgb(3500.0);
        assert_eq!(red, 1.0);
        assert!(blue < green && green < 1.0, "{green} {blue}");
        let warmer = kelvin_to_rgb(2000.0);
        assert!(warmer[2] < blue);
    }

    #[test]
    fn desktop_widgets_parse_with_defaults_and_negative_corners() {
        let config = Config::from_toml_str(
            "[[desktop.widgets]]\nkind = \"analog-clock\"\nx = -40\ny = -80\n\n\
             [[desktop.widgets]]\nkind = \"note\"\ntext = \"comprar pão\"\nstyle = \"solid\"\n",
        )
        .expect("parses");
        let widgets = &config.desktop.widgets;
        assert_eq!(widgets.len(), 2);
        assert_eq!(widgets[0].kind, WidgetKind::AnalogClock);
        assert_eq!((widgets[0].x, widgets[0].y), (-40, -80));
        assert_eq!(widgets[0].style, WidgetStyle::Glass);
        assert_eq!(widgets[1].text, "comprar pão");
        assert_eq!(widgets[1].every, 60);
        assert!(
            Config::from_toml_str("[[desktop.widgets]]\nkind = \"command\"\nevery = 0\n").is_err()
        );
        let (config, warnings) = Config::from_toml_str_tolerant(
            "[[desktop.widgets]]\nkind = \"clock\"\n\n[[desktop.widgets]]\nkind = \"nope\"\n",
        )
        .expect("parses");
        assert_eq!(config.desktop.widgets.len(), 1);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn live_wallpapers_parse_and_check_their_rate() {
        let config = Config::from_toml_str(
            "[wallpaper]\nvideo = \"~/Vídeos/mar.mp4\"\nshader = \"aurora\"\nfps = 30\n",
        )
        .expect("parses");
        let wallpaper = &config.wallpaper;
        assert!(wallpaper
            .video_path()
            .is_some_and(|path| path.ends_with("Vídeos/mar.mp4")));
        assert_eq!(wallpaper.shader_source().as_deref(), Some("aurora"));
        assert_eq!(wallpaper.fps, 30);
        assert!(wallpaper.pause_on_battery);
        assert_eq!(Config::default().wallpaper.fps, 30);
        assert!(Config::from_toml_str("[wallpaper]\nfps = 0\n").is_err());
        assert!(Config::from_toml_str("[wallpaper]\nfps = 90\n").is_err());
    }
}

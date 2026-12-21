//! Actions are the single vocabulary shared by keybindings and IPC.
//!
//! Every user-visible operation is an [`Action`]. Keybindings map a chord to an
//! action, `veyronctl` sends the textual form over IPC, and the state machine
//! dispatches the same enum. There is exactly one parser, so a binding and an
//! IPC command can never drift apart.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{
    snap::{PipCorner, SnapZone},
    theme::ThemeMode,
    tiling::LayoutKind,
};

/// Canvas zoom (`zoom in`, `zoom out`, `zoom reset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZoomOp {
    In,
    Out,
    Reset,
}

impl fmt::Display for ZoomOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ZoomOp::In => "in",
            ZoomOp::Out => "out",
            ZoomOp::Reset => "reset",
        })
    }
}

/// The Larry sidebar (`larry toggle|open|chat|close`; bare `larry` toggles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LarryOp {
    Toggle,
    /// Open the normal view.
    Open,
    /// Open the wide panel on the chat tab.
    Chat,
    Close,
    /// The pet cow (`larry pet [guardar|soltar]`).
    Pet(PetAcao),
}

impl fmt::Display for LarryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LarryOp::Toggle => "toggle",
            LarryOp::Open => "open",
            LarryOp::Chat => "chat",
            LarryOp::Close => "close",
            LarryOp::Pet(PetAcao::Alternar) => "pet",
            LarryOp::Pet(PetAcao::Guardar) => "pet guardar",
            LarryOp::Pet(PetAcao::Soltar) => "pet soltar",
        })
    }
}

/// What `larry pet` does to the cow: bare `pet` toggles, `guardar` stores
/// her in the sidebar handle, `soltar` lets her out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PetAcao {
    Alternar,
    Guardar,
    Soltar,
}

/// Output volume (`volume up`, `volume down`, `volume mute`): the step and
/// the ceiling come from `[osd]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VolumeOp {
    Up,
    Down,
    Mute,
}

impl fmt::Display for VolumeOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            VolumeOp::Up => "up",
            VolumeOp::Down => "down",
            VolumeOp::Mute => "mute",
        })
    }
}

/// Rices: a whole look at once (`rice <op>`); see [`crate::rice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum RiceOp {
    /// Apply a rice by name (`rice apply noir`, or `rice noir`).
    Apply { name: String },
    /// Apply the rice after the current one (`rice next`).
    Next,
    /// Apply any other rice (`rice random`).
    Random,
    /// Put back the look from before the last rice (`rice undo`).
    Undo,
    /// Save the current look as a rice (`rice save My look`).
    Save { name: String },
}

impl RiceOp {
    fn parse(rest: &str) -> Result<RiceOp, ActionParseError> {
        let (head, value) = match rest.split_once(char::is_whitespace) {
            Some((head, value)) => (head, value.trim()),
            None => (rest, ""),
        };
        let op = match (head.to_ascii_lowercase().as_str(), value) {
            ("next", "") => RiceOp::Next,
            ("random", "") => RiceOp::Random,
            ("undo", "") => RiceOp::Undo,
            ("apply", name) if !name.is_empty() => RiceOp::Apply {
                name: name.to_string(),
            },
            ("save", name) if !name.is_empty() => RiceOp::Save {
                name: name.to_string(),
            },
            ("" | "apply" | "save", _) => {
                return Err(ActionParseError::new(
                    "rice expects apply <name>, next, random, undo or save <name>",
                ))
            }
            // `rice noir`: a bare name applies it.
            _ => RiceOp::Apply {
                name: rest.trim().to_string(),
            },
        };
        Ok(op)
    }
}

impl fmt::Display for RiceOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RiceOp::Apply { name } => write!(f, "apply {name}"),
            RiceOp::Next => f.write_str("next"),
            RiceOp::Random => f.write_str("random"),
            RiceOp::Undo => f.write_str("undo"),
            RiceOp::Save { name } => write!(f, "save {name}"),
        }
    }
}

/// Do not disturb (`quiet <op>`): Veyron's notifications wait in the
/// notification centre instead of showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum QuietOp {
    Toggle,
    On,
    Off,
    /// On for a while (`quiet 30m`, `quiet 2h`, `quiet 45`: minutes).
    For {
        minutes: u32,
    },
}

impl QuietOp {
    fn parse(rest: &str) -> Result<QuietOp, ActionParseError> {
        let word = rest.trim().to_ascii_lowercase();
        let op = match word.as_str() {
            "" | "toggle" => QuietOp::Toggle,
            "on" => QuietOp::On,
            "off" => QuietOp::Off,
            other => {
                let (number, scale) = match other.strip_suffix('h') {
                    Some(hours) => (hours, 60),
                    None => (other.strip_suffix('m').unwrap_or(other), 1),
                };
                match number.trim().parse::<u32>() {
                    Ok(minutes) if minutes > 0 && minutes * scale <= 24 * 60 => QuietOp::For {
                        minutes: minutes * scale,
                    },
                    _ => {
                        return Err(ActionParseError::new(
                            "quiet expects toggle, on, off or a time (30m, 2h, up to 24h)",
                        ))
                    }
                }
            }
        };
        Ok(op)
    }
}

impl fmt::Display for QuietOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuietOp::Toggle => f.write_str("toggle"),
            QuietOp::On => f.write_str("on"),
            QuietOp::Off => f.write_str("off"),
            QuietOp::For { minutes } if minutes % 60 == 0 => write!(f, "{}h", minutes / 60),
            QuietOp::For { minutes } => write!(f, "{minutes}m"),
        }
    }
}

/// Night light (`night-light <op>`): warmer screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum NightLightOp {
    Toggle,
    On,
    Off,
    /// Back to the schedule in `[night_light]`.
    Auto,
}

impl NightLightOp {
    fn parse(rest: &str) -> Result<NightLightOp, ActionParseError> {
        Ok(match rest.trim().to_ascii_lowercase().as_str() {
            "" | "toggle" => NightLightOp::Toggle,
            "on" => NightLightOp::On,
            "off" => NightLightOp::Off,
            "auto" | "schedule" => NightLightOp::Auto,
            _ => {
                return Err(ActionParseError::new(
                    "night-light expects toggle, on, off or auto",
                ))
            }
        })
    }
}

impl fmt::Display for NightLightOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NightLightOp::Toggle => "toggle",
            NightLightOp::On => "on",
            NightLightOp::Off => "off",
            NightLightOp::Auto => "auto",
        })
    }
}

/// Runtime theme changes (`theme <op>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ThemeOp {
    /// Switch between dark and light (`theme toggle`).
    Toggle,
    /// Force a mode (`theme dark`, `theme light`).
    Mode { mode: ThemeMode },
    /// Use a seed colour or preset name (`theme seed #0061a4`, `theme seed ocean`).
    Seed { seed: String },
    /// Use the next preset seed (`theme next`).
    NextPreset,
    /// Use a scheme variant (`theme variant vibrant`).
    Variant { variant: String },
    /// Use the next scheme variant (`theme variant next`).
    NextVariant,
    /// Use a decoration style (`theme design glass`).
    Design { design: String },
    /// Use the next decoration style (`theme design next`).
    NextDesign,
}

impl ThemeOp {
    fn parse(rest: &str) -> Result<ThemeOp, ActionParseError> {
        let (head, value) = match rest.split_once(char::is_whitespace) {
            Some((head, value)) => (head, value.trim()),
            None => (rest, ""),
        };
        let op = match (head.to_ascii_lowercase().as_str(), value) {
            ("toggle", "") => ThemeOp::Toggle,
            ("dark", "") => ThemeOp::Mode {
                mode: ThemeMode::Dark,
            },
            ("light", "") => ThemeOp::Mode {
                mode: ThemeMode::Light,
            },
            ("next", "") => ThemeOp::NextPreset,
            ("seed", seed) if !seed.is_empty() => {
                crate::theme::resolve_seed(seed).map_err(ActionParseError::new)?;
                ThemeOp::Seed {
                    seed: seed.to_string(),
                }
            }
            ("variant", "next") => ThemeOp::NextVariant,
            ("variant", variant) if !variant.is_empty() => {
                crate::theme::parse_variant(variant).map_err(ActionParseError::new)?;
                ThemeOp::Variant {
                    variant: variant.to_string(),
                }
            }
            ("design", "next") => ThemeOp::NextDesign,
            ("design", design) if !design.is_empty() => {
                crate::theme::Design::preset(design).map_err(ActionParseError::new)?;
                ThemeOp::Design {
                    design: design.to_ascii_lowercase(),
                }
            }
            _ => {
                return Err(ActionParseError::new(format!(
                    "theme expects toggle, dark, light, next, seed <colour|preset>, \
                     variant <name|next> or design <name|next>, got '{rest}'"
                )))
            }
        };
        Ok(op)
    }
}

impl fmt::Display for ThemeOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeOp::Toggle => f.write_str("toggle"),
            ThemeOp::Mode { mode } => f.write_str(mode.as_str()),
            ThemeOp::Seed { seed } => write!(f, "seed {seed}"),
            ThemeOp::NextPreset => f.write_str("next"),
            ThemeOp::Variant { variant } => write!(f, "variant {variant}"),
            ThemeOp::NextVariant => f.write_str("variant next"),
            ThemeOp::Design { design } => write!(f, "design {design}"),
            ThemeOp::NextDesign => f.write_str("design next"),
        }
    }
}

/// Parse a signed integer argument for `name`.
fn parse_signed(name: &str, rest: &str) -> Result<i32, ActionParseError> {
    rest.trim_start_matches('+')
        .parse::<i32>()
        .map_err(|_| ActionParseError::new(format!("{name} needs an integer, got '{rest}'")))
}

/// A spatial direction used by focus and move actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Dimension of a floating window changed by a resize action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResizeAxis {
    Width,
    Height,
}

impl fmt::Display for ResizeAxis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ResizeAxis::Width => "width",
            ResizeAxis::Height => "height",
        })
    }
}

impl Direction {
    pub const ALL: [Direction; 4] = [
        Direction::Left,
        Direction::Right,
        Direction::Up,
        Direction::Down,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "left" | "l" | "h" => Some(Direction::Left),
            "right" | "r" => Some(Direction::Right),
            "up" | "u" | "k" => Some(Direction::Up),
            "down" | "d" | "j" => Some(Direction::Down),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Left => "left",
            Direction::Right => "right",
            Direction::Up => "up",
            Direction::Down => "down",
        }
    }
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when an action string cannot be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid action: {0}")]
pub struct ActionParseError(pub String);

impl ActionParseError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Everything the window manager can be asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Action {
    /// Ask the focused window to close (the client decides).
    Close,
    /// Move focus to a neighbouring column (`left`/`right`) or row (`up`/`down`).
    Focus { direction: Direction },
    /// Move the focused window into the neighbouring column or swap it with the
    /// neighbouring row.
    Move { direction: Direction },
    /// Move the focused floating window by logical pixels.
    MoveFloating { direction: Direction, delta: i32 },
    /// Resize the focused column by a percentage of the viewport.
    ColumnWidth { delta: i32 },
    /// Resize the focused floating window by logical pixels.
    Resize { axis: ResizeAxis, delta: i32 },
    /// Switch to a 1-based workspace index, creating it when needed.
    Workspace { index: usize },
    /// Navigate to an adjacent spatial workspace, creating it on demand.
    WorkspaceNavigate { direction: Direction },
    /// Move the focused window to an adjacent workspace and activate it.
    MoveToWorkspace { direction: Direction },
    /// Switch to the next workspace, creating it when at the end.
    WorkspaceNext,
    /// Switch to the previous workspace.
    WorkspacePrev,
    /// Show the scratch workspace, or return to the workspace it was opened
    /// from.
    WorkspaceSpecial,
    /// Move focus to the output (monitor) in that direction.
    OutputFocus { direction: Direction },
    /// Move the focused window to the output in that direction.
    MoveToOutput { direction: Direction },
    /// Move the active workspace, windows included, to the output in that
    /// direction and follow it there.
    WorkspaceToOutput { direction: Direction },
    /// Apply a named layout/motion profile.
    Profile { name: String },
    /// Apply the next configured profile, wrapping around at the end.
    ProfileNext,
    /// Apply the previous configured profile, wrapping around at the start.
    ProfilePrev,
    /// Select the tiling layout of the active workspace.
    Layout { kind: LayoutKind },
    /// Cycle the active workspace to the next tiling layout.
    LayoutNext,
    /// Show the scratchpad windows, or hide them again.
    ToggleScratchpad,
    /// Minimize the focused window (focusing it again brings it back).
    Minimize,
    /// Toggle fullscreen for the focused window.
    ToggleFullscreen,
    /// Toggle floating for the focused window.
    ToggleFloating,
    /// Dynamic canvas: bring the focused window up to fill the screen, or
    /// send it back to the ring.
    OrbitFocus,
    /// Dynamic canvas: switch the ring between still and turning.
    OrbitMode,
    /// Scroll the focused column into the center of the viewport.
    CenterColumn,
    /// Move every floating window of the active workspace together, stopping
    /// each one at the output edges (the "canvas" gesture).
    CanvasPan { dx: i32, dy: i32 },
    /// Snap the focused window to a screen zone, floating it when needed.
    Snap { zone: SnapZone },
    /// Toggle picture-in-picture for the focused window.
    Pip { corner: PipCorner },
    /// Focus the previously focused window (smart focus).
    FocusPrevious,
    /// Add the focused window to the previous window's group, or leave it.
    GroupToggle,
    /// Cycle focus inside the focused window's group.
    GroupCycle { delta: i32 },
    /// Cycle focus through the visible windows of the active workspace in
    /// draw order, like alt-tab (`focus-cycle next|prev`).
    FocusCycle { delta: i32 },
    /// Move the focused window to a 1-based workspace index and follow it.
    MoveToWorkspaceIndex { index: usize },
    /// Center the focused floating window in the viewport.
    CenterFloating,
    /// Pin the focused window: it floats and follows every workspace switch
    /// on its output (`pin` again unpins it).
    TogglePin,
    /// Maximize the focused window to the usable area, or restore it.
    ToggleMaximize,
    /// Name the focused window so `focus-mark` can jump back to it. A name
    /// belongs to one window; marking another window moves it.
    Mark { name: String },
    /// Remove a mark, or every mark of the focused window when no name is given.
    Unmark { name: Option<String> },
    /// Focus the window carrying a mark, switching workspace if needed.
    FocusMark { name: String },
    /// Grow or shrink the inner gap at runtime, in logical pixels.
    Gaps { delta: i32 },
    /// Change the focused window's opacity by a percentage (`opacity -10`).
    Opacity { delta: i32 },
    /// Change the Material You theme at runtime.
    Theme { op: ThemeOp },
    /// Zoom the view of the windows in or out around the pointer; panels
    /// and the pointer itself keep their size.
    Zoom { op: ZoomOp },
    /// Turn the active workspace into an infinite canvas (windows float at
    /// any position, new ones open at the pointer) or back to its tiling.
    ToggleInfinite,
    /// Open the preferred terminal: `$TERMINAL`, or the first one installed.
    Terminal,
    /// Open, close or switch the Larry sidebar (full edition).
    Larry { op: LarryOp },
    /// Open or close the app launcher (`behavior.launcher`), by default on a
    /// tap of the super key.
    Launcher,
    /// Open or close the snap layouts: grids of zones to put the focused
    /// window in (the glass and Fluent shells).
    SnapLayouts,
    /// Open or close the shortcut sheet: every binding, grouped, with a
    /// search (by default super+slash).
    Keys,
    /// Open or close the clipboard history (by default super+v).
    Clipboard,
    /// Edit the desktop widgets: add, move, resize, restyle, remove (by
    /// default super+shift+w).
    DesktopEdit,
    /// Show the welcome screen again.
    Welcome,
    /// Do not disturb: on, off, toggle or for a while.
    Quiet { op: QuietOp },
    /// Night light: on, off, toggle or back to its schedule.
    NightLight { op: NightLightOp },
    /// Open or close the task view: the workspace's windows side by side
    /// and the workspaces under them (glass and Fluent shells; elsewhere
    /// the previous window gets the focus).
    TaskView,
    /// Open or fold Veyron's menu (the dot in the top-left corner).
    ToggleMenu,
    /// Enter or leave the menu's edit mode (opening the menu).
    EditMenu,
    /// Open or close the second menu of the sphere (full edition; by
    /// default on a tap of super+shift).
    OrbMenu,
    /// Open or close the wallpaper picker (only ever by this action, by
    /// default on super+w).
    WallpaperPicker,
    /// Change the wallpaper to a picture (with the wave), for this session.
    SetWallpaper { path: String },
    /// Apply, cycle, undo or save a rice (`rice apply noir`, `rice undo`).
    Rice { op: RiceOp },
    /// Show an on-screen notification (`notify Title | optional description`).
    Notify { title: String, body: Option<String> },
    /// Raise, lower or mute the default audio output and show the volume
    /// on screen (PipeWire or PulseAudio, `[osd]`).
    Volume { op: VolumeOp },
    /// Run a shell command.
    Spawn { command: String },
    /// Reload the configuration file.
    ReloadConfig,
    /// Exit the compositor.
    Quit,
}

impl Action {
    /// Parse the canonical text form used by IPC and the configuration file.
    pub fn parse(input: &str) -> Result<Action, ActionParseError> {
        let text = input.trim();
        if text.is_empty() {
            return Err(ActionParseError::new("empty action"));
        }

        let (head, rest) = match text.split_once(char::is_whitespace) {
            Some((head, rest)) => (head, rest.trim()),
            None => (text, ""),
        };

        match head.to_ascii_lowercase().as_str() {
            "canvas" | "canvas-pan" => {
                let mut parts = rest.split_whitespace();
                let dx = parts
                    .next()
                    .ok_or_else(|| ActionParseError::new("canvas needs a horizontal offset"))?
                    .parse::<i32>()
                    .map_err(|_| {
                        ActionParseError::new(format!(
                            "canvas needs an integer x offset, got '{rest}'"
                        ))
                    })?;
                let dy = parts
                    .next()
                    .ok_or_else(|| ActionParseError::new("canvas needs a vertical offset"))?
                    .parse::<i32>()
                    .map_err(|_| {
                        ActionParseError::new(format!(
                            "canvas needs an integer y offset, got '{rest}'"
                        ))
                    })?;
                if parts.next().is_some() {
                    return Err(ActionParseError::new(
                        "canvas takes exactly two offsets: canvas <dx> <dy>",
                    ));
                }
                if dx == 0 && dy == 0 {
                    return Err(ActionParseError::new("canvas offsets cannot both be zero"));
                }
                Ok(Action::CanvasPan { dx, dy })
            }
            "close" | "close-window" => without_argument(rest, Action::Close),
            "focus" => {
                let value = rest.to_ascii_lowercase();
                if value == "previous" || value == "last" {
                    return Ok(Action::FocusPrevious);
                }
                Ok(Action::Focus {
                    direction: parse_direction(rest)?,
                })
            }
            "move" => Ok(Action::Move {
                direction: parse_direction(rest)?,
            }),
            "move-floating" => {
                let (direction, amount) =
                    rest.split_once(char::is_whitespace).ok_or_else(|| {
                        ActionParseError::new("move-floating needs a direction and pixel distance")
                    })?;
                let direction = parse_direction(direction)?;
                let delta = amount.trim().parse::<i32>().map_err(|_| {
                    ActionParseError::new(format!(
                        "move-floating needs a positive integer pixel distance, got '{amount}'"
                    ))
                })?;
                if delta <= 0 {
                    return Err(ActionParseError::new(
                        "move-floating pixel distance must be positive",
                    ));
                }
                Ok(Action::MoveFloating { direction, delta })
            }
            "column-width" | "width" => {
                let delta = rest.parse::<i32>().map_err(|_| {
                    ActionParseError::new(format!(
                        "column-width needs an integer percentage, got '{rest}'"
                    ))
                })?;
                Ok(Action::ColumnWidth { delta })
            }
            "resize" => {
                let (axis, amount) = rest.split_once(char::is_whitespace).ok_or_else(|| {
                    ActionParseError::new("resize needs a dimension and pixel delta")
                })?;
                let axis = match axis.to_ascii_lowercase().as_str() {
                    "width" => ResizeAxis::Width,
                    "height" => ResizeAxis::Height,
                    _ => {
                        return Err(ActionParseError::new(
                            "resize dimension must be width or height",
                        ))
                    }
                };
                let delta = amount.trim().parse::<i32>().map_err(|_| {
                    ActionParseError::new(format!(
                        "resize needs an integer pixel delta, got '{amount}'"
                    ))
                })?;
                if delta == 0 {
                    return Err(ActionParseError::new("resize pixel delta cannot be zero"));
                }
                Ok(Action::Resize { axis, delta })
            }
            "workspace" => {
                let value = rest.to_ascii_lowercase();
                match value.as_str() {
                    "next" => Ok(Action::WorkspaceNext),
                    "prev" | "previous" => Ok(Action::WorkspacePrev),
                    "special" => Ok(Action::WorkspaceSpecial),
                    "left" | "right" | "up" | "down" => {
                        if let Some(direction) = Direction::parse(&value) {
                            Ok(Action::WorkspaceNavigate { direction })
                        } else {
                            Err(ActionParseError::new(format!(
                                "unknown workspace direction '{rest}'"
                            )))
                        }
                    }
                    _ => {
                        let index = rest.parse::<usize>().map_err(|_| {
                            ActionParseError::new(format!(
                                "workspace needs 'next', 'prev' or a 1-based index, got '{rest}'"
                            ))
                        })?;
                        if index == 0 {
                            return Err(ActionParseError::new("workspace indexes start at 1"));
                        }
                        Ok(Action::Workspace { index })
                    }
                }
            }
            "move-workspace" | "send-to-workspace" => Ok(Action::MoveToWorkspace {
                direction: parse_direction(rest)?,
            }),
            "output" | "focus-output" => Ok(Action::OutputFocus {
                direction: parse_direction(rest)?,
            }),
            "move-output" | "move-to-output" => Ok(Action::MoveToOutput {
                direction: parse_direction(rest)?,
            }),
            "workspace-output" | "move-workspace-to-output" => Ok(Action::WorkspaceToOutput {
                direction: parse_direction(rest)?,
            }),
            "profile" | "apply-profile" => {
                // `next` and `prev` cycle the configured profiles in order, like
                // `layout next`; a profile cannot use those names.
                if rest.eq_ignore_ascii_case("next") {
                    return Ok(Action::ProfileNext);
                }
                if rest.eq_ignore_ascii_case("prev") {
                    return Ok(Action::ProfilePrev);
                }
                if rest.is_empty() {
                    return Err(ActionParseError::new("profile needs a name"));
                }
                if rest.split_whitespace().count() != 1 {
                    return Err(ActionParseError::new(
                        "profile takes exactly one name without whitespace",
                    ));
                }
                Ok(Action::Profile {
                    name: rest.to_string(),
                })
            }
            "layout" | "set-layout" => {
                if rest.eq_ignore_ascii_case("next") {
                    return Ok(Action::LayoutNext);
                }
                Ok(Action::Layout {
                    kind: rest.parse::<LayoutKind>()?,
                })
            }
            "layout-next" | "next-layout" => without_argument(rest, Action::LayoutNext),
            "scratchpad" | "toggle-scratchpad" => without_argument(rest, Action::ToggleScratchpad),
            "minimize" | "minimise" => without_argument(rest, Action::Minimize),
            "toggle-fullscreen" | "fullscreen" => without_argument(rest, Action::ToggleFullscreen),
            "toggle-floating" | "floating" => without_argument(rest, Action::ToggleFloating),
            "orbit-focus" => without_argument(rest, Action::OrbitFocus),
            "orbit-mode" => without_argument(rest, Action::OrbitMode),
            "center" | "center-column" => without_argument(rest, Action::CenterColumn),
            "snap" => Ok(Action::Snap {
                zone: rest.parse::<SnapZone>()?,
            }),
            "pip" | "toggle-pip" | "picture-in-picture" => Ok(Action::Pip {
                corner: if rest.is_empty() {
                    PipCorner::default()
                } else {
                    rest.parse::<PipCorner>()?
                },
            }),
            "focus-previous" | "focus-last" | "last-window" => {
                without_argument(rest, Action::FocusPrevious)
            }
            "group" | "toggle-group" => match rest.to_ascii_lowercase().as_str() {
                "" => Ok(Action::GroupToggle),
                "next" => Ok(Action::GroupCycle { delta: 1 }),
                "prev" | "previous" => Ok(Action::GroupCycle { delta: -1 }),
                other => Err(ActionParseError::new(format!(
                    "group takes no argument, 'next' or 'prev', got '{other}'"
                ))),
            },
            "group-next" => without_argument(rest, Action::GroupCycle { delta: 1 }),
            "group-prev" | "group-previous" => {
                without_argument(rest, Action::GroupCycle { delta: -1 })
            }
            "focus-cycle" | "cycle" | "cyclenext" => match rest.to_ascii_lowercase().as_str() {
                "" | "next" => Ok(Action::FocusCycle { delta: 1 }),
                "prev" | "previous" => Ok(Action::FocusCycle { delta: -1 }),
                other => Err(ActionParseError::new(format!(
                    "focus-cycle takes 'next' or 'prev', got '{other}'"
                ))),
            },
            "move-to-workspace" | "movetoworkspace" => {
                let index = rest.parse::<usize>().ok().filter(|index| *index > 0);
                index
                    .map(|index| Action::MoveToWorkspaceIndex { index })
                    .ok_or_else(|| {
                        ActionParseError::new(format!(
                            "move-to-workspace needs a workspace number from 1, got '{rest}'"
                        ))
                    })
            }
            "center-floating" | "centerwindow" => without_argument(rest, Action::CenterFloating),
            "pin" | "toggle-pin" | "sticky" => without_argument(rest, Action::TogglePin),
            "maximize" | "toggle-maximize" => without_argument(rest, Action::ToggleMaximize),
            "mark" => Ok(Action::Mark {
                name: mark_name("mark", rest)?,
            }),
            "unmark" if rest.is_empty() => Ok(Action::Unmark { name: None }),
            "unmark" => Ok(Action::Unmark {
                name: Some(mark_name("unmark", rest)?),
            }),
            "focus-mark" => Ok(Action::FocusMark {
                name: mark_name("focus-mark", rest)?,
            }),
            "gaps" => Ok(Action::Gaps {
                delta: parse_signed("gaps", rest)?,
            }),
            "opacity" => Ok(Action::Opacity {
                delta: parse_signed("opacity", rest)?,
            }),
            "theme" => Ok(Action::Theme {
                op: ThemeOp::parse(rest)?,
            }),
            "rice" => Ok(Action::Rice {
                op: RiceOp::parse(rest)?,
            }),
            "infinite" | "toggle-infinite" | "canvas-mode" => {
                without_argument(rest, Action::ToggleInfinite)
            }
            "larry" => Ok(Action::Larry {
                op: match rest.to_ascii_lowercase().as_str() {
                    "" | "toggle" => LarryOp::Toggle,
                    "open" | "show" => LarryOp::Open,
                    "chat" => LarryOp::Chat,
                    "close" | "hide" => LarryOp::Close,
                    "pet" => LarryOp::Pet(PetAcao::Alternar),
                    "pet guardar" | "pet esconder" => LarryOp::Pet(PetAcao::Guardar),
                    "pet soltar" | "pet mostrar" => LarryOp::Pet(PetAcao::Soltar),
                    _ => {
                        return Err(ActionParseError::new(
                            "larry takes toggle, open, chat, close or pet [guardar|soltar]",
                        ))
                    }
                },
            }),
            "zoom" => Ok(Action::Zoom {
                op: match rest.to_ascii_lowercase().as_str() {
                    "in" | "+" => ZoomOp::In,
                    "out" | "-" => ZoomOp::Out,
                    "reset" | "0" | "1" => ZoomOp::Reset,
                    _ => return Err(ActionParseError::new("zoom takes in, out or reset")),
                },
            }),
            "terminal" | "spawn-terminal" => without_argument(rest, Action::Terminal),
            "launcher" | "app-launcher" | "apps" => without_argument(rest, Action::Launcher),
            "snap-layouts" | "layouts" => without_argument(rest, Action::SnapLayouts),
            "keys" | "shortcuts" | "cheatsheet" | "cheat-sheet" => {
                without_argument(rest, Action::Keys)
            }
            "clipboard" | "clipboard-history" => without_argument(rest, Action::Clipboard),
            "desktop-edit" | "widgets" | "edit-widgets" => {
                without_argument(rest, Action::DesktopEdit)
            }
            "welcome" => without_argument(rest, Action::Welcome),
            "quiet" | "dnd" | "do-not-disturb" => Ok(Action::Quiet {
                op: QuietOp::parse(rest)?,
            }),
            "night-light" | "nightlight" => Ok(Action::NightLight {
                op: NightLightOp::parse(rest)?,
            }),
            "task-view" | "tasks" => without_argument(rest, Action::TaskView),
            "menu" | "toggle-menu" | "dashboard" => without_argument(rest, Action::ToggleMenu),
            "menu-edit" | "edit-menu" => without_argument(rest, Action::EditMenu),
            "orb-menu" | "sphere-menu" => without_argument(rest, Action::OrbMenu),
            "wallpaper-picker" | "wallpapers" => without_argument(rest, Action::WallpaperPicker),
            "notify" => {
                let (title, body) = match rest.split_once('|') {
                    Some((title, body)) => (title.trim(), Some(body.trim())),
                    None => (rest, None),
                };
                if title.is_empty() {
                    return Err(ActionParseError::new("notify needs a title"));
                }
                Ok(Action::Notify {
                    title: title.to_string(),
                    body: body.filter(|body| !body.is_empty()).map(str::to_string),
                })
            }
            "wallpaper" | "set-wallpaper" => {
                if rest.is_empty() {
                    return Err(ActionParseError::new("wallpaper needs a picture"));
                }
                Ok(Action::SetWallpaper {
                    path: rest.to_string(),
                })
            }
            "volume" => Ok(Action::Volume {
                op: match rest.to_ascii_lowercase().as_str() {
                    "up" | "+" | "raise" => VolumeOp::Up,
                    "down" | "-" | "lower" => VolumeOp::Down,
                    "mute" | "toggle-mute" => VolumeOp::Mute,
                    _ => return Err(ActionParseError::new("volume takes up, down or mute")),
                },
            }),
            "spawn" | "exec" => {
                if rest.is_empty() {
                    return Err(ActionParseError::new("spawn needs a command"));
                }
                Ok(Action::Spawn {
                    command: rest.to_string(),
                })
            }
            "reload" | "reload-config" => without_argument(rest, Action::ReloadConfig),
            "quit" | "exit" => without_argument(rest, Action::Quit),
            other => Err(ActionParseError::new(format!("unknown action '{other}'"))),
        }
    }
}

/// A mark name: one word of letters, digits, `-` or `_`, at most 32 bytes.
fn mark_name(action: &str, rest: &str) -> Result<String, ActionParseError> {
    let valid = !rest.is_empty()
        && rest.len() <= 32
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if valid {
        Ok(rest.to_string())
    } else {
        Err(ActionParseError::new(format!(
            "{action} needs a name of letters, digits, - or _ (at most 32), got '{rest}'"
        )))
    }
}

fn without_argument(rest: &str, action: Action) -> Result<Action, ActionParseError> {
    if rest.is_empty() {
        Ok(action)
    } else {
        Err(ActionParseError::new(format!(
            "action takes no argument, got '{rest}'"
        )))
    }
}

fn parse_direction(value: &str) -> Result<Direction, ActionParseError> {
    if value.is_empty() {
        return Err(ActionParseError::new("direction is missing"));
    }
    Direction::parse(value)
        .ok_or_else(|| ActionParseError::new(format!("unknown direction '{value}'")))
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Close => f.write_str("close"),
            Action::CanvasPan { dx, dy } => write!(f, "canvas {dx} {dy}"),
            Action::Focus { direction } => write!(f, "focus {direction}"),
            Action::Move { direction } => write!(f, "move {direction}"),
            Action::MoveFloating { direction, delta } => {
                write!(f, "move-floating {direction} {delta}")
            }
            Action::ColumnWidth { delta } => write!(f, "column-width {delta}"),
            Action::Resize { axis, delta } => write!(f, "resize {axis} {delta}"),
            Action::Workspace { index } => write!(f, "workspace {index}"),
            Action::WorkspaceNavigate { direction } => write!(f, "workspace {direction}"),
            Action::MoveToWorkspace { direction } => write!(f, "move-workspace {direction}"),
            Action::WorkspaceNext => f.write_str("workspace next"),
            Action::WorkspacePrev => f.write_str("workspace prev"),
            Action::WorkspaceSpecial => f.write_str("workspace special"),
            Action::OutputFocus { direction } => write!(f, "output {direction}"),
            Action::MoveToOutput { direction } => write!(f, "move-output {direction}"),
            Action::WorkspaceToOutput { direction } => {
                write!(f, "workspace-output {direction}")
            }
            Action::Profile { name } => write!(f, "profile {name}"),
            Action::ProfileNext => f.write_str("profile next"),
            Action::ProfilePrev => f.write_str("profile prev"),
            Action::Layout { kind } => write!(f, "layout {kind}"),
            Action::LayoutNext => f.write_str("layout next"),
            Action::ToggleScratchpad => f.write_str("scratchpad"),
            Action::Minimize => f.write_str("minimize"),
            Action::ToggleFullscreen => f.write_str("toggle-fullscreen"),
            Action::ToggleFloating => f.write_str("toggle-floating"),
            Action::OrbitFocus => f.write_str("orbit-focus"),
            Action::OrbitMode => f.write_str("orbit-mode"),
            Action::CenterColumn => f.write_str("center-column"),
            Action::Snap { zone } => write!(f, "snap {zone}"),
            Action::Pip { corner } => write!(f, "pip {corner}"),
            Action::FocusPrevious => f.write_str("focus previous"),
            Action::GroupToggle => f.write_str("group"),
            Action::GroupCycle { delta } if *delta > 0 => f.write_str("group next"),
            Action::GroupCycle { .. } => f.write_str("group prev"),
            Action::FocusCycle { delta } if *delta > 0 => f.write_str("focus-cycle next"),
            Action::FocusCycle { .. } => f.write_str("focus-cycle prev"),
            Action::MoveToWorkspaceIndex { index } => write!(f, "move-to-workspace {index}"),
            Action::CenterFloating => f.write_str("center-floating"),
            Action::TogglePin => f.write_str("pin"),
            Action::ToggleMaximize => f.write_str("maximize"),
            Action::Mark { name } => write!(f, "mark {name}"),
            Action::Unmark { name: None } => f.write_str("unmark"),
            Action::Unmark { name: Some(name) } => write!(f, "unmark {name}"),
            Action::FocusMark { name } => write!(f, "focus-mark {name}"),
            Action::Gaps { delta } => write!(f, "gaps {delta}"),
            Action::Opacity { delta } => write!(f, "opacity {delta}"),
            Action::Theme { op } => write!(f, "theme {op}"),
            Action::Zoom { op } => write!(f, "zoom {op}"),
            Action::Larry { op } => write!(f, "larry {op}"),
            Action::ToggleInfinite => f.write_str("infinite"),
            Action::Launcher => f.write_str("launcher"),
            Action::SnapLayouts => f.write_str("snap-layouts"),
            Action::Keys => f.write_str("keys"),
            Action::Clipboard => f.write_str("clipboard"),
            Action::DesktopEdit => f.write_str("desktop-edit"),
            Action::Welcome => f.write_str("welcome"),
            Action::Quiet { op } => write!(f, "quiet {op}"),
            Action::NightLight { op } => write!(f, "night-light {op}"),
            Action::TaskView => f.write_str("task-view"),
            Action::ToggleMenu => f.write_str("menu"),
            Action::EditMenu => f.write_str("menu-edit"),
            Action::OrbMenu => f.write_str("orb-menu"),
            Action::WallpaperPicker => f.write_str("wallpaper-picker"),
            Action::SetWallpaper { path } => write!(f, "wallpaper {path}"),
            Action::Rice { op } => write!(f, "rice {op}"),
            Action::Terminal => f.write_str("terminal"),
            Action::Notify { title, body: None } => write!(f, "notify {title}"),
            Action::Notify {
                title,
                body: Some(body),
            } => write!(f, "notify {title} | {body}"),
            Action::Volume { op } => write!(f, "volume {op}"),
            Action::Spawn { command } => write!(f, "spawn {command}"),
            Action::ReloadConfig => f.write_str("reload"),
            Action::Quit => f.write_str("quit"),
        }
    }
}

impl FromStr for Action {
    type Err = ActionParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Action::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_round_trips_through_text() {
        let actions = vec![
            Action::Close,
            Action::Zoom { op: ZoomOp::In },
            Action::Zoom { op: ZoomOp::Out },
            Action::Zoom { op: ZoomOp::Reset },
            Action::ToggleInfinite,
            Action::Launcher,
            Action::SnapLayouts,
            Action::Keys,
            Action::Clipboard,
            Action::DesktopEdit,
            Action::Welcome,
            Action::Quiet {
                op: QuietOp::Toggle,
            },
            Action::Quiet { op: QuietOp::On },
            Action::Quiet { op: QuietOp::Off },
            Action::Quiet {
                op: QuietOp::For { minutes: 30 },
            },
            Action::Quiet {
                op: QuietOp::For { minutes: 120 },
            },
            Action::NightLight {
                op: NightLightOp::Toggle,
            },
            Action::NightLight {
                op: NightLightOp::On,
            },
            Action::NightLight {
                op: NightLightOp::Off,
            },
            Action::NightLight {
                op: NightLightOp::Auto,
            },
            Action::TaskView,
            Action::ToggleMenu,
            Action::Larry {
                op: LarryOp::Toggle,
            },
            Action::Larry { op: LarryOp::Open },
            Action::Larry { op: LarryOp::Chat },
            Action::Larry { op: LarryOp::Close },
            Action::Larry {
                op: LarryOp::Pet(PetAcao::Alternar),
            },
            Action::Larry {
                op: LarryOp::Pet(PetAcao::Guardar),
            },
            Action::Larry {
                op: LarryOp::Pet(PetAcao::Soltar),
            },
            Action::EditMenu,
            Action::OrbMenu,
            Action::WallpaperPicker,
            Action::SetWallpaper {
                path: "~/Imagens/Wallpapers/mar.jpg".to_string(),
            },
            Action::Rice {
                op: RiceOp::Apply {
                    name: "veyron-noir".to_string(),
                },
            },
            Action::Rice { op: RiceOp::Next },
            Action::Rice { op: RiceOp::Random },
            Action::Rice { op: RiceOp::Undo },
            Action::Rice {
                op: RiceOp::Save {
                    name: "Minha praia".to_string(),
                },
            },
            Action::Notify {
                title: "Hello".to_string(),
                body: None,
            },
            Action::Notify {
                title: "Build finished".to_string(),
                body: Some("3 warnings".to_string()),
            },
            Action::CanvasPan { dx: 40, dy: -20 },
            Action::Focus {
                direction: Direction::Left,
            },
            Action::Move {
                direction: Direction::Down,
            },
            Action::MoveFloating {
                direction: Direction::Right,
                delta: 32,
            },
            Action::ColumnWidth { delta: -10 },
            Action::ColumnWidth { delta: 25 },
            Action::Resize {
                axis: ResizeAxis::Height,
                delta: 32,
            },
            Action::Workspace { index: 3 },
            Action::WorkspaceNavigate {
                direction: Direction::Up,
            },
            Action::MoveToWorkspace {
                direction: Direction::Right,
            },
            Action::WorkspaceNext,
            Action::WorkspacePrev,
            Action::OutputFocus {
                direction: Direction::Right,
            },
            Action::MoveToOutput {
                direction: Direction::Left,
            },
            Action::WorkspaceToOutput {
                direction: Direction::Up,
            },
            Action::Profile {
                name: "coding".into(),
            },
            Action::Layout {
                kind: LayoutKind::Dwindle,
            },
            Action::Layout {
                kind: LayoutKind::Auto,
            },
            Action::LayoutNext,
            Action::ToggleScratchpad,
            Action::Minimize,
            Action::ToggleFullscreen,
            Action::ToggleFloating,
            Action::OrbitFocus,
            Action::OrbitMode,
            Action::CenterColumn,
            Action::Snap {
                zone: SnapZone::LeftThird,
            },
            Action::Snap {
                zone: SnapZone::Maximize,
            },
            Action::Pip {
                corner: PipCorner::BottomRight,
            },
            Action::Pip {
                corner: PipCorner::TopLeft,
            },
            Action::FocusPrevious,
            Action::GroupToggle,
            Action::GroupCycle { delta: 1 },
            Action::GroupCycle { delta: -1 },
            Action::FocusCycle { delta: 1 },
            Action::FocusCycle { delta: -1 },
            Action::MoveToWorkspaceIndex { index: 3 },
            Action::CenterFloating,
            Action::TogglePin,
            Action::ToggleMaximize,
            Action::Mark { name: "web".into() },
            Action::Unmark { name: None },
            Action::Unmark {
                name: Some("web".into()),
            },
            Action::FocusMark { name: "web".into() },
            Action::Gaps { delta: -4 },
            Action::Opacity { delta: 10 },
            Action::Theme {
                op: ThemeOp::Toggle,
            },
            Action::Theme {
                op: ThemeOp::Mode {
                    mode: ThemeMode::Light,
                },
            },
            Action::Theme {
                op: ThemeOp::Seed {
                    seed: "#0061a4".into(),
                },
            },
            Action::Theme {
                op: ThemeOp::NextPreset,
            },
            Action::Theme {
                op: ThemeOp::Variant {
                    variant: "vibrant".into(),
                },
            },
            Action::Theme {
                op: ThemeOp::NextVariant,
            },
            Action::Theme {
                op: ThemeOp::Design {
                    design: "glass".into(),
                },
            },
            Action::Theme {
                op: ThemeOp::NextDesign,
            },
            Action::Terminal,
            Action::Volume { op: VolumeOp::Up },
            Action::Volume { op: VolumeOp::Down },
            Action::Volume { op: VolumeOp::Mute },
            Action::Spawn {
                command: "alacritty --class veyron".into(),
            },
            Action::ReloadConfig,
            Action::Quit,
        ];

        for action in actions {
            let text = action.to_string();
            assert_eq!(Action::parse(&text).as_ref(), Ok(&action), "text: {text}");
        }
    }

    #[test]
    fn aliases_and_directions_are_accepted() {
        assert_eq!(
            Action::parse("focus h"),
            Ok(Action::Focus {
                direction: Direction::Left
            })
        );
        assert_eq!(Action::parse("FOCUS   LEFT"), Action::parse("focus left"));
        assert_eq!(
            Action::parse("exec foot"),
            Ok(Action::Spawn {
                command: "foot".into()
            })
        );
    }

    #[test]
    fn workspace_actions_accept_spatial_directions() {
        assert_eq!(
            Action::parse("workspace up"),
            Ok(Action::WorkspaceNavigate {
                direction: Direction::Up,
            })
        );
        assert_eq!(
            Action::parse("move-workspace down"),
            Ok(Action::MoveToWorkspace {
                direction: Direction::Down,
            })
        );
        assert!(Action::parse("workspace north").is_err());
    }

    #[test]
    fn output_actions_require_a_direction() {
        assert_eq!(
            Action::parse("output right"),
            Ok(Action::OutputFocus {
                direction: Direction::Right,
            })
        );
        assert_eq!(
            Action::parse("move-output left"),
            Ok(Action::MoveToOutput {
                direction: Direction::Left,
            })
        );
        assert_eq!(
            Action::parse("workspace-output up"),
            Ok(Action::WorkspaceToOutput {
                direction: Direction::Up,
            })
        );
        assert!(Action::parse("output").is_err());
        assert!(Action::parse("output sideways").is_err());
    }

    #[test]
    fn profile_actions_need_exactly_one_name() {
        assert_eq!(
            Action::parse("profile media"),
            Ok(Action::Profile {
                name: "media".into()
            })
        );
        assert!(Action::parse("profile").is_err());
        assert!(Action::parse("profile two names").is_err());
    }

    #[test]
    fn profile_cycling_is_its_own_action() {
        assert_eq!(Action::parse("profile next"), Ok(Action::ProfileNext));
        assert_eq!(Action::parse("profile prev"), Ok(Action::ProfilePrev));
        assert_eq!(Action::ProfileNext.to_string(), "profile next");
        assert_eq!(Action::ProfilePrev.to_string(), "profile prev");
        assert_eq!(
            Action::parse("profile next").expect("parses").to_string(),
            "profile next",
            "the text form round-trips through the parser"
        );
    }

    #[test]
    fn floating_resize_actions_round_trip_and_reject_invalid_deltas() {
        let action = Action::Resize {
            axis: ResizeAxis::Width,
            delta: -32,
        };
        assert_eq!(Action::parse("resize width -32"), Ok(action.clone()));
        assert_eq!(action.to_string(), "resize width -32");
        assert!(Action::parse("resize width 0").is_err());
        assert!(Action::parse("resize depth 20").is_err());
    }

    #[test]
    fn floating_move_actions_reject_nonpositive_distances() {
        assert_eq!(
            Action::parse("move-floating left 24"),
            Ok(Action::MoveFloating {
                direction: Direction::Left,
                delta: 24,
            })
        );
        assert!(Action::parse("move-floating right 0").is_err());
        assert!(Action::parse("move-floating down -12").is_err());
    }

    #[test]
    fn layout_actions_accept_names_next_and_aliases() {
        assert_eq!(
            Action::parse("layout master-stack"),
            Ok(Action::Layout {
                kind: LayoutKind::MasterStack
            })
        );
        assert_eq!(
            Action::parse("layout scrolling"),
            Ok(Action::Layout {
                kind: LayoutKind::Scroll
            })
        );
        assert_eq!(Action::parse("layout next"), Ok(Action::LayoutNext));
        for kind in LayoutKind::SELECTABLE {
            assert_eq!(
                Action::parse(&format!("set-layout {kind}")),
                Ok(Action::Layout { kind })
            );
        }
        assert_eq!(
            Action::parse("layout float"),
            Ok(Action::Layout {
                kind: LayoutKind::Floating
            })
        );
        assert!(Action::parse("layout spiral-ish").is_err());
        assert!(Action::parse("scratchpad now").is_err());
    }

    #[test]
    fn rejects_malformed_actions() {
        for text in [
            "",
            "focus",
            "focus sideways",
            "workspace 0",
            "spawn",
            "volume",
            "volume louder",
            "quit now",
            "nope",
        ] {
            assert!(Action::parse(text).is_err(), "should reject '{text}'");
        }
    }

    #[test]
    fn serde_representation_matches_the_documented_shape() {
        let action = Action::Focus {
            direction: Direction::Right,
        };
        let json = serde_json::to_string(&action).unwrap_or_default();
        assert_eq!(json, "{\"action\":\"focus\",\"direction\":\"right\"}");
        assert_eq!(
            serde_json::from_str::<Action>("{\"action\":\"quit\"}").ok(),
            Some(Action::Quit)
        );
    }
}

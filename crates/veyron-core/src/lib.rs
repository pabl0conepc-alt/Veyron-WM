//! VEYRON WM — compositor-independent window management core.
//!
//! The crate is deliberately free of Wayland, GPU and OS dependencies. It owns
//! the parts of the compositor where mistakes are expensive to debug — layout
//! math, workspace state, focus, configuration — so those parts can be verified
//! with plain unit tests.
//!
//! Layering:
//!
//! ```text
//! veyron (smithay, wayland)  ->  veyron-core (this crate)
//!         protocol, input,          layout, workspaces,
//!         rendering, IPC            focus, config, actions
//! ```
//!
//! The core never allocates a window by itself: the compositor reports windows
//! appearing and disappearing and forwards actions, then renders the
//! [`wm::Snapshot`] it gets back.

#![forbid(unsafe_code)]

pub mod action;
pub mod bsp;
pub mod camera;
pub mod canvas;
pub mod config;
pub mod describe;
pub mod geometry;
pub mod gesture;
pub mod groups;
pub mod hotcorner;
pub mod input;
pub mod launcher;
pub mod layout;
pub mod logo;
pub mod motion;
pub mod orbit;
#[cfg(feature = "overview")]
pub mod overview;
pub mod profiles;
#[cfg(feature = "rice")]
pub mod rice;
pub mod rules;
#[cfg(feature = "session")]
pub mod session;
pub mod smart;
pub mod snap;
pub mod theme;
pub mod tiling;
pub mod window;
pub mod wm;

pub use action::{
    Action, ActionParseError, Direction, LarryOp, NightLightOp, PetAcao, QuietOp, ResizeAxis,
    RiceOp, ThemeOp, VolumeOp, ZoomOp,
};
pub use camera::Camera;
pub use config::{
    kelvin_to_rgb, AudioBackend, Behavior, Binding, Config, ConfigError, ConfigWarning,
    CustomWidget, DesktopConfig, DesktopWidget, MenuConfig, MenuMode, Modifiers, NightLightConfig,
    OrbConfig, OrbItem, OsdConfig, OsdStyle, ShellConfig, ShellStyle, SphereStyle, TaskbarAlign,
    WallpaperConfig, WidgetKind, WidgetStyle, WorkspacePreset, WALLPAPER_SHADERS,
};
pub use geometry::{Insets, Point, Rect, ResizeEdges, Size};
pub use gesture::SwipeTracker;
pub use groups::{GroupId, GroupSet, WindowGroup};
pub use hotcorner::{Corner, HotCorners};
pub use input::InputConfig;
pub use launcher::{best_match, parse_entry, pick_terminal, split_exec, DesktopEntry};
pub use layout::{CenterFocusedColumn, LayoutConfig, Placement, ScrollLayout};
pub use motion::{
    workspace_slide, Animator, Easing, MotionConfig, RectAnimator, Spring, SpringConfig,
};
#[cfg(feature = "overview")]
pub use overview::{Overview, OverviewTile, OverviewWindow};
pub use profiles::{LayoutPatch, MotionPatch, Profile, Profiles};
pub use rules::{Glob, RuleSet, WindowPolicy, WindowRule};
#[cfg(feature = "session")]
pub use session::{Session, WindowRecord};
pub use smart::{Affinities, Affinity};
pub use snap::{PipCorner, SnapZone};
pub use theme::{Design, Palette, ThemeConfig, ThemeMode};
pub use tiling::{arrange, smart_gap, LayoutKind};
pub use window::{NewWindow, Window, WindowId};
pub use wm::{Effects, OutputState, PlacementInfo, Snapshot, Wm, Workspace, WorkspacePosition};

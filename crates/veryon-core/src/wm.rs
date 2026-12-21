//! The window manager state machine.
//!
//! [`Wm`] owns outputs, workspaces, window metadata and the tiling layout. It is
//! a pure state machine: it takes protocol-neutral inputs (windows appearing or
//! disappearing, [`Action`]s) and produces a [`Snapshot`] describing exactly
//! where every window must be drawn. The compositor is responsible for turning
//! that snapshot into Wayland configures, input focus and rendering.
//!
//! Keeping this split strict means window management policy can be unit tested
//! with no GPU, no display server and no Wayland clients.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    action::{Action, Direction, ResizeAxis},
    config::Config,
    geometry::{Insets, Point, Rect, ResizeEdges, Size},
    groups::{GroupId, GroupSet},
    layout::{default_floating_size, viewport_for, LayoutConfig, Placement, ScrollLayout},
    rules::WindowPolicy,
    snap::{PipCorner, SnapZone},
    tiling::{arrange, smart_gap, LayoutKind},
    window::{NewWindow, Window, WindowId},
};

/// How many windows smart focus remembers for `focus previous`.
const FOCUS_HISTORY_LIMIT: usize = 32;

/// Highest workspace index (0-based) that `workspace <n>` and
/// `move-to-workspace <n>` create on demand. Every workspace up to the index is
/// created, so an unbounded index from IPC or a binding would exhaust memory.
const MAX_INDEXED_WORKSPACES: usize = 1024;

/// Smallest size a resize gives a window that does not state a minimum.
const MIN_FLOATING_SIZE: Size = Size { w: 64, h: 48 };

/// A workspace is one scrollable strip plus its floating layer.
#[derive(Debug, Clone)]
pub struct Workspace {
    name: String,
    position: WorkspacePosition,
    layout: ScrollLayout,
    /// Layout selected for this workspace. `Auto` is resolved per window count.
    layout_mode: LayoutKind,
    floating: Vec<WindowId>,
    focused_floating: Option<WindowId>,
    fullscreen: Option<WindowId>,
    /// Split tree of [`LayoutKind::Tree`] (Hyprland-style, pointer driven).
    tree: crate::bsp::SplitTree,
    /// Tiling layout to return to when the infinite canvas is turned off.
    previous_layout: Option<LayoutKind>,
    /// State of the dynamic canvas ([`LayoutKind::Orbit`]).
    orbit: crate::orbit::Orbit,
}

impl Workspace {
    fn new(
        name: String,
        position: WorkspacePosition,
        config: &crate::layout::LayoutConfig,
        viewport: Rect,
    ) -> Self {
        Self {
            name,
            position,
            layout: ScrollLayout::new(config.clone(), viewport),
            layout_mode: config.mode,
            floating: Vec::new(),
            focused_floating: None,
            fullscreen: None,
            tree: crate::bsp::SplitTree::default(),
            previous_layout: None,
            orbit: crate::orbit::Orbit::default(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn position(&self) -> WorkspacePosition {
        self.position
    }

    pub fn layout(&self) -> &ScrollLayout {
        &self.layout
    }

    /// Layout explicitly selected for this workspace.
    pub fn layout_mode(&self) -> LayoutKind {
        self.layout_mode
    }

    /// Layout actually used for the current window count (`Auto` resolved).
    pub fn effective_layout(&self) -> LayoutKind {
        self.layout_mode.effective(self.layout.window_count())
    }

    /// The dynamic canvas state, used or not.
    pub fn orbit(&self) -> &crate::orbit::Orbit {
        &self.orbit
    }

    pub fn floating_windows(&self) -> &[WindowId] {
        &self.floating
    }

    /// The focused window of this workspace, taking fullscreen and floating
    /// layers into account.
    pub fn focused_window(&self) -> Option<WindowId> {
        self.fullscreen
            .or(self.focused_floating)
            .or_else(|| self.layout.focused_window())
    }
}

/// Sparse signed coordinates for an infinite desktop workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspacePosition {
    pub x: i64,
    pub y: i64,
}

impl WorkspacePosition {
    fn offset(self, direction: crate::action::Direction) -> Option<Self> {
        use crate::action::Direction;
        let (dx, dy) = match direction {
            Direction::Left => (-1, 0),
            Direction::Right => (1, 0),
            Direction::Up => (0, -1),
            Direction::Down => (0, 1),
        };
        Some(Self {
            x: self.x.checked_add(dx)?,
            y: self.y.checked_add(dy)?,
        })
    }
}

/// One output (monitor) and the workspaces it shows.
#[derive(Debug, Clone)]
pub struct OutputState {
    name: String,
    rect: Rect,
    /// Edges claimed by panels and docks (layer-shell exclusive zones), which
    /// tiled and floating windows stay clear of.
    reserved: Insets,
    workspaces: Vec<Workspace>,
    workspace_indices: HashMap<WorkspacePosition, usize>,
    /// Named workspaces, including the default numeric names.
    names: HashMap<String, usize>,
    active: usize,
}

impl OutputState {
    fn new(name: String, rect: Rect, workspace: Workspace) -> Self {
        Self {
            name,
            rect,
            reserved: Insets::ZERO,
            workspaces: vec![workspace],
            workspace_indices: HashMap::from([(WorkspacePosition::default(), 0)]),
            names: HashMap::from([("1".to_string(), 0)]),
            active: 0,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The whole output; fullscreen windows cover all of it.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The output minus the edges reserved by panels.
    pub fn usable_area(&self) -> Rect {
        self.reserved.shrink(self.rect)
    }

    /// Where windows are laid out: the usable area inside the outer margin.
    fn viewport(&self, config: &LayoutConfig) -> Rect {
        viewport_for(self.usable_area(), config)
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn active_workspace_index(&self) -> usize {
        self.active
    }

    pub fn active_workspace_position(&self) -> WorkspacePosition {
        self.active_workspace().position
    }

    pub fn active_workspace(&self) -> &Workspace {
        &self.workspaces[self.active]
    }

    /// Zero-based index of a workspace by name.
    pub fn workspace_index_by_name(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }
}

/// Side effects the compositor has to carry out after an action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects {
    /// Window geometry or stacking may have changed.
    pub layout_changed: bool,
    /// Keyboard focus must be moved.
    pub focus_changed: bool,
    /// The visible workspace changed.
    pub workspace_changed: bool,
    /// The configuration should be re-read from disk.
    pub reload_config: bool,
    /// The compositor should exit.
    pub quit: bool,
    /// Ask this window's client to close; removal happens when the client
    /// destroys the surface.
    pub close_requested: Option<WindowId>,
    /// Shell commands to run.
    pub spawn: Vec<String>,
    /// The theme changed: borders must be recoloured and colours re-exported.
    pub theme_changed: bool,
    /// Open the preferred terminal emulator.
    pub spawn_terminal: bool,
    /// Open the app launcher, or close it when it is open.
    pub toggle_launcher: bool,
    /// Open or close the snap layouts.
    pub snap_layouts: bool,
    /// Open or close the shortcut sheet.
    pub keys: bool,
    /// Open or close the clipboard history.
    pub clipboard: bool,
    /// Start or end editing the desktop widgets.
    pub desktop_edit: bool,
    /// Show the welcome screen.
    pub welcome: bool,
    /// Change do not disturb.
    pub quiet: Option<crate::action::QuietOp>,
    /// Change the night light.
    pub night_light: Option<crate::action::NightLightOp>,
    /// Open or close the task view.
    pub task_view: bool,
    /// Open, close or switch the Larry sidebar.
    pub larry: Option<crate::action::LarryOp>,
    /// Open or fold Veryon's menu.
    pub toggle_menu: bool,
    /// Enter or leave the menu's edit mode.
    pub edit_menu: bool,
    /// Open or close the sphere's second menu (full edition).
    pub orb_menu: bool,
    /// Open or close the wallpaper picker.
    pub wallpaper_picker: bool,
    /// Show this picture as the wallpaper.
    pub wallpaper: Option<String>,
    /// Apply, cycle, undo or save a rice; the compositor owns the file.
    pub rice: Option<crate::action::RiceOp>,
    /// Zoom the view; the compositor owns the zoom level.
    pub zoom: Option<crate::action::ZoomOp>,
    /// Show a notification: title and optional description.
    pub notify: Option<(String, Option<String>)>,
    /// Change the output volume; the compositor talks to the sound server.
    pub volume: Option<crate::action::VolumeOp>,
}

impl Effects {
    /// Whether the frame needs to be redrawn.
    pub fn needs_redraw(&self) -> bool {
        self.layout_changed
            || self.focus_changed
            || self.workspace_changed
            || self.theme_changed
            || self.zoom.is_some()
    }
}

/// Where a window is placed in the current frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacementInfo {
    pub window: WindowId,
    pub rect: Rect,
    pub floating: bool,
    pub fullscreen: bool,
    /// Opacity requested for this window by its rules.
    pub opacity: f32,
    /// Whether the renderer should blur behind this window.
    pub blur: bool,
    /// Whether this window's transitions should be animated.
    pub animate: bool,
    /// Whether the window is docked in a picture-in-picture corner.
    pub pip: bool,
    /// Where the window is drawn when that differs from `rect`: the dynamic
    /// canvas configures every window at `rect` and draws it scaled into
    /// this rectangle (with `rect`'s proportions).
    pub shown: Option<Rect>,
}

/// Everything the compositor needs to draw one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Full output rectangle, used to clear the frame and covered by a
    /// fullscreen window.
    pub output: Rect,
    /// Name of the output this frame belongs to.
    pub output_name: String,
    /// Index of the output in [`Wm::outputs`].
    pub output_index: usize,
    /// Area tiled and floating windows are laid out in: the output minus
    /// panel exclusive zones, inside the configured outer margin.
    pub viewport: Rect,
    pub workspace: String,
    pub workspace_index: usize,
    pub workspace_count: usize,
    /// Signed 2D coordinate on the sparse infinite desktop.
    pub workspace_position: WorkspacePosition,
    /// Resolved tiling layout of the active workspace.
    pub layout: LayoutKind,
    /// Effective inner gap in logical pixels (smart gaps applied).
    pub gap: i32,
    pub columns: usize,
    pub scroll: f64,
    pub focused: Option<WindowId>,
    /// Tiled windows in strip order, then floating windows, then fullscreen.
    pub placements: Vec<PlacementInfo>,
}

impl Snapshot {
    pub fn placement_of(&self, window: WindowId) -> Option<PlacementInfo> {
        self.placements
            .iter()
            .find(|placement| placement.window == window)
            .copied()
    }

    /// Windows visible on the current workspace, in draw order.
    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.placements.iter().map(|placement| placement.window)
    }

    pub fn is_floating(&self, window: WindowId) -> bool {
        self.placement_of(window)
            .map(|placement| placement.floating)
            .unwrap_or(false)
    }

    pub fn is_fullscreen(&self, window: WindowId) -> bool {
        self.placement_of(window)
            .map(|placement| placement.fullscreen)
            .unwrap_or(false)
    }
}

/// Name of the workspace toggled by `workspace special`.
const SPECIAL_WORKSPACE: &str = "special";

/// The Veryon window manager.
#[derive(Debug)]
pub struct Wm {
    config: Config,
    windows: HashMap<WindowId, Window>,
    outputs: Vec<OutputState>,
    active_output: usize,
    next_id: u64,
    /// Windows parked in the scratchpad layer.
    scratchpad: Vec<WindowId>,
    /// Minimized windows: out of every workspace until focused again.
    minimized: Vec<WindowId>,
    /// Last floating geometry per app id, used by window memory.
    remembered: HashMap<String, Rect>,
    /// Window groups.
    groups: GroupSet,
    /// Recently focused windows, oldest first, used by smart focus.
    focus_history: Vec<WindowId>,
    /// Picture-in-picture corner and the geometry restored when it is turned
    /// off, per window.
    pip: HashMap<WindowId, (PipCorner, Rect)>,
    /// Profile applied most recently, if any.
    active_profile: Option<String>,
    /// Workspace the scratch workspace was opened from.
    special_return: Option<usize>,
    /// Learned app -> output/workspace placement (smart workspace).
    affinities: crate::smart::Affinities,
    /// Pinned floating windows; they follow the active workspace of their
    /// output.
    sticky: Vec<WindowId>,
    /// Named windows for `focus-mark`.
    marks: std::collections::BTreeMap<String, WindowId>,
    /// Maximized windows and the floating rectangle to restore, or `None`
    /// when they were tiled before.
    maximized: HashMap<WindowId, Option<Rect>>,
    /// Pointer position over the windows (canvas coordinates), where the
    /// tree layout splits and the infinite canvas opens new windows.
    pointer_hint: Option<Point>,
}

impl Wm {
    /// Create a window manager with a single output and a single workspace.
    pub fn new(config: Config, output_name: impl Into<String>, size: Size) -> Self {
        let rect = Rect::from_size(size);
        let viewport = viewport_for(rect, &config.layout);
        let workspace = Workspace::new(
            "1".to_string(),
            WorkspacePosition::default(),
            &config.layout,
            viewport,
        );
        let mut wm = Self {
            config,
            windows: HashMap::new(),
            outputs: vec![OutputState::new(output_name.into(), rect, workspace)],
            active_output: 0,
            next_id: 0,
            scratchpad: Vec::new(),
            minimized: Vec::new(),
            remembered: HashMap::new(),
            groups: GroupSet::new(),
            focus_history: Vec::new(),
            pip: HashMap::new(),
            active_profile: None,
            special_return: None,
            affinities: crate::smart::Affinities::new(),
            sticky: Vec::new(),
            marks: Default::default(),
            maximized: HashMap::new(),
            pointer_hint: None,
        };
        if let Some(name) = wm.config.default_profile.clone() {
            wm.apply_profile(&name);
        }
        wm.apply_workspace_presets();
        wm
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Apply a new configuration, keeping window and workspace state.
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
        for index in 0..self.outputs.len() {
            let viewport = self.viewport_of(index);
            for workspace in &mut self.outputs[index].workspaces {
                workspace.layout.set_config(self.config.layout.clone());
                workspace.layout.set_viewport(viewport);
            }
        }
        if self
            .active_profile
            .as_deref()
            .is_some_and(|name| self.config.profiles.get(name).is_none())
        {
            self.active_profile = None;
        }
        self.clamp_floating_windows();
        self.refresh_tiled_rects();
        self.apply_workspace_presets();
    }

    /// Name of the profile applied most recently, if any.
    pub fn active_profile(&self) -> Option<&str> {
        self.active_profile.as_deref()
    }

    /// Apply a named profile: its layout patch replaces the matching layout
    /// fields, its motion patch the matching motion fields, and a `mode` in the
    /// patch also selects that layout for every workspace.
    ///
    /// Returns `false` for an unknown name or a patch that would leave the
    /// layout or motion configuration invalid; nothing changes in that case.
    pub fn apply_profile(&mut self, name: &str) -> bool {
        let Some(profile) = self.config.profiles.get(name).cloned() else {
            return false;
        };

        let mut layout = self.config.layout.clone();
        profile.layout.apply(&mut layout);
        if layout.validate().is_err() {
            return false;
        }
        let mut motion = self.config.motion;
        profile.motion.apply(&mut motion);
        if motion.validate().is_err() {
            return false;
        }

        self.config.layout = layout;
        self.config.motion = motion;
        self.active_profile = Some(name.to_string());

        for index in 0..self.outputs.len() {
            let viewport = self.viewport_of(index);
            for workspace in &mut self.outputs[index].workspaces {
                workspace.layout.set_config(self.config.layout.clone());
                workspace.layout.set_viewport(viewport);
            }
        }
        if let Some(mode) = profile.layout.mode {
            for output_index in 0..self.outputs.len() {
                for workspace_index in 0..self.outputs[output_index].workspaces.len() {
                    self.set_workspace_layout(output_index, workspace_index, mode);
                }
            }
        }

        self.clamp_floating_windows();
        self.refresh_tiled_rects();
        true
    }

    pub fn outputs(&self) -> &[OutputState] {
        &self.outputs
    }

    pub fn active_output(&self) -> &OutputState {
        &self.outputs[self.active_output]
    }

    pub fn active_output_index(&self) -> usize {
        self.active_output
    }

    /// Index of an output by name, in compositor order.
    pub fn output_index(&self, name: &str) -> Option<usize> {
        self.outputs.iter().position(|output| output.name == name)
    }

    /// One output by name.
    pub fn output(&self, name: &str) -> Option<&OutputState> {
        let index = self.output_index(name)?;
        self.outputs.get(index)
    }

    /// Usable area of one output: clear of panel exclusive zones and inside
    /// the configured outer margin.
    pub fn viewport_of(&self, output_index: usize) -> Rect {
        match self.outputs.get(output_index) {
            Some(output) => output.viewport(&self.config.layout),
            None => Rect::ZERO,
        }
    }

    /// Usable area of the active output.
    pub fn viewport(&self) -> Rect {
        self.viewport_of(self.active_output)
    }

    /// Register a new output and give it a first workspace.
    ///
    /// A hot-plugged monitor never steals focus: it is added with workspace
    /// `1` and the active output keeps its workspaces. Returns the index of the
    /// new output, or `None` for a duplicate name or an empty rectangle.
    pub fn add_output(&mut self, name: impl Into<String>, rect: Rect) -> Option<usize> {
        let name = name.into();
        if name.trim().is_empty() || rect.is_empty() || self.output_index(&name).is_some() {
            return None;
        }
        let viewport = viewport_for(rect, &self.config.layout);
        let index = self.outputs.len();
        let workspace = Workspace::new(
            "1".to_string(),
            WorkspacePosition::default(),
            &self.config.layout,
            viewport,
        );
        self.outputs.push(OutputState::new(name, rect, workspace));
        Some(index)
    }

    /// Unplug an output.
    ///
    /// Its windows are migrated to the active workspace of the output that
    /// stays active, floating windows are clamped into that output's viewport
    /// and picture-in-picture windows are re-docked to the same corner. The
    /// last remaining output is never removed. Returns whether the output went
    /// away.
    pub fn remove_output(&mut self, name: &str) -> bool {
        let Some(index) = self.output_index(name) else {
            return false;
        };
        if self.outputs.len() <= 1 {
            return false;
        }

        let mut tiled = Vec::new();
        let mut floating = Vec::new();
        for workspace in &self.outputs[index].workspaces {
            tiled.extend(workspace.layout.order());
            floating.extend(workspace.floating.iter().copied());
        }
        let moved_windows: Vec<_> = tiled.iter().chain(&floating).copied().collect();

        let removed_active = self.active_output == index;
        self.outputs.remove(index);
        if removed_active {
            self.active_output = index.min(self.outputs.len() - 1);
        } else if self.active_output > index {
            self.active_output -= 1;
        }

        let output_index = self.active_output;
        let workspace_index = self.outputs[output_index].active;
        let viewport = self.viewport();
        for id in &tiled {
            self.outputs[output_index].workspaces[workspace_index]
                .layout
                .insert_window(*id);
        }
        for id in &floating {
            if let Some(window) = self.windows.get(id) {
                if let Some((corner, _)) = self.pip.get(id).copied() {
                    let rect = corner.rect(viewport, crate::snap::DEFAULT_PIP_RATIO, 0);
                    if let Some(window) = self.windows.get_mut(id) {
                        window.set_floating_rect(rect);
                    }
                } else {
                    let rect = clamp_into(window.floating_rect(), viewport);
                    if let Some(window) = self.windows.get_mut(id) {
                        window.set_floating_rect(rect);
                    }
                }
            }
            let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
            workspace.floating.retain(|window| window != id);
            workspace.floating.push(*id);
            workspace.focused_floating = Some(*id);
        }

        // The removed output took its workspaces with it, so affinity entries
        // pointing at them can never be placed again.
        let known: Vec<(String, String)> = self
            .outputs
            .iter()
            .flat_map(|output| {
                output
                    .workspaces
                    .iter()
                    .map(move |workspace| (output.name.clone(), workspace.name.clone()))
            })
            .collect();
        self.affinities.retain_workspaces(|output, workspace| {
            known
                .iter()
                .any(|(name, label)| name == output && label == workspace)
        });

        self.clamp_floating_windows();
        for id in moved_windows {
            self.note_affinity(id);
        }

        self.refresh_tiled_rects();
        self.note_focus();
        true
    }

    /// Make an output the one that receives focus and new windows.
    pub fn focus_output(&mut self, index: usize) -> bool {
        if index >= self.outputs.len() || index == self.active_output {
            return false;
        }
        self.active_output = index;
        self.note_focus();
        true
    }

    /// The output that lies in `direction` from the active one.
    ///
    /// A candidate only counts when it sits beyond the active output's edge in
    /// that direction, so two monitors side by side are not also "above" each
    /// other. The closest one wins, with the cross-axis distance as a
    /// tie-break.
    pub fn adjacent_output(&self, direction: Direction) -> Option<usize> {
        let origin = self.outputs[self.active_output].rect;
        let mut best: Option<((i64, i64), usize)> = None;
        for (index, output) in self.outputs.iter().enumerate() {
            if index == self.active_output {
                continue;
            }
            let rect = output.rect;
            let (along, across) = match direction {
                Direction::Left if rect.right() <= origin.x => (
                    i64::from(origin.x) - i64::from(rect.right()),
                    axis_distance(rect, origin, true),
                ),
                Direction::Right if rect.x >= origin.right() => (
                    i64::from(rect.x) - i64::from(origin.right()),
                    axis_distance(rect, origin, true),
                ),
                Direction::Up if rect.bottom() <= origin.y => (
                    i64::from(origin.y) - i64::from(rect.bottom()),
                    axis_distance(rect, origin, false),
                ),
                Direction::Down if rect.y >= origin.bottom() => (
                    i64::from(rect.y) - i64::from(origin.bottom()),
                    axis_distance(rect, origin, false),
                ),
                _ => continue,
            };
            let score = (along, across);
            if best.is_none_or(|(current, _)| score < current) {
                best = Some((score, index));
            }
        }
        best.map(|(_, index)| index)
    }

    /// Move focus to the output in `direction`, if there is one.
    pub fn focus_output_direction(&mut self, direction: Direction) -> bool {
        match self.adjacent_output(direction) {
            Some(index) => self.focus_output(index),
            None => false,
        }
    }

    /// Move the focused window to another output's active workspace, keeping its
    /// floating/fullscreen state and keeping a floating window inside the new
    /// viewport. Focus follows the window.
    pub fn move_focused_to_output(&mut self, index: usize) -> bool {
        if index >= self.outputs.len() {
            return false;
        }
        let Some(id) = self.focused_window() else {
            return false;
        };
        let Some((source_output, source_workspace, floating)) = self.locate(id) else {
            return false;
        };
        if source_output == index {
            return false;
        }

        let fullscreen =
            self.outputs[source_output].workspaces[source_workspace].fullscreen == Some(id);
        let destination_workspace = self.outputs[index].active;
        if fullscreen
            && self.outputs[index].workspaces[destination_workspace]
                .fullscreen
                .is_some()
        {
            return false;
        }

        let source = &mut self.outputs[source_output].workspaces[source_workspace];
        source.layout.remove_window(id);
        source.floating.retain(|window| *window != id);
        if source.focused_floating == Some(id) {
            source.focused_floating = None;
        }
        if source.fullscreen == Some(id) {
            source.fullscreen = None;
        }

        let viewport = self.viewport_of(index);
        if floating {
            let rect = match self.pip.get(&id).copied() {
                Some((corner, _)) => corner.rect(viewport, crate::snap::DEFAULT_PIP_RATIO, 0),
                None => self
                    .windows
                    .get(&id)
                    .map(|window| clamp_into(window.floating_rect(), viewport))
                    .unwrap_or_else(|| viewport.centered(default_floating_size(viewport))),
            };
            if let Some(window) = self.windows.get_mut(&id) {
                window.set_floating_rect(rect);
            }
        }

        let destination = &mut self.outputs[index].workspaces[destination_workspace];
        if floating {
            destination.floating.push(id);
            destination.focused_floating = Some(id);
        } else {
            destination.focused_floating = None;
            destination.layout.insert_window(id);
        }
        if fullscreen {
            destination.fullscreen = Some(id);
        }

        self.active_output = index;
        // A tiled window landing on a floating workspace is drawn at its
        // floating geometry, which still belongs to the old output.
        self.clamp_floating_windows();
        self.refresh_tiled_rects();
        self.note_focus();
        self.note_affinity(id);
        true
    }

    /// Move the whole active workspace, including its windows, to another
    /// output and follow it there.
    ///
    /// Refuses when the target already has a workspace with that name or when
    /// the source output would be left without any workspace.
    pub fn move_active_workspace_to_output(&mut self, index: usize) -> bool {
        if index >= self.outputs.len() {
            return false;
        }
        let source_output = self.active_output;
        if source_output == index || self.outputs[source_output].workspaces.len() <= 1 {
            return false;
        }
        let source_workspace = self.outputs[source_output].active;
        let name = self.outputs[source_output].workspaces[source_workspace]
            .name
            .clone();
        if self.outputs[index].names.contains_key(&name) {
            return false;
        }

        let position = self.next_linear_position(index);
        let mut workspace = self.outputs[source_output]
            .workspaces
            .remove(source_workspace);
        let mut moved_windows = workspace.layout.order();
        moved_windows.extend(workspace.floating.iter().copied());
        workspace.position = position;
        let viewport = self.viewport_of(index);
        workspace.layout.set_viewport(viewport);

        let remaining = self.outputs[source_output].workspaces.len();
        if remaining > 0 {
            let active = source_workspace.min(remaining - 1);
            self.outputs[source_output].active = active;
        }
        self.rebuild_workspace_indices(source_output);

        let floating = workspace.floating.clone();
        self.outputs[index].workspaces.push(workspace);
        self.rebuild_workspace_indices(index);
        let destination = self.outputs[index].workspaces.len() - 1;
        self.outputs[index].active = destination;
        self.active_output = index;

        for id in floating {
            if self.windows.contains_key(&id) {
                self.clamp_window_into_viewport(id, index);
            }
        }

        self.refresh_tiled_rects();
        self.note_focus();
        for id in moved_windows {
            self.note_affinity(id);
        }
        true
    }

    /// Move the active workspace to the output in `direction`, if there is one.
    pub fn move_active_workspace_in_direction(&mut self, direction: Direction) -> bool {
        match self.adjacent_output(direction) {
            Some(index) => self.move_active_workspace_to_output(index),
            None => false,
        }
    }

    /// Move the focused window to the output in `direction`, if there is one.
    pub fn move_focused_in_direction(&mut self, direction: Direction) -> bool {
        match self.adjacent_output(direction) {
            Some(index) => self.move_focused_to_output(index),
            None => false,
        }
    }

    fn clamp_window_into_viewport(&mut self, id: WindowId, output_index: usize) {
        let viewport = self.viewport_of(output_index);
        let rect = match self.pip.get(&id).copied() {
            Some((corner, _)) => corner.rect(viewport, crate::snap::DEFAULT_PIP_RATIO, 0),
            None => match self.windows.get(&id) {
                Some(window) => clamp_into(window.floating_rect(), viewport),
                None => return,
            },
        };
        if let Some(window) = self.windows.get_mut(&id) {
            window.set_floating_rect(rect);
        }
    }

    fn rebuild_workspace_indices(&mut self, output_index: usize) {
        let output = &mut self.outputs[output_index];
        output.workspace_indices.clear();
        output.names.clear();
        for (index, workspace) in output.workspaces.iter().enumerate() {
            output.workspace_indices.insert(workspace.position, index);
            output.names.insert(workspace.name.clone(), index);
        }
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.values()
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// Windows parked in the scratchpad layer (visible or hidden).
    pub fn scratchpad_windows(&self) -> &[WindowId] {
        &self.scratchpad
    }

    pub fn workspace_count(&self) -> usize {
        self.active_output().workspaces.len()
    }

    pub fn focused_window(&self) -> Option<WindowId> {
        self.active_output().active_workspace().focused_window()
    }

    /// Create a managed window, applying its rules.
    ///
    /// Rules can make a window floating, give it opacity/blur, park it in the
    /// scratchpad, route it to a named workspace or switch that workspace to a
    /// layout. Without rules the window opens tiled on the active workspace,
    /// which is the original behaviour.
    pub fn create_window(&mut self, request: NewWindow) -> WindowId {
        self.create_window_in(request, None)
    }

    /// Create a window on an explicit workspace; `None` keeps the rule-driven
    /// routing (a rule-provided workspace, otherwise the active one). Session
    /// restore uses this and rules still apply.
    pub fn create_window_in(&mut self, request: NewWindow, workspace: Option<&str>) -> WindowId {
        self.next_id += 1;
        let id = WindowId(self.next_id);
        // A toplevel exists before its client announces anything, so the
        // compositor creates windows without an app id or title. Such a window
        // is not matched here; `set_window_identity` applies the rules once the
        // first commit delivers the client's identity.
        let named = !request.app_id.is_empty() || !request.title.is_empty();
        let policy = if named {
            self.config.rules.resolve(&request.app_id, &request.title)
        } else {
            WindowPolicy::default()
        };

        let app_id = request.app_id.clone();
        let mut window = Window::new(id, request);
        window.set_rules_applied(named);
        window.set_opacity(policy.opacity);
        window.set_blur(policy.blur);
        window.set_animate(policy.animate);
        // Every window gets a floating geometry up front: it is used when the
        // window floats, and on a workspace whose layout is `floating`.
        window.set_floating_rect(self.initial_floating_rect(
            self.active_output,
            &app_id,
            window.min_size(),
        ));
        if policy.floating {
            window.set_floating(true);
        }
        if policy.scratchpad {
            window.set_floating(true);
        }
        self.windows.insert(id, window);

        // A rule or an explicit session target wins; otherwise smart placement
        // fills the gap with the workspace this application already lives on.
        let requested = workspace
            .or(policy.workspace.as_deref())
            .map(str::to_string);
        let (output_index, target) = match requested {
            Some(name) => {
                let output_index = self.active_output;
                let target = self.find_or_create_named_workspace(output_index, &name);
                (output_index, target)
            }
            None => match self.smart_target(&app_id) {
                Some(target) => target,
                None => (self.active_output, self.outputs[self.active_output].active),
            },
        };
        let is_active = target == self.outputs[output_index].active;
        if let Some(kind) = policy.layout {
            self.set_workspace_layout(output_index, target, kind);
        }

        if policy.scratchpad {
            self.scratchpad.push(id);
            self.refresh_tiled_rects();
            self.note_focus();
            return id;
        }

        // The pointer only says something about the workspace on screen.
        let hint = self.pointer_hint.filter(|_| is_active);
        let viewport = self.viewport_of(output_index);
        let gap = self.config.layout.gap;
        if self.outputs[output_index].workspaces[target]
            .layout_mode
            .is_floating()
        {
            self.open_on_canvas(id, output_index, target, hint, gap);
        }
        let workspace = &mut self.outputs[output_index].workspaces[target];
        if policy.floating {
            workspace.floating.push(id);
            if is_active {
                workspace.focused_floating = Some(id);
            }
        } else {
            if is_active {
                workspace.focused_floating = None;
            }
            let previous = workspace.layout.focused_window();
            workspace.layout.insert_window(id);
            if workspace.layout_mode == LayoutKind::Tree {
                workspace.tree.insert(id, hint, previous, viewport, gap);
            }
        }

        self.refresh_tiled_rects();
        self.note_focus();
        self.note_affinity(id);
        id
    }

    /// Forget a window. Windows disappear when their surface is destroyed,
    /// including after a close request, so this is the single removal path.
    pub fn remove_window(&mut self, id: WindowId) -> bool {
        if self.windows.remove(&id).is_none() {
            return false;
        }
        self.scratchpad.retain(|window| *window != id);
        self.minimized.retain(|window| *window != id);
        self.pip.remove(&id);
        self.sticky.retain(|window| *window != id);
        self.marks.retain(|_, window| *window != id);
        self.maximized.remove(&id);
        self.focus_history.retain(|window| *window != id);
        for output in &mut self.outputs {
            for workspace in &mut output.workspaces {
                if workspace.fullscreen == Some(id) {
                    workspace.fullscreen = None;
                }
                if workspace.focused_floating == Some(id) {
                    workspace.focused_floating = None;
                }
                workspace.floating.retain(|window| *window != id);
                workspace.layout.remove_window(id);
                workspace.orbit.forget(id);
            }
        }
        self.refresh_tiled_rects();
        self.prune_groups();
        self.remove_empty_workspaces();
        true
    }

    /// Update the metadata a client announced for one of its windows.
    ///
    /// A toplevel exists before its client sends `set_app_id`/`set_title`, so
    /// the compositor learns the identity on the first commit and reports it
    /// here. The first non-empty identity applies the configured rules exactly
    /// once — opacity, blur, floating, scratchpad, workspace routing and
    /// layout — while later title changes only refresh the metadata.
    pub fn set_window_identity(&mut self, id: WindowId, app_id: &str, title: &str) -> Effects {
        let mut effects = Effects::default();
        let Some(window) = self.windows.get_mut(&id) else {
            return effects;
        };
        window.set_app_id(app_id.to_string());
        window.set_title(title.to_string());
        if (app_id.is_empty() && title.is_empty()) || window.rules_applied() {
            return effects;
        }
        window.set_rules_applied(true);

        let policy = self.config.rules.resolve(app_id, title);
        window.set_opacity(policy.opacity);
        window.set_blur(policy.blur);
        window.set_animate(policy.animate);

        if policy.scratchpad {
            self.park_window(id);
            effects.layout_changed = true;
            effects.focus_changed = true;
            return effects;
        }

        if policy.floating {
            let fallback = self
                .windows
                .get(&id)
                .map(Window::floating_rect)
                .unwrap_or(Rect::ZERO);
            let rect = self
                .remembered
                .get(app_id)
                .copied()
                .filter(|rect| !rect.is_empty())
                .unwrap_or(fallback);
            effects.layout_changed |= self.make_floating(id, rect);
        }

        if let Some(name) = policy.workspace.as_deref() {
            effects.layout_changed |= self.route_window(id, name);
        } else if let Some((output_index, workspace_index)) = self.smart_target(app_id) {
            effects.layout_changed |= self.place_window(id, output_index, workspace_index);
        }

        if let Some(kind) = policy.layout {
            if let Some((output_index, workspace_index, _)) = self.locate(id) {
                self.set_workspace_layout(output_index, workspace_index, kind);
                effects.layout_changed = true;
            }
        }

        // Created before its identity was known, a window landing untiled on
        // an infinite canvas takes the size remembered for its app now. It
        // stays where it opened (at the pointer, or beside a window there);
        // without a pointer it goes back where its app was last.
        if let Some((output_index, workspace_index, false)) = self.locate(id) {
            if self.outputs[output_index].workspaces[workspace_index]
                .layout_mode
                .is_floating()
            {
                let min_size = self.windows.get(&id).and_then(Window::min_size);
                let initial = self.initial_floating_rect(output_index, app_id, min_size);
                let size = initial.size();
                let remembered = self.remembered.contains_key(app_id);
                if self.pointer_hint.is_none() && remembered {
                    if let Some(window) = self.windows.get_mut(&id) {
                        if window.floating_rect() != initial {
                            window.set_floating_rect(initial);
                            effects.layout_changed = true;
                        }
                    }
                    if effects.layout_changed {
                        self.note_focus();
                    }
                    self.note_affinity(id);
                    return effects;
                }
                let before = self.windows.get(&id).map(Window::floating_rect);
                if let Some(before) = before {
                    let center = Point::new(before.x + before.w / 2, before.y + before.h / 2);
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.set_floating_rect(Rect::new(
                            center.x - size.w / 2,
                            center.y - size.h / 2,
                            size.w,
                            size.h,
                        ));
                    }
                    let gap = self.config.layout.gap;
                    self.open_on_canvas(id, output_index, workspace_index, Some(center), gap);
                    let after = self.windows.get(&id).map(Window::floating_rect);
                    effects.layout_changed |= after != Some(before);
                }
            }
        }

        if effects.layout_changed {
            self.note_focus();
        }
        self.note_affinity(id);
        effects
    }

    /// Move a window to the named workspace, creating it on demand. Returns
    /// whether the window changed workspace.
    fn route_window(&mut self, id: WindowId, name: &str) -> bool {
        let Some((output_index, _, _)) = self.locate(id) else {
            return false;
        };
        let target = self.find_or_create_named_workspace(output_index, name);
        self.place_window(id, output_index, target)
    }

    /// Move a window to an existing output and workspace. Returns whether it
    /// actually moved.
    fn place_window(&mut self, id: WindowId, output_index: usize, workspace_index: usize) -> bool {
        let Some((current_output, current_workspace, floating)) = self.locate(id) else {
            return false;
        };
        if current_output == output_index && current_workspace == workspace_index {
            return false;
        }
        self.detach_window(id);
        let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
        if floating {
            workspace.floating.push(id);
        } else {
            workspace.layout.insert_window(id);
        }
        self.refresh_tiled_rects();
        true
    }

    /// Output and workspace an application should open on, learned from where
    /// its windows already live. `None` when smart placement is disabled, the
    /// app is unknown, or the remembered places no longer exist.
    fn smart_target(&self, app_id: &str) -> Option<(usize, usize)> {
        // Smart placement belongs to the `session` feature; the lite build
        // never learns nor applies affinities.
        if !cfg!(feature = "session") || app_id.is_empty() || !self.config.behavior.smart_workspace
        {
            return None;
        }
        let affinity = self.affinities.get(app_id)?;
        let output_index = self.output_index(&affinity.output)?;
        let workspace_index = self
            .outputs
            .get(output_index)?
            .workspace_index_by_name(&affinity.workspace)?;
        Some((output_index, workspace_index))
    }

    /// Remember where a window lives so the next window of the same app opens
    /// there. Learning is unconditional; only `smart_target` reads the flag.
    fn note_affinity(&mut self, id: WindowId) {
        if !cfg!(feature = "session") {
            return;
        }
        let Some((output_index, workspace_index, _)) = self.locate(id) else {
            return;
        };
        let Some(app_id) = self
            .windows
            .get(&id)
            .map(|window| window.app_id().to_string())
        else {
            return;
        };
        let Some(output) = self.outputs.get(output_index) else {
            return;
        };
        let output_name = output.name.clone();
        let Some(workspace) = output.workspaces.get(workspace_index) else {
            return;
        };
        let workspace_name = workspace.name.clone();
        self.affinities
            .observe(&app_id, &output_name, &workspace_name);
    }

    /// Move every floating window of the active workspace together, stopping
    /// each window at the output edges (the "canvas" gesture). Returns whether
    /// any window moved.
    pub fn canvas_pan(&mut self, dx: i32, dy: i32) -> bool {
        if dx == 0 && dy == 0 {
            return false;
        }
        let viewport = self.viewport();
        let output_index = self.active_output;
        let workspace_index = self.outputs[output_index].active;
        let workspace = &self.outputs[output_index].workspaces[workspace_index];
        let mut ids = workspace.floating.clone();
        if workspace.layout_mode.is_floating() {
            ids.extend(workspace.layout.order());
        }
        let mut moved = false;
        for id in ids {
            let Some(window) = self.windows.get(&id) else {
                continue;
            };
            let rect = window.floating_rect();
            let max_x = (viewport.right() - rect.w).max(viewport.x);
            let max_y = (viewport.bottom() - rect.h).max(viewport.y);
            let next = Rect::new(
                rect.x.saturating_add(dx).clamp(viewport.x, max_x),
                rect.y.saturating_add(dy).clamp(viewport.y, max_y),
                rect.w,
                rect.h,
            );
            if next == rect {
                continue;
            }
            let app_id = window.app_id().to_string();
            if let Some(window) = self.windows.get_mut(&id) {
                window.set_floating_rect(next);
            }
            // Window memory follows the canvas, otherwise the next window of
            // the app would jump back to the old spot.
            if self.config.behavior.remember_geometry && !app_id.is_empty() {
                self.remembered.insert(app_id, next);
            }
            moved = true;
        }
        if moved {
            self.refresh_tiled_rects();
            self.note_focus();
        }
        moved
    }

    /// Focus a window, activating its workspace and output if necessary.
    /// Returns whether the focus target changed.
    pub fn focus_window(&mut self, id: WindowId) -> bool {
        if !self.windows.contains_key(&id) {
            return false;
        }
        let previous = self.focused_window();
        // A minimized window comes back first, on the workspace in view.
        let restored = self.restore_minimized(id);
        let Some((output_index, workspace_index, floating)) = self.locate(id) else {
            return false;
        };

        self.active_output = output_index;
        self.outputs[output_index].active = workspace_index;

        let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
        if floating {
            workspace.floating.retain(|window| *window != id);
            workspace.floating.push(id);
            workspace.focused_floating = Some(id);
        } else {
            workspace.focused_floating = None;
            workspace.layout.focus_window(id);
        }

        let changed = restored || previous != self.focused_window();
        self.note_focus();
        self.note_affinity(id);
        changed
    }

    /// Apply the next (`delta > 0`) or previous configured profile, wrapping
    /// around. Without an active profile this starts at the first (or last)
    /// one, so the default chord works before any profile is applied by hand.
    fn cycle_profile(&mut self, delta: isize) -> bool {
        let profiles = self.config.profiles.as_slice();
        if profiles.is_empty() {
            return false;
        }
        let index = match self.active_profile.as_deref() {
            Some(active) => {
                let current = profiles
                    .iter()
                    .position(|profile| profile.name == active)
                    .unwrap_or(0);
                (current as isize + delta).rem_euclid(profiles.len() as isize) as usize
            }
            None if delta >= 0 => 0,
            None => profiles.len() - 1,
        };
        let name = profiles[index].name.clone();
        self.apply_profile(&name)
    }

    /// Dispatch an action, returning the side effects to carry out.
    pub fn dispatch(&mut self, action: Action) -> Effects {
        let mut effects = Effects::default();

        match action {
            Action::Close => effects.close_requested = self.focused_window(),
            Action::Quit => effects.quit = true,
            Action::ReloadConfig => effects.reload_config = true,
            Action::Spawn { command } => effects.spawn.push(command),
            Action::Notify { title, body } => effects.notify = Some((title, body)),
            Action::Volume { op } => effects.volume = Some(op),
            Action::Terminal => effects.spawn_terminal = true,
            Action::Launcher => effects.toggle_launcher = true,
            Action::SnapLayouts => effects.snap_layouts = true,
            Action::Keys => effects.keys = true,
            Action::Clipboard => effects.clipboard = true,
            Action::DesktopEdit => effects.desktop_edit = true,
            Action::Welcome => effects.welcome = true,
            Action::Quiet { op } => effects.quiet = Some(op),
            Action::NightLight { op } => effects.night_light = Some(op),
            Action::TaskView => effects.task_view = true,
            Action::Larry { op } => effects.larry = Some(op),
            Action::ToggleMenu => effects.toggle_menu = true,
            Action::EditMenu => effects.edit_menu = true,
            Action::OrbMenu => effects.orb_menu = true,
            Action::WallpaperPicker => effects.wallpaper_picker = true,
            Action::SetWallpaper { path } => effects.wallpaper = Some(path),
            Action::Rice { op } => effects.rice = Some(op),
            Action::Focus { direction } => {
                let workspace = self.active_workspace_mut();
                workspace.focused_floating = None;
                effects.focus_changed = focus_in_layout(workspace, direction);
                effects.layout_changed = effects.focus_changed;
            }
            Action::Move { direction } => {
                let workspace = self.active_workspace_mut();
                workspace.focused_floating = None;
                effects.layout_changed = move_in_layout(workspace, direction);
            }
            Action::MoveFloating { direction, delta } => {
                effects.layout_changed = self.move_focused_floating(direction, delta);
            }
            Action::CanvasPan { dx, dy } => {
                effects.layout_changed = self.canvas_pan(dx, dy);
            }
            Action::ColumnWidth { delta } => {
                let workspace = self.active_workspace_mut();
                // Column ratios only exist in the scrolling strip.
                if workspace.effective_layout() == LayoutKind::Scroll {
                    effects.layout_changed = workspace.layout.resize_focused(delta);
                }
            }
            Action::Layout { kind } => {
                effects.layout_changed = self.set_layout(kind);
            }
            Action::LayoutNext => {
                let kind = self.active_output().active_workspace().layout_mode.next();
                effects.layout_changed = self.set_layout(kind);
            }
            Action::ToggleScratchpad => {
                effects.layout_changed = self.toggle_scratchpad();
                effects.focus_changed = effects.layout_changed;
            }
            Action::Minimize => {
                if let Some(id) = self.focused_window() {
                    effects.layout_changed = self.minimize_window(id);
                    effects.focus_changed = effects.layout_changed;
                }
            }
            Action::Resize { axis, delta } => {
                effects.layout_changed = self.resize_focused_floating(axis, delta)
                    || self.resize_focused_tiled(axis, delta);
            }
            Action::CenterColumn => {
                let workspace = self.active_workspace_mut();
                if workspace.effective_layout() == LayoutKind::Scroll {
                    effects.layout_changed = workspace.layout.center_focus();
                }
            }
            Action::ToggleFullscreen => effects.layout_changed = self.toggle_fullscreen(),
            Action::ToggleFloating => effects.layout_changed = self.toggle_floating(),
            Action::OrbitFocus => {
                let focus = self.orbit().is_some_and(|orbit| !orbit.focus());
                effects.layout_changed = self.orbit_set_focus(focus);
            }
            Action::OrbitMode => effects.layout_changed = self.orbit_next_mode().is_some(),
            Action::Snap { zone } => {
                effects.layout_changed = self.snap_focused(zone);
                effects.focus_changed = effects.layout_changed;
            }
            Action::Pip { corner } => {
                effects.layout_changed = self.toggle_pip(corner);
                effects.focus_changed = effects.layout_changed;
            }
            Action::FocusPrevious => {
                effects.focus_changed = self.focus_previous();
                effects.layout_changed = effects.focus_changed;
            }
            Action::GroupToggle => {
                effects.layout_changed = self.toggle_group();
            }
            Action::GroupCycle { delta } => {
                effects.focus_changed = self.cycle_group(delta);
                effects.layout_changed = effects.focus_changed;
            }
            Action::Workspace { index } => {
                effects.workspace_changed = self.switch_workspace(index.saturating_sub(1));
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::WorkspaceNavigate { direction } => {
                effects.workspace_changed = self.navigate_workspace(direction);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::MoveToWorkspace { direction } => {
                effects.workspace_changed = self.move_focused_to_workspace(direction);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::WorkspaceNext => {
                effects.workspace_changed =
                    self.navigate_workspace(crate::action::Direction::Right);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::WorkspacePrev => {
                effects.workspace_changed = self.navigate_workspace(crate::action::Direction::Left);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::WorkspaceSpecial => {
                effects.workspace_changed = self.toggle_special_workspace();
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::OutputFocus { direction } => {
                effects.focus_changed = self.focus_output_direction(direction);
                effects.workspace_changed = effects.focus_changed;
                effects.layout_changed = effects.focus_changed;
            }
            Action::MoveToOutput { direction } => {
                effects.workspace_changed = self.move_focused_in_direction(direction);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::WorkspaceToOutput { direction } => {
                effects.workspace_changed = self.move_active_workspace_in_direction(direction);
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::Profile { name } => {
                effects.layout_changed = self.apply_profile(&name);
            }
            Action::ProfileNext => effects.layout_changed = self.cycle_profile(1),
            Action::ProfilePrev => effects.layout_changed = self.cycle_profile(-1),
            Action::FocusCycle { delta } => {
                effects.focus_changed = self.cycle_focus(delta);
                effects.layout_changed = effects.focus_changed;
            }
            Action::MoveToWorkspaceIndex { index } => {
                effects.workspace_changed =
                    self.move_focused_to_workspace_index(index.saturating_sub(1));
                effects.layout_changed = effects.workspace_changed;
                effects.focus_changed = effects.workspace_changed;
            }
            Action::CenterFloating => effects.layout_changed = self.center_focused_floating(),
            Action::TogglePin => effects.layout_changed = self.toggle_pin(),
            Action::ToggleMaximize => effects.layout_changed = self.toggle_maximize(),
            Action::Mark { name } => {
                if let Some(id) = self.focused_window() {
                    self.marks.insert(name, id);
                }
            }
            Action::Unmark { name } => self.unmark(name),
            Action::FocusMark { name } => {
                let target = self.marks.get(&name).copied();
                effects.focus_changed = target
                    .is_some_and(|id| self.focused_window() != Some(id) && self.focus_window(id));
                effects.workspace_changed = effects.focus_changed;
                effects.layout_changed = effects.focus_changed;
            }
            Action::Gaps { delta } => effects.layout_changed = self.adjust_gap(delta),
            Action::Opacity { delta } => effects.layout_changed = self.adjust_opacity(delta),
            Action::Theme { op } => effects.theme_changed = self.apply_theme_op(op),
            Action::Zoom { op } => effects.zoom = Some(op),
            Action::ToggleInfinite => {
                let workspace = self.active_workspace_mut();
                let kind = if workspace.layout_mode.is_floating() {
                    // Back to the tiling it came from, with a plain view.
                    effects.zoom = Some(crate::action::ZoomOp::Reset);
                    workspace.previous_layout.take().unwrap_or(LayoutKind::Tree)
                } else {
                    workspace.previous_layout = Some(workspace.layout_mode);
                    LayoutKind::Floating
                };
                effects.layout_changed = self.set_layout(kind);
                effects.focus_changed = effects.layout_changed;
            }
        }
        if self.carry_sticky() {
            effects.layout_changed = true;
        }

        if effects.workspace_changed && self.remove_empty_workspaces() {
            effects.layout_changed = true;
        }
        if effects.layout_changed {
            self.refresh_tiled_rects();
        }
        self.note_focus();
        effects
    }

    /// Drop empty workspaces from the end of each output's list (see
    /// `behavior.remove_empty_workspaces`). Only the tail is trimmed:
    /// `workspace <n>` addresses workspaces by their place in the list, so
    /// removing one in the middle would renumber the others. The active
    /// workspace, the origin cell, `[[workspaces]]` presets and the special
    /// workspace stop the trimming. Returns whether any went away.
    fn remove_empty_workspaces(&mut self) -> bool {
        if !self.config.behavior.remove_empty_workspaces {
            return false;
        }
        let mut removed_any = false;
        for output_index in 0..self.outputs.len() {
            loop {
                let output = &self.outputs[output_index];
                let last = output.workspaces.len() - 1;
                let workspace = &output.workspaces[last];
                let removable = last != output.active
                    && workspace.layout.window_count() == 0
                    && workspace.floating.is_empty()
                    && workspace.position != WorkspacePosition::default()
                    && workspace.name != SPECIAL_WORKSPACE
                    && !self
                        .config
                        .workspaces
                        .iter()
                        .any(|preset| preset.name == workspace.name);
                if !removable {
                    break;
                }
                let output = &mut self.outputs[output_index];
                output.workspaces.pop();
                self.rebuild_workspace_indices(output_index);
                if output_index == self.active_output
                    && self.special_return.is_some_and(|index| index >= last)
                {
                    self.special_return = None;
                }
                removed_any = true;
            }
        }
        removed_any
    }

    /// Update the active output's size (window resize in the nested backend, or
    /// a mode change on real hardware).
    pub fn set_output_size(&mut self, size: Size) {
        self.set_output_rect(self.active_output, Rect::from_size(size));
    }

    /// Update one output's rectangle, reflowing only that output. Returns
    /// whether the rectangle actually changed.
    pub fn set_output_rect(&mut self, output_index: usize, rect: Rect) -> bool {
        if output_index >= self.outputs.len() || self.outputs[output_index].rect == rect {
            return false;
        }
        self.outputs[output_index].rect = rect;
        self.reflow_output(output_index);
        true
    }

    /// Report the part of an output left free by panels and docks (the
    /// layer-shell non-exclusive zone), in global coordinates. Tiled and
    /// floating windows are laid out inside it; fullscreen windows still cover
    /// the whole output. The reservation is kept as distances from the output
    /// edges, so it follows the output through later resizes.
    ///
    /// Returns whether the usable area changed.
    pub fn set_usable_area(&mut self, output_index: usize, area: Rect) -> bool {
        let Some(output) = self.outputs.get_mut(output_index) else {
            return false;
        };
        let reserved = Insets::between(output.rect, area);
        if output.reserved == reserved {
            return false;
        }
        output.reserved = reserved;
        self.reflow_output(output_index);
        true
    }

    /// Hand one output's current viewport to its workspaces and keep floating
    /// windows inside it.
    fn reflow_output(&mut self, output_index: usize) {
        let viewport = self.viewport_of(output_index);
        for workspace in &mut self.outputs[output_index].workspaces {
            workspace.layout.set_viewport(viewport);
        }
        self.clamp_floating_windows();
        self.refresh_tiled_rects();
    }

    /// Build the frame description of the active output.
    pub fn snapshot(&self) -> Snapshot {
        let output = self.active_output;
        self.build_snapshot(output, self.outputs[output].active)
    }

    /// Frame description of one output, `None` when the index is out of range.
    pub fn output_snapshot(&self, output_index: usize) -> Option<Snapshot> {
        let output = self.outputs.get(output_index)?;
        Some(self.build_snapshot(output_index, output.active))
    }

    /// Frame description of one workspace of one output, `None` when either
    /// index is out of range. The overview uses this to draw inactive
    /// workspaces without switching to them.
    pub fn workspace_snapshot(
        &self,
        output_index: usize,
        workspace_index: usize,
    ) -> Option<Snapshot> {
        let output = self.outputs.get(output_index)?;
        if workspace_index >= output.workspaces.len() {
            return None;
        }
        Some(self.build_snapshot(output_index, workspace_index))
    }

    /// One frame description per output, in compositor order.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        (0..self.outputs.len())
            .map(|index| self.build_snapshot(index, self.outputs[index].active))
            .collect()
    }

    fn build_snapshot(&self, output_index: usize, workspace_index: usize) -> Snapshot {
        let output = &self.outputs[output_index];
        let workspace = &output.workspaces[workspace_index];
        let viewport = output.viewport(&self.config.layout);
        let layout = workspace.effective_layout();
        let gap = smart_gap(&self.config.layout, workspace.layout.window_count());

        let mut placements = Vec::with_capacity(workspace.layout.window_count());
        let visual = |window: WindowId| -> (f32, bool, bool) {
            self.windows
                .get(&window)
                .map(|window| (window.opacity(), window.blur(), window.animate()))
                .unwrap_or((1.0, false, true))
        };

        match workspace.fullscreen {
            Some(id) if self.windows.contains_key(&id) => {
                let (opacity, blur, animate) = visual(id);
                // Fullscreen ignores panels and the outer margin: a video or
                // game owns the whole output.
                placements.push(PlacementInfo {
                    window: id,
                    rect: output.rect,
                    floating: self
                        .windows
                        .get(&id)
                        .map(Window::is_floating)
                        .unwrap_or(false),
                    fullscreen: true,
                    opacity,
                    blur,
                    animate,
                    pip: self.pip.contains_key(&id),
                    shown: None,
                });
            }
            _ => {
                // The dynamic canvas configures every window at one frame
                // and draws each where the ring puts it.
                let mut shown = Vec::new();
                if layout == LayoutKind::Orbit {
                    let order = workspace.layout.order();
                    shown = crate::orbit::arrange(
                        &order,
                        workspace.focused_window(),
                        viewport,
                        &workspace.orbit,
                    );
                }
                let tiled = match layout {
                    LayoutKind::Orbit => {
                        let frame = crate::orbit::frame(viewport);
                        shown
                            .iter()
                            .map(|(window, _)| Placement {
                                window: *window,
                                rect: frame,
                            })
                            .collect()
                    }
                    LayoutKind::Scroll => workspace.layout.placements_with_gap(gap),
                    // The tree is brought in line by `refresh_tiled_rects`;
                    // until then a plain dwindle keeps every window visible.
                    LayoutKind::Tree => {
                        let order = workspace.layout.order();
                        if order.len() == workspace.tree.windows().len()
                            && order.iter().all(|id| workspace.tree.contains(*id))
                        {
                            workspace.tree.placements(viewport, gap)
                        } else {
                            arrange(LayoutKind::Dwindle, &order, None, viewport, gap, 0.5)
                        }
                    }
                    // A floating workspace draws its tiled set untiled, at
                    // each window's floating geometry.
                    LayoutKind::Floating => workspace
                        .layout
                        .order()
                        .into_iter()
                        .filter_map(|id| {
                            self.windows.get(&id).map(|window| Placement {
                                window: id,
                                rect: window.floating_rect(),
                            })
                        })
                        .collect(),
                    _ => {
                        let order = workspace.layout.order();
                        arrange(
                            layout,
                            &order,
                            self.shown_window(workspace, layout, &order),
                            viewport,
                            gap,
                            self.config.layout.master_ratio,
                        )
                    }
                };
                for Placement { window, rect } in tiled {
                    let (opacity, blur, animate) = visual(window);
                    placements.push(PlacementInfo {
                        window,
                        rect,
                        floating: layout.is_floating(),
                        fullscreen: false,
                        opacity,
                        blur,
                        animate,
                        pip: false,
                        shown: shown
                            .iter()
                            .find(|(id, _)| *id == window)
                            .map(|(_, rect)| *rect),
                    });
                }
                for id in &workspace.floating {
                    if let Some(window) = self.windows.get(id) {
                        placements.push(PlacementInfo {
                            window: *id,
                            rect: window.floating_rect(),
                            floating: true,
                            fullscreen: false,
                            opacity: window.opacity(),
                            blur: window.blur(),
                            animate: window.animate(),
                            pip: self.pip.contains_key(id),
                            shown: None,
                        });
                    }
                }
            }
        }

        Snapshot {
            output: output.rect,
            output_name: output.name.clone(),
            output_index,
            viewport,
            workspace: workspace.name.clone(),
            workspace_index,
            workspace_count: output.workspaces.len(),
            workspace_position: workspace.position,
            layout,
            gap,
            columns: workspace.layout.column_count(),
            scroll: if layout == LayoutKind::Scroll {
                workspace.layout.scroll()
            } else {
                0.0
            },
            focused: workspace.focused_window(),
            placements,
        }
    }

    /// The tiled window monocle and deck keep visible: the focused one, or for
    /// deck (whose master is always shown) the stack window focused most
    /// recently, so focusing the master does not flip the visible stack card.
    fn shown_window(
        &self,
        workspace: &Workspace,
        layout: LayoutKind,
        order: &[WindowId],
    ) -> Option<WindowId> {
        let focused = workspace.layout.focused_window();
        if layout != LayoutKind::Deck {
            return focused;
        }
        let stack = order.get(1..).unwrap_or_default();
        focused.filter(|id| stack.contains(id)).or_else(|| {
            self.focus_history
                .iter()
                .rev()
                .copied()
                .find(|id| stack.contains(id))
        })
    }

    /// Whether a window is drawn at its floating geometry: it sits in a
    /// floating layer, or in the tiled set of a workspace whose layout is
    /// `floating`. Moving and resizing by hand works on exactly these windows.
    /// Tell the window manager where the pointer is over the windows
    /// (canvas coordinates), or `None` when it is not over them.
    pub fn set_pointer_hint(&mut self, hint: Option<Point>) {
        self.pointer_hint = hint;
    }

    /// Whether `id` lives on an infinite canvas: a workspace whose layout is
    /// `floating`, where windows are not kept inside the screen.
    fn on_canvas(&self, id: WindowId) -> bool {
        self.locate(id).is_some_and(|(output, workspace, _)| {
            self.outputs[output].workspaces[workspace]
                .layout_mode
                .is_floating()
        })
    }

    /// Place a new window of an infinite canvas: centred on the pointer (on
    /// its default spot without one), or right beside a window already there.
    fn open_on_canvas(
        &mut self,
        id: WindowId,
        output_index: usize,
        workspace_index: usize,
        hint: Option<Point>,
        gap: i32,
    ) {
        let Some(initial) = self.windows.get(&id).map(Window::floating_rect) else {
            return;
        };
        let size = initial.size();
        let workspace = &self.outputs[output_index].workspaces[workspace_index];
        let others: Vec<Rect> = workspace
            .layout
            .order()
            .into_iter()
            .chain(workspace.floating.iter().copied())
            .filter(|other| *other != id)
            .filter_map(|other| self.windows.get(&other).map(Window::floating_rect))
            .collect();
        let desired = match hint {
            Some(hint) => Rect::new(hint.x - size.w / 2, hint.y - size.h / 2, size.w, size.h),
            None => initial,
        };
        let rect = crate::canvas::place_beside(desired, &others, gap.max(0));
        if let Some(window) = self.windows.get_mut(&id) {
            window.set_floating_rect(rect);
        }
    }

    fn floats(&self, id: WindowId) -> bool {
        if self.windows.get(&id).is_some_and(Window::is_floating) {
            return true;
        }
        self.locate(id)
            .is_some_and(|(output, workspace, floating)| {
                floating
                    || self.outputs[output].workspaces[workspace]
                        .layout_mode
                        .is_floating()
            })
    }

    /// Where a new floating window opens on an output: the geometry
    /// remembered for its application (resized to fit), otherwise centred at
    /// its minimum size or the default floating size.
    fn initial_floating_rect(
        &self,
        output_index: usize,
        app_id: &str,
        min_size: Option<Size>,
    ) -> Rect {
        let viewport = self.viewport_of(output_index);
        let size = min_size
            .map(|size| size.clamp_to(viewport.size()))
            .unwrap_or_else(|| default_floating_size(viewport));
        self.remembered
            .get(app_id)
            .copied()
            .filter(|rect| !rect.is_empty())
            .map(|rect| {
                let size = rect.size().clamp_to(viewport.size());
                Rect::new(rect.x, rect.y, size.w, size.h)
            })
            .unwrap_or_else(|| viewport.centered(size))
    }

    /// Most recently focused windows, oldest first.
    pub fn focus_history(&self) -> &[WindowId] {
        &self.focus_history
    }

    /// Every window group of the session.
    pub fn groups(&self) -> &GroupSet {
        &self.groups
    }

    /// The group a window belongs to, if any.
    pub fn group_of(&self, id: WindowId) -> Option<GroupId> {
        self.groups.group_of(id)
    }

    /// Whether the window is docked in a picture-in-picture corner.
    pub fn is_pip(&self, id: WindowId) -> bool {
        self.pip.contains_key(&id)
    }

    /// Capture the session for Veryon Recall.
    #[cfg(feature = "session")]
    pub fn capture_session(&self) -> crate::session::Session {
        crate::session::Session::capture(self)
    }

    /// Restore a captured session: recreate every window in its workspace and
    /// reinstate floating geometry. Returns how many windows were restored.
    #[cfg(feature = "session")]
    pub fn restore_session(&mut self, session: &crate::session::Session) -> usize {
        for name in &session.workspaces {
            let output_index = self.active_output;
            self.find_or_create_named_workspace(output_index, name);
        }

        let mut restored = 0;
        for record in &session.windows {
            let id = self.create_window_in(
                NewWindow {
                    app_id: record.app_id.clone(),
                    title: record.title.clone(),
                    min_size: None,
                },
                Some(&record.workspace),
            );
            if record.scratchpad {
                self.park_window(id);
            } else if record.floating {
                let viewport = self.viewport();
                let rect = record
                    .rect
                    .unwrap_or_else(|| viewport.centered(default_floating_size(viewport)));
                self.make_floating(id, rect);
            }
            restored += 1;
        }
        self.note_focus();
        restored
    }

    /// Park a window in the scratchpad layer.
    fn park_window(&mut self, id: WindowId) {
        self.detach_window(id);
        if !self.scratchpad.contains(&id) {
            self.scratchpad.push(id);
        }
        if let Some(window) = self.windows.get_mut(&id) {
            window.set_floating(true);
        }
        self.refresh_tiled_rects();
    }

    /// Minimize a window: it leaves its workspace (the dock still lists it)
    /// until it is focused again. Returns whether it was on screen.
    pub fn minimize_window(&mut self, id: WindowId) -> bool {
        if self.minimized.contains(&id) || self.locate(id).is_none() {
            return false;
        }
        self.maximized.remove(&id);
        self.detach_window(id);
        self.minimized.push(id);
        self.refresh_tiled_rects();
        self.note_focus();
        true
    }

    /// Whether a window is minimized.
    pub fn is_minimized(&self, id: WindowId) -> bool {
        self.minimized.contains(&id)
    }

    /// Put a minimized window back on the active workspace, where a new
    /// window of its kind would go.
    fn restore_minimized(&mut self, id: WindowId) -> bool {
        if !self.minimized.contains(&id) {
            return false;
        }
        self.minimized.retain(|window| *window != id);
        let floats = self.windows.get(&id).is_some_and(Window::is_floating);
        let output_index = self.active_output;
        let viewport = self.viewport_of(output_index);
        let gap = self.config.layout.gap;
        let workspace = self.active_workspace_mut();
        if floats {
            workspace.floating.push(id);
            workspace.focused_floating = Some(id);
        } else {
            workspace.focused_floating = None;
            let previous = workspace.layout.focused_window();
            workspace.layout.insert_window(id);
            if workspace.layout_mode == LayoutKind::Tree {
                workspace.tree.insert(id, None, previous, viewport, gap);
            }
        }
        self.refresh_tiled_rects();
        true
    }

    /// A window its client made unresizable (minimum and maximum size the
    /// same: a password prompt, a dialog) floats centred at that size
    /// instead of being stretched into a tile. Applied once, with the
    /// window's first identity; a rule that tiles it still can by toggling.
    pub fn float_dialog(&mut self, id: WindowId, size: Size) -> Effects {
        let mut effects = Effects::default();
        if size.w <= 0 || size.h <= 0 {
            return effects;
        }
        let Some((output_index, _, floating)) = self.locate(id) else {
            return effects;
        };
        if floating {
            return effects;
        }
        let viewport = self.viewport_of(output_index);
        let rect = viewport.centered(size.clamp_to(viewport.size()));
        if self.make_floating(id, rect) {
            effects.layout_changed = true;
            effects.focus_changed = true;
        }
        effects
    }

    /// Put a window in the floating layer with an explicit geometry, clamped to
    /// the viewport. Returns whether anything changed.
    fn make_floating(&mut self, id: WindowId, rect: Rect) -> bool {
        let Some((output_index, workspace_index, floating)) = self.locate(id) else {
            return false;
        };

        if !floating {
            let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
            workspace.layout.remove_window(id);
        }

        let viewport = self.viewport_of(output_index);
        let target = clamp_into(rect, viewport);

        let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
        workspace.floating.retain(|window| *window != id);
        workspace.floating.push(id);
        workspace.focused_floating = Some(id);
        if workspace.fullscreen == Some(id) {
            workspace.fullscreen = None;
        }

        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let changed = !window.is_floating() || window.floating_rect() != target;
        window.set_floating(true);
        window.set_floating_rect(target);
        changed
    }

    /// Record the focused window in the smart-focus history.
    fn note_focus(&mut self) {
        let Some(id) = self.focused_window() else {
            return;
        };
        self.focus_history.retain(|window| *window != id);
        self.focus_history.push(id);
        if self.focus_history.len() > FOCUS_HISTORY_LIMIT {
            self.focus_history.remove(0);
        }
    }

    /// The window focused before the current one, if it still exists.
    fn previous_window(&self) -> Option<WindowId> {
        let current = self.focused_window();
        self.focus_history
            .iter()
            .rev()
            .copied()
            .find(|id| Some(*id) != current && self.windows.contains_key(id))
    }

    /// Jump to the previously focused window (smart focus).
    fn focus_previous(&mut self) -> bool {
        match self.previous_window() {
            Some(id) => self.focus_window(id),
            None => false,
        }
    }

    /// Snap the focused window to a zone, floating it first if it is tiled.
    fn snap_focused(&mut self, zone: SnapZone) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if !self.windows.contains_key(&id) {
            return false;
        }
        let viewport = self.viewport();
        let gap = smart_gap(&self.config.layout, 1).max(0);
        let rect = zone.rect(viewport, gap);
        self.pip.remove(&id);
        self.make_floating(id, rect)
    }

    /// Toggle picture-in-picture for the focused window.
    fn toggle_pip(&mut self, corner: PipCorner) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };

        if let Some((_, previous)) = self.pip.remove(&id) {
            let viewport = self.viewport();
            let rect = if previous.is_empty() {
                viewport.centered(default_floating_size(viewport))
            } else {
                previous
            };
            return self.make_floating(id, rect);
        }

        let viewport = self.viewport();
        let previous = self
            .windows
            .get(&id)
            .map(Window::floating_rect)
            .filter(|rect| !rect.is_empty())
            .unwrap_or_else(|| viewport.centered(default_floating_size(viewport)));
        let rect = corner.rect(viewport, crate::snap::DEFAULT_PIP_RATIO, 0);
        let changed = self.make_floating(id, rect);
        self.pip.insert(id, (corner, previous));
        changed
    }

    /// Group the focused window with the previous one, or ungroup it.
    fn toggle_group(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let with = self.previous_window();
        let before = self.groups.group_of(id);
        self.groups.toggle(id, with);
        let after = self.groups.group_of(id);
        if before == after {
            return false;
        }
        self.regroup_active_workspace();
        true
    }

    /// Move focus to the next/previous member of the focused window's group.
    fn cycle_group(&mut self, delta: i32) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let Some(target) = self.groups.cycle(id, delta as isize) else {
            return false;
        };
        self.focus_window(target)
    }

    /// Keep the members of a group adjacent in the strip.
    fn regroup_active_workspace(&mut self) {
        let output_index = self.active_output;
        let workspace_index = self.outputs[output_index].active;
        let current = self.outputs[output_index].workspaces[workspace_index]
            .layout
            .order();
        if current.is_empty() {
            return;
        }

        let mut desired: Vec<WindowId> = Vec::with_capacity(current.len());
        let mut placed: Vec<GroupId> = Vec::new();
        for window in &current {
            match self.groups.group_of(*window) {
                Some(group) => {
                    if placed.contains(&group) {
                        continue;
                    }
                    placed.push(group);
                    for member in self.groups.members_of(*window) {
                        if current.contains(member) && !desired.contains(member) {
                            desired.push(*member);
                        }
                    }
                }
                None => desired.push(*window),
            }
        }
        self.outputs[output_index].workspaces[workspace_index]
            .layout
            .reorder(&desired);
    }

    /// Forget windows that no longer exist and drop empty groups.
    fn prune_groups(&mut self) {
        let alive: std::collections::HashSet<WindowId> = self.windows.keys().copied().collect();
        self.groups.prune(&alive);
    }

    /// Layout selected for the active workspace of the active output.
    pub fn active_layout_mode(&self) -> LayoutKind {
        let output = &self.outputs[self.active_output];
        output.workspaces[output.active].layout_mode
    }

    /// The dynamic canvas of the active workspace, when it uses one.
    pub fn orbit(&self) -> Option<&crate::orbit::Orbit> {
        let workspace = self.outputs[self.active_output].active_workspace();
        (workspace.effective_layout() == LayoutKind::Orbit).then_some(&workspace.orbit)
    }

    fn orbit_mut(&mut self) -> Option<&mut crate::orbit::Orbit> {
        let workspace = self.active_workspace_mut();
        (workspace.effective_layout() == LayoutKind::Orbit).then_some(&mut workspace.orbit)
    }

    /// Bring the focused window up to fill the screen, or send it back to
    /// the ring. Returns whether anything changed.
    pub fn orbit_set_focus(&mut self, focus: bool) -> bool {
        let has_focus = self.focused_window().is_some();
        let Some(orbit) = self.orbit_mut() else {
            return false;
        };
        let focus = focus && has_focus;
        if orbit.focus() == focus {
            return false;
        }
        orbit.set_focus(focus);
        true
    }

    /// Switch the ring between still and turning. Returns the new mode.
    pub fn orbit_next_mode(&mut self) -> Option<crate::orbit::OrbitMode> {
        let orbit = self.orbit_mut()?;
        let mode = orbit.mode().next();
        orbit.set_mode(mode);
        Some(mode)
    }

    /// Turn the ring by `seconds` of motion. Returns whether it moved.
    pub fn orbit_advance(&mut self, seconds: f64) -> bool {
        self.orbit_mut().is_some_and(|orbit| orbit.advance(seconds))
    }

    /// Make `window` bigger (`factor` > 1) or smaller on the ring.
    pub fn orbit_grow(&mut self, window: WindowId, factor: f64) -> bool {
        self.orbit_mut()
            .is_some_and(|orbit| orbit.grow(window, factor))
    }

    /// Hold `window` `offset` pixels away from its seat on the ring.
    pub fn orbit_drag(&mut self, window: WindowId, offset: (i32, i32)) -> bool {
        self.orbit_mut()
            .is_some_and(|orbit| orbit.drag(window, offset))
    }

    /// `window` was dropped on `target`: the two trade seats.
    pub fn orbit_drop(&mut self, window: WindowId, target: WindowId) -> bool {
        let order = self.outputs[self.active_output]
            .active_workspace()
            .layout
            .order();
        self.orbit_mut()
            .is_some_and(|orbit| orbit.drop_on(window, target, &order))
    }

    fn active_workspace_mut(&mut self) -> &mut Workspace {
        let output_index = self.active_output;
        let active = self.outputs[output_index].active;
        &mut self.outputs[output_index].workspaces[active]
    }

    fn locate(&self, id: WindowId) -> Option<(usize, usize, bool)> {
        for (output_index, output) in self.outputs.iter().enumerate() {
            for (workspace_index, workspace) in output.workspaces.iter().enumerate() {
                if workspace.layout.contains(id) {
                    return Some((output_index, workspace_index, false));
                }
                if workspace.floating.contains(&id) {
                    return Some((output_index, workspace_index, true));
                }
            }
        }
        None
    }

    fn switch_workspace(&mut self, index: usize) -> bool {
        let output_index = self.active_output;
        if index >= MAX_INDEXED_WORKSPACES && index >= self.outputs[output_index].workspaces.len() {
            return false;
        }
        // Workspaces are created on demand up to the index (bounded above so a
        // typo or hostile request cannot allocate millions of them).
        while self.outputs[output_index].workspaces.len() <= index {
            let position = self.next_linear_position(output_index);
            self.append_workspace(output_index, position);
        }

        let output = &mut self.outputs[output_index];
        if output.active == index {
            return false;
        }
        output.active = index;
        true
    }

    /// Show the scratch workspace, or return to the one it was opened from.
    ///
    /// The workspace is created on demand and named `special`, so rules can
    /// route applications into it like any other named workspace.
    fn toggle_special_workspace(&mut self) -> bool {
        let output_index = self.active_output;
        let active = self.outputs[output_index].active;
        if self.outputs[output_index]
            .names
            .get(SPECIAL_WORKSPACE)
            .copied()
            == Some(active)
        {
            let target = self
                .special_return
                .filter(|index| {
                    *index != active && *index < self.outputs[output_index].workspaces.len()
                })
                .unwrap_or(0);
            self.special_return = None;
            return self.switch_workspace(target);
        }

        let special = self.find_or_create_named_workspace(output_index, SPECIAL_WORKSPACE);
        if special == active {
            return false;
        }
        self.special_return = Some(active);
        self.switch_workspace(special)
    }

    fn next_linear_position(&self, output_index: usize) -> WorkspacePosition {
        let positions = &self.outputs[output_index].workspace_indices;
        let mut x = 0_i64;
        while positions.contains_key(&WorkspacePosition { x, y: 0 }) {
            let Some(next) = x.checked_add(1) else {
                return WorkspacePosition { x, y: 0 };
            };
            x = next;
        }
        WorkspacePosition { x, y: 0 }
    }

    fn append_workspace(&mut self, output_index: usize, position: WorkspacePosition) -> usize {
        // Numeric names are the default labels; skip any name a rule already
        // created so two workspaces can never share a label.
        let mut number = self.outputs[output_index].workspaces.len() + 1;
        loop {
            let name = number.to_string();
            if !self.outputs[output_index].names.contains_key(&name) {
                return self.append_workspace_with_name(output_index, position, name);
            }
            number += 1;
        }
    }

    fn append_workspace_with_name(
        &mut self,
        output_index: usize,
        position: WorkspacePosition,
        name: String,
    ) -> usize {
        let output = &mut self.outputs[output_index];
        let index = output.workspaces.len();
        let viewport = output.viewport(&self.config.layout);
        output.workspaces.push(Workspace::new(
            name.clone(),
            position,
            &self.config.layout,
            viewport,
        ));
        output.workspace_indices.insert(position, index);
        output.names.insert(name, index);
        index
    }

    /// Find a named workspace on an output, creating it at the next free
    /// horizontal coordinate when it does not exist yet.
    fn find_or_create_named_workspace(&mut self, output_index: usize, name: &str) -> usize {
        if let Some(index) = self.outputs[output_index].names.get(name).copied() {
            return index;
        }
        let position = self.next_linear_position(output_index);
        self.append_workspace_with_name(output_index, position, name.to_string())
    }

    /// Create the workspaces the configuration pins, on the primary output.
    ///
    /// A preset is a configuration concept, not a monitor one, so presets land
    /// on the primary output; `move-output` and `workspace-output` move content
    /// afterwards. Existing names are left alone, which makes this safe to run
    /// again after a configuration reload. A pinned position already taken by
    /// another workspace falls back to the next free horizontal slot.
    fn apply_workspace_presets(&mut self) {
        let presets = self.config.workspaces.clone();
        for preset in presets {
            if self.outputs[0].names.contains_key(&preset.name) {
                continue;
            }
            let mut position = match preset.position() {
                Some((x, y)) => WorkspacePosition { x, y },
                None => self.next_linear_position(0),
            };
            if self.outputs[0].workspace_indices.contains_key(&position) {
                position = self.next_linear_position(0);
            }
            let index = self.append_workspace_with_name(0, position, preset.name.clone());
            if let Some(kind) = preset.layout {
                self.outputs[0].workspaces[index].layout_mode = kind;
            }
        }
    }

    /// Select the tiling layout of the active workspace.
    fn set_layout(&mut self, kind: LayoutKind) -> bool {
        let output_index = self.active_output;
        let workspace_index = self.outputs[output_index].active;
        self.set_workspace_layout(output_index, workspace_index, kind)
    }

    /// Select the layout of one workspace. Returns whether it changed.
    ///
    /// The tiled set of a workspace is the same whatever its layout, so
    /// switching to `floating` and back re-tiles exactly the windows that were
    /// tiled before. Entering `floating` leaves every visible tiled window
    /// where the tiling put it, by seeding its floating geometry from the
    /// current frame (COSMIC style); hidden windows keep the geometry they
    /// already had.
    fn set_workspace_layout(
        &mut self,
        output_index: usize,
        workspace_index: usize,
        kind: LayoutKind,
    ) -> bool {
        if self.outputs[output_index].workspaces[workspace_index].layout_mode == kind {
            return false;
        }
        if kind.is_floating() {
            let frame = self.build_snapshot(output_index, workspace_index);
            for placement in frame.placements {
                if placement.floating || placement.fullscreen {
                    continue;
                }
                // The canvas is unbounded: windows keep exactly where they
                // were drawn, including scrolled-away columns.
                if let Some(window) = self.windows.get_mut(&placement.window) {
                    window.set_floating_rect(placement.rect);
                }
            }
        }
        self.outputs[output_index].workspaces[workspace_index].layout_mode = kind;
        true
    }

    /// Remove a window from every workspace without forgetting it.
    fn detach_window(&mut self, id: WindowId) {
        for output in &mut self.outputs {
            for workspace in &mut output.workspaces {
                workspace.floating.retain(|window| *window != id);
                workspace.layout.remove_window(id);
                workspace.orbit.forget(id);
                if workspace.focused_floating == Some(id) {
                    workspace.focused_floating = None;
                }
                if workspace.fullscreen == Some(id) {
                    workspace.fullscreen = None;
                }
            }
        }
    }

    /// Remember where an application's floating window was placed.
    fn remember_geometry(&mut self, id: WindowId) {
        if !self.config.behavior.remember_geometry {
            return;
        }
        if !self.floats(id) {
            return;
        }
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        if window.app_id().is_empty() {
            return;
        }
        let app_id = window.app_id().to_string();
        let rect = window.floating_rect();
        self.remembered.insert(app_id, rect);
    }

    /// Show every scratchpad window on the active workspace, or hide them all
    /// again when they are already placed somewhere.
    fn toggle_scratchpad(&mut self) -> bool {
        // With nothing parked yet, the action parks the focused window. This
        // makes the scratchpad usable with a single keybinding and no rules.
        if self.scratchpad.is_empty() {
            let Some(id) = self.focused_window() else {
                return false;
            };
            self.detach_window(id);
            self.scratchpad.push(id);
            if let Some(window) = self.windows.get_mut(&id) {
                window.set_floating(true);
            }
            self.refresh_tiled_rects();
            return true;
        }

        let stored: Vec<WindowId> = self.scratchpad.clone();
        let visible = stored.iter().any(|id| self.locate(*id).is_some());
        let output_index = self.active_output;
        let workspace_index = self.outputs[output_index].active;

        if visible {
            for id in &stored {
                self.detach_window(*id);
            }
        } else {
            let viewport = self.viewport();
            let mut offset = 0;
            for id in &stored {
                let Some(window) = self.windows.get(id) else {
                    continue;
                };
                let mut rect = if window.floating_rect().is_empty() {
                    viewport.centered(default_floating_size(viewport))
                } else {
                    window.floating_rect()
                };
                // Cascade scratchpad windows so several can be seen at once.
                rect.x = rect
                    .x
                    .saturating_add(24 * offset)
                    .clamp(viewport.x, (viewport.right() - rect.w).max(viewport.x));
                rect.y = rect
                    .y
                    .saturating_add(24 * offset)
                    .clamp(viewport.y, (viewport.bottom() - rect.h).max(viewport.y));
                if let Some(window) = self.windows.get_mut(id) {
                    window.set_floating(true);
                    window.set_floating_rect(rect);
                }
                offset += 1;
            }

            let last = stored
                .iter()
                .rev()
                .copied()
                .find(|id| self.windows.contains_key(id));
            let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
            for id in &stored {
                if self.windows.contains_key(id) {
                    workspace.floating.retain(|window| window != id);
                    workspace.floating.push(*id);
                }
            }
            workspace.focused_floating = last;
        }

        self.refresh_tiled_rects();
        true
    }

    fn navigate_workspace(&mut self, direction: crate::action::Direction) -> bool {
        let output_index = self.active_output;
        let current = self.outputs[output_index].active_workspace_position();
        let Some(position) = current.offset(direction) else {
            return false;
        };
        self.switch_workspace_at(output_index, position)
    }

    fn switch_workspace_at(&mut self, output_index: usize, position: WorkspacePosition) -> bool {
        let index = self.outputs[output_index]
            .workspace_indices
            .get(&position)
            .copied()
            .unwrap_or_else(|| self.append_workspace(output_index, position));
        let output = &mut self.outputs[output_index];
        if output.active == index {
            return false;
        }
        output.active = index;
        true
    }

    fn move_focused_to_workspace(&mut self, direction: crate::action::Direction) -> bool {
        let output_index = self.active_output;
        let source_index = self.outputs[output_index].active;
        let Some(destination_position) = self.outputs[output_index].workspaces[source_index]
            .position
            .offset(direction)
        else {
            return false;
        };
        self.move_focused_to_position(destination_position)
    }

    /// Move the focused window to the workspace at a 0-based index of the
    /// active output, creating workspaces up to it like `workspace <n>` does.
    fn move_focused_to_workspace_index(&mut self, index: usize) -> bool {
        if self.focused_window().is_none() {
            return false;
        }
        let output_index = self.active_output;
        if index >= MAX_INDEXED_WORKSPACES && index >= self.outputs[output_index].workspaces.len() {
            return false;
        }
        while self.outputs[output_index].workspaces.len() <= index {
            let position = self.next_linear_position(output_index);
            self.append_workspace(output_index, position);
        }
        let position = self.outputs[output_index].workspaces[index].position;
        self.move_focused_to_position(position)
    }

    /// Move the focused window to the workspace at `destination_position` on the
    /// active output, creating it on demand, and follow it there.
    fn move_focused_to_position(&mut self, destination_position: WorkspacePosition) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let output_index = self.active_output;
        let source_index = self.outputs[output_index].active;
        let source = &self.outputs[output_index].workspaces[source_index];
        if source.position == destination_position {
            return false;
        }

        let was_floating = source.floating.contains(&id);
        let was_fullscreen = source.fullscreen == Some(id);
        let occupied_fullscreen = self.outputs[output_index]
            .workspace_indices
            .get(&destination_position)
            .and_then(|index| self.outputs[output_index].workspaces[*index].fullscreen);
        if was_fullscreen && occupied_fullscreen.is_some() {
            return false;
        }
        let destination_index = self.outputs[output_index]
            .workspace_indices
            .get(&destination_position)
            .copied()
            .unwrap_or_else(|| self.append_workspace(output_index, destination_position));

        let output = &mut self.outputs[output_index];
        let source = &mut output.workspaces[source_index];
        source.layout.remove_window(id);
        source.floating.retain(|window| *window != id);
        if source.focused_floating == Some(id) {
            source.focused_floating = None;
        }
        if source.fullscreen == Some(id) {
            source.fullscreen = None;
        }

        let destination = &mut output.workspaces[destination_index];
        if was_floating {
            destination.floating.push(id);
            destination.focused_floating = Some(id);
        } else {
            destination.layout.insert_window(id);
        }
        if was_fullscreen {
            destination.fullscreen = Some(id);
        }
        output.active = destination_index;
        self.refresh_tiled_rects();
        self.note_affinity(id);
        true
    }

    fn toggle_fullscreen(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let workspace = self.active_workspace_mut();
        if workspace.fullscreen == Some(id) {
            workspace.fullscreen = None;
        } else {
            workspace.fullscreen = Some(id);
            workspace.focused_floating = None;
        }
        true
    }

    fn toggle_floating(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let is_floating = self
            .windows
            .get(&id)
            .map(Window::is_floating)
            .unwrap_or(false);

        if is_floating {
            self.remember_geometry(id);
            if let Some(window) = self.windows.get_mut(&id) {
                window.set_floating(false);
            }
            let workspace = self.active_workspace_mut();
            workspace.floating.retain(|window| *window != id);
            workspace.focused_floating = None;
            workspace.layout.insert_window(id);
        } else {
            let viewport = self.viewport();
            // On a floating workspace the window is already drawn at its
            // floating geometry; it only moves to the floating layer, which
            // keeps it floating once the workspace tiles again.
            let untiled = self
                .active_output()
                .active_workspace()
                .layout_mode
                .is_floating();
            let rect = self
                .windows
                .get(&id)
                .map(|window| {
                    let last = window.last_tiled_rect();
                    if untiled || last.is_empty() {
                        window.floating_rect()
                    } else {
                        last
                    }
                })
                .filter(|rect| !rect.is_empty())
                .unwrap_or_else(|| viewport.centered(default_floating_size(viewport)));

            let workspace = self.active_workspace_mut();
            workspace.layout.remove_window(id);
            workspace.focused_floating = Some(id);
            workspace.floating.push(id);
            if workspace.fullscreen == Some(id) {
                workspace.fullscreen = None;
            }

            if let Some(window) = self.windows.get_mut(&id) {
                window.set_floating(true);
                window.set_floating_rect(rect);
            }
        }
        true
    }

    fn resize_focused_floating(&mut self, axis: ResizeAxis, delta: i32) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if !self.floats(id) {
            return false;
        }
        let Some(window) = self.windows.get(&id) else {
            return false;
        };

        let mut rect = window.floating_rect();
        let requested_min = window.min_size().unwrap_or(MIN_FLOATING_SIZE);
        let viewport = self.viewport();
        let (old_size, new_size, min_size, origin, extent) = match axis {
            ResizeAxis::Width => (
                rect.w,
                rect.w.saturating_add(delta),
                requested_min.w.max(64).min(viewport.w),
                rect.x - viewport.x,
                viewport.w,
            ),
            ResizeAxis::Height => (
                rect.h,
                rect.h.saturating_add(delta),
                requested_min.h.max(48).min(viewport.h),
                rect.y - viewport.y,
                viewport.h,
            ),
        };
        let new_size = new_size.clamp(min_size, extent);
        if old_size == new_size {
            return false;
        }

        let new_origin = origin
            .saturating_sub((new_size - old_size) / 2)
            .clamp(0, extent - new_size);
        match axis {
            ResizeAxis::Width => {
                rect.x = viewport.x + new_origin;
                rect.w = new_size;
            }
            ResizeAxis::Height => {
                rect.y = viewport.y + new_origin;
                rect.h = new_size;
            }
        }
        let changed = if let Some(window) = self.windows.get_mut(&id) {
            window.set_floating_rect(rect);
            true
        } else {
            false
        };
        if changed {
            self.remember_geometry(id);
        }
        changed
    }

    fn move_focused_floating(&mut self, direction: crate::action::Direction, delta: i32) -> bool {
        if delta <= 0 {
            return false;
        }
        let Some(id) = self.focused_window() else {
            return false;
        };
        if !self.floats(id) {
            return false;
        }
        let Some(window) = self.windows.get(&id) else {
            return false;
        };

        let rect = window.floating_rect();
        let (dx, dy) = match direction {
            crate::action::Direction::Left => (-delta, 0),
            crate::action::Direction::Right => (delta, 0),
            crate::action::Direction::Up => (0, -delta),
            crate::action::Direction::Down => (0, delta),
        };
        self.move_floating_to(id, rect.x.saturating_add(dx), rect.y.saturating_add(dy))
    }

    /// Focus the next (`delta > 0`) or previous visible window of the active
    /// workspace in draw order, wrapping around (alt-tab).
    /// The windows of the active workspace in the order alt-tab steps
    /// through them: every tiled window (the ones monocle and deck hide
    /// too), then the floating layer.
    pub fn cycle_order(&self) -> Vec<WindowId> {
        let workspace = self.active_output().active_workspace();
        if workspace.fullscreen.is_some() {
            self.snapshot().windows().collect()
        } else {
            // Every tiled window, including the ones monocle and deck hide,
            // then the floating layer: the order the frame draws them in.
            workspace
                .layout
                .order()
                .into_iter()
                .chain(
                    workspace
                        .floating
                        .iter()
                        .copied()
                        .filter(|id| self.windows.contains_key(id)),
                )
                .collect()
        }
    }

    fn cycle_focus(&mut self, delta: i32) -> bool {
        let order = self.cycle_order();
        if order.len() < 2 || delta == 0 {
            return false;
        }
        let len = order.len() as i64;
        let current = self
            .focused_window()
            .and_then(|id| order.iter().position(|window| *window == id))
            .map_or(-1, |index| index as i64);
        let step = if delta > 0 { 1 } else { -1 };
        let next = (current + step).rem_euclid(len) as usize;
        self.focus_window(order[next])
    }

    fn center_focused_floating(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if !self.floats(id) {
            return false;
        }
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        let rect = window.floating_rect();
        let viewport = self.viewport();
        self.move_floating_to(
            id,
            viewport.x + (viewport.w - rect.w) / 2,
            viewport.y + (viewport.h - rect.h) / 2,
        )
    }

    /// Largest inner gap reachable with the `gaps` action.
    const MAX_RUNTIME_GAP: i32 = 64;

    fn adjust_gap(&mut self, delta: i32) -> bool {
        let gap = self
            .config
            .layout
            .gap
            .saturating_add(delta)
            .clamp(0, Self::MAX_RUNTIME_GAP);
        if gap == self.config.layout.gap {
            return false;
        }
        let mut config = self.config.clone();
        config.layout.gap = gap;
        self.set_config(config);
        true
    }

    /// Change the focused window's opacity by `delta` percent, never below 10%
    /// so a window cannot become invisible by accident.
    fn adjust_opacity(&mut self, delta: i32) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let current = window.opacity();
        let opacity = (current + delta as f32 / 100.0).clamp(0.1, 1.0);
        if (opacity - current).abs() < f32::EPSILON {
            return false;
        }
        window.set_opacity(opacity);
        true
    }

    /// Apply a runtime theme change. Returns whether the theme changed.
    fn apply_theme_op(&mut self, op: crate::action::ThemeOp) -> bool {
        use crate::{action::ThemeOp, theme};

        let mut next = self.config.theme.clone();
        match op {
            ThemeOp::Toggle => next.mode = next.mode.toggled(),
            ThemeOp::Mode { mode } => next.mode = mode,
            ThemeOp::Seed { seed } => next.seed = seed,
            ThemeOp::NextPreset => {
                let current = theme::PRESETS
                    .iter()
                    .position(|(name, _)| name.eq_ignore_ascii_case(&next.seed));
                let index = current.map_or(0, |index| (index + 1) % theme::PRESETS.len());
                next.seed = theme::PRESETS[index].0.to_string();
            }
            ThemeOp::Variant { variant } => next.variant = variant,
            ThemeOp::NextVariant => {
                let current = theme::parse_variant(&next.variant).ok();
                let index = theme::VARIANTS
                    .iter()
                    .position(|name| theme::parse_variant(name).ok() == current)
                    .map_or(0, |index| (index + 1) % theme::VARIANTS.len());
                next.variant = theme::VARIANTS[index].to_string();
            }
            ThemeOp::Design { design } => next.set_design(&design),
            ThemeOp::NextDesign => {
                let index = theme::DESIGNS
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(&next.design))
                    .map_or(0, |index| (index + 1) % theme::DESIGNS.len());
                next.set_design(theme::DESIGNS[index]);
            }
        }
        if next == self.config.theme || next.validate().is_err() {
            return false;
        }
        self.config.theme = next;
        true
    }

    /// Place a floating window's top-left corner at `(x, y)`, keeping its size
    /// and clamping it inside the active viewport. Shared by keyboard/IPC moves
    /// and pointer drags in the compositor. Returns whether the window moved.
    pub fn move_floating_to(&mut self, id: WindowId, x: i32, y: i32) -> bool {
        let viewport = self.viewport();
        if !self.floats(id) {
            return false;
        }
        let on_canvas = self.on_canvas(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let mut rect = window.floating_rect();
        if on_canvas {
            rect.x = x;
            rect.y = y;
        } else {
            let max_x = (viewport.right() - rect.w).max(viewport.x);
            let max_y = (viewport.bottom() - rect.h).max(viewport.y);
            rect.x = x.clamp(viewport.x, max_x);
            rect.y = y.clamp(viewport.y, max_y);
        }
        let changed = window.floating_rect() != rect;
        window.set_floating_rect(rect);
        if changed {
            self.remember_geometry(id);
            // Moved or resized by hand: no longer maximized.
            self.maximized.remove(&id);
        }
        changed
    }

    /// Give a floating window a new rectangle, as an interactive resize does.
    /// The size never drops below the window's minimum and the result stays
    /// inside the viewport. Tiled windows are left to their layout.
    pub fn resize_floating_to(&mut self, id: WindowId, rect: Rect) -> bool {
        let viewport = self.viewport();
        if !self.floats(id) {
            return false;
        }
        let on_canvas = self.on_canvas(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let min = window.min_size().unwrap_or(MIN_FLOATING_SIZE);
        let sized = Rect::new(rect.x, rect.y, rect.w.max(min.w), rect.h.max(min.h));
        let rect = if on_canvas {
            sized
        } else {
            clamp_into(sized, viewport)
        };
        let changed = window.floating_rect() != rect;
        window.set_floating_rect(rect);
        if changed {
            self.remember_geometry(id);
            // Moved or resized by hand: no longer maximized.
            self.maximized.remove(&id);
        }
        changed
    }

    /// Whether `id` is a tiled window whose size can be changed by hand:
    /// the split tree, scrolling columns and the master layouts. Grid,
    /// monocle and the other automatic layouts have no adjustable sizes.
    pub fn can_resize_tiled(&self, id: WindowId) -> bool {
        if self.floats(id) || self.is_window_fullscreen(id) {
            return false;
        }
        let Some((output, workspace, false)) = self.locate(id) else {
            return false;
        };
        let workspace = &self.outputs[output].workspaces[workspace];
        match workspace.effective_layout() {
            // A lone column can still be made narrower or wider.
            LayoutKind::Scroll => true,
            LayoutKind::Tree
            | LayoutKind::MasterStack
            | LayoutKind::CenterTile
            | LayoutKind::Deck => workspace.layout.window_count() > 1,
            _ => false,
        }
    }

    /// The edges a pointer resize of tiled window `id` should drag, given
    /// the `edges` nearest to where it was grabbed: in the split tree an edge
    /// on the side of the screen, with no neighbour, is swapped for the
    /// opposite one, so grabbing near the outer edge still resizes.
    pub fn tiled_resize_edges(&self, id: WindowId, edges: ResizeEdges) -> ResizeEdges {
        use crate::bsp::Border;
        let Some((output, workspace, false)) = self.locate(id) else {
            return edges;
        };
        let workspace = &self.outputs[output].workspaces[workspace];
        if workspace.effective_layout() != LayoutKind::Tree {
            return edges;
        }
        let tree = &workspace.tree;
        let mut result = edges;
        let pairs = [
            (edges.left, edges.right, Border::Left, Border::Right, true),
            (edges.top, edges.bottom, Border::Top, Border::Bottom, false),
        ];
        for (near, far, near_border, far_border, horizontal) in pairs {
            let (near, far) = match (near, far) {
                (true, false) if !tree.has_border(id, near_border) => {
                    (false, tree.has_border(id, far_border))
                }
                (false, true) if !tree.has_border(id, far_border) => {
                    (tree.has_border(id, near_border), false)
                }
                other => other,
            };
            if horizontal {
                result.left = near;
                result.right = far;
            } else {
                result.top = near;
                result.bottom = far;
            }
        }
        result
    }

    /// Drag `edges` of tiled window `id` to `pointer` (canvas coordinates):
    /// `super` + right drag on a tiled window. In the split tree the borders
    /// shared with the neighbours move; scrolling columns change width; the
    /// master layouts move the master/stack border. Returns whether the
    /// layout changed.
    pub fn resize_tiled_to(&mut self, id: WindowId, edges: ResizeEdges, pointer: Point) -> bool {
        if !self.can_resize_tiled(id) {
            return false;
        }
        let Some((output_index, workspace_index, _)) = self.locate(id) else {
            return false;
        };
        let viewport = self.viewport_of(output_index);
        let Some(rect) = self.tiled_rect_of(output_index, workspace_index, id) else {
            return false;
        };
        let config = self.config.layout.clone();
        let workspace = &mut self.outputs[output_index].workspaces[workspace_index];
        let gap = smart_gap(&config, workspace.layout.window_count());
        let changed = match workspace.effective_layout() {
            LayoutKind::Tree => {
                use crate::bsp::Border;
                let mut changed = false;
                for (wanted, border, position) in [
                    (edges.left, Border::Left, pointer.x),
                    (edges.right, Border::Right, pointer.x),
                    (edges.top, Border::Top, pointer.y),
                    (edges.bottom, Border::Bottom, pointer.y),
                ] {
                    if wanted {
                        changed |= workspace
                            .tree
                            .move_border(id, border, position, viewport, gap);
                    }
                }
                changed
            }
            LayoutKind::Scroll => {
                let width = if edges.left {
                    rect.right() - pointer.x
                } else if edges.right {
                    pointer.x - rect.x
                } else {
                    return false;
                };
                workspace.layout.set_column_width(id, width, gap)
            }
            LayoutKind::MasterStack | LayoutKind::Deck | LayoutKind::CenterTile => {
                if !(edges.left || edges.right) {
                    return false;
                }
                let usable = f64::from((viewport.w - gap).max(2));
                let ratio = if workspace.effective_layout() == LayoutKind::CenterTile {
                    let centre = f64::from(viewport.x) + f64::from(viewport.w) / 2.0;
                    2.0 * (f64::from(pointer.x) - centre).abs() / usable
                } else {
                    f64::from(pointer.x - viewport.x - gap / 2) / usable
                };
                self.set_master_ratio(ratio)
            }
            _ => false,
        };
        if changed {
            self.refresh_tiled_rects();
        }
        changed
    }

    /// `resize width|height <px>` on a tiled window: grow or shrink it by
    /// `delta` logical pixels, taking the space from its neighbours.
    fn resize_focused_tiled(&mut self, axis: ResizeAxis, delta: i32) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if delta == 0 || !self.can_resize_tiled(id) {
            return false;
        }
        let Some((output_index, workspace_index, _)) = self.locate(id) else {
            return false;
        };
        let Some(rect) = self.tiled_rect_of(output_index, workspace_index, id) else {
            return false;
        };
        let layout = self.outputs[output_index].workspaces[workspace_index].effective_layout();
        let gap = smart_gap(
            &self.config.layout,
            self.outputs[output_index].workspaces[workspace_index]
                .layout
                .window_count(),
        );
        // Grow the far edge first (right, bottom); a window already on that
        // edge of the screen grows the other way.
        let half = gap - gap / 2;
        let (far, near) = match axis {
            ResizeAxis::Width => (
                (
                    ResizeEdges {
                        right: true,
                        ..ResizeEdges::default()
                    },
                    Point::new(rect.right() + delta + gap / 2, rect.y),
                ),
                (
                    ResizeEdges {
                        left: true,
                        ..ResizeEdges::default()
                    },
                    Point::new(rect.x - delta - half, rect.y),
                ),
            ),
            ResizeAxis::Height => (
                (
                    ResizeEdges {
                        bottom: true,
                        ..ResizeEdges::default()
                    },
                    Point::new(rect.x, rect.bottom() + delta + gap / 2),
                ),
                (
                    ResizeEdges {
                        top: true,
                        ..ResizeEdges::default()
                    },
                    Point::new(rect.x, rect.y - delta - half),
                ),
            ),
        };
        match layout {
            LayoutKind::Scroll => {
                axis == ResizeAxis::Width
                    && self.outputs[output_index].workspaces[workspace_index]
                        .layout
                        .set_column_width(id, rect.w + delta, gap)
            }
            LayoutKind::MasterStack | LayoutKind::Deck | LayoutKind::CenterTile => {
                if axis != ResizeAxis::Width {
                    return false;
                }
                let is_master = self.outputs[output_index].workspaces[workspace_index]
                    .layout
                    .order()
                    .first()
                    == Some(&id);
                let usable = f64::from((self.viewport_of(output_index).w - gap).max(2));
                let scale = if layout == LayoutKind::CenterTile {
                    2.0
                } else {
                    1.0
                };
                let step = scale * f64::from(delta) / usable;
                let ratio = self.config.layout.master_ratio + if is_master { step } else { -step };
                self.set_master_ratio(ratio)
            }
            _ => self.resize_tiled_to(id, far.0, far.1) || self.resize_tiled_to(id, near.0, near.1),
        }
    }

    /// Set `[layout] master_ratio` for this session (a reload restores the
    /// configured value). Returns whether it changed.
    fn set_master_ratio(&mut self, ratio: f64) -> bool {
        let ratio = ratio.clamp(0.1, 0.9);
        if (ratio - self.config.layout.master_ratio).abs() < 1e-4 {
            return false;
        }
        self.config.layout.master_ratio = ratio;
        true
    }

    /// Current tiled rectangle of `id` on the given workspace.
    fn tiled_rect_of(
        &self,
        output_index: usize,
        workspace_index: usize,
        id: WindowId,
    ) -> Option<Rect> {
        self.build_snapshot(output_index, workspace_index)
            .placement_of(id)
            .map(|placement| placement.rect)
    }

    /// Smallest size an interactive resize gives a floating window.
    pub fn min_floating_size(&self, id: WindowId) -> Size {
        self.windows
            .get(&id)
            .and_then(Window::min_size)
            .unwrap_or(MIN_FLOATING_SIZE)
    }

    /// Enter or leave fullscreen for `id`, as a client asks with
    /// `xdg_toplevel.set_fullscreen`. The window is focused first, because
    /// fullscreen belongs to the active workspace.
    pub fn set_fullscreen(&mut self, id: WindowId, fullscreen: bool) -> bool {
        if !self.windows.contains_key(&id) || self.is_window_fullscreen(id) == fullscreen {
            return false;
        }
        self.focus_window(id);
        if self.focused_window() != Some(id) {
            return false;
        }
        self.toggle_fullscreen()
    }

    /// Whether `id` fills its output (without building a snapshot).
    pub fn is_window_fullscreen(&self, id: WindowId) -> bool {
        self.locate(id)
            .map(|(output, workspace, _)| {
                self.outputs[output].workspaces[workspace].fullscreen == Some(id)
            })
            .unwrap_or(false)
    }

    /// Pin or unpin the focused window. A tiled window is made floating
    /// first, because only floating windows can follow every workspace.
    fn toggle_pin(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if let Some(index) = self.sticky.iter().position(|window| *window == id) {
            self.sticky.remove(index);
            return true;
        }
        let floating = self.windows.get(&id).is_some_and(Window::is_floating);
        if !floating && !self.toggle_floating() {
            return false;
        }
        self.sticky.push(id);
        true
    }

    /// Whether `id` is pinned to every workspace of its output.
    pub fn is_pinned(&self, id: WindowId) -> bool {
        self.sticky.contains(&id)
    }

    /// Move pinned windows onto the active workspace of their output after a
    /// switch. Windows that stopped floating lose the pin.
    fn carry_sticky(&mut self) -> bool {
        let windows = &self.windows;
        self.sticky
            .retain(|id| windows.get(id).is_some_and(Window::is_floating));
        let mut moved = false;
        for id in self.sticky.clone() {
            let Some((output, workspace, true)) = self.locate(id) else {
                continue;
            };
            let active = self.outputs[output].active;
            if workspace == active {
                continue;
            }
            let source = &mut self.outputs[output].workspaces[workspace];
            source.floating.retain(|window| *window != id);
            if source.focused_floating == Some(id) {
                source.focused_floating = None;
            }
            let destination = &mut self.outputs[output].workspaces[active];
            destination.floating.push(id);
            // On an empty workspace the pinned window is the one to type into.
            if destination.focused_window().is_none() {
                destination.focused_floating = Some(id);
            }
            moved = true;
        }
        moved
    }

    /// Remove mark `name`, or every mark of the focused window.
    fn unmark(&mut self, name: Option<String>) {
        match name {
            Some(name) => {
                self.marks.remove(&name);
            }
            None => {
                if let Some(id) = self.focused_window() {
                    self.marks.retain(|_, window| *window != id);
                }
            }
        }
    }

    /// Marks carried by `id`, in name order.
    pub fn marks_of(&self, id: WindowId) -> Vec<&str> {
        self.marks
            .iter()
            .filter(|(_, window)| **window == id)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Maximize the focused window to the usable area (bars stay visible), or
    /// put it back where it was: its old floating rectangle, or the layout.
    fn toggle_maximize(&mut self) -> bool {
        let Some(id) = self.focused_window() else {
            return false;
        };
        if let Some(previous) = self.maximized.remove(&id) {
            return match previous {
                Some(rect) => self.make_floating(id, rect),
                None => {
                    self.windows.get(&id).is_some_and(Window::is_floating) && self.toggle_floating()
                }
            };
        }
        let previous = self
            .windows
            .get(&id)
            .filter(|window| window.is_floating())
            .map(Window::floating_rect);
        let viewport = self.viewport();
        let gap = smart_gap(&self.config.layout, 1).max(0);
        if !self.make_floating(id, SnapZone::Maximize.rect(viewport, gap)) {
            return false;
        }
        self.pip.remove(&id);
        self.maximized.insert(id, previous);
        true
    }

    /// Whether `id` sits in a tiling layout (not floating, and not on a
    /// workspace whose layout is `floating`).
    fn is_tiled(&self, id: WindowId) -> bool {
        self.locate(id)
            .is_some_and(|(output_index, workspace_index, floating)| {
                !floating
                    && !self.outputs[output_index].workspaces[workspace_index]
                        .layout_mode
                        .is_floating()
            })
    }

    /// Whether `id` is maximized with `maximize`.
    pub fn is_maximized(&self, id: WindowId) -> bool {
        self.maximized.contains_key(&id)
    }

    /// Maximize or restore `id`, as a client asks with
    /// `xdg_toplevel.set_maximized` (the title bar button).
    ///
    /// A tiled window is never maximized on a client's request: kitty and
    /// others ask for it when they open, which would lift every new window
    /// out of the layout into one shared full-size floating rectangle. The
    /// `maximize` binding still maximizes tiled windows.
    pub fn set_maximized(&mut self, id: WindowId, maximized: bool) -> bool {
        if !self.windows.contains_key(&id) || self.is_maximized(id) == maximized {
            return false;
        }
        if maximized && self.is_tiled(id) {
            return false;
        }
        self.focus_window(id);
        self.focused_window() == Some(id) && self.toggle_maximize()
    }

    /// Keep floating windows on screen after an output resize or margin change.
    /// Each window is clamped to the viewport of the output it belongs to,
    /// including the untiled windows of floating workspaces.
    fn clamp_floating_windows(&mut self) {
        let gap = smart_gap(&self.config.layout, 1).max(0);
        for index in 0..self.outputs.len() {
            let viewport = self.viewport_of(index);
            for workspace in &self.outputs[index].workspaces {
                // Windows of an infinite canvas may be anywhere; only
                // explicitly floating ones are kept on screen.
                for id in &workspace.floating {
                    if let Some(window) = self.windows.get_mut(id) {
                        // A maximized window follows the usable area as it
                        // grows or shrinks (a bar or dock coming or going).
                        let rect = if self.maximized.contains_key(id) {
                            SnapZone::Maximize.rect(viewport, gap)
                        } else {
                            clamp_into(window.floating_rect(), viewport)
                        };
                        window.set_floating_rect(rect);
                    }
                }
            }
        }
    }

    /// Remember the last tiled geometry of every window so toggling floating
    /// off can restore a sensible size and toggling floating on can start where
    /// the window was.
    fn refresh_tiled_rects(&mut self) {
        for output_index in 0..self.outputs.len() {
            let viewport = self.viewport_of(output_index);
            let gap = self.config.layout.gap;
            for workspace in &mut self.outputs[output_index].workspaces {
                if workspace.layout_mode == LayoutKind::Tree {
                    let order = workspace.layout.order();
                    let focused = workspace.layout.focused_window();
                    workspace.tree.sync(&order, focused, viewport, gap);
                }
            }
        }
        let mut placements = Vec::new();
        for output in &self.outputs {
            for workspace in &output.workspaces {
                for Placement { window, rect } in workspace.layout.placements() {
                    placements.push((window, rect));
                }
            }
        }
        for (id, rect) in placements {
            if let Some(window) = self.windows.get_mut(&id) {
                window.set_last_tiled_rect(rect);
            }
        }
    }
}

/// Distance between two rectangles along one axis, measured between their
/// nearest edges: the vertical gap for side-by-side monitors, the horizontal gap
/// for stacked ones.
fn axis_distance(rect: Rect, origin: Rect, horizontal: bool) -> i64 {
    let (start, end, other_start, other_end) = if horizontal {
        (rect.y, rect.bottom(), origin.y, origin.bottom())
    } else {
        (rect.x, rect.right(), origin.x, origin.right())
    };
    let gap = (other_start - end).max(start - other_end).max(0);
    i64::from(gap)
}

/// Fit a rectangle inside a viewport, shrinking it first when it is too big.
fn clamp_into(rect: Rect, viewport: Rect) -> Rect {
    let size = rect.size().clamp_to(viewport.size());
    let x = rect
        .x
        .clamp(viewport.x, (viewport.right() - size.w).max(viewport.x));
    let y = rect
        .y
        .clamp(viewport.y, (viewport.bottom() - size.h).max(viewport.y));
    Rect::new(x, y, size.w, size.h)
}

/// Neighbour offset in flat strip order for layouts without 2D neighbours.
fn order_delta(direction: Direction) -> isize {
    match direction {
        Direction::Left | Direction::Up => -1,
        Direction::Right | Direction::Down => 1,
    }
}

/// Move focus in the direction the *resolved* layout understands.
fn focus_in_layout(workspace: &mut Workspace, direction: Direction) -> bool {
    match workspace.effective_layout() {
        LayoutKind::Scroll => workspace.layout.focus_direction(direction),
        // Hidden windows have no on-screen neighbours: next/previous cycles
        // through every window, wrapping around.
        LayoutKind::Monocle | LayoutKind::Deck => {
            workspace.layout.focus_order_cycle(order_delta(direction))
        }
        _ => workspace
            .layout
            .focus_order_neighbor(order_delta(direction)),
    }
}

/// Move the focused window in the direction the resolved layout understands.
fn move_in_layout(workspace: &mut Workspace, direction: Direction) -> bool {
    if workspace.effective_layout() == LayoutKind::Scroll {
        workspace.layout.move_window(direction)
    } else {
        workspace.layout.move_order_neighbor(order_delta(direction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Direction;
    use crate::rules::WindowRule;

    /// Most tests exercise the scrolling strip, the default before the
    /// pointer-driven tree became it.
    fn wm() -> Wm {
        layout_wm(LayoutKind::Scroll)
    }

    fn open(wm: &mut Wm, count: usize) -> Vec<WindowId> {
        (0..count)
            .map(|index| {
                wm.create_window(NewWindow {
                    app_id: format!("app-{index}"),
                    title: format!("Window {index}"),
                    min_size: None,
                })
            })
            .collect()
    }

    #[test]
    fn an_unresizable_window_floats_centred_at_its_size() {
        let mut wm = wm();
        let tiled = open(&mut wm, 1)[0];
        let dialog = wm.create_window(NewWindow::default());
        let effects = wm.float_dialog(dialog, Size::new(440, 300));
        assert!(effects.layout_changed);
        let snapshot = wm.snapshot();
        let placement = snapshot.placement_of(dialog).expect("placed");
        assert_eq!((placement.rect.w, placement.rect.h), (440, 300));
        let viewport = snapshot.viewport;
        assert_eq!(placement.rect.x + 220, viewport.x + viewport.w / 2);
        assert!(wm.window(dialog).expect("dialog").is_floating());
        assert!(!wm.window(tiled).expect("tiled").is_floating());
        // Once floating, nothing more happens; an empty size never floats.
        assert!(!wm.float_dialog(dialog, Size::new(440, 300)).layout_changed);
        assert!(!wm.float_dialog(tiled, Size::new(0, 300)).layout_changed);
    }

    #[test]
    fn new_window_takes_focus_and_gets_a_placement() {
        let mut wm = wm();
        let first = wm.create_window(NewWindow::default());
        let second = wm.create_window(NewWindow::default());

        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert_eq!(snapshot.focused, Some(second));
        assert_eq!(snapshot.columns, 2);
        assert!(snapshot.placement_of(first).is_some());
        assert_eq!(wm.window_count(), 2);
    }

    #[test]
    fn placements_never_exceed_the_output() {
        let mut wm = wm();
        open(&mut wm, 6);
        let snapshot = wm.snapshot();
        for placement in &snapshot.placements {
            // Columns may be scrolled outside the viewport, but their vertical
            // extent and width always match the usable area.
            assert!(placement.rect.y >= snapshot.viewport.y);
            assert!(placement.rect.bottom() <= snapshot.viewport.bottom());
            assert!(placement.rect.w > 0 && placement.rect.h > 0);
            assert!(placement.rect.w <= snapshot.viewport.w);
        }

        let focused = snapshot.focused.expect("a window is focused");
        let rect = snapshot
            .placement_of(focused)
            .expect("focused placement")
            .rect;
        assert_eq!(
            snapshot.output.intersection(rect),
            Some(rect),
            "the focused window is always fully visible"
        );
    }

    #[test]
    fn closing_requests_a_close_but_keeps_the_window() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        let effects = wm.dispatch(Action::Close);
        assert_eq!(effects.close_requested, Some(ids[1]));
        assert_eq!(wm.window_count(), 2);

        assert!(wm.remove_window(ids[1]));
        assert_eq!(wm.snapshot().focused, Some(ids[0]));
        assert_eq!(wm.snapshot().placements.len(), 1);
    }

    #[test]
    fn fullscreen_covers_the_output_and_restores_afterwards() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);

        let effects = wm.dispatch(Action::ToggleFullscreen);
        assert!(effects.layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1);
        assert_eq!(snapshot.placements[0].window, ids[1]);
        assert_eq!(
            snapshot.placements[0].rect, snapshot.output,
            "fullscreen ignores the outer margin"
        );
        assert!(snapshot.is_fullscreen(ids[1]));

        wm.dispatch(Action::ToggleFullscreen);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert!(!snapshot.is_fullscreen(ids[1]));
    }

    #[test]
    fn panels_shrink_the_viewport_but_not_fullscreen() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        let margin = wm.config().layout.outer_margin;
        let full = wm.viewport();

        // A 30 px bar along the top edge.
        assert!(wm.set_usable_area(0, Rect::new(0, 30, 1280, 770)));
        assert!(
            !wm.set_usable_area(0, Rect::new(0, 30, 1280, 770)),
            "an unchanged area is not a change"
        );
        assert_eq!(
            wm.active_output().usable_area(),
            Rect::new(0, 30, 1280, 770)
        );
        let snapshot = wm.snapshot();
        assert_eq!(
            snapshot.viewport,
            Rect::new(margin, 30 + margin, full.w, full.h - 30)
        );
        for placement in &snapshot.placements {
            assert!(placement.rect.y >= 30 + margin, "{placement:?}");
            assert!(placement.rect.bottom() <= snapshot.viewport.bottom());
        }

        wm.dispatch(Action::ToggleFullscreen);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements[0].window, ids[1]);
        assert_eq!(snapshot.placements[0].rect, Rect::new(0, 0, 1280, 800));
        wm.dispatch(Action::ToggleFullscreen);

        // The bar goes away: windows get the space back.
        assert!(wm.set_usable_area(0, Rect::new(0, 0, 1280, 800)));
        assert_eq!(wm.snapshot().viewport, full);
        assert!(wm
            .snapshot()
            .placements
            .iter()
            .any(|placement| placement.rect.y == margin));
    }

    #[test]
    fn reserved_edges_follow_output_resizes_and_keep_floating_windows_clear() {
        let mut wm = wm();
        let ids = open(&mut wm, 1);
        wm.dispatch(Action::ToggleFloating);
        wm.move_floating_to(ids[0], 0, 0);
        let margin = wm.config().layout.outer_margin;
        let rect = wm.snapshot().placement_of(ids[0]).expect("placed").rect;
        assert_eq!(rect.x, margin);

        // A 40 px dock on the left pushes the floating window out of its way.
        assert!(wm.set_usable_area(0, Rect::new(40, 0, 1240, 800)));
        let rect = wm.snapshot().placement_of(ids[0]).expect("placed").rect;
        assert_eq!(rect.x, 40 + margin);

        // The dock keeps its edge when the output grows.
        wm.set_output_size(Size::new(1920, 1080));
        assert_eq!(
            wm.active_output().usable_area(),
            Rect::new(40, 0, 1880, 1080)
        );
        assert_eq!(
            wm.snapshot().viewport,
            Rect::new(40 + margin, margin, 1880 - 2 * margin, 1080 - 2 * margin)
        );
        assert!(!wm.set_usable_area(7, Rect::new(0, 0, 10, 10)));
    }

    #[test]
    fn floating_toggle_round_trips_to_the_previous_geometry() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        let tiled = wm
            .snapshot()
            .placement_of(ids[1])
            .map(|p| p.rect)
            .expect("the second window has a placement");

        wm.dispatch(Action::ToggleFloating);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert!(snapshot.is_floating(ids[1]));
        assert_eq!(
            snapshot.placement_of(ids[1]).map(|p| p.rect),
            Some(tiled),
            "floating a window keeps it where it was"
        );
        assert_eq!(snapshot.focused, Some(ids[1]));

        wm.dispatch(Action::ToggleFloating);
        let snapshot = wm.snapshot();
        assert!(!snapshot.is_floating(ids[1]));
        assert_eq!(snapshot.focused, Some(ids[1]));
    }

    #[test]
    fn workspaces_are_created_on_demand_and_keep_their_windows() {
        let mut wm = wm();
        let first = wm.create_window(NewWindow::default());

        let effects = wm.dispatch(Action::Workspace { index: 3 });
        assert!(effects.workspace_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_index, 2);
        assert_eq!(snapshot.workspace_count, 3);
        assert!(snapshot.placements.is_empty());
        assert_eq!(snapshot.focused, None);

        let second = wm.create_window(NewWindow::default());
        assert_eq!(wm.snapshot().focused, Some(second));

        wm.dispatch(Action::WorkspacePrev);
        wm.dispatch(Action::WorkspacePrev);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_index, 0);
        assert_eq!(snapshot.focused, Some(first));
        assert_eq!(snapshot.placements.len(), 1);

        assert!(wm.dispatch(Action::WorkspacePrev).workspace_changed);
        assert_eq!(
            wm.snapshot().workspace_position,
            WorkspacePosition { x: -1, y: 0 }
        );
    }

    #[test]
    fn spatial_navigation_lazily_creates_and_revisits_signed_coordinates() {
        let mut wm = wm();
        let first = wm.create_window(NewWindow::default());

        for (direction, x, y, count) in [
            (Direction::Up, 0, -1, 2),
            (Direction::Right, 1, -1, 3),
            (Direction::Down, 1, 0, 4),
        ] {
            assert!(
                wm.dispatch(Action::WorkspaceNavigate { direction })
                    .workspace_changed
            );
            let snapshot = wm.snapshot();
            assert_eq!(snapshot.workspace_position, WorkspacePosition { x, y });
            assert_eq!(snapshot.workspace_count, count, "cells are created lazily");
        }
        assert!(
            wm.dispatch(Action::WorkspaceNavigate {
                direction: Direction::Left
            })
            .workspace_changed
        );

        // Back home: the empty cells visited on the way are gone again.
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_position, WorkspacePosition::default());
        assert_eq!(snapshot.workspace_count, 1);
        assert_eq!(snapshot.focused, Some(first));
        assert_eq!(snapshot.placements.len(), 1);
    }

    #[test]
    fn moving_a_floating_window_keeps_its_id_mode_and_geometry() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        wm.dispatch(Action::ToggleFloating);
        let original = wm
            .snapshot()
            .placement_of(id)
            .map(|placement| placement.rect);

        let effects = wm.dispatch(Action::MoveToWorkspace {
            direction: Direction::Up,
        });
        assert!(effects.workspace_changed);
        let moved = wm.snapshot();
        assert_eq!(moved.workspace_position, WorkspacePosition { x: 0, y: -1 });
        assert_eq!(moved.focused, Some(id));
        assert!(moved.is_floating(id));
        assert_eq!(
            moved.placement_of(id).map(|placement| placement.rect),
            original
        );

        assert!(
            wm.dispatch(Action::WorkspaceNavigate {
                direction: Direction::Down,
            })
            .workspace_changed
        );
        assert!(wm.snapshot().placements.is_empty());
        assert!(
            wm.dispatch(Action::WorkspaceNavigate {
                direction: Direction::Up,
            })
            .workspace_changed
        );
        assert_eq!(wm.snapshot().focused, Some(id));
    }

    #[test]
    fn floating_resize_respects_client_minimum_and_viewport_bounds() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow {
            min_size: Some(Size::new(200, 100)),
            ..NewWindow::default()
        });
        wm.dispatch(Action::ToggleFloating);

        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: 10_000,
            })
            .layout_changed
        );
        let expanded = wm
            .snapshot()
            .placement_of(id)
            .expect("floating placement")
            .rect;
        let viewport = wm.snapshot().viewport;
        assert_eq!(expanded.w, viewport.w);
        assert!(expanded.x >= viewport.x);
        assert!(expanded.right() <= viewport.right());

        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Height,
                delta: -64,
            })
            .layout_changed
        );
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Height,
                delta: 64,
            })
            .layout_changed
        );
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Height,
                delta: -10_000,
            })
            .layout_changed
        );
        let resized = wm
            .snapshot()
            .placement_of(id)
            .expect("floating placement")
            .rect;
        assert_eq!(resized.h, 100);
        assert!(resized.y >= viewport.y);
        assert!(resized.bottom() <= viewport.bottom());
    }

    #[test]
    fn resize_action_leaves_a_lone_tree_window_alone() {
        let mut wm = layout_wm(LayoutKind::Tree);
        let id = wm.create_window(NewWindow::default());
        let original = wm
            .snapshot()
            .placement_of(id)
            .expect("tiled placement")
            .rect;
        assert!(
            !wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: 32,
            })
            .layout_changed
        );
        assert_eq!(
            wm.snapshot()
                .placement_of(id)
                .map(|placement| placement.rect),
            Some(original)
        );
    }

    #[test]
    fn resize_action_moves_the_border_between_tree_windows() {
        let mut wm = layout_wm(LayoutKind::Tree);
        let ids = open(&mut wm, 2);
        let rect = |wm: &Wm, id| wm.snapshot().placement_of(id).expect("placed").rect;
        let (left, right) = (rect(&wm, ids[0]), rect(&wm, ids[1]));
        assert_eq!(left.y, right.y, "side by side");

        // The focused window is the new one, on the right: it grows left.
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: 40,
            })
            .layout_changed
        );
        assert_eq!(rect(&wm, ids[1]).w, right.w + 40);
        assert_eq!(rect(&wm, ids[1]).right(), right.right());
        assert_eq!(rect(&wm, ids[0]).w, left.w - 40);

        // A pointer drag puts the border where the pointer is.
        let border = left.x + 300;
        let edges = ResizeEdges {
            right: true,
            ..ResizeEdges::default()
        };
        assert!(wm.can_resize_tiled(ids[0]));
        // The left window has no neighbour on its left: a grab there drags
        // its right border instead.
        let left_edge = ResizeEdges {
            left: true,
            ..ResizeEdges::default()
        };
        assert_eq!(wm.tiled_resize_edges(ids[0], left_edge), edges);
        assert!(wm.resize_tiled_to(ids[0], edges, Point::new(border, left.y + 10)));
        let gap = wm.config().layout.gap;
        assert_eq!(rect(&wm, ids[0]).right(), border - gap / 2);
        assert_eq!(rect(&wm, ids[1]).x, border - gap / 2 + gap);
    }

    #[test]
    fn resize_action_changes_column_and_master_widths() {
        let mut wm = layout_wm(LayoutKind::Scroll);
        let id = wm.create_window(NewWindow::default());
        let before = wm.snapshot().placement_of(id).expect("placed").rect;
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: -64,
            })
            .layout_changed
        );
        let after = wm.snapshot().placement_of(id).expect("placed").rect;
        assert!(
            (after.w - (before.w - 64)).abs() <= 1,
            "{before:?} -> {after:?}"
        );

        let mut wm = layout_wm(LayoutKind::MasterStack);
        let ids = open(&mut wm, 2);
        let ratio = wm.config().layout.master_ratio;
        assert!(wm.focus_window(ids[0]));
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: 64,
            })
            .layout_changed
        );
        assert!(wm.config().layout.master_ratio > ratio);
        assert!(!wm.can_resize_tiled(WindowId(9999)));
    }

    #[test]
    fn focus_cycle_wraps_through_visible_windows() {
        let mut wm = wm();
        let a = wm.create_window(NewWindow::default());
        let b = wm.create_window(NewWindow::default());
        let c = wm.create_window(NewWindow::default());
        let order: Vec<WindowId> = wm.snapshot().windows().collect();
        assert_eq!(order.len(), 3);
        let start = wm.focused_window().expect("focused");
        let mut seen = vec![start];
        for _ in 0..3 {
            assert!(wm.dispatch(Action::FocusCycle { delta: 1 }).focus_changed);
            seen.push(wm.focused_window().expect("focused"));
        }
        assert_eq!(seen.first(), seen.last(), "three steps wrap around");
        for id in [a, b, c] {
            assert!(seen.contains(&id));
        }
        wm.dispatch(Action::FocusCycle { delta: -1 });
        assert_eq!(wm.focused_window(), Some(seen[2]));
    }

    #[test]
    fn move_to_workspace_index_creates_and_follows() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        let effects = wm.dispatch(Action::MoveToWorkspaceIndex { index: 3 });
        assert!(effects.workspace_changed);
        assert_eq!(wm.snapshot().workspace_index, 2);
        assert_eq!(wm.focused_window(), Some(id));
        assert!(wm.workspace_count() >= 3);
        // Already there: nothing to do.
        assert!(
            !wm.dispatch(Action::MoveToWorkspaceIndex { index: 3 })
                .workspace_changed
        );
        wm.dispatch(Action::Workspace { index: 1 });
        assert!(wm.snapshot().placement_of(id).is_none());
    }

    #[test]
    fn huge_workspace_indexes_are_refused_without_creating_workspaces() {
        // `veryonctl workspace 99999999` used to create every workspace up to
        // the index (quadratically), hanging the compositor until it ran out
        // of memory.
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        for index in [1_000_000, usize::MAX] {
            assert!(!wm.dispatch(Action::Workspace { index }).workspace_changed);
            assert!(
                !wm.dispatch(Action::MoveToWorkspaceIndex { index })
                    .workspace_changed
            );
        }
        assert_eq!(wm.workspace_count(), 1);
        assert_eq!(wm.focused_window(), Some(id));
        // Ordinary indexes keep working.
        assert!(
            wm.dispatch(Action::Workspace { index: 9 })
                .workspace_changed
        );
        assert_eq!(wm.workspace_count(), 9);
    }

    #[test]
    fn center_gaps_and_opacity_actions() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        assert!(!wm.dispatch(Action::CenterFloating).layout_changed);
        wm.dispatch(Action::ToggleFloating);
        let viewport = wm.snapshot().viewport;
        wm.move_floating_to(id, viewport.x, viewport.y);
        wm.dispatch(Action::CenterFloating);
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert!((rect.x - viewport.x - (viewport.w - rect.w) / 2).abs() <= 1);

        let gap = wm.config().layout.gap;
        assert!(wm.dispatch(Action::Gaps { delta: 4 }).layout_changed);
        assert_eq!(wm.config().layout.gap, gap + 4);
        wm.dispatch(Action::Gaps { delta: -1000 });
        assert_eq!(wm.config().layout.gap, 0);
        assert!(!wm.dispatch(Action::Gaps { delta: -4 }).layout_changed);

        assert!(wm.dispatch(Action::Opacity { delta: -30 }).layout_changed);
        let opacity = wm.snapshot().placement_of(id).expect("placement").opacity;
        assert!((opacity - 0.7).abs() < 1e-4);
        wm.dispatch(Action::Opacity { delta: -1000 });
        let opacity = wm.snapshot().placement_of(id).expect("placement").opacity;
        assert!((opacity - 0.1).abs() < 1e-4);
    }

    #[test]
    fn theme_actions_change_the_runtime_theme() {
        use crate::{action::ThemeOp, theme::ThemeMode};

        let mut wm = wm();
        assert_eq!(wm.config().theme.mode, ThemeMode::Dark);
        assert!(
            wm.dispatch(Action::Theme {
                op: ThemeOp::Toggle
            })
            .theme_changed
        );
        assert_eq!(wm.config().theme.mode, ThemeMode::Light);
        assert!(
            !wm.dispatch(Action::Theme {
                op: ThemeOp::Mode {
                    mode: ThemeMode::Light
                }
            })
            .theme_changed
        );

        wm.dispatch(Action::Theme {
            op: ThemeOp::NextPreset,
        });
        assert_eq!(wm.config().theme.seed, crate::theme::PRESETS[1].0);

        wm.dispatch(Action::Theme {
            op: ThemeOp::NextVariant,
        });
        assert_eq!(wm.config().theme.variant, crate::theme::VARIANTS[1]);

        wm.dispatch(Action::Theme {
            op: ThemeOp::NextDesign,
        });
        assert_eq!(wm.config().theme.design, crate::theme::DESIGNS[1]);
        assert!(
            wm.dispatch(Action::Theme {
                op: ThemeOp::Design {
                    design: "neon".into()
                }
            })
            .theme_changed
        );
        assert!(wm.config().theme.design().glow);

        assert!(
            wm.dispatch(Action::Theme {
                op: ThemeOp::Seed {
                    seed: "#123456".into()
                }
            })
            .theme_changed
        );
        assert_eq!(wm.config().theme.seed, "#123456");
    }

    #[test]
    fn move_floating_to_clamps_and_ignores_tiled_windows() {
        let mut wm = wm();
        let tiled = wm.create_window(NewWindow::default());
        assert!(!wm.move_floating_to(tiled, 10, 10));

        let id = wm.create_window(NewWindow::default());
        wm.dispatch(Action::ToggleFloating);
        let viewport = wm.snapshot().viewport;
        let size = wm
            .snapshot()
            .placement_of(id)
            .expect("placement")
            .rect
            .size();

        assert!(wm.move_floating_to(id, viewport.x + 5, viewport.y));
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert_eq!((rect.x, rect.y), (viewport.x + 5, viewport.y));
        assert_eq!(rect.size(), size);
        assert!(!wm.move_floating_to(id, viewport.x + 5, viewport.y));

        wm.move_floating_to(id, i32::MIN, i32::MAX);
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert_eq!(rect.x, viewport.x);
        assert!(rect.bottom() <= viewport.bottom());
    }

    #[test]
    fn resize_floating_to_respects_minimum_size_viewport_and_tiling() {
        let mut wm = wm();
        let tiled = wm.create_window(NewWindow::default());
        assert!(!wm.resize_floating_to(tiled, Rect::new(0, 0, 300, 300)));

        let id = wm.create_window(NewWindow {
            min_size: Some(Size::new(200, 100)),
            ..NewWindow::default()
        });
        wm.dispatch(Action::ToggleFloating);
        let viewport = wm.snapshot().viewport;
        assert_eq!(wm.min_floating_size(id), Size::new(200, 100));

        assert!(wm.resize_floating_to(id, Rect::new(viewport.x + 10, viewport.y + 10, 400, 300)));
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert_eq!(rect, Rect::new(viewport.x + 10, viewport.y + 10, 400, 300));

        wm.resize_floating_to(id, Rect::new(viewport.x, viewport.y, 5, 5));
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert_eq!(rect.size(), Size::new(200, 100));

        wm.resize_floating_to(id, Rect::new(viewport.x, viewport.y, i32::MAX, i32::MAX));
        let rect = wm.snapshot().placement_of(id).expect("placement").rect;
        assert!(rect.right() <= viewport.right() && rect.bottom() <= viewport.bottom());
    }

    #[test]
    fn client_fullscreen_requests_focus_and_toggle_only_on_change() {
        let mut wm = wm();
        let first = wm.create_window(NewWindow::default());
        let _second = wm.create_window(NewWindow::default());
        assert!(wm.set_fullscreen(first, true));
        assert_eq!(wm.focused_window(), Some(first));
        assert!(wm.snapshot().is_fullscreen(first));
        assert!(!wm.set_fullscreen(first, true));
        assert!(wm.set_fullscreen(first, false));
        assert!(!wm.snapshot().is_fullscreen(first));
        assert!(!wm.set_fullscreen(WindowId(9999), true));
    }

    #[test]
    fn floating_move_keeps_geometry_inside_the_viewport() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        wm.dispatch(Action::ToggleFloating);
        let initial = wm
            .snapshot()
            .placement_of(id)
            .expect("floating placement")
            .rect;

        assert!(
            wm.dispatch(Action::MoveFloating {
                direction: Direction::Right,
                delta: 32,
            })
            .layout_changed
        );
        let moved = wm
            .snapshot()
            .placement_of(id)
            .expect("floating placement")
            .rect;
        assert_eq!(moved.x, initial.x + 32);
        assert_eq!(moved.size(), initial.size());

        assert!(
            wm.dispatch(Action::MoveFloating {
                direction: Direction::Left,
                delta: i32::MAX,
            })
            .layout_changed
        );
        let clamped = wm
            .snapshot()
            .placement_of(id)
            .expect("floating placement")
            .rect;
        let viewport = wm.snapshot().viewport;
        assert_eq!(clamped.x, viewport.x);
        assert!(clamped.y >= viewport.y);
        assert!(clamped.right() <= viewport.right());
        assert!(clamped.bottom() <= viewport.bottom());
    }

    #[test]
    fn coordinate_overflow_rejects_navigation_without_mutating_state() {
        let position = WorkspacePosition { x: i64::MAX, y: 0 };
        assert_eq!(position.offset(Direction::Right), None);
        assert_eq!(
            position.offset(Direction::Up),
            Some(WorkspacePosition { x: i64::MAX, y: -1 })
        );
    }

    #[test]
    fn focus_and_move_actions_drive_the_layout() {
        let mut wm = wm();
        let ids = open(&mut wm, 3);

        wm.dispatch(Action::Focus {
            direction: Direction::Left,
        });
        assert_eq!(wm.focused_window(), Some(ids[1]));

        wm.dispatch(Action::Move {
            direction: Direction::Left,
        });
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.columns, 2);
        assert_eq!(snapshot.focused, Some(ids[1]));
        let top = snapshot.placement_of(ids[0]).expect("first window").rect;
        let moved = snapshot.placement_of(ids[1]).expect("moved window").rect;
        assert_eq!(moved.x, top.x, "both windows share a column");
        assert_eq!(moved.w, top.w);
        assert!(
            moved.y > top.y,
            "moved window is stacked under the previous one"
        );
        assert_eq!(moved.bottom(), snapshot.viewport.bottom());
    }

    #[test]
    fn resizing_the_output_reflows_every_window() {
        let mut wm = wm();
        let ids = open(&mut wm, 3);
        wm.set_output_size(Size::new(800, 600));

        let snapshot = wm.snapshot();
        assert_eq!(snapshot.output, Rect::new(0, 0, 800, 600));
        assert_eq!(snapshot.viewport.w, 776);
        for id in ids {
            let rect = snapshot
                .placement_of(id)
                .map(|p| p.rect)
                .expect("every open window has a placement");
            assert!(rect.w <= snapshot.viewport.w);
            assert!(rect.h <= snapshot.viewport.h);
        }
    }

    #[test]
    fn focusing_a_window_from_another_workspace_switches_to_it() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        wm.dispatch(Action::Workspace { index: 2 });
        open(&mut wm, 1);

        assert!(wm.focus_window(ids[0]));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_index, 0);
        assert_eq!(snapshot.focused, Some(ids[0]));
    }

    #[test]
    fn spawn_and_reload_are_reported_as_effects() {
        let mut wm = wm();
        let effects = wm.dispatch(Action::Spawn {
            command: "foot".into(),
        });
        assert_eq!(effects.spawn, vec!["foot".to_string()]);

        assert!(wm.dispatch(Action::ReloadConfig).reload_config);
        assert!(wm.dispatch(Action::Quit).quit);
    }

    #[test]
    fn removing_a_window_cleans_floating_and_fullscreen_state() {
        let mut wm = wm();
        let ids = open(&mut wm, 1);
        wm.dispatch(Action::ToggleFullscreen);
        assert!(wm.remove_window(ids[0]));

        let snapshot = wm.snapshot();
        assert!(snapshot.placements.is_empty());
        assert_eq!(snapshot.focused, None);
        assert_eq!(wm.workspace_count(), 1);
    }

    #[test]
    fn focus_clicking_a_floating_window_raises_it() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        wm.dispatch(Action::Focus {
            direction: Direction::Left,
        });
        wm.dispatch(Action::ToggleFloating);
        assert_eq!(wm.focused_window(), Some(ids[0]));

        wm.focus_window(ids[1]);
        assert_eq!(wm.focused_window(), Some(ids[1]));
    }

    #[test]
    fn zero_sized_output_never_panics_or_produces_invalid_geometry() {
        let mut wm = wm();
        open(&mut wm, 2);
        wm.set_output_size(Size::new(0, 0));
        let snapshot = wm.snapshot();
        assert!(snapshot.output.is_empty());
        assert!(snapshot.viewport.w >= 0);
    }

    fn wm_with_rules(rules: Vec<WindowRule>) -> Wm {
        let config = Config {
            rules: crate::rules::RuleSet::new(rules).expect("valid rules"),
            ..Config::default()
        };
        Wm::new(config, "VERYON-TEST", Size::new(1280, 800))
    }

    fn rule(app_id: &str) -> WindowRule {
        WindowRule {
            app_id: Some(crate::rules::Glob::new(app_id).expect("valid glob")),
            ..WindowRule::default()
        }
    }

    #[test]
    fn switching_to_master_stack_retiles_and_reorders_focus() {
        let mut wm = wm();
        let ids = open(&mut wm, 3);

        assert!(
            wm.dispatch(Action::Layout {
                kind: LayoutKind::MasterStack
            })
            .layout_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::MasterStack);
        assert_eq!(snapshot.placements.len(), 3);
        assert_eq!(
            snapshot.placement_of(ids[0]).expect("master").rect,
            Rect::new(12, 12, 749, 776)
        );
        assert_eq!(snapshot.focused, Some(ids[2]));

        // In a flat layout left/right move through the strip order.
        assert!(
            wm.dispatch(Action::Focus {
                direction: Direction::Left
            })
            .focus_changed
        );
        assert_eq!(wm.focused_window(), Some(ids[1]));
        assert!(
            wm.dispatch(Action::Move {
                direction: Direction::Left
            })
            .layout_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(wm.focused_window(), Some(ids[1]));
        assert_eq!(
            snapshot.placement_of(ids[1]).expect("master").rect.w,
            749,
            "the moved window became the master"
        );
    }

    #[test]
    fn layout_next_cycles_and_auto_resolves_from_window_count() {
        let mut wm = wm();
        open(&mut wm, 4);

        // Default is scroll; next is master-stack, then dwindle, then auto.
        assert!(wm.dispatch(Action::LayoutNext).layout_changed);
        assert_eq!(wm.snapshot().layout, LayoutKind::MasterStack);
        assert!(wm.dispatch(Action::LayoutNext).layout_changed);
        assert_eq!(wm.snapshot().layout, LayoutKind::Dwindle);
        assert!(wm.dispatch(Action::LayoutNext).layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Dwindle, "auto picks dwindle");
        assert_eq!(
            wm.active_output().active_workspace().layout_mode(),
            LayoutKind::Auto
        );
    }

    #[test]
    fn the_dynamic_canvas_draws_every_window_scaled_from_one_frame() {
        let mut wm = wm();
        let ids = open(&mut wm, 3);
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Orbit,
        });
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Orbit);
        let frame = crate::orbit::frame(snapshot.viewport);
        assert_eq!(snapshot.placements.len(), 3);
        for placement in &snapshot.placements {
            assert_eq!(placement.rect, frame, "configured at the frame");
            let shown = placement.shown.expect("drawn on the ring");
            assert!(shown.w < frame.w && crate::orbit::visible(shown));
        }

        // Focus mode brings the focused window up and sends the rest away.
        let focused = wm.focused_window().expect("focus");
        assert!(wm.orbit_set_focus(true));
        assert!(!wm.orbit_set_focus(true), "already there");
        for placement in &wm.snapshot().placements {
            let shown = placement.shown.expect("shown");
            if placement.window == focused {
                assert_eq!(shown, frame);
            } else {
                assert!(!crate::orbit::visible(shown));
            }
        }
        assert!(wm.orbit_set_focus(false));

        // Dragging and dropping trade seats; growing changes sizes.
        let before = wm.snapshot();
        assert!(wm.orbit_grow(ids[0], 1.5));
        assert!(wm.orbit_drop(ids[0], ids[1]));
        assert_ne!(wm.snapshot(), before);
        assert_eq!(wm.orbit_next_mode(), Some(crate::orbit::OrbitMode::Spin));
        assert!(wm.orbit_advance(0.05));

        // Other layouts have no ring.
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Grid,
        });
        assert!(wm.orbit().is_none());
        assert!(!wm.orbit_set_focus(true));
        assert!(wm.snapshot().placements.iter().all(|p| p.shown.is_none()));
        // Closing a window forgets it.
        wm.remove_window(ids[0]);
        assert_eq!(
            wm.active_output().active_workspace().orbit().weight(ids[0]),
            1.0
        );
    }

    #[test]
    fn layout_next_visits_every_layout_and_wraps_to_scroll() {
        let mut wm = wm();
        open(&mut wm, 2);
        let mut seen = vec![wm.active_output().active_workspace().layout_mode()];
        for _ in 1..LayoutKind::SELECTABLE.len() {
            assert!(wm.dispatch(Action::LayoutNext).layout_changed);
            seen.push(wm.active_output().active_workspace().layout_mode());
        }
        assert_eq!(seen, LayoutKind::SELECTABLE.to_vec());
        assert_eq!(seen.last(), Some(&LayoutKind::Orbit));

        assert!(wm.dispatch(Action::LayoutNext).layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Scroll);
        assert_eq!(snapshot.placements.len(), 2);
        assert!(snapshot.placements.iter().all(|p| !p.floating));
    }

    #[test]
    fn monocle_shows_only_the_focused_window_and_cycles_through_the_rest() {
        let mut wm = wm();
        let ids = open(&mut wm, 3);

        assert!(
            wm.dispatch(Action::Layout {
                kind: LayoutKind::Monocle
            })
            .layout_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Monocle);
        assert_eq!(snapshot.placements.len(), 1, "the others are unmapped");
        assert_eq!(
            snapshot.placement_of(ids[2]).expect("focused").rect,
            snapshot.viewport
        );
        assert!(snapshot.placement_of(ids[0]).is_none());

        // Next/previous wrap around, since hidden windows have no neighbours.
        assert!(
            wm.dispatch(Action::Focus {
                direction: Direction::Right
            })
            .focus_changed
        );
        assert_eq!(wm.focused_window(), Some(ids[0]));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.windows().collect::<Vec<_>>(), vec![ids[0]]);

        assert!(
            wm.dispatch(Action::Focus {
                direction: Direction::Left
            })
            .focus_changed
        );
        assert_eq!(wm.focused_window(), Some(ids[2]));
        wm.dispatch(Action::Focus {
            direction: Direction::Up,
        });
        assert_eq!(wm.focused_window(), Some(ids[1]));

        // Alt-tab reaches hidden windows too.
        assert!(wm.dispatch(Action::FocusCycle { delta: 1 }).focus_changed);
        assert_eq!(wm.focused_window(), Some(ids[2]));

        // Closing the visible window reveals the next focus target.
        wm.remove_window(ids[2]);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1);
        assert_eq!(snapshot.focused, Some(snapshot.placements[0].window));

        wm.remove_window(ids[0]);
        wm.remove_window(ids[1]);
        let snapshot = wm.snapshot();
        assert!(snapshot.placements.is_empty());
        assert_eq!(snapshot.focused, None);
    }

    #[test]
    fn monocle_keeps_floating_windows_and_fullscreen_on_top() {
        let mut wm = wm_with_rules(vec![WindowRule {
            floating: Some(true),
            ..rule("mpv")
        }]);
        let tiled = open(&mut wm, 2);
        let video = wm.create_window(NewWindow {
            app_id: "mpv".into(),
            ..NewWindow::default()
        });
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Monocle,
        });

        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert!(snapshot.is_floating(video));
        assert_eq!(snapshot.focused, Some(video));
        // The tiled window shown is the layout's focus, not the floating one.
        assert!(snapshot.placement_of(tiled[1]).is_some());

        wm.focus_window(tiled[0]);
        assert!(wm.dispatch(Action::ToggleFullscreen).layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1);
        assert!(snapshot.is_fullscreen(tiled[0]));
    }

    #[test]
    fn deck_shows_the_master_and_the_last_focused_stack_window() {
        let mut wm = wm();
        let ids = open(&mut wm, 4);
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Deck,
        });

        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Deck);
        assert_eq!(snapshot.placements.len(), 2);
        assert_eq!(
            snapshot.placement_of(ids[0]).expect("master").rect,
            Rect::new(12, 12, 749, 776)
        );
        assert_eq!(
            snapshot.placement_of(ids[3]).expect("focused stack").rect,
            Rect::new(769, 12, 499, 776)
        );
        assert!(snapshot.placement_of(ids[1]).is_none());
        assert!(snapshot.placement_of(ids[2]).is_none());

        // Focusing the master keeps the stack card that was on top.
        assert!(wm.focus_window(ids[0]));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.focused, Some(ids[0]));
        assert!(snapshot.placement_of(ids[3]).is_some());

        // Next from the master brings the first stack window up.
        wm.dispatch(Action::Focus {
            direction: Direction::Down,
        });
        assert_eq!(wm.focused_window(), Some(ids[1]));
        let snapshot = wm.snapshot();
        assert!(snapshot.placement_of(ids[1]).is_some());
        assert!(snapshot.placement_of(ids[3]).is_none());

        // Previous from the master wraps to the last stack window.
        wm.dispatch(Action::Focus {
            direction: Direction::Up,
        });
        wm.dispatch(Action::Focus {
            direction: Direction::Up,
        });
        assert_eq!(wm.focused_window(), Some(ids[3]));
    }

    #[test]
    fn grid_and_center_tile_use_the_viewport_and_gap() {
        let mut wm = wm();
        let ids = open(&mut wm, 4);
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Grid,
        });
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Grid);
        assert_eq!(
            snapshot.placement_of(ids[0]).expect("cell").rect,
            Rect::new(12, 12, 624, 384)
        );
        assert_eq!(
            snapshot.placement_of(ids[3]).expect("cell").rect,
            Rect::new(644, 404, 624, 384)
        );

        let mut wm = wm_with_rules(Vec::new());
        wm.dispatch(Action::Layout {
            kind: LayoutKind::CenterTile,
        });
        let master = wm.create_window(NewWindow::default());
        let centred = Rect::new(268, 12, 744, 776);
        assert_eq!(
            wm.snapshot().placement_of(master).expect("master").rect,
            centred,
            "a lone window is centred at master_ratio of the width"
        );
        let stack = wm.create_window(NewWindow::default());
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placement_of(master).expect("master").rect, centred);
        assert_eq!(
            snapshot.placement_of(stack).expect("stack").rect,
            Rect::new(1020, 12, 248, 776)
        );
    }

    #[test]
    fn a_floating_workspace_leaves_windows_where_they_were_tiled() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        let tiled = wm.snapshot();

        assert!(
            wm.dispatch(Action::Layout {
                kind: LayoutKind::Floating
            })
            .layout_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Floating);
        for id in &ids {
            let placement = snapshot.placement_of(*id).expect("still drawn");
            assert!(placement.floating);
            assert_eq!(
                placement.rect,
                tiled.placement_of(*id).expect("tiled").rect,
                "the window stays where the tiling put it"
            );
            assert!(
                !wm.window(*id).expect("window").is_floating(),
                "the window still belongs to the tiled set"
            );
        }

        // Untiled windows resize and move like floating ones.
        assert!(
            wm.dispatch(Action::Resize {
                axis: ResizeAxis::Width,
                delta: -100,
            })
            .layout_changed
        );
        assert!(
            wm.dispatch(Action::MoveFloating {
                direction: Direction::Left,
                delta: 40,
            })
            .layout_changed
        );
        let moved = wm.snapshot().placement_of(ids[1]).expect("placement").rect;
        // 640 + 50 (resized around its centre) - 40.
        assert_eq!(moved, Rect::new(650, 12, 520, 776));
        assert!(wm.move_floating_to(ids[0], 100, 100));

        // Back to a tiling layout, the same windows tile again.
        assert!(
            wm.dispatch(Action::Layout {
                kind: LayoutKind::Scroll
            })
            .layout_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements, tiled.placements);
        assert!(!wm.move_floating_to(ids[0], 200, 200), "tiled again");
    }

    #[test]
    fn new_windows_on_a_floating_workspace_open_centred_or_where_remembered() {
        let mut wm = wm();
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Floating,
        });
        let viewport = wm.viewport();

        let first = wm.create_window(NewWindow {
            app_id: "editor".into(),
            ..NewWindow::default()
        });
        let snapshot = wm.snapshot();
        let placement = snapshot.placement_of(first).expect("placement");
        assert!(placement.floating);
        assert_eq!(
            placement.rect,
            viewport.centered(default_floating_size(viewport))
        );
        assert_eq!(snapshot.focused, Some(first));

        wm.dispatch(Action::MoveFloating {
            direction: Direction::Right,
            delta: 64,
        });
        let remembered = wm.snapshot().placement_of(first).expect("moved").rect;
        assert!(wm.remove_window(first));

        // A window created before its identity is known picks the remembered
        // geometry up once the client names itself.
        let second = wm.create_window(NewWindow::default());
        assert_eq!(
            wm.snapshot().placement_of(second).expect("placement").rect,
            viewport.centered(default_floating_size(viewport))
        );
        assert!(
            wm.set_window_identity(second, "editor", "notes")
                .layout_changed
        );
        assert_eq!(
            wm.snapshot().placement_of(second).expect("placement").rect,
            remembered
        );
    }

    #[test]
    fn floating_workspace_keeps_fullscreen_and_toggle_floating_coherent() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Floating,
        });
        let before = wm.snapshot().placement_of(ids[1]).expect("placement").rect;

        assert!(wm.dispatch(Action::ToggleFullscreen).layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1);
        assert!(snapshot.is_fullscreen(ids[1]));
        assert_eq!(
            snapshot.placement_of(ids[1]).expect("fs").rect,
            snapshot.output
        );
        wm.dispatch(Action::ToggleFullscreen);
        assert_eq!(
            wm.snapshot().placement_of(ids[1]).expect("placement").rect,
            before,
            "leaving fullscreen restores the floating geometry"
        );

        // toggle-floating does not move the window; it pins it to the floating
        // layer, so it stays floating once the workspace tiles again.
        assert!(wm.dispatch(Action::ToggleFloating).layout_changed);
        assert!(wm.window(ids[1]).expect("window").is_floating());
        assert_eq!(
            wm.snapshot().placement_of(ids[1]).expect("placement").rect,
            before
        );
        wm.dispatch(Action::Layout {
            kind: LayoutKind::MasterStack,
        });
        let snapshot = wm.snapshot();
        assert!(snapshot.is_floating(ids[1]));
        assert!(!snapshot.is_floating(ids[0]));
        assert_eq!(
            snapshot.placement_of(ids[0]).expect("tiled").rect,
            snapshot.viewport
        );

        // Toggling it back joins the tiled set again.
        assert!(wm.dispatch(Action::ToggleFloating).layout_changed);
        assert!(!wm.snapshot().is_floating(ids[1]));
    }

    #[test]
    fn a_floating_layout_rule_switches_the_workspace_without_moving_windows() {
        let config = Config::from_toml_str(
            "[layout]\nmode = \"grid\"\n\n[[rules]]\napp_id = \"gimp\"\nlayout = \"floating\"\n",
        )
        .expect("valid config");
        let mut wm = Wm::new(config, "VERYON-TEST", Size::new(1280, 800));
        let tiled = open(&mut wm, 1)[0];
        assert_eq!(wm.snapshot().layout, LayoutKind::Grid);
        let grid_rect = wm.snapshot().placement_of(tiled).expect("tiled").rect;

        let gimp = wm.create_window(NewWindow {
            app_id: "gimp".into(),
            ..NewWindow::default()
        });
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Floating);
        assert!(snapshot.is_floating(gimp));
        assert!(snapshot.is_floating(tiled));
        assert_eq!(snapshot.placement_of(tiled).expect("kept").rect, grid_rect);
        // The canvas never stacks a new window on another one: it opens
        // right beside the window that was there.
        let placed = snapshot.placement_of(gimp).expect("new").rect;
        assert_eq!(placed.intersection(grid_rect), None);
        assert!(
            placed.right() + 8 == grid_rect.x
                || grid_rect.right() + 8 == placed.x
                || placed.bottom() + 8 == grid_rect.y
                || grid_rect.bottom() + 8 == placed.y,
            "glued to a side: {placed:?} next to {grid_rect:?}"
        );
    }

    #[test]
    fn canvas_pan_and_viewport_clamps_cover_untiled_windows() {
        let mut wm = wm();
        let ids = open(&mut wm, 1);
        wm.dispatch(Action::Layout {
            kind: LayoutKind::Floating,
        });
        let before = wm.snapshot().placement_of(ids[0]).expect("placement").rect;
        assert!(
            wm.canvas_pan(30, 0),
            "the canvas gesture moves untiled windows"
        );
        let panned = wm.snapshot().placement_of(ids[0]).expect("placement").rect;
        assert_eq!(panned.x, before.x + 30);

        // A floating workspace is an infinite canvas: a smaller screen does
        // not pull its windows in; the camera shows them.
        wm.set_output_size(Size::new(400, 300));
        let rect = wm.snapshot().placement_of(ids[0]).expect("placement").rect;
        assert_eq!(rect, panned);
    }

    #[test]
    fn smart_gaps_remove_the_gap_for_a_lone_window() {
        let config = Config {
            layout: crate::layout::LayoutConfig {
                smart_gaps: true,
                mode: LayoutKind::MasterStack,
                ..crate::layout::LayoutConfig::default()
            },
            ..Config::default()
        };
        let mut wm = Wm::new(config, "VERYON-TEST", Size::new(1000, 800));
        let id = wm.create_window(NewWindow::default());

        let snapshot = wm.snapshot();
        assert_eq!(snapshot.gap, 0);
        assert_eq!(
            snapshot.placement_of(id).expect("placement").rect,
            snapshot.viewport,
            "a lone tiled window fills the usable area"
        );
    }

    #[test]
    fn rules_make_matching_windows_float_with_visual_properties() {
        let mut wm = wm_with_rules(vec![WindowRule {
            app_id: Some(crate::rules::Glob::new("mpv").expect("glob")),
            floating: Some(true),
            opacity: Some(0.85),
            blur: Some(true),
            ..WindowRule::default()
        }]);

        let floating = wm.create_window(NewWindow {
            app_id: "mpv".into(),
            ..NewWindow::default()
        });
        let tiled = wm.create_window(NewWindow {
            app_id: "alacritty".into(),
            ..NewWindow::default()
        });

        let snapshot = wm.snapshot();
        assert!(snapshot.is_floating(floating));
        assert!(!snapshot.is_floating(tiled));
        let placement = snapshot.placement_of(floating).expect("placement");
        assert_eq!(placement.opacity, 0.85);
        assert!(placement.blur);
        assert_eq!(
            snapshot.placement_of(tiled).expect("placement").opacity,
            1.0
        );
    }

    #[test]
    fn rules_route_windows_to_a_named_workspace_with_its_layout() {
        let mut wm = wm_with_rules(vec![WindowRule {
            workspace: Some("chat".into()),
            layout: Some(LayoutKind::Dwindle),
            ..rule("signal")
        }]);

        let id = wm.create_window(NewWindow {
            app_id: "signal".into(),
            ..NewWindow::default()
        });
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace, "1");
        assert!(
            snapshot.placements.is_empty(),
            "routing does not steal focus"
        );

        let index = wm.outputs()[0]
            .workspace_index_by_name("chat")
            .expect("named workspace exists");
        assert!(
            wm.dispatch(Action::Workspace { index: index + 1 })
                .workspace_changed
        );
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace, "chat");
        assert_eq!(snapshot.layout, LayoutKind::Dwindle);
        assert!(snapshot.placement_of(id).is_some());
    }

    #[test]
    fn scratchpad_toggles_windows_between_hidden_and_floating() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());

        assert!(wm.dispatch(Action::ToggleScratchpad).layout_changed);
        assert_eq!(wm.scratchpad_windows(), &[id]);
        let snapshot = wm.snapshot();
        assert!(snapshot.placements.is_empty(), "scratchpad is hidden");
        assert_eq!(snapshot.focused, None);

        assert!(wm.dispatch(Action::ToggleScratchpad).layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1);
        assert!(snapshot.is_floating(id));
        assert_eq!(snapshot.focused, Some(id));

        wm.remove_window(id);
        assert!(wm.scratchpad_windows().is_empty());
    }

    #[test]
    fn a_minimized_window_leaves_the_screen_until_focused_again() {
        let mut wm = wm();
        let ids = open(&mut wm, 2);
        assert_eq!(wm.snapshot().focused, Some(ids[1]));

        assert!(wm.dispatch(Action::Minimize).layout_changed);
        assert!(wm.is_minimized(ids[1]));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 1, "only the other window shows");
        assert_eq!(snapshot.focused, Some(ids[0]));

        assert!(wm.focus_window(ids[1]));
        assert!(!wm.is_minimized(ids[1]));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert_eq!(snapshot.focused, Some(ids[1]));

        assert!(wm.dispatch(Action::Minimize).layout_changed);
        wm.remove_window(ids[1]);
        assert!(!wm.is_minimized(ids[1]));
    }

    #[test]
    fn scratchpad_rules_park_windows_out_of_the_workspace() {
        let mut wm = wm_with_rules(vec![WindowRule {
            scratchpad: Some(true),
            ..rule("pavucontrol")
        }]);
        let id = wm.create_window(NewWindow {
            app_id: "pavucontrol".into(),
            ..NewWindow::default()
        });

        assert!(wm.snapshot().placements.is_empty());
        assert_eq!(wm.scratchpad_windows(), &[id]);
        assert!(wm.dispatch(Action::ToggleScratchpad).layout_changed);
        assert!(wm.snapshot().placement_of(id).is_some());
    }

    #[test]
    fn late_window_identity_applies_rules_once() {
        let mut wm = wm_with_rules(vec![WindowRule {
            floating: Some(true),
            opacity: Some(0.6),
            ..rule("firefox")
        }]);

        // The compositor creates the window before its client announces itself.
        let id = wm.create_window(NewWindow::default());
        let window = wm.window(id).expect("window");
        assert_eq!(window.app_id(), "");
        assert!(!window.is_floating());
        assert_eq!(window.opacity(), 1.0);

        let effects = wm.set_window_identity(id, "firefox", "Start Page");
        assert!(
            effects.layout_changed,
            "the floating rule reflows the window"
        );
        let window = wm.window(id).expect("window");
        assert_eq!(window.app_id(), "firefox");
        assert_eq!(window.title(), "Start Page");
        assert!(window.is_floating());
        assert_eq!(window.opacity(), 0.6);

        let again = wm.set_window_identity(id, "firefox", "Later Title");
        assert_eq!(again, Effects::default(), "rules are applied only once");
        assert_eq!(wm.window(id).expect("window").title(), "Later Title");
    }

    #[test]
    fn late_window_identity_routes_to_the_rule_workspace() {
        let mut wm = wm_with_rules(vec![WindowRule {
            workspace: Some("chat".into()),
            layout: Some(LayoutKind::Dwindle),
            ..rule("signal")
        }]);

        let id = wm.create_window(NewWindow::default());
        wm.set_window_identity(id, "signal", "Signal");

        let index = wm.outputs()[0]
            .workspace_index_by_name("chat")
            .expect("routing creates the workspace");
        assert!(wm.outputs()[0].workspaces()[index]
            .layout()
            .order()
            .contains(&id));
        assert_eq!(
            wm.outputs()[0].workspaces()[index].layout_mode(),
            LayoutKind::Dwindle
        );
        assert_eq!(wm.snapshot().workspace, "1", "routing does not steal focus");
        assert!(wm.snapshot().placements.is_empty());
    }

    #[test]
    fn window_memory_restores_floating_geometry_per_app() {
        let mut wm = wm_with_rules(vec![WindowRule {
            floating: Some(true),
            ..rule("mpv")
        }]);
        let first = wm.create_window(NewWindow {
            app_id: "mpv".into(),
            ..NewWindow::default()
        });
        assert!(
            wm.dispatch(Action::MoveFloating {
                direction: Direction::Right,
                delta: 40,
            })
            .layout_changed
        );
        let moved = wm.snapshot().placement_of(first).expect("placement").rect;

        assert!(wm.remove_window(first));
        let second = wm.create_window(NewWindow {
            app_id: "mpv".into(),
            ..NewWindow::default()
        });
        assert_eq!(
            wm.snapshot().placement_of(second).expect("placement").rect,
            moved,
            "a new window of the same app restores the remembered geometry"
        );
    }

    #[test]
    fn column_resize_is_ignored_outside_the_scrolling_layout() {
        let mut wm = wm();
        wm.create_window(NewWindow::default());
        wm.dispatch(Action::Layout {
            kind: LayoutKind::MasterStack,
        });
        assert!(
            !wm.dispatch(Action::ColumnWidth { delta: 20 })
                .layout_changed
        );
    }

    #[test]
    fn configured_workspaces_exist_at_startup_with_their_position_and_layout() {
        let config = Config::from_toml_str(
            "[[workspaces]]\nname = \"code\"\nx = 2\ny = 0\nlayout = \"dwindle\"\n\n\
             [[workspaces]]\nname = \"chat\"\n\n\
             [[workspaces]]\nname = \"zero\"\nx = 0\ny = 0\n",
        )
        .expect("valid config");
        let wm = Wm::new(config, "VERYON-TEST", Size::new(1280, 800));
        let output = wm.active_output();

        assert_eq!(
            output.workspaces().len(),
            4,
            "three presets plus workspace 1"
        );
        let code = output.workspace_index_by_name("code").expect("code preset");
        assert_eq!(
            output.workspaces()[code].position(),
            WorkspacePosition { x: 2, y: 0 }
        );
        assert_eq!(output.workspaces()[code].layout_mode(), LayoutKind::Dwindle);

        let chat = output.workspace_index_by_name("chat").expect("chat preset");
        let zero = output.workspace_index_by_name("zero").expect("zero preset");
        assert_ne!(
            output.workspaces()[chat].position(),
            output.workspaces()[zero].position(),
            "a taken position is never reused"
        );
        assert_ne!(
            output.workspaces()[zero].position(),
            WorkspacePosition { x: 0, y: 0 },
            "workspace 1 already sits at the origin"
        );
        assert_eq!(wm.active_output().active_workspace().name(), "1");
    }

    #[test]
    fn the_special_workspace_toggles_back_to_where_the_user_came_from() {
        let mut wm = wm();
        wm.create_window(NewWindow::default());
        assert!(
            wm.dispatch(Action::Workspace { index: 2 })
                .workspace_changed
        );

        let effects = wm.dispatch(Action::WorkspaceSpecial);
        assert!(effects.workspace_changed);
        assert_eq!(
            wm.active_output().active_workspace().name(),
            "special",
            "the scratch workspace is created on demand"
        );

        let effects = wm.dispatch(Action::WorkspaceSpecial);
        assert!(effects.workspace_changed);
        assert_eq!(
            wm.active_output().active_workspace().name(),
            "2",
            "toggling again returns to the previous workspace"
        );
    }

    #[test]
    fn pinned_windows_float_and_follow_workspace_switches() {
        let mut wm = wm();
        let pinned = wm.create_window(NewWindow::default());
        assert!(wm.dispatch(Action::TogglePin).layout_changed);
        assert!(wm.is_pinned(pinned));
        assert!(
            wm.snapshot().is_floating(pinned),
            "pinning floats the window"
        );

        wm.dispatch(Action::parse("workspace 2").expect("action"));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_index, 1);
        assert!(
            snapshot.placement_of(pinned).is_some(),
            "the pinned window is shown on the new workspace"
        );

        wm.dispatch(Action::TogglePin);
        wm.dispatch(Action::parse("workspace 1").expect("action"));
        assert!(!wm.is_pinned(pinned));
        assert!(
            wm.snapshot().placement_of(pinned).is_none(),
            "an unpinned window stays where it was"
        );
    }

    #[test]
    fn marks_jump_back_to_their_window_and_die_with_it() {
        let mut wm = wm();
        let browser = wm.create_window(NewWindow::default());
        wm.dispatch(Action::Mark { name: "web".into() });
        assert_eq!(wm.marks_of(browser), vec!["web"]);

        wm.dispatch(Action::parse("workspace 2").expect("action"));
        let _editor = wm.create_window(NewWindow::default());
        let effects = wm.dispatch(Action::FocusMark { name: "web".into() });
        assert!(effects.focus_changed && effects.workspace_changed);
        assert_eq!(wm.focused_window(), Some(browser));
        assert!(
            !wm.dispatch(Action::FocusMark { name: "web".into() })
                .focus_changed
        );

        wm.dispatch(Action::Unmark { name: None });
        assert!(wm.marks_of(browser).is_empty());
        wm.dispatch(Action::Mark { name: "web".into() });
        wm.remove_window(browser);
        assert!(
            !wm.dispatch(Action::FocusMark { name: "web".into() })
                .focus_changed
        );
    }

    fn layout_wm(kind: LayoutKind) -> Wm {
        let mut config = Config::default();
        config.layout.mode = kind;
        Wm::new(config, "VERYON-TEST", Size::new(1280, 800))
    }

    #[test]
    fn the_tree_layout_splits_the_window_under_the_pointer() {
        let mut wm = layout_wm(LayoutKind::Tree);
        let first = wm.create_window(NewWindow::default());
        let viewport = wm.snapshot().viewport;
        // Pointer on the left part of the only window: the new one goes left.
        wm.set_pointer_hint(Some(Point::new(viewport.x + 50, viewport.y + 50)));
        let second = wm.create_window(NewWindow::default());
        let snapshot = wm.snapshot();
        let a = snapshot.placement_of(first).expect("first").rect;
        let b = snapshot.placement_of(second).expect("second").rect;
        assert!(
            b.right() <= a.x,
            "the new window opens on the pointer's side"
        );
        assert_eq!(a.y, b.y);

        // Pointer at the bottom of the (tall) right window: split below it.
        wm.set_pointer_hint(Some(Point::new(a.x + a.w / 2, a.bottom() - 10)));
        let third = wm.create_window(NewWindow::default());
        let snapshot = wm.snapshot();
        let a = snapshot.placement_of(first).expect("first").rect;
        let c = snapshot.placement_of(third).expect("third").rect;
        assert_eq!(c.x, a.x);
        assert!(c.y >= a.bottom(), "below the split window");

        // Closing gives the space back; every window stays tiled.
        wm.remove_window(second);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.placements.len(), 2);
        assert!(snapshot.placements.iter().all(|p| !p.floating));
    }

    #[test]
    fn the_infinite_canvas_opens_windows_at_the_pointer_and_toggles_back() {
        let mut wm = layout_wm(LayoutKind::Spiral);
        let tiled = open(&mut wm, 2);
        let before: Vec<Rect> = tiled
            .iter()
            .map(|id| wm.snapshot().placement_of(*id).expect("tiled").rect)
            .collect();

        let effects = wm.dispatch(Action::ToggleInfinite);
        assert!(effects.layout_changed);
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Floating);
        for (id, rect) in tiled.iter().zip(&before) {
            assert_eq!(
                snapshot.placement_of(*id).expect("kept").rect,
                *rect,
                "turning the canvas on keeps the arrangement"
            );
        }

        // Far from everything: centred on the pointer, even off screen.
        wm.set_pointer_hint(Some(Point::new(5000, -3000)));
        let far = wm.create_window(NewWindow::default());
        let rect = wm.snapshot().placement_of(far).expect("far").rect;
        assert_eq!((rect.x + rect.w / 2, rect.y + rect.h / 2), (5000, -3000));

        // On top of an existing window: opens beside it, overlapping nothing.
        let center = (before[0].x + before[0].w / 2, before[0].y + before[0].h / 2);
        wm.set_pointer_hint(Some(Point::new(center.0, center.1)));
        let beside = wm.create_window(NewWindow::default());
        let snapshot = wm.snapshot();
        let placed = snapshot.placement_of(beside).expect("beside").rect;
        for other in snapshot.placements.iter().filter(|p| p.window != beside) {
            assert_eq!(placed.intersection(other.rect), None, "no overlap");
        }

        // Without a pointer (keyboard launch) it still avoids the others.
        wm.set_pointer_hint(None);
        let unpointed = wm.create_window(NewWindow::default());
        let snapshot = wm.snapshot();
        let placed = snapshot.placement_of(unpointed).expect("unpointed").rect;
        for other in snapshot.placements.iter().filter(|p| p.window != unpointed) {
            assert_eq!(placed.intersection(other.rect), None, "no overlap");
        }

        // Off again: back to the spiral, and the camera is told to reset.
        let effects = wm.dispatch(Action::ToggleInfinite);
        assert_eq!(effects.zoom, Some(crate::action::ZoomOp::Reset));
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.layout, LayoutKind::Spiral);
        assert!(snapshot.placements.iter().all(|p| !p.floating));
        assert_eq!(snapshot.placements.len(), 5);
    }

    #[test]
    fn empty_grid_cells_are_removed_when_left() {
        let mut wm = wm();
        open(&mut wm, 2);
        for direction in [
            Direction::Right,
            Direction::Down,
            Direction::Left,
            Direction::Up,
        ] {
            wm.dispatch(Action::WorkspaceNavigate { direction });
        }
        let snapshot = wm.snapshot();
        assert_eq!(snapshot.workspace_position, WorkspacePosition::default());
        assert_eq!(
            snapshot.workspace_count, 1,
            "visiting empty cells must not leave them behind"
        );
        assert_eq!(snapshot.placements.len(), 2);

        // A cell with a window survives; it goes away once emptied and left.
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Right,
        });
        let far = wm.create_window(NewWindow::default());
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Left,
        });
        assert_eq!(wm.snapshot().workspace_count, 2);
        wm.remove_window(far);
        assert_eq!(wm.snapshot().workspace_count, 1);

        // Moving the only window out of a cell removes that cell too.
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Down,
        });
        wm.create_window(NewWindow::default());
        wm.dispatch(Action::MoveToWorkspace {
            direction: Direction::Up,
        });
        assert_eq!(
            wm.snapshot().workspace_position,
            WorkspacePosition::default()
        );
        assert_eq!(wm.snapshot().workspace_count, 1);
        assert_eq!(wm.snapshot().placements.len(), 3);
    }

    #[test]
    fn empty_workspaces_can_be_kept_and_presets_always_are() {
        let mut config = Config::default();
        config.behavior.remove_empty_workspaces = false;
        let mut wm = Wm::new(config, "VERYON-TEST", Size::new(1280, 800));
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Right,
        });
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Left,
        });
        assert_eq!(wm.snapshot().workspace_count, 2, "opted out of removal");

        let config = Config::from_toml_str("[[workspaces]]\nname = \"chat\"\nx = 3\ny = 0\n")
            .expect("preset config");
        let mut wm = Wm::new(config, "VERYON-TEST", Size::new(1280, 800));
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Down,
        });
        wm.dispatch(Action::WorkspaceNavigate {
            direction: Direction::Up,
        });
        let output = wm.active_output();
        assert!(
            output.workspace_index_by_name("chat").is_some(),
            "presets stay"
        );
        assert_eq!(wm.snapshot().workspace_count, 2);
    }

    #[test]
    fn a_client_maximize_request_keeps_tiled_windows_in_the_layout() {
        // kitty and other clients send `xdg_toplevel.set_maximized` when they
        // open. Granting it lifted every new window out of the tiling into the
        // same full-size floating rectangle, stacking them on top of each
        // other instead of placing them side by side.
        let mut wm = wm();
        let first = wm.create_window(NewWindow::default());
        assert!(!wm.set_maximized(first, true));
        let second = wm.create_window(NewWindow::default());
        assert!(!wm.set_maximized(second, true));

        let snapshot = wm.snapshot();
        for id in [first, second] {
            assert!(!wm.is_maximized(id));
            assert!(!snapshot.is_floating(id), "window {id:?} left the layout");
        }
        let a = snapshot.placement_of(first).expect("placement").rect;
        let b = snapshot.placement_of(second).expect("placement").rect;
        assert_ne!(a, b, "tiled windows must not share one rectangle");
        assert!(
            b.x >= a.x + a.w,
            "the new window opens beside the first one"
        );

        // The `maximize` binding still maximizes a tiled window on purpose.
        assert!(wm.dispatch(Action::ToggleMaximize).layout_changed);
        assert!(wm.is_maximized(second));
    }

    #[test]
    fn a_maximized_window_follows_the_usable_area() {
        let mut wm = wm();
        let id = wm.create_window(NewWindow::default());
        assert!(wm.dispatch(Action::ToggleMaximize).layout_changed);
        let output = wm.active_output_index();
        // A dock keeps 80 px at the bottom, then gives them up.
        assert!(wm.set_usable_area(output, Rect::new(0, 30, 1280, 690)));
        let short = wm.snapshot().placement_of(id).expect("placement").rect;
        assert!(short.y + short.h <= 720, "{short:?}");
        assert!(wm.set_usable_area(output, Rect::new(0, 30, 1280, 770)));
        let tall = wm.snapshot().placement_of(id).expect("placement").rect;
        assert!(tall.h > short.h + 70, "{short:?} {tall:?}");
        assert!(tall.y + tall.h <= 800);
    }

    #[test]
    fn maximize_fills_the_usable_area_and_restores_tiled_or_floating() {
        let mut wm = wm();
        let tiled = wm.create_window(NewWindow::default());
        let viewport = wm.snapshot().viewport;
        assert!(wm.dispatch(Action::ToggleMaximize).layout_changed);
        assert!(wm.is_maximized(tiled));
        let rect = wm.snapshot().placement_of(tiled).expect("placement").rect;
        assert!(
            rect.w >= viewport.w - 64 && rect.h >= viewport.h - 64,
            "{rect:?}"
        );
        wm.dispatch(Action::ToggleMaximize);
        assert!(!wm.is_maximized(tiled));
        assert!(
            !wm.snapshot().is_floating(tiled),
            "a tiled window goes back to the layout"
        );

        wm.dispatch(Action::ToggleFloating);
        let floating = wm.snapshot().placement_of(tiled).expect("placement").rect;
        assert!(wm.set_maximized(tiled, true));
        assert!(!wm.set_maximized(tiled, true));
        assert!(wm.set_maximized(tiled, false));
        assert_eq!(
            wm.snapshot().placement_of(tiled).expect("placement").rect,
            floating
        );

        wm.dispatch(Action::ToggleMaximize);
        wm.resize_floating_to(tiled, Rect::new(viewport.x + 30, viewport.y + 30, 300, 200));
        assert!(
            !wm.is_maximized(tiled),
            "moving by hand ends the maximized state"
        );
    }
}

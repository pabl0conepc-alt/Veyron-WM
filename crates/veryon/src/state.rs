//! The VERYON compositor state and protocol handlers.
//!
//! This module is the only place where Wayland/Smithay meets the Veryon core.
//! It translates protocol events into core inputs (`NewWindow`, `Action`) and
//! turns the resulting [`veryon_core::Snapshot`] into configures, focus and
//! rendering.

// The lite edition has a single backend (DRM), which makes every
// `if let Backend::Drm(..)` irrefutable; the code stays shared with the
// multi-backend build.
#![cfg_attr(
    not(any(feature = "nested", feature = "headless")),
    allow(irrefutable_let_patterns)
)]

use calloop::LoopHandle;
use std::{
    collections::HashMap,
    error::Error,
    path::PathBuf,
    time::{Duration, Instant},
};

#[cfg(feature = "nested")]
use smithay::backend::winit::{WinitEvent, WinitGraphicsBackend};
use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        input::{
            AbsolutePositionEvent, Axis, ButtonState, Event as _, InputBackend, InputEvent,
            KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        libinput::LibinputInputBackend,
        renderer::{
            damage::OutputDamageTracker,
            element::{
                memory::MemoryRenderBufferRenderElement,
                render_elements,
                solid::{SolidColorBuffer, SolidColorRenderElement},
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                AsRenderElements, Kind,
            },
            gles::{element::PixelShaderElement, GlesRenderer},
            utils::{on_commit_buffer_handler, with_renderer_surface_state},
            ImportDma,
        },
        session::Event as SessionEvent,
    },
    desktop::{
        find_popup_root_surface, layer_map_for_output, LayerSurface as DesktopLayerSurface,
        PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space,
        Window, WindowSurfaceType,
    },
    input::{
        keyboard::{xkb, FilterResult, KeyboardHandle, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, Focus, MotionEvent, PointerHandle},
        Seat, SeatHandler, SeatState,
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    reexports::wayland_server::{
        backend::{ClientData, ClientId, DisconnectReason},
        protocol::{wl_buffer, wl_output, wl_seat, wl_shm, wl_surface::WlSurface},
        Client, DisplayHandle, Resource,
    },
    utils::{Logical, Point, Rectangle, Scale, Serial, Transform, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            with_states, with_surface_tree_downward, CompositorClientState, CompositorHandler,
            CompositorState, SurfaceAttributes, TraversalAction,
        },
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        output::OutputManagerState,
        selection::{
            data_device::{
                set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
                ServerDndGrabHandler,
            },
            primary_selection::{
                set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
            },
            SelectionHandler,
        },
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
        shell::{
            wlr_layer::{
                KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData,
                WlrLayerShellHandler, WlrLayerShellState,
            },
            xdg::{
                decoration::{XdgDecorationHandler, XdgDecorationState},
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
                XdgToplevelSurfaceData,
            },
        },
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};
#[cfg(feature = "overview")]
use veryon_core::{
    hotcorner::{CORNER_SIZE, REARM_DISTANCE},
    Corner,
};
use veryon_core::{
    workspace_slide, Action, Config, Design, Effects, InputConfig, LayoutKind, Modifiers,
    NewWindow, Palette, Point as VPoint, Rect, RectAnimator, ResizeEdges, Size as VSize, Snapshot,
    ThemeOp, WindowId, Wm, WorkspacePosition, ZoomOp,
};

use crate::{
    cursor::{CursorElements, Cursors},
    decoration::{Decoration, DecorationParams, RoundedSurface, Shaders},
    drm::{DrmBackend, OutputSpec},
    notify::{Message, Notifications},
};

/// The menu's elements, front to back (in the full edition the sphere's
/// first). A macro, so only the two fields are borrowed while the backend
/// is.
macro_rules! shell_elements {
    ($state:ident, $renderer:expr, $now:expr) => {{
        #[cfg(feature = "orb-shell")]
        {
            let renderer: &mut GlesRenderer = &mut *$renderer;
            // The shortcut sheet over everything.
            let mut elements: Vec<ZoomElement> = $state.keys.elements(renderer);
            elements.extend($state.desktop.edit_elements(renderer));
            elements.extend($state.clipboard.elements(renderer));
            #[cfg(feature = "rice")]
            elements.extend($state.welcome.elements(renderer));
            elements.extend(
                $state
                    .osd
                    .elements(renderer)
                    .into_iter()
                    .map(|osd| ZoomElement::from(SceneElement::from(osd))),
            );
            // The switcher's live window pictures, over its panel.
            elements.extend(switcher_thumbnails(
                renderer,
                &$state.windows,
                $state.glass.thumbnails(),
            ));
            elements.extend($state.glass.elements(renderer, $now));
            elements.extend($state.orb.elements(renderer, $now));
            elements.extend($state.menu.elements(renderer, $now));
            elements
        }
        #[cfg(not(feature = "orb-shell"))]
        {
            let renderer: &mut GlesRenderer = &mut *$renderer;
            let mut elements: Vec<ZoomElement> = $state
                .osd
                .elements(renderer)
                .into_iter()
                .map(|osd| ZoomElement::from(SceneElement::from(osd)))
                .collect();
            elements.extend($state.menu.elements(renderer, $now));
            elements
        }
    }};
}

#[cfg(feature = "orb-shell")]
mod clipboard;
#[cfg(feature = "ipc")]
mod control;
#[cfg(feature = "orb-shell")]
mod desktop;
#[cfg(feature = "foreign-toplevel")]
mod foreign_toplevel;
#[cfg(feature = "orb-shell")]
mod glass;
#[cfg(feature = "orb-shell")]
mod keys;
#[cfg(feature = "larry")]
mod larry;
mod livewall;
mod menu;
mod menu_layout;
#[cfg(feature = "orb-shell")]
mod orb;
mod osd;
mod output_management;
#[cfg(feature = "screencopy")]
mod screencopy;
mod wallpaper;
#[cfg(all(feature = "orb-shell", feature = "rice"))]
mod welcome;

/// A volume key held down: the change repeats like a typed key.
#[derive(Debug, Clone, Copy)]
struct VolumeRepeat {
    key: smithay::backend::input::Keycode,
    op: veryon_core::VolumeOp,
    next: Instant,
    every: Duration,
}

/// Where frames go and input comes from.
pub enum Backend {
    /// No display: the protocol and window model run, nothing is drawn.
    #[cfg(feature = "headless")]
    Headless,
    /// A window inside an existing Wayland or X11 session.
    #[cfg(feature = "nested")]
    Winit(Box<WinitGraphicsBackend<GlesRenderer>>),
    /// A standalone session on the GPU (DRM/KMS + libinput).
    Drm(Box<DrmBackend>),
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(feature = "headless")]
            Backend::Headless => f.write_str("Headless"),
            #[cfg(feature = "nested")]
            Backend::Winit(_) => f.write_str("Winit"),
            Backend::Drm(drm) => drm.fmt(f),
        }
    }
}

impl Backend {
    fn is_headless(&self) -> bool {
        #[cfg(feature = "headless")]
        {
            matches!(self, Backend::Headless)
        }
        #[cfg(not(feature = "headless"))]
        {
            false
        }
    }

    /// The renderer client buffers are imported into, if there is one.
    fn renderer(&mut self) -> Option<&mut GlesRenderer> {
        match self {
            #[cfg(feature = "headless")]
            Backend::Headless => None,
            #[cfg(feature = "nested")]
            Backend::Winit(backend) => Some(backend.renderer()),
            Backend::Drm(drm) => Some(drm.renderer()),
        }
    }

    /// The GPU render node clients should allocate buffers on. Without it in
    /// the dmabuf feedback, Mesa cannot find the GPU and EGL clients fall back
    /// to software rendering into shared memory.
    fn render_node(&mut self) -> Option<smithay::backend::drm::DrmNode> {
        match self {
            #[cfg(feature = "headless")]
            Backend::Headless => None,
            #[cfg(feature = "nested")]
            Backend::Winit(backend) => {
                let display = backend.renderer().egl_context().display().clone();
                smithay::backend::egl::EGLDevice::device_for_display(&display)
                    .ok()?
                    .try_get_render_node()
                    .ok()?
            }
            Backend::Drm(drm) => Some(drm.render_node()),
        }
    }

    /// Whether a frame can be drawn now. The DRM backend waits for the
    /// previous page flip; the nested window swaps synchronously.
    fn can_render(&self) -> bool {
        match self {
            Backend::Drm(drm) => drm.can_render(),
            #[cfg(any(feature = "headless", feature = "nested"))]
            _ => true,
        }
    }

    /// Whether Veryon draws the pointer itself (no host compositor does).
    fn draws_cursor(&self) -> bool {
        matches!(self, Backend::Drm(_))
    }

    /// Maps framebuffer rows to output rows for the clip shaders. The nested
    /// window is drawn vertically flipped (`Transform::Flipped180`); DRM
    /// buffers are not.
    fn frag_map(&self, output_height: i32) -> [f32; 2] {
        #[cfg(not(any(feature = "headless", feature = "nested")))]
        let _ = output_height;
        match self {
            Backend::Drm(_) => [0.0, 1.0],
            #[cfg(any(feature = "headless", feature = "nested"))]
            _ => [output_height as f32, -1.0],
        }
    }

    /// Transform the damage tracker renders with (see [`Self::frag_map`]).
    fn render_transform(&self) -> Transform {
        match self {
            Backend::Drm(_) => Transform::Normal,
            #[cfg(any(feature = "headless", feature = "nested"))]
            _ => Transform::Flipped180,
        }
    }
}

/// Linux input event code of the left mouse button.
const BTN_LEFT: u32 = 0x110;
/// Linux input event code of the right mouse button.
const BTN_RIGHT: u32 = 0x111;

/// Pixel offset applied per wheel notch when the backend reports discrete steps.
const AXIS_STEP_PIXELS: f64 = 15.0;

/// Longest step an animation takes in one frame, in seconds.
const MAX_ANIMATION_STEP: f64 = 0.05;

/// How often a turning ring of the dynamic canvas steps. It is slow (about
/// half a pixel per step at 30 steps a second): drawing it at the full
/// refresh rate would only cost CPU.
const ORBIT_STEP: Duration = Duration::from_millis(33);
/// Touchpad scrolling that counts as one wheel-binding step.
const WHEEL_STEP_PIXELS: f64 = 60.0;

/// A surface that receives pointer events, with its global origin.
type PointerFocus = Option<(WlSurface, Point<f64, Logical>)>;

use veryon_core::camera::ZOOM_STEP;

/// How far below its place a new window starts its open animation.
const OPEN_RISE: i32 = 24;

/// Size of one workspace tile in the `veryonctl overview` grid.
#[cfg(feature = "ipc")]
const OVERVIEW_TILE: VSize = VSize::new(320, 200);
/// Space between overview tiles.
#[cfg(feature = "ipc")]
const OVERVIEW_GAP: i32 = 16;

/// `ext-session-lock`: while locked, only the lock client's surface is shown
/// and receives input.
#[derive(Default)]
enum LockState {
    #[default]
    Unlocked,
    /// Locked; `confirm` is answered once a frame hiding the desktop has
    /// been drawn, as the protocol requires.
    Locked {
        confirm: Option<SessionLocker>,
        surface: Option<LockSurface>,
    },
}

impl LockState {
    fn is_locked(&self) -> bool {
        matches!(self, LockState::Locked { .. })
    }

    fn surface(&self) -> Option<&WlSurface> {
        match self {
            LockState::Locked {
                surface: Some(surface),
                ..
            } => Some(surface.wl_surface()),
            _ => None,
        }
    }
}

/// What a key press does when the compositor keeps it from the client.
enum KeyAction {
    Action(Action),
    /// Switch to virtual terminal n (standalone session only).
    SwitchVt(i32),
    /// The compositor used the key itself (Escape closing a menu).
    #[cfg(feature = "orb-shell")]
    Consumed,
    /// A key for the glass shell's app grid.
    #[cfg(feature = "orb-shell")]
    Launchpad(glass::LaunchpadKey),
    /// A key for an open sheet (the shortcuts).
    #[cfg(feature = "orb-shell")]
    Sheet(keys::SheetKey),
    /// A key for the open clipboard history.
    #[cfg(feature = "orb-shell")]
    Clipboard(keys::SheetKey),
    /// Escape while editing the desktop widgets.
    #[cfg(feature = "orb-shell")]
    DesktopDone,
    /// A key for the open welcome screen.
    #[cfg(all(feature = "orb-shell", feature = "rice"))]
    Welcome(keys::SheetKey),
    /// The wallpaper deck: move by this many cards (0: close it).
    Picker(i32),
    /// A key for the Larry sidebar's text field.
    #[cfg(feature = "larry")]
    Larry(larry::Tecla),
}

/// The virtual terminal an `XF86Switch_VT_<n>` keysym switches to.
fn vt_for(sym: xkb::Keysym) -> Option<i32> {
    let raw = sym.raw();
    let first = xkb::Keysym::XF86_Switch_VT_1.raw();
    let last = xkb::Keysym::XF86_Switch_VT_12.raw();
    (first..=last)
        .contains(&raw)
        .then(|| (raw - first + 1) as i32)
}

/// A window of the dynamic canvas dragged with the right button, until
/// `button` is released.
#[derive(Debug, Clone, Copy)]
struct OrbitDrag {
    window: WindowId,
    button: u32,
    /// Pointer position where the drag began.
    from: Point<f64, Logical>,
    /// The window's offset from its seat when the drag began.
    start: (i32, i32),
}

/// A floating window following the pointer until `button` is released.
#[derive(Debug, Clone, Copy)]
struct PointerGrab {
    kind: GrabKind,
    button: u32,
    /// Started by the client (`xdg_toplevel.move`/`resize`) rather than by a
    /// `super` binding, so the client saw the press and must see the release.
    from_client: bool,
}

#[derive(Debug, Clone, Copy)]
enum GrabKind {
    /// The pointer keeps its offset from the window's top-left corner.
    Move {
        window: WindowId,
        offset: Point<f64, Logical>,
    },
    /// `edges` follow the pointer's travel since `origin`, starting from the
    /// window rectangle `start`.
    Resize {
        window: WindowId,
        edges: ResizeEdges,
        start: Rect,
        origin: Point<f64, Logical>,
        min: VSize,
    },
    /// A tiled window: `edges` (the borders shared with its neighbours)
    /// follow the pointer and the layout gives the space to or takes it from
    /// the windows next to it.
    TiledResize {
        window: WindowId,
        edges: ResizeEdges,
    },
}

impl GrabKind {
    fn window(&self) -> WindowId {
        match *self {
            GrabKind::Move { window, .. }
            | GrabKind::Resize { window, .. }
            | GrabKind::TiledResize { window, .. } => window,
        }
    }

    /// Apply a pointer position to the core. Returns whether the window changed.
    fn update(&self, wm: &mut Wm, pointer: Point<f64, Logical>) -> bool {
        match *self {
            GrabKind::Move { window, offset } => {
                let corner = pointer - offset;
                wm.move_floating_to(window, corner.x.round() as i32, corner.y.round() as i32)
            }
            GrabKind::Resize {
                window,
                edges,
                start,
                origin,
                min,
            } => {
                let delta = pointer - origin;
                let rect =
                    start.resized(edges, delta.x.round() as i32, delta.y.round() as i32, min);
                wm.resize_floating_to(window, rect)
            }
            GrabKind::TiledResize { window, edges } => wm.resize_tiled_to(
                window,
                edges,
                VPoint::new(pointer.x.round() as i32, pointer.y.round() as i32),
            ),
        }
    }
}

/// Edges an `xdg_toplevel.resize` request names.
fn xdg_edges(edge: xdg_toplevel::ResizeEdge) -> ResizeEdges {
    use xdg_toplevel::ResizeEdge as Edge;
    ResizeEdges {
        left: matches!(edge, Edge::Left | Edge::TopLeft | Edge::BottomLeft),
        right: matches!(edge, Edge::Right | Edge::TopRight | Edge::BottomRight),
        top: matches!(edge, Edge::Top | Edge::TopLeft | Edge::TopRight),
        bottom: matches!(edge, Edge::Bottom | Edge::BottomLeft | Edge::BottomRight),
    }
}

/// Per-client protocol state (required by `smithay`'s compositor handler).
#[derive(Debug, Default)]
pub struct ClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// The compositor.
/// Error from the configuration file at startup; Veryon started with the
/// defaults and shows it as a notification once the session is up.
static STARTUP_CONFIG_ERROR: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Remember a startup configuration error for [`Veryon`] to show.
pub fn report_startup_config_error(error: String) {
    let _ = STARTUP_CONFIG_ERROR.set(error);
}

static STARTUP_CONFIG_WARNINGS: std::sync::OnceLock<Vec<veryon_core::ConfigWarning>> =
    std::sync::OnceLock::new();

/// Parts of the configuration left out at startup, shown once the desktop is up.
pub fn report_startup_config_warnings(warnings: Vec<veryon_core::ConfigWarning>) {
    let _ = STARTUP_CONFIG_WARNINGS.set(warnings);
}

pub struct Veryon {
    start: Instant,
    config_path: PathBuf,
    /// Modification times of the configuration file and its includes when
    /// they were last read, so edits to any of them are picked up.
    #[cfg(feature = "config-watch")]
    config_stamp: Vec<Option<std::time::SystemTime>>,

    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    seat_state: SeatState<Self>,
    data_device_state: DataDeviceState,
    session_lock_state: SessionLockManagerState,
    lock: LockState,
    /// `ext-idle-notify`: tells `swayidle` when the user stops and resumes
    /// using the keyboard and pointer.
    idle_notifier_state: IdleNotifierState<Self>,
    _idle_inhibit_state: IdleInhibitManagerState,
    /// Surfaces (video players, presentations) keeping the session awake.
    idle_inhibitors: std::collections::HashSet<WlSurface>,
    /// Middle-click paste (`zwp_primary_selection_device_manager_v1`).
    primary_selection_state: PrimarySelectionState,
    /// `wp_viewporter`: clients crop and scale buffers (video players,
    /// browsers) without copying them.
    _viewporter_state: ViewporterState,
    /// `xdg-activation`: clients hand focus to each other (a link opening
    /// the browser, a notification raising its app).
    activation_state: smithay::wayland::xdg_activation::XdgActivationState,
    /// `relative-pointer` and `pointer-constraints`: games lock or confine
    /// the pointer and read raw motion (mouse look in Roblox, shooters).
    _relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState,
    _pointer_constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState,
    /// `fractional-scale`: every surface is told its preferred scale (1).
    _fractional_scale_state: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    display_handle: DisplayHandle,
    /// Kept alive so the `wl_output`/`zxdg_output` globals stay registered.
    _output_manager_state: OutputManagerState,
    /// Serves `zwlr_layer_shell_v1`: panels, notification daemons, wallpapers
    /// and OSDs are ordinary clients of this protocol.
    layer_shell_state: WlrLayerShellState,
    /// Serves `zxdg_decoration_manager_v1`: Veryon draws borders, shadows and
    /// rounded corners itself, so clients are asked not to draw title bars.
    _decoration_state: XdgDecorationState,
    popup_manager: PopupManager,

    /// Kept alive so the seat and its globals stay registered.
    _seat: Seat<Self>,
    keyboard: KeyboardHandle<Self>,
    pointer: PointerHandle<Self>,
    /// Three- and four-finger touchpad swipe in progress.
    swipe: veryon_core::SwipeTracker,
    /// `pointer-gestures`: pinch and hold reach clients.
    _pointer_gestures_state: smithay::wayland::pointer_gestures::PointerGesturesState,

    output: Output,
    space: Space<Window>,
    /// Damage tracking for the nested window; the DRM compositor tracks its
    /// own per swapchain buffer.
    damage_tracker: OutputDamageTracker,
    /// In headless mode the compositor runs the full protocol stack and
    /// window model without drawing anything.
    backend: Backend,
    /// `zwp_linux_dmabuf_v1`: GPU clients share buffers without a copy.
    dmabuf_state: DmabufState,
    _dmabuf_global: Option<DmabufGlobal>,
    /// Pointer image requested by the focused client.
    cursor_status: CursorImageStatus,
    /// XCursor theme, loaded when Veryon draws the pointer itself.
    cursors: Option<Cursors>,
    /// Keyboard settings last applied, to recompile the keymap only when a
    /// reload changes it.
    applied_input: InputConfig,
    /// `[output]` last applied, so a reload switches modes only when it
    /// changed (a mode set by an output tool stays until then).
    applied_output: veryon_core::config::OutputConfig,

    wm: Wm,
    windows: HashMap<WindowId, Window>,
    /// Last location a window was mapped at, so the scene graph is only touched
    /// when the layout really moved it (avoiding pointless z-order churn).
    mapped: HashMap<WindowId, (i32, i32)>,
    /// Last size, fullscreen and maximized state sent to each client, so
    /// configures are not flooded.
    configured: HashMap<WindowId, (i32, i32, bool, bool, bool)>,
    /// In-flight window rectangles; the scene graph draws `current()`.
    animations: HashMap<WindowId, RectAnimator>,
    /// Windows playing their open animation (rise and fade in).
    opening: std::collections::HashSet<WindowId>,
    last_animation_frame: Instant,
    /// Workspace drawn last, so a switch can slide in from the right side.
    last_workspace_position: WorkspacePosition,

    pointer_location: Point<f64, Logical>,
    /// The camera over the windows, as on driftwm (zoom and pan). Panels
    /// and the pointer are not transformed; input is mapped back with
    /// [`Self::to_canvas`].
    camera: veryon_core::Camera,
    /// Last screen position while the background is dragged to pan.
    pan_from: Option<Point<f64, Logical>>,
    /// Zoom when a three-finger pinch started; the pinch scales it.
    pinch_zoom: Option<f64>,
    /// Floating window being moved or resized with the pointer.
    grab: Option<PointerGrab>,
    /// Dynamic canvas: a window dragged around the ring.
    orbit_drag: Option<OrbitDrag>,
    /// Dynamic canvas: `sync_layout` follows a turn of the ring, which moves
    /// the windows straight to their places instead of easing there.
    orbit_turning: bool,
    /// When the ring last turned: it turns in steps of [`ORBIT_STEP`].
    orbit_turned: Instant,
    /// Dynamic canvas: a button whose press brought a window up or sent it
    /// back; its release is not sent to any client either.
    orbit_button: Option<u32>,
    /// Corner the pointer fired last; it fires again only after leaving.
    #[cfg(feature = "overview")]
    hot_corner: Option<Corner>,
    /// Last pointer motion, for `cursor_hide_after`.
    last_motion: Instant,
    cursor_hidden: bool,
    /// Touchpad scroll not yet turned into wheel-binding steps, per axis.
    wheel_travel: [f64; 2],
    /// Layer surface accepting the keyboard (`on_demand`, or `exclusive` on a
    /// layer below windows) the user clicked into; it keeps the keyboard
    /// until a window is clicked or focused, or it stops accepting it.
    layer_focus: Option<WlSurface>,
    /// Material You scheme generated from `[theme]`.
    palette: Palette,
    /// Window decorations (borders, shadows, rounded corners) kept across frames.
    chrome: Chrome,
    /// `veryonctl subscribe` connections and the state they were last sent.
    #[cfg(feature = "ipc")]
    subscribers: Vec<std::sync::mpsc::Sender<veryon_ipc::Response>>,
    #[cfg(feature = "ipc")]
    published: Option<veryon_ipc::StateReport>,
    /// The scheme changed since subscribers last heard about it.
    #[cfg(feature = "ipc")]
    theme_unpublished: bool,
    needs_redraw: bool,
    /// Taskbars (`wlr-foreign-toplevel-management`) and what they were told.
    #[cfg(feature = "foreign-toplevel")]
    foreign_toplevels: foreign_toplevel::ForeignToplevels,
    /// `wlr-output-management` managers and what they were told.
    output_management: output_management::OutputManagement,
    /// `wlr-screencopy` copies waiting for the next rendered frame.
    #[cfg(feature = "screencopy")]
    screencopy: Vec<screencopy::PendingCopy>,
    /// Super is held and nothing else happened since it went down: its
    /// release is a tap (`behavior.super_tap`).
    super_armed: bool,
    /// The keyboard filter saw a super tap; run its action after the event.
    super_tapped: bool,
    /// Super and shift are held together and nothing else happened.
    #[cfg(feature = "orb-shell")]
    super_shift_armed: bool,
    /// The keyboard filter saw a super+shift tap (`behavior.super_shift_tap`).
    #[cfg(feature = "orb-shell")]
    super_shift_tapped: bool,
    /// The full edition's sphere, which hosts the menu.
    #[cfg(feature = "orb-shell")]
    orb: orb::Orb,
    /// The Larry sidebar on the right edge.
    #[cfg(feature = "larry")]
    larry: larry::Larry,
    /// The full edition's other shell: menu bar, dock (`[shell] style`).
    #[cfg(feature = "orb-shell")]
    glass: glass::Glass,
    /// The video or shader playing in place of the wallpaper picture.
    livewall: livewall::LiveWall,
    /// The desktop widgets, between the wallpaper and the windows.
    #[cfg(feature = "orb-shell")]
    desktop: desktop::Desktop,
    /// The button that pressed a desktop widget, until it comes up.
    #[cfg(feature = "orb-shell")]
    desktop_button: Option<u32>,
    /// The shortcut sheet (super+slash).
    #[cfg(feature = "orb-shell")]
    keys: keys::KeySheet,
    /// The clipboard history (super+v), in memory only.
    #[cfg(feature = "orb-shell")]
    clipboard: clipboard::ClipboardHistory,
    /// The welcome screen (first login, `veryonctl welcome`).
    #[cfg(all(feature = "orb-shell", feature = "rice"))]
    welcome: welcome::Welcome,
    /// An app copied text; it is read on the next tick (the seat records
    /// the copy only after telling us).
    #[cfg(feature = "orb-shell")]
    clipboard_changed: bool,
    /// The button pressed while a sheet was open: its release is the sheet's.
    #[cfg(feature = "orb-shell")]
    sheet_button: Option<u32>,
    /// Do not disturb (the glass shell's control centre): notifications
    /// are not shown.
    #[cfg(feature = "orb-shell")]
    quiet: bool,
    /// The night light as shown now, in kelvin (6500: off).
    night_kelvin: f32,
    /// `night-light on|off` until `night-light auto`; `None` follows the
    /// schedule in `[night_light]`.
    night_override: Option<bool>,
    /// When the schedule was last looked at, and what it said.
    night_checked: Option<(Instant, bool)>,
    /// When do not disturb turns itself off (`quiet 30m`).
    #[cfg(feature = "orb-shell")]
    quiet_until: Option<Instant>,
    /// Notifications held while quiet, told when it ends.
    #[cfg(feature = "orb-shell")]
    quiet_held: u32,
    /// The running app launcher, so a second tap closes it.
    launcher: Option<std::process::Child>,
    /// Veryon's own notification cards (top-left corner).
    notifications: Notifications,
    /// The volume on screen (`volume` actions, the media keys).
    osd: osd::Osd,
    /// A volume key held down, repeating.
    volume_repeat: Option<VolumeRepeat>,
    /// Veryon's menu: the dot and the bars it opens into.
    menu: menu::Menu,
    /// The wallpaper, its picker and the wave between pictures.
    wallpaper: wallpaper::Wallpaper,
    /// The button the wallpaper picker took.
    wallpaper_button: Option<u32>,
    /// The wallpaper picker's shortcut opened it (a press elsewhere, or the
    /// shortcut again, puts it away).
    picker_wanted: bool,
    /// The picture the arrows stopped on, written when the deck closes.
    picker_pending: Option<std::path::PathBuf>,
    /// The compositor wrote the config itself (a pinned app, a wallpaper):
    /// the reload that follows needs no "reloaded" notice.
    own_write: bool,
    /// The button the menu took, so its release goes to the menu too.
    menu_button: Option<u32>,
    /// The button whose press the Larry sidebar took; its release is the
    /// sidebar's too.
    #[cfg(feature = "larry")]
    larry_button: Option<u32>,
    /// The window whose title bar buttons are under the pointer, and which
    /// button.
    #[cfg(feature = "orb-shell")]
    title_hover: Option<(WindowId, glass::titlebar::Button)>,
    /// The last click on a title bar, for a double click.
    #[cfg(feature = "orb-shell")]
    title_click: Option<(WindowId, Instant)>,
    /// Button whose press hit a notification: its release is swallowed too.
    notification_button: Option<u32>,
    /// Set when the compositor should exit.
    pub exit: bool,
}

impl Veryon {
    /// Build the compositor around an already initialized nested backend.
    #[cfg(feature = "nested")]
    pub fn new(
        config_path: PathBuf,
        config: Config,
        backend: WinitGraphicsBackend<GlesRenderer>,
        display_handle: &DisplayHandle,
        loop_handle: LoopHandle<'static, Self>,
    ) -> Result<Self, Box<dyn Error>> {
        let window_size = backend.window_size();
        let spec = OutputSpec {
            name: "VERYON-1".to_string(),
            make: "Veryon".to_string(),
            model: "Nested".to_string(),
            physical_mm: (0, 0),
            mode: Mode {
                size: window_size,
                refresh: 60_000,
            },
        };
        let state = Self::build(
            config_path,
            config,
            spec,
            Backend::Winit(Box::new(backend)),
            display_handle,
            loop_handle,
        )?;
        state.update_workspace_indicator();
        Ok(state)
    }

    /// Build the compositor for a standalone session on the GPU.
    pub fn new_drm(
        config_path: PathBuf,
        config: Config,
        drm: DrmBackend,
        spec: OutputSpec,
        display_handle: &DisplayHandle,
        loop_handle: LoopHandle<'static, Self>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut state = Self::build(
            config_path,
            config,
            spec,
            Backend::Drm(Box::new(drm)),
            display_handle,
            loop_handle,
        )?;
        if let Backend::Drm(drm) = &mut state.backend {
            drm.attach_output(&state.output)?;
        }
        state.advertise_modes();
        state.apply_output_config();
        Ok(state)
    }

    /// Build a headless compositor: the real `Display`, socket, protocol
    /// handlers and window model, with rendering disabled.
    ///
    /// This path needs no display server, GPU or DRM device, which is what makes
    /// the protocol layer testable in CI and on machines without graphics.
    #[cfg(feature = "headless")]
    pub fn new_headless(
        config_path: PathBuf,
        config: Config,
        size: VSize,
        display_handle: &DisplayHandle,
        loop_handle: LoopHandle<'static, Self>,
    ) -> Result<Self, Box<dyn Error>> {
        let spec = OutputSpec {
            name: "VERYON-1".to_string(),
            make: "Veryon".to_string(),
            model: "Headless".to_string(),
            physical_mm: (0, 0),
            mode: Mode {
                size: (size.w, size.h).into(),
                refresh: 60_000,
            },
        };
        Self::build(
            config_path,
            config,
            spec,
            Backend::Headless,
            display_handle,
            loop_handle,
        )
    }

    fn build(
        config_path: PathBuf,
        config: Config,
        spec: OutputSpec,
        mut backend: Backend,
        display_handle: &DisplayHandle,
        loop_handle: LoopHandle<'static, Self>,
    ) -> Result<Self, Box<dyn Error>> {
        let size = VSize::new(spec.mode.size.w, spec.mode.size.h);
        let dh = display_handle.clone();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(
            &dh,
            vec![wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888],
        );

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "veryon");
        let input = config.input.clone();
        let (delay, rate) = repeat_info(&input);
        let keymap = effective_keymap(&input);
        let keyboard = match seat.add_keyboard(xkb_config(&keymap), delay, rate) {
            Ok(keyboard) => keyboard,
            Err(error) => {
                // A misspelt layout must not keep the session from starting.
                tracing::error!(
                    ?error,
                    layout = keymap.keyboard_layout,
                    "invalid keyboard layout, using the XKB default"
                );
                seat.add_keyboard(XkbConfig::default(), delay, rate)?
            }
        };
        let pointer = seat.add_pointer();

        // Only a real renderer can import GPU buffers. Version 4 with a
        // default feedback names the GPU; version 3 is the fallback when the
        // render node cannot be determined.
        let mut dmabuf_state = DmabufState::new();
        let render_node = backend.render_node();
        let dmabuf_global = backend.renderer().map(|renderer| {
            let formats = renderer.dmabuf_formats();
            let feedback = render_node.and_then(|node| {
                DmabufFeedbackBuilder::new(node.dev_id(), formats.clone())
                    .build()
                    .ok()
            });
            match feedback {
                Some(feedback) => {
                    dmabuf_state.create_global_with_default_feedback::<Self>(&dh, &feedback)
                }
                None => {
                    tracing::warn!("GPU render node unknown: offering dmabuf v3 only");
                    dmabuf_state.create_global::<Self>(&dh, formats)
                }
            }
        });
        let cursors = backend.draws_cursor().then(Cursors::load);

        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&dh, |_| true);
        #[cfg(feature = "larry")]
        let larry = larry::Larry::ligar(&loop_handle);
        let idle_notifier_state = IdleNotifierState::new(&dh, loop_handle);
        let idle_inhibit_state = IdleInhibitManagerState::new::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        let activation_state =
            smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(&dh);
        let relative_pointer_state =
            smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(&dh);
        let pointer_constraints_state =
            smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(&dh);
        let pointer_gestures_state =
            smithay::wayland::pointer_gestures::PointerGesturesState::new::<Self>(&dh);
        let fractional_scale_state =
            smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(&dh);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let decoration_state = XdgDecorationState::new::<Self>(&dh);
        dh.create_global::<Self, smithay::reexports::wayland_protocols_wlr::output_management::v1::server::zwlr_output_manager_v1::ZwlrOutputManagerV1, ()>(
            output_management::VERSION,
            (),
        );
        #[cfg(feature = "foreign-toplevel")]
        dh.create_global::<Self, smithay::reexports::wayland_protocols_wlr::foreign_toplevel::v1::server::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, ()>(
            foreign_toplevel::VERSION,
            (),
        );
        #[cfg(feature = "screencopy")]
        dh.create_global::<Self, smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()>(
            screencopy::VERSION,
            (),
        );
        let popup_manager = PopupManager::default();

        let output = Output::new(
            spec.name.clone(),
            PhysicalProperties {
                size: spec.physical_mm.into(),
                subpixel: Subpixel::Unknown,
                make: spec.make.clone(),
                model: spec.model.clone(),
            },
        );
        let mode = spec.mode;
        output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        output.set_preferred(mode);

        let mut space = Space::default();
        space.map_output(&output, (0, 0));
        let damage_tracker =
            OutputDamageTracker::new((size.w, size.h), 1.0, backend.render_transform());

        let startup = config.startup.clone();
        let wm = Wm::new(config, &spec.name, size);

        let palette = wm.config().theme.palette();
        let mut state = Self {
            start: Instant::now(),
            #[cfg(feature = "config-watch")]
            config_stamp: config_stamp(&config_path, &wm.config().sources),
            config_path,
            compositor_state,
            xdg_shell_state,
            shm_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            session_lock_state,
            lock: LockState::default(),
            idle_notifier_state,
            _idle_inhibit_state: idle_inhibit_state,
            idle_inhibitors: Default::default(),
            _viewporter_state: viewporter_state,
            activation_state,
            _relative_pointer_state: relative_pointer_state,
            _pointer_constraints_state: pointer_constraints_state,
            _fractional_scale_state: fractional_scale_state,
            swipe: veryon_core::SwipeTracker::default(),
            _pointer_gestures_state: pointer_gestures_state,
            display_handle: dh.clone(),
            _output_manager_state: output_manager_state,
            layer_shell_state,
            _decoration_state: decoration_state,
            popup_manager,
            _seat: seat,
            keyboard,
            pointer,
            output,
            space,
            damage_tracker,
            backend,
            dmabuf_state,
            _dmabuf_global: dmabuf_global,
            cursor_status: CursorImageStatus::default_named(),
            cursors,
            applied_input: input,
            applied_output: veryon_core::config::OutputConfig::default(),
            wm,
            windows: HashMap::new(),
            mapped: HashMap::new(),
            configured: HashMap::new(),
            animations: HashMap::new(),
            opening: Default::default(),
            last_animation_frame: Instant::now(),
            last_workspace_position: WorkspacePosition::default(),
            pointer_location: (0.0, 0.0).into(),
            camera: veryon_core::Camera::default(),
            pan_from: None,
            pinch_zoom: None,
            grab: None,
            orbit_drag: None,
            orbit_turning: false,
            orbit_turned: Instant::now(),
            orbit_button: None,
            #[cfg(feature = "overview")]
            hot_corner: None,
            last_motion: Instant::now(),
            cursor_hidden: false,
            wheel_travel: [0.0; 2],
            layer_focus: None,
            palette,
            chrome: Chrome::default(),
            #[cfg(feature = "ipc")]
            subscribers: Vec::new(),
            #[cfg(feature = "ipc")]
            published: None,
            #[cfg(feature = "ipc")]
            theme_unpublished: false,
            needs_redraw: true,
            #[cfg(feature = "screencopy")]
            screencopy: Vec::new(),
            #[cfg(feature = "foreign-toplevel")]
            foreign_toplevels: Default::default(),
            output_management: Default::default(),
            exit: false,
            super_armed: false,
            super_tapped: false,
            #[cfg(feature = "orb-shell")]
            super_shift_armed: false,
            #[cfg(feature = "orb-shell")]
            super_shift_tapped: false,
            #[cfg(feature = "orb-shell")]
            orb: orb::Orb::default(),
            #[cfg(feature = "larry")]
            larry,
            #[cfg(feature = "orb-shell")]
            glass: glass::Glass::default(),
            livewall: livewall::LiveWall::default(),
            #[cfg(feature = "orb-shell")]
            desktop: desktop::Desktop::default(),
            #[cfg(feature = "orb-shell")]
            desktop_button: None,
            #[cfg(feature = "orb-shell")]
            keys: keys::KeySheet::default(),
            #[cfg(feature = "orb-shell")]
            sheet_button: None,
            #[cfg(feature = "orb-shell")]
            clipboard: clipboard::ClipboardHistory::default(),
            #[cfg(all(feature = "orb-shell", feature = "rice"))]
            welcome: welcome::Welcome::default(),
            #[cfg(feature = "orb-shell")]
            clipboard_changed: false,
            #[cfg(feature = "orb-shell")]
            quiet: false,
            night_kelvin: 6500.0,
            night_override: None,
            night_checked: None,
            #[cfg(feature = "orb-shell")]
            quiet_until: None,
            #[cfg(feature = "orb-shell")]
            quiet_held: 0,
            launcher: None,
            notifications: Notifications::default(),
            osd: osd::Osd::default(),
            volume_repeat: None,
            menu: menu::Menu::default(),
            wallpaper: wallpaper::Wallpaper::default(),
            wallpaper_button: None,
            picker_wanted: false,
            picker_pending: None,
            own_write: false,
            menu_button: None,
            #[cfg(feature = "larry")]
            larry_button: None,
            #[cfg(feature = "orb-shell")]
            title_hover: None,
            #[cfg(feature = "orb-shell")]
            title_click: None,
            notification_button: None,
        };

        state.output.create_global::<Self>(&dh);
        state.refresh_theme();
        if let Some(error) = STARTUP_CONFIG_ERROR.get() {
            state.notify_always(Message::ConfigError.text(), Some(error));
        }
        if let Some(warnings) = STARTUP_CONFIG_WARNINGS.get() {
            let body = crate::notify::config_warnings_body(warnings);
            state.notify_always(Message::ConfigPartial.text(), Some(&body));
        }

        // A standalone session is the user's desktop: D-Bus activated
        // services (portals, notification daemons) must find it too, and
        // they are started by the bus, not by Veryon.
        if matches!(state.backend, Backend::Drm(_)) && on_path("dbus-update-activation-environment")
        {
            // DISPLAY only exists when XWayland runs; naming an unset
            // variable would make the tool fail.
            let display = CHILD_ENV
                .get()
                .is_some_and(|vars| vars.iter().any(|(key, _)| key == "DISPLAY"));
            spawn(&format!(
                "dbus-update-activation-environment --systemd \
                 WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE{}",
                if display { " DISPLAY" } else { "" }
            ));
        }
        // The admin password dialog. Not when the user starts an agent of
        // their own; with one already serving, veryon-polkit exits quietly.
        if matches!(state.backend, Backend::Drm(_))
            && on_path("veryon-polkit")
            && !startup.iter().any(|command| command.contains("polkit"))
        {
            spawn("veryon-polkit");
        }
        for command in startup {
            spawn(&command);
        }

        state.configure_shell(state.wm.config().menu.clone());
        state.osd.configure(&state.wm.config().osd);
        state.osd.restyle(&state.palette);
        state.menu.load_layout();
        state.menu.restyle(&state.palette);
        #[cfg(feature = "orb-shell")]
        state.orb.restyle(&state.palette);
        #[cfg(feature = "larry")]
        state.larry.restyle(&state.palette);
        #[cfg(feature = "orb-shell")]
        state.glass.restyle(&state.palette);
        #[cfg(feature = "orb-shell")]
        state.desktop.restyle(&state.palette);
        #[cfg(feature = "orb-shell")]
        state.keys.restyle(&state.palette);
        #[cfg(feature = "orb-shell")]
        state.clipboard.restyle(&state.palette);
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        state.welcome.restyle(&state.palette);
        let size = state.output_logical_size();
        state.menu.set_output(size.w, size.h);
        #[cfg(feature = "orb-shell")]
        state.orb.set_output(size.w, size.h);
        #[cfg(feature = "larry")]
        state.larry.set_output(size.w, size.h);
        // The glass shell needs the size as well: a standalone session keeps
        // its first mode, so no later mode change would give it one.
        #[cfg(feature = "orb-shell")]
        state.glass.set_output(size.w, size.h);
        #[cfg(feature = "orb-shell")]
        state.desktop.set_output(size.w, size.h);
        #[cfg(feature = "orb-shell")]
        state.keys.set_output(size.w, size.h);
        #[cfg(feature = "orb-shell")]
        state.clipboard.set_output(size.w, size.h);
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        state.welcome.set_output(size.w, size.h);
        // The first login on a real screen: say hello.
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        if !state.backend.is_headless() && welcome::first_login() {
            let config = state.wm.config();
            let (bindings, tap) = (config.bindings.clone(), config.behavior.super_tap_action());
            state.welcome.show(&bindings, tap.as_ref());
        }
        state.wallpaper.set_output(size.w, size.h);
        state.wallpaper.restyle(&state.palette);
        state.livewall.set_output(size.w, size.h);
        state.livewall.restyle(&state.palette);
        let wallpaper = state.wm.config().wallpaper.clone();
        state.wallpaper.configure(&wallpaper);
        state.livewall.configure(&wallpaper);

        Ok(state)
    }

    /// Redraw if anything changed and push frame callbacks. Called once per
    /// event-loop iteration.
    pub fn tick(&mut self) -> Result<(), Box<dyn Error>> {
        // Every spring of the shells honours the preference, including one
        // switched by a profile.
        veryon_core::motion::set_reduced_motion(self.wm.config().motion.reduce_motion);
        let now = Instant::now();
        // The loop sleeps while nothing moves, so the time since the last
        // tick can be seconds. A transition starting now must not take all
        // of it as its first step (it would end before its first frame):
        // one step is at most a slow frame.
        let dt = now
            .duration_since(self.last_animation_frame)
            .as_secs_f64()
            .min(MAX_ANIMATION_STEP);
        self.last_animation_frame = now;

        // Draw the frame that finishes a transition too, so the last drawn
        // rectangle is the exact target and not one frame short of it.
        let mut animating = false;
        // A turning ring moves its windows' targets a little every frame.
        // Clients answering frame callbacks wake the loop at the full
        // refresh rate; the ring only steps every ORBIT_STEP.
        let since = now.duration_since(self.orbit_turned);
        if since >= ORBIT_STEP {
            self.orbit_turned = now;
            if self.wm.orbit_advance(since.as_secs_f64()) {
                self.orbit_turning = true;
                self.sync_layout();
                self.orbit_turning = false;
                self.needs_redraw = true;
            }
        }
        let mut settled = false;
        for animator in self.animations.values_mut() {
            if animator.is_running() {
                animating = true;
                animator.advance(dt);
                settled |= !animator.is_running();
            }
        }
        // On the dynamic canvas a window can grow under a pointer that does
        // not move: once it is in place, it is what the pointer is over.
        if settled && self.wm.orbit().is_some() && !self.lock.is_locked() {
            let time = self.start.elapsed().as_millis() as u32;
            self.on_pointer_moved(self.pointer_location, time);
        }
        // The frame that finishes an open animation is drawn fully opaque.
        let animations = &self.animations;
        self.opening
            .retain(|id| animations.get(id).is_some_and(RectAnimator::is_running));
        if animating {
            self.needs_redraw = true;
        }
        if !self.notifications.is_empty()
            && self.notifications.tick(now, self.notification_origin())
        {
            self.needs_redraw = true;
        }
        if let Some(held) = &mut self.volume_repeat {
            if now >= held.next {
                held.next = now + held.every;
                let op = held.op;
                self.osd.request(op, now);
            }
        }
        if self.osd.tick(now, self.output_logical_size()) {
            self.needs_redraw = true;
        }
        if let Some(error) = self.osd.take_error() {
            tracing::warn!(%error, "volume");
            let title = if crate::notify::portuguese() {
                "Não deu para mudar o volume"
            } else {
                "Could not change the volume"
            };
            self.notify(title, Some(&error));
        }
        #[cfg(feature = "orb-shell")]
        if !self.lock.is_locked() {
            let fullscreen = {
                let snapshot = self.wm.snapshot();
                // Windows under the pieces along the top edge hide them.
                self.orb
                    .set_windows(snapshot.placements.iter().map(|placement| {
                        let rect = placement.rect;
                        (
                            f64::from(rect.x - snapshot.output.x),
                            f64::from(rect.y - snapshot.output.y),
                            f64::from(rect.w),
                            f64::from(rect.h),
                        )
                    }));
                snapshot
                    .focused
                    .is_some_and(|id| snapshot.is_fullscreen(id))
            };
            self.orb.set_paused(fullscreen);
            if self.orb.tick(now, &mut self.menu) {
                self.needs_redraw = true;
            }
            if self.glass.enabled() {
                let info = {
                    let snapshot = self.wm.snapshot();
                    glass::Info {
                        app: snapshot
                            .focused
                            .and_then(|id| self.wm.window(id))
                            .map(|window| window.app_id().to_string())
                            .filter(|app| !app.is_empty()),
                        workspace: snapshot.workspace_index,
                        workspaces: snapshot.workspace_count,
                        layout: snapshot.layout,
                        running: {
                            let mut running: Vec<String> = Vec::new();
                            for window in self.wm.windows() {
                                let app = window.app_id();
                                if !app.is_empty() && !running.iter().any(|known| known == app) {
                                    running.push(app.to_string());
                                }
                            }
                            running
                        },
                        fullscreen,
                        maximized: snapshot
                            .placements
                            .iter()
                            .any(|placement| self.wm.is_maximized(placement.window)),
                    }
                };
                let (generation, backdrop) = self
                    .livewall
                    .backdrop()
                    .unwrap_or_else(|| self.wallpaper.backdrop());
                self.glass.set_backdrop(generation, backdrop);
                let reserved = self.glass.reserve();
                if self.glass.tick(now, info) {
                    self.needs_redraw = true;
                }
                if let Some(output) = self.glass.due(now) {
                    self.needs_redraw = true;
                    self.glass_output(Some(output));
                }
                // A maximized window takes the dock's strip (and gives it
                // back): the usable area changes.
                if self.glass.reserve() != reserved {
                    self.arrange_layers();
                    self.needs_redraw = true;
                }
            }
        }
        // The desktop widgets: read what is due and draw what changed.
        #[cfg(feature = "orb-shell")]
        {
            self.desktop.set_hidden(self.lock.is_locked());
            let (generation, backdrop) = self
                .livewall
                .backdrop()
                .unwrap_or_else(|| self.wallpaper.backdrop());
            self.desktop.set_backdrop(generation, backdrop);
            let read = self.desktop.tick(now);
            if self.desktop.prepare() || read {
                self.needs_redraw = true;
            }
        }
        // The night light: the schedule, and the slow turn to its colour.
        self.night_light_tick(now);
        // Do not disturb for a while: its time is up.
        #[cfg(feature = "orb-shell")]
        if self.quiet_until.is_some_and(|until| now >= until) {
            self.set_quiet(false, None);
        }
        // The shortcut sheet: its fade and what typing changed.
        #[cfg(feature = "orb-shell")]
        {
            if self.lock.is_locked() {
                self.keys.close();
            }
            let moved = self.keys.tick(now);
            if self.keys.prepare() || moved {
                self.needs_redraw = true;
            }
            if self.lock.is_locked() {
                self.clipboard.close();
            }
            // A new copy: read it now that the seat holds it.
            if std::mem::take(&mut self.clipboard_changed) {
                self.read_clipboard();
            }
            let moved = self.clipboard.tick(now);
            if self.clipboard.prepare() || moved {
                self.needs_redraw = true;
            }
        }
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        {
            if self.lock.is_locked() {
                self.welcome.close();
            }
            let moved = self.welcome.tick(now);
            if self.welcome.prepare() || moved {
                self.needs_redraw = true;
            }
        }
        // The Larry sidebar hides behind the lock screen and under a
        // fullscreen window.
        #[cfg(feature = "larry")]
        {
            let fullscreen = {
                let snapshot = self.wm.snapshot();
                snapshot
                    .focused
                    .is_some_and(|id| snapshot.is_fullscreen(id))
            };
            let por = if self.lock.is_locked() {
                larry::EsconderPor::Bloqueio
            } else if fullscreen {
                larry::EsconderPor::TelaCheia
            } else {
                larry::EsconderPor::Nada
            };
            self.larry.esconder(por, now);
            // The cow walks on top of the dock, not behind it.
            #[cfg(feature = "orb-shell")]
            self.larry.set_reserva_baixo(self.glass.reserve().1);
            if self.larry.tick(now) {
                self.needs_redraw = true;
            }
        }
        if !self.lock.is_locked() && self.menu.tick(now) {
            self.needs_redraw = true;
        }
        // The wallpaper picker shows only when its shortcut opened it.
        self.wallpaper
            .set_picker(self.picker_wanted && !self.lock.is_locked());
        if !self.wallpaper.picker_open() {
            if let Some(path) = self.picker_pending.take() {
                self.save_wallpaper(&path);
            }
        }
        if self.wallpaper.tick(now) {
            self.needs_redraw = true;
        }
        // The live wallpaper holds still where nothing of it shows.
        {
            let snapshot = self.wm.snapshot();
            let covered = self.lock.is_locked()
                || snapshot
                    .focused
                    .is_some_and(|id| snapshot.is_fullscreen(id) || self.wm.is_maximized(id));
            self.livewall.set_covered(covered);
        }
        if self.livewall.tick(now) {
            self.needs_redraw = true;
        }
        if let Some(error) = self.livewall.take_error() {
            tracing::warn!(%error, "live wallpaper");
            let title = if crate::notify::portuguese() {
                "Não deu para animar o papel de parede"
            } else {
                "Could not play the wallpaper"
            };
            self.notify(title, Some(&error));
        }
        if let Some(error) = self.wallpaper.take_error() {
            tracing::warn!(%error, "wallpaper");
            let title = if crate::notify::portuguese() {
                "Não deu para abrir o papel de parede"
            } else {
                "Could not open the wallpaper"
            };
            self.notify(title, Some(&error));
        }

        // A standalone session draws at most one frame per vblank: while a
        // page flip is pending the redraw waits, and the vblank wakes the loop.
        if self.needs_redraw && self.backend.can_render() {
            self.needs_redraw = false;
            self.sync_layout();
            self.render()?;
            self.send_frame_callbacks();
            // The frame just drawn shows the lock screen (or black) instead
            // of the desktop, so the lock can be confirmed now.
            if let LockState::Locked { confirm, .. } = &mut self.lock {
                if let Some(confirm) = confirm.take() {
                    confirm.lock();
                    tracing::info!("session locked");
                }
            }
        }
        if self.cursor_hide_in() == Some(Duration::ZERO) {
            self.set_cursor_hidden(true);
        }
        #[cfg(feature = "foreign-toplevel")]
        self.refresh_foreign_toplevels();
        self.refresh_output_heads();
        #[cfg(feature = "ipc")]
        self.publish_events();
        Ok(())
    }

    /// Bound the event-loop sleep while an animation needs another frame.
    pub fn dispatch_wait(&self, idle_wait: Option<Duration>) -> Option<Duration> {
        const FRAME_INTERVAL: Duration = Duration::from_millis(16);
        // Wake up in time to hide an idle pointer.
        let idle_wait = match (idle_wait, self.cursor_hide_in()) {
            (Some(wait), Some(hide)) => Some(wait.min(hide)),
            (wait, hide) => wait.or(hide),
        };
        // Notifications wake the loop only while they move, and once when
        // their time is up.
        let idle_wait = match (idle_wait, self.notifications.next_wake(Instant::now())) {
            (Some(wait), Some(card)) => Some(wait.min(card)),
            (wait, card) => wait.or(card),
        };
        // The menu wakes the loop only while it moves (or floats, or its
        // dashboard is due for a refresh).
        let held = self
            .volume_repeat
            .map(|held| held.next.saturating_duration_since(Instant::now()));
        let idle_wait = match (idle_wait, held) {
            (Some(wait), Some(held)) => Some(wait.min(held)),
            (wait, held) => wait.or(held),
        };
        let idle_wait = match (idle_wait, self.osd.next_wake(Instant::now())) {
            (Some(wait), Some(osd)) => Some(wait.min(osd)),
            (wait, osd) => wait.or(osd),
        };
        let idle_wait = match (idle_wait, self.menu.next_wake(Instant::now())) {
            (Some(wait), Some(menu)) => Some(wait.min(menu)),
            (wait, menu) => wait.or(menu),
        };
        #[cfg(feature = "larry")]
        let idle_wait = match (idle_wait, self.larry.next_wake(Instant::now())) {
            (Some(wait), Some(larry)) => Some(wait.min(larry)),
            (wait, larry) => wait.or(larry),
        };
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (idle_wait, self.orb.next_wake(Instant::now())) {
            (Some(wait), Some(orb)) => Some(wait.min(orb)),
            (wait, orb) => wait.or(orb),
        };
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (idle_wait, self.glass.next_wake(Instant::now())) {
            (Some(wait), Some(glass)) => Some(wait.min(glass)),
            (wait, glass) => wait.or(glass),
        };
        // The night light turns, or looks at the clock again.
        let idle_wait = match (idle_wait, self.night_light_wake()) {
            (Some(wait), Some(night)) => Some(wait.min(night)),
            (wait, night) => wait.or(night),
        };
        // Do not disturb ends on time.
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (
            idle_wait,
            self.quiet_until
                .map(|until| until.saturating_duration_since(Instant::now())),
        ) {
            (Some(wait), Some(quiet)) => Some(wait.min(quiet)),
            (wait, quiet) => wait.or(quiet),
        };
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        let idle_wait = match (idle_wait, self.welcome.next_wake()) {
            (Some(wait), Some(welcome)) => Some(wait.min(welcome)),
            (wait, welcome) => wait.or(welcome),
        };
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (idle_wait, self.clipboard.next_wake()) {
            (Some(wait), Some(clipboard)) => Some(wait.min(clipboard)),
            (wait, clipboard) => wait.or(clipboard),
        };
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (idle_wait, self.keys.next_wake()) {
            (Some(wait), Some(keys)) => Some(wait.min(keys)),
            (wait, keys) => wait.or(keys),
        };
        #[cfg(feature = "orb-shell")]
        let idle_wait = match (idle_wait, self.desktop.next_wake(Instant::now())) {
            (Some(wait), Some(desktop)) => Some(wait.min(desktop)),
            (wait, desktop) => wait.or(desktop),
        };
        let idle_wait = match (idle_wait, self.livewall.next_wake(Instant::now())) {
            (Some(wait), Some(live)) => Some(wait.min(live)),
            (wait, live) => wait.or(live),
        };
        let idle_wait = match (idle_wait, self.wallpaper.next_wake()) {
            (Some(wait), Some(wallpaper)) => Some(wait.min(wallpaper)),
            (wait, wallpaper) => wait.or(wallpaper),
        };
        const TURN_INTERVAL: Duration = ORBIT_STEP;
        let turning = self
            .wm
            .orbit()
            .is_some_and(veryon_core::orbit::Orbit::moving);
        if self.animations.values().any(RectAnimator::is_running) {
            Some(idle_wait.map_or(FRAME_INTERVAL, |wait| wait.min(FRAME_INTERVAL)))
        } else if turning {
            Some(idle_wait.map_or(TURN_INTERVAL, |wait| wait.min(TURN_INTERVAL)))
        } else {
            idle_wait
        }
    }

    /// Handle an event from the nested winit backend.
    #[cfg(feature = "nested")]
    pub fn on_winit_event(&mut self, event: WinitEvent) {
        match event {
            WinitEvent::Resized { size, .. } => {
                self.update_output(Mode {
                    size,
                    refresh: 60_000,
                });
            }
            WinitEvent::CloseRequested => self.exit = true,
            WinitEvent::Redraw => self.needs_redraw = true,
            WinitEvent::Input(InputEvent::PointerMotionAbsolute { event }) => {
                // The nested window reports physical window pixels.
                let position = event.position();
                let scale = self.scale_factor().max(f64::EPSILON);
                let location = Point::from((position.x / scale, position.y / scale));
                self.idle_notifier_state.notify_activity(&self._seat);
                self.on_pointer_moved(location, event.time_msec());
            }
            WinitEvent::Input(event) => self.on_input(event),
            _ => {}
        }
    }

    /// Handle an event from libinput (standalone session): track devices for
    /// `[input]`, then treat it like any other input.
    pub fn on_libinput(&mut self, event: InputEvent<LibinputInputBackend>) {
        let config = self.wm.config().input.clone();
        match &event {
            InputEvent::DeviceAdded { device } => {
                if let Backend::Drm(drm) = &mut self.backend {
                    drm.device_added(device.clone(), &config);
                }
            }
            InputEvent::DeviceRemoved { device } => {
                if let Backend::Drm(drm) = &mut self.backend {
                    drm.device_removed(device);
                }
            }
            _ => {}
        }
        self.on_input(event);
    }

    /// Keyboard, pointer and scroll input from any backend.
    fn on_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        if !matches!(
            event,
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
        ) {
            // Any real input resets the idle timers of `swayidle`.
            self.idle_notifier_state.notify_activity(&self._seat);
        }
        match event {
            InputEvent::Keyboard { event } => self.on_keyboard::<B>(event),
            InputEvent::PointerMotion { event } => {
                // Mice and touchpads report relative motion; the pointer stays
                // on the output. Games also get the raw motion, and may lock
                // or confine the pointer to their window.
                self.on_relative_motion(
                    event.delta(),
                    event.delta_unaccel(),
                    event.time(),
                    event.time_msec(),
                );
            }
            InputEvent::PointerMotionAbsolute { event } => {
                // Tablets, touchscreens in pointer mode and virtual machines.
                let size = self.output_logical_size();
                let location = event.position_transformed(size);
                self.on_pointer_moved(self.clamp_to_output(location), event.time_msec());
            }
            InputEvent::PointerButton { event } => self.on_pointer_button::<B>(&event),
            InputEvent::PointerAxis { event } => self.on_pointer_axis::<B>(&event),
            InputEvent::GestureSwipeBegin { event } => {
                use smithay::backend::input::GestureBeginEvent;
                let claimed = self.wm.config().behavior.touchpad_gestures
                    && !self.lock.is_locked()
                    && self.swipe.begin(event.fingers());
                if !claimed {
                    let pointer = self.pointer.clone();
                    pointer.gesture_swipe_begin(
                        self,
                        &smithay::input::pointer::GestureSwipeBeginEvent {
                            serial: SERIAL_COUNTER.next_serial(),
                            time: event.time_msec(),
                            fingers: event.fingers(),
                        },
                    );
                }
            }
            InputEvent::GestureSwipeUpdate { event } => {
                use smithay::backend::input::GestureSwipeUpdateEvent;
                if self.swipe.active() {
                    self.swipe.update(event.delta_x(), event.delta_y());
                } else {
                    let pointer = self.pointer.clone();
                    pointer.gesture_swipe_update(
                        self,
                        &smithay::input::pointer::GestureSwipeUpdateEvent {
                            time: event.time_msec(),
                            delta: event.delta(),
                        },
                    );
                }
            }
            InputEvent::GestureSwipeEnd { event } => {
                use smithay::backend::input::GestureEndEvent;
                if self.swipe.active() {
                    if let Some(action) = self.swipe.end(event.cancelled()) {
                        self.apply_action(action);
                    }
                } else {
                    let pointer = self.pointer.clone();
                    pointer.gesture_swipe_end(
                        self,
                        &smithay::input::pointer::GestureSwipeEndEvent {
                            serial: SERIAL_COUNTER.next_serial(),
                            time: event.time_msec(),
                            cancelled: event.cancelled(),
                        },
                    );
                }
            }
            // Pinch and hold always belong to the client under the pointer
            // (zoom in a browser or an image viewer).
            InputEvent::GesturePinchBegin { event } => {
                use smithay::backend::input::GestureBeginEvent;
                // Three or more fingers zoom the view (as on driftwm); two
                // fingers zoom inside the app under the pointer.
                if self.wm.config().behavior.touchpad_gestures
                    && !self.lock.is_locked()
                    && event.fingers() >= 3
                    && self.canvas_active()
                {
                    self.pinch_zoom = Some(self.camera.zoom());
                    return;
                }
                let pointer = self.pointer.clone();
                pointer.gesture_pinch_begin(
                    self,
                    &smithay::input::pointer::GesturePinchBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => {
                use smithay::backend::input::GesturePinchUpdateEvent;
                if let Some(start) = self.pinch_zoom {
                    self.set_zoom(start * event.scale(), self.pointer_location);
                    return;
                }
                let pointer = self.pointer.clone();
                pointer.gesture_pinch_update(
                    self,
                    &smithay::input::pointer::GesturePinchUpdateEvent {
                        time: event.time_msec(),
                        delta: event.delta(),
                        scale: event.scale(),
                        rotation: event.rotation(),
                    },
                );
            }
            InputEvent::GesturePinchEnd { event } => {
                use smithay::backend::input::GestureEndEvent;
                if let Some(start) = self.pinch_zoom.take() {
                    if event.cancelled() {
                        self.set_zoom(start, self.pointer_location);
                    }
                    return;
                }
                let pointer = self.pointer.clone();
                pointer.gesture_pinch_end(
                    self,
                    &smithay::input::pointer::GesturePinchEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::GestureHoldBegin { event } => {
                use smithay::backend::input::GestureBeginEvent;
                let pointer = self.pointer.clone();
                pointer.gesture_hold_begin(
                    self,
                    &smithay::input::pointer::GestureHoldBeginEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => {
                use smithay::backend::input::GestureEndEvent;
                let pointer = self.pointer.clone();
                pointer.gesture_hold_end(
                    self,
                    &smithay::input::pointer::GestureHoldEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time: event.time_msec(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            _ => {}
        }
    }

    /// Size of the output in logical pixels (the output is unscaled).
    fn output_logical_size(&self) -> smithay::utils::Size<i32, Logical> {
        self.output
            .current_mode()
            .map(|mode| (mode.size.w, mode.size.h).into())
            .unwrap_or_else(|| (1, 1).into())
    }

    /// Keep `location` inside the output; the last pixel row and column are
    /// still on it.
    fn clamp_to_output(&self, location: Point<f64, Logical>) -> Point<f64, Logical> {
        let size = self.output_logical_size();
        Point::from((
            location.x.clamp(0.0, f64::from(size.w.max(1) - 1)),
            location.y.clamp(0.0, f64::from(size.h.max(1) - 1)),
        ))
    }

    /// The session was switched away from or back to (VT switch).
    pub fn on_session_event(&mut self, event: SessionEvent) {
        if matches!(event, SessionEvent::PauseSession) {
            self.release_pressed_keys();
        }
        if let Backend::Drm(drm) = &mut self.backend {
            drm.session_event(&event);
        }
        if matches!(event, SessionEvent::ActivateSession) {
            // Another session drew on the display meanwhile.
            self.force_full_redraw();
        }
    }

    /// Release every key still held, in the keymap state and for the focused
    /// client. Keys held while switching VT (Ctrl and Alt at least) are
    /// released on the other terminal, so their release never reaches us.
    fn release_pressed_keys(&mut self) {
        self.volume_repeat = None;
        let keyboard = self.keyboard.clone();
        let time = self.start.elapsed().as_millis() as u32;
        for key in keyboard.pressed_keys() {
            let serial = SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(self, key, KeyState::Released, serial, time, |_, _, _| {
                FilterResult::Forward
            });
        }
    }

    /// A page flip completed: the next frame may be drawn.
    pub fn on_vblank(&mut self, crtc: smithay::reexports::drm::control::crtc::Handle) {
        if let Backend::Drm(drm) = &mut self.backend {
            drm.vblank(crtc);
        }
    }

    /// The throttle after an undamaged frame ended. A client that committed
    /// meanwhile already asked for a redraw; asking here would redraw an idle
    /// desktop at the refresh rate forever.
    pub fn on_frame_throttle_elapsed(&mut self) {
        if let Backend::Drm(drm) = &mut self.backend {
            drm.throttle_elapsed();
        }
    }

    /// A DRM device changed: a display may have been plugged or unplugged.
    pub fn on_drm_changed(&mut self, device_id: u64) {
        let Backend::Drm(drm) = &mut self.backend else {
            return;
        };
        let Some(spec) = drm.device_changed(device_id) else {
            return;
        };
        self.update_output(spec.mode);
        if let Backend::Drm(drm) = &mut self.backend {
            if let Err(error) = drm.attach_output(&self.output) {
                tracing::error!(%error, "could not drive the new display");
            }
        }
        // The new screen gets the configured mode when it has it.
        self.applied_output = veryon_core::config::OutputConfig::default();
        self.apply_output_config();
        self.sync_layout();
        self.force_full_redraw();
    }

    /// The modes the screen offers. Nested and headless sessions have one:
    /// the size they were given.
    pub fn screen_modes(&self) -> Vec<crate::drm::ScreenMode> {
        if let Backend::Drm(drm) = &self.backend {
            return drm.modes();
        }
        self.output
            .current_mode()
            .map(|mode| crate::drm::ScreenMode {
                width: mode.size.w,
                height: mode.size.h,
                refresh_mhz: mode.refresh,
                preferred: true,
            })
            .into_iter()
            .collect()
    }

    /// Tell clients (`wl_output`) every mode the screen offers and which
    /// one it prefers.
    fn advertise_modes(&mut self) {
        let modes = self.screen_modes();
        let as_mode = |mode: &crate::drm::ScreenMode| Mode {
            size: (mode.width, mode.height).into(),
            refresh: mode.refresh_mhz,
        };
        let current = self.output.current_mode();
        for old in self.output.modes() {
            if Some(old) != current && !modes.iter().any(|mode| as_mode(mode) == old) {
                self.output.delete_mode(old);
            }
        }
        for mode in &modes {
            self.output.add_mode(as_mode(mode));
        }
        self.output_management.mark_dirty();
        match modes.iter().find(|mode| mode.preferred) {
            Some(preferred) => self.output.set_preferred(as_mode(preferred)),
            None => {
                if let Some(current) = current {
                    self.output.set_preferred(current);
                }
            }
        }
    }

    /// The mode the screen runs at.
    pub fn screen_mode(&self) -> Option<crate::drm::ScreenMode> {
        let current = self.output.current_mode()?;
        let preferred = self.output.preferred_mode() == Some(current);
        Some(crate::drm::ScreenMode {
            width: current.size.w,
            height: current.size.h,
            refresh_mhz: current.refresh,
            preferred,
        })
    }

    /// Apply `[output]` when it changed since the last time.
    fn apply_output_config(&mut self) {
        let wanted = self.wm.config().output.clone();
        if wanted == self.applied_output {
            return;
        }
        self.applied_output = wanted.clone();
        let modes = self.screen_modes();
        let sizes: Vec<(i32, i32, i32)> = modes
            .iter()
            .map(|mode| (mode.width, mode.height, mode.refresh_mhz))
            .collect();
        let target = match wanted.wish() {
            Some(wish) => match wish.pick(&sizes) {
                Some(index) => modes[index],
                None => {
                    tracing::warn!(mode = wanted.mode, "the screen does not offer this mode");
                    self.notify_always(
                        if crate::notify::portuguese() {
                            "A tela não tem esse modo"
                        } else {
                            "The screen has no such mode"
                        },
                        Some(&wanted.mode),
                    );
                    return;
                }
            },
            None => match modes.iter().find(|mode| mode.preferred).or(modes.first()) {
                Some(mode) => *mode,
                None => return,
            },
        };
        if let Err(error) = self.set_screen_mode(target) {
            self.notify_always(
                if crate::notify::portuguese() {
                    "Não foi possível mudar o modo da tela"
                } else {
                    "Could not change the screen mode"
                },
                Some(&error),
            );
        }
    }

    /// Drive the screen at `target`; on failure the previous mode comes
    /// back. Only standalone sessions can switch.
    pub fn set_screen_mode(&mut self, target: crate::drm::ScreenMode) -> Result<(), String> {
        let current = self.screen_mode();
        let same = |mode: Option<crate::drm::ScreenMode>| {
            mode.is_some_and(|mode| {
                (mode.width, mode.height, mode.refresh_mhz)
                    == (target.width, target.height, target.refresh_mhz)
            })
        };
        if same(current) {
            return Ok(());
        }
        let Backend::Drm(drm) = &mut self.backend else {
            return Err("only a standalone session can change the screen mode".into());
        };
        let switched = drm
            .switch_mode(target)
            .map_err(|error| error.to_string())
            .and_then(|spec| {
                // The swapchain follows the output's mode: set it first.
                self.output
                    .change_current_state(Some(spec.mode), None, None, None);
                drm.attach_output(&self.output)
                    .map(|()| spec)
                    .map_err(|error| error.to_string())
            });
        match switched {
            Ok(spec) => {
                tracing::info!(
                    width = target.width,
                    height = target.height,
                    refresh_mhz = target.refresh_mhz,
                    "screen mode changed"
                );
                self.update_output(spec.mode);
                self.sync_layout();
                self.force_full_redraw();
                Ok(())
            }
            Err(error) => {
                tracing::error!(%error, "could not change the screen mode, going back");
                if let (Some(previous), Backend::Drm(drm)) = (current, &mut self.backend) {
                    if let Ok(spec) = drm.switch_mode(previous) {
                        self.output
                            .change_current_state(Some(spec.mode), None, None, None);
                        if let Err(error) = drm.attach_output(&self.output) {
                            tracing::error!(%error, "could not go back to the previous mode");
                        }
                        self.update_output(spec.mode);
                    }
                }
                self.sync_layout();
                self.force_full_redraw();
                Err(error)
            }
        }
    }

    fn on_keyboard<B: InputBackend>(&mut self, event: B::KeyboardKeyEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time_msec();
        let key_state = event.state();
        let keyboard = self.keyboard.clone();

        let action = keyboard.input::<KeyAction, _>(
            self,
            event.key_code(),
            key_state,
            serial,
            time,
            |data, modifiers, keysym| {
                // A super tap: super pressed alone and released with nothing
                // typed in between. Any other key disarms it.
                let raw = keysym.modified_sym().raw();
                let is_super = raw == xkb::keysyms::KEY_Super_L || raw == xkb::keysyms::KEY_Super_R;
                if key_state == KeyState::Pressed {
                    data.super_armed =
                        is_super && !modifiers.ctrl && !modifiers.alt && !modifiers.shift;
                } else if is_super && std::mem::take(&mut data.super_armed) {
                    data.super_tapped = true;
                }
                // A super+shift tap: both held, released with nothing else.
                #[cfg(feature = "orb-shell")]
                {
                    let is_shift =
                        raw == xkb::keysyms::KEY_Shift_L || raw == xkb::keysyms::KEY_Shift_R;
                    if key_state == KeyState::Pressed {
                        data.super_shift_armed = (is_super || is_shift)
                            && modifiers.logo
                            && modifiers.shift
                            && !modifiers.ctrl
                            && !modifiers.alt;
                    } else if (is_super || is_shift) && std::mem::take(&mut data.super_shift_armed)
                    {
                        data.super_shift_tapped = true;
                    }
                }
                // Letting go of alt ends alt-tab: its strip goes.
                #[cfg(feature = "orb-shell")]
                if key_state != KeyState::Pressed
                    && !modifiers.alt
                    && data.glass.switcher_mode() == Some(glass::switcher::Mode::Strip)
                {
                    data.glass.close_switcher();
                    data.needs_redraw = true;
                }
                // Only presses trigger bindings; releases are always forwarded
                // so clients see matching key-up events.
                if key_state != KeyState::Pressed {
                    return FilterResult::Forward;
                }
                // Ctrl+Alt+F<n> produces XF86Switch_VT_<n> with the default
                // keymap. It is always the compositor's, never a client's.
                if let Some(vt) = vt_for(keysym.modified_sym()) {
                    return FilterResult::Intercept(KeyAction::SwitchVt(vt));
                }
                // A locked session types into the lock screen only: no
                // binding may close, move or reveal windows behind it.
                if data.lock.is_locked() {
                    return FilterResult::Forward;
                }
                // The Larry sidebar, opened by a click and with a field
                // focused, takes typing; chords with super still reach the
                // bindings, and other keys go nowhere.
                #[cfg(feature = "larry")]
                if data.larry.quer_teclado() && !modifiers.logo {
                    match larry::tecla_de(keysym.modified_sym(), modifiers) {
                        Some(tecla) => return FilterResult::Intercept(KeyAction::Larry(tecla)),
                        None if !modifiers.ctrl && !modifiers.alt => {
                            return FilterResult::Intercept(KeyAction::Consumed)
                        }
                        None => {}
                    }
                }
                // Escape closes a sidebar the user opened on purpose.
                #[cfg(feature = "larry")]
                if keysym.modified_sym().raw() == xkb::keysyms::KEY_Escape
                    && data.larry.presa()
                    && data.larry.esc(Instant::now())
                {
                    data.needs_redraw = true;
                    return FilterResult::Intercept(KeyAction::Consumed);
                }
                // The open wallpaper deck takes the arrows (and h, l), Enter,
                // space and Escape, as hyprquickpaper does.
                if data.wallpaper.picker_open()
                    && !modifiers.logo
                    && !modifiers.ctrl
                    && !modifiers.alt
                {
                    let step = match keysym.modified_sym().raw() {
                        xkb::keysyms::KEY_Left
                        | xkb::keysyms::KEY_Up
                        | xkb::keysyms::KEY_h
                        | xkb::keysyms::KEY_k => Some(-1),
                        xkb::keysyms::KEY_Right
                        | xkb::keysyms::KEY_Down
                        | xkb::keysyms::KEY_l
                        | xkb::keysyms::KEY_j => Some(1),
                        xkb::keysyms::KEY_Escape
                        | xkb::keysyms::KEY_Return
                        | xkb::keysyms::KEY_KP_Enter
                        | xkb::keysyms::KEY_space => Some(0),
                        _ => None,
                    };
                    if let Some(step) = step {
                        return FilterResult::Intercept(KeyAction::Picker(step));
                    }
                }
                // Escape ends editing the desktop widgets.
                #[cfg(feature = "orb-shell")]
                if data.desktop.editing() && keysym.modified_sym().raw() == xkb::keysyms::KEY_Escape
                {
                    return FilterResult::Intercept(KeyAction::DesktopDone);
                }
                // An open sheet (the shortcuts) takes every key but chords
                // with super, ctrl or alt, which still reach the bindings.
                #[cfg(feature = "orb-shell")]
                if data.keys.open && !modifiers.logo && !modifiers.ctrl && !modifiers.alt {
                    return FilterResult::Intercept(
                        match keys::sheet_key(keysym.modified_sym(), modifiers.shift) {
                            Some(key) => KeyAction::Sheet(key),
                            None => KeyAction::Consumed,
                        },
                    );
                }
                #[cfg(feature = "orb-shell")]
                if data.clipboard.open && !modifiers.logo && !modifiers.ctrl && !modifiers.alt {
                    return FilterResult::Intercept(
                        match keys::sheet_key(keysym.modified_sym(), modifiers.shift) {
                            Some(key) => KeyAction::Clipboard(key),
                            None => KeyAction::Consumed,
                        },
                    );
                }
                #[cfg(all(feature = "orb-shell", feature = "rice"))]
                if data.welcome.open && !modifiers.logo && !modifiers.ctrl && !modifiers.alt {
                    return FilterResult::Intercept(
                        match keys::sheet_key(keysym.modified_sym(), modifiers.shift) {
                            Some(key) => KeyAction::Welcome(key),
                            None => KeyAction::Consumed,
                        },
                    );
                }
                // The glass shell's app grid takes typing while it is open;
                // chords with super, ctrl or alt still reach the bindings.
                #[cfg(feature = "orb-shell")]
                if data.glass.launchpad_open()
                    && !modifiers.logo
                    && !modifiers.ctrl
                    && !modifiers.alt
                {
                    let sym = keysym.modified_sym();
                    let key = match sym.raw() {
                        xkb::keysyms::KEY_Escape => Some(glass::LaunchpadKey::Escape),
                        xkb::keysyms::KEY_Return | xkb::keysyms::KEY_KP_Enter => {
                            Some(glass::LaunchpadKey::Enter)
                        }
                        xkb::keysyms::KEY_BackSpace => Some(glass::LaunchpadKey::Backspace),
                        xkb::keysyms::KEY_Left => Some(glass::LaunchpadKey::Left),
                        xkb::keysyms::KEY_Right => Some(glass::LaunchpadKey::Right),
                        xkb::keysyms::KEY_Up => Some(glass::LaunchpadKey::Up),
                        xkb::keysyms::KEY_Down => Some(glass::LaunchpadKey::Down),
                        _ => sym
                            .key_char()
                            .filter(|c| !c.is_control())
                            .map(glass::LaunchpadKey::Char),
                    };
                    if let Some(key) = key {
                        return FilterResult::Intercept(KeyAction::Launchpad(key));
                    }
                }
                // Escape closes an open menu of the glass shell.
                #[cfg(feature = "orb-shell")]
                if keysym.modified_sym().raw() == xkb::keysyms::KEY_Escape && data.glass.escape() {
                    data.needs_redraw = true;
                    return FilterResult::Intercept(KeyAction::Consumed);
                }
                let modifiers = Modifiers {
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    shift: modifiers.shift,
                    logo: modifiers.logo,
                };
                match binding_for(
                    data.wm.config(),
                    modifiers,
                    keysym.raw_latin_sym_or_raw_current_sym(),
                    keysym.modified_sym(),
                ) {
                    Some(action) => FilterResult::Intercept(KeyAction::Action(action)),
                    None => FilterResult::Forward,
                }
            },
        );

        if std::mem::take(&mut self.super_tapped) && !self.lock.is_locked() {
            if let Some(action) = self.wm.config().behavior.super_tap_action() {
                self.apply_action(action);
            }
        }
        #[cfg(feature = "orb-shell")]
        if std::mem::take(&mut self.super_shift_tapped) && !self.lock.is_locked() {
            if let Some(action) = self.wm.config().behavior.super_shift_tap_action() {
                self.apply_action(action);
            }
        }
        // Holding a volume key keeps changing the volume at the keyboard's
        // repeat rate; letting go (or any other key) stops it.
        if key_state == KeyState::Released
            && self
                .volume_repeat
                .is_some_and(|held| held.key == event.key_code())
        {
            self.volume_repeat = None;
        }
        match action {
            Some(KeyAction::Action(action)) => {
                self.volume_repeat = match action {
                    Action::Volume {
                        op: op @ (veryon_core::VolumeOp::Up | veryon_core::VolumeOp::Down),
                    } => {
                        let input = &self.wm.config().input;
                        (input.repeat_rate > 0).then(|| VolumeRepeat {
                            key: event.key_code(),
                            op,
                            next: Instant::now()
                                + Duration::from_millis(u64::from(input.repeat_delay)),
                            every: Duration::from_secs_f64(1.0 / f64::from(input.repeat_rate)),
                        })
                    }
                    _ => None,
                };
                self.apply_action(action);
            }
            Some(KeyAction::SwitchVt(vt)) => {
                if let Backend::Drm(drm) = &mut self.backend {
                    drm.change_vt(vt);
                }
            }
            #[cfg(feature = "orb-shell")]
            Some(KeyAction::Consumed) => {}
            #[cfg(feature = "orb-shell")]
            Some(KeyAction::DesktopDone) => {
                self.desktop.set_editing(false);
                self.needs_redraw = true;
            }
            #[cfg(feature = "orb-shell")]
            Some(KeyAction::Sheet(key)) => {
                self.keys.key(key);
                self.needs_redraw = true;
            }
            #[cfg(feature = "orb-shell")]
            Some(KeyAction::Clipboard(key)) => {
                if let Some(text) = self.clipboard.key(key) {
                    self.copy_text(text);
                }
                self.needs_redraw = true;
            }
            #[cfg(all(feature = "orb-shell", feature = "rice"))]
            Some(KeyAction::Welcome(key)) => {
                if let Some(output) = self.welcome.key(key) {
                    self.welcome_output(output);
                }
                self.needs_redraw = true;
            }
            #[cfg(feature = "orb-shell")]
            Some(KeyAction::Launchpad(key)) => {
                let output = self.glass.launchpad_key(key);
                self.glass_output(output);
                self.needs_redraw = true;
            }
            #[cfg(feature = "larry")]
            Some(KeyAction::Larry(tecla)) => {
                if tecla == larry::Tecla::Colar(String::new()) {
                    self.larry_colar();
                } else {
                    self.larry.tecla(tecla, Instant::now());
                }
                self.needs_redraw = true;
            }
            Some(KeyAction::Picker(0)) => {
                self.picker_wanted = false;
                self.needs_redraw = true;
            }
            Some(KeyAction::Picker(step)) => {
                // Walking the deck shows each picture; the one it stops on
                // is written to the config when the deck closes (a write per
                // key would reload the whole config each time).
                if let Some(path) = self.wallpaper.step(step) {
                    self.show_wallpaper(path.clone());
                    self.picker_pending = Some(path);
                }
                self.needs_redraw = true;
            }
            None => {}
        }
    }

    /// Relative pointer motion (mice, touchpads): raw motion for clients that
    /// asked for it, then the pointer moves unless the focused surface
    /// locked it, or stays inside the surface that confined it.
    fn on_relative_motion(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        utime: u64,
        time: u32,
    ) {
        use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraint};

        let pointer = self.pointer.clone();
        let (focus, _) = self.pointer_target(self.pointer_location);
        let mut locked = false;
        let mut confined = None;
        if let Some((surface, origin)) = &focus {
            with_pointer_constraint(surface, &pointer, |constraint| match constraint {
                Some(constraint) if constraint.is_active() => match &*constraint {
                    PointerConstraint::Locked(_) => locked = true,
                    PointerConstraint::Confined(confine) => {
                        confined = Some((surface.clone(), *origin, confine.region().cloned()));
                    }
                },
                _ => {}
            });
        }
        pointer.relative_motion(
            self,
            focus.clone(),
            &smithay::input::pointer::RelativeMotionEvent {
                delta,
                delta_unaccel,
                utime,
            },
        );
        if locked {
            // The game reads raw motion; the pointer itself stays put.
            pointer.frame(self);
            return;
        }

        let location = self.clamp_to_output(self.pointer_location + delta);
        if let Some((surface, origin, region)) = confined {
            // Stay on the confining surface (and inside its region, if any).
            let (target, target_location) = self.pointer_target(location);
            let inside = target.as_ref().is_some_and(|(under, _)| *under == surface)
                && region.as_ref().is_none_or(|region| {
                    region.contains((target_location - origin).to_i32_round())
                });
            if !inside {
                pointer.frame(self);
                return;
            }
        }
        self.on_pointer_moved(location, time);
        self.activate_pointer_constraint();
    }

    /// Activate the constraint of the surface under the pointer, if it has
    /// one and the pointer is inside its region.
    fn activate_pointer_constraint(&mut self) {
        use smithay::wayland::pointer_constraints::with_pointer_constraint;

        let (focus, location) = self.pointer_target(self.pointer_location);
        let Some((surface, origin)) = focus else {
            return;
        };
        let pointer = self.pointer.clone();
        with_pointer_constraint(&surface, &pointer, |constraint| match constraint {
            Some(constraint) if !constraint.is_active() => {
                let point = (location - origin).to_i32_round();
                if constraint
                    .region()
                    .is_none_or(|region| region.contains(point))
                {
                    constraint.activate();
                }
            }
            _ => {}
        });
    }

    /// The pointer moved to `location` (output coordinates).
    fn on_pointer_moved(&mut self, location: Point<f64, Logical>, time: u32) {
        self.pointer_location = location;
        if self.backend.draws_cursor() {
            // The cursor is part of the frame; on a cursor plane this only
            // moves the plane.
            self.needs_redraw = true;
        }

        if let Some(from) = self.pan_from {
            self.pan_from = Some(location);
            self.pan_view(location - from);
            return;
        }
        if let Some(drag) = self.orbit_drag {
            let offset = (
                drag.start.0 + (location.x - drag.from.x).round() as i32,
                drag.start.1 + (location.y - drag.from.y).round() as i32,
            );
            if self.wm.orbit_drag(drag.window, offset) {
                self.sync_layout();
                self.needs_redraw = true;
            }
            return;
        }
        if let Some(grab) = self.grab {
            let canvas = self.to_canvas(location);
            if grab.kind.update(&mut self.wm, canvas) {
                self.sync_layout();
                self.needs_redraw = true;
            }
            // The grabbed client does not see pointer motion during the grab.
            return;
        }
        self.last_motion = Instant::now();
        if self.cursor_hidden {
            self.set_cursor_hidden(false);
        }
        if !self.notifications.is_empty() {
            let origin = self.notification_origin();
            if self
                .notifications
                .pointer_moved(location, origin, &self.palette, self.last_motion)
            {
                self.needs_redraw = true;
            }
        }
        #[cfg(feature = "larry")]
        if !self.lock.is_locked() && self.larry.pointer_moved(location, self.last_motion) {
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        if self.clipboard.open {
            self.clipboard.pointer_moved(location);
            self.needs_redraw = true;
        }
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        if self.welcome.open {
            self.welcome.pointer_moved(location);
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        if self.desktop.holding() && self.desktop.pointer_moved(location) {
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        if !self.lock.is_locked() && self.glass.pointer_moved(location, self.last_motion) {
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        {
            let fluent = self.glass.fluent();
            let hover = self
                .titlebar_at(self.to_canvas(location))
                .and_then(|(id, x, y, w)| {
                    glass::titlebar::hovered(x, y, w, fluent).map(|button| (id, button))
                });
            if hover != self.title_hover {
                self.title_hover = hover;
                self.needs_redraw = true;
            }
        }
        #[cfg(feature = "orb-shell")]
        if !self.lock.is_locked()
            && self
                .orb
                .pointer_moved(location, self.last_motion, &mut self.menu)
        {
            self.needs_redraw = true;
        }
        if !self.lock.is_locked() && self.menu.pointer_moved(location, self.last_motion) {
            self.needs_redraw = true;
        }
        if !self.lock.is_locked() && self.wallpaper.pointer_moved(location) {
            self.needs_redraw = true;
        }
        if !self.lock.is_locked() {
            #[cfg(feature = "overview")]
            self.check_hot_corner(location);
            if self.wm.config().behavior.focus_follows_mouse {
                self.focus_under_pointer();
            }
        }

        // Where a new window opens: the tree splits the window under the
        // pointer, the infinite canvas centres it there.
        let canvas = self.to_canvas(location);
        self.wm.set_pointer_hint(Some(VPoint::new(
            canvas.x.round() as i32,
            canvas.y.round() as i32,
        )));
        let (target, location) = self.pointer_target(location);
        let serial = SERIAL_COUNTER.next_serial();
        // The handle is cloned so the immutable borrow of the field does not
        // collide with the `&mut self` the protocol callbacks require.
        let pointer = self.pointer.clone();
        pointer.motion(
            self,
            target,
            &MotionEvent {
                location,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    fn on_pointer_button<B: InputBackend>(&mut self, event: &B::PointerButtonEvent) {
        self.pointer_button(event.button_code(), event.state(), event.time_msec());
    }

    /// A pointer button changed: the body of [`Self::on_pointer_button`],
    /// free of the input backend so the debug input hook can drive it too.
    fn pointer_button(&mut self, button: u32, state: ButtonState, time: u32) {
        // super+click (a drag, a resize) is not a super tap.
        self.super_armed = false;
        #[cfg(feature = "orb-shell")]
        {
            self.super_shift_armed = false;
        }
        if self.lock.is_locked() {
            let serial = SERIAL_COUNTER.next_serial();
            let pointer = self.pointer.clone();
            pointer.button(
                self,
                &ButtonEvent {
                    serial,
                    time,
                    button,
                    state,
                },
            );
            pointer.frame(self);
            return;
        }
        // Editing the desktop widgets takes every button: the left one
        // moves, resizes, restyles, removes and adds cards.
        #[cfg(feature = "orb-shell")]
        if self.desktop.editing() {
            if state == ButtonState::Released && self.desktop_button == Some(button) {
                self.desktop_button = None;
                if let Some(output) = self.desktop.release(self.pointer_location) {
                    self.desktop_output(output);
                }
            } else if state == ButtonState::Pressed && button == BTN_LEFT {
                self.desktop_button = Some(button);
                if let Some(output) = self.desktop.edit_press(self.pointer_location) {
                    self.desktop_output(output);
                }
            }
            self.needs_redraw = true;
            return;
        }
        // An open sheet takes every press (one outside closes it) and the
        // release of that button.
        #[cfg(feature = "orb-shell")]
        {
            if state == ButtonState::Released && self.sheet_button == Some(button) {
                self.sheet_button = None;
                return;
            }
            if state == ButtonState::Pressed && self.keys.press(self.pointer_location) {
                self.sheet_button = Some(button);
                self.needs_redraw = true;
                return;
            }
            #[cfg(feature = "rice")]
            if state == ButtonState::Pressed {
                if let Some(picked) = self.welcome.press(self.pointer_location) {
                    if let Some(output) = picked {
                        self.welcome_output(output);
                    }
                    self.sheet_button = Some(button);
                    self.needs_redraw = true;
                    return;
                }
            }
            if state == ButtonState::Pressed {
                if let Some(picked) = self.clipboard.press(self.pointer_location) {
                    if let Some(text) = picked {
                        self.copy_text(text);
                    }
                    self.sheet_button = Some(button);
                    self.needs_redraw = true;
                    return;
                }
            }
        }
        // The Larry sidebar sits on the right edge: a press there is its own,
        // and a press outside a sidebar the user pinned open only closes
        // it. Either way the release of that button is the sidebar's too.
        #[cfg(feature = "larry")]
        {
            if state == ButtonState::Released && self.larry_button == Some(button) {
                self.larry_button = None;
                self.larry.release(self.pointer_location, Instant::now());
                self.needs_redraw = true;
                return;
            }
            // The left button holds the pet cow: drag her, throw her.
            if state == ButtonState::Pressed
                && button == BTN_LEFT
                && self.grab.is_none()
                && self.pan_from.is_none()
                && !self.lock.is_locked()
                && self.larry.press_pet(self.pointer_location, Instant::now())
            {
                self.larry_button = Some(button);
                self.needs_redraw = true;
                return;
            }
            if state == ButtonState::Pressed && self.grab.is_none() && self.pan_from.is_none() {
                let toque = self.larry.press(self.pointer_location, Instant::now());
                self.needs_redraw = true;
                if toque != larry::Toque::Fora {
                    self.larry_button = Some(button);
                    return;
                }
            }
        }
        // A press on a notification belongs to it (× closes it), and so does
        // the release of that button; windows below never see either.
        // The menu and the wallpaper picker first: they sit above
        // everything else.
        if state == ButtonState::Released && self.wallpaper_button == Some(button) {
            self.wallpaper_button = None;
            if let Some(path) = self.wallpaper.release(self.pointer_location) {
                // A click wins over where the arrows stopped.
                self.picker_pending = None;
                self.show_wallpaper(path.clone());
                self.save_wallpaper(&path);
            }
            self.needs_redraw = true;
            return;
        }
        if state == ButtonState::Pressed
            && self.grab.is_none()
            && self.pan_from.is_none()
            && !self.lock.is_locked()
            && self.wallpaper.press(self.pointer_location)
        {
            self.wallpaper_button = Some(button);
            self.needs_redraw = true;
            return;
        }
        // A press anywhere else puts the picker away.
        if state == ButtonState::Pressed && self.picker_wanted {
            self.picker_wanted = false;
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        if state == ButtonState::Released
            && self.menu_button == Some(button)
            && self.glass.holding()
        {
            self.menu_button = None;
            let output = self.glass.release(self.pointer_location, Instant::now());
            self.glass_output(output);
            self.needs_redraw = true;
            return;
        }
        #[cfg(feature = "orb-shell")]
        if state == ButtonState::Released && self.menu_button == Some(button) && self.orb.holding()
        {
            self.menu_button = None;
            match self.orb.release(self.pointer_location, Instant::now()) {
                Some(orb::OrbOutput::Power(action)) => self.run_menu_action(action),
                Some(orb::OrbOutput::Action(action)) => self.apply_action(action),
                Some(orb::OrbOutput::Launch(entry)) => {
                    if let Err(error) = crate::apps::start(&entry) {
                        tracing::warn!(%error, app = %entry.app_id, "could not start the application");
                        self.notify(&error, None);
                    }
                }
                None => {}
            }
            self.needs_redraw = true;
            return;
        }
        if state == ButtonState::Released && self.menu_button == Some(button) {
            self.menu_button = None;
            if let Some(action) = self.menu.release(self.pointer_location, Instant::now()) {
                self.run_menu_action(action);
            }
            self.needs_redraw = true;
            return;
        }
        if state == ButtonState::Pressed
            && self.grab.is_none()
            && self.pan_from.is_none()
            && !self.lock.is_locked()
        {
            #[cfg(feature = "orb-shell")]
            if self.glass.press(self.pointer_location, button == BTN_RIGHT) {
                self.menu_button = Some(button);
                self.needs_redraw = true;
                return;
            }
            #[cfg(feature = "orb-shell")]
            if self.orb.press(self.pointer_location, Instant::now()) == orb::OrbPress::Taken {
                self.menu_button = Some(button);
                self.needs_redraw = true;
                return;
            }
            let pressed = self.menu.press(self.pointer_location, Instant::now());
            self.needs_redraw = true;
            if pressed == menu::Press::Taken {
                self.menu_button = Some(button);
                return;
            }
        }
        if state == ButtonState::Released && self.notification_button == Some(button) {
            self.notification_button = None;
            return;
        }
        if state == ButtonState::Pressed && self.grab.is_none() && self.pan_from.is_none() {
            let origin = self.notification_origin();
            if self
                .notifications
                .press(self.pointer_location, origin, Instant::now())
                .is_some()
            {
                self.notification_button = Some(button);
                self.needs_redraw = true;
                return;
            }
        }
        // Only the button that started a grab ends it. A `super` grab began with
        // a press the client never saw, so its release is swallowed too; other
        // buttons pressed meanwhile were sent, and swallowing their release
        // would leave them stuck in that client. A grab the client asked for
        // began with a press it did see, so it gets the release.
        if state == ButtonState::Released {
            if let Some(grab) = self.grab.filter(|grab| grab.button == button) {
                self.grab = None;
                if !grab.from_client {
                    return;
                }
            }
        }
        // The dynamic canvas takes clicks on its small windows and on the
        // empty space between them; panels above the windows come first.
        if (state == ButtonState::Released
            || self
                .layer_surface_under(self.pointer_location, self.layers_above_windows())
                .is_none())
            && self.orbit_button(button, state)
        {
            return;
        }
        // A click on a panel, OSD or notification above the windows belongs
        // to that layer surface; it must not focus, raise or drag the window
        // underneath. A launcher or panel that accepts the keyboard on demand
        // takes it with the click.
        #[cfg(feature = "orb-shell")]
        if state == ButtonState::Pressed
            && button == BTN_LEFT
            && self.grab.is_none()
            && self.layer_under(self.pointer_location).is_none()
        {
            if let Some((id, x, y, w)) = self.titlebar_at(self.canvas_pointer()) {
                self.titlebar_press(id, x, y, w, button);
                return;
            }
        }
        // A desktop widget under the pointer, where no window covers it:
        // it is dragged around, or its buttons pressed.
        #[cfg(feature = "orb-shell")]
        if state == ButtonState::Released && self.desktop_button == Some(button) {
            self.desktop_button = None;
            if let Some(output) = self.desktop.release(self.pointer_location) {
                self.desktop_output(output);
            }
            self.needs_redraw = true;
            return;
        }
        #[cfg(feature = "orb-shell")]
        if state == ButtonState::Pressed
            && button == BTN_LEFT
            && self.grab.is_none()
            && self.space.element_under(self.canvas_pointer()).is_none()
            && self
                .layer_surface_under(self.pointer_location, self.layers_above_windows())
                .is_none()
            && self.desktop.press(self.pointer_location)
        {
            self.desktop_button = Some(button);
            self.needs_redraw = true;
            return;
        }
        // Dragging the empty background with the left button moves the
        // camera (driftwm's canvas pan); wallpapers do not count as content.
        if button == BTN_LEFT {
            if state == ButtonState::Released && self.pan_from.take().is_some() {
                return;
            }
            if state == ButtonState::Pressed && self.on_empty_canvas() {
                self.pan_from = Some(self.pointer_location);
                return;
            }
        }
        let clicked_layer = if state == ButtonState::Pressed {
            self.layer_under(self.pointer_location)
        } else {
            None
        };
        if let Some(layer) = &clicked_layer {
            if layer.can_receive_keyboard_focus() {
                self.layer_focus = Some(layer.wl_surface().clone());
                self.sync_keyboard_focus();
            }
        }
        if state == ButtonState::Pressed && clicked_layer.is_none() {
            if let Some(grab) = self.begin_super_grab(button) {
                self.grab = Some(grab);
                return;
            }
            let window = self
                .space
                .element_under(self.canvas_pointer())
                .map(|(window, _)| window.clone());
            if let Some(window) = window {
                if let Some(id) = self.window_id(&window) {
                    // Clicking a window takes the keyboard back from a layer
                    // surface focused on demand, even if the window already
                    // had focus in the model.
                    let from_layer = self.layer_focus.take().is_some();
                    if self.wm.focus_window(id) || from_layer {
                        self.sync_focus();
                    }
                    if self.wm.snapshot().is_floating(id) {
                        self.space.raise_element(&window, false);
                    }
                    self.needs_redraw = true;
                }
            }
        }

        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.pointer.clone();
        pointer.button(
            self,
            &ButtonEvent {
                serial,
                time,
                button,
                state,
            },
        );
        pointer.frame(self);
    }

    /// Start moving (`super` + left button) or resizing (`super` + right
    /// button, or `super` + `shift` + left button for touchpads, where a
    /// right-button drag is awkward) the window under the pointer. Floating
    /// windows move and resize freely; a tiled window is resized against its
    /// neighbours. Other presses are forwarded to the client as usual.
    fn begin_super_grab(&mut self, button: u32) -> Option<PointerGrab> {
        let modifiers = self.keyboard.modifier_state();
        if !modifiers.logo {
            return None;
        }
        let resize = match button {
            BTN_LEFT => modifiers.shift,
            BTN_RIGHT => true,
            _ => return None,
        };
        let pointer = self.canvas_pointer();
        let (window, _) = self.space.element_under(pointer)?;
        let window = window.clone();
        let id = self.window_id(&window)?;
        let edges = resize.then(|| {
            let rect = self
                .wm
                .snapshot()
                .placement_of(id)
                .map(|placement| placement.rect);
            let pointer = VPoint::new(pointer.x.round() as i32, pointer.y.round() as i32);
            rect.map(|rect| ResizeEdges::nearest(rect, pointer))
                .unwrap_or_default()
        });
        if let Some(edges) = edges.filter(|_| self.wm.can_resize_tiled(id)) {
            let edges = self.wm.tiled_resize_edges(id, edges);
            if self.wm.focus_window(id) {
                self.sync_focus();
            }
            self.needs_redraw = true;
            return Some(PointerGrab {
                kind: GrabKind::TiledResize { window: id, edges },
                button,
                from_client: false,
            });
        }
        self.start_grab(id, edges, button, false)
    }

    /// Grab floating window `id` for a move (`edges` is `None`) or a resize
    /// along `edges`, focusing and raising it.
    fn start_grab(
        &mut self,
        id: WindowId,
        edges: Option<ResizeEdges>,
        button: u32,
        from_client: bool,
    ) -> Option<PointerGrab> {
        let snapshot = self.wm.snapshot();
        if !snapshot.is_floating(id) || snapshot.is_fullscreen(id) {
            return None;
        }
        let start = snapshot.placement_of(id)?.rect;
        let kind = match edges {
            None => GrabKind::Move {
                window: id,
                offset: self.canvas_pointer() - Point::from((start.x as f64, start.y as f64)),
            },
            Some(edges) if edges.is_empty() => return None,
            Some(edges) => GrabKind::Resize {
                window: id,
                edges,
                start,
                origin: self.canvas_pointer(),
                min: self.wm.min_floating_size(id),
            },
        };
        let from_layer = self.layer_focus.take().is_some();
        if self.wm.focus_window(id) || from_layer {
            self.sync_focus();
        }
        if let Some(window) = self.windows.get(&id).cloned() {
            self.space.raise_element(&window, false);
        }
        self.needs_redraw = true;
        Some(PointerGrab {
            kind,
            button,
            from_client,
        })
    }

    /// Start the move or resize a client asked for from its own title bar or
    /// border. Only honoured while the press with that serial is still held,
    /// and only for floating windows: tiled ones belong to the layout.
    fn client_grab(
        &mut self,
        surface: &ToplevelSurface,
        serial: Serial,
        edges: Option<ResizeEdges>,
    ) {
        if self.grab.is_some() || !self.pointer.has_grab(serial) {
            return;
        }
        let Some(button) = self.pointer.grab_start_data().map(|start| start.button) else {
            return;
        };
        let Some(id) = self.toplevel_id(surface) else {
            return;
        };
        // A tiled window dragged by its own border resizes against its
        // neighbours, like `super` + right drag.
        if let Some(edges) = edges.filter(|edges| !edges.is_empty()) {
            if self.wm.can_resize_tiled(id) {
                self.grab = Some(PointerGrab {
                    kind: GrabKind::TiledResize { window: id, edges },
                    button,
                    from_client: true,
                });
                return;
            }
        }
        self.grab = self.start_grab(id, edges, button, true);
    }

    /// Enter or leave fullscreen because the client asked (F11, a video
    /// player's fullscreen button). The client always gets a configure, so
    /// it learns the answer even when nothing changed.
    fn client_fullscreen(&mut self, surface: &ToplevelSurface, fullscreen: bool) {
        let changed = self
            .toplevel_id(surface)
            .is_some_and(|id| self.wm.set_fullscreen(id, fullscreen));
        if changed {
            self.sync_layout();
            self.sync_focus();
            self.needs_redraw = true;
        } else if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    /// `focus_follows_mouse`: focus the window under the pointer when it is
    /// entirely on screen. A partly visible window would scroll the layout
    /// under the pointer and bounce focus between neighbours, so it still
    /// takes a click. Bars and overlays above the windows block it.
    fn focus_under_pointer(&mut self) {
        let location = self.pointer_location;
        if self
            .layer_surface_under(location, &[Layer::Overlay, Layer::Top])
            .is_some()
        {
            return;
        }
        let Some(id) = self
            .space
            .element_under(self.to_canvas(location))
            .and_then(|(window, _)| self.window_id(window))
        else {
            return;
        };
        let snapshot = self.wm.snapshot();
        let fully_visible = snapshot.placement_of(id).is_some_and(|placement| {
            placement.rect.intersection(snapshot.viewport) == Some(placement.rect)
        });
        if snapshot.focused != Some(id) && fully_visible && self.wm.focus_window(id) {
            // Like a click, entering a window takes the keyboard back from
            // a panel the user clicked into.
            self.layer_focus = None;
            self.sync_focus();
            self.needs_redraw = true;
        }
    }

    /// Maximize or restore because the client asked (title bar button or
    /// double click). Like fullscreen, the client always hears back.
    fn client_maximize(&mut self, surface: &ToplevelSurface, maximized: bool) {
        let changed = self
            .toplevel_id(surface)
            .is_some_and(|id| self.wm.set_maximized(id, maximized));
        if changed {
            self.sync_layout();
            self.sync_focus();
            self.needs_redraw = true;
        } else if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    /// Run a hot-corner action when the pointer reaches a corner. The corner
    /// fires once and re-arms only after the pointer has moved away from it.
    #[cfg(feature = "overview")]
    fn check_hot_corner(&mut self, location: Point<f64, Logical>) {
        if self.wm.config().hot_corners.is_empty() {
            return;
        }
        let Some(output) = self.space.output_geometry(&self.output) else {
            return;
        };
        let output = Rect::new(output.loc.x, output.loc.y, output.size.w, output.size.h);
        if let Some(armed) = self.hot_corner {
            if Corner::at(output, location.x, location.y, REARM_DISTANCE) != Some(armed) {
                self.hot_corner = None;
            }
            return;
        }
        let Some(corner) = Corner::at(output, location.x, location.y, CORNER_SIZE) else {
            return;
        };
        self.hot_corner = Some(corner);
        if let Some(action) = self.wm.config().hot_corners.action(corner).cloned() {
            self.apply_action(action);
        }
    }

    /// Show or hide the pointer (`cursor_hide_after`). The nested backend
    /// hides the host cursor over its window; a standalone session simply
    /// stops drawing it.
    fn set_cursor_hidden(&mut self, hidden: bool) {
        self.cursor_hidden = hidden;
        match &self.backend {
            #[cfg(feature = "nested")]
            Backend::Winit(backend) => backend.window().set_cursor_visible(!hidden),
            Backend::Drm(_) => self.needs_redraw = true,
            #[cfg(feature = "headless")]
            Backend::Headless => {}
        }
    }

    /// Time left before the pointer hides, while hiding is enabled and the
    /// pointer is shown.
    fn cursor_hide_in(&self) -> Option<Duration> {
        let after = self.wm.config().behavior.cursor_hide_after;
        if after == 0 || self.cursor_hidden {
            return None;
        }
        Some(Duration::from_secs(u64::from(after)).saturating_sub(self.last_motion.elapsed()))
    }

    /// Wheel bindings (`super+ctrl+wheel_down = "workspace next"`): one action per
    /// wheel notch, or per 60 px of touchpad scrolling. Returns whether a
    /// binding took the event, so it is not also sent to the client.
    fn wheel_binding(&mut self, axis: Axis, v120: Option<f64>, amount: Option<f64>) -> bool {
        let state = self.keyboard.modifier_state();
        let modifiers = Modifiers {
            ctrl: state.ctrl,
            alt: state.alt,
            shift: state.shift,
            logo: state.logo,
        };
        let (negative, positive, slot) = match axis {
            Axis::Vertical => ("wheel_up", "wheel_down", 0),
            Axis::Horizontal => ("wheel_left", "wheel_right", 1),
        };
        let config = self.wm.config();
        if config.lookup(modifiers, negative).is_none()
            && config.lookup(modifiers, positive).is_none()
        {
            return false;
        }
        let steps = wheel_steps(&mut self.wheel_travel[slot], v120, amount);
        let key = if steps < 0 { negative } else { positive };
        if let Some(action) = config.lookup(modifiers, key).cloned() {
            for _ in 0..steps.unsigned_abs().min(8) {
                self.apply_action(action.clone());
            }
        }
        true
    }

    fn toplevel_id(&self, surface: &ToplevelSurface) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, window)| window.toplevel() == Some(surface))
            .map(|(id, _)| *id)
    }

    fn on_pointer_axis<B: InputBackend>(&mut self, event: &B::PointerAxisEvent) {
        // super+wheel (zoom) is not a super tap.
        self.super_armed = false;
        #[cfg(feature = "orb-shell")]
        {
            self.super_shift_armed = false;
        }
        if !self.lock.is_locked() {
            let notches = event
                .amount_v120(Axis::Vertical)
                .or(event.amount_v120(Axis::Horizontal))
                .map_or(0.0, |v120| v120 / 120.0);
            let pixels = event
                .amount(Axis::Vertical)
                .filter(|amount| *amount != 0.0)
                .or(event.amount(Axis::Horizontal))
                .unwrap_or(0.0);
            // An open sheet scrolls and takes the wheel.
            #[cfg(feature = "orb-shell")]
            if self.keys.open {
                let dy = if notches != 0.0 {
                    notches * 32.0
                } else {
                    pixels
                };
                self.keys.wheel(dy);
                self.needs_redraw = true;
                return;
            }
            #[cfg(all(feature = "orb-shell", feature = "rice"))]
            if self.welcome.open {
                return;
            }
            #[cfg(feature = "orb-shell")]
            if self.clipboard.open {
                let dy = if notches != 0.0 { notches } else { pixels };
                if dy != 0.0 {
                    self.clipboard.wheel(dy > 0.0);
                    self.needs_redraw = true;
                }
                return;
            }
            #[cfg(feature = "larry")]
            {
                let dy = if pixels != 0.0 {
                    pixels
                } else {
                    notches * 48.0
                };
                if self.larry.scroll(self.pointer_location, dy) {
                    self.needs_redraw = true;
                    return;
                }
            }
            if self
                .wallpaper
                .scroll(self.pointer_location, notches, pixels)
            {
                self.needs_redraw = true;
                return;
            }
            #[cfg(feature = "orb-shell")]
            if self.glass.scroll(notches) {
                self.needs_redraw = true;
                return;
            }
            #[cfg(feature = "orb-shell")]
            if self.orb.scroll(self.pointer_location, notches, pixels) {
                self.needs_redraw = true;
                return;
            }
        }
        // The wheel over a small window of the dynamic canvas makes it bigger
        // (up) or smaller (down); the others make room.
        if !self.lock.is_locked() {
            let stack = self.orbit_stack();
            if let Some((id, true)) = self.orbit_under(&stack, self.pointer_location) {
                let notches = event
                    .amount_v120(Axis::Vertical)
                    .map(|v120| v120 / 120.0)
                    .or_else(|| event.amount(Axis::Vertical).map(|v| v / AXIS_STEP_PIXELS))
                    .unwrap_or(0.0);
                if notches != 0.0 && self.wm.orbit_grow(id, 1.1_f64.powf(-notches)) {
                    self.sync_layout();
                    self.needs_redraw = true;
                }
                return;
            }
        }
        let mut taken = false;
        if !self.lock.is_locked() {
            for axis in [Axis::Horizontal, Axis::Vertical] {
                taken |= self.wheel_binding(axis, event.amount_v120(axis), event.amount(axis));
            }
        }
        if taken {
            return;
        }
        if !self.lock.is_locked() && self.on_empty_canvas() {
            use smithay::backend::input::AxisSource;
            match event.source() {
                // A mouse wheel over the background zooms at the pointer.
                AxisSource::Wheel | AxisSource::WheelTilt => {
                    let notches = event
                        .amount_v120(Axis::Vertical)
                        .map(|v120| v120 / 120.0)
                        .or_else(|| event.amount(Axis::Vertical).map(|v| v / AXIS_STEP_PIXELS))
                        .unwrap_or(0.0);
                    if notches != 0.0 {
                        self.set_zoom(
                            self.camera.zoom() * ZOOM_STEP.powf(-notches),
                            self.pointer_location,
                        );
                    }
                }
                // Two fingers on a touchpad over the background pan.
                _ => {
                    let dx = event.amount(Axis::Horizontal).unwrap_or(0.0);
                    let dy = event.amount(Axis::Vertical).unwrap_or(0.0);
                    self.pan_view(Point::from((-dx, -dy)));
                }
            }
            return;
        }
        let mut frame = AxisFrame::new(event.time_msec()).source(event.source());
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let (v120, value) = axis_values(event.amount_v120(axis), event.amount(axis));
            if let Some(v120) = v120 {
                frame = frame.v120(axis, v120);
            }
            if let Some(value) = value {
                frame = frame.value(axis, value);
            }
        }
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// Open the app launcher, or close it if it is still open.
    fn toggle_launcher(&mut self) {
        // The glass shell: its app grid, unless a launcher is set.
        #[cfg(feature = "orb-shell")]
        if self.wm.config().behavior.launcher.trim().is_empty() && self.glass.enabled() {
            self.glass.toggle_launchpad();
            self.needs_redraw = true;
            return;
        }
        // The full edition: the sphere's own launcher, unless one is set.
        #[cfg(feature = "orb-shell")]
        if self.wm.config().behavior.launcher.trim().is_empty() && self.orb.enabled() {
            self.orb.toggle_launcher(Instant::now());
            self.needs_redraw = true;
            return;
        }
        if let Some(mut child) = self.launcher.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
        let configured = self.wm.config().behavior.launcher.trim().to_string();
        let mut command = if !configured.is_empty() {
            // `exec` so the launcher itself is the child a second tap closes.
            let mut command = child_command("sh");
            command.arg("-c").arg(format!("exec {configured}"));
            command
        } else if let Some(command) = default_launcher(&self.palette) {
            command
        } else {
            tracing::warn!(
                "no app launcher found: install fuzzel (or wofi, rofi, bemenu), \
                 or set behavior.launcher"
            );
            self.notify(
                Message::NoLauncher.text(),
                Some(Message::NoLauncherHelp.text()),
            );
            return;
        };
        match command.spawn() {
            Ok(child) => self.launcher = Some(child),
            Err(error) => tracing::error!(%error, "could not start the app launcher"),
        }
    }

    /// The window whose title bar is at `point` (canvas coordinates), with
    /// the point measured from the bar's top-left corner. A window in front
    /// covers the bars behind it.
    #[cfg(feature = "orb-shell")]
    fn titlebar_at(&self, point: Point<f64, Logical>) -> Option<(WindowId, f64, f64, f64)> {
        let bar = self.titlebar_height();
        if bar == 0 {
            return None;
        }
        // This runs on every pointer motion: no layout snapshot, and the
        // window's id is looked up only for a window under the pointer.
        let stacked: Vec<&Window> = self.space.elements().collect();
        for window in stacked.into_iter().rev() {
            let Some(location) = self.space.element_location(window) else {
                continue;
            };
            let size = window.geometry().size;
            let x = point.x - f64::from(location.x);
            let y = point.y - f64::from(location.y - bar);
            if x < 0.0 || x >= f64::from(size.w) || y < 0.0 || y >= f64::from(bar + size.h) {
                continue;
            }
            let Some(id) = self.window_id(window) else {
                continue;
            };
            let on_bar = y < f64::from(bar);
            // A full-screen window has no bar; it covers what lies behind.
            if self.wm.is_window_fullscreen(id) {
                if on_bar {
                    continue;
                }
                return None;
            }
            // The window itself covers the bars behind it.
            return on_bar.then_some((id, x, y, f64::from(size.w)));
        }
        None
    }

    /// A click on a window's title bar: its buttons, a double click to
    /// maximize, or a drag to move a floating window.
    #[cfg(feature = "orb-shell")]
    fn titlebar_press(&mut self, id: WindowId, x: f64, y: f64, width: f64, button: u32) {
        use glass::titlebar::Button;
        let now = Instant::now();
        self.needs_redraw = true;
        match glass::titlebar::button_at(x, y, width, self.glass.fluent()) {
            Some(Button::Close) => {
                if let Some(toplevel) = self.windows.get(&id).and_then(Window::toplevel) {
                    toplevel.send_close();
                }
            }
            Some(Button::Minimize) => {
                if self.wm.minimize_window(id) {
                    self.title_hover = None;
                    self.sync_layout();
                    self.sync_focus();
                }
            }
            Some(Button::Maximize) => {
                if self.wm.focus_window(id) {
                    self.sync_focus();
                }
                self.apply_action(Action::ToggleMaximize);
            }
            None => {
                let double = self.title_click.is_some_and(|(window, at)| {
                    window == id && now.duration_since(at) < Duration::from_millis(400)
                });
                if double {
                    self.title_click = None;
                    if self.wm.focus_window(id) {
                        self.sync_focus();
                    }
                    self.apply_action(Action::ToggleMaximize);
                    return;
                }
                self.title_click = Some((id, now));
                if let Some(grab) = self.start_grab(id, None, button, false) {
                    self.grab = Some(grab);
                    return;
                }
                // A tiled window: the click only focuses and raises it.
                let from_layer = self.layer_focus.take().is_some();
                if self.wm.focus_window(id) || from_layer {
                    self.sync_layout();
                    self.sync_focus();
                }
                if let Some(window) = self.windows.get(&id).cloned() {
                    self.space.raise_element(&window, false);
                }
            }
        }
    }

    /// Dispatch an action and carry out its effects.
    pub fn apply_action(&mut self, action: Action) {
        let layout_before = self.wm.active_layout_mode();
        let profile_before = self.wm.active_profile().map(str::to_string);
        let effects = self.wm.dispatch(action.clone());
        let theme_changed = effects.theme_changed;
        self.apply_effects(effects);
        self.announce(&action, theme_changed, layout_before, profile_before);
        // Alt-tab in the glass shells: the strip of windows shows while alt
        // is held, the window in focus lit.
        #[cfg(feature = "orb-shell")]
        if matches!(action, Action::FocusCycle { .. })
            && self.glass.enabled()
            && self.keyboard.modifier_state().alt
        {
            self.show_switcher(glass::switcher::Mode::Strip);
        }
    }

    /// The windows of the active workspace for the switcher, in alt-tab's
    /// order, and the one in focus.
    #[cfg(feature = "orb-shell")]
    fn show_switcher(&mut self, mode: glass::switcher::Mode) {
        let order = self.wm.cycle_order();
        let focused = self.wm.focused_window();
        let selected = focused
            .and_then(|id| order.iter().position(|window| *window == id))
            .unwrap_or(0);
        let entries = order
            .into_iter()
            .filter_map(|id| {
                let window = self.wm.window(id)?;
                let size = self
                    .windows
                    .get(&id)
                    .map(|surface| surface.geometry().size)
                    .map_or((800, 600), |size| (size.w, size.h));
                Some(glass::switcher::Entry {
                    id: id.0,
                    title: window.title().to_string(),
                    app: window.app_id().to_string(),
                    size,
                })
            })
            .collect();
        self.glass.show_switcher(mode, entries, selected);
        self.needs_redraw = true;
    }

    /// Tell the user what an action changed when it is not obvious on
    /// screen: the colours (often only the focused window's border shows
    /// it), the layout, the infinite canvas, the profile.
    fn announce(
        &mut self,
        action: &Action,
        theme_changed: bool,
        layout_before: LayoutKind,
        profile_before: Option<String>,
    ) {
        let layout = self.wm.active_layout_mode();
        match action {
            Action::Theme { op } if theme_changed => {
                let message = match op {
                    ThemeOp::Design { .. } | ThemeOp::NextDesign => Message::DesignChanged,
                    _ => Message::ColorsChanged,
                };
                self.notify(message.text(), None);
            }
            Action::ToggleInfinite if layout != layout_before => {
                if layout.is_floating() {
                    self.notify(Message::CanvasOn.text(), Some(Message::CanvasOnHelp.text()));
                } else {
                    self.notify(Message::CanvasOff.text(), None);
                }
            }
            Action::Layout { .. } | Action::LayoutNext if layout != layout_before => {
                let title = format!("{}: {}", Message::Layout.text(), layout.as_str());
                self.notify(&title, None);
            }
            Action::Profile { .. } | Action::ProfileNext | Action::ProfilePrev => {
                let profile = self.wm.active_profile().map(str::to_string);
                if let Some(name) = profile.filter(|name| Some(name) != profile_before.as_ref()) {
                    let title = format!("{}: {name}", Message::Profile.text());
                    self.notify(&title, None);
                }
            }
            _ => {}
        }
    }

    /// Show a notification unless `behavior.notifications` is off.
    fn notify(&mut self, title: &str, body: Option<&str>) {
        #[cfg(feature = "orb-shell")]
        if self.quiet {
            // Held off the screen, still listed in Fluent's centre.
            self.glass.note(title, body);
            self.quiet_held += 1;
            return;
        }
        if self.wm.config().behavior.notifications {
            self.notify_always(title, body);
        }
    }

    /// The colour temperature the night light is heading for: the
    /// `night-light` action's choice, else the schedule.
    fn night_target(&self) -> f32 {
        let config = &self.wm.config().night_light;
        let night = self.night_override.unwrap_or_else(|| {
            config.enabled && self.night_checked.is_some_and(|(_, night)| night)
        });
        if night {
            config.temperature as f32
        } else {
            6500.0
        }
    }

    /// Look at the clock (twice a minute, only with a schedule) and turn
    /// the screen toward the target, 2000 K a second.
    fn night_light_tick(&mut self, now: Instant) {
        let config = self.wm.config().night_light.clone();
        let due = self
            .night_checked
            .is_none_or(|(at, _)| now.duration_since(at) >= Duration::from_secs(30));
        if config.enabled && self.night_override.is_none() && due {
            let night = local_minute().is_some_and(|minute| config.is_night(minute));
            self.night_checked = Some((now, night));
        }
        let target = self.night_target();
        if (self.night_kelvin - target).abs() < 1.0 {
            return;
        }
        // About a tenth of a second between steps (ticks come at least
        // that often while it turns: see `night_light_wake`).
        let step = 200.0;
        self.night_kelvin = if self.night_kelvin < target {
            (self.night_kelvin + step).min(target)
        } else {
            (self.night_kelvin - step).max(target)
        };
        let white = veryon_core::kelvin_to_rgb(self.night_kelvin);
        if let Backend::Drm(drm) = &mut self.backend {
            drm.set_white_point(white);
        }
    }

    fn night_light_wake(&self) -> Option<Duration> {
        if (self.night_kelvin - self.night_target()).abs() >= 1.0 {
            return Some(Duration::from_millis(100));
        }
        (self.wm.config().night_light.enabled && self.night_override.is_none())
            .then_some(Duration::from_secs(30))
    }

    /// Turn do not disturb on (for `minutes`, or until turned off) or off,
    /// keep the control centre's tile in step and say so; turning it off
    /// tells how many notifications waited in the centre.
    #[cfg(feature = "orb-shell")]
    fn set_quiet(&mut self, quiet: bool, minutes: Option<u32>) {
        let pt = crate::notify::portuguese();
        let was = self.quiet;
        self.quiet = quiet;
        self.quiet_until = minutes
            .filter(|_| quiet)
            .map(|minutes| Instant::now() + Duration::from_secs(u64::from(minutes) * 60));
        self.glass.set_quiet(quiet);
        self.needs_redraw = true;
        if quiet {
            if !was {
                self.quiet_held = 0;
            }
            let body = minutes.map(|minutes| {
                let until = clock_in(minutes);
                if pt {
                    format!("Até as {until}")
                } else {
                    format!("Until {until}")
                }
            });
            let title = if pt {
                "Não perturbe ligado"
            } else {
                "Do not disturb on"
            };
            self.notify_always(title, body.as_deref());
        } else if was {
            let held = std::mem::take(&mut self.quiet_held);
            let title = if pt {
                "Não perturbe desligado"
            } else {
                "Do not disturb off"
            };
            let body = match (held, pt) {
                (0, _) => None,
                (1, true) => Some("1 notificação esperou na central".to_string()),
                (n, true) => Some(format!("{n} notificações esperaram na central")),
                (1, false) => Some("1 notification waited in the centre".to_string()),
                (n, false) => Some(format!("{n} notifications waited in the centre")),
            };
            self.notify_always(title, body.as_deref());
        }
    }

    /// Show a notification even with `behavior.notifications` off (the
    /// `notify` action asks for one explicitly).
    /// Put `path` behind the windows now: a video plays, a picture stops
    /// whatever was playing and fades in.
    fn show_wallpaper(&mut self, path: std::path::PathBuf) {
        if livewall::LiveWall::is_video(&path) {
            self.livewall.play(path.clone());
        } else {
            self.livewall.stop();
        }
        self.wallpaper.select(path);
    }

    /// Remember the picture picked in the wallpaper picker: written to
    /// `[wallpaper] image` in the config file, keeping everything else.
    #[cfg(feature = "wallpaper")]
    fn save_wallpaper(&mut self, path: &std::path::Path) {
        let text = std::fs::read_to_string(&self.config_path).unwrap_or_default();
        let mut doc = match text.parse::<toml_edit::DocumentMut>() {
            Ok(doc) => doc,
            Err(error) => {
                tracing::warn!(%error, "config not saved: it does not parse");
                return;
            }
        };
        if !doc.contains_table("wallpaper") {
            doc["wallpaper"] = toml_edit::table();
        }
        if livewall::LiveWall::is_video(path) {
            // A video plays over the picture, which stays as its fallback.
            doc["wallpaper"]["video"] = toml_edit::value(path.display().to_string());
            if let Some(wallpaper) = doc["wallpaper"].as_table_like_mut() {
                wallpaper.remove("shader");
            }
        } else {
            doc["wallpaper"]["image"] = toml_edit::value(path.display().to_string());
            // A picture picked by hand takes the place of a video or a shader.
            if let Some(wallpaper) = doc["wallpaper"].as_table_like_mut() {
                wallpaper.remove("video");
                wallpaper.remove("shader");
            }
        }
        if let Some(dir) = self.config_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&self.config_path, doc.to_string()) {
            Ok(()) => self.own_write = true,
            Err(error) => {
                tracing::warn!(%error, path = %self.config_path.display(), "wallpaper not saved");
            }
        }
    }

    #[cfg(not(feature = "wallpaper"))]
    fn save_wallpaper(&mut self, _path: &std::path::Path) {}

    /// Apply, cycle, undo or save a rice on the configuration file, then
    /// reload it and say what happened.
    #[cfg(feature = "rice")]
    fn run_rice(&mut self, op: veryon_core::RiceOp) {
        use veryon_core::{rice, RiceOp};
        let pt = crate::notify::portuguese();
        let path = self.config_path.clone();
        let apply = |found: Option<rice::RiceInfo>, wanted: &str| {
            let found = found.ok_or_else(|| rice::RiceError::NotFound(wanted.to_string()))?;
            rice::apply_rice(&path, &found)?;
            let title = if pt {
                format!("Rice “{}” aplicado", found.name)
            } else {
                format!("Rice “{}” applied", found.name)
            };
            let body = if pt {
                "Para voltar: veryonctl rice undo"
            } else {
                "To go back: veryonctl rice undo"
            };
            Ok::<_, rice::RiceError>((title, Some(body.to_string())))
        };
        let outcome = match op {
            RiceOp::Apply { name } => apply(rice::find(&name), &name),
            RiceOp::Next => apply(rice::next(), "next"),
            RiceOp::Random => apply(rice::random(), "random"),
            RiceOp::Undo => rice::undo(&path).map(|()| {
                let title = if pt {
                    "Visual anterior de volta"
                } else {
                    "Previous look restored"
                };
                (title.to_string(), None)
            }),
            RiceOp::Save { name } => rice::save(&path, &name, "").map(|saved| {
                let title = if pt {
                    format!("Rice “{}” salvo", saved.name)
                } else {
                    format!("Rice “{}” saved", saved.name)
                };
                (title, saved.dir.map(|dir| dir.display().to_string()))
            }),
        };
        match outcome {
            Ok((title, body)) => {
                self.own_write = true;
                self.reload_config();
                // Already read: the file watcher need not read it again.
                #[cfg(feature = "config-watch")]
                {
                    self.config_stamp = config_stamp(&self.config_path, &self.wm.config().sources);
                }
                self.notify(&title, body.as_deref());
            }
            Err(error) => {
                tracing::warn!(%error, "rice");
                let title = if pt {
                    "Rice não aplicado"
                } else {
                    "Rice not applied"
                };
                self.notify(title, Some(&error.to_string()));
            }
        }
    }

    #[cfg(not(feature = "rice"))]
    fn run_rice(&mut self, _op: veryon_core::RiceOp) {
        tracing::debug!("rices are not part of this build");
    }

    /// Apply `[menu]` to the menu (and, in the full edition, the sphere that
    /// hosts it).
    fn configure_shell(&mut self, config: veryon_core::MenuConfig) {
        // A new icon theme: the shell's icons are read again.
        #[cfg(feature = "orb-shell")]
        if orb::icons::set_theme(&self.wm.config().theme.icons) {
            self.orb.reload_icons();
            self.glass.reload_icons();
        }
        #[cfg(feature = "orb-shell")]
        let config = {
            let settings = self.wm.config();
            let bindings = settings
                .bindings
                .iter()
                .map(|binding| (binding.action.clone(), binding.chord()))
                .collect();
            let profiles = settings
                .profiles
                .as_slice()
                .iter()
                .map(|profile| profile.name.clone())
                .collect();
            let shell = settings.shell.clone();
            let osd = settings.osd.clone();
            let dark = settings.theme.mode == veryon_core::ThemeMode::Dark;
            self.glass.set_system(osd.backend, osd.max, dark);
            let was = self.glass.reserve();
            self.glass.configure(&shell, bindings, profiles);
            self.desktop.configure(&settings.desktop.widgets);
            if self.glass.reserve() != was {
                self.arrange_layers();
            }
            // Its dock lies along the bottom: the wallpaper picker opens in
            // the middle so the two never overlap.
            self.wallpaper.set_centered(self.glass.enabled());
            let (top, bottom) = if self.glass.enabled() {
                self.glass.reserve()
            } else {
                (0, 0)
            };
            self.osd.set_margins(top, bottom);
            // The glass shell takes the place of the sphere and its bars.
            let mut config = config;
            if self.glass.enabled() {
                config.mode = veryon_core::MenuMode::Off;
            }
            config
        };
        #[cfg(feature = "orb-shell")]
        let config = self.orb.configure(&config);
        self.menu.configure(config);
        #[cfg(feature = "orb-shell")]
        if !self.menu.is_open() {
            self.orb.host_at_sphere(&mut self.menu);
        }
    }

    /// Carry out what a click or key in the glass shell asked for.
    #[cfg(feature = "orb-shell")]
    fn glass_output(&mut self, output: Option<glass::GlassOutput>) {
        match output {
            Some(glass::GlassOutput::Power(action)) => self.run_menu_action(action),
            Some(glass::GlassOutput::Action(action)) => self.apply_action(action),
            Some(glass::GlassOutput::Spawn(command)) => {
                spawn(&command);
            }
            Some(glass::GlassOutput::Launch(entry)) => {
                if let Err(error) = crate::apps::start(&entry) {
                    tracing::warn!(%error, app = %entry.app_id, "could not start the application");
                    self.notify(&error, None);
                }
            }
            Some(glass::GlassOutput::Focus(app)) => self.focus_app(&app),
            Some(glass::GlassOutput::FocusWindow(id)) => {
                if self.wm.focus_window(WindowId(id)) {
                    self.sync_layout();
                    self.sync_focus();
                }
                self.needs_redraw = true;
            }
            Some(glass::GlassOutput::Quiet(quiet)) => self.set_quiet(quiet, None),
            Some(glass::GlassOutput::Dock(list)) => self.save_dock(&list),
            Some(glass::GlassOutput::Quit(app)) => {
                let windows: Vec<_> = self
                    .wm
                    .windows()
                    .filter(|window| window.app_id() == app)
                    .map(|window| window.id())
                    .collect();
                for id in windows {
                    if let Some(toplevel) = self.windows.get(&id).and_then(Window::toplevel) {
                        toplevel.send_close();
                    }
                }
            }
            None => {}
        }
    }

    /// Remember the dock's pinned apps: written to `[shell] dock` in the
    /// config file, keeping everything else.
    #[cfg(feature = "orb-shell")]
    fn save_dock(&mut self, list: &[String]) {
        let text = std::fs::read_to_string(&self.config_path).unwrap_or_default();
        let mut doc = match text.parse::<toml_edit::DocumentMut>() {
            Ok(doc) => doc,
            Err(error) => {
                tracing::warn!(%error, "dock not saved: the config does not parse");
                return;
            }
        };
        if !doc.contains_table("shell") {
            doc["shell"] = toml_edit::table();
        }
        let mut array = toml_edit::Array::new();
        for name in list {
            array.push(name.as_str());
        }
        doc["shell"]["dock"] = toml_edit::value(array);
        if let Some(dir) = self.config_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(&self.config_path, doc.to_string()) {
            Ok(()) => self.own_write = true,
            Err(error) => {
                tracing::warn!(%error, path = %self.config_path.display(), "dock not saved");
            }
        }
    }

    /// Do what the desktop widgets asked: most edits are written into
    /// `[[desktop.widgets]]`, and the reload that follows shows them.
    #[cfg(feature = "orb-shell")]
    fn desktop_output(&mut self, output: desktop::DesktopOutput) {
        use desktop::DesktopOutput;
        match output {
            DesktopOutput::Moved { index, x, y } => self.save_widget_place(index, x, y),
            DesktopOutput::Done => self.desktop.set_editing(false),
            DesktopOutput::EditText { .. } => {
                spawn("veryon-settings --page desktop");
            }
            DesktopOutput::Removed { index } => self.edit_widgets(|widgets| {
                (index < widgets.len())
                    .then(|| widgets.remove(index))
                    .is_some()
            }),
            DesktopOutput::Styled { index, style } => {
                let style = toml::Value::try_from(style)
                    .ok()
                    .and_then(|value| value.as_str().map(String::from))
                    .unwrap_or_default();
                self.edit_widgets(|widgets| match widgets.get_mut(index) {
                    Some(widget) => {
                        widget["style"] = toml_edit::value(style);
                        true
                    }
                    None => false,
                });
            }
            DesktopOutput::Scaled { index, scale } => {
                let scale = (f64::from(scale) * 100.0).round() / 100.0;
                self.edit_widgets(|widgets| match widgets.get_mut(index) {
                    Some(widget) => {
                        widget["scale"] = toml_edit::value(scale);
                        true
                    }
                    None => false,
                });
            }
            DesktopOutput::Added(widget) => {
                let kind = toml::Value::try_from(widget.kind)
                    .ok()
                    .and_then(|value| value.as_str().map(String::from))
                    .unwrap_or_default();
                self.edit_widgets(|widgets| {
                    let mut table = toml_edit::Table::new();
                    table["kind"] = toml_edit::value(kind);
                    table["x"] = toml_edit::value(i64::from(widget.x));
                    table["y"] = toml_edit::value(i64::from(widget.y));
                    if !widget.text.is_empty() {
                        table["text"] = toml_edit::value(widget.text);
                    }
                    widgets.push(table);
                    true
                });
            }
        }
        self.needs_redraw = true;
    }

    /// Change `[[desktop.widgets]]` in the main configuration file and
    /// apply it at once.
    #[cfg(feature = "orb-shell")]
    fn edit_widgets(&mut self, change: impl FnOnce(&mut toml_edit::ArrayOfTables) -> bool) {
        let text = std::fs::read_to_string(&self.config_path).unwrap_or_default();
        let mut doc = match text.parse::<toml_edit::DocumentMut>() {
            Ok(doc) => doc,
            Err(error) => {
                tracing::warn!(%error, "widgets not changed: the config does not parse");
                return;
            }
        };
        let desktop = doc
            .entry("desktop")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
        let Some(desktop) = desktop.as_table_like_mut() else {
            return;
        };
        let widgets = desktop
            .entry("widgets")
            .or_insert(toml_edit::Item::ArrayOfTables(
                toml_edit::ArrayOfTables::new(),
            ));
        let Some(widgets) = widgets.as_array_of_tables_mut() else {
            tracing::warn!("widgets not changed: desktop.widgets is not a list of tables");
            return;
        };
        if !change(widgets) {
            return;
        }
        match std::fs::write(&self.config_path, doc.to_string()) {
            Ok(()) => {
                self.own_write = true;
                self.reload_config();
            }
            Err(error) => {
                tracing::warn!(%error, path = %self.config_path.display(), "widgets not saved");
            }
        }
    }

    /// Write where a desktop widget was dragged to into the configuration
    /// (`[[desktop.widgets]]`, the `index`th entry of this file).
    #[cfg(feature = "orb-shell")]
    fn save_widget_place(&mut self, index: usize, x: i32, y: i32) {
        let text = std::fs::read_to_string(&self.config_path).unwrap_or_default();
        let mut doc = match text.parse::<toml_edit::DocumentMut>() {
            Ok(doc) => doc,
            Err(error) => {
                tracing::warn!(%error, "widget place not saved: the config does not parse");
                return;
            }
        };
        let Some(widget) = doc
            .get_mut("desktop")
            .and_then(|desktop| desktop.get_mut("widgets"))
            .and_then(|widgets| widgets.as_array_of_tables_mut())
            .and_then(|widgets| widgets.get_mut(index))
        else {
            // The widget comes from an included file: it stays where it was
            // dropped until the session ends.
            tracing::warn!(index, "widget place not saved: not in the main config");
            return;
        };
        widget["x"] = toml_edit::value(i64::from(x));
        widget["y"] = toml_edit::value(i64::from(y));
        match std::fs::write(&self.config_path, doc.to_string()) {
            Ok(()) => self.own_write = true,
            Err(error) => {
                tracing::warn!(%error, path = %self.config_path.display(), "widget place not saved");
            }
        }
    }

    /// Bring forward a window of `app`: the next one after the window in
    /// focus when that is one of its own, so clicks cycle through them.
    #[cfg(feature = "orb-shell")]
    fn focus_app(&mut self, app: &str) {
        let mut windows: Vec<_> = self
            .wm
            .windows()
            .filter(|window| window.app_id() == app)
            .map(|window| window.id())
            .collect();
        windows.sort();
        let focused = self.wm.snapshot().focused;
        let next = match focused.and_then(|id| windows.iter().position(|window| *window == id)) {
            Some(at) => windows.get((at + 1) % windows.len()).copied(),
            None => windows.first().copied(),
        };
        if let Some(id) = next {
            if self.wm.focus_window(id) {
                self.sync_layout();
                self.sync_focus();
            }
            self.needs_redraw = true;
        }
    }

    /// Lock the session: hyprlock dressed as Caelestia's lock when it is
    /// installed, else swaylock, else whatever answers logind.
    fn lock_screen(&mut self) {
        if on_path("hyprlock") {
            let size = self.output_logical_size();
            match crate::lockscreen::prepare(
                &self.palette,
                self.wallpaper.image(),
                (size.w, size.h),
                crate::notify::portuguese(),
            ) {
                Ok(config) => {
                    spawn(&format!(
                        "hyprlock --config {}",
                        crate::lockscreen::shell_quote(&config)
                    ));
                }
                Err(error) => {
                    tracing::warn!(%error, "could not write the lock screen; hyprlock uses its own look");
                    spawn("hyprlock");
                }
            }
        } else if on_path("swaylock") {
            spawn("swaylock");
        } else {
            spawn("loginctl lock-session");
        }
    }

    /// Carry out a power action picked in the menu.
    fn run_menu_action(&mut self, action: menu::MenuAction) {
        match action {
            menu::MenuAction::Lock => self.lock_screen(),
            menu::MenuAction::Suspend => {
                spawn("systemctl suspend");
            }
            menu::MenuAction::Reboot => {
                spawn("systemctl reboot");
            }
            menu::MenuAction::PowerOff => {
                spawn("systemctl poweroff");
            }
            menu::MenuAction::Logout => self.exit = true,
            #[cfg(feature = "orb-shell")]
            menu::MenuAction::Hibernate => {
                spawn("systemctl hibernate");
            }
            #[cfg(feature = "orb-shell")]
            menu::MenuAction::Shortcuts => {
                if on_path("veryon-settings") {
                    spawn("veryon-settings --page shortcuts --search");
                } else {
                    let (title, body) = if crate::notify::portuguese() {
                        (
                            "O app de configurações não está instalado",
                            "A lista de atalhos fica nele.",
                        )
                    } else {
                        (
                            "Veryon Settings is not installed",
                            "The list of shortcuts lives in it.",
                        )
                    };
                    self.notify_always(title, Some(body));
                }
            }
        }
    }

    fn notify_always(&mut self, title: &str, body: Option<&str>) {
        #[cfg(feature = "orb-shell")]
        self.glass.note(title, body);
        if self.backend.is_headless() {
            tracing::info!(title, body, "notification");
            return;
        }
        let timeout = self.wm.config().behavior.notification_timeout;
        let now = Instant::now();
        self.notifications
            .push(title, body, &self.palette, timeout, now);
        self.menu.note(title, now);
        #[cfg(feature = "orb-shell")]
        self.orb.note(title, now);
        self.needs_redraw = true;
    }

    /// Top-left corner of the usable area of the output, where the
    /// notification stack starts.
    fn notification_origin(&self) -> Point<i32, Logical> {
        let viewport = self.wm.viewport();
        // The menu's dot sits in the top-left corner; the stack starts below.
        #[cfg(feature = "orb-shell")]
        let space = if self.glass.enabled() {
            // The glass menu bar, or nothing over the top in Fluent.
            self.glass.reserve().0 + 8
        } else {
            self.orb.space()
        };
        #[cfg(not(feature = "orb-shell"))]
        let space = menu::DOT_SPACE;
        #[cfg(feature = "orb-shell")]
        let shown = self.menu.enabled() || self.glass.enabled();
        #[cfg(not(feature = "orb-shell"))]
        let shown = self.menu.enabled();
        let below_dot = if shown {
            (space - viewport.y).max(0)
        } else {
            0
        };
        Point::from((viewport.x, viewport.y + below_dot))
    }

    fn apply_effects(&mut self, effects: Effects) {
        if let Some(op) = effects.zoom {
            // The point under the pointer stays where it is, like driftwm.
            // The camera belongs to the infinite canvas; tiled workspaces
            // always show the plain view.
            let zoom = self.camera.zoom();
            match op {
                ZoomOp::In if self.canvas_active() => {
                    self.set_zoom(zoom * ZOOM_STEP, self.pointer_location);
                }
                ZoomOp::Out if self.canvas_active() => {
                    self.set_zoom(zoom / ZOOM_STEP, self.pointer_location);
                }
                ZoomOp::In | ZoomOp::Out => {}
                ZoomOp::Reset => {
                    if self.camera.reset() {
                        self.view_changed();
                    }
                }
            }
        }
        if let Some(id) = effects.close_requested {
            if let Some(toplevel) = self.windows.get(&id).and_then(Window::toplevel) {
                toplevel.send_close();
            }
        }

        for command in &effects.spawn {
            if let Some(program) = missing_program(command) {
                tracing::warn!(command, program, "program not found");
                let title = format!("{}: {program}", Message::ProgramMissing.text());
                self.notify(&title, Some(command));
                continue;
            }
            spawn(command);
        }

        if let Some(op) = effects.larry {
            #[cfg(feature = "larry")]
            {
                self.larry.acao(op, Instant::now());
                self.needs_redraw = true;
            }
            #[cfg(not(feature = "larry"))]
            tracing::debug!(%op, "the Larry sidebar is not in this edition");
        }
        if effects.toggle_launcher {
            self.toggle_launcher();
        }
        if effects.task_view {
            #[cfg(feature = "orb-shell")]
            if self.glass.enabled() {
                if self.glass.switcher_mode() == Some(glass::switcher::Mode::Grid) {
                    self.glass.close_switcher();
                    self.needs_redraw = true;
                } else {
                    self.show_switcher(glass::switcher::Mode::Grid);
                }
            } else {
                self.apply_action(Action::FocusPrevious);
            }
            #[cfg(not(feature = "orb-shell"))]
            self.apply_action(Action::FocusPrevious);
        }
        if effects.snap_layouts {
            #[cfg(feature = "orb-shell")]
            if self.glass.enabled() {
                self.glass.toggle_snap_layouts();
                self.needs_redraw = true;
            }
            #[cfg(not(feature = "orb-shell"))]
            tracing::debug!("snap layouts belong to the glass shells");
        }
        if let Some(op) = effects.night_light {
            use veryon_core::NightLightOp;
            let on_now = self.night_target() < 6500.0;
            self.night_override = match op {
                NightLightOp::Toggle => Some(!on_now),
                NightLightOp::On => Some(true),
                NightLightOp::Off => Some(false),
                NightLightOp::Auto => None,
            };
            let pt = crate::notify::portuguese();
            let on = self.night_target() < 6500.0;
            let title = match (on, pt) {
                (true, true) => "Luz noturna ligada",
                (true, false) => "Night light on",
                (false, true) => "Luz noturna desligada",
                (false, false) => "Night light off",
            };
            let body = if !matches!(self.backend, Backend::Drm(_)) {
                Some(if pt {
                    "Só funciona na sessão do Veryon (no TTY), não dentro de outra"
                } else {
                    "It works in a Veryon session (from a TTY), not inside another"
                })
            } else if op == NightLightOp::Auto {
                Some(if pt {
                    "Seguindo o horário"
                } else {
                    "Following the schedule"
                })
            } else {
                None
            };
            self.notify(title, body);
            self.needs_redraw = true;
        }
        if let Some(op) = effects.quiet {
            #[cfg(feature = "orb-shell")]
            {
                use veryon_core::QuietOp;
                match op {
                    QuietOp::Toggle => self.set_quiet(!self.quiet, None),
                    QuietOp::On => self.set_quiet(true, None),
                    QuietOp::Off => self.set_quiet(false, None),
                    QuietOp::For { minutes } => self.set_quiet(true, Some(minutes)),
                }
            }
            #[cfg(not(feature = "orb-shell"))]
            tracing::debug!(%op, "do not disturb belongs to the full edition");
        }
        if effects.welcome {
            #[cfg(all(feature = "orb-shell", feature = "rice"))]
            {
                let config = self.wm.config();
                let (bindings, tap) = (config.bindings.clone(), config.behavior.super_tap_action());
                self.keys.close();
                self.clipboard.close();
                self.welcome.show(&bindings, tap.as_ref());
                self.needs_redraw = true;
            }
            #[cfg(not(all(feature = "orb-shell", feature = "rice")))]
            tracing::debug!("the welcome screen belongs to the full edition");
        }
        if effects.clipboard {
            #[cfg(feature = "orb-shell")]
            {
                self.keys.close();
                self.clipboard.open_or_close();
                self.needs_redraw = true;
            }
            #[cfg(not(feature = "orb-shell"))]
            tracing::debug!("the clipboard history belongs to the full edition");
        }
        if effects.desktop_edit {
            #[cfg(feature = "orb-shell")]
            {
                let editing = !self.desktop.editing();
                self.keys.close();
                self.clipboard.close();
                self.desktop.set_editing(editing);
                self.needs_redraw = true;
            }
        }
        if effects.keys {
            #[cfg(feature = "orb-shell")]
            {
                let bindings = self.wm.config().bindings.clone();
                self.clipboard.close();
                self.keys.toggle(&bindings);
                self.needs_redraw = true;
            }
            #[cfg(not(feature = "orb-shell"))]
            tracing::debug!("the shortcut sheet belongs to the full edition");
        }
        if let Some(op) = effects.rice.clone() {
            self.run_rice(op);
        }
        if let Some(path) = effects.wallpaper.clone() {
            let path = veryon_core::WallpaperConfig {
                image: path,
                ..Default::default()
            }
            .image_path();
            if let Some(path) = path {
                self.show_wallpaper(path);
                self.needs_redraw = true;
            }
        }
        if effects.toggle_menu {
            #[cfg(feature = "orb-shell")]
            self.orb.toggle_expanded(&mut self.menu);
            #[cfg(not(feature = "orb-shell"))]
            self.menu.toggle();
            self.needs_redraw = true;
        }
        if effects.edit_menu {
            #[cfg(feature = "orb-shell")]
            self.orb.host_at_sphere(&mut self.menu);
            self.menu.toggle_edit();
            self.needs_redraw = true;
        }
        if effects.wallpaper_picker {
            self.picker_wanted = !self.picker_wanted;
            self.needs_redraw = true;
        }
        #[cfg(feature = "orb-shell")]
        if effects.orb_menu {
            self.orb.toggle_second();
            self.needs_redraw = true;
        }

        if let Some((title, body)) = &effects.notify {
            // Asked for on purpose, so shown even with notifications off;
            // do not disturb still holds it in the centre.
            #[cfg(feature = "orb-shell")]
            if self.quiet {
                self.glass.note(title, body.as_deref());
                self.quiet_held += 1;
            } else {
                self.notify_always(title, body.as_deref());
            }
            #[cfg(not(feature = "orb-shell"))]
            self.notify_always(title, body.as_deref());
        }
        if let Some(op) = effects.volume {
            self.osd.request(op, Instant::now());
            self.needs_redraw = true;
        }

        if effects.spawn_terminal {
            let preferred = std::env::var("TERMINAL").ok();
            match veryon_core::pick_terminal(preferred.as_deref(), on_path) {
                Some(terminal) => {
                    spawn(&terminal);
                }
                None => {
                    tracing::warn!(
                        "no terminal found: set $TERMINAL or install foot, kitty or alacritty"
                    );
                    self.notify(
                        Message::NoTerminal.text(),
                        Some(Message::NoTerminalHelp.text()),
                    );
                }
            }
        }

        if effects.reload_config {
            self.reload_config();
        }

        if effects.focus_changed {
            // An explicit window focus change (keyboard, IPC) ends on-demand
            // layer focus; an exclusive layer keeps the keyboard regardless.
            self.layer_focus = None;
        }
        if effects.layout_changed || effects.workspace_changed || effects.focus_changed {
            self.sync_layout();
            self.sync_focus();
        }

        if effects.workspace_changed {
            self.update_workspace_indicator();
        }

        if effects.theme_changed {
            self.refresh_theme();
        }

        if effects.needs_redraw() {
            self.needs_redraw = true;
        }

        // Leaving the infinite canvas (turning it off, or going to a tiled
        // workspace) brings the plain view back.
        if !self.canvas_active() && self.camera.reset() {
            self.view_changed();
        }

        if effects.quit {
            self.exit = true;
        }
    }

    /// Whether the active workspace is an infinite canvas, the only place
    /// where the camera zooms and pans.
    fn canvas_active(&self) -> bool {
        self.wm.snapshot().layout.is_floating()
    }

    /// Report the identity a client announced for its toplevel to the core, so
    /// window rules, `veryonctl state` and Veryon Recall see the real app id
    /// and title. Rules are applied by the core on the first announcement.
    fn sync_identity(&mut self, id: WindowId) {
        let Some(toplevel) = self.windows.get(&id).and_then(Window::toplevel) else {
            return;
        };
        let (app_id, title) = with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|attributes| {
                    let attributes = attributes
                        .lock()
                        .expect("toplevel attributes are not poisoned");
                    (
                        attributes.app_id.clone().unwrap_or_default(),
                        attributes.title.clone().unwrap_or_default(),
                    )
                })
                .unwrap_or_default()
        });
        // The first identity is when rules apply; an unresizable window
        // (a dialog) floats then too, once, so the user can still tile it.
        let first = self
            .wm
            .window(id)
            .is_some_and(|window| window.app_id().is_empty() && window.title().is_empty());
        let sizes = with_states(toplevel.wl_surface(), |states| {
            let mut cached = states
                .cached_state
                .get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
            let current = cached.current();
            (current.min_size, current.max_size)
        });
        let effects = self.wm.set_window_identity(id, &app_id, &title);
        self.apply_effects(effects);
        if first && !(app_id.is_empty() && title.is_empty()) {
            let (min, max) = sizes;
            if min.w > 0 && min.h > 0 && min == max {
                let effects = self
                    .wm
                    .float_dialog(id, veryon_core::Size::new(min.w, min.h));
                self.apply_effects(effects);
            }
        }
    }

    /// Regenerate the Material palette from `[theme]` and, in a real session,
    /// write it to `$XDG_STATE_HOME/veryon/theme/` for waybar, GTK and shell
    /// widgets. Headless runs never touch the user's state directory.
    fn refresh_theme(&mut self) {
        // Corner radius and colours live in shader uniforms the damage tracker
        // cannot see, so a theme change redraws the whole output once.
        self.force_full_redraw();
        let theme = &self.wm.config().theme;
        self.palette = theme.palette();
        self.notifications.restyle(&self.palette);
        self.osd.restyle(&self.palette);
        self.menu.restyle(&self.palette);
        #[cfg(feature = "orb-shell")]
        self.orb.restyle(&self.palette);
        #[cfg(feature = "larry")]
        self.larry.restyle(&self.palette);
        #[cfg(feature = "orb-shell")]
        self.glass.restyle(&self.palette);
        #[cfg(feature = "orb-shell")]
        self.desktop.restyle(&self.palette);
        #[cfg(feature = "orb-shell")]
        self.keys.restyle(&self.palette);
        #[cfg(feature = "orb-shell")]
        self.clipboard.restyle(&self.palette);
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        self.welcome.restyle(&self.palette);
        self.wallpaper.restyle(&self.palette);
        self.livewall.restyle(&self.palette);
        self.needs_redraw = true;
        #[cfg(feature = "ipc")]
        {
            self.theme_unpublished = true;
        }
        // Exporting the scheme for bars and GTK belongs to Material You; the
        // lite build writes nothing to the user's state directory.
        if !cfg!(feature = "material-you") || !theme.export || self.backend.is_headless() {
            return;
        }
        let Some(dir) = veryon_core::theme::export_dir() else {
            tracing::warn!("no HOME or XDG_STATE_HOME: theme files not exported");
            return;
        };
        match veryon_core::theme::export(&self.palette, &dir) {
            Ok(0) => {}
            Ok(written) => {
                tracing::info!(written, dir = %dir.display(), "theme exported");
            }
            Err(error) => {
                tracing::warn!(%error, dir = %dir.display(), "could not export theme");
            }
        }
    }

    /// Reload when the configuration file changed since it was last read.
    /// Called periodically by the event loop.
    #[cfg(feature = "config-watch")]
    pub fn reload_config_if_changed(&mut self) {
        let stamp = config_stamp(&self.config_path, &self.wm.config().sources);
        if stamp != self.config_stamp {
            tracing::info!(path = %self.config_path.display(), "configuration file changed");
            self.reload_config();
            // A reload can add or drop includes; watch the new set.
            self.config_stamp = config_stamp(&self.config_path, &self.wm.config().sources);
        }
    }

    fn reload_config(&mut self) {
        match Config::load_or_default_tolerant(&self.config_path) {
            Ok((config, warnings)) => {
                tracing::info!(path = %self.config_path.display(), "configuration reloaded");
                for warning in &warnings {
                    tracing::warn!(%warning, "configuration part skipped");
                }
                let input = config.input.clone();
                let menu_config = config.menu.clone();
                let wallpaper_config = config.wallpaper.clone();
                self.wm.set_config(config);
                self.configure_shell(menu_config);
                self.osd.configure(&self.wm.config().osd.clone());
                self.wallpaper.configure(&wallpaper_config);
                self.livewall.configure(&wallpaper_config);
                self.apply_input_config(input);
                self.apply_output_config();
                self.refresh_theme();
                let own_write = std::mem::take(&mut self.own_write);
                if !warnings.is_empty() {
                    // Said even with notifications off: an edit did not fully apply.
                    let body = crate::notify::config_warnings_body(&warnings);
                    self.notify_always(Message::ConfigPartial.text(), Some(&body));
                } else if !own_write {
                    self.notify(Message::ConfigReloaded.text(), None);
                }
            }
            Err(error) => {
                tracing::error!(%error, path = %self.config_path.display(), "could not reload configuration");
                // The previous configuration stays; say why the edit did not apply.
                self.notify_always(Message::ConfigError.text(), Some(&error.to_string()));
            }
        }
        self.needs_redraw = true;
    }

    /// Apply a reloaded `[input]`: the keymap only when its settings changed
    /// (recompiling it resets the layout group), repeat and devices always.
    fn apply_input_config(&mut self, input: InputConfig) {
        if input.keymap_differs(&self.applied_input) {
            let keyboard = self.keyboard.clone();
            let keymap = effective_keymap(&input);
            if let Err(error) = keyboard.set_xkb_config(self, xkb_config(&keymap)) {
                tracing::error!(
                    ?error,
                    layout = input.keyboard_layout,
                    "invalid keyboard layout in [input], keeping the previous one"
                );
            }
        }
        let (delay, rate) = repeat_info(&input);
        self.keyboard.change_repeat_info(rate, delay);
        if let Backend::Drm(drm) = &mut self.backend {
            drm.configure_devices(&input);
        }
        self.applied_input = input;
    }

    /// Scale factor of the nested window; other outputs are unscaled.
    #[cfg(feature = "nested")]
    fn scale_factor(&self) -> f64 {
        match &self.backend {
            Backend::Winit(backend) => backend.scale_factor(),
            _ => 1.0,
        }
    }

    /// Show the active spatial coordinate in the nested window title and host
    /// desktop decorations.
    fn update_workspace_indicator(&self) {
        #[cfg(feature = "nested")]
        if let Backend::Winit(backend) = &self.backend {
            let position = self.wm.snapshot().workspace_position;
            backend.window().set_title(&format!(
                "VERYON DE — Workspace ({}, {})",
                position.x, position.y
            ));
        }
    }

    /// Switch the output to `mode` and relayout everything for its size.
    fn update_output(&mut self, mode: Mode) {
        self.wm
            .set_output_size(VSize::new(mode.size.w, mode.size.h));
        self.menu.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "orb-shell")]
        self.orb.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "larry")]
        self.larry.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "orb-shell")]
        self.glass.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "orb-shell")]
        self.desktop.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "orb-shell")]
        self.keys.set_output(mode.size.w, mode.size.h);
        #[cfg(feature = "orb-shell")]
        self.clipboard.set_output(mode.size.w, mode.size.h);
        #[cfg(all(feature = "orb-shell", feature = "rice"))]
        self.welcome.set_output(mode.size.w, mode.size.h);
        self.wallpaper.set_output(mode.size.w, mode.size.h);
        self.livewall.set_output(mode.size.w, mode.size.h);
        self.output
            .change_current_state(Some(mode), None, None, None);
        self.advertise_modes();
        self.space.map_output(&self.output, (0, 0));
        self.damage_tracker =
            OutputDamageTracker::new(mode.size, 1.0, self.backend.render_transform());
        self.needs_redraw = true;

        // Panels and notification surfaces get exclusive zones and sizes
        // recomputed for the new output size.
        self.arrange_layers();
    }

    /// Lay out layer surfaces and hand the area their exclusive zones leave
    /// free to the core, retiling windows when it changed.
    ///
    /// `LayerMap::arrange` sends each configured layer surface a configure
    /// when its size changes, so panels follow on their own.
    fn arrange_layers(&mut self) {
        let zone = {
            let mut map = layer_map_for_output(&self.output);
            map.arrange();
            map.non_exclusive_zone()
        };
        // The only output sits at the origin, so its local coordinates are
        // global ones.
        #[allow(unused_mut)]
        let mut area = Rect::new(zone.loc.x, zone.loc.y, zone.size.w, zone.size.h);
        // The glass shell's menu bar and dock keep their strips.
        #[cfg(feature = "orb-shell")]
        {
            let (top, bottom) = self.glass.reserve();
            let top = (top - area.y).max(0);
            area = Rect::new(area.x, area.y + top, area.w, (area.h - top - bottom).max(1));
        }
        if self.wm.set_usable_area(self.wm.active_output_index(), area) {
            self.sync_layout();
            self.needs_redraw = true;
        }
    }

    /// Whether a fullscreen window is shown: the top layer (bars) then sits
    /// below windows, so only the overlay layer stays in front.
    fn fullscreen_active(&self) -> bool {
        self.wm
            .snapshot()
            .placements
            .iter()
            .any(|placement| placement.fullscreen)
    }

    /// Layers drawn above windows, front first.
    fn layers_above_windows(&self) -> &'static [Layer] {
        if self.fullscreen_active() {
            &[Layer::Overlay]
        } else {
            &[Layer::Overlay, Layer::Top]
        }
    }

    /// Layers drawn below windows, front first.
    fn layers_below_windows(&self) -> &'static [Layer] {
        if self.fullscreen_active() {
            &[Layer::Top, Layer::Bottom, Layer::Background]
        } else {
            &[Layer::Bottom, Layer::Background]
        }
    }

    /// The surface that should hold the keyboard:
    ///
    /// 1. the front-most mapped layer surface above windows that asked for
    ///    `exclusive` keyboard interactivity (launchers such as rofi or
    ///    fuzzel), for as long as it stays mapped;
    /// 2. a layer surface the user clicked into, if it still accepts focus;
    /// 3. the focused window of the core.
    fn keyboard_target(&self) -> Option<WlSurface> {
        if self.lock.is_locked() {
            return self.lock.surface().cloned();
        }
        if let Some(surface) = self.exclusive_layer() {
            return Some(surface);
        }
        if let Some(surface) = &self.layer_focus {
            return Some(surface.clone());
        }
        self.wm
            .snapshot()
            .focused
            .and_then(|id| self.windows.get(&id))
            .and_then(Window::toplevel)
            .map(|toplevel| toplevel.wl_surface().clone())
    }

    /// The front-most mapped layer surface above windows that asked for
    /// `exclusive` keyboard interactivity.
    fn exclusive_layer(&self) -> Option<WlSurface> {
        let layers = self.layers_above_windows();
        let map = layer_map_for_output(&self.output);
        layers.iter().find_map(|layer| {
            map.layers_on(*layer)
                .rev()
                .find(|surface| {
                    has_buffer(surface.wl_surface())
                        && surface.cached_state().keyboard_interactivity
                            == KeyboardInteractivity::Exclusive
                })
                .map(|surface| surface.wl_surface().clone())
        })
    }

    /// Whether `surface` is a mapped layer surface that accepts keyboard
    /// focus (`exclusive` or `on_demand` interactivity).
    fn layer_accepts_keyboard(&self, surface: &WlSurface) -> bool {
        layer_map_for_output(&self.output)
            .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
            .is_some_and(|layer| {
                layer.can_receive_keyboard_focus() && has_buffer(layer.wl_surface())
            })
    }

    /// Give the keyboard to [`Self::keyboard_target`] if it does not have it
    /// already. Cheap enough to run on every layer commit.
    fn sync_keyboard_focus(&mut self) {
        if self
            .layer_focus
            .as_ref()
            .is_some_and(|surface| !self.layer_accepts_keyboard(surface))
        {
            // The clicked layer unmapped or gave up keyboard interactivity.
            self.layer_focus = None;
        }
        let target = self.keyboard_target();
        if self.keyboard.current_focus() != target {
            let serial = SERIAL_COUNTER.next_serial();
            let keyboard = self.keyboard.clone();
            keyboard.set_focus(self, target, serial);
        }
    }

    /// Match the scene graph to the layout snapshot and configure clients.
    /// The height of the glass shell's title bars (0: none).
    fn titlebar_height(&self) -> i32 {
        #[cfg(feature = "orb-shell")]
        if self.glass.titlebars() {
            return glass::titlebar::HEIGHT;
        }
        0
    }

    fn sync_layout(&mut self) {
        let snapshot = self.wm.snapshot();
        let motion = self.wm.config().motion;
        let slide = workspace_slide(
            self.last_workspace_position,
            snapshot.workspace_position,
            snapshot.viewport,
        );
        self.last_workspace_position = snapshot.workspace_position;
        let bar = self.titlebar_height();

        for placement in &snapshot.placements {
            let Some(window) = self.windows.get(&placement.window) else {
                continue;
            };
            // A title bar takes the top of the window's place.
            let target = if bar > 0 && !placement.fullscreen {
                let rect = placement.rect;
                Rect::new(rect.x, rect.y + bar, rect.w, (rect.h - bar).max(1))
            } else {
                placement.rect
            };
            // The dynamic canvas keeps the window at `target` and animates
            // only where it is drawn, scaled (see `scene_elements`).
            let configured = target;
            let target = placement.shown.unwrap_or(target);
            // Windows travel further on the ring (small to the whole screen
            // and back): a little longer than the usual transition, on a
            // strong ease-out that leaves fast and settles softly. The ring
            // always moves (nothing jumps there), unless the user asked for
            // reduced motion.
            let ring = placement.shown.is_some();
            let motion = if ring {
                veryon_core::motion::MotionConfig {
                    enabled: true,
                    duration_ms: (motion.duration_ms.saturating_mul(7) / 5).clamp(120, 5000),
                    ..motion
                }
            } else {
                motion
            };
            let easing = if ring {
                veryon_core::motion::Easing::EaseOutQuint
            } else {
                veryon_core::motion::Easing::EaseOutCubic
            };
            let animator = self.animations.entry(placement.window).or_insert_with(|| {
                let drawn = match (
                    self.mapped.get(&placement.window),
                    self.configured.get(&placement.window),
                ) {
                    (Some((x, y)), Some((w, h, ..))) => Rect::new(*x, *y, *w, *h),
                    // A window never configured before is new: it rises into
                    // place while it fades in.
                    (None, None) if motion.active() && placement.animate && slide == (0, 0) => {
                        self.opening.insert(placement.window);
                        Rect::new(target.x, target.y + OPEN_RISE, target.w, target.h)
                    }
                    // A workspace that just became active slides in from the
                    // direction the user travelled.
                    _ if placement.animate && slide != (0, 0) => {
                        Rect::new(target.x + slide.0, target.y + slide.1, target.w, target.h)
                    }
                    _ => target,
                };
                RectAnimator::new(drawn, target, &motion).with_easing(easing)
            });
            if animator.target() != target {
                // Restarting from what is on screen keeps a retile continuous;
                // a window whose rules disable animation snaps instead. A
                // turning ring moves a hair per frame: easing every step
                // would cost a full frame rate for nothing.
                let turning =
                    self.orbit_turning && placement.shown.is_some() && !animator.is_running();
                let from = if placement.animate && !turning {
                    animator.current()
                } else {
                    target
                };
                *animator = RectAnimator::new(from, target, &motion).with_easing(easing);
            }
            let animated = animator.current();
            let location = if placement.shown.is_some() {
                (configured.x, configured.y)
            } else {
                (animated.x, animated.y)
            };
            let target = configured;
            if self.mapped.get(&placement.window) != Some(&location) {
                self.space.map_element(window.clone(), location, false);
                self.mapped.insert(placement.window, location);
            }
            // Floating windows are configured too: `resize`, snap zones,
            // picture-in-picture and fullscreen change their rectangle, and
            // only a configure makes the client follow. Unchanged sizes are
            // skipped below, so a floating client is not resized needlessly.
            let maximized = self.wm.is_maximized(placement.window);
            let tiled = !placement.floating && !placement.fullscreen;
            let target_size = (target.w, target.h, placement.fullscreen, maximized, tiled);
            if self.configured.get(&placement.window) == Some(&target_size) {
                continue;
            }
            if let Some(toplevel) = window.toplevel() {
                // Only the size is set here: activation is applied uniformly
                // by `Window::set_activated` in `sync_focus`, so a configure
                // can never mark every tiled window as active.
                toplevel.with_pending_state(|state| {
                    state.size = Some((target_size.0, target_size.1).into());
                    // Clients such as video players and browsers hide their
                    // own chrome only when told they are fullscreen.
                    if placement.fullscreen {
                        state.states.set(xdg_toplevel::State::Fullscreen);
                    } else {
                        state.states.unset(xdg_toplevel::State::Fullscreen);
                    }
                    if maximized {
                        state.states.set(xdg_toplevel::State::Maximized);
                    } else {
                        state.states.unset(xdg_toplevel::State::Maximized);
                    }
                    // A tiled window must take the size it is given: winit
                    // clients (Slint, Alacritty, WezTerm) keep a size of
                    // their own unless a tiled state says otherwise.
                    for edge in [
                        xdg_toplevel::State::TiledLeft,
                        xdg_toplevel::State::TiledRight,
                        xdg_toplevel::State::TiledTop,
                        xdg_toplevel::State::TiledBottom,
                    ] {
                        if tiled {
                            state.states.set(edge);
                        } else {
                            state.states.unset(edge);
                        }
                    }
                });
                toplevel.send_configure();
                self.configured.insert(placement.window, target_size);
            }
        }

        let stale: Vec<WindowId> = self
            .mapped
            .keys()
            .filter(|id| {
                !snapshot
                    .placements
                    .iter()
                    .any(|placement| placement.window == **id)
            })
            .copied()
            .collect();
        for id in stale {
            if let Some(window) = self.windows.get(&id) {
                self.space.unmap_elem(window);
            }
            self.mapped.remove(&id);
        }
    }

    /// Move keyboard focus to the focused window of the active workspace
    /// (unless a layer surface holds it) and update window activation.
    fn sync_focus(&mut self) {
        self.sync_keyboard_focus();
        let snapshot = self.wm.snapshot();

        for (id, window) in &self.windows {
            // `set_activated` only stages the xdg state; the configure that
            // tells the client about it has to be sent explicitly, otherwise
            // clients never observe activation changes.
            if window.set_activated(snapshot.focused == Some(*id)) {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_pending_configure();
                }
            }
        }

        if let Some(id) = snapshot.focused {
            // The dynamic canvas draws the focused window over the others.
            let ring = snapshot
                .placement_of(id)
                .is_some_and(|placement| placement.shown.is_some());
            if snapshot.is_floating(id) || ring {
                if let Some(window) = self.windows.get(&id) {
                    self.space.raise_element(window, false);
                }
            }
        }

        self.needs_redraw = true;
    }

    /// What the welcome screen asked for: a rice, or the settings app.
    #[cfg(all(feature = "orb-shell", feature = "rice"))]
    fn welcome_output(&mut self, output: welcome::WelcomeOutput) {
        match output {
            welcome::WelcomeOutput::Rice(slug) => {
                self.run_rice(veryon_core::RiceOp::Apply { name: slug });
                if let Some(current) = veryon_core::rice::current() {
                    self.welcome.applied(&current);
                }
            }
            welcome::WelcomeOutput::Settings => {
                spawn("veryon-settings");
            }
        }
    }

    /// Read the copy an app just made into the clipboard history.
    #[cfg(feature = "orb-shell")]
    fn read_clipboard(&mut self) {
        use smithay::reexports::rustix::pipe::{pipe_with, PipeFlags};
        use smithay::wayland::selection::data_device::{
            request_data_device_client_selection, SelectionRequestError,
        };
        for mime in clipboard::TEXT_TYPES {
            let Ok((reader, writer)) = pipe_with(PipeFlags::CLOEXEC) else {
                return;
            };
            match request_data_device_client_selection(&self._seat, mime.to_string(), writer) {
                Ok(()) => return self.clipboard.read(reader),
                Err(SelectionRequestError::InvalidMimetype) => continue,
                Err(error) => {
                    tracing::debug!(?error, "clipboard history: the copy could not be read");
                    return;
                }
            }
        }
    }

    /// Make `text` the clipboard, served by Veryon itself, so it stays
    /// after the app that copied it closes.
    #[cfg(feature = "orb-shell")]
    fn copy_text(&mut self, text: std::sync::Arc<str>) {
        use smithay::wayland::selection::data_device::set_data_device_selection;
        let types: Vec<String> = clipboard::TEXT_TYPES
            .iter()
            .map(|t| t.to_string())
            .collect();
        set_data_device_selection(&self.display_handle, &self._seat, types, text);
    }

    /// The surface under the screen point `location` and the location the
    /// pointer event must carry for it: screen coordinates for panels and
    /// the lock surface, canvas coordinates for (possibly zoomed) windows.
    /// ctrl+v in the Larry sidebar: ask the client holding the clipboard
    /// for its text; the sidebar reads the pipe off the event loop.
    #[cfg(feature = "larry")]
    fn larry_colar(&mut self) {
        use smithay::reexports::rustix::pipe::{pipe_with, PipeFlags};
        use smithay::wayland::selection::data_device::request_data_device_client_selection;
        use smithay::wayland::selection::data_device::SelectionRequestError;
        // Clients offer text under different names; the first one offered
        // wins.
        for mime in ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"] {
            let Ok((leitor, escritor)) = pipe_with(PipeFlags::CLOEXEC) else {
                return;
            };
            match request_data_device_client_selection(&self._seat, mime.to_string(), escritor) {
                Ok(()) => return self.larry.ler_colado(leitor),
                Err(SelectionRequestError::InvalidMimetype) => continue,
                Err(error) => {
                    tracing::debug!(?error, "nothing to paste into the Larry sidebar");
                    return;
                }
            }
        }
    }

    fn pointer_target(&self, location: Point<f64, Logical>) -> (PointerFocus, Point<f64, Logical>) {
        if self.lock.is_locked() {
            return (self.surface_under(location), location);
        }
        // Over the Larry sidebar no client has the pointer.
        #[cfg(feature = "larry")]
        if self.larry.cobre(location) {
            return (None, location);
        }
        if let Some(hit) = self.layer_surface_under(location, self.layers_above_windows()) {
            return (Some(hit), location);
        }
        let canvas = self.to_canvas(location);
        if self.space.element_under(canvas).is_some() {
            return (self.surface_under(canvas), canvas);
        }
        (
            self.layer_surface_under(location, self.layers_below_windows()),
            location,
        )
    }

    fn surface_under(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.lock.is_locked() {
            // The lock surface covers the output at its origin.
            let surface = self.lock.surface()?;
            return smithay::desktop::utils::under_from_surface_tree(
                surface,
                location,
                (0, 0),
                WindowSurfaceType::ALL,
            )
            .map(|(surface, origin)| (surface, origin.to_f64()));
        }
        // Panels, OSDs and notifications above windows take the pointer first;
        // wallpapers and desktop layers below only receive it where no window is.
        if let Some(hit) = self.layer_surface_under(location, self.layers_above_windows()) {
            return Some(hit);
        }
        // The dynamic canvas lays every window out at one frame and draws
        // them scaled: only a window drawn at full size takes the pointer,
        // and empty space is the background, not the windows laid out there.
        let ring = self.orbit_stack();
        let window = if ring.is_empty() {
            self.space.element_under(location).map(|(window, _)| window)
        } else {
            match self.orbit_under(&ring, location) {
                Some((id, false)) => self.windows.get(&id),
                Some((_, true)) => return None,
                None => None,
            }
        };
        let Some(window) = window else {
            return self.layer_surface_under(location, self.layers_below_windows());
        };
        // Smithay expects the focused surface's origin in global coordinates and
        // derives surface-local positions from it; subsurfaces and popups are
        // resolved so they receive their own events.
        let origin = self.space.element_location(window)? - window.geometry().loc;
        window
            .surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)
            .map(|(surface, offset)| (surface, (origin + offset).to_f64()))
    }

    /// The layer-shell surface (or one of its subsurfaces) under `location`,
    /// searching `layers` in order, with that surface's global origin.
    fn layer_surface_under(
        &self,
        location: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let map = layer_map_for_output(&self.output);
        layers.iter().find_map(|layer| {
            let surface = map.layer_under(*layer, location)?;
            let origin = map.layer_geometry(surface)?.loc;
            surface
                .surface_under(location - origin.to_f64(), WindowSurfaceType::ALL)
                .map(|(wl_surface, offset)| (wl_surface, (origin + offset).to_f64()))
        })
    }

    /// The layer surface that takes a click at `location`, with the same
    /// stacking as [`Self::surface_under`].
    fn layer_under(&self, location: Point<f64, Logical>) -> Option<DesktopLayerSurface> {
        let above = self.layers_above_windows();
        let below = self.layers_below_windows();
        let window_under = self.space.element_under(self.to_canvas(location)).is_some();
        let map = layer_map_for_output(&self.output);
        let find = |layers: &[Layer]| {
            layers
                .iter()
                .find_map(|layer| map.layer_under(*layer, location).cloned())
        };
        find(above).or_else(|| if window_under { None } else { find(below) })
    }

    /// Where a screen point lands among the windows, which are drawn scaled
    /// by [`Self::zoom`] around [`Self::zoom_anchor`].
    fn to_canvas(&self, screen: Point<f64, Logical>) -> Point<f64, Logical> {
        if !self.camera.is_moved() {
            return screen;
        }
        self.camera.to_canvas(screen.x, screen.y).into()
    }

    /// Move the camera by a screen distance.
    fn pan_view(&mut self, delta: Point<f64, Logical>) {
        let was_moved = self.camera.is_moved();
        if !self.camera.pan(delta.x, delta.y) {
            return;
        }
        if was_moved != self.camera.is_moved() {
            self.force_full_redraw();
        }
        self.needs_redraw = true;
    }

    /// After a camera jump: redraw, and refresh what is under the pointer.
    fn view_changed(&mut self) {
        // Decorations switch between shaders and plain borders.
        self.force_full_redraw();
        let time = self.start.elapsed().as_millis() as u32;
        self.on_pointer_moved(self.pointer_location, time);
    }

    /// The pointer in window (canvas) coordinates.
    fn canvas_pointer(&self) -> Point<f64, Logical> {
        self.to_canvas(self.pointer_location)
    }

    /// Whether the pointer is over the bare background: no window, and no
    /// panel or overlay above the windows.
    ///
    /// Only an infinite canvas (a `floating` workspace) has a background to
    /// zoom or drag: in a tiled layout the "background" is just gaps and
    /// margins, where a stray scroll would zoom the whole screen away.
    fn on_empty_canvas(&self) -> bool {
        self.canvas_active()
            && self.space.element_under(self.canvas_pointer()).is_none()
            && self
                .layer_surface_under(self.pointer_location, self.layers_above_windows())
                .is_none()
    }

    /// Zoom to `zoom` (kept in range, snapped to 1.0 when close) while the
    /// canvas point under the screen point `at` stays put.
    fn set_zoom(&mut self, zoom: f64, at: Point<f64, Logical>) {
        if self.camera.zoom_at(zoom, at.x, at.y) {
            self.view_changed();
        }
    }

    /// The dynamic canvas windows as drawn this frame, from the top of the
    /// stack down; empty on any other layout.
    fn orbit_stack(&self) -> Vec<(WindowId, Rect)> {
        if self.wm.orbit().is_none() {
            return Vec::new();
        }
        let snapshot = self.wm.snapshot();
        let stack: Vec<&Window> = self.space.elements().collect();
        stack
            .into_iter()
            .rev()
            .filter_map(|window| {
                let id = self.window_id(window)?;
                snapshot.placement_of(id)?.shown?;
                Some((id, self.animations.get(&id)?.current()))
            })
            .collect()
    }

    /// The dynamic canvas window drawn under `location`, and whether it is
    /// drawn scaled (then it does not take the pointer: a click brings it up).
    fn orbit_under(
        &self,
        stack: &[(WindowId, Rect)],
        location: Point<f64, Logical>,
    ) -> Option<(WindowId, bool)> {
        let point = VPoint::new(location.x.floor() as i32, location.y.floor() as i32);
        let id = veryon_core::orbit::window_at(stack, point)?;
        let (_, drawn) = stack.iter().find(|(window, _)| *window == id)?;
        let frame = self.wm.snapshot().placement_of(id)?.rect;
        Some((id, *drawn != frame))
    }

    /// A button on the dynamic canvas: a click on a small window brings it
    /// up to fill the screen, a click beside the window that fills it sends
    /// it back to the ring, and the right button drags windows around.
    /// Returns whether the button was taken.
    fn orbit_button(&mut self, button: u32, state: ButtonState) -> bool {
        if state == ButtonState::Released {
            if let Some(drag) = self.orbit_drag.filter(|drag| drag.button == button) {
                self.orbit_drag = None;
                let stack = self.orbit_stack();
                if let Some(target) = veryon_core::orbit::drop_target(&stack, drag.window) {
                    self.wm.orbit_drop(drag.window, target);
                    self.sync_layout();
                }
                self.needs_redraw = true;
                return true;
            }
            if self.orbit_button == Some(button) {
                self.orbit_button = None;
                return true;
            }
            return false;
        }
        if self.grab.is_some() || self.orbit_drag.is_some() {
            return false;
        }
        let stack = self.orbit_stack();
        if stack.is_empty() {
            return false;
        }
        let location = self.pointer_location;
        match self.orbit_under(&stack, location) {
            // The window at full size works as usual.
            Some((_, false)) => false,
            Some((id, true)) if button == BTN_RIGHT => {
                if let Some(window) = self.windows.get(&id) {
                    self.space.raise_element(window, false);
                }
                let start = self.wm.orbit().map_or((0, 0), |orbit| orbit.offset(id));
                self.orbit_drag = Some(OrbitDrag {
                    window: id,
                    button,
                    from: location,
                    start,
                });
                self.needs_redraw = true;
                true
            }
            Some((id, true)) => {
                self.layer_focus = None;
                self.wm.focus_window(id);
                self.wm.orbit_set_focus(button == BTN_LEFT);
                self.sync_layout();
                self.sync_focus();
                self.orbit_button = Some(button);
                true
            }
            None => {
                let focus = self
                    .wm
                    .orbit()
                    .is_some_and(veryon_core::orbit::Orbit::focus);
                if focus && button == BTN_LEFT {
                    self.wm.orbit_set_focus(false);
                    self.sync_layout();
                    self.needs_redraw = true;
                }
                // The windows laid out under empty space never take a click.
                self.orbit_button = Some(button);
                true
            }
        }
    }

    fn window_id(&self, window: &Window) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, candidate)| *candidate == window)
            .map(|(id, _)| *id)
    }

    fn render(&mut self) -> Result<(), Box<dyn Error>> {
        // Headless mode has no renderer; protocol state and layout still run.
        if self.backend.is_headless() {
            #[cfg(feature = "screencopy")]
            screencopy::fail_all(std::mem::take(&mut self.screencopy));
            return Ok(());
        }
        let config = self.wm.config();
        let background = if config.theme.use_surface_background {
            self.palette
                .rgba("surface")
                .unwrap_or_else(|| config.appearance.background_rgba())
        } else {
            config.appearance.background_rgba()
        };
        // Nothing of the desktop may show around or before the lock surface.
        let background = if self.lock.is_locked() {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            background
        };
        let dims = config.theme.design().dim_inactive > 0.0;
        let snapshot = self.wm.snapshot();
        if snapshot.focused != self.chrome.last_focus {
            self.chrome.last_focus = snapshot.focused;
            if dims {
                self.force_full_redraw();
            }
        }
        self.chrome.fades = self
            .opening
            .iter()
            .filter_map(|id| Some((*id, self.animations.get(id)?.progress() as f32)))
            .collect();
        self.chrome.orbit = snapshot
            .placements
            .iter()
            .filter_map(|placement| {
                placement.shown?;
                let drawn = self.animations.get(&placement.window)?.current_exact();
                Some((placement.window, (placement.rect, drawn)))
            })
            .collect();

        #[cfg(feature = "orb-shell")]
        {
            // Titles are kept from frame to frame and copied only when one
            // changes, so a still frame allocates nothing here.
            if self.glass.titlebars() {
                let frame = self.chrome.titles.get_or_insert_with(|| TitleFrame {
                    colors: self.glass.title_colors(),
                    titles: HashMap::new(),
                    hover: None,
                    fluent: false,
                });
                frame.colors = self.glass.title_colors();
                frame.hover = self.title_hover;
                frame.fluent = self.glass.fluent();
                frame
                    .titles
                    .retain(|id, _| snapshot.placement_of(*id).is_some());
                for placement in &snapshot.placements {
                    let Some(window) = self.wm.window(placement.window) else {
                        continue;
                    };
                    let title = window.title();
                    match frame.titles.get_mut(&placement.window) {
                        Some(known) if known == title => {}
                        Some(known) => title.clone_into(known),
                        None => {
                            frame.titles.insert(placement.window, title.to_string());
                        }
                    }
                }
            } else {
                self.chrome.titles = None;
            }
        }
        let style = Style::new(
            self.wm.config(),
            &self.palette,
            self.backend.frag_map(snapshot.output.h),
        );
        // Screen captures render unflipped, like the standalone session, and
        // never hand out pixels of a locked session.
        #[cfg(feature = "screencopy")]
        let captures = {
            let pending = std::mem::take(&mut self.screencopy);
            if self.lock.is_locked() {
                screencopy::fail_all(pending);
                Vec::new()
            } else {
                pending
            }
        };
        #[cfg(feature = "screencopy")]
        let capture_style = Style::new(self.wm.config(), &self.palette, [0.0, 1.0]);
        #[cfg(feature = "screencopy")]
        let output_size = self.output_size();
        let zoom = self.camera.is_moved().then(|| {
            let (x, y) = self.camera.offset();
            (
                Point::<f64, Logical>::from((x, y)).to_physical_precise_round(1.0),
                self.camera.zoom(),
            )
        });
        let style = Style { zoom, ..style };
        let notification_origin = self.notification_origin();
        let now = Instant::now();
        #[cfg(feature = "screencopy")]
        let capture_style = Style {
            zoom,
            ..capture_style
        };

        match &mut self.backend {
            #[cfg(feature = "headless")]
            Backend::Headless => {}
            #[cfg(feature = "nested")]
            Backend::Winit(backend) => {
                // After the first bind, the EGL surface remains current
                // between swaps. A missing or unavailable age forces a
                // correct full redraw in Smithay.
                let age = backend.buffer_age().unwrap_or(0);
                let damage = {
                    let (renderer, mut framebuffer) = backend.bind()?;
                    let elements = if self.lock.is_locked() {
                        lock_elements(renderer, self.lock.surface())
                            .into_iter()
                            .map(ZoomElement::from)
                            .collect()
                    } else {
                        let mut elements: Vec<ZoomElement> = shell_elements!(self, renderer, now);
                        elements.extend(self.wallpaper.picker_elements(renderer));
                        elements.extend(
                            self.notifications
                                .elements(renderer, notification_origin, now)
                                .into_iter()
                                .map(|card| ZoomElement::from(SceneElement::from(card))),
                        );
                        // The Larry sidebar: under the notifications, over the windows.
                        #[cfg(feature = "larry")]
                        elements.extend(self.larry.elements(renderer, now));
                        elements.extend(scene_elements(
                            renderer,
                            &self.space,
                            &self.output,
                            &self.windows,
                            &snapshot,
                            &mut self.chrome,
                            style,
                        ));
                        #[cfg(feature = "orb-shell")]
                        elements.extend(self.desktop.elements(renderer));
                        elements.extend(self.livewall.elements(renderer, style.frag_map));
                        elements.extend(self.wallpaper.background_elements(renderer, now));
                        elements
                    };
                    let rendered = self.damage_tracker.render_output(
                        renderer,
                        &mut framebuffer,
                        age,
                        &elements,
                        background,
                    )?;
                    rendered.damage.cloned()
                };
                if let Some(damage) = damage.filter(|damage| !damage.is_empty()) {
                    backend.submit(Some(&damage))?;
                }
                #[cfg(feature = "screencopy")]
                if !captures.is_empty() {
                    let renderer = backend.renderer();
                    // Screenshots show the menu and the notifications, as
                    // the screen does.
                    let mut elements: Vec<ZoomElement> = shell_elements!(self, renderer, now);
                    elements.extend(self.wallpaper.picker_elements(renderer));
                    elements.extend(
                        self.notifications
                            .elements(renderer, notification_origin, now)
                            .into_iter()
                            .map(|card| ZoomElement::from(SceneElement::from(card))),
                    );
                    // The Larry sidebar: under the notifications, over the windows.
                    #[cfg(feature = "larry")]
                    elements.extend(self.larry.elements(renderer, now));
                    elements.extend(scene_elements(
                        renderer,
                        &self.space,
                        &self.output,
                        &self.windows,
                        &snapshot,
                        &mut self.chrome,
                        capture_style,
                    ));
                    #[cfg(feature = "orb-shell")]
                    elements.extend(self.desktop.elements(renderer));
                    elements.extend(self.livewall.elements(renderer, capture_style.frag_map));
                    elements.extend(self.wallpaper.background_elements(renderer, now));
                    screencopy::fulfil(renderer, output_size, &elements, background, captures);
                }
            }
            Backend::Drm(drm) => {
                let mut elements: Vec<ZoomElement> = Vec::new();
                if !self.cursor_hidden {
                    if let Some(cursors) = &mut self.cursors {
                        match cursors.elements(
                            drm.renderer(),
                            &self.cursor_status,
                            self.pointer_location,
                        ) {
                            Some(CursorElements::Surface(surface)) => {
                                elements.extend(
                                    surface
                                        .into_iter()
                                        .map(|part| ZoomElement::from(SceneElement::from(part))),
                                );
                            }
                            Some(CursorElements::Memory(image)) => {
                                elements.push(ZoomElement::from(SceneElement::from(image)));
                            }
                            None => {}
                        }
                    }
                }
                if self.lock.is_locked() {
                    elements.extend(
                        lock_elements(drm.renderer(), self.lock.surface())
                            .into_iter()
                            .map(ZoomElement::from),
                    );
                } else {
                    elements.extend(shell_elements!(self, drm.renderer(), now));
                    elements.extend(self.wallpaper.picker_elements(drm.renderer()));
                    elements.extend(
                        self.notifications
                            .elements(drm.renderer(), notification_origin, now)
                            .into_iter()
                            .map(|card| ZoomElement::from(SceneElement::from(card))),
                    );
                    // The Larry sidebar: under the notifications, over the windows.
                    #[cfg(feature = "larry")]
                    elements.extend(self.larry.elements(drm.renderer(), now));
                    elements.extend(scene_elements(
                        drm.renderer(),
                        &self.space,
                        &self.output,
                        &self.windows,
                        &snapshot,
                        &mut self.chrome,
                        style,
                    ));
                    #[cfg(feature = "orb-shell")]
                    elements.extend(self.desktop.elements(drm.renderer()));
                    elements.extend(self.livewall.elements(drm.renderer(), style.frag_map));
                    elements.extend(self.wallpaper.background_elements(drm.renderer(), now));
                }
                // A failed frame (for example while the session is being
                // switched away) is not fatal: the next change redraws.
                if let Err(error) = drm.render(&elements, background) {
                    tracing::warn!(%error, "frame dropped");
                }
                #[cfg(feature = "screencopy")]
                if !captures.is_empty() {
                    // The pointer is drawn by Veryon here, so a capture that
                    // asks for it gets the same cursor elements on top.
                    let cursor = captures.iter().any(screencopy::PendingCopy::overlay_cursor);
                    let mut capture: Vec<ZoomElement> = Vec::new();
                    if cursor && !self.cursor_hidden {
                        if let Some(cursors) = &mut self.cursors {
                            match cursors.elements(
                                drm.renderer(),
                                &self.cursor_status,
                                self.pointer_location,
                            ) {
                                Some(CursorElements::Surface(surface)) => {
                                    capture.extend(
                                        surface.into_iter().map(|part| {
                                            ZoomElement::from(SceneElement::from(part))
                                        }),
                                    );
                                }
                                Some(CursorElements::Memory(image)) => {
                                    capture.push(ZoomElement::from(SceneElement::from(image)));
                                }
                                None => {}
                            }
                        }
                    }
                    capture.extend(shell_elements!(self, drm.renderer(), now));
                    capture.extend(self.wallpaper.picker_elements(drm.renderer()));
                    capture.extend(
                        self.notifications
                            .elements(drm.renderer(), notification_origin, now)
                            .into_iter()
                            .map(|card| ZoomElement::from(SceneElement::from(card))),
                    );
                    // The Larry sidebar: under the notifications, over the windows.
                    #[cfg(feature = "larry")]
                    capture.extend(self.larry.elements(drm.renderer(), now));
                    capture.extend(scene_elements(
                        drm.renderer(),
                        &self.space,
                        &self.output,
                        &self.windows,
                        &snapshot,
                        &mut self.chrome,
                        capture_style,
                    ));
                    #[cfg(feature = "orb-shell")]
                    capture.extend(self.desktop.elements(drm.renderer()));
                    capture.extend(
                        self.livewall
                            .elements(drm.renderer(), capture_style.frag_map),
                    );
                    capture.extend(self.wallpaper.background_elements(drm.renderer(), now));
                    screencopy::fulfil(drm.renderer(), output_size, &capture, background, captures);
                }
            }
        }
        Ok(())
    }

    /// Size of the output in pixels.
    #[cfg(feature = "screencopy")]
    fn output_size(&self) -> smithay::utils::Size<i32, smithay::utils::Physical> {
        self.output
            .current_mode()
            .map(|mode| mode.size)
            .unwrap_or_default()
    }

    /// Redraw the whole output on the next frame: shader uniforms (corner
    /// radius, colours, dimming) change pixels the damage tracking cannot
    /// see.
    fn force_full_redraw(&mut self) {
        match &mut self.backend {
            #[cfg(feature = "headless")]
            Backend::Headless => {}
            #[cfg(feature = "nested")]
            Backend::Winit(_) => {
                if let Some(mode) = self.output.current_mode() {
                    self.damage_tracker =
                        OutputDamageTracker::new(mode.size, 1.0, Transform::Flipped180);
                }
            }
            Backend::Drm(drm) => drm.reset_buffers(),
        }
        self.needs_redraw = true;
    }

    fn send_frame_callbacks(&self) {
        let time = self.start.elapsed().as_millis() as u32;
        if let Some(surface) = self.lock.surface() {
            send_frames_surface_tree(surface, time);
        }
        for window in self.windows.values() {
            if let Some(toplevel) = window.toplevel() {
                send_frames_surface_and_popups(toplevel.wl_surface(), time);
            }
        }
        // Panels and other layer clients animate on frame callbacks too.
        let layers: Vec<_> = layer_map_for_output(&self.output)
            .layers()
            .cloned()
            .collect();
        for layer in layers {
            send_frames_surface_and_popups(layer.wl_surface(), time);
        }
    }
}

render_elements! {
    /// Everything a frame is made of: client surfaces (optionally clipped to
    /// rounded corners), shader-drawn decorations and solid fallback borders.
    pub SceneElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Rounded=RoundedSurface,
    Decoration=PixelShaderElement,
    Solid=SolidColorRenderElement,
    Cursor=MemoryRenderBufferRenderElement<GlesRenderer>,
    Wallpaper=wallpaper::Strip,
    Video=livewall::VideoElement,
}

render_elements! {
    /// A frame with the window zoom applied: panels, the lock surface and the
    /// pointer as they are, windows scaled around the zoom anchor.
    pub ZoomElement<=GlesRenderer>;
    Scene=SceneElement,
    Zoomed=smithay::backend::renderer::element::utils::RelocateRenderElement<
        smithay::backend::renderer::element::utils::RescaleRenderElement<SceneElement>,
    >,
}

/// Window decoration appearance for one frame: the active design with the
/// Material palette's colours.
#[derive(Debug, Clone, Copy)]
struct Style {
    design: Design,
    active: [f32; 4],
    inactive: [f32; 4],
    shadow: [f32; 4],
    /// Maps framebuffer rows to output rows for the clip shader (see
    /// [`Backend::frag_map`]).
    frag_map: [f32; 2],
    /// Camera offset (output pixels) and zoom, when the view is moved.
    zoom: Option<(Point<i32, smithay::utils::Physical>, f64)>,
}

impl Style {
    fn new(config: &Config, palette: &Palette, frag_map: [f32; 2]) -> Self {
        Self {
            design: config.theme.design(),
            active: palette.border_active_rgba(),
            inactive: palette.border_inactive_rgba(),
            shadow: palette.rgba("shadow").unwrap_or([0.0, 0.0, 0.0, 1.0]),
            frag_map,
            zoom: None,
        }
    }
}

/// Per-window decoration state kept across frames so unchanged decorations
/// cause no damage, plus the lazily compiled shaders.
#[derive(Debug, Default)]
struct Chrome {
    /// `None` until the first frame tries to compile; `Some(None)` when the
    /// driver rejected the shaders and square solid borders are used.
    shaders: Option<Option<Shaders>>,
    shaded: HashMap<WindowId, Decoration>,
    solid: HashMap<WindowId, [SolidColorBuffer; 4]>,
    /// Opacity of windows playing their open animation, for this frame.
    fades: HashMap<WindowId, f32>,
    /// Dynamic canvas windows: the frame each is laid out at, and the
    /// rectangle it is drawn scaled into this frame.
    orbit: HashMap<WindowId, RingScale>,
    /// Darkening layers of unfocused square windows (`dim_inactive`).
    dims: HashMap<WindowId, SolidColorBuffer>,
    /// Focused window of the last frame: with `dim_inactive` a focus change
    /// changes shader uniforms the damage tracker cannot see.
    last_focus: Option<WindowId>,
    /// The glass shell's title bars: what this frame shows, and each
    /// window's picture.
    #[cfg(feature = "orb-shell")]
    titles: Option<TitleFrame>,
    #[cfg(feature = "orb-shell")]
    bars: HashMap<WindowId, glass::titlebar::Bar>,
}

/// What the title bars show this frame.
#[cfg(feature = "orb-shell")]
#[derive(Debug)]
struct TitleFrame {
    colors: menu::Colors,
    titles: HashMap<WindowId, String>,
    /// The window whose buttons are under the pointer, and which button.
    hover: Option<(WindowId, glass::titlebar::Button)>,
    /// Fluent's buttons at the right end instead of round ones at the left.
    fluent: bool,
}

impl Chrome {
    fn shaders(&mut self, renderer: &mut GlesRenderer) -> Option<Shaders> {
        self.shaders
            .get_or_insert_with(|| match Shaders::compile(renderer) {
                Ok(shaders) => Some(shaders),
                Err(error) => {
                    tracing::warn!(%error, "decoration shaders unavailable, using square borders");
                    None
                }
            })
            .clone()
    }

    fn forget_hidden(&mut self, snapshot: &Snapshot) {
        self.shaded
            .retain(|id, _| snapshot.placement_of(*id).is_some());
        self.solid
            .retain(|id, _| snapshot.placement_of(*id).is_some());
        self.dims
            .retain(|id, _| snapshot.placement_of(*id).is_some());
        #[cfg(feature = "orb-shell")]
        self.bars
            .retain(|id, _| snapshot.placement_of(*id).is_some());
    }

    /// The height of the title bar over this window (0: none).
    fn bar_height(&self, placement: Option<veryon_core::PlacementInfo>) -> i32 {
        #[cfg(feature = "orb-shell")]
        if self.titles.is_some() && placement.is_some_and(|placement| !placement.fullscreen) {
            return glass::titlebar::HEIGHT;
        }
        let _ = placement;
        0
    }
}

/// Each window the switcher shows, drawn live and scaled into its box.
#[cfg(feature = "orb-shell")]
fn switcher_thumbnails(
    renderer: &mut GlesRenderer,
    windows: &HashMap<WindowId, Window>,
    thumbnails: Vec<(u64, crate::ui::kit::Rect, f32)>,
) -> Vec<ZoomElement> {
    let mut elements = Vec::new();
    for (id, rect, alpha) in thumbnails {
        let Some(window) = windows.get(&WindowId(id)) else {
            continue;
        };
        let Some(toplevel) = window.toplevel() else {
            continue;
        };
        let geometry = window.geometry();
        if geometry.size.w <= 0 || geometry.size.h <= 0 {
            continue;
        }
        let scale = f64::from(rect.w) / f64::from(geometry.size.w);
        // The window's own shadow and borders sit outside its geometry.
        let location = Point::<f64, smithay::utils::Physical>::from((
            f64::from(rect.x) - f64::from(geometry.loc.x) * scale,
            f64::from(rect.y) - f64::from(geometry.loc.y) * scale,
        ))
        .to_i32_round();
        elements.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                toplevel.wl_surface(),
                location,
                Scale::from(scale),
                alpha,
                Kind::Unspecified,
            )
            .into_iter()
            .map(|element| ZoomElement::from(SceneElement::from(element))),
        );
    }
    elements
}

/// The lock screen: only the lock client's surface, at the output origin.
/// Without one yet, the frame is just the black background.
fn lock_elements(renderer: &mut GlesRenderer, surface: Option<&WlSurface>) -> Vec<SceneElement> {
    let Some(surface) = surface else {
        return Vec::new();
    };
    render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        surface,
        (0, 0),
        Scale::from(1.0),
        1.0,
        Kind::Unspecified,
    )
    .into_iter()
    .map(SceneElement::from)
    .collect()
}

/// A dynamic canvas window drawn scaled: the frame it is laid out at, and
/// the unrounded `[x, y, w, h]` it is drawn into.
type RingScale = (Rect, [f64; 4]);

/// Build the frame's render elements front to back: overlay and top layer
/// surfaces, then windows from the top of the stack down, each followed by
/// its decoration, then bottom and background layer surfaces. While a window
/// is fullscreen the top layer moves below the windows.
///
/// A window's popups are drawn unclipped in front of it; its own surface tree
/// is clipped to rounded corners when the design asks for them. The output is
/// unscaled (scale 1.0), so logical and physical coordinates coincide.
fn scene_elements(
    renderer: &mut GlesRenderer,
    space: &Space<Window>,
    output: &Output,
    windows: &HashMap<WindowId, Window>,
    snapshot: &Snapshot,
    chrome: &mut Chrome,
    style: Style,
) -> Vec<ZoomElement> {
    let zoom = style.zoom;
    let scale = Scale::from(1.0);
    let mut elements = Vec::new();
    let map = layer_map_for_output(output);
    let push_layers =
        |elements: &mut Vec<SceneElement>, layer: Layer, renderer: &mut GlesRenderer| {
            for surface in map.layers_on(layer).rev() {
                if let Some(geometry) = map.layer_geometry(surface) {
                    elements.extend(
                        surface
                            .render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                                renderer,
                                geometry.loc.to_physical_precise_round(1.0),
                                scale,
                                1.0,
                            )
                            .into_iter()
                            .map(SceneElement::from),
                    );
                }
            }
        };
    // A fullscreen window covers bars on the top layer; only overlays (OSDs,
    // lock screens) stay in front of it.
    let fullscreen = snapshot
        .placements
        .iter()
        .any(|placement| placement.fullscreen);
    push_layers(&mut elements, Layer::Overlay, renderer);
    if !fullscreen {
        push_layers(&mut elements, Layer::Top, renderer);
    }
    let windows_start = elements.len();

    let design = style.design;
    // The lite build never compiles the GLSL decorations and draws square
    // solid borders, the same fallback used when a driver rejects them.
    // Shader decorations place their edges in absolute pixels, which a zoom
    // would misalign: zoomed windows get plain borders.
    let shaders = if cfg!(feature = "fancy-decorations") && design.needs_shader() && zoom.is_none()
    {
        chrome.shaders(renderer)
    } else {
        None
    };

    // Where each window's elements start, and for a dynamic canvas window
    // drawn scaled, its frame and the rectangle it is drawn into.
    let mut ring: Vec<(usize, Option<RingScale>)> = Vec::new();
    // `Space::elements` yields bottom to top; elements are drawn front first.
    let stacked: Vec<&Window> = space.elements().collect();
    for window in stacked.into_iter().rev() {
        let Some(location) = space.element_location(window) else {
            continue;
        };
        let id = windows
            .iter()
            .find(|(_, candidate)| *candidate == window)
            .map(|(id, _)| *id);
        let scaled =
            id.and_then(|id| chrome.orbit.get(&id))
                .copied()
                .filter(|(frame, [x, y, w, h])| {
                    [
                        f64::from(frame.x),
                        f64::from(frame.y),
                        f64::from(frame.w),
                        f64::from(frame.h),
                    ] != [*x, *y, *w, *h]
                });
        if scaled.is_some_and(|(_, [_, _, w, h])| {
            w < f64::from(veryon_core::orbit::VISIBLE_WIDTH)
                || h < f64::from(veryon_core::orbit::VISIBLE_WIDTH)
        }) {
            continue;
        }
        ring.push((elements.len(), scaled));
        // Shader decorations and rounded clips work in absolute pixels: a
        // scaled window gets plain borders, as the camera zoom does.
        let shaders = shaders.as_ref().filter(|_| scaled.is_none());
        let placement = id.and_then(|id| snapshot.placement_of(id));
        let focused = id.is_some() && snapshot.focused == id;
        let fullscreen = placement.is_some_and(|placement| placement.fullscreen);
        let mut alpha = placement.map_or(1.0, |placement| placement.opacity.clamp(0.0, 1.0));
        if !focused && !fullscreen {
            alpha *= design.inactive_opacity;
        }
        let dim = if !focused && !fullscreen && placement.is_some() {
            design.dim_inactive
        } else {
            0.0
        };
        if let Some(fade) = id.and_then(|id| chrome.fades.get(&id)) {
            alpha *= fade;
        }
        let geometry = window.geometry();
        let origin = (location - geometry.loc).to_physical_precise_round(1.0);
        let window_rect = Rectangle::new(location, geometry.size);

        match (shaders, window.toplevel()) {
            (Some(shaders), Some(toplevel)) if design.corner_radius > 0 && !fullscreen => {
                let surface = toplevel.wl_surface();
                for (popup, offset) in PopupManager::popups_for_surface(surface) {
                    let popup_origin = origin
                        + (geometry.loc + offset - popup.geometry().loc)
                            .to_physical_precise_round(1.0);
                    elements.extend(
                        render_elements_from_surface_tree::<
                            _,
                            WaylandSurfaceRenderElement<GlesRenderer>,
                        >(
                            renderer,
                            popup.wl_surface(),
                            popup_origin,
                            scale,
                            alpha,
                            Kind::Unspecified,
                        )
                        .into_iter()
                        .map(SceneElement::from),
                    );
                }
                let clip = window_rect.to_physical_precise_round(1.0);
                elements.extend(
                    render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                        renderer,
                        surface,
                        origin,
                        scale,
                        alpha,
                        Kind::Unspecified,
                    )
                    .into_iter()
                    .map(|element| {
                        SceneElement::from(shaders.rounded(
                            element,
                            clip,
                            design.corner_radius as f32,
                            style.frag_map,
                            dim,
                        ))
                    }),
                );
            }
            _ => {
                // Square windows are darkened by a translucent black layer
                // drawn in front of them.
                if let Some(id) = id.filter(|_| dim > 0.0) {
                    let buffer = chrome
                        .dims
                        .entry(id)
                        .or_insert_with(|| SolidColorBuffer::new((0, 0), [0.0; 4]));
                    buffer.update(window_rect.size, [0.0, 0.0, 0.0, dim * alpha]);
                    elements.push(SceneElement::from(SolidColorRenderElement::from_buffer(
                        buffer,
                        window_rect.loc.to_physical_precise_round(1.0),
                        scale,
                        1.0,
                        Kind::Unspecified,
                    )));
                }
                elements.extend(
                    window
                        .render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(
                            renderer, origin, scale, alpha,
                        )
                        .into_iter()
                        .map(SceneElement::from),
                );
            }
        }

        let Some(id) = id.filter(|_| placement.is_some() && !fullscreen) else {
            continue;
        };
        // The title bar sits above the window, behind it (it runs on under
        // the window's rounded top corners); the frame and shadow go around
        // both.
        let bar = chrome.bar_height(placement);
        #[cfg(feature = "orb-shell")]
        if bar > 0 {
            let radius = if shaders.is_some() {
                design.corner_radius
            } else {
                0
            };
            if let Some(frame) = &chrome.titles {
                let title = frame.titles.get(&id).map_or("", String::as_str);
                let hover = frame
                    .hover
                    .filter(|(window, _)| *window == id)
                    .map(|(_, button)| button);
                let buffer = chrome.bars.entry(id).or_default().buffer(
                    geometry.size.w,
                    radius,
                    title,
                    focused,
                    hover,
                    frame.fluent,
                    &frame.colors,
                );
                let at = Point::<i32, Logical>::from((location.x, location.y - bar));
                if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    at.to_f64().to_physical(1.0),
                    buffer,
                    Some(alpha),
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    elements.push(SceneElement::from(element));
                }
            }
        }
        let window_rect = Rectangle::new(
            (location.x, location.y - bar).into(),
            (geometry.size.w, geometry.size.h + bar).into(),
        );
        let mut border = if focused {
            style.active
        } else {
            style.inactive
        };
        border[3] *= alpha;

        if let Some(shaders) = shaders {
            let mut shadow = if design.glow && focused {
                style.active
            } else {
                style.shadow
            };
            shadow[3] = design.shadow_opacity * alpha;
            let params = DecorationParams {
                window: window_rect,
                radius: design.corner_radius,
                border_width: design.border_width,
                border_color: border,
                shadow_color: shadow,
                shadow_size: design.shadow_size,
                shadow_offset: design.shadow_offset,
                frag_map: style.frag_map,
            };
            let decoration = chrome
                .shaded
                .entry(id)
                .or_insert_with(|| Decoration::new(shaders.decoration_program(), params));
            decoration.update(params);
            elements.push(SceneElement::from(decoration.element()));
            continue;
        }

        if design.border_width <= 0 {
            continue;
        }
        let (x, y, w, h, b) = (
            location.x,
            location.y - bar,
            geometry.size.w,
            geometry.size.h + bar,
            design.border_width,
        );
        // Top, bottom, left, right: the frame sits just outside the window.
        let sides = [
            (x - b, y - b, w + 2 * b, b),
            (x - b, y + h, w + 2 * b, b),
            (x - b, y, b, h),
            (x + w, y, b, h),
        ];
        let buffers = chrome
            .solid
            .entry(id)
            .or_insert_with(|| std::array::from_fn(|_| SolidColorBuffer::new((0, 0), [0.0; 4])));
        for (buffer, (sx, sy, sw, sh)) in buffers.iter_mut().zip(sides) {
            buffer.update((sw, sh), border);
            elements.push(SceneElement::from(SolidColorRenderElement::from_buffer(
                buffer,
                (sx, sy),
                scale,
                1.0,
                Kind::Unspecified,
            )));
        }
    }
    chrome.forget_hidden(snapshot);
    let windows_end = elements.len();

    if fullscreen {
        push_layers(&mut elements, Layer::Top, renderer);
    }
    push_layers(&mut elements, Layer::Bottom, renderer);
    push_layers(&mut elements, Layer::Background, renderer);
    // The dynamic canvas window each element belongs to, scaled from its
    // frame's corner into the rectangle it is drawn in.
    let ring_scale = |index: usize| -> Option<RingScale> {
        if !(windows_start..windows_end).contains(&index) {
            return None;
        }
        let at = ring.partition_point(|(start, _)| *start <= index);
        ring.get(at.checked_sub(1)?)?.1
    };
    elements
        .into_iter()
        .enumerate()
        .map(|(index, element)| match (ring_scale(index), zoom) {
            (Some((frame, [x, y, w, _])), _) => {
                use smithay::backend::renderer::element::utils::{
                    Relocate, RelocateRenderElement, RescaleRenderElement,
                };
                // The scale is exact; only the position is whole pixels.
                let factor = w / f64::from(frame.w.max(1));
                let origin = Point::<i32, smithay::utils::Physical>::from((frame.x, frame.y));
                ZoomElement::from(RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(element, origin, Scale::from(factor)),
                    (
                        (x - f64::from(frame.x)).round() as i32,
                        (y - f64::from(frame.y)).round() as i32,
                    ),
                    Relocate::Relative,
                ))
            }
            (None, Some((offset, factor))) if (windows_start..windows_end).contains(&index) => {
                use smithay::backend::renderer::element::utils::{
                    Relocate, RelocateRenderElement, RescaleRenderElement,
                };
                ZoomElement::from(RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(element, (0, 0).into(), Scale::from(factor)),
                    offset,
                    Relocate::Relative,
                ))
            }
            _ => ZoomElement::from(element),
        })
        .collect()
}

/// The action bound to a key press. The unmodified (level 1) symbol is used,
/// preferring a Latin layout, so `super+shift+1` matches the `1` key instead
/// of `exclam`, `alt+shift+tab` matches `tab` instead of `iso_left_tab`, and
/// bindings keep working on non-Latin layouts. A chord written with the typed
/// symbol (`super+shift+plus`, as before raw symbols were used) still matches
/// when no binding uses the unshifted key.
fn binding_for(
    config: &Config,
    modifiers: Modifiers,
    raw: Option<xkb::Keysym>,
    modified: xkb::Keysym,
) -> Option<Action> {
    raw.into_iter()
        .chain(std::iter::once(modified))
        .find_map(|sym| config.lookup(modifiers, &keysym_name(sym)))
        .cloned()
}

/// Modification times of every file the configuration comes from. Before a
/// file exists (defaults in use) only the main path is watched.
#[cfg(feature = "config-watch")]
fn config_stamp(path: &std::path::Path, sources: &[PathBuf]) -> Vec<Option<std::time::SystemTime>> {
    if sources.is_empty() {
        return vec![config_modified(path)];
    }
    sources
        .iter()
        .map(|source| config_modified(source))
        .collect()
}

/// Modification time of the configuration file, `None` when it is absent.
#[cfg(feature = "config-watch")]
fn config_modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

/// Lowercase keysym name, the form binding chords are stored in.
fn keysym_name(sym: xkb::Keysym) -> String {
    xkb::keysym_get_name(sym).to_ascii_lowercase()
}

/// Whole wheel-binding steps in one axis event, carrying the remainder in
/// `travel` (measured in steps). A wheel step is a notch (120 in `v120`
/// units), a touchpad step is [`WHEEL_STEP_PIXELS`] of scrolling. High
/// resolution wheels report fractions of a notch per event, so rounding each
/// event on its own would either never fire or fire at half a notch.
fn wheel_steps(travel: &mut f64, v120: Option<f64>, amount: Option<f64>) -> i32 {
    let delta = match (v120, amount) {
        (Some(v120), _) => v120 / 120.0,
        (None, Some(amount)) => amount / WHEEL_STEP_PIXELS,
        (None, None) => return 0,
    };
    *travel += delta;
    // Tolerate float noise: 8 × 0.125 must be exactly one step.
    let steps = (*travel + travel.signum() * 1e-9).trunc();
    *travel -= steps;
    if travel.abs() < 1e-9 {
        *travel = 0.0;
    }
    steps as i32
}

/// Discrete and continuous scroll amounts for one axis of a pointer-axis
/// event: the `v120` value (120 per wheel notch) and the scroll distance.
fn axis_values(v120: Option<f64>, amount: Option<f64>) -> (Option<i32>, Option<f64>) {
    match v120 {
        // Smithay expects the raw v120 value, not a notch count: passing
        // notches made every wheel click 1/120 of a step for clients.
        Some(v120) => (
            Some(v120.round() as i32),
            Some(v120 / 120.0 * AXIS_STEP_PIXELS),
        ),
        None => (None, amount),
    }
}

/// Wait for a child on a small background thread. A dropped `Child` is never
/// waited for, so every exited application stayed a zombie process until the
/// compositor itself exited.
pub(crate) fn reap(mut child: std::process::Child) {
    let reaper = std::thread::Builder::new()
        .name("veryon-reaper".to_string())
        .stack_size(64 * 1024)
        .spawn(move || {
            let _ = child.wait();
        });
    if let Err(error) = reaper {
        tracing::warn!(%error, "could not start a thread to reap a child process");
    }
}

/// The XKB keymap `[input]` asks for. Empty fields defer to libxkbcommon's
/// defaults and its `XKB_DEFAULT_*` environment variables.
fn xkb_config(input: &InputConfig) -> XkbConfig<'_> {
    XkbConfig {
        rules: "",
        model: &input.keyboard_model,
        layout: &input.keyboard_layout,
        variant: &input.keyboard_variant,
        options: input.options(),
    }
}

/// The keymap to compile: `[input]` when it sets one; else the
/// `XKB_DEFAULT_*` environment, which libxkbcommon reads itself; else the
/// system layout from `localectl`. A TTY login has no `XKB_DEFAULT_*`, so
/// without the last step a Brazilian keyboard would start as `us`.
fn effective_keymap(input: &InputConfig) -> InputConfig {
    let env_sets_keymap = [
        "XKB_DEFAULT_LAYOUT",
        "XKB_DEFAULT_MODEL",
        "XKB_DEFAULT_VARIANT",
        "XKB_DEFAULT_OPTIONS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if !input.keymap_unset() || env_sets_keymap {
        return input.clone();
    }
    match std::fs::read_to_string(veryon_core::input::SYSTEM_KEYMAP_FILE) {
        Ok(text) => input.with_system_keymap(&text),
        Err(_) => input.clone(),
    }
}

/// Key repeat as `(delay ms, rate per second)` for the seat. Both fit in
/// `i32` after validation.
fn repeat_info(input: &InputConfig) -> (i32, i32) {
    (
        i32::try_from(input.repeat_delay).unwrap_or(200),
        i32::try_from(input.repeat_rate).unwrap_or(25),
    )
}

/// Whether `program` is an executable file in a `PATH` directory.
pub(crate) fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(program))
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    })
}

/// Environment every child process gets on top of the compositor's own:
/// `WAYLAND_DISPLAY` naming Veryon's socket and, in a standalone session,
/// the session type and desktop name. Set once at startup.
///
/// Children get it per `Command` instead of through `std::env::set_var`:
/// by the time the socket name is known, the nested backend and the GPU
/// driver may already run threads that read the environment, and writing
/// it then is undefined behaviour in libc.
static CHILD_ENV: std::sync::OnceLock<Vec<(std::ffi::OsString, std::ffi::OsString)>> =
    std::sync::OnceLock::new();

/// Record the environment for child processes. Only the first call counts.
pub(crate) fn set_child_env(vars: Vec<(std::ffi::OsString, std::ffi::OsString)>) {
    let _ = CHILD_ENV.set(vars);
}

/// A command for a child process, with [`CHILD_ENV`] applied.
pub(crate) fn child_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    if let Some(vars) = CHILD_ENV.get() {
        command.envs(vars.iter().map(|(key, value)| (key, value)));
    }
    command
}

/// The first installed app launcher, ready to run: fuzzel in the theme's
/// colours, otherwise wofi, rofi or bemenu showing desktop applications.
fn default_launcher(palette: &Palette) -> Option<std::process::Command> {
    if on_path("fuzzel") {
        let colour = |role: &str, alpha: &str| {
            let hex = palette
                .roles
                .get(role)
                .map(|hex| hex.trim_start_matches('#').to_string())
                .unwrap_or_else(|| "888888".to_string());
            format!("{hex}{alpha}")
        };
        let mut command = child_command("fuzzel");
        command
            .arg(format!(
                "--background-color={}",
                colour("surface_container", "f2")
            ))
            .arg(format!("--text-color={}", colour("on_surface", "ff")))
            .arg(format!("--prompt-color={}", colour("primary", "ff")))
            .arg(format!("--input-color={}", colour("on_surface", "ff")))
            .arg(format!("--match-color={}", colour("primary", "ff")))
            .arg(format!(
                "--selection-color={}",
                colour("secondary_container", "ff")
            ))
            .arg(format!(
                "--selection-text-color={}",
                colour("on_secondary_container", "ff")
            ))
            .arg(format!(
                "--selection-match-color={}",
                colour("primary", "ff")
            ))
            .arg(format!("--border-color={}", colour("primary", "ff")))
            .arg("--border-width=2")
            .arg("--border-radius=14")
            .arg("--lines=10")
            .arg("--width=36");
        return Some(command);
    }
    let fallbacks: [(&str, &[&str]); 3] = [
        ("wofi", &["--show", "drun"]),
        ("rofi", &["-show", "drun"]),
        ("bemenu-run", &[]),
    ];
    fallbacks
        .iter()
        .find(|(program, _)| on_path(program))
        .map(|(program, args)| {
            let mut command = child_command(program);
            command.args(*args);
            command
        })
}

/// Run a shell command, returning the child's process id.
/// The program a simple shell command runs, when it is not installed
/// (`spawn veryon-settings` in an edition without the settings app). Commands
/// using shell syntax beyond words and `VAR=value` prefixes are not checked.
fn missing_program(command: &str) -> Option<String> {
    if command.contains(|c: char| "|&;<>()$`\\\"'*?[]{}~".contains(c)) {
        return None;
    }
    let program = command
        .split_whitespace()
        .find(|word| !(word.contains('=') && !word.starts_with('=')))?;
    if matches!(program, "exec" | "env" | "command" | "nohup" | "setsid") {
        return None;
    }
    let found = if program.contains('/') {
        std::path::Path::new(program).is_file()
    } else {
        on_path(program)
    };
    (!found).then(|| program.to_string())
}

fn spawn(command: &str) -> Option<u32> {
    match child_command("sh").arg("-c").arg(command).spawn() {
        Ok(child) => {
            tracing::info!(command, "spawned command");
            let pid = child.id();
            reap(child);
            Some(pid)
        }
        Err(error) => {
            tracing::error!(%error, command, "could not spawn command");
            None
        }
    }
}

/// Whether a surface has a buffer attached, i.e. is mapped. Layer surfaces
/// unmap by committing a null buffer without being destroyed.
fn has_buffer(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false)
}

/// Deliver frame callbacks to a toplevel or layer surface tree and to its
/// popups, which are separate surface trees.
fn send_frames_surface_and_popups(surface: &WlSurface, time: u32) {
    send_frames_surface_tree(surface, time);
    for (popup, _) in PopupManager::popups_for_surface(surface) {
        send_frames_surface_tree(popup.wl_surface(), time);
    }
}

/// Deliver `wl_surface.frame` callbacks for a surface tree.
fn send_frames_surface_tree(surface: &WlSurface, time: u32) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surface, states, &()| {
            for callback in states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, &()| true,
    );
}

impl CompositorHandler for Veryon {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        let state = client
            .get_data::<ClientState>()
            .expect("client was created by Veryon");
        &state.compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);

        if let Some(layer) = self
            .space
            .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
        {
            // A commit can change anchors, size, exclusive zone or keyboard
            // interactivity, and attaching or dropping a buffer maps or
            // unmaps the surface: re-arrange, retile and move the keyboard.
            self.arrange_layers();
            // The protocol wants the first configure in reply to the initial
            // commit, when the client has set its size and anchors.
            let initial_configure_sent = with_states(surface, |states| {
                states
                    .data_map
                    .get::<LayerSurfaceData>()
                    .map(|data| {
                        data.lock()
                            .expect("layer surface attributes are not poisoned")
                            .initial_configure_sent
                    })
                    .unwrap_or(true)
            });
            if !initial_configure_sent {
                layer.layer_surface().send_configure();
            }
            self.sync_keyboard_focus();
            self.needs_redraw = true;
            return;
        }
        self.popup_manager.commit(surface);
        // A popup may not attach a buffer before its first configure, and
        // nothing else sends one: without this, menus never appear.
        if let Some(PopupKind::Xdg(popup)) = self.popup_manager.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                if let Err(error) = popup.send_configure() {
                    tracing::warn!(?error, "could not configure a popup");
                }
            }
        }

        let mut committed = None;
        for (id, window) in &self.windows {
            if window
                .toplevel()
                .map(|toplevel| toplevel.wl_surface() == surface)
                .unwrap_or(false)
            {
                window.on_commit();
                committed = Some(*id);
            }
        }

        if let Some(id) = committed {
            self.sync_identity(id);
            // `sync_layout` only configures windows that have a placement; one
            // opened behind a fullscreen window has none yet, and a client
            // may not draw before its first configure.
            if let Some(toplevel) = self.windows.get(&id).and_then(Window::toplevel) {
                if !toplevel.is_initial_configure_sent() {
                    toplevel.send_configure();
                }
            }
        }

        self.needs_redraw = true;
    }
}

impl smithay::wayland::output::OutputHandler for Veryon {
    fn output_bound(&mut self, _output: Output, _wl_output: wl_output::WlOutput) {}
}

impl BufferHandler for Veryon {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Veryon {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SelectionHandler for Veryon {
    /// The text Veryon put on the clipboard (from the history).
    type SelectionUserData = std::sync::Arc<str>;

    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: Seat<Self>,
    ) {
        #[cfg(feature = "orb-shell")]
        if ty == smithay::wayland::selection::SelectionTarget::Clipboard
            && source.is_some_and(|source| clipboard::worth_keeping(&source.mime_types()))
        {
            self.clipboard_changed = true;
        }
        #[cfg(not(feature = "orb-shell"))]
        let _ = (ty, source);
    }

    /// An app pastes what Veryon put on the clipboard: written on a thread,
    /// so a slow reader never holds up the compositor.
    fn send_selection(
        &mut self,
        _ty: smithay::wayland::selection::SelectionTarget,
        _mime_type: String,
        fd: std::os::unix::io::OwnedFd,
        _seat: Seat<Self>,
        text: &Self::SelectionUserData,
    ) {
        let text = text.clone();
        let spawned = std::thread::Builder::new()
            .name("veryon-paste".into())
            .spawn(move || {
                use std::io::Write;
                let mut file = std::fs::File::from(fd);
                let _ = file.write_all(text.as_bytes());
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "no thread to hand over the clipboard");
        }
    }
}

impl DataDeviceHandler for Veryon {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl PrimarySelectionHandler for Veryon {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl ClientDndGrabHandler for Veryon {}

impl ServerDndGrabHandler for Veryon {
    fn send(&mut self, _mime_type: String, _fd: std::os::unix::io::OwnedFd, _seat: Seat<Self>) {}
}

impl SeatHandler for Veryon {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// The clipboard and the primary selection follow the keyboard: the
    /// newly focused client is offered the current selections, so it can
    /// paste what another application copied.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client.clone());
        set_primary_focus(&self.display_handle, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        // Nested, the host draws the pointer and this is not shown.
        self.cursor_status = image;
        if self.backend.draws_cursor() {
            self.needs_redraw = true;
        }
    }
}

impl XdgShellHandler for Veryon {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface);
        let id = self.wm.create_window(NewWindow::default());
        self.windows.insert(id, window);
        // A new window takes the keyboard from a layer focused on demand,
        // but not from an exclusive one such as an open launcher.
        self.layer_focus = None;
        self.sync_layout();
        self.sync_focus();
        self.needs_redraw = true;
        tracing::debug!(window = id.0, "mapped a new toplevel");
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        if self
            .popup_manager
            .track_popup(PopupKind::Xdg(surface))
            .is_err()
        {
            tracing::warn!("could not track a popup surface");
        }
    }

    /// A menu asks for the keyboard and pointer (`xdg_popup.grab`): keys go
    /// to it, and a click outside its chain of popups dismisses it.
    fn grab(&mut self, surface: PopupSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let seat = self._seat.clone();
        let Ok(mut grab) = self.popup_manager.grab_popup(root, kind, &seat, serial) else {
            return;
        };
        // Only a grab tied to the input that opened the menu (or to the
        // menu's parent grab) is honoured; anything else would let a client
        // grab input whenever it likes.
        let tied = |has_grab: &dyn Fn(Serial) -> bool| {
            has_grab(serial) || has_grab(grab.previous_serial().unwrap_or(serial))
        };
        let keyboard = self.keyboard.clone();
        if keyboard.is_grabbed() && !tied(&|serial| keyboard.has_grab(serial)) {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        let pointer = self.pointer.clone();
        if pointer.is_grabbed() && !tied(&|serial| pointer.has_grab(serial)) {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        keyboard.set_focus(self, grab.current_grab(), serial);
        keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
    }

    fn reposition_request(
        &mut self,
        _surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
        tracing::debug!("popup reposition request ignored");
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let id = self
            .windows
            .iter()
            .find(|(_, window)| window.toplevel() == Some(&surface))
            .map(|(id, _)| *id);

        if let Some(id) = id {
            if let Some(window) = self.windows.remove(&id) {
                self.space.unmap_elem(&window);
            }
            self.mapped.remove(&id);
            self.configured.remove(&id);
            self.animations.remove(&id);
            self.opening.remove(&id);
            self.grab = self.grab.filter(|grab| grab.kind.window() != id);
            self.wm.remove_window(id);
            self.sync_layout();
            self.sync_focus();
            self.needs_redraw = true;
            tracing::debug!(window = id.0, "window destroyed");
        }
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.popup_manager.cleanup();
        // A menu holding a grab ends it when it goes away; moving the focus
        // is what lets the grab notice and hand the keyboard back.
        self.sync_keyboard_focus();
        self.needs_redraw = true;
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        self.client_grab(&surface, serial, None);
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        self.client_grab(&surface, serial, Some(xdg_edges(edges)));
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<wl_output::WlOutput>,
    ) {
        self.client_fullscreen(&surface, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.client_fullscreen(&surface, false);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.client_maximize(&surface, true);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.client_maximize(&surface, false);
    }
}

impl WlrLayerShellHandler for Veryon {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<wl_output::WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        // Nested mode has exactly one output, so a surface that asks for any
        // other output is mapped here instead of being dropped.
        let output = output
            .as_ref()
            .and_then(Output::from_resource)
            .filter(|output| *output == self.output)
            .unwrap_or_else(|| self.output.clone());
        let layer_surface = DesktopLayerSurface::new(surface, namespace);
        if layer_map_for_output(&output)
            .map_layer(&layer_surface)
            .is_err()
        {
            tracing::warn!("could not map a layer surface");
            return;
        }
        // The initial configure is sent when the client's initial commit
        // arrives (see `commit`), once its size and anchors are known.
        self.needs_redraw = true;
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let doomed = layer_map_for_output(&self.output)
            .layers()
            .find(|layer| layer.layer_surface() == &surface)
            .cloned();
        if let Some(layer) = doomed {
            layer_map_for_output(&self.output).unmap_layer(&layer);
            if self.layer_focus.as_ref() == Some(layer.wl_surface()) {
                self.layer_focus = None;
            }
            // A panel going away gives its exclusive zone back to windows; a
            // launcher going away gives the keyboard back to the focused
            // window.
            self.arrange_layers();
            self.sync_keyboard_focus();
            self.needs_redraw = true;
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        if self
            .popup_manager
            .track_popup(PopupKind::Xdg(popup))
            .is_err()
        {
            tracing::warn!("could not track a layer popup");
        }
    }
}

smithay::delegate_layer_shell!(Veryon);

impl SessionLockHandler for Veryon {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        self.lock = LockState::Locked {
            confirm: Some(confirmation),
            surface: None,
        };
        // Grabs and on-demand layer focus belong to the unlocked desktop.
        self.grab = None;
        self.layer_focus = None;
        self.sync_keyboard_focus();
        self.force_full_redraw();
    }

    fn unlock(&mut self) {
        self.lock = LockState::Unlocked;
        tracing::info!("session unlocked");
        self.sync_focus();
        self.force_full_redraw();
    }

    fn new_surface(&mut self, surface: LockSurface, _output: wl_output::WlOutput) {
        let size = self.output_logical_size();
        let LockState::Locked {
            surface: lock_surface,
            ..
        } = &mut self.lock
        else {
            return;
        };
        surface.with_pending_state(|state| {
            state.size = Some((size.w.max(1) as u32, size.h.max(1) as u32).into());
        });
        surface.send_configure();
        *lock_surface = Some(surface);
        self.sync_keyboard_focus();
        self.needs_redraw = true;
    }
}

smithay::delegate_session_lock!(Veryon);

impl IdleNotifierHandler for Veryon {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_notifier_state
    }
}

smithay::delegate_idle_notify!(Veryon);

/// A surface asking to keep the session awake (a playing video) stops the
/// idle timers of `swayidle` until it lets go or goes away.
impl IdleInhibitHandler for Veryon {
    fn inhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.insert(surface);
        self.idle_notifier_state.set_is_inhibited(true);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.remove(&surface);
        self.idle_inhibitors.retain(Resource::is_alive);
        self.idle_notifier_state
            .set_is_inhibited(!self.idle_inhibitors.is_empty());
    }
}

smithay::delegate_idle_inhibit!(Veryon);

impl DmabufHandler for Veryon {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// A client offers a GPU buffer: accept it only if the renderer can
    /// actually import it, so a bad buffer fails at creation instead of
    /// leaving a window that never draws.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let imported = self
            .backend
            .renderer()
            .is_some_and(|renderer| renderer.import_dmabuf(&dmabuf, None).is_ok());
        if imported {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

smithay::delegate_dmabuf!(Veryon);

/// Every toplevel gets server-side decorations: Veryon draws its own borders,
/// shadows and rounded corners, and client title bars would sit inside them.
impl XdgDecorationHandler for Veryon {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        set_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        set_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        set_server_side(&toplevel);
    }
}

fn set_server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(DecorationMode::ServerSide);
    });
    // Before the initial configure the mode simply rides along with it.
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

smithay::delegate_xdg_decoration!(Veryon);
smithay::delegate_compositor!(Veryon);
smithay::delegate_xdg_shell!(Veryon);
smithay::delegate_shm!(Veryon);
smithay::delegate_seat!(Veryon);
smithay::delegate_data_device!(Veryon);
smithay::delegate_primary_selection!(Veryon);
smithay::delegate_viewporter!(Veryon);

/// How long an activation token stays valid. Long enough for an app to
/// start, short enough that a stale token cannot steal focus later.
const ACTIVATION_TOKEN_LIFETIME: Duration = Duration::from_secs(10);

impl smithay::wayland::xdg_activation::XdgActivationHandler for Veryon {
    fn activation_state(&mut self) -> &mut smithay::wayland::xdg_activation::XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(
        &mut self,
        token: smithay::wayland::xdg_activation::XdgActivationToken,
        token_data: smithay::wayland::xdg_activation::XdgActivationTokenData,
        surface: WlSurface,
    ) {
        self.activation_state.remove_token(&token);
        if token_data.timestamp.elapsed() > ACTIVATION_TOKEN_LIFETIME || self.lock.is_locked() {
            return;
        }
        let Some(id) = self
            .windows
            .iter()
            .find(|(_, window)| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == &surface)
            })
            .map(|(id, _)| *id)
        else {
            return;
        };
        // Activation may switch to the window's workspace, like a click on
        // a taskbar entry.
        if self.wm.focus_window(id) {
            self.sync_layout();
            self.sync_focus();
            self.needs_redraw = true;
        }
    }
}
smithay::delegate_xdg_activation!(Veryon);

impl smithay::wayland::fractional_scale::FractionalScaleHandler for Veryon {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // Outputs are unscaled; say so instead of leaving clients guessing.
        with_states(&surface, |states| {
            smithay::wayland::fractional_scale::with_fractional_scale(states, |scale| {
                scale.set_preferred_scale(1.0);
            });
        });
    }
}
smithay::delegate_fractional_scale!(Veryon);
smithay::delegate_pointer_gestures!(Veryon);
smithay::delegate_relative_pointer!(Veryon);

impl smithay::wayland::pointer_constraints::PointerConstraintsHandler for Veryon {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // A game asking while the pointer is already over it gets the lock
        // right away; otherwise it activates when the pointer enters.
        if pointer
            .current_focus()
            .is_some_and(|focus| &focus == surface)
        {
            self.activate_pointer_constraint();
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        use smithay::wayland::pointer_constraints::with_pointer_constraint;

        // Where a locked pointer should reappear once unlocked.
        let active = with_pointer_constraint(surface, pointer, |constraint| {
            constraint.is_some_and(|constraint| constraint.is_active())
        });
        if !active {
            return;
        }
        let (focus, _) = self.pointer_target(self.pointer_location);
        if let Some((_, origin)) = focus.filter(|(under, _)| under == surface) {
            let canvas = origin + location;
            // Back from canvas to screen coordinates through the camera.
            let (x, y) = self.camera.to_screen(canvas.x, canvas.y);
            self.pointer_location = self.clamp_to_output(Point::from((x, y)));
            self.needs_redraw = true;
        }
    }
}
smithay::delegate_pointer_constraints!(Veryon);
smithay::delegate_output!(Veryon);

/// Minutes after local midnight, from the system's `date` (no time-zone
/// table is kept here).
fn local_minute() -> Option<u32> {
    let output = std::process::Command::new("date")
        .arg("+%H:%M")
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    veryon_core::config::parse_clock(std::str::from_utf8(&output.stdout).ok()?)
}

/// The wall-clock time `minutes` from now, as `HH:MM` (local time, from
/// the `date` the system has, so no time-zone table is needed here).
#[cfg(feature = "orb-shell")]
fn clock_in(minutes: u32) -> String {
    std::process::Command::new("date")
        .arg("-d")
        .arg(format!("+{minutes} minutes"))
        .arg("+%H:%M")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| format!("+{minutes} min"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_programs_are_found_before_spawning() {
        assert_eq!(
            missing_program("veryon-no-such-program --page theme").as_deref(),
            Some("veryon-no-such-program")
        );
        assert_eq!(
            missing_program("FOO=1 veryon-no-such-program").as_deref(),
            Some("veryon-no-such-program")
        );
        assert_eq!(missing_program("sh -c true"), None);
        // Shell syntax is left to the shell.
        assert_eq!(missing_program("veryon-no-such-program | cat"), None);
        assert_eq!(
            missing_program("/nonexistent/bin/tool").as_deref(),
            Some("/nonexistent/bin/tool")
        );
    }

    #[test]
    fn wheel_notches_are_reported_in_v120_units() {
        // One notch is 120: clients divide by 120 themselves, and Smithay
        // derives `axis_discrete` for older clients from whole multiples.
        assert_eq!(
            axis_values(Some(120.0), None),
            (Some(120), Some(AXIS_STEP_PIXELS))
        );
        assert_eq!(
            axis_values(Some(-240.0), None),
            (Some(-240), Some(-2.0 * AXIS_STEP_PIXELS))
        );
        assert_eq!(axis_values(None, Some(3.5)), (None, Some(3.5)));
        assert_eq!(axis_values(None, None), (None, None));
    }

    #[test]
    fn child_processes_get_the_compositor_socket_without_touching_our_env() {
        set_child_env(vec![(
            "WAYLAND_DISPLAY".into(),
            "wayland-veryon-test".into(),
        )]);
        let output = child_command("sh")
            .args(["-c", "printf %s \"$WAYLAND_DISPLAY\""])
            .output()
            .expect("sh is available");
        assert_eq!(output.stdout, b"wayland-veryon-test");
        assert_ne!(
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            Some(std::ffi::OsStr::new("wayland-veryon-test"))
        );
    }

    #[test]
    fn high_resolution_wheels_add_up_to_whole_binding_steps() {
        // Hi-res wheels report fractions of a notch (15 = 1/8): eight of them
        // are one step, and no single fraction may round to a step of its own.
        let mut travel = 0.0;
        let steps: Vec<i32> = (0..8)
            .map(|_| wheel_steps(&mut travel, Some(15.0), Some(1.875)))
            .collect();
        assert_eq!(steps, [0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(travel, 0.0);

        // Half a notch must not fire on its own (rounding did).
        let mut travel = 0.0;
        assert_eq!(wheel_steps(&mut travel, Some(60.0), None), 0);
        assert_eq!(wheel_steps(&mut travel, Some(60.0), None), 1);

        // Classic wheels: one event per notch, several notches at once.
        let mut travel = 0.0;
        assert_eq!(wheel_steps(&mut travel, Some(120.0), None), 1);
        assert_eq!(wheel_steps(&mut travel, Some(-360.0), None), -3);

        // Touchpads: one step per WHEEL_STEP_PIXELS of travel.
        let mut travel = 0.0;
        assert_eq!(wheel_steps(&mut travel, None, Some(40.0)), 0);
        assert_eq!(wheel_steps(&mut travel, None, Some(40.0)), 1);
        assert_eq!(wheel_steps(&mut travel, None, None), 0);
    }

    #[test]
    fn bindings_match_the_unshifted_key_and_fall_back_to_the_typed_symbol() {
        let config = Config::from_toml_str(
            r#"
            [bindings]
            "super+shift+1" = "move-to-workspace 1"
            "super+shift+plus" = "gaps 4"
            "#,
        )
        .expect("valid config");
        let shifted = Modifiers {
            shift: true,
            logo: true,
            ..Modifiers::default()
        };
        // US layout: shift+1 types `exclam`, shift+equal types `plus`.
        assert_eq!(
            binding_for(&config, shifted, Some(xkb::Keysym::_1), xkb::Keysym::exclam),
            Some(Action::MoveToWorkspaceIndex { index: 1 })
        );
        assert_eq!(
            binding_for(
                &config,
                shifted,
                Some(xkb::Keysym::equal),
                xkb::Keysym::plus
            ),
            Some(Action::Gaps { delta: 4 }),
            "a chord written with the shifted symbol keeps working"
        );
        assert_eq!(
            binding_for(&config, shifted, Some(xkb::Keysym::_2), xkb::Keysym::at),
            None
        );
    }

    #[test]
    fn spawned_commands_do_not_linger_as_zombies() {
        let pid = spawn("exit 0").expect("sh is available");
        let stat = PathBuf::from(format!("/proc/{pid}/stat"));
        let deadline = Instant::now() + Duration::from_secs(5);
        // `/proc/<pid>` disappears once the exited child has been reaped.
        while stat.exists() {
            assert!(
                Instant::now() < deadline,
                "child {pid} exited but was never reaped"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

//! Standalone session backend: DRM/KMS output, libinput, udev and libseat.
//!
//! This is what makes Veyron a real session instead of a window inside one.
//! It opens the primary GPU through the seat (seatd or logind, via libseat, so
//! no root is needed), drives one connected display with a GBM swapchain and
//! reads keyboards, mice and touchpads with libinput.
//!
//! Scope, chosen for the target laptop and kept deliberately small:
//!
//! - one GPU (the seat's primary one) and one display: the internal panel
//!   when it is connected, else the first connected connector. When that
//!   display goes away (lid closed with a monitor attached, cable pulled) the
//!   next connected one takes over;
//! - frames are paced by vblank: a frame is only drawn when something changed
//!   and the previous flip has completed, so an idle desktop costs no GPU work;
//! - the pointer uses the hardware cursor plane when the driver offers one.

use std::{path::Path, time::Duration};

use calloop::{
    timer::{TimeoutAction, Timer},
    LoopHandle, RegistrationToken,
};
use smithay::{
    backend::{
        allocator::{
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType,
        },
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{element::RenderElement, gles::GlesRenderer},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    output::{Mode as OutputMode, Output},
    reexports::{
        drm::control::{self, connector, crtc, Device as ControlDevice, ModeTypeFlags},
        input::{AccelProfile, Device as InputDevice, Libinput},
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};
use veyron_core::InputConfig;

use crate::state::Veyron;

/// The DRM compositor type for one display: GBM swapchain buffers exported as
/// DRM framebuffers, no per-frame user data.
type GbmDrmCompositor =
    DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

/// Pixel formats tried for the primary plane, in order. 8 bit per channel
/// first: 10 bit buffers cost bandwidth the target GPU does not have.
const COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Xrgb8888, Fourcc::Argb8888];

/// Fallback refresh used to throttle frame callbacks when a frame had no
/// damage (nothing was flipped, so no vblank will arrive).
const FALLBACK_REFRESH_MHZ: u32 = 60_000;

/// What the display that Veyron drives looks like, for creating its
/// `wl_output`.
#[derive(Debug, Clone)]
pub struct OutputSpec {
    /// Connector name such as `eDP-1` or `HDMI-A-1`.
    pub name: String,
    pub make: String,
    pub model: String,
    /// Physical size in millimetres, `(0, 0)` when unknown.
    pub physical_mm: (i32, i32),
    pub mode: OutputMode,
}

/// The display being driven.
/// A mode the driven screen offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenMode {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    /// The screen's own pick.
    pub preferred: bool,
}

struct Screen {
    connector: connector::Handle,
    crtc: crtc::Handle,
    /// The exact kernel mode (several can share a size and refresh).
    mode: control::Mode,
    spec: OutputSpec,
    /// `None` until the compositor state (which owns the `Output`) exists.
    compositor: Option<GbmDrmCompositor>,
}

/// Frame pacing state of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pacing {
    /// A new frame may be drawn.
    Idle,
    /// A page flip is queued; its vblank has not arrived yet.
    Flipping,
    /// The last frame had no damage; frame callbacks resume after one
    /// refresh period so clients drawing nothing new are not busy-looped.
    Throttled,
}

/// Everything the standalone session owns.
pub struct DrmBackend {
    session: LibSeatSession,
    libinput: Libinput,
    /// Keyboards, mice and touchpads currently plugged in.
    devices: Vec<InputDevice>,
    /// Device the session gave us; its events and fd stay registered.
    node: DrmNode,
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    screen: Option<Screen>,
    pacing: Pacing,
    /// Whether the session is in the foreground (not switched away).
    active: bool,
    /// The night light's white point, laid on the screen's gamma table.
    white: [f32; 3],
    handle: LoopHandle<'static, Veyron>,
    _tokens: Vec<RegistrationToken>,
}

impl std::fmt::Debug for DrmBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrmBackend")
            .field("seat", &self.session.seat())
            .field("node", &self.node)
            .field(
                "output",
                &self.screen.as_ref().map(|screen| &screen.spec.name),
            )
            .field("pacing", &self.pacing)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl Drop for DrmBackend {
    /// The night light does not outlive the session: the console gets its
    /// colours back.
    fn drop(&mut self) {
        if self.white != [1.0; 3] {
            self.white = [1.0; 3];
            self.apply_white_point();
        }
    }
}

/// Errors are boxed: they only travel to `main`, which prints them.
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

impl DrmBackend {
    /// Take the seat, open the primary GPU, pick a display and register the
    /// session, udev, DRM and libinput event sources on `handle`.
    pub fn new(handle: &LoopHandle<'static, Veyron>) -> Result<(Self, OutputSpec)> {
        let (mut session, session_notifier) = LibSeatSession::new().map_err(|error| {
            format!(
                "could not take the seat ({error}); start Veyron from a TTY or a display \
                 manager, with seatd running or a logind session"
            )
        })?;
        let seat = session.seat();

        let path = primary_gpu(&seat)?
            .or_else(|| all_gpus(&seat).ok()?.into_iter().next())
            .ok_or("no GPU found on this seat")?;
        let (node, drm, drm_notifier, gbm, renderer) = open_gpu(&mut session, &path)?;

        let mut libinput = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
        libinput
            .udev_assign_seat(&seat)
            .map_err(|()| format!("libinput could not use seat {seat}"))?;

        let mut tokens = Vec::new();
        tokens.push(
            handle
                .insert_source(
                    LibinputInputBackend::new(libinput.clone()),
                    |event, _, state: &mut Veyron| state.on_libinput(event),
                )
                .map_err(|error| format!("could not watch input devices: {error}"))?,
        );
        tokens.push(
            handle
                .insert_source(session_notifier, |event, _, state: &mut Veyron| {
                    state.on_session_event(event);
                })
                .map_err(|error| format!("could not watch the session: {error}"))?,
        );
        tokens.push(
            handle
                .insert_source(drm_notifier, |event, _, state: &mut Veyron| match event {
                    DrmEvent::VBlank(crtc) => state.on_vblank(crtc),
                    DrmEvent::Error(error) => tracing::error!(%error, "DRM device error"),
                })
                .map_err(|error| format!("could not watch the GPU: {error}"))?,
        );
        let udev = UdevBackend::new(&seat)?;
        tokens.push(
            handle
                .insert_source(udev, |event, _, state: &mut Veyron| match event {
                    UdevEvent::Changed { device_id } => state.on_drm_changed(device_id),
                    UdevEvent::Added { .. } | UdevEvent::Removed { .. } => {}
                })
                .map_err(|error| format!("could not watch for display hotplug: {error}"))?,
        );

        let mut backend = Self {
            session,
            libinput,
            devices: Vec::new(),
            node,
            drm,
            gbm,
            renderer,
            screen: None,
            pacing: Pacing::Idle,
            active: true,
            white: [1.0; 3],
            handle: handle.clone(),
            _tokens: tokens,
        };
        let screen = backend
            .pick_screen()
            .ok_or("no connected display: plug in a monitor or open the lid")?;
        let spec = screen.spec.clone();
        backend.screen = Some(screen);
        tracing::info!(
            seat,
            gpu = %path.display(),
            output = spec.name,
            width = spec.mode.size.w,
            height = spec.mode.size.h,
            refresh_mhz = spec.mode.refresh,
            "standalone session ready"
        );
        Ok((backend, spec))
    }

    pub fn renderer(&mut self) -> &mut GlesRenderer {
        &mut self.renderer
    }

    /// The render node clients should allocate GPU buffers on, announced in
    /// the dmabuf feedback.
    pub fn render_node(&self) -> DrmNode {
        self.node
            .node_with_type(NodeType::Render)
            .and_then(std::result::Result::ok)
            .unwrap_or(self.node)
    }

    /// Create the swapchain for the chosen display. Called once the
    /// compositor state owns `output`, whose mode the swapchain follows.
    pub fn attach_output(&mut self, output: &Output) -> Result<()> {
        let screen = self.screen.as_mut().ok_or("no display to attach")?;
        let surface = self
            .drm
            .create_surface(screen.crtc, screen.mode, &[screen.connector])?;
        let allocator = GbmAllocator::new(
            self.gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        );
        let render_node = self
            .node
            .node_with_type(NodeType::Render)
            .and_then(std::result::Result::ok);
        let exporter = GbmFramebufferExporter::new(self.gbm.clone(), render_node);
        let compositor = DrmCompositor::new(
            output,
            surface,
            None,
            allocator,
            exporter,
            COLOR_FORMATS,
            self.renderer.egl_context().dmabuf_render_formats().clone(),
            self.drm.cursor_size(),
            Some(self.gbm.clone()),
        )
        .map_err(|error| format!("could not set up the display {}: {error}", screen.spec.name))?;
        screen.compositor = Some(compositor);
        self.pacing = Pacing::Idle;
        Ok(())
    }

    /// Redraw every swapchain buffer completely on the next frames.
    pub fn reset_buffers(&mut self) {
        if let Some(compositor) = self
            .screen
            .as_mut()
            .and_then(|screen| screen.compositor.as_mut())
        {
            compositor.reset_buffers();
        }
    }

    /// Whether a new frame can be drawn now.
    pub fn can_render(&self) -> bool {
        self.active
            && self.pacing == Pacing::Idle
            && self
                .screen
                .as_ref()
                .is_some_and(|screen| screen.compositor.is_some())
    }

    /// Draw `elements` (front first) and queue the page flip. Returns whether
    /// a frame was submitted; an undamaged frame submits nothing and only
    /// throttles frame callbacks for one refresh period.
    pub fn render<E>(&mut self, elements: &[E], clear: [f32; 4]) -> Result<bool>
    where
        E: RenderElement<GlesRenderer>,
    {
        let Some(compositor) = self
            .screen
            .as_mut()
            .and_then(|screen| screen.compositor.as_mut())
        else {
            return Ok(false);
        };
        let frame = compositor
            .render_frame(&mut self.renderer, elements, clear, FrameFlags::DEFAULT)
            .map_err(|error| format!("could not render a frame: {error}"))?;
        if frame.is_empty {
            self.throttle();
            return Ok(false);
        }
        compositor
            .queue_frame(())
            .map_err(|error| format!("could not queue a page flip: {error}"))?;
        self.pacing = Pacing::Flipping;
        Ok(true)
    }

    /// Hold frames for one refresh period, then let the loop draw again.
    fn throttle(&mut self) {
        if self.pacing == Pacing::Throttled {
            return;
        }
        self.pacing = Pacing::Throttled;
        let refresh = self
            .screen
            .as_ref()
            .map(|screen| u32::try_from(screen.spec.mode.refresh).unwrap_or(0))
            .filter(|refresh| *refresh > 0)
            .unwrap_or(FALLBACK_REFRESH_MHZ);
        let period = Duration::from_micros(1_000_000_000 / u64::from(refresh));
        let inserted =
            self.handle
                .insert_source(Timer::from_duration(period), |_, _, state: &mut Veyron| {
                    state.on_frame_throttle_elapsed();
                    TimeoutAction::Drop
                });
        if inserted.is_err() {
            // Without the timer nothing would release the throttle.
            self.pacing = Pacing::Idle;
        }
    }

    /// The throttle period of an undamaged frame ended.
    pub fn throttle_elapsed(&mut self) {
        if self.pacing == Pacing::Throttled {
            self.pacing = Pacing::Idle;
        }
    }

    /// A page flip completed on `crtc`.
    pub fn vblank(&mut self, crtc: crtc::Handle) {
        let Some(screen) = self.screen.as_mut().filter(|screen| screen.crtc == crtc) else {
            return;
        };
        if let Some(compositor) = screen.compositor.as_mut() {
            if let Err(error) = compositor.frame_submitted() {
                tracing::warn!(%error, "page flip completed with an error");
            }
        }
        self.pacing = Pacing::Idle;
    }

    /// The session was switched away (another VT) or came back.
    /// Lay `white` (red, green, blue multipliers, 1 for none) over the
    /// screen through its gamma table: the night light, free for the GPU.
    pub fn set_white_point(&mut self, white: [f32; 3]) {
        self.white = white;
        self.apply_white_point();
    }

    fn apply_white_point(&self) {
        let Some(screen) = self.screen.as_ref().filter(|_| self.active) else {
            return;
        };
        let size = match self.drm.get_crtc(screen.crtc) {
            Ok(info) => info.gamma_length() as usize,
            Err(error) => {
                tracing::warn!(%error, "night light: could not read the display");
                return;
            }
        };
        if size < 2 {
            tracing::debug!("night light: the display has no gamma table");
            return;
        }
        let ramp = |scale: f32| -> Vec<u16> {
            (0..size)
                .map(|step| {
                    let level = step as f32 / (size - 1) as f32;
                    (level * scale * 65535.0).round() as u16
                })
                .collect()
        };
        let [red, green, blue] = self.white;
        if let Err(error) = self
            .drm
            .set_gamma(screen.crtc, &ramp(red), &ramp(green), &ramp(blue))
        {
            tracing::warn!(%error, "night light: the display refused the gamma table");
        }
    }

    pub fn session_event(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::PauseSession => {
                tracing::info!("session paused");
                self.active = false;
                self.libinput.suspend();
                self.drm.pause();
            }
            SessionEvent::ActivateSession => {
                tracing::info!("session resumed");
                if self.libinput.resume().is_err() {
                    tracing::error!("could not resume input devices");
                }
                if let Err(error) = self.drm.activate(false) {
                    tracing::error!(%error, "could not resume the GPU");
                }
                if let Some(compositor) = self
                    .screen
                    .as_mut()
                    .and_then(|screen| screen.compositor.as_mut())
                {
                    // Another session may have changed the CRTC state.
                    if let Err(error) = compositor.reset_state() {
                        tracing::warn!(%error, "could not reset the display state");
                    }
                    compositor.reset_buffers();
                }
                // Another session may have changed the gamma table too.
                self.active = true;
                if self.white != [1.0; 3] {
                    self.apply_white_point();
                }
                self.pacing = Pacing::Idle;
                self.active = true;
            }
        }
    }

    /// Switch to virtual terminal `vt` (Ctrl+Alt+F1…F12).
    pub fn change_vt(&mut self, vt: i32) {
        if let Err(error) = self.session.change_vt(vt) {
            tracing::warn!(%error, vt, "could not switch virtual terminal");
        }
    }

    /// Track a libinput device and apply `[input]` to it.
    pub fn device_added(&mut self, mut device: InputDevice, config: &InputConfig) {
        configure_device(&mut device, config);
        self.devices.push(device);
    }

    pub fn device_removed(&mut self, device: &InputDevice) {
        self.devices.retain(|known| known != device);
    }

    /// Apply `[input]` pointer and touchpad settings to every device, after a
    /// configuration reload.
    pub fn configure_devices(&mut self, config: &InputConfig) {
        for device in &mut self.devices {
            configure_device(device, config);
        }
    }

    /// The modes the driven screen offers, each size and refresh once, in
    /// the kernel's order (largest first).
    pub fn modes(&self) -> Vec<ScreenMode> {
        let Some(screen) = &self.screen else {
            return Vec::new();
        };
        let Ok(info) = self.drm.get_connector(screen.connector, false) else {
            return Vec::new();
        };
        let mut modes: Vec<ScreenMode> = Vec::new();
        for mode in info.modes() {
            let size = OutputMode::from(*mode);
            let entry = ScreenMode {
                width: size.size.w,
                height: size.size.h,
                refresh_mhz: size.refresh,
                preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
            };
            match modes.iter_mut().find(|known| {
                (known.width, known.height, known.refresh_mhz)
                    == (entry.width, entry.height, entry.refresh_mhz)
            }) {
                Some(known) => known.preferred |= entry.preferred,
                None => modes.push(entry),
            }
        }
        modes
    }

    /// Drive the screen at `wanted` (size and refresh, from [`Self::modes`]).
    /// The swapchain is dropped: the caller relays out for the new size and
    /// calls [`Self::attach_output`].
    pub fn switch_mode(&mut self, wanted: ScreenMode) -> Result<OutputSpec> {
        let screen = self.screen.as_mut().ok_or("no display")?;
        let info = self.drm.get_connector(screen.connector, false)?;
        let mode = info
            .modes()
            .iter()
            .copied()
            .filter(|mode| {
                let size = OutputMode::from(*mode);
                (size.size.w, size.size.h, size.refresh)
                    == (wanted.width, wanted.height, wanted.refresh_mhz)
            })
            // The screen's own timing when it has one at that rate.
            .max_by_key(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
            .ok_or("the screen does not offer that mode")?;
        // The old swapchain holds the CRTC; it goes before the new one comes.
        screen.compositor = None;
        screen.mode = mode;
        screen.spec.mode = OutputMode::from(mode);
        self.pacing = Pacing::Idle;
        Ok(screen.spec.clone())
    }

    /// A DRM device changed (usually a display was plugged or unplugged).
    /// Returns the new display when the driven one was replaced.
    pub fn device_changed(&mut self, device_id: u64) -> Option<OutputSpec> {
        if self.node.dev_id() != device_id {
            return None;
        }
        let current = self.screen.as_ref().map(|screen| screen.connector);
        let still_connected = current.is_some_and(|connector| {
            self.drm
                .get_connector(connector, true)
                .is_ok_and(|info| info.state() == connector::State::Connected)
        });
        if still_connected {
            return None;
        }
        let screen = self.pick_screen()?;
        let spec = screen.spec.clone();
        tracing::info!(output = spec.name, "switching to another display");
        self.screen = Some(screen);
        Some(spec)
    }

    /// The display to drive: a connected internal panel, else the first
    /// connected connector, at its preferred mode.
    fn pick_screen(&self) -> Option<Screen> {
        let resources = self.drm.resource_handles().ok()?;
        let mut candidates: Vec<(bool, connector::Info)> = resources
            .connectors()
            .iter()
            .filter_map(|handle| self.drm.get_connector(*handle, true).ok())
            .filter(|info| info.state() == connector::State::Connected && !info.modes().is_empty())
            .map(|info| (is_internal(info.interface()), info))
            .collect();
        // Internal panels first, then connector order.
        candidates.sort_by_key(|(internal, _)| !internal);

        candidates.into_iter().find_map(|(_, info)| {
            let mode = info
                .modes()
                .iter()
                .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
                .or_else(|| info.modes().first())
                .copied()?;
            let crtc = info
                .encoders()
                .iter()
                .filter_map(|encoder| self.drm.get_encoder(*encoder).ok())
                .flat_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()))
                .next()?;
            let (width_mm, height_mm) = info.size().unwrap_or((0, 0));
            let name = format!(
                "{}-{}",
                interface_name(info.interface()),
                info.interface_id()
            );
            Some(Screen {
                connector: info.handle(),
                crtc,
                mode,
                spec: OutputSpec {
                    make: "Unknown".to_string(),
                    model: name.clone(),
                    name,
                    physical_mm: (
                        i32::try_from(width_mm).unwrap_or(0),
                        i32::try_from(height_mm).unwrap_or(0),
                    ),
                    mode: OutputMode::from(mode),
                },
                compositor: None,
            })
        })
    }
}

/// Open the GPU at `path` through the session and set up GBM, EGL and GLES.
#[allow(clippy::type_complexity)]
fn open_gpu(
    session: &mut LibSeatSession,
    path: &Path,
) -> Result<(
    DrmNode,
    DrmDevice,
    smithay::backend::drm::DrmDeviceNotifier,
    GbmDevice<DrmDeviceFd>,
    GlesRenderer,
)> {
    let fd = session
        .open(
            path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let node = DrmNode::from_file(&fd)?;
    let (drm, notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;
    // SAFETY: the EGL display keeps its own reference to the GBM device, which
    // stays open for the life of the process; the context and renderer are
    // only used on this (the compositor's only) thread.
    #[allow(unsafe_code)]
    let renderer = unsafe {
        let display = EGLDisplay::new(gbm.clone())?;
        let context = EGLContext::new(&display)?;
        GlesRenderer::new(context)?
    };
    Ok((node, drm, notifier, gbm, renderer))
}

/// Connector types that are a laptop's own panel.
fn is_internal(interface: connector::Interface) -> bool {
    matches!(
        interface,
        connector::Interface::EmbeddedDisplayPort
            | connector::Interface::LVDS
            | connector::Interface::DSI
    )
}

/// The kernel's short connector type names (`eDP`, `HDMI-A`, `DP`), which
/// tools such as `wlr-randr` and waybar configs use.
fn interface_name(interface: connector::Interface) -> &'static str {
    use connector::Interface as I;
    match interface {
        I::EmbeddedDisplayPort => "eDP",
        I::DisplayPort => "DP",
        I::HDMIA => "HDMI-A",
        I::HDMIB => "HDMI-B",
        I::LVDS => "LVDS",
        I::DSI => "DSI",
        I::VGA => "VGA",
        I::DVII => "DVI-I",
        I::DVID => "DVI-D",
        I::DVIA => "DVI-A",
        I::Virtual => "Virtual",
        I::USB => "USB",
        _ => "Unknown",
    }
}

/// Apply `[input]` to a pointer or touchpad libinput just added.
pub fn configure_device(device: &mut InputDevice, config: &InputConfig) {
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(config.tap_to_click);
        let _ = device.config_dwt_set_enabled(config.disable_while_typing);
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(config.natural_scroll);
    }
    if device.config_accel_is_available() {
        let _ = device.config_accel_set_speed(config.pointer_speed);
        let profile = if config.flat_acceleration {
            AccelProfile::Flat
        } else {
            AccelProfile::Adaptive
        };
        let _ = device.config_accel_set_profile(profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_names_match_the_kernel_and_panels_come_first() {
        assert_eq!(
            interface_name(connector::Interface::EmbeddedDisplayPort),
            "eDP"
        );
        assert_eq!(interface_name(connector::Interface::HDMIA), "HDMI-A");
        assert!(is_internal(connector::Interface::LVDS));
        assert!(is_internal(connector::Interface::EmbeddedDisplayPort));
        assert!(!is_internal(connector::Interface::HDMIA));
        assert!(!is_internal(connector::Interface::VGA));
    }
}

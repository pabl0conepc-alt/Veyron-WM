//! End-to-end proof that the Veryon compositor speaks Wayland.
//!
//! Each test spawns the real `veryon --headless` binary — the actual Smithay
//! `Display`, the actual listening socket, the actual protocol handlers and the
//! actual `veryon-core` window model — then connects a real `wayland-client`
//! over that socket, creates and commits `xdg-toplevel` surfaces with SHM
//! buffers, and asserts both on what the client observes (configures,
//! activation) and on Veryon's own state through its control protocol.
//!
//! No display server, GPU or DRM device is involved.

use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

use veryon_ipc::{Request, Response, StateReport};
use wayland_client::{
    backend::ObjectId,
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer, wl_callback,
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_output,
        wl_pointer::{self, WlPointer},
        wl_registry,
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel,
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1},
};

/// How long to wait for the compositor process to serve its sockets.
const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a protocol round trip to produce an expected event.
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

/// A running `veryon --headless` process plus its runtime directory.
struct Harness {
    child: Child,
    dir: PathBuf,
    control_socket: PathBuf,
    wayland_socket: PathBuf,
}

impl Harness {
    /// The scrolling strip: these tests were written against it, before the
    /// pointer-driven tree became the default layout.
    fn start(test: &str, width: i32, height: i32) -> Self {
        Self::start_with_config(test, width, height, "[layout]\nmode = \"scroll\"\n")
    }

    fn start_with_config(test: &str, width: i32, height: i32, config: &str) -> Self {
        Self::start_with_env(test, width, height, config, &[])
    }

    /// Like [`Self::start_with_config`], with extra environment variables
    /// for the compositor process.
    fn start_with_env(
        test: &str,
        width: i32,
        height: i32,
        config: &str,
        env: &[(&str, &std::ffi::OsStr)],
    ) -> Self {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("veryon-it-{test}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&dir).expect("create runtime dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .expect("restrict runtime dir permissions");
        if !config.is_empty() {
            fs::write(dir.join("veryon.toml"), config).expect("write the test configuration");
        }

        let wayland_name = "wayland-veryon-it";
        let control_socket = dir.join("control.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_veryon"))
            .arg("--headless")
            .arg("--wayland-display")
            .arg(wayland_name)
            .arg("--socket")
            .arg(&control_socket)
            .arg("--output-size")
            .arg(format!("{width}x{height}"))
            .arg("--config")
            .arg(dir.join("veryon.toml"))
            .env("XDG_RUNTIME_DIR", &dir)
            .env("RUST_LOG", "veryon=warn")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn the veryon compositor");

        let harness = Self {
            child,
            wayland_socket: dir.join(wayland_name),
            dir,
            control_socket,
        };
        harness.wait_ready();
        harness
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + READY_TIMEOUT;
        while Instant::now() < deadline {
            if matches!(
                veryon_ipc::request(&self.control_socket, &Request::Ping),
                Ok(Response::Pong)
            ) && self.wayland_socket.exists()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "veryon headless did not become ready within {READY_TIMEOUT:?} \
             (wayland socket exists: {}, control socket exists: {})",
            self.wayland_socket.exists(),
            self.control_socket.exists()
        );
    }

    fn state(&self) -> StateReport {
        match veryon_ipc::request(&self.control_socket, &Request::State) {
            Ok(Response::State(state)) => state,
            other => panic!("control protocol did not return a state report: {other:?}"),
        }
    }

    /// Poll the state report until `done` holds, failing after the timeout.
    fn wait_for_state(&self, what: &str, done: impl Fn(&StateReport) -> bool) -> StateReport {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            let state = self.state();
            if done(&state) {
                return state;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {state:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Send an action and return the compositor's answer, whatever it is.
    fn try_action(&self, action: &str) -> Response {
        veryon_ipc::request(
            &self.control_socket,
            &Request::Action {
                action: action.to_string(),
            },
        )
        .expect("the control socket answers")
    }

    fn action(&self, action: &str) {
        match veryon_ipc::request(
            &self.control_socket,
            &Request::Action {
                action: action.to_string(),
            },
        ) {
            Ok(Response::Ok) => {}
            other => panic!("action '{action}' was not accepted: {other:?}"),
        }
    }

    fn shutdown(&mut self) {
        match veryon_ipc::request(&self.control_socket, &Request::Quit) {
            Ok(Response::Ok) => {}
            other => panic!("quit was not accepted: {other:?}"),
        }

        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    assert!(status.success(), "veryon exited with {status}");
                    break;
                }
                Ok(None) => {}
                Err(error) => panic!("could not wait for veryon: {error}"),
            }
            if Instant::now() >= deadline {
                panic!("veryon did not exit after a quit request");
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            !self.control_socket.exists(),
            "the control socket is removed on shutdown"
        );
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ToplevelConfigure {
    width: i32,
    height: i32,
    activated: bool,
    fullscreen: bool,
}

#[derive(Debug, Default)]
struct ClientState {
    last_configure: Option<ToplevelConfigure>,
    /// Last configure of each toplevel, by protocol object id.
    configures: std::collections::HashMap<wayland_client::backend::ObjectId, ToplevelConfigure>,
    acked_serials: Vec<u32>,
    configure_count: usize,
    buffer_releases: usize,
    ping_count: usize,
    /// Last `xdg_popup.configure`: x, y, width, height.
    popup_configure: Option<[i32; 4]>,
    /// `wl_surface.frame` callbacks that fired.
    frames_done: usize,
    /// Last `zwlr_layer_surface_v1.configure`: width, height.
    layer_configure: Option<(u32, u32)>,
    /// Surface holding this client's keyboard focus, from `wl_keyboard`
    /// enter/leave events.
    keyboard_focus: Option<ObjectId>,
    /// Serial of the last `wl_keyboard.enter`, needed to set a selection.
    keyboard_serial: Option<u32>,
    /// `wl_pointer.button` events received (presses and releases).
    pointer_buttons: usize,
    /// `ext_session_lock_v1.locked` arrived.
    locked: bool,
    /// Last `ext_session_lock_surface_v1.configure`: width, height.
    lock_configure: Option<(u32, u32)>,
    /// Mime types of each data offer, by offer id.
    offer_mimes: std::collections::HashMap<ObjectId, Vec<String>>,
    /// Mime types of the current clipboard selection, as `wl_data_device`
    /// last announced it (`None`: no selection was announced yet).
    selection: Option<Vec<String>>,
    /// The offer behind `selection`, to read it.
    selection_offer: Option<WlDataOffer>,
    /// What this client's data source hands over when asked, and how many
    /// times it was asked.
    copied_text: String,
    sends: usize,
    /// Taskbar view (`wlr-foreign-toplevel-management`): handle, title,
    /// activated, closed.
    bar: Vec<BarEntry>,
}

/// One window as a taskbar client sees it.
#[derive(Debug)]
struct BarEntry {
    handle: ZwlrForeignToplevelHandleV1,
    title: String,
    activated: bool,
    closed: bool,
}

/// A minimal but genuine Wayland client.
struct Client {
    queue: EventQueue<ClientState>,
    state: ClientState,
    qh: QueueHandle<ClientState>,
    compositor: WlCompositor,
    wm_base: XdgWmBase,
    shm: WlShm,
    layer_shell: ZwlrLayerShellV1,
    seat: WlSeat,
    data_device_manager: WlDataDeviceManager,
    /// Globals announced at connection, for binding optional protocols.
    globals: wayland_client::globals::GlobalList,
    // Kept alive so the server-side global stays bound for the whole test.
    _output: wl_output::WlOutput,
}

impl Client {
    fn connect(wayland_socket: &Path) -> Self {
        let stream = UnixStream::connect(wayland_socket).expect("connect to veryon socket");
        stream
            .set_read_timeout(Some(EVENT_TIMEOUT))
            .expect("set socket timeout");
        let conn = Connection::from_socket(stream).expect("create a wayland connection");
        let (globals, queue) =
            registry_queue_init::<ClientState>(&conn).expect("read the registry");
        let qh = queue.handle();

        let compositor = globals
            .bind::<WlCompositor, ClientState, ()>(&qh, 4..=6, ())
            .expect("wl_compositor");
        let wm_base = globals
            .bind::<XdgWmBase, ClientState, ()>(&qh, 1..=6, ())
            .expect("xdg_wm_base");
        let shm = globals
            .bind::<WlShm, ClientState, ()>(&qh, 1..=1, ())
            .expect("wl_shm");
        let seat = globals
            .bind::<WlSeat, ClientState, ()>(&qh, 1..=8, ())
            .expect("wl_seat");
        let output = globals
            .bind::<wl_output::WlOutput, ClientState, ()>(&qh, 1..=4, ())
            .expect("wl_output");
        let layer_shell = globals
            .bind::<ZwlrLayerShellV1, ClientState, ()>(&qh, 1..=4, ())
            .expect("zwlr_layer_shell_v1");
        let data_device_manager = globals
            .bind::<WlDataDeviceManager, ClientState, ()>(&qh, 1..=3, ())
            .expect("wl_data_device_manager");

        let mut client = Self {
            queue,
            state: ClientState::default(),
            qh,
            compositor,
            wm_base,
            shm,
            layer_shell,
            seat,
            data_device_manager,
            globals,
            _output: output,
        };
        client.roundtrip();
        client
    }

    fn roundtrip(&mut self) {
        self.queue
            .roundtrip(&mut self.state)
            .expect("wayland round trip");
    }

    fn configure(&self) -> ToplevelConfigure {
        self.state
            .last_configure
            .expect("the compositor has sent a configure")
    }

    fn wait_for_configure(&mut self) -> ToplevelConfigure {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            if let Some(configure) = self.state.last_configure {
                if configure.width > 0 && configure.height > 0 {
                    return configure;
                }
            }
            assert!(
                Instant::now() < deadline,
                "no usable configure arrived: {:?}",
                self.state.last_configure
            );
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_for_activated(&mut self, expected: bool) -> ToplevelConfigure {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            if let Some(configure) = self.state.last_configure {
                if configure.activated == expected {
                    return configure;
                }
            }
            assert!(
                Instant::now() < deadline,
                "activation never became {expected}; last configure: {:?}",
                self.state.last_configure
            );
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_for_width_change(&mut self, previous: i32) -> ToplevelConfigure {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            if let Some(configure) = self.state.last_configure {
                if configure.width != previous && configure.width > 0 {
                    return configure;
                }
            }
            assert!(
                Instant::now() < deadline,
                "width was not reconfigured from {previous}; last configure: {:?}",
                self.state.last_configure
            );
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Create a toplevel, wait for its configure, attach a real SHM buffer and
    /// commit it — the same sequence any toolkit performs.
    fn create_toplevel(&mut self, title: &str) -> Toplevel {
        self.create_toplevel_with_app(title, "veryon-integration-test")
    }

    fn create_toplevel_with_app(&mut self, title: &str, app_id: &str) -> Toplevel {
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg_surface = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let toplevel = xdg_surface.get_toplevel(&self.qh, ());
        toplevel.set_title(title.to_string());
        toplevel.set_app_id(app_id.to_string());
        surface.commit();

        let configure = self.wait_for_configure();
        // The server sends `xdg_toplevel.configure` first and the
        // `xdg_surface.configure` serial afterwards; our Dispatch impl acks the
        // serial as soon as it arrives, which is the standard client sequence.
        assert!(
            !self.state.acked_serials.is_empty(),
            "the compositor's configure was acknowledged"
        );

        let buffer = self.shm_buffer(configure.width, configure.height);
        surface.attach(Some(&buffer.buffer), 0, 0);
        surface.damage(0, 0, configure.width, configure.height);
        surface.commit();
        self.roundtrip();

        Toplevel {
            surface,
            xdg_surface,
            toplevel,
            _buffer: buffer,
        }
    }

    /// A real SHM buffer of the given size.
    fn shm_buffer(&mut self, width: i32, height: i32) -> ShmBuffer {
        let stride = width * 4;
        let length = (stride as usize) * (height as usize);
        let path = std::env::temp_dir().join(format!(
            "veryon-buffer-{}-{}.shm",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        // The compositor mmaps the pool, so the fd must be readable *and*
        // writable: a write-only fd makes wl_shm fail with an invalid-fd error.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create the shm file");
        file.set_len(length as u64).expect("size the shm file");

        let pool = self
            .shm
            .create_pool(file.as_fd(), length as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            stride,
            wl_shm::Format::Argb8888,
            &self.qh,
            (),
        );
        ShmBuffer {
            buffer,
            _pool: pool,
            _file: file,
            path,
        }
    }

    /// Bind the seat's pointer so `wl_pointer.button` events are counted.
    fn pointer(&mut self) -> WlPointer {
        let pointer = self.seat.get_pointer(&self.qh, ());
        self.roundtrip();
        pointer
    }

    /// Bind the seat's keyboard so `wl_keyboard` enter/leave are tracked.
    fn keyboard(&mut self) -> WlKeyboard {
        let keyboard = self.seat.get_keyboard(&self.qh, ());
        self.roundtrip();
        keyboard
    }

    /// Create a layer-shell surface the way bars and launchers do: set
    /// anchors, size, exclusive zone and keyboard interactivity, commit
    /// without a buffer, wait for the configure, then attach a buffer of the
    /// configured size.
    fn create_layer(&mut self, layer: LayerSpec) -> LayerShellSurface {
        self.state.layer_configure = None;
        let surface = self.compositor.create_surface(&self.qh, ());
        let layer_surface = self.layer_shell.get_layer_surface(
            &surface,
            None,
            layer.layer,
            layer.namespace.to_string(),
            &self.qh,
            (),
        );
        layer_surface.set_anchor(layer.anchor);
        layer_surface.set_size(layer.size.0, layer.size.1);
        layer_surface.set_exclusive_zone(layer.exclusive_zone);
        layer_surface.set_keyboard_interactivity(layer.keyboard);
        surface.commit();
        self.wait_for("the layer surface's initial configure", |state| {
            state.layer_configure.is_some()
        });
        let (width, height) = self.state.layer_configure.expect("layer configure");
        assert!(
            width > 0 && height > 0,
            "layer configured to {width}x{height}"
        );

        let buffer = self.shm_buffer(width as i32, height as i32);
        surface.attach(Some(&buffer.buffer), 0, 0);
        surface.damage(0, 0, width as i32, height as i32);
        surface.commit();
        self.roundtrip();
        LayerShellSurface {
            surface,
            layer_surface,
            size: (width, height),
            _buffer: buffer,
        }
    }

    /// Whether this client's keyboard focus is on `surface`.
    fn has_keyboard_focus(&self, surface: &WlSurface) -> bool {
        self.state.keyboard_focus.as_ref() == Some(&surface.id())
    }

    /// Round-trip until `done` holds, failing the test after the timeout.
    fn wait_for(&mut self, what: &str, done: impl Fn(&ClientState) -> bool) {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        while !done(&self.state) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

struct ShmBuffer {
    buffer: wl_buffer::WlBuffer,
    _pool: WlShmPool,
    _file: File,
    path: PathBuf,
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct Toplevel {
    surface: WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    toplevel: xdg_toplevel::XdgToplevel,
    _buffer: ShmBuffer,
}

impl Toplevel {
    fn destroy(self) {
        self.toplevel.destroy();
        self.xdg_surface.destroy();
        self.surface.destroy();
    }
}

/// What a layer-shell client asks for.
struct LayerSpec {
    layer: zwlr_layer_shell_v1::Layer,
    anchor: zwlr_layer_surface_v1::Anchor,
    size: (u32, u32),
    exclusive_zone: i32,
    keyboard: zwlr_layer_surface_v1::KeyboardInteractivity,
    namespace: &'static str,
}

impl LayerSpec {
    /// A waybar-like bar: anchored to the top edge, full width, reserving
    /// its height, never taking the keyboard.
    fn top_bar(height: u32) -> Self {
        use zwlr_layer_surface_v1::Anchor;
        Self {
            layer: zwlr_layer_shell_v1::Layer::Top,
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: (0, height),
            exclusive_zone: height as i32,
            keyboard: zwlr_layer_surface_v1::KeyboardInteractivity::None,
            namespace: "bar",
        }
    }

    /// A rofi/fuzzel-like launcher: centred on the overlay layer, grabbing
    /// the keyboard while it is open.
    fn launcher() -> Self {
        Self {
            layer: zwlr_layer_shell_v1::Layer::Overlay,
            anchor: zwlr_layer_surface_v1::Anchor::empty(),
            size: (400, 300),
            exclusive_zone: 0,
            keyboard: zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
            namespace: "launcher",
        }
    }
}

struct LayerShellSurface {
    surface: WlSurface,
    layer_surface: ZwlrLayerSurfaceV1,
    size: (u32, u32),
    _buffer: ShmBuffer,
}

impl LayerShellSurface {
    fn destroy(self) {
        self.layer_surface.destroy();
        self.surface.destroy();
    }
}

// ---------------------------------------------------------------------------
// Dispatch implementations: this is a normal Wayland client, binding the same
// globals any application would bind.
// ---------------------------------------------------------------------------

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlCompositor, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlCompositor,
        _event: <WlCompositor as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShm, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShmPool, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlShmPool,
        _event: <WlShmPool as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.buffer_releases += 1;
        }
    }
}

impl Dispatch<WlSeat, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_output::WlOutput,
        _event: wl_output::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlSurface,
        _event: <WlSurface as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            state.ping_count += 1;
            proxy.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.acked_serials.push(serial);
            proxy.ack_configure(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure {
            width,
            height,
            states,
        } = event
        {
            // xdg-shell transports the state list as an array of u32 values.
            let has = |wanted: xdg_toplevel::State| {
                states.as_chunks::<4>().0.iter().any(|chunk| {
                    xdg_toplevel::State::try_from(u32::from_ne_bytes(*chunk)) == Ok(wanted)
                })
            };
            let activated = has(xdg_toplevel::State::Activated);
            let fullscreen = has(xdg_toplevel::State::Fullscreen);

            let configure = ToplevelConfigure {
                width,
                height,
                activated,
                fullscreen,
            };
            state.last_configure = Some(configure);
            state.configures.insert(proxy.id(), configure);
            state.configure_count += 1;
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_positioner::XdgPositioner,
        _event: xdg_positioner::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_popup::XdgPopup, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::Configure {
            x,
            y,
            width,
            height,
        } = event
        {
            state.popup_configure = Some([x, y, width, height]);
        }
    }
}

impl Dispatch<WlKeyboard, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // The keymap fd is dropped (closed) with the event.
        match event {
            wl_keyboard::Event::Enter {
                surface, serial, ..
            } => {
                state.keyboard_focus = Some(surface.id());
                state.keyboard_serial = Some(serial);
            }
            wl_keyboard::Event::Leave { .. } => state.keyboard_focus = None,
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { .. } = event {
            state.pointer_buttons += 1;
        }
    }
}

impl Dispatch<WlDataDeviceManager, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &WlDataDeviceManager,
        _event: <WlDataDeviceManager as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDevice, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &WlDataDevice,
        event: wl_data_device::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::Selection { id } = event {
            state.selection_offer = id.clone();
            state.selection = Some(
                id.and_then(|offer| state.offer_mimes.get(&offer.id()).cloned())
                    .unwrap_or_default(),
            );
        }
    }

    event_created_child!(ClientState, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &WlDataOffer,
        event: wl_data_offer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state
                .offer_mimes
                .entry(proxy.id())
                .or_default()
                .push(mime_type);
        }
    }
}

impl Dispatch<WlDataSource, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &WlDataSource,
        event: wl_data_source::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Send { fd, .. } = event {
            use std::io::Write;
            state.sends += 1;
            let _ = File::from(fd).write_all(state.copied_text.as_bytes());
        }
    }
}

impl Dispatch<ExtSessionLockManagerV1, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &ExtSessionLockManagerV1,
        _event: <ExtSessionLockManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtSessionLockV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_v1::Event::Locked = event {
            state.locked = true;
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            proxy.ack_configure(serial);
            state.lock_configure = Some((width, height));
        }
    }
}

impl Dispatch<ZwlrLayerShellV1, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &ZwlrLayerShellV1,
        _event: zwlr_layer_shell_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            proxy.ack_configure(serial);
            state.layer_configure = Some((width, height));
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
            state.bar.push(BarEntry {
                handle: toplevel,
                title: String::new(),
                activated: false,
                closed: false,
            });
        }
    }

    event_created_child!(ClientState, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.bar.iter_mut().find(|entry| entry.handle == *handle) else {
            return;
        };
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => entry.title = title,
            zwlr_foreign_toplevel_handle_v1::Event::State { state: bytes } => {
                let activated = zwlr_foreign_toplevel_handle_v1::State::Activated as u32;
                entry.activated = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|chunk| u32::from_ne_bytes(*chunk) == activated);
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => entry.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frames_done += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn headless_maps_toplevel_with_configure_matching_layout() {
    let harness = Harness::start("map", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let toplevel = client.create_toplevel("first");

    let configure = client.configure();
    let state = harness.state();

    assert_eq!(state.workspace, "1");
    assert_eq!(
        state.windows.len(),
        1,
        "the window is registered in the core model"
    );
    let window = &state.windows[0];
    assert_eq!(
        state.focused,
        Some(window.id),
        "the new window takes focus in the model"
    );
    assert!(!window.floating && !window.fullscreen);

    // Output 1280x800, outer margin 12 -> viewport 1256x776 at (12, 12);
    // default column ratio 0.5 -> 628px slot minus the 8px gap = 620px.
    assert_eq!(window.rect, [12, 12, 620, 776]);
    assert_eq!(
        (configure.width, configure.height),
        (window.rect[2], window.rect[3]),
        "the client's configure matches the tiling layout"
    );
    assert!(configure.activated, "the focused window is activated");

    toplevel.destroy();
    client.roundtrip();

    let state = harness.state();
    assert!(
        state.windows.is_empty(),
        "destroying the surface unmaps the window"
    );
    assert_eq!(state.focused, None, "focus is cleared with the last window");
}

#[test]
fn window_rules_follow_the_client_identity() {
    let harness = Harness::start_with_config(
        "rules",
        1280,
        800,
        r#"
        [[rules]]
        app_id = "veryon-integration-test"
        floating = true
        opacity = 0.5
        "#,
    );
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("identity");

    let state = harness.state();
    let window = state.windows.first().expect("the window is managed");
    assert_eq!(
        window.app_id, "veryon-integration-test",
        "the app id the client announced reaches the core"
    );
    assert_eq!(window.title, "identity");
    assert_eq!(window.opacity, 0.5, "the matching rule sets the opacity");
    assert!(window.floating, "the matching rule floats the window");
}

#[test]
fn focus_activation_and_reconfigure_follow_the_model() {
    let harness = Harness::start("focus", 1280, 800);
    let mut first = Client::connect(&harness.wayland_socket);
    let _first_toplevel = first.create_toplevel("first");
    first.wait_for_activated(true);

    let mut second = Client::connect(&harness.wayland_socket);
    let _second_toplevel = second.create_toplevel("second");
    second.wait_for_activated(true);

    let state = harness.state();
    assert_eq!(state.windows.len(), 2);
    assert_eq!(
        state.focused,
        Some(state.windows[1].id),
        "the newest window is focused"
    );
    first.wait_for_activated(false);

    // A layout change must reach the client as a new configure.
    let width_before = second.configure().width;
    harness.action("column-width -20");
    let reconfigured = second.wait_for_width_change(width_before);
    let state = harness.state();
    let second_window = &state.windows[1];
    assert_eq!(
        reconfigured.width, second_window.rect[2],
        "the reconfigured width matches the layout: 1256 * 0.3 - 8 = 369"
    );
    assert_eq!(second_window.rect[2], 369);
    assert_ne!(reconfigured.width, width_before);

    // Moving focus is observable by both clients through activation.
    harness.action("focus left");
    first.wait_for_activated(true);
    second.wait_for_activated(false);
    let state = harness.state();
    assert_eq!(state.focused, Some(state.windows[0].id));
    assert_ne!(state.windows[0].id, state.windows[1].id);
}

#[test]
fn workspace_scroll_and_navigation_reach_clients() {
    let harness = Harness::start("workspaces", 1280, 800);
    let mut first = Client::connect(&harness.wayland_socket);
    let _first_toplevel = first.create_toplevel("first");
    let mut _second = Client::connect(&harness.wayland_socket);
    let _second_toplevel = _second.create_toplevel("second");
    let mut third = Client::connect(&harness.wayland_socket);
    let _third_toplevel = third.create_toplevel("third");
    third.wait_for_activated(true);

    let state = harness.state();
    assert_eq!(state.windows.len(), 3);
    assert_eq!(
        state.scroll, 620.0,
        "three half-viewport columns scroll to the strip end"
    );
    assert_eq!(state.focused, Some(state.windows[2].id));

    // Walking focus back to the first column scrolls the strip to the start.
    harness.action("focus left");
    harness.action("focus left");
    let state = harness.state();
    assert_eq!(state.scroll, 0.0, "focus drives the viewport scroll");
    assert_eq!(state.focused, Some(state.windows[0].id));
    first.wait_for_activated(true);
    third.wait_for_activated(false);

    // Switching workspaces unmaps the strip: clients observe deactivation.
    harness.action("workspace 2");
    let state = harness.state();
    assert_eq!(state.workspace_index, 1);
    assert_eq!(state.workspace_count, 2);
    assert!(state.windows.is_empty(), "the new workspace has no windows");
    first.wait_for_activated(false);

    // Coming back restores the strip and its focus.
    harness.action("workspace 1");
    let state = harness.state();
    assert_eq!(state.workspace_index, 0);
    assert_eq!(state.windows.len(), 3);
    assert_eq!(state.focused, Some(state.windows[0].id));
    first.wait_for_activated(true);
}

#[test]
fn spatial_workspace_navigation_and_window_transfer_reach_real_clients() {
    let harness = Harness::start("spatial", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("spatial-window");
    let original = harness.state();
    assert_eq!(original.workspace_position, [0, 0]);
    let window_id = original.windows[0].id;

    harness.action("toggle-floating");
    let floating = harness.state();
    let mut geometry = floating.windows[0].rect;
    assert!(floating.windows[0].floating);

    harness.action("resize width 32");
    let resized = harness.state();
    assert_eq!(resized.windows[0].id, window_id);
    assert_eq!(resized.windows[0].rect[2], geometry[2] + 32);
    geometry = resized.windows[0].rect;

    harness.action("move-floating right 32");
    let moved = harness.state();
    assert_eq!(moved.windows[0].rect[0], geometry[0] + 32);
    assert_eq!(moved.windows[0].rect[2], geometry[2]);
    assert_eq!(moved.windows[0].rect[3], geometry[3]);
    geometry = moved.windows[0].rect;

    harness.action("move-workspace up");
    let moved = harness.state();
    assert_eq!(moved.workspace_position, [0, -1]);
    assert_eq!(moved.windows.len(), 1);
    assert_eq!(moved.windows[0].id, window_id);
    assert!(moved.windows[0].floating);
    assert_eq!(moved.windows[0].rect, geometry);

    harness.action("workspace right");
    assert_eq!(harness.state().workspace_position, [1, -1]);
    harness.action("workspace down");
    assert_eq!(harness.state().workspace_position, [1, 0]);
    harness.action("workspace left");
    assert_eq!(harness.state().workspace_position, [0, 0]);
    assert!(harness.state().windows.is_empty());
    harness.action("workspace up");
    let restored = harness.state();
    assert_eq!(restored.workspace_position, [0, -1]);
    assert_eq!(restored.windows[0].id, window_id);
    assert_eq!(restored.windows[0].rect, geometry);
}

#[test]
fn recall_session_round_trips_through_control_socket() {
    let mut harness = Harness::start("recall-ipc", 1280, 800);
    let toml = r#"
workspaces = ["1", "2"]

[[windows]]
app_id = "foot"
title = "terminal"
workspace = "2"
floating = true
rect = { x = 30, y = 40, w = 500, h = 350 }
"#;
    match veryon_ipc::request(
        &harness.control_socket,
        &Request::RestoreSession {
            toml: toml.to_string(),
        },
    ) {
        Ok(Response::Ok) => {}
        other => panic!("restore-session request failed: {other:?}"),
    }

    let captured = match veryon_ipc::request(&harness.control_socket, &Request::CaptureSession) {
        Ok(Response::Session { toml }) => toml,
        other => panic!("capture-session request failed: {other:?}"),
    };
    let session = veryon_core::Session::from_toml(&captured).expect("captured TOML is valid");
    assert_eq!(session.workspaces, ["1", "2"]);
    assert_eq!(session.windows.len(), 1);
    assert_eq!(session.windows[0].app_id, "foot");
    assert_eq!(session.windows[0].title, "terminal");
    assert_eq!(session.windows[0].workspace, "2");
    assert!(session.windows[0].floating);
    assert_eq!(
        session.windows[0].rect,
        Some(veryon_core::Rect::new(30, 40, 500, 350))
    );

    harness.shutdown();
}

#[test]
fn headless_shuts_down_cleanly_on_quit_request() {
    let mut harness = Harness::start("quit", 800, 600);
    let _client = Client::connect(&harness.wayland_socket);
    harness.shutdown();
}

#[test]
fn theme_actions_recolour_the_scheme_over_the_control_socket() {
    let mut harness = Harness::start("theme-ipc", 800, 600);
    let theme =
        |harness: &Harness| match veryon_ipc::request(&harness.control_socket, &Request::Theme) {
            Ok(Response::Theme(report)) => report,
            other => panic!("theme request failed: {other:?}"),
        };

    let dark = theme(&harness);
    assert_eq!(dark.mode, "dark");
    assert!(dark.colors.contains_key("primary"));
    assert!(dark.colors.contains_key("on_surface"));

    for action in ["theme toggle", "theme seed forest"] {
        match veryon_ipc::request(
            &harness.control_socket,
            &Request::Action {
                action: action.to_string(),
            },
        ) {
            Ok(Response::Ok) => {}
            other => panic!("{action} failed: {other:?}"),
        }
    }
    let light = theme(&harness);
    assert_eq!(light.mode, "light");
    assert_eq!(light.seed, "forest");
    assert_ne!(light.colors["surface"], dark.colors["surface"]);

    match veryon_ipc::request(
        &harness.control_socket,
        &Request::Action {
            action: "theme seed not-a-colour".to_string(),
        },
    ) {
        Ok(Response::Error { .. }) => {}
        other => panic!("an invalid seed must be rejected: {other:?}"),
    }

    harness.shutdown();
}

#[test]
fn popups_are_configured_and_receive_frame_callbacks() {
    let harness = Harness::start("popup", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let parent = client.create_toplevel("menu-owner");

    // The sequence every toolkit uses for a menu: positioner, popup, initial
    // commit without a buffer, then wait for the configure.
    let positioner = client.wm_base.create_positioner(&client.qh, ());
    positioner.set_size(120, 80);
    positioner.set_anchor_rect(10, 10, 1, 1);
    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg_surface = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let popup = xdg_surface.get_popup(Some(&parent.xdg_surface), &positioner, &client.qh, ());
    surface.commit();
    client.wait_for("the popup's initial configure", |state| {
        state.popup_configure.is_some()
    });
    let [_, _, width, height] = client.state.popup_configure.expect("popup configure");
    assert_eq!((width, height), (120, 80));

    // A mapped popup animates on frame callbacks like any other surface.
    let buffer = client.shm_buffer(width, height);
    let _frame = surface.frame(&client.qh, ());
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, width, height);
    surface.commit();
    client.wait_for("a frame callback on the popup", |state| {
        state.frames_done > 0
    });

    popup.destroy();
    xdg_surface.destroy();
    surface.destroy();
    positioner.destroy();
}

#[test]
fn a_window_opened_behind_a_fullscreen_window_is_still_configured() {
    let harness = Harness::start("behind-fullscreen", 1280, 800);
    let mut first = Client::connect(&harness.wayland_socket);
    let _first_toplevel = first.create_toplevel("fullscreen");
    harness.action("toggle-fullscreen");

    // The new window has no placement while the fullscreen window covers the
    // workspace, but a client may not draw before its first configure.
    let mut second = Client::connect(&harness.wayland_socket);
    let surface = second.compositor.create_surface(&second.qh, ());
    let xdg_surface = second.wm_base.get_xdg_surface(&surface, &second.qh, ());
    let _toplevel = xdg_surface.get_toplevel(&second.qh, ());
    surface.commit();
    second.wait_for("an initial configure", |state| state.configure_count > 0);

    // Leaving fullscreen gives it its tiled size.
    harness.action("toggle-fullscreen");
    let configure = second.wait_for_configure();
    let state = harness.state();
    let window = state.windows.last().expect("the second window is tiled");
    assert_eq!(
        [configure.width, configure.height],
        [window.rect[2], window.rect[3]]
    );
}

#[test]
fn floating_geometry_changes_reach_the_client() {
    let harness = Harness::start("floating-size", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("floating");
    harness.action("toggle-floating");
    let width = client.configure().width;

    // `resize` (and snap, pip, fullscreen of a floating window) change the
    // floating rectangle; the client has to be told, or nothing happens.
    harness.action("resize width 32");
    let configure = client.wait_for_width_change(width);
    let state = harness.state();
    assert_eq!(
        [configure.width, configure.height],
        [state.windows[0].rect[2], state.windows[0].rect[3]]
    );
    assert_eq!(configure.width, width + 32);
}

#[test]
fn tiled_windows_resize_against_their_neighbour_and_clients_follow() {
    let harness = Harness::start("tiled-resize", 1280, 800);
    harness.action("layout tree");
    let mut left = Client::connect(&harness.wayland_socket);
    let _left = left.create_toplevel("left");
    let left_width = left.configure().width;
    let mut right = Client::connect(&harness.wayland_socket);
    let _right = right.create_toplevel("right");
    let right_width = right.configure().width;
    let left_width = left.wait_for_width_change(left_width).width;

    // The focused (right) window grows by taking space from the left one.
    harness.action("resize width 64");
    let grown = right.wait_for_width_change(right_width).width;
    let shrunk = left.wait_for_width_change(left_width).width;
    assert_eq!(grown, right_width + 64);
    assert_eq!(shrunk, left_width - 64);
    let state = harness.state();
    let widths: Vec<i32> = state.windows.iter().map(|window| window.rect[2]).collect();
    assert!(
        widths.contains(&grown) && widths.contains(&shrunk),
        "{widths:?}"
    );
}

#[test]
fn editing_the_configuration_file_reloads_it_automatically() {
    let mut harness = Harness::start_with_config("config-watch", 800, 600, "[layout]\ngap = 8\n");
    let gap =
        |harness: &Harness| match veryon_ipc::request(&harness.control_socket, &Request::State) {
            Ok(Response::State(report)) => report.gap,
            other => panic!("state request failed: {other:?}"),
        };
    let path = harness.dir.join("veryon.toml");

    // An invalid edit is reported and ignored: the running config stays.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(&path, "[layout]\ngap = \"wide\"\n").expect("write an invalid config");
    std::thread::sleep(std::time::Duration::from_millis(2600));
    assert!(matches!(
        veryon_ipc::request(&harness.control_socket, &Request::Ping),
        Ok(Response::Pong)
    ));

    fs::write(&path, "[layout]\ngap = 20\nsmart_gaps = false\n").expect("rewrite the config");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while gap(&harness) != 20 {
        assert!(
            std::time::Instant::now() < deadline,
            "the edited gap was never applied"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    harness.shutdown();
}

#[test]
fn client_fullscreen_requests_toggle_fullscreen_and_reach_the_client() {
    let harness = Harness::start("client-fullscreen", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let window = client.create_toplevel("video");
    let _other = client.create_toplevel("other");

    window.toplevel.set_fullscreen(None);
    client.roundtrip();
    let id = window.toplevel.id();
    // Configures of both windows interleave; follow the one that asked.
    client.wait_for("a fullscreen configure", |state| {
        state
            .configures
            .get(&id)
            .is_some_and(|configure| configure.fullscreen)
    });
    let state = harness.state();
    let focused = state.focused.expect("a focused window");
    let report = state
        .windows
        .iter()
        .find(|window| window.id == focused)
        .expect("the focused window is reported");
    assert!(report.fullscreen, "the requesting window is fullscreen");
    assert_eq!(report.title, "video");

    window.toplevel.unset_fullscreen();
    client.roundtrip();
    client.wait_for("leaving fullscreen", |state| {
        state
            .configures
            .get(&id)
            .is_some_and(|configure| !configure.fullscreen)
    });
    assert!(harness
        .state()
        .windows
        .iter()
        .all(|window| !window.fullscreen));
}

#[test]
fn subscribers_hear_about_workspace_window_and_theme_changes() {
    let mut harness = Harness::start("subscribe", 1280, 800);
    let (sender, events) = std::sync::mpsc::channel();
    let socket = harness.control_socket.clone();
    std::thread::spawn(move || {
        for event in veryon_ipc::subscribe(&socket).expect("subscribes") {
            if sender.send(event.expect("a valid event")).is_err() {
                return;
            }
        }
    });
    let next = || {
        events
            .recv_timeout(EVENT_TIMEOUT)
            .expect("an event arrives in time")
    };
    let first = next();
    assert_eq!(first.changes.len(), veryon_ipc::Change::ALL.len());

    let mut client = Client::connect(&harness.wayland_socket);
    let _window = client.create_toplevel("subscribed");
    let opened = next();
    assert!(opened.changes.contains(&veryon_ipc::Change::Windows));
    assert_eq!(opened.state.windows.len(), 1);

    harness.action("workspace 2");
    let switched = next();
    assert!(switched.changes.contains(&veryon_ipc::Change::Workspace));
    assert_eq!(switched.state.workspace_index, 1);

    harness.action("theme toggle");
    assert!(next().changes.contains(&veryon_ipc::Change::Theme));

    harness.shutdown();
}

#[test]
#[cfg(feature = "foreign-toplevel")]
fn a_taskbar_lists_activates_and_loses_windows() {
    let harness = Harness::start("taskbar", 1280, 800);
    let mut first = Client::connect(&harness.wayland_socket);
    let _first_toplevel = first.create_toplevel("first");
    let mut second = Client::connect(&harness.wayland_socket);
    let second_toplevel = second.create_toplevel("second");
    second.wait_for_activated(true);

    let mut bar = Client::connect(&harness.wayland_socket);
    let _manager = bar
        .globals
        .bind::<ZwlrForeignToplevelManagerV1, ClientState, ()>(&bar.qh, 1..=3, ())
        .expect("zwlr_foreign_toplevel_manager_v1");
    bar.roundtrip();
    bar.roundtrip();
    let mut titles: Vec<&str> = bar.state.bar.iter().map(|e| e.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["first", "second"], "the bar lists every window");
    let active: Vec<&str> = bar
        .state
        .bar
        .iter()
        .filter(|e| e.activated)
        .map(|e| e.title.as_str())
        .collect();
    assert_eq!(active, ["second"]);

    // Clicking "first" in the bar focuses it in the compositor.
    let first_handle = bar
        .state
        .bar
        .iter()
        .find(|e| e.title == "first")
        .map(|e| e.handle.clone())
        .expect("first in the bar");
    first_handle.activate(&bar.seat);
    bar.roundtrip();
    first.wait_for_activated(true);
    let state = harness.state();
    assert_eq!(state.focused, Some(state.windows[0].id));
    // The compositor's loop runs between round trips; wait for the update.
    let deadline = Instant::now() + EVENT_TIMEOUT;
    while !bar
        .state
        .bar
        .iter()
        .any(|e| e.title == "first" && e.activated)
    {
        assert!(Instant::now() < deadline, "the bar never saw the new focus");
        std::thread::sleep(Duration::from_millis(5));
        bar.roundtrip();
    }

    // A window that goes away is closed in the bar.
    second_toplevel.toplevel.destroy();
    second_toplevel.xdg_surface.destroy();
    second_toplevel.surface.destroy();
    second.roundtrip();
    let deadline = Instant::now() + EVENT_TIMEOUT;
    while !bar
        .state
        .bar
        .iter()
        .any(|e| e.title == "second" && e.closed)
    {
        assert!(
            Instant::now() < deadline,
            "the bar never heard the window close"
        );
        std::thread::sleep(Duration::from_millis(5));
        bar.roundtrip();
    }
}

#[test]
fn a_panel_exclusive_zone_keeps_tiled_windows_clear_of_it() {
    let harness = Harness::start("layer-zone", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("tiled");
    assert_eq!(harness.state().windows[0].rect, [12, 12, 620, 776]);

    // A 30 px waybar-like bar along the top edge reserves its height.
    let bar = client.create_layer(LayerSpec::top_bar(30));
    assert_eq!(bar.size, (1280, 30), "the bar spans the output width");
    let state = harness.wait_for_state("the window to move below the bar", |state| {
        state.windows[0].rect[1] != 12
    });
    assert_eq!(
        state.windows[0].rect,
        [12, 42, 620, 746],
        "the outer margin now starts below the 30 px zone"
    );
    client.wait_for(
        "the window to be resized to the smaller viewport",
        |state| {
            state
                .last_configure
                .is_some_and(|configure| configure.height == 746)
        },
    );

    // Fullscreen still covers the whole output, the bar's strip included.
    harness.action("toggle-fullscreen");
    assert_eq!(harness.state().windows[0].rect, [0, 0, 1280, 800]);
    harness.action("toggle-fullscreen");
    assert_eq!(harness.state().windows[0].rect, [12, 42, 620, 746]);

    // Closing the bar gives its space back.
    bar.destroy();
    client.roundtrip();
    harness.wait_for_state("the window to reclaim the bar's space", |state| {
        state.windows[0].rect == [12, 12, 620, 776]
    });
}

#[test]
fn hiding_a_layer_window_keeps_the_client_connected() {
    let mut harness = Harness::start("layer-hide", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    // A panel pinned to the right edge, like a sidebar.
    let spec = LayerSpec {
        layer: zwlr_layer_shell_v1::Layer::Overlay,
        anchor: zwlr_layer_surface_v1::Anchor::Right,
        size: (300, 400),
        exclusive_zone: 0,
        keyboard: zwlr_layer_surface_v1::KeyboardInteractivity::None,
        namespace: "sidebar",
    };
    let panel = client.create_layer(spec);

    // GTK hides a layer-shell window this way: it destroys the role object,
    // then unmaps the surface with a null buffer, keeping the wl_surface for
    // the next show. That last commit used to run the layer surface's size
    // check against the role state already reset by the destruction ("width
    // 0 requested without setting left and right anchors"), and the client
    // was disconnected.
    panel.layer_surface.destroy();
    panel.surface.attach(None, 0, 0);
    panel.surface.commit();
    client.roundtrip();

    // Shown again on the same wl_surface, as GTK does.
    client.state.layer_configure = None;
    let again = client.layer_shell.get_layer_surface(
        &panel.surface,
        None,
        zwlr_layer_shell_v1::Layer::Overlay,
        "sidebar".to_string(),
        &client.qh,
        (),
    );
    again.set_anchor(zwlr_layer_surface_v1::Anchor::Right);
    again.set_size(300, 400);
    panel.surface.commit();
    client.wait_for("the reopened layer surface's configure", |state| {
        state.layer_configure.is_some()
    });
    assert_eq!(client.state.layer_configure, Some((300, 400)));
    let buffer = client.shm_buffer(300, 400);
    panel.surface.attach(Some(&buffer.buffer), 0, 0);
    panel.surface.damage(0, 0, 300, 400);
    panel.surface.commit();
    client.roundtrip();
    harness.shutdown();
}

#[test]
fn an_exclusive_keyboard_layer_holds_the_keyboard_until_it_closes() {
    let harness = Harness::start("layer-keyboard", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let _keyboard = client.keyboard();
    let window = client.create_toplevel("editor");
    let window_id = window.surface.id();
    client.wait_for("keyboard focus on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&window_id)
    });

    // A bar without keyboard interactivity never takes the keyboard.
    let _bar = client.create_layer(LayerSpec::top_bar(30));
    client.roundtrip();
    assert!(client.has_keyboard_focus(&window.surface));

    // A launcher asking for exclusive interactivity gets it once mapped.
    let launcher = client.create_layer(LayerSpec::launcher());
    let launcher_id = launcher.surface.id();
    client.wait_for("keyboard focus on the launcher", |state| {
        state.keyboard_focus.as_ref() == Some(&launcher_id)
    });

    // Neither a new window nor a window focus change steals it.
    let mut other = Client::connect(&harness.wayland_socket);
    let _other_window = other.create_toplevel("other");
    harness.action("focus left");
    client.roundtrip();
    assert!(
        client.has_keyboard_focus(&launcher.surface),
        "the launcher keeps the keyboard while it is mapped"
    );
    let state = harness.state();
    assert_eq!(
        state.focused,
        Some(state.windows[0].id),
        "the core still tracks window focus underneath"
    );

    // Closing the launcher hands the keyboard to the focused window.
    launcher.destroy();
    client.wait_for("keyboard focus back on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&window_id)
    });
}

/// Copy in one application, paste in another: the clipboard selection a
/// focused client sets must be offered to the client that gets the keyboard
/// next. The compositor has to tell the data device about every keyboard
/// focus change for that to happen.
#[test]
fn the_clipboard_reaches_the_next_focused_client() {
    let mut harness = Harness::start("clipboard", 1280, 800);

    let mut copier = Client::connect(&harness.wayland_socket);
    let _copier_keyboard = copier.keyboard();
    let copier_window = copier.create_toplevel("copier");
    copier.wait_for("keyboard focus on the copying window", |state| {
        state.keyboard_focus.as_ref() == Some(&copier_window.surface.id())
    });
    let manager = copier.data_device_manager.clone();
    let copier_device = manager.get_data_device(&copier.seat, &copier.qh, ());
    let source = manager.create_data_source(&copier.qh, ());
    source.offer("text/plain;charset=utf-8".to_string());
    let serial = copier.state.keyboard_serial.expect("an enter serial");
    copier_device.set_selection(Some(&source), serial);
    copier.roundtrip();

    let mut paster = Client::connect(&harness.wayland_socket);
    let _paster_keyboard = paster.keyboard();
    let paster_manager = paster.data_device_manager.clone();
    let _paster_device = paster_manager.get_data_device(&paster.seat, &paster.qh, ());
    let paster_window = paster.create_toplevel("paster");
    paster.wait_for("keyboard focus on the pasting window", |state| {
        state.keyboard_focus.as_ref() == Some(&paster_window.surface.id())
    });
    paster.wait_for("the copied selection to be offered", |state| {
        state
            .selection
            .as_ref()
            .is_some_and(|mimes| mimes.iter().any(|mime| mime == "text/plain;charset=utf-8"))
    });

    harness.shutdown();
}

/// A copy lands in the clipboard history (super+v); picking it there makes
/// it the clipboard again, served by Veryon after the app that copied it
/// has gone.
#[cfg(feature = "orb-shell")]
#[test]
fn the_clipboard_history_keeps_a_copy_after_its_app_is_gone() {
    let mut harness = Harness::start_with_env(
        "clipboard-history",
        1280,
        800,
        "[layout]\nmode = \"scroll\"\n",
        &[("VERYON_DEBUG_INPUT", std::ffi::OsStr::new("1"))],
    );
    {
        let mut copier = Client::connect(&harness.wayland_socket);
        let _keyboard = copier.keyboard();
        let window = copier.create_toplevel("copier");
        copier.wait_for("keyboard focus on the copying window", |state| {
            state.keyboard_focus.as_ref() == Some(&window.surface.id())
        });
        let manager = copier.data_device_manager.clone();
        let device = manager.get_data_device(&copier.seat, &copier.qh, ());
        let source = manager.create_data_source(&copier.qh, ());
        source.offer("text/plain;charset=utf-8".to_string());
        copier.state.copied_text = "pão de queijo".to_string();
        let serial = copier.state.keyboard_serial.expect("an enter serial");
        device.set_selection(Some(&source), serial);
        copier.wait_for("Veryon to read the copy", |state| state.sends > 0);
        // Let the reading thread finish before the app goes.
        std::thread::sleep(Duration::from_millis(200));
    }

    // The history: open it and click its first item.
    harness.action("clipboard");
    std::thread::sleep(Duration::from_millis(100));
    let panel_h = 116 + 6 * 60 + 5 * 6 + 34 + 20;
    let first_item_y = (800 - panel_h) / 2 + 116 + 30;
    harness.action(&format!("debug-pointer move 640 {first_item_y}"));
    harness.action("debug-pointer click");

    let mut paster = Client::connect(&harness.wayland_socket);
    let _keyboard = paster.keyboard();
    let manager = paster.data_device_manager.clone();
    let _device = manager.get_data_device(&paster.seat, &paster.qh, ());
    let window = paster.create_toplevel("paster");
    paster.wait_for("keyboard focus on the pasting window", |state| {
        state.keyboard_focus.as_ref() == Some(&window.surface.id())
    });
    paster.wait_for("Veryon's copy to be offered", |state| {
        state
            .selection
            .as_ref()
            .is_some_and(|mimes| mimes.iter().any(|mime| mime == "text/plain;charset=utf-8"))
    });
    let offer = paster.state.selection_offer.clone().expect("an offer");
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    offer.receive("text/plain;charset=utf-8".to_string(), writer.as_fd());
    drop(writer);
    paster.roundtrip();
    let mut pasted = String::new();
    std::io::Read::read_to_string(&mut reader, &mut pasted).expect("read the paste");
    assert_eq!(pasted, "pão de queijo");

    harness.shutdown();
}

/// A menu that asks for a grab (`xdg_popup.grab`) gets the keyboard, so
/// arrow keys and Escape reach it, and the keyboard returns to its window
/// when the menu closes.
#[test]
fn a_grabbing_menu_takes_the_keyboard_and_gives_it_back() {
    let mut harness = Harness::start("popup-grab", 1280, 800);
    let mut client = Client::connect(&harness.wayland_socket);
    let _keyboard = client.keyboard();
    let parent = client.create_toplevel("menu-owner");
    client.wait_for("keyboard focus on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&parent.surface.id())
    });
    let serial = client.state.keyboard_serial.expect("an enter serial");

    let positioner = client.wm_base.create_positioner(&client.qh, ());
    positioner.set_size(120, 80);
    positioner.set_anchor_rect(10, 10, 1, 1);
    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg_surface = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let popup = xdg_surface.get_popup(Some(&parent.xdg_surface), &positioner, &client.qh, ());
    // The grab is requested before the popup is mapped, as the protocol
    // requires.
    popup.grab(&client.seat, serial);
    surface.commit();
    client.wait_for("the popup's initial configure", |state| {
        state.popup_configure.is_some()
    });
    let [_, _, width, height] = client.state.popup_configure.expect("popup configure");
    let buffer = client.shm_buffer(width, height);
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, width, height);
    surface.commit();
    client.wait_for("keyboard focus on the menu", |state| {
        state.keyboard_focus.as_ref() == Some(&surface.id())
    });

    popup.destroy();
    xdg_surface.destroy();
    surface.destroy();
    client.wait_for("keyboard focus back on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&parent.surface.id())
    });
    positioner.destroy();
    harness.shutdown();
}

/// `swaylock` and friends: while the session is locked only the lock surface
/// covers the output and holds the keyboard, and the compositor confirms the
/// lock. Unlocking gives the keyboard back to the focused window.
#[test]
fn the_session_lock_takes_the_screen_and_the_keyboard() {
    let mut harness = Harness::start("session-lock", 1280, 800);
    let mut app = Client::connect(&harness.wayland_socket);
    let _app_keyboard = app.keyboard();
    let window = app.create_toplevel("private");
    app.wait_for("keyboard focus on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&window.surface.id())
    });

    let mut locker = Client::connect(&harness.wayland_socket);
    let _locker_keyboard = locker.keyboard();
    let manager = locker
        .globals
        .bind::<ExtSessionLockManagerV1, ClientState, ()>(&locker.qh, 1..=1, ())
        .expect("ext_session_lock_manager_v1");
    let lock = manager.lock(&locker.qh, ());
    let surface = locker.compositor.create_surface(&locker.qh, ());
    let lock_surface = lock.get_lock_surface(&surface, &locker._output, &locker.qh, ());
    locker.wait_for("the lock surface's configure", |state| {
        state.lock_configure.is_some()
    });
    let (width, height) = locker.state.lock_configure.expect("lock configure");
    assert_eq!(
        (width, height),
        (1280, 800),
        "the lock surface covers the output"
    );
    let buffer = locker.shm_buffer(width as i32, height as i32);
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, width as i32, height as i32);
    surface.commit();
    locker.wait_for("the lock to be confirmed", |state| state.locked);
    locker.wait_for("keyboard focus on the lock surface", |state| {
        state.keyboard_focus.as_ref() == Some(&surface.id())
    });
    app.wait_for("the window to lose the keyboard", |state| {
        state.keyboard_focus.is_none()
    });

    lock_surface.destroy();
    lock.unlock_and_destroy();
    locker.roundtrip();
    app.wait_for("keyboard focus back on the window", |state| {
        state.keyboard_focus.as_ref() == Some(&window.surface.id())
    });
    harness.shutdown();
}

// ---------------------------------------------------------------------------
// The Larry sidebar
// ---------------------------------------------------------------------------

/// A stand-in for `larry agente`: answers the subscription with an empty
/// snapshot and keeps every line it receives.
#[cfg(feature = "larry")]
struct FakeAgent {
    path: PathBuf,
    lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

#[cfg(feature = "larry")]
impl FakeAgent {
    fn start(test: &str) -> Self {
        use std::io::{BufRead, BufReader, Write};
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!("larry-it-{test}-{unique}.sock"));
        let listener =
            std::os::unix::net::UnixListener::bind(&path).expect("bind the fake agent socket");
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = lines.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let kept = kept.clone();
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().expect("clone the agent stream");
                    for line in BufReader::new(stream).lines() {
                        let Ok(line) = line else { break };
                        if line.contains("\"assinar\"") {
                            let snapshot = "{\"tipo\":\"estado\",\"nivel\":\"verde\",\
                                \"vereditos\":[],\"chat\":[],\"pendentes\":[],\
                                \"modelo\":null,\"ocupado\":false}\n";
                            let _ = writer.write_all(snapshot.as_bytes());
                        }
                        kept.lock().expect("agent lines").push(line);
                    }
                });
            }
        });
        Self { path, lines }
    }

    fn received(&self, wanted: &serde_json::Value) -> bool {
        self.lines.lock().expect("agent lines").iter().any(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .as_ref()
                == Some(wanted)
        })
    }
}

#[cfg(feature = "larry")]
impl Drop for FakeAgent {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(feature = "larry")]
fn larry_harness(test: &str, agent: &FakeAgent) -> Harness {
    Harness::start_with_env(
        test,
        1280,
        800,
        "[layout]\nmode = \"scroll\"\n",
        &[
            ("VERYON_DEBUG_INPUT", std::ffi::OsStr::new("1")),
            ("LARRY_SOCKET", agent.path.as_os_str()),
        ],
    )
}

#[cfg(feature = "larry")]
fn larry_mode(harness: &Harness) -> Option<String> {
    harness.state().larry
}

#[cfg(feature = "larry")]
fn wait_for_larry(harness: &Harness, mode: &str) {
    harness.wait_for_state(&format!("the sidebar to be {mode}"), |state| {
        state.larry.as_deref() == Some(mode)
    });
}

#[cfg(feature = "larry")]
#[test]
fn larry_hover_e_clique_fora() {
    let agent = FakeAgent::start("hover");
    let mut harness = larry_harness("larry-hover", &agent);
    assert_eq!(larry_mode(&harness).as_deref(), Some("fechada"));

    // The pointer resting on the handle opens the normal view.
    harness.action("debug-pointer move 1279 400");
    wait_for_larry(&harness, "normal");
    // Let it slide out, then pin it with a click inside.
    std::thread::sleep(Duration::from_millis(800));
    harness.action("debug-pointer move 980 400");
    harness.action("debug-pointer click");
    harness.action("debug-pointer move 500 400");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        larry_mode(&harness).as_deref(),
        Some("normal"),
        "a pinned sidebar stays open with the pointer away"
    );
    harness.action("debug-pointer click");
    wait_for_larry(&harness, "fechada");
    harness.shutdown();
}

#[cfg(feature = "larry")]
#[test]
fn clique_fora_fecha_e_nao_vaza() {
    let agent = FakeAgent::start("leak");
    let mut harness = larry_harness("larry-leak", &agent);
    let mut app = Client::connect(&harness.wayland_socket);
    let _pointer = app.pointer();
    let _window = app.create_toplevel("below");
    app.wait_for_configure();

    // Opened by a shortcut (pinned): the click that closes it is its own.
    harness.action("larry open");
    wait_for_larry(&harness, "normal");
    std::thread::sleep(Duration::from_millis(800));
    harness.action("debug-pointer move 300 400");
    harness.action("debug-pointer click");
    wait_for_larry(&harness, "fechada");
    app.roundtrip();
    std::thread::sleep(Duration::from_millis(100));
    app.roundtrip();
    assert_eq!(
        app.state.pointer_buttons, 0,
        "the click that closed the pinned sidebar never reached the window"
    );

    // Opened by hovering: a click outside still reaches the window. A real
    // pointer crosses the screen on its way to the edge, which re-arms the
    // hover; the debug pointer jumps, so it moves once first.
    harness.action("debug-pointer move 600 400");
    harness.action("debug-pointer move 1279 400");
    wait_for_larry(&harness, "normal");
    harness.action("debug-pointer move 300 400");
    harness.action("debug-pointer click");
    app.wait_for("the click to reach the window", |state| {
        state.pointer_buttons >= 2
    });
    harness.shutdown();
}

#[cfg(feature = "larry")]
fn wait_for_pet(harness: &Harness, estado: &str) {
    harness.wait_for_state(&format!("the pet to be {estado}"), |state| {
        state.pet.as_deref() == Some(estado)
    });
}

#[cfg(feature = "larry")]
#[test]
fn pet_clique_reclama_e_arrasto() {
    let agent = FakeAgent::start("pet");
    let mut harness = larry_harness("larry-pet", &agent);
    // Let her out again: she lands 30 px from the right edge, on the floor
    // (no dock here), and walks 40 px/s. The click aims at the middle of
    // her legs' row ("||----w"), which stays under it for over half a
    // second whichever way she walks.
    harness.action("larry pet guardar");
    wait_for_pet(&harness, "guardada");
    harness.action("larry pet soltar");
    let x = 1280.0 - 17.0 * 9.0 - 30.0 + 8.5 * 9.0;
    let y = 800.0 - 5.0 * 18.0 + 3.5 * 18.0;
    harness.action(&format!("debug-pointer move {x} {y}"));
    harness.action("debug-pointer click");
    wait_for_pet(&harness, "fala");

    // Talking, she stands still: hold her and drag.
    harness.action("debug-pointer press");
    harness.action(&format!("debug-pointer move {} {}", x + 30.0, y - 40.0));
    harness.action(&format!("debug-pointer move {} {}", x + 60.0, y - 80.0));
    wait_for_pet(&harness, "pendurada");
    harness.action("debug-pointer release");
    wait_for_pet(&harness, "voando");

    harness.action("larry pet guardar");
    wait_for_pet(&harness, "guardada");
    harness.shutdown();
}

#[cfg(feature = "larry")]
#[test]
fn larry_chat_manda() {
    let agent = FakeAgent::start("chat");
    let mut harness = larry_harness("larry-chat", &agent);
    harness.action("larry chat");
    wait_for_larry(&harness, "painel");
    // The agent connects in the background; the message waits for it.
    harness.action("debug-key text oi");
    harness.action("debug-key enter");
    let wanted = serde_json::json!({"tipo": "chat", "texto": "oi"});
    let deadline = Instant::now() + EVENT_TIMEOUT;
    while !agent.received(&wanted) {
        assert!(
            Instant::now() < deadline,
            "the agent never got the chat message: {:?}",
            agent.lines.lock().expect("agent lines")
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    harness.shutdown();
}

#[cfg(feature = "larry")]
#[test]
fn bloqueio_esconde_a_barra() {
    let agent = FakeAgent::start("lock");
    let mut harness = larry_harness("larry-lock", &agent);
    let mut locker = Client::connect(&harness.wayland_socket);
    let manager = locker
        .globals
        .bind::<ExtSessionLockManagerV1, ClientState, ()>(&locker.qh, 1..=1, ())
        .expect("ext_session_lock_manager_v1");
    let lock = manager.lock(&locker.qh, ());
    let surface = locker.compositor.create_surface(&locker.qh, ());
    let lock_surface = lock.get_lock_surface(&surface, &locker._output, &locker.qh, ());
    locker.wait_for("the lock surface's configure", |state| {
        state.lock_configure.is_some()
    });
    let (width, height) = locker.state.lock_configure.expect("lock configure");
    let buffer = locker.shm_buffer(width as i32, height as i32);
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, width as i32, height as i32);
    surface.commit();
    locker.wait_for("the lock to be confirmed", |state| state.locked);

    harness.action("larry chat");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        larry_mode(&harness).as_deref(),
        Some("fechada"),
        "the sidebar stays shut behind the lock screen"
    );
    assert!(
        matches!(
            harness.try_action("debug-key text x"),
            Response::Error { .. }
        ),
        "the sidebar does not take keys while the screen is locked"
    );

    lock_surface.destroy();
    lock.unlock_and_destroy();
    locker.roundtrip();
    harness.shutdown();
}

#[test]
fn the_fluent_taskbar_keeps_tiled_windows_clear_of_the_bottom() {
    let harness = Harness::start_with_config(
        "fluent-taskbar",
        1280,
        800,
        "[layout]\nmode = \"scroll\"\n\n[shell]\nstyle = \"fluent\"\n",
    );
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("tiled");
    // No menu bar over the top; the 48 px taskbar along the bottom.
    let state = harness.wait_for_state("the window to clear the taskbar", |state| {
        !state.windows.is_empty() && state.windows[0].rect[3] != 776
    });
    assert_eq!(state.windows[0].rect, [12, 12, 620, 728]);
    // The start menu opens and closes by the launcher action without upsetting
    // the windows.
    harness.action("launcher");
    harness.action("launcher");
    assert_eq!(harness.state().windows[0].rect, [12, 12, 620, 728]);
    // So do the snap layouts and the task view.
    harness.action("snap-layouts");
    harness.action("snap-layouts");
    harness.action("task-view");
    harness.action("task-view");
    // Snapping keeps the window clear of the taskbar too.
    harness.action("snap right");
    let state = harness.wait_for_state("the window to snap right", |state| {
        state.windows[0].rect[0] > 600
    });
    assert!(
        state.windows[0].rect[1] + state.windows[0].rect[3] <= 800 - 48,
        "{:?}",
        state.windows[0].rect
    );
}

/// Desktop widgets sit under the windows: they reserve nothing and leave
/// the windows where they would be without them.
#[test]
fn desktop_widgets_leave_the_windows_alone() {
    let harness = Harness::start_with_config(
        "desktop-widgets",
        1280,
        800,
        "[layout]\nmode = \"scroll\"\n\n\
         [[desktop.widgets]]\nkind = \"clock\"\n\n\
         [[desktop.widgets]]\nkind = \"system\"\nx = -40\ny = -40\nstyle = \"solid\"\n\n\
         [[desktop.widgets]]\nkind = \"note\"\ntext = \"oi\"\nstyle = \"none\"\n",
    );
    let mut client = Client::connect(&harness.wayland_socket);
    let _toplevel = client.create_toplevel("tiled");
    let state = harness.wait_for_state("the window to map", |state| !state.windows.is_empty());
    assert_eq!(state.windows[0].rect[1], 12);
    assert_eq!(state.windows[0].rect[3], 800 - 24);
}

/// The dynamic canvas takes the clicks on its small windows: the first
/// brings the window up to fill the screen, only then do clicks reach it; a
/// click beside it sends it back to the ring, and the right button drags a
/// window around the ring without the client seeing anything.
#[test]
fn the_dynamic_canvas_brings_a_window_up_before_it_takes_clicks() {
    let mut harness = Harness::start_with_env(
        "orbit-click",
        1280,
        800,
        "[layout]\nmode = \"orbit\"\n",
        &[("VERYON_DEBUG_INPUT", std::ffi::OsStr::new("1"))],
    );
    let mut app = Client::connect(&harness.wayland_socket);
    let _pointer = app.pointer();
    let _window = app.create_toplevel("ring");
    app.wait_for_configure();
    harness.wait_for_state("the window on the ring", |state| {
        state.layout == "orbit" && state.windows.len() == 1
    });
    // The ring takes twice the usual transition time; this is well past it.
    let settle = || std::thread::sleep(Duration::from_millis(700));
    let delivered = |app: &mut Client| {
        app.roundtrip();
        std::thread::sleep(Duration::from_millis(100));
        app.roundtrip();
        app.state.pointer_buttons
    };
    settle();

    // A lone window sits small in the middle: the click brings it up.
    harness.action("debug-pointer move 640 400");
    harness.action("debug-pointer click");
    assert_eq!(
        delivered(&mut app),
        0,
        "the click on the small window is taken"
    );
    settle();
    harness.action("debug-pointer click");
    app.wait_for("the click to reach the window at full size", |state| {
        state.pointer_buttons >= 2
    });

    // A click in the margin beside it sends it back to the ring.
    harness.action("debug-pointer move 3 3");
    harness.action("debug-pointer click");
    settle();
    harness.action("debug-pointer move 640 400");
    harness.action("debug-pointer click");
    assert_eq!(delivered(&mut app), 2, "small again: the click is taken");
    // That click brought it up again; send it back for the drag.
    settle();
    harness.action("debug-pointer move 3 3");
    harness.action("debug-pointer click");
    settle();

    // The right button drags it 200 pixels right; the client sees nothing.
    harness.action("debug-pointer move 640 400");
    harness.action("debug-pointer press 273");
    harness.action("debug-pointer move 840 400");
    harness.action("debug-pointer release 273");
    assert_eq!(delivered(&mut app), 2, "the drag is the compositor's");
    settle();
    // It is under the pointer where it was dropped; its old place is empty.
    harness.action("debug-pointer move 400 400");
    harness.action("debug-pointer click");
    settle();
    harness.action("debug-pointer move 840 400");
    harness.action("debug-pointer click");
    assert_eq!(delivered(&mut app), 2);
    settle();
    harness.action("debug-pointer click");
    app.wait_for("the click to reach the window brought up", |state| {
        state.pointer_buttons >= 4
    });
    harness.shutdown();
}

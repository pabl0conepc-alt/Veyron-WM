//! VEYRON WM — Wayland compositor entry point.

#[cfg(feature = "ipc")]
use std::path::Path;
use std::{error::Error, path::PathBuf, sync::Arc, time::Duration};

#[cfg(feature = "ipc")]
use calloop::channel::{channel, Event, Sender};
use calloop::{generic::Generic, EventLoop, Interest, Mode, PostAction};
#[cfg(feature = "config-watch")]
use calloop::{
    timer::{TimeoutAction, Timer},
    LoopHandle,
};
#[cfg(feature = "nested")]
use smithay::{
    backend::{renderer::gles::GlesRenderer, winit},
    reexports::winit::{dpi::LogicalSize, window::Window as WinitWindow},
};
use smithay::{reexports::wayland_server::Display, wayland::socket::ListeningSocketSource};
use veyron_core::Config;
#[cfg(any(feature = "nested", feature = "headless"))]
use veyron_core::Size as VSize;

use state::{ClientState, Veyron};

#[cfg(feature = "ipc")]
mod apps;
mod cursor;
mod decoration;
mod drm;
#[cfg(feature = "ipc")]
mod ipc;
mod lockscreen;
mod notify;
mod state;
mod ui;
#[cfg(feature = "xwayland")]
mod xwayland;

/// Keeps `xwayland-satellite` running while the compositor runs.
#[cfg(feature = "xwayland")]
type XWaylandGuard = Option<xwayland::XWayland>;
#[cfg(not(feature = "xwayland"))]
type XWaylandGuard = Option<std::convert::Infallible>;

/// Start X11 support for the Wayland socket `wayland_display` when the
/// configuration allows it, adding `DISPLAY` to `child_env` on success.
#[cfg(feature = "xwayland")]
fn start_xwayland(
    config: &Config,
    wayland_display: &std::ffi::OsStr,
    child_env: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> XWaylandGuard {
    if !config.behavior.xwayland {
        return None;
    }
    let xwayland = xwayland::XWayland::start(wayland_display)?;
    child_env.push(xwayland.env());
    Some(xwayland)
}

#[cfg(not(feature = "xwayland"))]
fn start_xwayland(
    _: &Config,
    _: &std::ffi::OsStr,
    _: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> XWaylandGuard {
    None
}

/// Whether this binary is the lite edition (`--no-default-features`): a
/// standalone DRM session with no nested or headless backend and no control
/// socket.
const LITE: bool = !cfg!(any(
    feature = "nested",
    feature = "headless",
    feature = "ipc"
));

/// `--help` text, listing only what this build supports.
fn help() -> String {
    let mut text = String::from(
        "VEYRON WM — scrollable tiling Wayland compositor\n\n\
         Usage: veyron [OPTIONS]\n\n\
         Options:\n  \
         -c, --config <PATH>   Configuration file (default: $XDG_CONFIG_HOME/veyron/veyron.toml)\n",
    );
    if cfg!(feature = "ipc") {
        text.push_str(
            "  -s, --socket <PATH>   Control socket (default: $XDG_RUNTIME_DIR/veyron.sock)\n",
        );
    }
    text.push_str(
        "      --print-config    Print the default configuration and exit\n\
         \x20     --check-config    Validate the configuration file and exit\n\
         \x20     --drm             Run as a standalone session on the GPU (from a TTY or a\n\
         \x20                       display manager)\n",
    );
    if cfg!(feature = "nested") {
        text.push_str("      --nested          Run in a window inside a Wayland or X11 session\n");
    }
    if cfg!(feature = "headless") {
        text.push_str(
            "      --headless        Run without a display, GPU or DRM device (for tests/CI)\n",
        );
    }
    text.push_str("      --wayland-display <NAME>\n");
    if cfg!(feature = "headless") {
        text.push_str(
            "                        Wayland socket name (default: wayland-veyron headless,\n\
             \x20                       the first free wayland-N otherwise)\n",
        );
    } else {
        text.push_str(
            "                        Wayland socket name (default: the first free wayland-N)\n",
        );
    }
    if cfg!(any(feature = "nested", feature = "headless")) {
        text.push_str(
            "      --output-size <WxH>\n\
             \x20                       Output size in pixels (default: 1920x1080 headless,\n\
             \x20                       1280x800 for the nested window)\n",
        );
    }
    text.push_str(
        "  -h, --help            Print this help\n\
         \x20 -V, --version         Print the version\n\n",
    );
    if cfg!(feature = "nested") {
        text.push_str(
            "Without a backend option, Veyron runs nested when WAYLAND_DISPLAY or DISPLAY\n\
             names a running session, and as a standalone session (DRM/KMS, libinput,\n\
             libseat) otherwise, which is what a display manager or a TTY login starts.\n",
        );
    } else {
        text.push_str(
            "Veyron runs as a standalone session (DRM/KMS, libinput, libseat), which is\n\
             what a display manager or a TTY login starts.\n",
        );
    }
    if cfg!(feature = "headless") {
        text.push_str(
            "With --headless it serves the real Wayland protocol over a socket without\n\
             rendering, needing only XDG_RUNTIME_DIR.\n",
        );
    }
    text.push_str(
        "Child applications connect through the wayland socket advertised in\n\
         WAYLAND_DISPLAY.\n",
    );
    if cfg!(feature = "ipc") {
        text.push_str("\nControl:  veyronctl state | veyronctl focus left | veyronctl quit\n");
    }
    if LITE {
        text.push_str(
            "\nLite edition: no nested or headless mode, no control socket (veyronctl),\n\
             no animations, Material You schemes or shader decorations.\n",
        );
    }
    text
}

/// Headless bound also retries Wayland client flushes whose buffers were full.
#[cfg(feature = "headless")]
const HEADLESS_WAIT: Duration = Duration::from_millis(50);
/// How long shutdown waits for an in-flight control reply before giving up.
#[cfg(feature = "ipc")]
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

/// How often the configuration file is checked for changes. A stat call every
/// two seconds costs nothing measurable and needs no inotify dependency.
/// Without the `config-watch` feature (lite edition) nothing polls: the
/// `reload` binding (`super+r`) reloads, and an idle compositor never wakes.
#[cfg(feature = "config-watch")]
const CONFIG_POLL: Duration = Duration::from_secs(2);

/// Which backend `--drm`, `--nested` or `--headless` asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendChoice {
    /// Nested inside a running session if there is one, standalone otherwise.
    Auto,
    Drm,
    #[cfg(feature = "nested")]
    Nested,
    #[cfg(feature = "headless")]
    Headless,
}

impl BackendChoice {
    /// Resolve `Auto` from the environment the compositor was started in.
    /// Without the `nested` feature there is nothing to nest in: `Auto` is
    /// always the standalone session.
    fn resolve(self, has_session: bool) -> Self {
        match self {
            #[cfg(feature = "nested")]
            BackendChoice::Auto if has_session => BackendChoice::Nested,
            BackendChoice::Auto => {
                let _ = has_session;
                BackendChoice::Drm
            }
            other => other,
        }
    }
}

/// Whether a Wayland or X11 session is running that a nested window could
/// open in.
#[cfg(feature = "nested")]
fn host_session_present() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

struct Args {
    config: PathBuf,
    #[cfg(feature = "ipc")]
    socket: PathBuf,
    print_config: bool,
    check_config: bool,
    backend: BackendChoice,
    wayland_display: Option<String>,
    /// `None` keeps the mode default (1920x1080 headless, 1280x800 nested).
    #[cfg(any(feature = "nested", feature = "headless"))]
    output_size: Option<VSize>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("veyron: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args = parse_args()?;
    if args.print_config {
        print!("{}", Config::default().to_toml_string()?);
        return Ok(());
    }
    if args.check_config {
        return check_config(&args.config);
    }

    init_tracing();

    // A broken file must not leave the user without a desktop: start with
    // the defaults and say what is wrong in a notification.
    let config = match Config::load_or_default_tolerant(&args.config) {
        Ok((config, warnings)) => {
            for warning in &warnings {
                tracing::warn!(%warning, path = %args.config.display(), "configuration part skipped");
            }
            if !warnings.is_empty() {
                state::report_startup_config_warnings(warnings);
            }
            config
        }
        Err(error) => {
            tracing::error!(%error, path = %args.config.display(), "invalid configuration, using the defaults");
            state::report_startup_config_error(error.to_string());
            Config::default()
        }
    };
    if !args.config.exists() {
        tracing::info!(
            path = %args.config.display(),
            "configuration file not found, using built-in defaults"
        );
    }

    #[cfg(feature = "nested")]
    let has_session = host_session_present();
    #[cfg(not(feature = "nested"))]
    let has_session = false;
    match args.backend.resolve(has_session) {
        #[cfg(feature = "headless")]
        BackendChoice::Headless => run_headless(args, config),
        #[cfg(feature = "nested")]
        BackendChoice::Nested => run_nested(args, config),
        BackendChoice::Drm | BackendChoice::Auto => run_drm(args, config),
    }
}

/// Run the compositor without a rendering backend: real `Display`, real socket,
/// real protocol handlers and the real window model.
///
/// This is the same `calloop` loop as the nested path; `render` is simply a
/// no-op and the display's poll fd is what wakes the loop.
#[cfg(feature = "headless")]
fn run_headless(args: Args, config: Config) -> Result<(), Box<dyn Error>> {
    let output_size = args.output_size.unwrap_or(VSize::new(1920, 1080));
    let mut display: Display<Veyron> = Display::new()?;
    let socket_name = args.wayland_display.as_deref().unwrap_or("wayland-veyron");
    let socket_source = ListeningSocketSource::with_name(socket_name).map_err(|error| {
        format!(
            "could not bind the wayland socket '{socket_name}' ({error}); \
             headless mode needs XDG_RUNTIME_DIR set to a private directory"
        )
    })?;
    let wayland_display = socket_source.socket_name().to_os_string();
    // No XWayland here: headless runs are tests and CI, without X11 apps.
    state::set_child_env(vec![("WAYLAND_DISPLAY".into(), wayland_display.clone())]);

    let mut event_loop: EventLoop<Veyron> = EventLoop::try_new()?;
    let mut state = Veyron::new_headless(
        args.config.clone(),
        config,
        output_size,
        &display.handle(),
        event_loop.handle(),
    )?;
    add_common_sources(&event_loop, &mut display, socket_source)?;
    let control = Control::start(&event_loop, &args)?;

    tracing::info!(
        wayland = %wayland_display.to_string_lossy(),
        width = output_size.w,
        height = output_size.h,
        "VEYRON WM is running headless"
    );

    serve(
        &mut event_loop,
        &mut display,
        &mut state,
        Some(HEADLESS_WAIT),
    )?;

    control.stop();
    tracing::info!("VEYRON WM stopped");
    Ok(())
}

/// Run the compositor loop until `state.exit` is set.
///
/// Each iteration blocks until a source is ready (bounded by `wait`), then
/// dispatches protocol events, advances the window model and flushes. Flushing
/// last means configures produced by `tick` leave in the same iteration.
fn serve(
    event_loop: &mut EventLoop<'static, Veyron>,
    display: &mut Display<Veyron>,
    state: &mut Veyron,
    wait: Option<Duration>,
) -> Result<(), Box<dyn Error>> {
    while !state.exit {
        event_loop.dispatch(state.dispatch_wait(wait), state)?;
        display.dispatch_clients(state)?;
        state.tick()?;
        display.flush_clients()?;
    }
    Ok(())
}

/// The control socket (`veyronctl`) while the compositor runs. Without the
/// `ipc` feature (lite edition) there is none and this is a no-op.
#[cfg(feature = "ipc")]
struct Control {
    activity: veyron_ipc::Activity,
    socket: PathBuf,
}

#[cfg(not(feature = "ipc"))]
struct Control;

impl Control {
    /// Forward control requests to the loop and serve the socket.
    #[cfg(feature = "ipc")]
    fn start(event_loop: &EventLoop<'static, Veyron>, args: &Args) -> Result<Self, Box<dyn Error>> {
        let (ipc_tx, ipc_rx) = channel::<ipc::Job>();
        event_loop
            .handle()
            .insert_source(ipc_rx, |event, _, state| {
                if let Event::Msg(job) = event {
                    state.handle_ipc(job);
                }
            })?;
        let activity = spawn_ipc_server(&args.socket, ipc_tx)?;
        tracing::info!(control = %args.socket.display(), "control socket ready");
        Ok(Self {
            activity,
            socket: args.socket.clone(),
        })
    }

    #[cfg(not(feature = "ipc"))]
    fn start(_: &EventLoop<'static, Veyron>, _: &Args) -> Result<Self, Box<dyn Error>> {
        Ok(Self)
    }

    /// Let the last control reply (for example the `Quit` acknowledgement)
    /// reach its client, then remove the socket so a restart starts clean.
    fn stop(self) {
        #[cfg(feature = "ipc")]
        {
            self.activity.wait_idle(SHUTDOWN_GRACE);
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

/// Serve the control socket on its own thread, forwarding jobs to the loop.
///
/// The returned [`veyron_ipc::Activity`] lets the compositor wait for the last
/// reply (for example the `Quit` acknowledgement) before it exits.
#[cfg(feature = "ipc")]
fn spawn_ipc_server(
    socket: &Path,
    sender: Sender<ipc::Job>,
) -> std::io::Result<veyron_ipc::Activity> {
    let socket = socket.to_path_buf();
    let activity = veyron_ipc::Activity::new();
    let server_activity = activity.clone();
    std::thread::Builder::new()
        .name("veyron-ipc".to_string())
        .spawn(move || {
            let result = veyron_ipc::serve(&socket, &server_activity, move |request| {
                ipc::handle(&sender, request)
            });
            if let Err(error) = result {
                tracing::error!(%error, "control socket stopped");
            }
        })?;
    Ok(activity)
}

/// Run the compositor as a standalone session: it owns the GPU, the displays
/// and the input devices of the seat.
fn run_drm(args: Args, config: Config) -> Result<(), Box<dyn Error>> {
    let mut display: Display<Veyron> = Display::new()?;
    let mut event_loop: EventLoop<Veyron> = EventLoop::try_new()?;
    let (backend, output) = drm::DrmBackend::new(&event_loop.handle())?;

    let socket_source = match args.wayland_display.as_deref() {
        Some(name) => ListeningSocketSource::with_name(name)
            .map_err(|error| format!("could not bind the wayland socket '{name}' ({error})"))?,
        None => ListeningSocketSource::new_auto()?,
    };
    let wayland_display = socket_source.socket_name().to_os_string();
    let mut child_env = vec![
        ("WAYLAND_DISPLAY".into(), wayland_display.clone()),
        ("XDG_SESSION_TYPE".into(), "wayland".into()),
    ];
    // Portals, toolkits and theming tools pick their backend from it; a
    // value set by the display manager wins.
    if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
        child_env.push(("XDG_CURRENT_DESKTOP".into(), "Veyron".into()));
    }
    let _xwayland = start_xwayland(&config, &wayland_display, &mut child_env);
    state::set_child_env(child_env);

    let mut state = Veyron::new_drm(
        args.config.clone(),
        config,
        backend,
        output,
        &display.handle(),
        event_loop.handle(),
    )?;
    add_common_sources(&event_loop, &mut display, socket_source)?;
    let control = Control::start(&event_loop, &args)?;

    tracing::info!(wayland = ?wayland_display, lite = LITE, "VEYRON WM is running");

    serve(&mut event_loop, &mut display, &mut state, None)?;

    control.stop();
    tracing::info!("VEYRON WM stopped");
    Ok(())
}

/// Event sources every session with a socket needs: Wayland clients, their
/// requests and the configuration watcher.
fn add_common_sources(
    event_loop: &EventLoop<'static, Veyron>,
    display: &mut Display<Veyron>,
    socket_source: ListeningSocketSource,
) -> Result<(), Box<dyn Error>> {
    let mut client_display = display.handle();
    event_loop
        .handle()
        .insert_source(socket_source, move |stream, _, _| {
            match client_display.insert_client(stream, Arc::new(ClientState::default())) {
                Ok(_) => tracing::debug!("accepted a wayland client"),
                Err(error) => tracing::warn!(%error, "could not accept a wayland client"),
            }
        })?;

    // Client protocol requests wake calloop directly, so the loop waits for a
    // real source instead of waking at 60 Hz while idle.
    let wakeup = display.backend().poll_fd().try_clone_to_owned()?;
    event_loop.handle().insert_source(
        Generic::new(wakeup, Interest::READ, Mode::Level),
        |_, _, _| Ok::<_, std::io::Error>(PostAction::Continue),
    )?;

    #[cfg(feature = "config-watch")]
    watch_config(&event_loop.handle())?;
    Ok(())
}

/// Run the compositor nested inside an existing Wayland or X11 session.
#[cfg(feature = "nested")]
fn run_nested(args: Args, config: Config) -> Result<(), Box<dyn Error>> {
    let mut display: Display<Veyron> = Display::new()?;
    let size = args.output_size.unwrap_or(VSize::new(1280, 800));
    let attributes = WinitWindow::default_attributes()
        .with_inner_size(LogicalSize::new(f64::from(size.w), f64::from(size.h)))
        .with_title("VEYRON WM")
        .with_visible(true);
    let (backend, winit_loop) = winit::init_from_attributes::<GlesRenderer>(attributes).map_err(|error| {
        format!(
            "could not open the nested backend ({error}); Veyron needs a running Wayland or X11 session"
        )
    })?;

    // The compositor's own Wayland socket. Children inherit WAYLAND_DISPLAY.
    let socket_source = match args.wayland_display.as_deref() {
        Some(name) => ListeningSocketSource::with_name(name)
            .map_err(|error| format!("could not bind the wayland socket '{name}' ({error})"))?,
        None => ListeningSocketSource::new_auto()?,
    };
    let wayland_display = socket_source.socket_name().to_os_string();
    let mut child_env = vec![("WAYLAND_DISPLAY".into(), wayland_display.clone())];
    let _xwayland = start_xwayland(&config, &wayland_display, &mut child_env);
    state::set_child_env(child_env);

    let mut event_loop: EventLoop<Veyron> = EventLoop::try_new()?;
    let mut state = Veyron::new(
        args.config.clone(),
        config,
        backend,
        &display.handle(),
        event_loop.handle(),
    )?;
    event_loop
        .handle()
        .insert_source(winit_loop, |event, _, state: &mut Veyron| {
            state.on_winit_event(event);
        })?;
    add_common_sources(&event_loop, &mut display, socket_source)?;
    let control = Control::start(&event_loop, &args)?;

    tracing::info!(wayland = ?wayland_display, "VEYRON WM is running");

    serve(&mut event_loop, &mut display, &mut state, None)?;

    control.stop();
    tracing::info!("VEYRON WM stopped");
    Ok(())
}

/// Log filter used when `RUST_LOG` is unset or invalid.
const DEFAULT_LOG_FILTER: &str = "veyron=info,warn";

#[cfg(feature = "rich-logging")]
fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Lite logging: `RUST_LOG` takes plain `target=level` directives (for
/// example `veyron=debug,warn`) without the regex engine, and no colours.
#[cfg(not(feature = "rich-logging"))]
fn init_tracing() {
    use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.parse::<Targets>().ok())
        .unwrap_or_else(|| {
            DEFAULT_LOG_FILTER
                .parse()
                .expect("the default log filter parses")
        });
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_ansi(false))
        .with(filter)
        .init();
}

fn parse_args() -> Result<Args, Box<dyn Error>> {
    let mut config = Config::default_path();
    #[cfg(feature = "ipc")]
    let mut socket = veyron_ipc::default_socket_path();
    let mut print_config = false;
    let mut check_config = false;
    let mut backend = BackendChoice::Auto;
    let mut wayland_display = None;
    #[cfg(any(feature = "nested", feature = "headless"))]
    let mut output_size = None;

    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "-c" | "--config" => {
                let path = args.next().ok_or("--config needs a path")?;
                config = PathBuf::from(path);
            }
            #[cfg(feature = "ipc")]
            "-s" | "--socket" => {
                let path = args.next().ok_or("--socket needs a path")?;
                socket = PathBuf::from(path);
            }
            "--print-config" => print_config = true,
            "--check-config" => check_config = true,
            #[cfg(feature = "headless")]
            "--headless" => backend = BackendChoice::Headless,
            "--drm" => backend = BackendChoice::Drm,
            #[cfg(feature = "nested")]
            "--nested" => backend = BackendChoice::Nested,
            "--wayland-display" => {
                wayland_display = Some(args.next().ok_or("--wayland-display needs a name")?);
            }
            #[cfg(any(feature = "nested", feature = "headless"))]
            "--output-size" => {
                let value = args.next().ok_or("--output-size needs WxH")?;
                output_size = Some(parse_size(&value)?);
            }
            "-h" | "--help" => {
                print!("{}", help());
                std::process::exit(0);
            }
            "-V" | "--version" => {
                let edition = if LITE { " (lite)" } else { "" };
                println!("veyron {}{edition}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            // Options of other editions; the arms above win when they exist.
            #[allow(unreachable_patterns)]
            "--nested" | "--headless" | "-s" | "--socket" | "--output-size" => {
                return Err(
                    format!("'{argument}' is not available in this build (try --help)").into(),
                )
            }
            other => return Err(format!("unknown argument '{other}' (try --help)").into()),
        }
    }

    Ok(Args {
        config,
        #[cfg(feature = "ipc")]
        socket,
        print_config,
        check_config,
        backend,
        wayland_display,
        #[cfg(any(feature = "nested", feature = "headless"))]
        output_size,
    })
}

/// Parse `WIDTHxHEIGHT` into an output size.
#[cfg(any(feature = "nested", feature = "headless"))]
fn parse_size(value: &str) -> Result<VSize, Box<dyn Error>> {
    let (width, height) = value
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("invalid size '{value}', expected WxH"))?;
    let width: i32 = width
        .parse()
        .map_err(|_| format!("invalid width in '{value}'"))?;
    let height: i32 = height
        .parse()
        .map_err(|_| format!("invalid height in '{value}'"))?;
    if width <= 0 || height <= 0 {
        return Err(format!("invalid size '{value}', dimensions must be positive").into());
    }
    Ok(VSize::new(width, height))
}

/// Reload the configuration whenever its file changes on disk, so edits apply
/// without a `reload` binding. An invalid file is reported and ignored, and the
/// running configuration stays in effect.
#[cfg(feature = "config-watch")]
fn watch_config(handle: &LoopHandle<'_, Veyron>) -> Result<(), Box<dyn Error>> {
    handle
        .insert_source(Timer::from_duration(CONFIG_POLL), |_, _, state| {
            state.reload_config_if_changed();
            TimeoutAction::ToDuration(CONFIG_POLL)
        })
        .map_err(|error| format!("could not watch the configuration file: {error}"))?;
    Ok(())
}

/// `veyron --check-config`: validate the configuration without starting the
/// compositor, and summarise what it sets.
fn check_config(path: &std::path::Path) -> Result<(), Box<dyn Error>> {
    if !path.exists() {
        println!(
            "{}: no configuration file; the built-in defaults apply \
             (create one with `veyron --print-config > {}`)",
            path.display(),
            path.display()
        );
        return Ok(());
    }
    let (config, warnings) = Config::load_tolerant(path)?;
    if !warnings.is_empty() {
        // List every problem at once, not just the first one.
        for warning in &warnings {
            eprintln!("{}: {warning}", path.display());
        }
        return Err(format!(
            "{} part(s) of the configuration are invalid and would be skipped",
            warnings.len()
        )
        .into());
    }
    let design = &config.theme.design;
    println!(
        "{}: ok — {} bindings, {} rules, {} profiles, {} workspaces, theme {} ({}, {} design)",
        path.display(),
        config.bindings.len(),
        config.rules.rules().len(),
        config.profiles.as_slice().len(),
        config.workspaces.len(),
        config.theme.seed,
        config.theme.mode.as_str(),
        design
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(feature = "nested", feature = "headless"))]
    fn without_a_host_session_veyron_starts_its_own() {
        // A display manager or a TTY login has no WAYLAND_DISPLAY/DISPLAY.
        assert_eq!(BackendChoice::Auto.resolve(false), BackendChoice::Drm);
        assert_eq!(BackendChoice::Auto.resolve(true), BackendChoice::Nested);
        // An explicit choice always wins.
        assert_eq!(BackendChoice::Drm.resolve(true), BackendChoice::Drm);
        assert_eq!(BackendChoice::Nested.resolve(false), BackendChoice::Nested);
        assert_eq!(
            BackendChoice::Headless.resolve(true),
            BackendChoice::Headless
        );
    }

    #[test]
    #[cfg(not(feature = "nested"))]
    fn without_nesting_veyron_always_starts_its_own_session() {
        assert_eq!(BackendChoice::Auto.resolve(true), BackendChoice::Drm);
        assert_eq!(BackendChoice::Auto.resolve(false), BackendChoice::Drm);
    }
}

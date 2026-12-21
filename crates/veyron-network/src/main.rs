//! veyron-network: Wi-Fi and Bluetooth for a Veyron session.
//!
//! The window lists the networks and devices; a worker thread does the
//! D-Bus talking (NetworkManager, BlueZ), reads the state again every few
//! seconds and after every action, and hands the window a fresh snapshot.

mod bluetooth;
mod wifi;

use std::{cell::RefCell, collections::HashMap, path::PathBuf, sync::mpsc, time::Duration};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

/// The Slint UI (`ui/app.slint`), generated at build time.
#[allow(
    missing_debug_implementations,
    clippy::unwrap_used,
    clippy::todo,
    clippy::all
)]
mod ui {
    slint::include_modules!();
}
use ui::{App, Item, Labels, Theme};

const HELP: &str = "\
veyron-network — Wi-Fi and Bluetooth for VEYRON WM

Usage: veyron-network [--page wifi|bluetooth]

Lists the Wi-Fi networks in range (NetworkManager) and the Bluetooth
devices (BlueZ): connect, disconnect, forget, pair. Passwords go to
NetworkManager over D-Bus, never on a command line.

Options:
      --page <PAGE>  Open on `wifi` (default) or `bluetooth`
  -h, --help         Print this help
  -V, --version      Print the version
";

/// What the window asks the worker to do.
#[derive(Debug)]
enum Command {
    Refresh,
    WifiPower(bool),
    WifiScan,
    WifiConnect(wifi::Network, Option<String>),
    WifiDisconnect,
    WifiForget(String),
    BtPower(bool),
    BtScan(bool),
    BtConnect(bluetooth::Device),
    BtDisconnect(bluetooth::Device),
    BtForget(bluetooth::Device),
}

/// Everything the window shows.
#[derive(Debug, Clone, Default)]
struct Snapshot {
    wifi_present: bool,
    wifi_on: bool,
    networks: Vec<wifi::Network>,
    bluetooth: Option<(bluetooth::Adapter, Vec<bluetooth::Device>)>,
}

/// A line under the list after an action.
#[derive(Debug, Clone)]
enum Note {
    Keep,
    Clear,
    Good(String),
    Bad(String),
}

fn portuguese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("pt"))
}

fn pick(pt: &'static str, en: &'static str) -> &'static str {
    if portuguese() {
        pt
    } else {
        en
    }
}

fn labels() -> Labels {
    Labels {
        wifi: "Wi-Fi".into(),
        bluetooth: "Bluetooth".into(),
        turned_on: pick("Ligado", "On").into(),
        scan: pick("Procurar", "Scan").into(),
        scanning: pick("Procurando…", "Scanning…").into(),
        connect: pick("Conectar", "Connect").into(),
        disconnect: pick("Desconectar", "Disconnect").into(),
        forget: pick("Esquecer", "Forget").into(),
        password: pick("Senha da rede", "Network password").into(),
        no_wifi: pick(
            "Nenhuma placa Wi-Fi (ou o NetworkManager não está rodando).",
            "No Wi-Fi card (or NetworkManager is not running).",
        )
        .into(),
        no_bluetooth: pick(
            "Nenhum adaptador Bluetooth (ou o serviço bluetooth está parado).",
            "No Bluetooth adapter (or the bluetooth service is stopped).",
        )
        .into(),
        off_wifi: pick("O Wi-Fi está desligado.", "Wi-Fi is off.").into(),
        off_bluetooth: pick("O Bluetooth está desligado.", "Bluetooth is off.").into(),
        nothing_found: pick("Nada encontrado ainda.", "Nothing found yet.").into(),
    }
}

/// The colours Veyron exported (`colors.json`), else its default scheme.
fn theme() -> Theme {
    let exported = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|state| state.join("veyron/theme/colors.json"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let roles: HashMap<String, String> = match exported
        .as_ref()
        .and_then(|json| json.get("colors"))
        .and_then(|colors| colors.as_object())
    {
        Some(colors) => colors
            .iter()
            .filter_map(|(role, hex)| Some((role.clone(), hex.as_str()?.to_string())))
            .collect(),
        None => veyron_core::theme::ThemeConfig::default()
            .palette()
            .roles
            .into_iter()
            .map(|(role, hex)| (role.to_string(), hex))
            .collect(),
    };
    let colour = |role: &str| {
        roles
            .get(role)
            .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
            .map_or(slint::Color::from_rgb_u8(128, 128, 128), |rgb| {
                slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
            })
    };
    Theme {
        background: colour("surface_container_low"),
        surface: colour("surface_container"),
        surface_high: colour("surface_container_highest"),
        primary: colour("primary"),
        on_primary: colour("on_primary"),
        primary_container: colour("primary_container"),
        on_primary_container: colour("on_primary_container"),
        on_surface: colour("on_surface"),
        on_surface_variant: colour("on_surface_variant"),
        outline: colour("outline"),
        error: colour("error"),
    }
}

/// Signal bars out of NetworkManager's 0–100.
fn bars(strength: u8) -> i32 {
    match strength {
        76.. => 4,
        51..=75 => 3,
        26..=50 => 2,
        6..=25 => 1,
        _ => 0,
    }
}

fn network_item(network: &wifi::Network) -> Item {
    let detail = if network.active {
        pick("Conectado", "Connected")
    } else if network.known {
        pick("Salva", "Saved")
    } else if network.secured {
        pick("Protegida", "Secured")
    } else {
        pick("Aberta", "Open")
    };
    Item {
        name: network.ssid.as_str().into(),
        detail: detail.into(),
        level: bars(network.strength),
        locked: network.secured,
        active: network.active,
        saved: network.known,
    }
}

fn device_item(device: &bluetooth::Device) -> Item {
    let detail = if device.connected {
        pick("Conectado", "Connected")
    } else if device.paired {
        pick("Pareado", "Paired")
    } else {
        pick("Disponível", "Available")
    };
    Item {
        name: device.name.as_str().into(),
        detail: detail.into(),
        level: -1,
        locked: false,
        active: device.connected,
        saved: device.paired,
    }
}

fn wifi_failure(failure: &wifi::Failure) -> String {
    match failure {
        wifi::Failure::WrongPassword => pick("Senha incorreta.", "Wrong password.").to_string(),
        wifi::Failure::NoDevice => pick("Nenhuma placa Wi-Fi.", "No Wi-Fi card.").to_string(),
        wifi::Failure::Other(what) => {
            format!("{} ({what})", pick("Não deu certo", "That did not work"))
        }
    }
}

fn bt_failure(error: &zbus::Error) -> String {
    format!("{} ({error})", pick("Não deu certo", "That did not work"))
}

/// The worker: owns the D-Bus connection, runs one command at a time.
fn work(
    commands: mpsc::Receiver<Command>,
    show: impl Fn(Option<Snapshot>, Note, bool) + Send + 'static,
) {
    let bus = zbus::blocking::Connection::system().ok();
    let wifi = bus.clone().map(wifi::Wifi::new);
    let bluetooth = bus.map(bluetooth::Bluetooth::new);
    let read = || Snapshot {
        wifi_present: wifi.as_ref().is_some_and(wifi::Wifi::has_device),
        wifi_on: wifi.as_ref().is_some_and(wifi::Wifi::enabled),
        networks: wifi
            .as_ref()
            .and_then(|wifi| wifi.networks().ok())
            .unwrap_or_default(),
        bluetooth: bluetooth.as_ref().and_then(bluetooth::Bluetooth::read),
    };
    if let Some(wifi) = &wifi {
        let _ = wifi.scan();
    }
    show(Some(read()), Note::Keep, false);
    loop {
        let command = match commands.recv_timeout(Duration::from_secs(4)) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => Command::Refresh,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if !matches!(command, Command::Refresh) {
            show(None, Note::Clear, true);
        }
        let adapter = || {
            bluetooth
                .as_ref()
                .and_then(|bt| bt.read())
                .map(|(adapter, _)| adapter.path)
        };
        let note = match (command, wifi.as_ref(), bluetooth.as_ref()) {
            (Command::Refresh, _, _) => Note::Keep,
            (Command::WifiPower(on), Some(wifi), _) => match wifi.set_enabled(on) {
                Ok(()) => Note::Clear,
                Err(failure) => Note::Bad(wifi_failure(&failure)),
            },
            (Command::WifiScan, Some(wifi), _) => match wifi.scan() {
                Ok(()) => Note::Good(pick("Procurando redes…", "Looking for networks…").into()),
                Err(failure) => Note::Bad(wifi_failure(&failure)),
            },
            (Command::WifiConnect(network, password), Some(wifi), _) => {
                let ssid = network.ssid.clone();
                match wifi.connect(&network, password.as_deref()) {
                    Ok(()) => {
                        Note::Good(format!("{} {ssid}.", pick("Conectado a", "Connected to")))
                    }
                    Err(failure) => Note::Bad(wifi_failure(&failure)),
                }
            }
            (Command::WifiDisconnect, Some(wifi), _) => match wifi.disconnect() {
                Ok(()) => Note::Clear,
                Err(failure) => Note::Bad(wifi_failure(&failure)),
            },
            (Command::WifiForget(ssid), Some(wifi), _) => match wifi.forget(&ssid) {
                Ok(()) => Note::Good(format!("{} {ssid}.", pick("Esquecida:", "Forgot"))),
                Err(failure) => Note::Bad(wifi_failure(&failure)),
            },
            (Command::BtPower(on), _, Some(bt)) => {
                match adapter().map(|path| bt.set_powered(&path, on)) {
                    Some(Ok(())) | None => Note::Clear,
                    Some(Err(error)) => Note::Bad(bt_failure(&error)),
                }
            }
            (Command::BtScan(on), _, Some(bt)) => {
                match adapter().map(|path| bt.set_discovering(&path, on)) {
                    Some(Ok(())) | None => Note::Clear,
                    Some(Err(error)) => Note::Bad(bt_failure(&error)),
                }
            }
            (Command::BtConnect(device), _, Some(bt)) => match bt.connect(&device) {
                Ok(()) => Note::Good(format!(
                    "{} {}.",
                    pick("Conectado a", "Connected to"),
                    device.name
                )),
                Err(error) => Note::Bad(bt_failure(&error)),
            },
            (Command::BtDisconnect(device), _, Some(bt)) => match bt.disconnect(&device) {
                Ok(()) => Note::Clear,
                Err(error) => Note::Bad(bt_failure(&error)),
            },
            (Command::BtForget(device), _, Some(bt)) => {
                match adapter().map(|path| bt.forget(&path, &device)) {
                    Some(Ok(())) | None => Note::Clear,
                    Some(Err(error)) => Note::Bad(bt_failure(&error)),
                }
            }
            _ => Note::Bad(
                pick(
                    "Sem acesso ao barramento do sistema (D-Bus).",
                    "No system bus (D-Bus).",
                )
                .into(),
            ),
        };
        show(Some(read()), note, false);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|argument| argument == "-h" || argument == "--help")
    {
        print!("{HELP}");
        return Ok(());
    }
    if args
        .iter()
        .any(|argument| argument == "-V" || argument == "--version")
    {
        println!("veyron-network {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let bluetooth_page = args
        .windows(2)
        .any(|pair| pair[0] == "--page" && pair[1] == "bluetooth")
        || args.iter().any(|argument| argument == "--page=bluetooth");

    let app = App::new()?;
    // After App::new: the platform must exist first.
    slint::set_xdg_app_id("veyron-network")?;
    app.set_theme(theme());
    app.set_labels(labels());
    app.set_tab(i32::from(bluetooth_page));

    let (commands, receiver) = mpsc::channel::<Command>();

    let weak = app.as_weak();
    // The worker's updates land on the UI thread.
    let deliver = {
        let weak = weak.clone();
        move |snapshot: Option<Snapshot>, note: Note, working: bool| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = weak.upgrade() else {
                    return;
                };
                app.set_working(working);
                match note {
                    Note::Keep => {}
                    Note::Clear => app.set_status(SharedString::new()),
                    Note::Good(text) => {
                        app.set_status(text.into());
                        app.set_status_bad(false);
                    }
                    Note::Bad(text) => {
                        app.set_status(text.into());
                        app.set_status_bad(true);
                    }
                }
                if let Some(snapshot) = snapshot {
                    SHOWN.with(|shown| {
                        apply(&app, &shown.borrow(), &snapshot);
                        *shown.borrow_mut() = snapshot;
                    });
                }
            });
        }
    };
    std::thread::spawn(move || work(receiver, deliver));

    let send = {
        let commands = commands.clone();
        move |command: Command| {
            let _ = commands.send(command);
        }
    };
    let network_at = |index: i32| {
        SHOWN.with(|shown| {
            shown
                .borrow()
                .networks
                .get(usize::try_from(index).ok()?)
                .cloned()
        })
    };
    let device_at = |index: i32| {
        SHOWN.with(|shown| {
            let shown = shown.borrow();
            shown
                .bluetooth
                .as_ref()?
                .1
                .get(usize::try_from(index).ok()?)
                .cloned()
        })
    };

    let s = send.clone();
    app.on_wifi_power(move |on| s(Command::WifiPower(on)));
    let s = send.clone();
    app.on_wifi_scan(move || s(Command::WifiScan));
    let s = send.clone();
    app.on_wifi_connect(move |index, password| {
        if let Some(network) = network_at(index) {
            let password = (!password.is_empty()).then(|| password.to_string());
            s(Command::WifiConnect(network, password));
        }
    });
    let s = send.clone();
    app.on_wifi_disconnect(move || s(Command::WifiDisconnect));
    let s = send.clone();
    app.on_wifi_forget(move |index| {
        if let Some(network) = network_at(index) {
            s(Command::WifiForget(network.ssid));
        }
    });
    let s = send.clone();
    app.on_bt_power(move |on| s(Command::BtPower(on)));
    let s = send.clone();
    app.on_bt_scan(move |on| s(Command::BtScan(on)));
    let s = send.clone();
    app.on_bt_connect(move |index| {
        if let Some(device) = device_at(index) {
            s(Command::BtConnect(device));
        }
    });
    let s = send.clone();
    app.on_bt_disconnect(move |index| {
        if let Some(device) = device_at(index) {
            s(Command::BtDisconnect(device));
        }
    });
    let s = send;
    app.on_bt_forget(move |index| {
        if let Some(device) = device_at(index) {
            s(Command::BtForget(device));
        }
    });

    app.run()?;
    // Leave the adapter as it was: stop a scan this window started.
    let _ = commands.send(Command::BtScan(false));
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}

thread_local! {
    /// What the window shows now (UI thread only).
    static SHOWN: RefCell<Snapshot> = RefCell::default();
}

/// Put `snapshot` on screen, keeping the open row on the same network or
/// device when the list reorders.
fn apply(app: &App, before: &Snapshot, snapshot: &Snapshot) {
    let selected = usize::try_from(app.get_selected()).ok();
    let open_name = if app.get_tab() == 0 {
        selected
            .and_then(|index| before.networks.get(index))
            .map(|network| network.ssid.clone())
    } else {
        selected
            .and_then(|index| before.bluetooth.as_ref()?.1.get(index))
            .map(|device| device.path.to_string())
    };

    app.set_wifi_present(snapshot.wifi_present);
    app.set_wifi_on(snapshot.wifi_on);
    app.set_networks(ModelRc::new(VecModel::from(
        snapshot
            .networks
            .iter()
            .map(network_item)
            .collect::<Vec<_>>(),
    )));
    let (present, on, scanning, devices) = match &snapshot.bluetooth {
        Some((adapter, devices)) => (
            true,
            adapter.powered,
            adapter.discovering,
            devices.iter().map(device_item).collect(),
        ),
        None => (false, false, false, Vec::new()),
    };
    app.set_bt_present(present);
    app.set_bt_on(on);
    app.set_bt_scanning(scanning);
    app.set_devices(ModelRc::new(VecModel::from(devices)));

    let reopened = open_name.and_then(|name| {
        if app.get_tab() == 0 {
            snapshot
                .networks
                .iter()
                .position(|network| network.ssid == name)
        } else {
            snapshot
                .bluetooth
                .as_ref()?
                .1
                .iter()
                .position(|device| device.path.as_str() == name)
        }
    });
    app.set_selected(reopened.map_or(-1, |index| i32::try_from(index).unwrap_or(-1)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_turns_into_bars() {
        assert_eq!(bars(100), 4);
        assert_eq!(bars(60), 3);
        assert_eq!(bars(30), 2);
        assert_eq!(bars(10), 1);
        assert_eq!(bars(0), 0);
    }
}

//! veryon-polkit: the polkit authentication agent of a Veryon session.
//!
//! It registers with polkitd for this login session. When an app asks for
//! an admin action (`pkexec`, a disk tool, a package manager), polkitd calls
//! `BeginAuthentication` here; the dialog asks for the password and polkit's
//! own helper checks it (see `helper`). The call is answered only when the
//! dialog is done: success, or the `Cancelled` error.

mod helper;
mod users;

use std::{cell::RefCell, collections::HashMap, path::PathBuf};

use slint::{ComponentHandle, SharedString, VecModel};
use zbus::zvariant::{OwnedValue, Value};

use users::Identity;

/// The Slint UI (`ui/dialog.slint`), generated at build time.
#[allow(
    missing_debug_implementations,
    clippy::unwrap_used,
    clippy::todo,
    clippy::all
)]
mod ui {
    slint::include_modules!();
}
use ui::{Dialog, Theme};

const AGENT_PATH: &str = "/org/veryon/PolkitAgent";

const HELP: &str = "\
veryon-polkit — the polkit authentication agent of VERYON DE

Usage: veryon-polkit

Veryon starts it with the session. It asks for the admin password when an
app needs it (pkexec, disk and package tools) and exits quietly when another
agent already serves the session.

Options:
  -h, --help     Print this help
  -V, --version  Print the version
";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
}

/// One request, as the dialog needs it.
struct Request {
    action: String,
    message: String,
    cookie: String,
    users: Vec<String>,
}

struct Agent;

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> Result<(), AgentError> {
        let identities: Vec<Identity> = identities.iter().filter_map(identity).collect();
        let users = users::names_here(&identities);
        if users.is_empty() {
            return Err(AgentError::Failed("no user may answer this request".into()));
        }
        let (answer, answered) = async_channel::bounded(1);
        let request = Request {
            action: action_id,
            message,
            cookie,
            users,
        };
        slint::invoke_from_event_loop(move || dialogs::open(request, answer))
            .map_err(|error| AgentError::Failed(error.to_string()))?;
        match answered.recv().await {
            Ok(true) => Ok(()),
            _ => Err(AgentError::Cancelled("the dialog was dismissed".into())),
        }
    }

    async fn cancel_authentication(&self, cookie: String) {
        let _ = slint::invoke_from_event_loop(move || dialogs::cancel(&cookie));
    }
}

/// `("unix-user", {"uid": 1000})` and `("unix-group", {"gid": 998})`.
fn identity((kind, details): &(String, HashMap<String, OwnedValue>)) -> Option<Identity> {
    let number = |key: &str| -> Option<u32> {
        match &**details.get(key)? {
            Value::U32(number) => Some(*number),
            Value::I32(number) => u32::try_from(*number).ok(),
            Value::U64(number) => u32::try_from(*number).ok(),
            Value::I64(number) => u32::try_from(*number).ok(),
            _ => None,
        }
    };
    match kind.as_str() {
        "unix-user" => number("uid").map(Identity::User),
        "unix-group" => number("gid").map(Identity::Group),
        _ => None,
    }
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

/// The colours Veryon exported (`colors.json`), else its default scheme.
fn theme() -> Theme {
    let exported = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|state| state.join("veryon/theme/colors.json"))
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
        None => veryon_core::theme::ThemeConfig::default()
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
        on_surface: colour("on_surface"),
        on_surface_variant: colour("on_surface_variant"),
        outline: colour("outline"),
        error: colour("error"),
    }
}

/// The open dialogs: they live on the UI thread.
mod dialogs {
    use super::*;

    struct Open {
        cookie: String,
        dialog: Dialog,
        answer: async_channel::Sender<bool>,
    }

    thread_local! {
        static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
    }

    /// Close the dialog of `cookie` and answer polkitd.
    fn finish(cookie: &str, success: bool) {
        let open = OPEN.with(|open| {
            let mut open = open.borrow_mut();
            let at = open.iter().position(|entry| entry.cookie == cookie)?;
            Some(open.remove(at))
        });
        if let Some(open) = open {
            let _ = open.dialog.hide();
            let _ = open.answer.try_send(success);
        }
    }

    pub fn cancel(cookie: &str) {
        finish(cookie, false);
    }

    pub fn open(request: Request, answer: async_channel::Sender<bool>) {
        let dialog = match Dialog::new() {
            Ok(dialog) => dialog,
            Err(error) => {
                eprintln!("veryon-polkit: cannot open the dialog: {error}");
                let _ = answer.try_send(false);
                return;
            }
        };
        // Names the window for the compositor and window rules.
        let _ = slint::set_xdg_app_id("veryon-polkit");
        dialog.set_theme(theme());
        dialog.set_heading(pick("Autenticação necessária", "Authentication required").into());
        dialog.set_message(request.message.as_str().into());
        dialog.set_action(request.action.as_str().into());
        dialog.set_users(
            std::rc::Rc::new(VecModel::from(
                request
                    .users
                    .iter()
                    .map(|user| SharedString::from(user.as_str()))
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        dialog.set_user_label(pick("Usuário", "User").into());
        dialog.set_password_hint(pick("Senha", "Password").into());
        dialog.set_cancel_label(pick("Cancelar", "Cancel").into());
        dialog.set_ok_label(pick("Autenticar", "Authenticate").into());

        let cookie = request.cookie.clone();
        dialog.on_cancel(move || cancel(&cookie));

        let cookie = request.cookie.clone();
        dialog.window().on_close_requested(move || {
            cancel(&cookie);
            slint::CloseRequestResponse::HideWindow
        });

        let weak = dialog.as_weak();
        let cookie = request.cookie.clone();
        let users = request.users.clone();
        dialog.on_authenticate(move |index, password| {
            let Some(user) = users.get(usize::try_from(index).unwrap_or(0)).cloned() else {
                return;
            };
            if let Some(dialog) = weak.upgrade() {
                dialog.set_busy(true);
                dialog.set_error(SharedString::new());
            }
            let weak = weak.clone();
            let cookie = cookie.clone();
            let password = password.to_string();
            std::thread::spawn(move || {
                let outcome = helper::authenticate(&user, &cookie, &password);
                drop(password);
                let _ = slint::invoke_from_event_loop(move || match outcome {
                    Ok(helper::Outcome::Success) => finish(&cookie, true),
                    Ok(helper::Outcome::Failure(messages)) => {
                        if let Some(dialog) = weak.upgrade() {
                            let said = messages
                                .into_iter()
                                .filter(|message| {
                                    !message.eq_ignore_ascii_case("Authentication failure")
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            let wrong = pick(
                                "Senha incorreta. Tente de novo.",
                                "Wrong password. Try again.",
                            );
                            dialog.set_error(
                                if said.is_empty() {
                                    wrong.to_string()
                                } else {
                                    said
                                }
                                .into(),
                            );
                            dialog.set_busy(false);
                            dialog.invoke_clear();
                        }
                    }
                    Err(error) => {
                        if let Some(dialog) = weak.upgrade() {
                            dialog.set_error(
                                format!(
                                    "{} ({error})",
                                    pick(
                                        "Não deu para conferir a senha",
                                        "Could not check the password"
                                    )
                                )
                                .into(),
                            );
                            dialog.set_busy(false);
                        }
                    }
                });
            });
        });

        if let Err(error) = dialog.show() {
            eprintln!("veryon-polkit: cannot show the dialog: {error}");
            let _ = answer.try_send(false);
            return;
        }
        OPEN.with(|open| {
            open.borrow_mut().push(Open {
                cookie: request.cookie,
                dialog,
                answer,
            });
        });
    }
}

/// This login session's id, from the environment or logind.
fn session_id(system: &zbus::blocking::Connection) -> zbus::Result<String> {
    if let Some(id) = std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty())
    {
        return Ok(id);
    }
    let manager = zbus::blocking::Proxy::new(
        system,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    let path: zbus::zvariant::OwnedObjectPath =
        manager.call("GetSessionByPID", &(std::process::id()))?;
    let session = zbus::blocking::Proxy::new(
        system,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )?;
    session.get_property("Id")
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
        println!("veryon-polkit {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // A dialog with a made-up request and no polkit, to look at it.
    if std::env::var_os("VERYON_POLKIT_PREVIEW").is_some() {
        let (answer, _answered) = async_channel::bounded(1);
        dialogs::open(
            Request {
                action: "org.freedesktop.policykit.exec".into(),
                message: pick(
                    "A autenticação é necessária para executar `/usr/bin/true' como o superusuário",
                    "Authentication is needed to run `/usr/bin/true' as the super user",
                )
                .into(),
                cookie: "preview".into(),
                users: vec!["pablo".into(), "root".into()],
            },
            answer,
        );
        slint::run_event_loop()?;
        return Ok(());
    }

    let system = zbus::blocking::connection::Builder::system()?
        .serve_at(AGENT_PATH, Agent)?
        .build()?;
    let session = session_id(&system)?;
    let authority = zbus::blocking::Proxy::new(
        &system,
        "org.freedesktop.PolicyKit1",
        "/org/freedesktop/PolicyKit1/Authority",
        "org.freedesktop.PolicyKit1.Authority",
    )?;
    let mut subject: HashMap<&str, Value> = HashMap::new();
    subject.insert("session-id", Value::from(session.as_str()));
    let locale = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());
    let registered: zbus::Result<()> = authority.call(
        "RegisterAuthenticationAgent",
        &(("unix-session", subject), locale.as_str(), AGENT_PATH),
    );
    if let Err(error) = registered {
        // Another agent (KDE's, GNOME's) already answers for this session.
        if error.to_string().contains("already exists") {
            eprintln!("veryon-polkit: another authentication agent serves this session");
            return Ok(());
        }
        return Err(error.into());
    }
    eprintln!("veryon-polkit: registered for session {session}");

    // No window until a request comes: the event loop waits for them.
    slint::run_event_loop_until_quit()?;
    drop(system);
    Ok(())
}

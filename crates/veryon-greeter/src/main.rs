//! veryon-greeter: the login screen for greetd, in Veryon's style.
//!
//! greetd runs it in a kiosk compositor (`cage -s -- veryon-greeter`). It
//! shows the clock, the people who can log in, a password field, the
//! sessions installed and the power buttons; the login itself is a
//! conversation with greetd on a worker thread, so the screen never blocks.

mod greetd;
mod system;

use std::{rc::Rc, sync::mpsc, time::Duration};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

/// The Slint UI (`ui/greeter.slint`), generated at build time.
#[allow(
    missing_debug_implementations,
    clippy::unwrap_used,
    clippy::todo,
    clippy::all
)]
mod ui {
    slint::include_modules!();
}
use ui::{Greeter, Labels, Person, Theme};

/// Whether a click on power button `which` (0 suspend, 1 restart, 2 power
/// off) acts now, given the button armed by an earlier click (-1 for none).
/// Restart and power off act only on the second click of the same button.
fn power_goes(armed: i32, which: i32) -> bool {
    which == 0 || armed == which
}

const HELP: &str = "\
veryon-greeter — the login screen of VERYON DE, for greetd

Usage: veryon-greeter [--demo] [--windowed]

Run by greetd inside a kiosk compositor, e.g. in /etc/greetd/config.toml:

  [default_session]
  command = \"cage -s -- veryon-greeter\"
  user = \"greeter\"

Options:
      --demo       Try the screen without greetd: any user, the password
                   `demo`; prints the session it would start and exits
      --windowed   Not full screen (with --demo, to look at it)
  -h, --help       Print this help
  -V, --version    Print the version

Settings: /etc/veryon/greeter.conf (background, seed, mode, session).
";

fn pick(pt: &'static str, en: &'static str) -> &'static str {
    if system::portuguese() {
        pt
    } else {
        en
    }
}

/// The colours: the theme's scheme from the configured seed.
fn theme(settings: &system::Settings) -> Theme {
    let mut config = veryon_core::theme::ThemeConfig::default();
    if let Some(seed) = &settings.seed {
        config.seed = seed.clone();
    }
    if settings.light {
        config.mode = veryon_core::ThemeMode::Light;
    }
    let palette = config.palette();
    let colour = |role: &str| {
        palette
            .roles
            .iter()
            .find(|(name, _)| **name == role)
            .and_then(|(_, hex)| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
            .map_or(slint::Color::from_rgb_u8(128, 128, 128), |rgb| {
                slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
            })
    };
    Theme {
        background: colour("surface_container_lowest"),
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

/// The time and the date, as `date` writes them in the system's language.
fn clock() -> (String, String) {
    let format = if system::portuguese() {
        "+%H:%M|%A, %-d de %B"
    } else {
        "+%H:%M|%A, %B %-d"
    };
    let mut command = std::process::Command::new("date");
    command.arg(format);
    if system::portuguese() && std::env::var_os("LANG").is_none() {
        command.env("LC_TIME", "pt_BR.UTF-8");
    }
    let text = command
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default();
    match text.split_once('|') {
        Some((time, date)) => {
            let mut date = date.to_string();
            // "segunda-feira, 21 de dezembro" reads better capitalised.
            if let Some(first) = date.get(..1) {
                date = first.to_uppercase() + &date[1..];
            }
            (time.to_string(), date)
        }
        None => (String::new(), String::new()),
    }
}

/// What the window asks the worker.
#[derive(Debug)]
enum Ask {
    Begin {
        user: String,
        password: String,
        cmd: Vec<String>,
        env: Vec<String>,
    },
    Answer(String),
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|argument| argument == flag);
    if has("-h") || has("--help") {
        print!("{HELP}");
        return Ok(());
    }
    if has("-V") || has("--version") {
        println!("veryon-greeter {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let demo = has("--demo");
    let portuguese = system::portuguese();

    // The daemon first: without greetd there is nothing to log in to.
    let daemon: Box<dyn greetd::Daemon> = if demo {
        Box::new(greetd::Demo::default())
    } else {
        Box::new(greetd::Socket::connect()?)
    };

    let settings_path = std::env::var_os("VERYON_GREETER_SETTINGS").map_or_else(
        || std::path::PathBuf::from(system::SETTINGS),
        std::path::PathBuf::from,
    );
    let settings = std::fs::read_to_string(settings_path)
        .map(|text| system::parse_settings(&text))
        .unwrap_or_default();
    let users = system::users();
    let sessions = system::sessions(portuguese);
    let last = system::last();

    let app = Greeter::new()?;
    // After Greeter::new: the platform must exist first.
    slint::set_xdg_app_id("veryon-greeter")?;
    app.set_theme(theme(&settings));
    app.set_labels(Labels {
        login: pick("Entrar", "Log in").into(),
        logging_in: pick("Entrando…", "Logging in…").into(),
        session: pick("Sessão", "Session").into(),
        suspend: pick("Suspender", "Suspend").into(),
        reboot: pick("Reiniciar", "Restart").into(),
        poweroff: pick("Desligar", "Power off").into(),
        confirm: pick("Confirmar?", "Confirm?").into(),
    });
    app.set_prompt(pick("Senha", "Password").into());

    if let Some(path) = settings.background.as_deref().filter(|path| path.is_file()) {
        if let Ok(image) = slint::Image::load_from_path(path) {
            app.set_background_image(image);
            app.set_has_background(true);
        }
    }

    let people: Vec<Person> = users
        .iter()
        .map(|user| {
            let avatar = user
                .avatar
                .as_deref()
                .and_then(|path| slint::Image::load_from_path(path).ok());
            Person {
                shown: user.shown.as_str().into(),
                initial: user
                    .shown
                    .chars()
                    .next()
                    .map(|first| first.to_uppercase().to_string())
                    .unwrap_or_default()
                    .into(),
                has_avatar: avatar.is_some(),
                avatar: avatar.unwrap_or_default(),
            }
        })
        .collect();
    app.set_people_names(ModelRc::new(VecModel::from(
        users
            .iter()
            .map(|user| SharedString::from(user.shown.as_str()))
            .collect::<Vec<_>>(),
    )));
    app.set_people(ModelRc::new(VecModel::from(people)));
    if let Some(index) = last
        .user
        .as_ref()
        .and_then(|name| users.iter().position(|user| &user.name == name))
    {
        app.set_person(index as i32);
    }

    app.set_sessions(ModelRc::new(VecModel::from(
        sessions
            .iter()
            .map(|session| SharedString::from(session.name.as_str()))
            .collect::<Vec<_>>(),
    )));
    let wanted_session = last.session.or(settings.session);
    if let Some(index) = wanted_session
        .as_ref()
        .and_then(|id| sessions.iter().position(|session| &session.id == id))
    {
        app.set_session(index as i32);
    }
    if users.is_empty() {
        app.set_message(pick("Nenhum usuário pode entrar.", "No one can log in.").into());
        app.set_message_bad(true);
    }
    if sessions.is_empty() {
        app.set_message(pick("Nenhuma sessão instalada.", "No session is installed.").into());
        app.set_message_bad(true);
    }

    // The conversation with greetd, off the window's thread.
    let (to_worker, asks) = mpsc::channel::<Ask>();
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let mut login = greetd::Login::new(daemon);
        for ask in asks {
            let step = match ask {
                Ask::Begin {
                    user,
                    password,
                    cmd,
                    env,
                } => {
                    let step = login.begin(&user, password, cmd.clone(), env);
                    if step == greetd::Step::Started && demo {
                        println!("veryon-greeter: would start {cmd:?} for {user}");
                    }
                    step
                }
                Ask::Answer(text) => login.answer(text),
            };
            let notes = login.notes.join("\n");
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = weak.upgrade() {
                    show_step(&app, step, &notes);
                }
            });
        }
    });

    // The worker owns the login; the window remembers whether it is in one.
    let users = Rc::new(users);
    let sessions = Rc::new(sessions);
    {
        let weak = app.as_weak();
        let users = Rc::clone(&users);
        let sessions = Rc::clone(&sessions);
        let to_worker = to_worker.clone();
        app.on_submit(move |text| {
            let Some(app) = weak.upgrade() else { return };
            if app.get_busy() {
                return;
            }
            // Answering a question the system asked after the password.
            if app.get_asking() {
                app.set_busy(true);
                let _ = to_worker.send(Ask::Answer(text.to_string()));
                return;
            }
            let Some(user) = users.get(app.get_person().max(0) as usize) else {
                return;
            };
            let Some(session) = sessions.get(app.get_session().max(0) as usize) else {
                app.set_message(
                    pick("Nenhuma sessão instalada.", "No session is installed.").into(),
                );
                app.set_message_bad(true);
                return;
            };
            if text.is_empty() {
                return;
            }
            system::remember(&user.name, &session.id);
            app.set_busy(true);
            app.set_message(SharedString::new());
            let _ = to_worker.send(Ask::Begin {
                user: user.name.clone(),
                password: text.to_string(),
                cmd: session.command(),
                env: session.environment(),
            });
        });
    }
    {
        let weak = app.as_weak();
        app.on_person_changed(move |_| {
            if let Some(app) = weak.upgrade() {
                app.set_message(SharedString::new());
                app.set_prompt(pick("Senha", "Password").into());
                app.set_secret(true);
                app.set_asking(false);
                app.set_clear_token(app.get_clear_token() + 1);
            }
        });
    }
    app.on_session_changed(|_| {});
    // Restart and power off ask for a second click within a few seconds, so
    // a stray click does not turn the machine off. Suspend goes at once.
    let disarm = Rc::new(slint::Timer::default());
    let weak = app.as_weak();
    app.on_power(move |which| {
        let Some(app) = weak.upgrade() else { return };
        if !power_goes(app.get_armed(), which) {
            app.set_armed(which);
            let weak = app.as_weak();
            disarm.start(
                slint::TimerMode::SingleShot,
                Duration::from_secs(4),
                move || {
                    if let Some(app) = weak.upgrade() {
                        app.set_armed(-1);
                    }
                },
            );
            return;
        }
        disarm.stop();
        app.set_armed(-1);
        let verb = match which {
            0 => "suspend",
            1 => "reboot",
            _ => "poweroff",
        };
        if demo {
            println!("veryon-greeter: would run systemctl {verb}");
            return;
        }
        let _ = std::process::Command::new("systemctl").arg(verb).spawn();
    });

    // The clock.
    let (time, date) = clock();
    app.set_clock(time.into());
    app.set_date(date.into());
    let ticker = slint::Timer::default();
    {
        let weak = app.as_weak();
        ticker.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(2),
            move || {
                if let Some(app) = weak.upgrade() {
                    let (time, date) = clock();
                    app.set_clock(time.into());
                    app.set_date(date.into());
                }
            },
        );
    }

    if !has("--windowed") {
        app.window().set_fullscreen(true);
    }
    app.run()?;
    drop(to_worker);
    Ok(())
}

/// Show where the login stands; once the session is set, leave.
fn show_step(app: &Greeter, step: greetd::Step, notes: &str) {
    app.set_busy(false);
    app.set_asking(matches!(step, greetd::Step::Ask { .. }));
    match step {
        greetd::Step::Started => {
            // greetd starts the session when the greeter is gone.
            app.set_busy(true);
            let _ = slint::quit_event_loop();
        }
        greetd::Step::Ask { prompt, secret } => {
            app.set_prompt(prompt.into());
            app.set_secret(secret);
            app.set_message(notes.into());
            app.set_message_bad(false);
            app.set_clear_token(app.get_clear_token() + 1);
        }
        greetd::Step::Refused => {
            app.set_prompt(pick("Senha", "Password").into());
            app.set_secret(true);
            let refused = pick(
                "Senha incorreta. Tente de novo.",
                "Wrong password. Try again.",
            );
            let text = if notes.is_empty() {
                refused.to_string()
            } else {
                format!("{refused}\n{notes}")
            };
            app.set_message(text.into());
            app.set_message_bad(true);
            app.set_clear_token(app.get_clear_token() + 1);
        }
        greetd::Step::Failed(reason) => {
            app.set_prompt(pick("Senha", "Password").into());
            app.set_secret(true);
            app.set_message(
                format!(
                    "{}: {reason}",
                    pick("Não foi possível entrar", "Could not log in")
                )
                .into(),
            );
            app.set_message_bad(true);
            app.set_clear_token(app.get_clear_token() + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::power_goes;

    #[test]
    fn restart_and_power_off_need_a_second_click() {
        // Suspend goes at once.
        assert!(power_goes(-1, 0));
        // The first click on restart or power off only arms it.
        assert!(!power_goes(-1, 1));
        assert!(!power_goes(-1, 2));
        // A click on another button arms that one instead.
        assert!(!power_goes(1, 2));
        assert!(!power_goes(2, 1));
        // The second click on the armed button acts.
        assert!(power_goes(1, 1));
        assert!(power_goes(2, 2));
    }
}

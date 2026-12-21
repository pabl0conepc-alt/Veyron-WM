//! What the login screen reads from the system: the people who can log in,
//! the sessions they can start, the greeter's own settings, and the last
//! choice (kept for the next boot).

use std::path::{Path, PathBuf};

/// Someone who can log in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// The full name from `/etc/passwd`, or the login name.
    pub shown: String,
    pub avatar: Option<PathBuf>,
}

/// Ordinary accounts in `passwd`: uid 1000 to 59999 with a login shell.
pub fn users_from(passwd: &str) -> Vec<User> {
    let mut users: Vec<(u32, User)> = passwd
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            let [name, _, uid, _, gecos, _, shell] = fields.as_slice() else {
                return None;
            };
            let uid: u32 = uid.parse().ok()?;
            let no_login = ["nologin", "false"]
                .iter()
                .any(|refusal| shell.ends_with(refusal));
            if !(1000..60000).contains(&uid) || no_login || name.is_empty() {
                return None;
            }
            let full = gecos.split(',').next().unwrap_or("").trim();
            Some((
                uid,
                User {
                    name: (*name).to_string(),
                    shown: if full.is_empty() { name } else { full }.to_string(),
                    avatar: None,
                },
            ))
        })
        .collect();
    users.sort_by_key(|(uid, _)| *uid);
    users.into_iter().map(|(_, user)| user).collect()
}

pub fn users() -> Vec<User> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    users_from(&passwd)
        .into_iter()
        .map(|mut user| {
            // AccountsService keeps pictures where the greeter can read them;
            // the user's own ~/.face is usually behind a closed home.
            let candidates = [
                PathBuf::from("/var/lib/AccountsService/icons").join(&user.name),
                PathBuf::from("/home").join(&user.name).join(".face"),
            ];
            user.avatar = candidates.into_iter().find(|path| path.is_file());
            user
        })
        .collect()
}

/// A session from `wayland-sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The desktop file's name without `.desktop`.
    pub id: String,
    pub name: String,
    pub exec: String,
    /// `DesktopNames`, for `XDG_CURRENT_DESKTOP`.
    pub desktops: String,
}

impl Session {
    /// What greetd runs: the `Exec` line as one string. greetd joins `cmd`
    /// with spaces after `exec ` in its own `sh -c`, so the shell already
    /// parses the line; wrapping it in another `sh -c` would leave a bare
    /// `exec` that ends the session at once.
    pub fn command(&self) -> Vec<String> {
        vec![self.exec.clone()]
    }

    pub fn environment(&self) -> Vec<String> {
        let desktops = if self.desktops.is_empty() {
            self.id.clone()
        } else {
            self.desktops
                .replace(';', ":")
                .trim_end_matches(':')
                .to_string()
        };
        vec![
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_SESSION_DESKTOP={}", self.id),
            format!("XDG_CURRENT_DESKTOP={desktops}"),
        ]
    }
}

/// Read one desktop file; `None` for a hidden or unusable entry.
pub fn parse_session(id: &str, text: &str, portuguese: bool) -> Option<Session> {
    let mut in_entry = false;
    let (mut name, mut name_pt, mut exec, mut try_exec, mut desktops) =
        (None, None, None, None, String::new());
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().to_string();
        match key.trim() {
            "Name" => name = Some(value),
            "Name[pt_BR]" | "Name[pt]" if name_pt.is_none() || key.trim() == "Name[pt_BR]" => {
                name_pt = Some(value);
            }
            "Exec" => exec = Some(value),
            "TryExec" => try_exec = Some(value),
            "DesktopNames" => desktops = value,
            "Hidden" | "NoDisplay" if value == "true" => return None,
            _ => {}
        }
    }
    // Field codes (%f, %U...) mean nothing for a session.
    let exec: String = exec?
        .split_whitespace()
        .filter(|word| !(word.len() == 2 && word.starts_with('%')))
        .collect::<Vec<_>>()
        .join(" ");
    if exec.is_empty() {
        return None;
    }
    if let Some(program) = try_exec {
        if !on_path(&program) {
            return None;
        }
    }
    let name = if portuguese { name_pt.or(name) } else { name }.unwrap_or_else(|| id.to_string());
    Some(Session {
        id: id.to_string(),
        name,
        exec,
        desktops,
    })
}

fn on_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The Wayland sessions installed, Veyron first.
pub fn sessions(portuguese: bool) -> Vec<Session> {
    let mut found: Vec<Session> = Vec::new();
    for dir in [
        "/usr/local/share/wayland-sessions",
        "/usr/share/wayland-sessions",
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".desktop"))
            else {
                continue;
            };
            if found.iter().any(|session| session.id == id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(session) = parse_session(id, &text, portuguese) {
                found.push(session);
            }
        }
    }
    found.sort_by_key(|session| {
        (
            !session.id.starts_with("veyron"),
            session.name.to_lowercase(),
        )
    });
    found
}

/// The greeter's settings (`/etc/veyron/greeter.conf`, `key = value`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// A picture behind everything.
    pub background: Option<PathBuf>,
    /// The theme's seed colour or preset, like `[theme] seed`.
    pub seed: Option<String>,
    /// `light` for the light scheme.
    pub light: bool,
    /// The session picked when there is no last choice.
    pub session: Option<String>,
}

pub const SETTINGS: &str = "/etc/veyron/greeter.conf";

pub fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "background" => settings.background = Some(PathBuf::from(value)),
            "seed" => settings.seed = Some(value),
            "mode" => settings.light = value == "light",
            "session" => settings.session = Some(value),
            _ => {}
        }
    }
    settings
}

/// The last user and session, so the next boot starts there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Last {
    pub user: Option<String>,
    pub session: Option<String>,
}

/// Where [`Last`] is kept: a folder the greeter user owns.
fn last_path() -> PathBuf {
    std::env::var_os("VEYRON_GREETER_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/cache/veyron-greeter/last"))
}

pub fn parse_last(text: &str) -> Last {
    let mut last = Last::default();
    for line in text.lines() {
        match line.split_once('=') {
            Some(("user", value)) if !value.is_empty() => last.user = Some(value.to_string()),
            Some(("session", value)) if !value.is_empty() => {
                last.session = Some(value.to_string());
            }
            _ => {}
        }
    }
    last
}

pub fn last() -> Last {
    std::fs::read_to_string(last_path())
        .map(|text| parse_last(&text))
        .unwrap_or_default()
}

/// Remember the choice; a greeter that cannot write simply forgets.
pub fn remember(user: &str, session: &str) {
    let clean = |text: &str| text.replace(['\n', '='], "");
    let text = format!("user={}\nsession={}\n", clean(user), clean(session));
    let _ = std::fs::write(last_path(), text);
}

/// Portuguese when the system speaks it (greetd passes little environment).
pub fn portuguese() -> bool {
    let from_env = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty());
    let lang = from_env.or_else(|| {
        std::fs::read_to_string("/etc/locale.conf")
            .ok()?
            .lines()
            .find_map(|line| {
                line.strip_prefix("LANG=")
                    .map(|value| value.trim_matches('"').to_string())
            })
    });
    lang.is_some_and(|value| value.starts_with("pt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a session's command the way greetd 0.10 does: `exec` plus the
    /// `cmd` words joined by spaces, inside its own `sh -c` that first reads
    /// the login profiles. A first version sent `["/bin/sh", "-c", "exec …"]`,
    /// which this turns into a bare `exec`, so every session ended at once.
    #[test]
    fn greetd_runs_the_session_command() {
        let text = "[Desktop Entry]\nName=Echo\n\
                    Exec=printf '%s|%s' \"two words\" started %F\n";
        let session = parse_session("echo", text, false).expect("session");
        let wrapped = format!(
            "[ -f /etc/profile ] && . /etc/profile; \
             [ -f $HOME/.profile ] && . $HOME/.profile; exec {}",
            session.command().join(" ")
        );
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &wrapped])
            .output()
            .expect("sh runs");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "two words|started");
    }

    #[test]
    fn only_people_with_a_shell_can_log_in() {
        let passwd = "root:x:0:0::/root:/usr/bin/bash\n\
                      greeter:x:964:964::/:/usr/bin/nologin\n\
                      pablo:x:1000:1000:Pablo Muniz,,,:/home/pablo:/usr/bin/fish\n\
                      ana:x:1001:1001::/home/ana:/bin/bash\n\
                      nobody:x:65534:65534::/:/usr/bin/nologin\n\
                      ghost:x:1002:1002::/home/ghost:/bin/false\n";
        let users = users_from(passwd);
        let names: Vec<(&str, &str)> = users
            .iter()
            .map(|user| (user.name.as_str(), user.shown.as_str()))
            .collect();
        assert_eq!(names, vec![("pablo", "Pablo Muniz"), ("ana", "ana")]);
    }

    #[test]
    fn sessions_come_from_their_desktop_files() {
        let text = "[Desktop Entry]\nName=Veyron\nName[pt_BR]=Veyron (sessão)\n\
                    Exec=veyron-session --flag %U\nDesktopNames=Veyron;wlroots;\nType=Application\n\
                    [Other]\nExec=nope\n";
        let session = parse_session("veyron", text, true).expect("session");
        assert_eq!(session.name, "Veyron (sessão)");
        assert_eq!(session.exec, "veyron-session --flag");
        assert_eq!(session.command(), vec!["veyron-session --flag"]);
        assert_eq!(
            session.environment(),
            vec![
                "XDG_SESSION_TYPE=wayland",
                "XDG_SESSION_DESKTOP=veyron",
                "XDG_CURRENT_DESKTOP=Veyron:wlroots"
            ]
        );
        assert_eq!(
            parse_session("veyron", text, false).expect("en").name,
            "Veyron"
        );
        assert_eq!(
            parse_session("x", "[Desktop Entry]\nName=X\nExec=x\nHidden=true\n", false),
            None
        );
        assert_eq!(parse_session("x", "[Desktop Entry]\nName=X\n", false), None);
        assert_eq!(
            parse_session(
                "x",
                "[Desktop Entry]\nName=X\nExec=x\nTryExec=/no/such/program\n",
                false
            ),
            None
        );
    }

    #[test]
    fn settings_and_the_last_choice_parse() {
        let settings = parse_settings(
            "# comment\nbackground = \"/usr/share/backgrounds/wave.png\"\nseed = #8ab4f8\nmode = light\nsession = veyron\nunknown = 1\n",
        );
        assert_eq!(
            settings,
            Settings {
                background: Some(PathBuf::from("/usr/share/backgrounds/wave.png")),
                seed: Some("#8ab4f8".into()),
                light: true,
                session: Some("veyron".into()),
            }
        );
        assert_eq!(
            parse_last("user=pablo\nsession=niri\n"),
            Last {
                user: Some("pablo".into()),
                session: Some("niri".into())
            }
        );
        assert_eq!(parse_last("garbage"), Last::default());
    }
}

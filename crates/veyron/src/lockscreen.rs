//! The lock screen: hyprlock dressed as Caelestia's lock, in the layout
//! cealestia-on-rust recreated (`templates/hyprlock.conf` there), with the
//! colours of the current theme and the wallpaper behind it.
//!
//! Each lock writes two files to `$XDG_RUNTIME_DIR/veyron-lock`: the
//! hyprlock configuration and `lockinfo.sh`, which fills the cards
//! (weather, fetch, music, CPU, memory, disk, calendar). hyprlock does the
//! locking itself through `ext-session-lock` and checks the password with
//! PAM, so the session stays locked even if a card's command fails.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use veyron_core::theme::Palette;

const TEMPLATE: &str = include_str!("lockscreen/hyprlock.conf");
const LOCKINFO: &str = include_str!("lockscreen/lockinfo.sh");
/// The screen the template's sizes were laid out for.
const DESIGN: (f64, f64) = (1440.0, 810.0);

/// Write the lock screen for this theme, wallpaper and screen size, and
/// return the configuration's path for `hyprlock --config`.
pub fn prepare(
    palette: &Palette,
    wallpaper: Option<&Path>,
    screen: (i32, i32),
    portuguese: bool,
) -> io::Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("veyron-lock");
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;

    let lockinfo = dir.join("lockinfo.sh");
    write(&lockinfo, LOCKINFO, 0o755)?;

    let face = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".face"))
        .filter(|face| face.is_file());
    let wallpaper = wallpaper.filter(|path| path.is_file());
    // The distribution's logo in the theme's colour, when it ships one.
    let logo = distro_logo().and_then(|svg| {
        let primary = palette.roles.get("primary")?;
        let path = dir.join("logo.svg");
        write(&path, &tint(&svg, primary), 0o600).ok()?;
        Some(path)
    });
    let config = render(
        &palette.roles,
        wallpaper,
        &lockinfo,
        face.as_deref(),
        logo.as_deref(),
        scale(screen),
        portuguese,
    );
    let path = dir.join("hyprlock.conf");
    write(&path, &config, 0o600)?;
    Ok(path)
}

/// The SVG named by `LOGO=` in os-release (`archlinux-logo` on Arch).
fn distro_logo() -> Option<String> {
    let release = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .ok()?;
    let name = release.lines().find_map(|line| {
        let value = line.strip_prefix("LOGO=")?;
        Some(value.trim().trim_matches('"').to_string())
    })?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    fs::read_to_string(Path::new("/usr/share/pixmaps").join(format!("{name}.svg"))).ok()
}

/// Paint every `fill="#rrggbb"` of a one-colour logo in `color`.
fn tint(svg: &str, color: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find("fill=\"#") {
        let start = at + "fill=\"".len();
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let end = after.find('"').unwrap_or(after.len());
        out.push_str(color);
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// Replace the file whole, with these permissions.
fn write(path: &Path, contents: &str, mode: u32) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&temporary)?;
    file.write_all(contents.as_bytes())?;
    drop(file);
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    fs::rename(&temporary, path)
}

/// How much to grow or shrink the layout to fit the screen: never past
/// its design size, so a large screen keeps it centred at full size.
fn scale((width, height): (i32, i32)) -> f64 {
    let fit = (f64::from(width) / DESIGN.0).min(f64::from(height) / DESIGN.1);
    if fit.is_finite() && fit > 0.0 {
        fit.min(1.0)
    } else {
        1.0
    }
}

/// `'path'` for `sh -c`, with any `'` inside kept.
pub fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

fn render(
    roles: &BTreeMap<&'static str, String>,
    wallpaper: Option<&Path>,
    lockinfo: &Path,
    face: Option<&Path>,
    logo: Option<&Path>,
    scale: f64,
    portuguese: bool,
) -> String {
    // Without a logo picture, the Nerd Font's glyph for the distribution.
    let logo = logo.map_or_else(
        || {
            "label {\n    monitor =\n    text = cmd[update:0] {{lockinfo}} logo\n    color = rgb({{primary}})\n    font_size = 64\n    font_family = CaskaydiaCove NF\n    position = -568, -10\n    halign = center\n    valign = center\n    zindex = 3\n}"
                .to_string()
        },
        |path| {
            format!(
                "image {{\n    monitor =\n    path = {}\n    size = 110\n    rounding = 0\n    border_size = 0\n    position = -568, -10\n    halign = center\n    valign = center\n    zindex = 3\n}}",
                path.display()
            )
        },
    );
    // The logo first: its fallback has placeholders of its own.
    let mut text = TEMPLATE.replace("{{logo}}", &logo);
    for (role, hex) in roles {
        text = text.replace(&format!("{{{{{role}}}}}"), hex.trim_start_matches('#'));
    }
    // Without a picture (a video wallpaper, or none) hyprlock blurs what
    // was on the screen.
    let wallpaper = wallpaper.map_or_else(
        || "screenshot".to_string(),
        |path| path.display().to_string(),
    );
    let face = face.map_or_else(String::new, |path| {
        format!(
            "image {{\n    monitor =\n    path = {}\n    size = 200\n    rounding = -1\n    border_size = 0\n    position = 0, -77\n    halign = center\n    valign = center\n    zindex = 3\n}}",
            path.display()
        )
    });
    let password = if portuguese {
        "Digite sua senha"
    } else {
        "Enter your password"
    };
    text = text
        .replace("{{wallpaper}}", &wallpaper)
        .replace("{{lockinfo}}", &shell_quote(lockinfo))
        .replace("{{face}}", &face)
        .replace("{{t_password}}", password);
    text.lines()
        .map(|line| scale_line(line, scale))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Sizes, positions, font sizes and roundings grow with the screen.
/// A rounding of -1 (fully round) stays as it is.
fn scale_line(line: &str, scale: f64) -> String {
    if (scale - 1.0).abs() < f64::EPSILON {
        return line.to_string();
    }
    let Some((key, value)) = line.split_once('=') else {
        return line.to_string();
    };
    let name = key.trim();
    if !matches!(name, "size" | "position" | "font_size" | "rounding") {
        return line.to_string();
    }
    let numbers: Option<Vec<i64>> = value
        .split(',')
        .map(|part| part.trim().parse::<i64>().ok())
        .collect();
    let Some(numbers) = numbers else {
        return line.to_string();
    };
    if name == "rounding" && numbers.iter().any(|&number| number < 0) {
        return line.to_string();
    }
    let scaled: Vec<String> = numbers
        .iter()
        .map(|&number| ((number as f64) * scale).round() as i64)
        .map(|number| number.to_string())
        .collect();
    format!("{key}= {}", scaled.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use veyron_core::theme::ThemeConfig;

    fn config(scale: f64, face: Option<&Path>) -> String {
        let palette = ThemeConfig::default().palette();
        render(
            &palette.roles,
            Some(Path::new("/pictures/sky.png")),
            Path::new("/run/user/1000/veyron-lock/lockinfo.sh"),
            face,
            None,
            scale,
            true,
        )
    }

    #[test]
    fn every_placeholder_is_filled() {
        let text = config(1.0, None);
        assert!(
            !text.contains("{{"),
            "left over: {}",
            text.lines().find(|l| l.contains("{{")).unwrap_or_default()
        );
        assert!(text.contains("path = /pictures/sky.png"));
        assert!(text.contains("cmd[update:3000] '/run/user/1000/veyron-lock/lockinfo.sh' cpu"));
        assert!(text.contains("Digite sua senha"));
        let palette = ThemeConfig::default().palette();
        let primary = palette.roles["primary"].trim_start_matches('#');
        assert!(text.contains(&format!("rgb({primary})")));
        // hyprlock reads a lone `#` as a comment: colours inside markup are `##`.
        assert!(text.contains(&format!("foreground='##{primary}'")));
    }

    #[test]
    fn the_face_shows_only_when_there_is_one() {
        assert!(!config(1.0, None).contains("image {"));
        assert!(config(1.0, Some(Path::new("/home/me/.face"))).contains("path = /home/me/.face"));
    }

    #[test]
    fn a_small_screen_shrinks_the_layout() {
        assert!((scale((1366, 768)) - 768.0 / 810.0).abs() < 1e-9);
        assert_eq!(scale((2560, 1440)), 1.0);
        let text = config(0.5, None);
        assert!(text.contains("    size = 672, 378"), "the container halves");
        assert!(text.contains("    font_size = 66"), "the clock halves");
        assert!(text.contains("    rounding = -1"), "round stays round");
        assert!(text.contains("    position = -230, 126"));
    }

    /// Writes the lock screen for a 1366x768 screen with the default theme
    /// to `$VEYRON_PREVIEW/hyprlock.conf` (and `lockinfo.sh`), to try with
    /// `hyprlock --config` inside a nested Veyron.
    #[test]
    #[ignore = "writes files; run with VEYRON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW").map(PathBuf::from) else {
            return;
        };
        let palette = ThemeConfig::default().palette();
        let lockinfo = dir.join("lockinfo.sh");
        write(&lockinfo, LOCKINFO, 0o755).expect("lockinfo");
        let wallpaper = std::env::var_os("VEYRON_PREVIEW_WALLPAPER").map(PathBuf::from);
        let logo = distro_logo().map(|svg| {
            let path = dir.join("logo.svg");
            write(&path, &tint(&svg, &palette.roles["primary"]), 0o600).expect("logo");
            path
        });
        let text = render(
            &palette.roles,
            wallpaper.as_deref(),
            &lockinfo,
            None,
            logo.as_deref(),
            scale((1366, 768)),
            true,
        );
        write(&dir.join("hyprlock.conf"), &text, 0o600).expect("config");
    }

    #[test]
    fn the_logo_takes_the_theme_colour() {
        let svg = r##"<svg><g fill="#1793d1"><path d="m1"/></g><path fill="#abcdef"/></svg>"##;
        assert_eq!(
            tint(svg, "#ffb0c8"),
            r##"<svg><g fill="#ffb0c8"><path d="m1"/></g><path fill="#ffb0c8"/></svg>"##
        );
        // Without a picture the glyph stands in, filled like the rest.
        let text = config(1.0, None);
        assert!(text.contains("veyron-lock/lockinfo.sh' logo"));
        let with = render(
            &ThemeConfig::default().palette().roles,
            None,
            Path::new("/l.sh"),
            None,
            Some(Path::new("/run/logo.svg")),
            1.0,
            false,
        );
        assert!(with.contains("path = /run/logo.svg"));
        assert!(with.contains("path = screenshot"));
        assert!(with.contains("Enter your password"));
    }

    #[test]
    fn quoting_survives_a_quote_in_the_path() {
        assert_eq!(shell_quote(Path::new("/a b/it's")), r"'/a b/it'\''s'");
    }
}

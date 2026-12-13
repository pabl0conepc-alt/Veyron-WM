//! Icon themes for the Icons page: the ones installed, a few of each one's
//! icons to show on its card, and installing one from an archive.
//!
//! The lookup and decoding are the compositor's own (the same file), so a
//! card shows exactly the icons the shell will draw.

use std::path::{Path, PathBuf};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

#[allow(dead_code, unreachable_pub)]
#[path = "../../veyron/src/state/orb/icons.rs"]
mod finder;

/// The icons each card shows, with stand-ins for themes that name them
/// differently.
const SAMPLES: &[&[&str]] = &[
    &["system-file-manager", "folder"],
    &["utilities-terminal", "terminal", "org.gnome.Terminal"],
    &["internet-web-browser", "web-browser", "firefox"],
    &["accessories-text-editor", "text-editor"],
    &[
        "preferences-system",
        "systemsettings",
        "preferences-desktop",
    ],
    &["user-trash", "user-trash-full"],
];

/// An installed theme: its folder name (what `[theme] icons` holds) and the
/// name it gives itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub id: String,
    pub name: String,
}

/// The folders icon themes live in, the user's first.
fn roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match std::env::var_os("XDG_DATA_HOME") {
        Some(data) => roots.push(PathBuf::from(data).join("icons")),
        None => {
            if let Some(home) = &home {
                roots.push(home.join(".local/share/icons"));
            }
        }
    }
    if let Some(home) = &home {
        roots.push(home.join(".icons"));
    }
    roots.push(PathBuf::from("/usr/local/share/icons"));
    roots.push(PathBuf::from("/usr/share/icons"));
    roots
}

/// The folder `install` unpacks into.
pub fn user_folder() -> Option<PathBuf> {
    roots().into_iter().next()
}

/// The icon themes installed, by name. Cursor themes (no icon folders)
/// and `hicolor` (every theme's fallback) are left out.
pub fn installed() -> Vec<Installed> {
    let mut themes: Vec<Installed> = Vec::new();
    for root in roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if id == "hicolor" || id == "default" || themes.iter().any(|theme| theme.id == id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path().join("index.theme")) else {
                continue;
            };
            if let Some(name) = icon_theme_name(&text) {
                themes.push(Installed { id, name });
            }
        }
    }
    themes.sort_by_key(|theme| theme.name.to_lowercase());
    themes
}

/// The theme's name, if `index.theme` describes icons (it lists icon
/// folders) and not only a cursor.
fn icon_theme_name(text: &str) -> Option<String> {
    let directories = finder::ini_value(text, "Icon Theme", "Directories")?;
    if directories.trim().is_empty() {
        return None;
    }
    let hidden = finder::ini_value(text, "Icon Theme", "Hidden")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    if hidden {
        return None;
    }
    finder::ini_value(text, "Icon Theme", "Name")
}

/// The theme the desktop uses (KDE's, else GTK's).
pub fn desktop() -> String {
    finder::theme_name()
}

/// A few of `theme`'s icons, for its card.
pub fn preview(theme: &str) -> Vec<Image> {
    let finder = finder::Finder::new(theme);
    SAMPLES
        .iter()
        .filter_map(|names| names.iter().find_map(|name| finder.find(name)))
        .filter_map(|path| finder::decode(&path))
        .map(|icon| image_of(&icon.pixels))
        .collect()
}

/// A decoded icon (premultiplied B G R A) as a picture Slint shows.
fn image_of(pixels: &[u8]) -> Image {
    let side = finder::ICON_SIZE;
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(side, side);
    for (to, from) in buffer
        .make_mut_bytes()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(pixels.as_chunks::<4>().0)
    {
        to.copy_from_slice(&[from[2], from[1], from[0], from[3]]);
    }
    Image::from_rgba8_premultiplied(buffer)
}

/// Unpack an icon theme archive (`.tar.gz`, `.tar.xz`, `.zip`…) into the
/// user's icon folder. Returns the themes that were not there before.
pub fn install(archive: &Path) -> Result<Vec<Installed>, String> {
    let folder = user_folder().ok_or("no home folder")?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let before = installed();
    let name = archive.to_string_lossy().to_lowercase();
    let status = if name.ends_with(".zip") {
        std::process::Command::new("unzip")
            .arg("-oq")
            .arg(archive)
            .arg("-d")
            .arg(&folder)
            .status()
    } else {
        std::process::Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&folder)
            .status()
    };
    match status {
        Ok(status) if status.success() => {}
        Ok(_) => return Err(format!("{}: could not be unpacked", archive.display())),
        Err(error) => return Err(format!("{error}")),
    }
    Ok(installed()
        .into_iter()
        .filter(|theme| !before.contains(theme))
        .collect())
}

/// Ask for an archive with the desktop's file chooser (`kdialog`, else
/// `zenity`). `None` when cancelled or neither is installed.
pub fn choose_archive(title: &str) -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let filter = "*.tar.gz *.tar.xz *.tar.bz2 *.tgz *.zip";
    let tries: [(&str, Vec<String>); 2] = [
        (
            "kdialog",
            vec![
                "--title".into(),
                title.into(),
                "--getopenfilename".into(),
                home,
                filter.into(),
            ],
        ),
        (
            "zenity",
            vec![
                "--file-selection".into(),
                format!("--title={title}"),
                format!("--file-filter={filter}"),
            ],
        ),
    ];
    for (program, args) in tries {
        match std::process::Command::new(program).args(&args).output() {
            Ok(output) => {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return (output.status.success() && !path.is_empty()).then(|| PathBuf::from(path));
            }
            Err(_) => continue,
        }
    }
    None
}

/// Whether a file chooser is installed.
pub fn can_choose() -> bool {
    ["kdialog", "zenity"].iter().any(|program| {
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_themes_and_hidden_ones_are_left_out() {
        let icons = "[Icon Theme]\nName=Papirus\nDirectories=48x48/apps\n";
        assert_eq!(icon_theme_name(icons).as_deref(), Some("Papirus"));
        let cursor = "[Icon Theme]\nName=Breeze cursors\n";
        assert_eq!(icon_theme_name(cursor), None);
        let hidden = "[Icon Theme]\nName=X\nDirectories=a\nHidden=true\n";
        assert_eq!(icon_theme_name(hidden), None);
    }
}

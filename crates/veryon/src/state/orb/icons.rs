//! Application icons for the sphere's launcher: looked up in the icon theme
//! (the KDE or GTK setting, then its parents and `hicolor`), decoded (PNG,
//! SVG) and scaled to one size, on a thread of their own so the compositor
//! never waits for the disk.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Side of every decoded icon; the launcher scales it down on the GPU.
pub const ICON_SIZE: u32 = 72;
/// Theme directories with icons closer to this size are tried first.
const WANTED: u32 = 64;
/// Bound on files read for one icon.
const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;

/// A decoded icon: premultiplied BGRA, `ICON_SIZE` square.
#[derive(Debug, Clone)]
pub struct Icon {
    pub pixels: std::sync::Arc<[u8]>,
}

/// One theme: its directories, best size first, and its parents.
#[derive(Debug, Clone)]
struct Theme {
    roots: Vec<PathBuf>,
    directories: Vec<String>,
    inherits: Vec<String>,
}

/// Every place icons live, as the icon theme specification lists them.
fn icon_bases() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        bases.push(home.join(".icons"));
        match std::env::var_os("XDG_DATA_HOME") {
            Some(data) => bases.push(PathBuf::from(data).join("icons")),
            None => bases.push(home.join(".local/share/icons")),
        }
    }
    match std::env::var_os("XDG_DATA_DIRS") {
        Some(dirs) => bases.extend(std::env::split_paths(&dirs).map(|dir| dir.join("icons"))),
        None => {
            bases.push(PathBuf::from("/usr/local/share/icons"));
            bases.push(PathBuf::from("/usr/share/icons"));
        }
    }
    bases
}

/// The icon theme `[theme] icons` asks for; empty follows the desktop.
static CHOSEN: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Use the icon theme `name` (empty: the desktop's). Returns whether it
/// changed, so the icons already read are read again.
pub fn set_theme(name: &str) -> bool {
    let Ok(mut chosen) = CHOSEN.write() else {
        return false;
    };
    let name = name.trim();
    if *chosen == name {
        return false;
    }
    *chosen = name.to_string();
    true
}

/// The theme to use: the one `[theme] icons` names, else the desktop's
/// (KDE's `[Icons] Theme`, else GTK's `gtk-icon-theme-name`), else `hicolor`.
pub fn theme_name() -> String {
    if let Ok(chosen) = CHOSEN.read() {
        if !chosen.is_empty() {
            return chosen.clone();
        }
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    if let Some(config) = config {
        if let Ok(text) = std::fs::read_to_string(config.join("kdeglobals")) {
            if let Some(name) = ini_value(&text, "Icons", "Theme") {
                return name;
            }
        }
        for file in ["gtk-3.0/settings.ini", "gtk-4.0/settings.ini"] {
            if let Ok(text) = std::fs::read_to_string(config.join(file)) {
                if let Some(name) = ini_value(&text, "Settings", "gtk-icon-theme-name") {
                    return name;
                }
            }
        }
    }
    "hicolor".to_string()
}

/// `key` in `[group]` of an ini-like file.
pub fn ini_value(text: &str, group: &str, key: &str) -> Option<String> {
    let mut in_group = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == format!("[{group}]");
            continue;
        }
        if !in_group {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            if name.trim() == key {
                let value = value.trim().trim_matches('"');
                return (!value.is_empty()).then(|| value.to_string());
            }
        }
    }
    None
}

/// The size a theme directory holds, from its name (`48x48/apps`,
/// `apps/48`, `scalable/apps`). Scalable counts as exactly the wanted size.
fn directory_size(directory: &str) -> Option<u32> {
    for part in directory.split('/') {
        if part == "scalable" {
            return Some(WANTED);
        }
        let number = part.split_once('x').map_or(part, |(width, _)| width);
        let number = number.split_once('@').map_or(number, |(size, _)| size);
        if let Ok(size) = number.parse::<u32>() {
            return Some(size);
        }
    }
    None
}

/// Directories of a theme, most useful first: application icons before
/// others, then by how close their size is to the wanted one (bigger before
/// smaller at the same distance).
pub fn rank_directories(directories: &mut [String]) {
    directories.sort_by_key(|directory| {
        let apps = !directory.split('/').any(|part| part == "apps");
        let size = directory_size(directory).unwrap_or(0);
        let distance = size.abs_diff(WANTED);
        (apps, distance, size < WANTED)
    });
}

fn load_theme(name: &str, bases: &[PathBuf]) -> Option<Theme> {
    let roots: Vec<PathBuf> = bases
        .iter()
        .map(|base| base.join(name))
        .filter(|root| root.is_dir())
        .collect();
    let index = roots
        .iter()
        .find_map(|root| std::fs::read_to_string(root.join("index.theme")).ok())?;
    let mut directories: Vec<String> = ini_value(&index, "Icon Theme", "Directories")
        .map(|list| {
            list.split(',')
                .map(|directory| directory.trim().to_string())
                .filter(|directory| !directory.is_empty())
                .collect()
        })
        .unwrap_or_default();
    // Some themes list scaled directories separately.
    if let Some(scaled) = ini_value(&index, "Icon Theme", "ScaledDirectories") {
        directories.extend(scaled.split(',').map(|d| d.trim().to_string()));
    }
    rank_directories(&mut directories);
    let inherits = ini_value(&index, "Icon Theme", "Inherits")
        .map(|list| list.split(',').map(|n| n.trim().to_string()).collect())
        .unwrap_or_default();
    Some(Theme {
        roots,
        directories,
        inherits,
    })
}

/// Looks icon names up in a theme chain, remembering the themes it read.
#[derive(Debug)]
pub struct Finder {
    chain: Vec<Theme>,
}

impl Finder {
    pub fn new(theme: &str) -> Self {
        let bases = icon_bases();
        let mut chain = Vec::new();
        let mut queue = vec![theme.to_string()];
        let mut seen: Vec<String> = Vec::new();
        while let Some(name) = queue.pop() {
            if seen.contains(&name) || seen.len() > 8 {
                continue;
            }
            seen.push(name.clone());
            if let Some(theme) = load_theme(&name, &bases) {
                for parent in theme.inherits.iter().rev() {
                    queue.push(parent.clone());
                }
                chain.push(theme);
            }
        }
        if !seen.iter().any(|name| name == "hicolor") {
            if let Some(theme) = load_theme("hicolor", &bases) {
                chain.push(theme);
            }
        }
        Self { chain }
    }

    /// The file for icon `name` (or an absolute path, used as it is).
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        let path = Path::new(name);
        if path.is_absolute() {
            return path.is_file().then(|| path.to_path_buf());
        }
        for theme in &self.chain {
            for directory in &theme.directories {
                for root in &theme.roots {
                    for extension in ["svg", "png"] {
                        let file = root.join(directory).join(format!("{name}.{extension}"));
                        if file.is_file() {
                            return Some(file);
                        }
                    }
                }
            }
        }
        for extension in ["svg", "png"] {
            let file = PathBuf::from(format!("/usr/share/pixmaps/{name}.{extension}"));
            if file.is_file() {
                return Some(file);
            }
        }
        None
    }
}

/// Decode an icon file and scale it to `ICON_SIZE`.
pub fn decode(path: &Path) -> Option<Icon> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > MAX_ICON_BYTES {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let rgba = if path.extension().is_some_and(|ext| ext == "svg") {
        decode_svg(&data)?
    } else {
        decode_raster(&data)?
    };
    Some(Icon {
        pixels: rgba_to_bgra(rgba).into(),
    })
}

/// SVG through resvg: premultiplied RGBA, centred in the square.
fn decode_svg(data: &[u8]) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let side = ICON_SIZE as f32;
    let scale = side / size.width().max(size.height());
    let (dx, dy) = (
        (side - size.width() * scale) / 2.0,
        (side - size.height() * scale) / 2.0,
    );
    let mut pixmap = tiny_skia::Pixmap::new(ICON_SIZE, ICON_SIZE)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy),
        &mut pixmap.as_mut(),
    );
    Some(pixmap.take())
}

/// PNG (or JPEG, WebP): scaled to the square, then premultiplied.
fn decode_raster(data: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(data).ok()?.to_rgba8();
    let image = image::imageops::resize(
        &image,
        ICON_SIZE,
        ICON_SIZE,
        image::imageops::FilterType::Triangle,
    );
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in pixel.iter_mut().take(3) {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    Some(pixels)
}

/// Premultiplied RGBA to the canvas's BGRA.
fn rgba_to_bgra(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

/// Look up and decode every icon name, handing each one found to `send` as
/// it is ready; `send` returns false to stop. Runs on its own thread.
pub fn load_all(names: Vec<String>, mut send: impl FnMut(String, Icon) -> bool) {
    let finder = Finder::new(&theme_name());
    let mut done: HashSet<String> = HashSet::new();
    for name in names {
        if !done.insert(name.clone()) {
            continue;
        }
        if let Some(icon) = finder.find(&name).and_then(|path| decode(&path)) {
            if !send(name, icon) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_rank_application_icons_near_the_wanted_size_first() {
        let mut directories = vec![
            "actions/16".to_string(),
            "16x16/apps".to_string(),
            "apps/48".to_string(),
            "scalable/apps".to_string(),
            "256x256/apps".to_string(),
            "64x64@2/apps".to_string(),
        ];
        rank_directories(&mut directories);
        assert_eq!(directories[0], "scalable/apps");
        assert_eq!(directories[1], "64x64@2/apps");
        assert_eq!(directories.last().map(String::as_str), Some("actions/16"));
    }

    #[test]
    fn ini_values_come_from_their_group() {
        let text = "[General]\nTheme=wrong\n[Icons]\nTheme = breeze-dark\n";
        assert_eq!(
            ini_value(text, "Icons", "Theme").as_deref(),
            Some("breeze-dark")
        );
        assert_eq!(ini_value(text, "Icons", "Size"), None);
        let gtk = "[Settings]\ngtk-icon-theme-name=\"Papirus\"\n";
        assert_eq!(
            ini_value(gtk, "Settings", "gtk-icon-theme-name").as_deref(),
            Some("Papirus")
        );
    }

    #[test]
    fn an_svg_icon_is_decoded_to_the_square() {
        let dir = std::env::temp_dir().join(format!("veryon-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("app.svg");
        std::fs::write(
            &file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#ff0000"/></svg>"##,
        )
        .expect("write svg");
        let icon = decode(&file).expect("decoded");
        assert_eq!(icon.pixels.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        // The middle is red (BGRA), the top row empty: the wide picture is
        // centred.
        let middle = ((ICON_SIZE / 2 * ICON_SIZE + ICON_SIZE / 2) * 4) as usize;
        assert_eq!(&icon.pixels[middle..middle + 4], &[0, 0, 255, 255]);
        assert_eq!(icon.pixels[3], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

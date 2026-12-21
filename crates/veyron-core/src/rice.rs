//! Rices: a whole look in one folder (`rice.toml` and its pictures) that
//! is applied to the configuration in one go and taken back just as easily.
//!
//! A rice lives in `$XDG_DATA_HOME/veyron/rices/<slug>/` (or
//! `~/.local/share/veyron/rices/<slug>/`). Its `rice.toml` holds a `[rice]`
//! table (name, description, author) and the configuration sections it
//! sets, written as in `veyron.toml`:
//!
//! ```toml
//! [rice]
//! name = "Noite"
//! description = "Purple aurora and a big clock"
//! description_pt = "Aurora roxa e um relógio grande"   # optional
//!
//! [theme]
//! seed = "#7c5cff"
//! mode = "dark"
//!
//! [wallpaper]
//! image = "wallpaper.jpg"   # relative to the rice's folder
//! ```
//!
//! Only the look is taken: `appearance`, `theme`, `motion`, `osd`, `shell`,
//! `menu`, `wallpaper`, `desktop` and `layout.gap`. Key bindings, rules,
//! startup commands, input, profiles and workspaces are never touched, nor
//! the dock's apps or the wallpaper picker's folders. `wallpaper` and
//! `desktop` are replaced whole when the rice has them (a leftover video
//! would hide its picture); the other sections are merged key by key.
//!
//! Applying keeps the configuration as it was in
//! `$XDG_STATE_HOME/veyron/rices/undo.toml`; [`undo`] swaps the two, so a
//! second undo redoes. Comments and the order of the rest of the file stay.

use std::{
    fmt,
    path::{Path, PathBuf},
    process::Command,
};

use toml_edit::{DocumentMut, Item, TableLike};

use crate::config::Config;

/// Sections a rice may set, merged key by key.
const MERGED: [&str; 6] = ["appearance", "theme", "motion", "osd", "shell", "menu"];
/// Sections a rice replaces whole when it has them.
const REPLACED: [&str; 2] = ["wallpaper", "desktop"];
/// Keys of those sections that belong to the user, never to a rice.
const KEPT: [(&str, &str); 3] = [
    ("shell", "dock"),
    ("wallpaper", "folders"),
    ("menu", "widgets"),
];

#[derive(Debug)]
pub enum RiceError {
    NotFound(String),
    Io(String),
    Invalid(String),
}

impl fmt::Display for RiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RiceError::NotFound(name) => write!(f, "no rice called {name:?}"),
            RiceError::Io(message) | RiceError::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RiceError {}

fn io(context: &str, path: &Path, error: impl fmt::Display) -> RiceError {
    RiceError::Io(format!("{context} {}: {error}", path.display()))
}

/// One rice, built in or in the rices folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiceInfo {
    /// The folder name (or the built-in's id): what `rice apply` takes.
    pub slug: String,
    pub name: String,
    pub description: String,
    /// `description_pt`, when the rice has one: shown to Portuguese readers.
    pub description_pt: String,
    pub author: String,
    pub builtin: bool,
    /// The folder, for rices on disk.
    pub dir: Option<PathBuf>,
}

/// The built-in rices: slug and `rice.toml`. Each rice is a whole look:
/// colours, shell, wallpaper and desktop widgets (colours alone are the
/// settings app's theme presets).
pub const BUILTIN: [(&str, &str); 6] = [
    ("veyron-noir", include_str!("rices/veyron-noir.toml")),
    ("glass-dia", include_str!("rices/glass-dia.toml")),
    ("fluent-noite", include_str!("rices/fluent-noite.toml")),
    ("neon", include_str!("rices/neon.toml")),
    ("gruvbox", include_str!("rices/gruvbox.toml")),
    ("rose-pine", include_str!("rices/rose-pine.toml")),
];

fn xdg(variable: &str, fallback: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join(fallback)
}

/// Where rices are kept: `$XDG_DATA_HOME/veyron/rices`.
pub fn rices_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
        .join("veyron")
        .join("rices")
}

/// Where the undo copy and the current rice's name are kept.
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
        .join("veyron")
        .join("rices")
}

/// `name` as a folder name: lower case, dashes for anything else.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn info_from(slug: &str, text: &str, builtin: bool, dir: Option<PathBuf>) -> RiceInfo {
    let doc = text.parse::<DocumentMut>().ok();
    let field = |key: &str| {
        doc.as_ref()
            .and_then(|doc| doc.get("rice"))
            .and_then(|rice| rice.get(key))
            .and_then(Item::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let name = field("name");
    RiceInfo {
        slug: slug.to_string(),
        name: if name.is_empty() {
            slug.to_string()
        } else {
            name
        },
        description: field("description"),
        description_pt: field("description_pt"),
        author: field("author"),
        builtin,
        dir,
    }
}

/// Every rice: the built-in ones, then those in the rices folder (one there
/// with a built-in's slug takes its place).
/// The card picture of a built-in rice (320×180 JPEG, drawn by the
/// compositor's shader in the rice's colours).
pub fn builtin_picture(slug: &str) -> Option<&'static [u8]> {
    const PICTURES: [(&str, &[u8]); 6] = [
        (
            "veyron-noir",
            include_bytes!("../assets/rices/veyron-noir.jpg"),
        ),
        ("glass-dia", include_bytes!("../assets/rices/glass-dia.jpg")),
        (
            "fluent-noite",
            include_bytes!("../assets/rices/fluent-noite.jpg"),
        ),
        ("neon", include_bytes!("../assets/rices/neon.jpg")),
        ("gruvbox", include_bytes!("../assets/rices/gruvbox.jpg")),
        ("rose-pine", include_bytes!("../assets/rices/rose-pine.jpg")),
    ];
    PICTURES
        .iter()
        .find(|(name, _)| *name == slug)
        .map(|(_, bytes)| *bytes)
}

pub fn list() -> Vec<RiceInfo> {
    let mut rices: Vec<RiceInfo> = BUILTIN
        .iter()
        .map(|(slug, text)| info_from(slug, text, true, None))
        .collect();
    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(rices_dir()) {
        for entry in entries.flatten() {
            let dir = entry.path();
            let Some(slug) = dir.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(dir.join("rice.toml")) {
                found.push(info_from(slug, &text, false, Some(dir.clone())));
            }
        }
    }
    found.sort_by(|a, b| a.slug.cmp(&b.slug));
    for rice in found {
        rices.retain(|known| known.slug != rice.slug);
        rices.push(rice);
    }
    rices
}

/// The rice called `name` (its slug or its name, any case).
pub fn find(name: &str) -> Option<RiceInfo> {
    let wanted = slug(name);
    list()
        .into_iter()
        .find(|rice| rice.slug == wanted || slug(&rice.name) == wanted)
}

/// The `rice.toml` of a built-in rice.
pub fn builtin_text(slug: &str) -> Option<&'static str> {
    BUILTIN
        .iter()
        .find(|(known, _)| *known == slug)
        .map(|(_, text)| *text)
}

fn text_of(rice: &RiceInfo) -> Result<String, RiceError> {
    match &rice.dir {
        Some(dir) => {
            let path = dir.join("rice.toml");
            std::fs::read_to_string(&path).map_err(|error| io("could not read", &path, error))
        }
        None => BUILTIN
            .iter()
            .find(|(slug, _)| *slug == rice.slug)
            .map(|(_, text)| text.to_string())
            .ok_or_else(|| RiceError::NotFound(rice.slug.clone())),
    }
}

/// The slug of the rice applied last, if any.
pub fn current() -> Option<String> {
    std::fs::read_to_string(state_dir().join("current"))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// The rice after the current one in [`list`], round.
pub fn next() -> Option<RiceInfo> {
    let rices = list();
    let current = current();
    let at = current
        .and_then(|current| rices.iter().position(|rice| rice.slug == current))
        .map_or(0, |at| at + 1);
    rices.get(at % rices.len().max(1)).cloned()
}

/// Any rice but the current one, chosen by the clock.
pub fn random() -> Option<RiceInfo> {
    let current = current();
    let rices: Vec<RiceInfo> = list()
        .into_iter()
        .filter(|rice| Some(&rice.slug) != current.as_ref())
        .collect();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            since.subsec_nanos() as usize ^ since.as_secs() as usize
        });
    rices.get(seed % rices.len().max(1)).cloned()
}

/// Merge `source` into `target`, tables key by key.
fn merge(target: &mut dyn TableLike, source: &dyn TableLike) {
    for (key, item) in source.iter() {
        let both_tables = item.as_table_like().is_some()
            && target
                .get(key)
                .is_some_and(|existing| existing.as_table_like().is_some());
        if both_tables {
            let source = item.as_table_like().expect("table");
            let target = target
                .get_mut(key)
                .and_then(Item::as_table_like_mut)
                .expect("table");
            merge(target, source);
        } else {
            target.insert(key, item.clone());
        }
    }
}

/// A path the rice gives relative to its folder, made absolute.
fn anchor(item: &mut Item, dir: &Path) {
    let Some(text) = item.as_str() else {
        return;
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('/') || text.starts_with('~') {
        return;
    }
    // A built-in shader name stays a name.
    if crate::config::WALLPAPER_SHADERS.contains(&text) {
        return;
    }
    *item = toml_edit::value(dir.join(text).to_string_lossy().into_owned());
}

/// The configuration text with the rice's look laid over it. Returns the
/// new text and the sections of the rice that were left out.
pub fn overlay(
    config: &str,
    rice: &str,
    dir: Option<&Path>,
) -> Result<(String, Vec<String>), RiceError> {
    let mut doc = config.parse::<DocumentMut>().map_err(|error| {
        RiceError::Invalid(format!("the configuration does not parse: {error}"))
    })?;
    let mut rice = rice
        .parse::<DocumentMut>()
        .map_err(|error| RiceError::Invalid(format!("rice.toml does not parse: {error}")))?;
    rice.remove("rice");
    if let (Some(dir), Some(wallpaper)) = (dir, rice.get_mut("wallpaper")) {
        for key in ["image", "video", "shader"] {
            if let Some(item) = wallpaper.get_mut(key) {
                anchor(item, dir);
            }
        }
    }
    let mut ignored = Vec::new();
    for (key, item) in rice.iter() {
        let Some(source) = item.as_table_like() else {
            ignored.push(key.to_string());
            continue;
        };
        if key == "layout" {
            // Only the gaps are a matter of looks.
            if let Some(gap) = source.get("gap") {
                if doc.get("layout").and_then(Item::as_table_like).is_none() {
                    doc["layout"] = toml_edit::table();
                }
                doc["layout"]["gap"] = gap.clone();
            }
            if source.iter().any(|(key, _)| key != "gap") {
                ignored.push("layout (other than gap)".to_string());
            }
            continue;
        }
        if REPLACED.contains(&key) {
            let mut table = toml_edit::Table::new();
            merge(&mut table, source);
            for (section, kept) in KEPT {
                if section != key {
                    continue;
                }
                // With its key's formatting, so a comment above it stays.
                if let Some((name, value)) = doc
                    .get(key)
                    .and_then(Item::as_table_like)
                    .and_then(|old| old.get_key_value(kept))
                {
                    table.insert_formatted(name, value.clone());
                }
            }
            doc[key] = Item::Table(table);
            continue;
        }
        if !MERGED.contains(&key) {
            ignored.push(key.to_string());
            continue;
        }
        if doc.get(key).and_then(Item::as_table_like).is_none() {
            doc[key] = toml_edit::table();
        }
        let mut source_table = toml_edit::Table::new();
        merge(&mut source_table, source);
        for (section, kept) in KEPT {
            if section == key {
                source_table.remove(kept);
            }
        }
        let target = doc
            .get_mut(key)
            .and_then(Item::as_table_like_mut)
            .expect("table");
        merge(target, &source_table);
    }
    let text = doc.to_string();
    check(config, &text)?;
    Ok((text, ignored))
}

/// What the configuration `text` says is wrong with it (its includes
/// aside): the parts a tolerant load would leave out.
fn problems(text: &str) -> Result<Vec<String>, RiceError> {
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|error| RiceError::Invalid(error.to_string()))?;
    doc.remove("include");
    doc.remove("include_optional");
    let (_, warnings) = Config::from_toml_str_tolerant(&doc.to_string())
        .map_err(|error| RiceError::Invalid(error.to_string()))?;
    Ok(warnings.iter().map(ToString::to_string).collect())
}

/// `after` must not have a problem `before` did not have: a rice never
/// breaks the configuration, and an old key already in it does not stop one.
fn check(before: &str, after: &str) -> Result<(), RiceError> {
    let known = problems(before).unwrap_or_default();
    match problems(after)?
        .into_iter()
        .find(|problem| !known.contains(problem))
    {
        Some(problem) => Err(RiceError::Invalid(format!(
            "the rice would break the configuration: {problem}"
        ))),
        None => Ok(()),
    }
}

/// Write `text` to `path` through a temporary file, so a reader never sees
/// half of it.
fn write_atomic(path: &Path, text: &str) -> Result<(), RiceError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| io("could not create", dir, error))?;
    }
    let temporary = path.with_extension("toml.rice-tmp");
    std::fs::write(&temporary, text).map_err(|error| io("could not write", &temporary, error))?;
    std::fs::rename(&temporary, path).map_err(|error| io("could not replace", path, error))
}

/// Apply the rice called `name` to the configuration at `config_path`.
pub fn apply(config_path: &Path, name: &str) -> Result<RiceInfo, RiceError> {
    let rice = find(name).ok_or_else(|| RiceError::NotFound(name.to_string()))?;
    apply_rice(config_path, &rice)?;
    Ok(rice)
}

/// [`apply`] with the rice already found.
pub fn apply_rice(config_path: &Path, rice: &RiceInfo) -> Result<Vec<String>, RiceError> {
    let before = std::fs::read_to_string(config_path).unwrap_or_default();
    let (after, ignored) = overlay(&before, &text_of(rice)?, rice.dir.as_deref())?;
    let state = state_dir();
    write_atomic(&state.join("undo.toml"), &before)?;
    let previous = current().unwrap_or_default();
    write_atomic(&state.join("undo-current"), &previous)?;
    write_atomic(config_path, &after)?;
    write_atomic(&state.join("current"), &rice.slug)?;
    Ok(ignored)
}

/// Put back the configuration from before the last rice (and keep the one
/// it replaces, so undoing again redoes).
pub fn undo(config_path: &Path) -> Result<(), RiceError> {
    let state = state_dir();
    let saved = state.join("undo.toml");
    let before = std::fs::read_to_string(&saved)
        .map_err(|_| RiceError::NotFound("anything to undo".to_string()))?;
    problems(&before)?;
    let now = std::fs::read_to_string(config_path).unwrap_or_default();
    let previous = std::fs::read_to_string(state.join("undo-current")).unwrap_or_default();
    write_atomic(&saved, &now)?;
    write_atomic(&state.join("undo-current"), &current().unwrap_or_default())?;
    write_atomic(config_path, &before)?;
    write_atomic(&state.join("current"), previous.trim())
}

/// Save the look of the configuration at `config_path` as a rice called
/// `name`, copying its picture and video into the rice's folder.
pub fn save(config_path: &Path, name: &str, description: &str) -> Result<RiceInfo, RiceError> {
    let slug = slug(name);
    if slug.is_empty() {
        return Err(RiceError::Invalid("a rice needs a name".to_string()));
    }
    let text = std::fs::read_to_string(config_path)
        .map_err(|error| io("could not read", config_path, error))?;
    let config = text.parse::<DocumentMut>().map_err(|error| {
        RiceError::Invalid(format!("the configuration does not parse: {error}"))
    })?;
    let dir = rices_dir().join(&slug);
    std::fs::create_dir_all(&dir).map_err(|error| io("could not create", &dir, error))?;
    let mut rice = DocumentMut::new();
    rice["rice"] = toml_edit::table();
    rice["rice"]["name"] = toml_edit::value(name.trim());
    if !description.trim().is_empty() {
        rice["rice"]["description"] = toml_edit::value(description.trim());
    }
    for key in MERGED.iter().chain(REPLACED.iter()) {
        let Some(section) = config.get(key).and_then(Item::as_table_like) else {
            continue;
        };
        let mut table = toml_edit::Table::new();
        merge(&mut table, section);
        for (owner, kept) in KEPT {
            if owner == *key {
                table.remove(kept);
            }
        }
        rice[key] = Item::Table(table);
    }
    if let Some(gap) = config.get("layout").and_then(|layout| layout.get("gap")) {
        rice["layout"] = toml_edit::table();
        rice["layout"]["gap"] = gap.clone();
    }
    // The picture and the video go with the rice.
    for key in ["image", "video"] {
        let Some(path) = rice
            .get("wallpaper")
            .and_then(|wallpaper| wallpaper.get(key))
            .and_then(Item::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(expand_home)
        else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let file = match path.extension().and_then(|extension| extension.to_str()) {
            Some(extension) => format!("{key}.{extension}"),
            None => key.to_string(),
        };
        let target = dir.join(&file);
        if path != target {
            std::fs::copy(&path, &target).map_err(|error| io("could not copy", &path, error))?;
        }
        rice["wallpaper"][key] = toml_edit::value(file);
    }
    let path = dir.join("rice.toml");
    write_atomic(&path, &rice.to_string())?;
    Ok(info_from(&slug, &rice.to_string(), false, Some(dir)))
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(path),
    }
}

/// Pack the rice called `name` into `file` (`.tar.gz`), to share.
pub fn export(name: &str, file: &Path) -> Result<PathBuf, RiceError> {
    let rice = find(name).ok_or_else(|| RiceError::NotFound(name.to_string()))?;
    let (parent, folder, _scratch) = match &rice.dir {
        Some(dir) => (
            dir.parent().map(Path::to_path_buf).unwrap_or_default(),
            rice.slug.clone(),
            None,
        ),
        None => {
            // A built-in one is written out first.
            let scratch = std::env::temp_dir().join(format!("veyron-rice-{}", std::process::id()));
            let dir = scratch.join(&rice.slug);
            std::fs::create_dir_all(&dir).map_err(|error| io("could not create", &dir, error))?;
            write_atomic(&dir.join("rice.toml"), &text_of(&rice)?)?;
            (scratch.clone(), rice.slug.clone(), Some(Scratch(scratch)))
        }
    };
    let file = if file.is_dir() {
        file.join(format!("{}.tar.gz", rice.slug))
    } else {
        file.to_path_buf()
    };
    let status = Command::new("tar")
        .arg("-czf")
        .arg(&file)
        .arg("-C")
        .arg(&parent)
        .arg(&folder)
        .status()
        .map_err(|error| RiceError::Io(format!("could not run tar: {error}")))?;
    if !status.success() {
        return Err(RiceError::Io(format!(
            "tar could not write {}",
            file.display()
        )));
    }
    Ok(file)
}

/// Removes a temporary folder when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Unpack a shared rice (`.tar.gz`) into the rices folder. The archive must
/// hold one folder with a `rice.toml`, and no links.
pub fn import(file: &Path) -> Result<RiceInfo, RiceError> {
    let rices = rices_dir();
    let scratch = rices.join(format!(".import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|error| io("could not create", &scratch, error))?;
    let scratch = Scratch(scratch);
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(file)
        .arg("-C")
        .arg(&scratch.0)
        .arg("--no-same-owner")
        .arg("--no-same-permissions")
        .status()
        .map_err(|error| RiceError::Io(format!("could not run tar: {error}")))?;
    if !status.success() {
        return Err(RiceError::Invalid(format!(
            "{} is not a rice archive",
            file.display()
        )));
    }
    if has_links(&scratch.0) {
        return Err(RiceError::Invalid(
            "the archive holds links; not imported".to_string(),
        ));
    }
    let folders: Vec<PathBuf> = std::fs::read_dir(&scratch.0)
        .map_err(|error| io("could not read", &scratch.0, error))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    let [folder] = folders.as_slice() else {
        return Err(RiceError::Invalid(
            "the archive must hold one folder".to_string(),
        ));
    };
    let text = std::fs::read_to_string(folder.join("rice.toml"))
        .map_err(|_| RiceError::Invalid("the archive has no rice.toml".to_string()))?;
    // It must lay over a default configuration cleanly.
    overlay("", &text, Some(folder))?;
    let name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let slug = slug(&info_from(name, &text, false, None).name);
    let slug = if slug.is_empty() {
        self::slug(name)
    } else {
        slug
    };
    let target = rices.join(&slug);
    if target.exists() {
        return Err(RiceError::Invalid(format!(
            "a rice called {slug} is already there ({})",
            target.display()
        )));
    }
    std::fs::rename(folder, &target).map_err(|error| io("could not move", folder, error))?;
    Ok(info_from(&slug, &text, false, Some(target)))
}

fn has_links(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => true,
            Ok(meta) if meta.is_dir() => has_links(&path),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_rice_has_a_picture() {
        for (slug, _) in BUILTIN {
            assert!(builtin_picture(slug).is_some(), "{slug}");
        }
    }

    #[test]
    fn every_built_in_rice_lays_over_a_default_configuration() {
        for (slug, text) in BUILTIN {
            let info = info_from(slug, text, true, None);
            assert!(!info.description.is_empty(), "{slug} has a description");
            let (merged, ignored) =
                overlay("", text, None).unwrap_or_else(|error| panic!("{slug}: {error}"));
            assert!(ignored.is_empty(), "{slug}: {ignored:?}");
            Config::from_toml_str(&merged).expect("loads");
        }
    }

    #[test]
    fn a_rice_keeps_what_is_not_a_look() {
        let config = "\
# my keys
[bindings]
\"super+t\" = \"spawn kitty\"

[shell]
style = \"veyron\"
dock = [\"firefox\"]

[wallpaper]
image = \"~/old.jpg\"
video = \"~/old.mp4\"
# my photos
folders = [\"~/Fotos\"]

[input]
natural_scroll = true
";
        let rice = "\
[rice]
name = \"Teste\"

[shell]
style = \"fluent\"
dock = [\"nope\"]

[wallpaper]
shader = \"aurora\"

[bindings]
\"super+x\" = \"quit\"

[layout]
gap = 14
mode = \"bsp\"
";
        let (merged, ignored) = overlay(config, rice, None).expect("applies");
        assert!(merged.contains("# my keys"), "comments stay");
        assert!(
            merged.contains("# my photos"),
            "a kept key keeps its comment"
        );
        assert!(merged.contains("\"super+t\" = \"spawn kitty\""));
        assert!(!merged.contains("super+x"), "bindings are never taken");
        assert!(merged.contains("natural_scroll = true"));
        let config = Config::from_toml_str(&merged).expect("loads");
        assert_eq!(config.shell.style, crate::config::ShellStyle::Fluent);
        assert_eq!(
            config.shell.dock,
            vec!["firefox".to_string()],
            "the dock is the user's"
        );
        assert_eq!(config.wallpaper.shader, "aurora");
        assert!(
            config.wallpaper.video.is_empty(),
            "a rice's wallpaper replaces the old one"
        );
        assert!(config.wallpaper.image.is_empty());
        assert_eq!(config.wallpaper.folders, vec!["~/Fotos".to_string()]);
        assert_eq!(config.layout.gap, 14);
        assert!(ignored.contains(&"bindings".to_string()));
        assert!(ignored.iter().any(|key| key.starts_with("layout")));
    }

    #[test]
    fn pictures_are_found_in_the_rice_folder() {
        let rice = "[wallpaper]\nimage = \"wallpaper.jpg\"\n";
        let (merged, _) = overlay("", rice, Some(Path::new("/r/noite"))).expect("applies");
        assert!(merged.contains("/r/noite/wallpaper.jpg"));
        let rice = "[wallpaper]\nshader = \"waves\"\n";
        let (merged, _) = overlay("", rice, Some(Path::new("/r/noite"))).expect("applies");
        assert!(merged.contains("shader = \"waves\""));
    }

    #[test]
    fn a_rice_that_breaks_the_configuration_is_refused() {
        let rice = "[wallpaper]\nfps = 500\n";
        assert!(matches!(
            overlay("", rice, None),
            Err(RiceError::Invalid(_))
        ));
    }

    #[test]
    fn an_old_mistake_in_the_configuration_does_not_stop_a_rice() {
        let config = "[layout]\ngap = 9999\n";
        let (merged, _) = overlay(config, "[theme]\nseed = \"#ff0000\"\n", None).expect("applies");
        assert!(merged.contains("#ff0000"));
    }

    #[test]
    fn names_become_folder_names() {
        assert_eq!(slug("Noite Roxa!"), "noite-roxa");
        assert_eq!(slug("  Glass  Dia "), "glass-dia");
        assert_eq!(slug("Rosé Pine"), "rosé-pine");
    }

    /// apply, undo (twice), save, export and import against a scratch home.
    #[test]
    fn apply_undo_save_export_and_import_round_trip() {
        let home = std::env::temp_dir().join(format!("veyron-rice-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("home");
        // The process environment is shared by tests: set it only here.
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        let config = home.join("veyron.toml");
        std::fs::write(&config, "[theme]\nseed = \"#123456\"\n").expect("config");

        let applied = apply(&config, "Veyron Noir").expect("applies");
        assert_eq!(applied.slug, "veyron-noir");
        assert_eq!(current().as_deref(), Some("veyron-noir"));
        let after = std::fs::read_to_string(&config).expect("read");
        assert!(after.contains("aurora"));

        undo(&config).expect("undoes");
        assert_eq!(
            std::fs::read_to_string(&config).expect("read"),
            "[theme]\nseed = \"#123456\"\n"
        );
        assert_eq!(current(), None);
        undo(&config).expect("redoes");
        assert_eq!(std::fs::read_to_string(&config).expect("read"), after);
        assert_eq!(current().as_deref(), Some("veyron-noir"));

        let picture = home.join("mar.jpg");
        std::fs::write(&picture, b"not really a jpeg").expect("picture");
        std::fs::write(
            &config,
            format!(
                "[theme]\nseed = \"#abcdef\"\n\n[wallpaper]\nimage = \"{}\"\n",
                picture.display()
            ),
        )
        .expect("config");
        let saved = save(&config, "Minha Praia", "sand and sea").expect("saves");
        assert_eq!(saved.slug, "minha-praia");
        let dir = saved.dir.clone().expect("dir");
        assert!(dir.join("image.jpg").is_file());
        assert!(list()
            .iter()
            .any(|rice| rice.slug == "minha-praia" && !rice.builtin));

        let archive = export("minha-praia", &home).expect("exports");
        assert!(archive.ends_with("minha-praia.tar.gz"));
        std::fs::remove_dir_all(&dir).expect("remove");
        let imported = import(&archive).expect("imports");
        assert_eq!(imported.slug, "minha-praia");
        assert!(imported.dir.expect("dir").join("image.jpg").is_file());
        assert!(import(&archive).is_err(), "not over an existing one");
        assert!(export("veyron-noir", &home)
            .expect("built-in exports")
            .is_file());

        std::env::remove_var("XDG_DATA_HOME");
        std::env::remove_var("XDG_STATE_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
}

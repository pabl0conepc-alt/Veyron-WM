//! The configuration file as the settings app edits it.
//!
//! Edits go through `toml_edit`, so comments, ordering and everything the app
//! does not show survive. Every save is validated by `veyron_core::Config`
//! (the same parser the compositor uses) and written atomically; the running
//! compositor picks the file up by itself (or on `super+r` in the lite
//! edition).

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};
use veyron_core::Config;

/// A value the app reads or writes.
#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Setting {
    pub fn from_item(item: &Item) -> Option<Setting> {
        let value = item.as_value()?;
        Some(match value {
            Value::Boolean(b) => Setting::Bool(*b.value()),
            Value::Integer(i) => Setting::Int(*i.value()),
            Value::Float(f) => Setting::Float(*f.value()),
            Value::String(s) => Setting::Text(s.value().clone()),
            _ => return None,
        })
    }

    pub fn to_value(&self) -> Value {
        match self {
            Setting::Bool(b) => Value::from(*b),
            Setting::Int(i) => Value::from(*i),
            Setting::Float(f) => Value::from(*f),
            Setting::Text(s) => Value::from(s.as_str()),
        }
    }
}

/// The user's file plus the built-in defaults it falls back to.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
    doc: DocumentMut,
    defaults: DocumentMut,
}

impl Store {
    /// Load `path`; a missing file is an empty one (the defaults apply).
    pub fn load(path: &Path) -> Result<Store, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        Self::from_str(path, &text)
    }

    pub fn from_str(path: &Path, text: &str) -> Result<Store, String> {
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let defaults = Config::default()
            .to_toml_string()
            .map_err(|error| error.to_string())?
            .parse::<DocumentMut>()
            .map_err(|error| error.to_string())?;
        Ok(Store {
            path: path.to_path_buf(),
            doc,
            defaults,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The effective value at `key` (`["theme", "seed"]`): the user's, else
    /// the default.
    pub fn get(&self, key: &[&str]) -> Option<Setting> {
        lookup(self.doc.as_table(), key)
            .or_else(|| lookup(self.defaults.as_table(), key))
            .and_then(Setting::from_item)
            .or_else(|| self.design_value(key))
    }

    /// Theme overrides (`corner_radius`, `border_width`, …) have no default
    /// of their own: unset, the window style (`theme.design`) decides.
    fn design_value(&self, key: &[&str]) -> Option<Setting> {
        let ["theme", name] = key else {
            return None;
        };
        let design = self.validate().ok()?.theme.design();
        // Two decimals, as the app writes them.
        let decimal = |value: f32| Setting::Float((f64::from(value) * 100.0).round() / 100.0);
        Some(match *name {
            "corner_radius" => Setting::Int(i64::from(design.corner_radius)),
            "border_width" => Setting::Int(i64::from(design.border_width)),
            "shadow_size" => Setting::Int(i64::from(design.shadow_size)),
            "shadow_opacity" => decimal(design.shadow_opacity),
            "inactive_opacity" => decimal(design.inactive_opacity),
            "dim_inactive" => decimal(design.dim_inactive),
            _ => return None,
        })
    }

    /// Whether the user's file sets `key` (rather than the default).
    pub fn is_set(&self, key: &[&str]) -> bool {
        lookup(self.doc.as_table(), key).is_some()
    }

    /// Set `key`, creating its tables. Writing the default value back keeps
    /// the entry explicit; use [`Store::reset`] to fall back to the default.
    pub fn set(&mut self, key: &[&str], value: &Setting) {
        let Some((last, tables)) = key.split_last() else {
            return;
        };
        let Some(table) = self.table_mut(tables) else {
            return;
        };
        match table.get_mut(last).and_then(Item::as_value_mut) {
            // Keep the decoration (spacing, trailing comment) of the line.
            Some(existing) => {
                let decor = existing.decor().clone();
                *existing = value.to_value();
                *existing.decor_mut() = decor;
            }
            None => {
                table.insert(last, Item::Value(value.to_value()));
            }
        }
    }

    /// The table at `path`, created (with its parents) when missing.
    fn table_mut(&mut self, path: &[&str]) -> Option<&mut Table> {
        let mut table = self.doc.as_table_mut();
        for name in path {
            if !table.contains_key(name) {
                let mut new = Table::new();
                new.set_implicit(true);
                table.insert(name, Item::Table(new));
            }
            table = table.get_mut(name).and_then(Item::as_table_mut)?;
        }
        Some(table)
    }

    /// Put `item` at `key`, creating its tables.
    fn set_item(&mut self, key: &[&str], item: Item) {
        let Some((last, tables)) = key.split_last() else {
            return;
        };
        if let Some(table) = self.table_mut(tables) {
            table.insert(last, item);
        }
    }

    /// The strings at `key` (`startup`, `wallpaper.folders`).
    pub fn strings(&self, key: &[&str]) -> Vec<String> {
        if key == ["startup"] {
            return self.startup();
        }
        lookup(self.doc.as_table(), key)
            .and_then(Item::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replace the strings at `key`; an empty list removes the key.
    pub fn set_strings(&mut self, key: &[&str], list: &[String]) {
        if key == ["startup"] {
            return self.set_startup(list);
        }
        let mut array = toml_edit::Array::new();
        for text in list.iter().map(|text| text.trim()) {
            if !text.is_empty() {
                array.push(text);
            }
        }
        if array.is_empty() {
            self.reset(key);
        } else {
            self.set_item(key, Item::Value(Value::Array(array)));
        }
    }

    /// The entries of a list of tables (`[[rules]]`), written either way
    /// TOML allows (`[[rules]]` sections or an array of inline tables).
    pub fn tables(&self, key: &[&str]) -> Vec<Table> {
        let tables: Vec<Table> = match lookup(self.doc.as_table(), key) {
            Some(Item::ArrayOfTables(array)) => array.iter().cloned().collect(),
            Some(Item::Value(Value::Array(array))) => array
                .iter()
                .filter_map(Value::as_inline_table)
                .map(|inline| inline.clone().into_table())
                .collect(),
            _ => Vec::new(),
        };
        tables.into_iter().map(expand).collect()
    }

    /// Replace a list of tables; an empty list removes the key.
    pub fn set_tables(&mut self, key: &[&str], tables: Vec<Table>) {
        if tables.is_empty() {
            self.reset(key);
            return;
        }
        let mut array = ArrayOfTables::new();
        for mut table in tables {
            table.set_implicit(false);
            table.decor_mut().clear();
            array.push(table);
        }
        self.set_item(key, Item::ArrayOfTables(array));
    }

    /// Remove `key` from the file, so the default applies again.
    pub fn reset(&mut self, key: &[&str]) {
        let Some((last, tables)) = key.split_last() else {
            return;
        };
        let mut table = self.doc.as_table_mut();
        for name in tables {
            let Some(next) = table.get_mut(name).and_then(Item::as_table_mut) else {
                return;
            };
            table = next;
        }
        table.remove(last);
    }

    /// The key bindings in effect: the file's `[bindings]` table, or the
    /// defaults when it has none (a table in the file replaces them all).
    pub fn bindings(&self) -> Vec<(String, String)> {
        let table = self
            .doc
            .get("bindings")
            .and_then(Item::as_table)
            .or_else(|| self.defaults.get("bindings").and_then(Item::as_table));
        table
            .map(|table| {
                table
                    .iter()
                    .filter_map(|(chord, action)| {
                        Some((chord.to_string(), action.as_str()?.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Write the complete binding table. Since a `[bindings]` table
    /// replaces every default, the app always writes all of them.
    pub fn set_bindings(&mut self, bindings: &[(String, String)]) {
        let mut table = Table::new();
        for (chord, action) in bindings {
            let chord = chord.trim();
            if !chord.is_empty() {
                table.insert(chord, Item::Value(Value::from(action.trim())));
            }
        }
        self.doc.insert("bindings", Item::Table(table));
    }

    /// Commands started with the session (`startup = [...]`).
    pub fn startup(&self) -> Vec<String> {
        self.doc
            .get("startup")
            .and_then(Item::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replace the startup commands; an empty list removes the key.
    pub fn set_startup(&mut self, commands: &[String]) {
        let commands: Vec<&str> = commands
            .iter()
            .map(|command| command.trim())
            .filter(|command| !command.is_empty())
            .collect();
        if commands.is_empty() {
            self.doc.remove("startup");
            return;
        }
        let mut array = toml_edit::Array::new();
        for command in commands {
            array.push(command);
        }
        // `startup` is a root key: it must come before the first table.
        if self.doc.contains_key("startup") {
            self.doc["startup"] = Item::Value(Value::Array(array));
        } else {
            let mut fresh: DocumentMut = format!("startup = {array}\n").parse().unwrap_or_default();
            for (key, item) in self.doc.iter() {
                fresh.insert(key, item.clone());
            }
            *fresh.decor_mut() = self.doc.decor().clone();
            self.doc = fresh;
        }
    }

    /// The file as it would be saved.
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// Check the edited file with the compositor's own parser.
    pub fn validate(&self) -> Result<Config, String> {
        Config::from_toml_str(&self.text()).map_err(|error| error.to_string())
    }

    /// Validate, then replace the file atomically (write a sibling, rename).
    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let dir = self
            .path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", self.path.display()))?;
        fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let temporary = dir.join(".veyron.toml.settings-tmp");
        let mut file = fs::File::create(&temporary)
            .map_err(|error| format!("{}: {error}", temporary.display()))?;
        file.write_all(self.text().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("{}: {error}", temporary.display()))?;
        fs::rename(&temporary, &self.path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            format!("{}: {error}", self.path.display())
        })
    }
}

/// Inline tables inside `table` become sub-tables, so fields can be read
/// and written along one kind of path.
fn expand(mut table: Table) -> Table {
    let inline: Vec<String> = table
        .iter()
        .filter(|(_, item)| item.as_inline_table().is_some() || item.as_table().is_some())
        .map(|(key, _)| key.to_string())
        .collect();
    for key in inline {
        let sub = match table.remove(&key) {
            Some(Item::Value(Value::InlineTable(inline))) => inline.into_table(),
            Some(Item::Table(sub)) => sub,
            _ => continue,
        };
        let mut sub = expand(sub);
        sub.set_implicit(false);
        table.insert(&key, Item::Table(sub));
    }
    table
}

/// The value at `path` inside an entry of a list of tables.
pub fn field(table: &Table, path: &[&str]) -> Option<Setting> {
    let (last, parents) = path.split_last()?;
    let mut table = table;
    for name in parents {
        table = table.get(name)?.as_table()?;
    }
    table.get(last).and_then(Setting::from_item)
}

/// Set (or, with `None`, remove) the value at `path` inside an entry;
/// sub-tables left empty go too.
pub fn set_field(table: &mut Table, path: &[&str], value: Option<&Setting>) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    if let Some((first, rest)) = parents.split_first() {
        if !table.contains_key(first) {
            if value.is_none() {
                return;
            }
            let mut sub = Table::new();
            sub.set_implicit(false);
            table.insert(first, Item::Table(sub));
        }
        let Some(sub) = table.get_mut(first).and_then(Item::as_table_mut) else {
            return;
        };
        let mut inner_path = rest.to_vec();
        inner_path.push(last);
        set_field(sub, &inner_path, value);
        if sub.is_empty() {
            table.remove(first);
        }
        return;
    }
    match value {
        Some(value) => {
            table.insert(last, Item::Value(value.to_value()));
        }
        None => {
            table.remove(last);
        }
    }
}

/// A new entry from the inline-table TOML of a catalog template.
pub fn template(text: &str) -> Table {
    format!("entry = {text}")
        .parse::<DocumentMut>()
        .ok()
        .and_then(|doc| doc.get("entry")?.as_inline_table().cloned())
        .map(|inline| expand(inline.into_table()))
        .unwrap_or_default()
}

fn lookup<'a>(table: &'a Table, key: &[&str]) -> Option<&'a Item> {
    let (last, tables) = key.split_last()?;
    let mut table = table;
    for name in tables {
        table = table.get(name)?.as_table()?;
    }
    table.get(last).filter(|item| !item.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(text: &str) -> Store {
        Store::from_str(Path::new("/tmp/veyron-settings-test.toml"), text).expect("parses")
    }

    #[test]
    fn values_come_from_the_file_or_the_defaults() {
        let store = store("[theme]\nseed = \"ocean\"\n");
        assert_eq!(
            store.get(&["theme", "seed"]),
            Some(Setting::Text("ocean".into()))
        );
        assert!(store.is_set(&["theme", "seed"]));
        // Not in the file: the built-in default.
        assert_eq!(store.get(&["layout", "gap"]), Some(Setting::Int(8)));
        assert!(!store.is_set(&["layout", "gap"]));
    }

    #[test]
    fn theme_overrides_show_what_the_window_style_uses() {
        let flat = store("[theme]\ndesign = \"flat\"\n");
        let material = store("");
        assert_eq!(flat.get(&["theme", "corner_radius"]), Some(Setting::Int(0)));
        assert!(matches!(
            material.get(&["theme", "corner_radius"]),
            Some(Setting::Int(radius)) if radius > 0
        ));
        let custom = store("[theme]\ncorner_radius = 20\n");
        assert_eq!(
            custom.get(&["theme", "corner_radius"]),
            Some(Setting::Int(20))
        );
    }

    #[test]
    fn edits_keep_comments_and_unrelated_lines() {
        let mut store = store(
            "# my setup\n[theme]\nseed = \"ocean\" # favourite\nmode = \"dark\"\n\n[behavior]\nfocus_follows_mouse = true\n",
        );
        store.set(&["theme", "seed"], &Setting::Text("forest".into()));
        store.set(&["layout", "gap"], &Setting::Int(12));
        let text = store.text();
        assert!(text.contains("# my setup"));
        assert!(text.contains("seed = \"forest\" # favourite"), "{text}");
        assert!(text.contains("mode = \"dark\""));
        assert!(text.contains("focus_follows_mouse = true"));
        assert!(
            text.contains("[layout]") && text.contains("gap = 12"),
            "{text}"
        );
        assert!(store.validate().is_ok());

        store.reset(&["theme", "seed"]);
        assert!(!store.is_set(&["theme", "seed"]));
        assert_eq!(
            store.get(&["theme", "seed"]),
            Some(Setting::Text("material".into())),
            "back to the default"
        );
    }

    #[test]
    fn editing_one_binding_keeps_every_other_default() {
        let mut store = store("");
        let mut bindings = store.bindings();
        assert!(bindings.len() >= 10, "defaults shown before any edit");
        let terminal = bindings
            .iter_mut()
            .find(|(chord, _)| chord == "super+return")
            .expect("default terminal binding");
        terminal.1 = "spawn kitty".into();
        store.set_bindings(&bindings);
        let config = store.validate().expect("valid");
        assert_eq!(config.bindings.len(), bindings.len(), "nothing lost");
        assert!(store.text().contains("\"spawn kitty\""), "{}", store.text());

        store.reset(&["bindings"]);
        assert_eq!(
            store.validate().expect("valid").bindings.len(),
            Config::default().bindings.len()
        );

        let mut bad = store.bindings();
        bad.push(("super+x".into(), "explode".into()));
        store.set_bindings(&bad);
        assert!(store.validate().is_err(), "unknown actions are refused");
    }

    #[test]
    fn startup_commands_are_a_root_list() {
        let mut store = store("[theme]\nseed = \"ocean\"\n");
        assert!(store.startup().is_empty());
        store.set_startup(&["waybar".into(), " ".into(), "mako".into()]);
        assert_eq!(
            store.startup(),
            vec!["waybar".to_string(), "mako".to_string()]
        );
        let config = store.validate().expect("valid");
        assert_eq!(
            config.startup,
            vec!["waybar".to_string(), "mako".to_string()]
        );
        assert!(store.text().contains("seed = \"ocean\""), "tables kept");
        store.set_startup(&[]);
        assert!(!store.text().contains("startup"));
    }

    #[test]
    fn lists_of_tables_read_both_spellings_and_write_sections() {
        let mut store = store(
            "rules = [{ app_id = \"mpv\", floating = true }]\n\n[[profiles]]\nname = \"a\"\nlayout = { gap = 4 }\n",
        );
        let rules = store.tables(&["rules"]);
        assert_eq!(rules.len(), 1);
        assert_eq!(
            field(&rules[0], &["app_id"]),
            Some(Setting::Text("mpv".into()))
        );
        let mut profiles = store.tables(&["profiles"]);
        assert_eq!(
            field(&profiles[0], &["layout", "gap"]),
            Some(Setting::Int(4))
        );
        set_field(&mut profiles[0], &["layout", "gap"], None);
        set_field(
            &mut profiles[0],
            &["motion", "enabled"],
            Some(&Setting::Bool(false)),
        );
        store.set_tables(&["profiles"], profiles);
        let mut rules = rules;
        rules.push(template(
            r#"{ title = "Picture-in-Picture", floating = true }"#,
        ));
        store.set_tables(&["rules"], rules);
        let text = store.text();
        assert!(text.contains("[[rules]]"), "{text}");
        assert!(!text.contains("layout"), "{text}");
        assert!(text.contains("[profiles.motion]"), "{text}");
        let config = store.validate().expect("valid");
        assert_eq!(config.rules.rules().len(), 2);
        store.set_tables(&["rules"], Vec::new());
        assert!(!store.text().contains("rules"));
    }

    #[test]
    fn string_lists_live_in_their_table() {
        let mut store = store("[wallpaper]\nimage = \"\"\n");
        store.set_strings(
            &["wallpaper", "folders"],
            &["~/a".into(), " ".into(), "~/b".into()],
        );
        assert_eq!(store.strings(&["wallpaper", "folders"]), vec!["~/a", "~/b"]);
        store.validate().expect("valid");
        store.set_strings(&["wallpaper", "folders"], &[]);
        assert!(!store.text().contains("folders"));
    }

    #[test]
    fn invalid_edits_are_refused_before_saving() {
        let dir = std::env::temp_dir().join(format!("veyron-settings-{}", std::process::id()));
        let path = dir.join("veyron.toml");
        let _ = fs::remove_dir_all(&dir);
        let mut store = Store::load(&path).expect("missing file is empty");
        store.set(&["layout", "gap"], &Setting::Int(-50));
        assert!(store.save().is_err(), "the compositor's parser rejects it");
        assert!(!path.exists(), "nothing written");

        store.set(&["layout", "gap"], &Setting::Int(10));
        store.save().expect("valid edit saves");
        let saved = fs::read_to_string(&path).expect("written");
        assert!(saved.contains("gap = 10"));
        assert!(!dir.join(".veyron.toml.settings-tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

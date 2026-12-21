//! VEYRON WM settings app: edit `veyron.toml` from a window.
//!
//! The pages come from [`catalog::PAGES`]; every change is validated with the
//! compositor's own parser and saved at once (see [`store::Store`]), and the
//! app repaints in the theme the configuration now describes.

// No `forbid(unsafe_code)`: the code Slint generates allows it locally. The
// workspace lint (`deny`) still rejects unsafe code written here.

mod catalog;
mod icon_themes;
mod snapshot;
mod store;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use slint::{platform::Key, Color, ComponentHandle, ModelRc, SharedString, VecModel};

use catalog::{Entry, FieldKind, Kind, List, Preset, Value, Words, PAGES, PRESETS};
use store::{Setting, Store};

#[allow(
    missing_debug_implementations,
    clippy::unwrap_used,
    clippy::todo,
    clippy::all
)]
mod ui {
    slint::include_modules!();
}
use ui::{
    App, FieldRow, IconThemeCard, ModeCard, PageInfo, Pair, PresetCard, Row, TableItem, Theme,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    En,
    Pt,
}

impl Lang {
    fn detect() -> Lang {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .unwrap_or_default();
        if locale.starts_with("pt") {
            Lang::Pt
        } else {
            Lang::En
        }
    }

    fn pick(self, (en, pt): Words) -> &'static str {
        match self {
            Lang::En => en,
            Lang::Pt => pt,
        }
    }
}

/// What the window shows besides the file: the page, the search and the
/// filter of the bindings.
#[derive(Debug, Default)]
struct View {
    search: String,
    filter: String,
    /// A chord recorded for the binding about to be added.
    new_chord: String,
}

struct Shared {
    store: Store,
    view: View,
    lang: Lang,
    /// The installed icon themes and their sample icons, read the first time
    /// the Icons page opens (the first entry follows the desktop).
    icon_themes: std::cell::OnceCell<Vec<(String, String, Vec<slint::Image>)>>,
    /// What the Display page's cards stand for, as last shown.
    display: RefCell<DisplayModes>,
    /// A mode change not yet kept: it goes back by itself.
    revert: Option<Revert>,
}

/// The Display page's cards: the `[output] mode` text of each ("auto"
/// first), and whether this session switches modes at all.
#[derive(Debug, Default)]
struct DisplayModes {
    texts: Vec<String>,
    switchable: bool,
}

/// How long a new mode waits for "Keep" before going back.
const REVERT_SECONDS: u32 = 15;

/// A mode change waiting for "Keep": what to put back (`None`: no
/// `[output] mode`, i.e. auto) and the seconds left.
#[derive(Debug, Clone)]
struct Revert {
    previous: Option<String>,
    left: u32,
}

/// `60.02` as "60.02 Hz" or "60,02 Hz".
fn hertz(refresh_mhz: i32, lang: Lang) -> String {
    let text = format!("{:.2}", f64::from(refresh_mhz) / 1000.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let text = if lang == Lang::Pt {
        text.replace('.', ",")
    } else {
        text.to_string()
    };
    format!("{text} Hz")
}

/// The Display page: "Automatic", then every mode the running Veyron's
/// screen offers, and a line above them.
fn display_cards(state: &Shared) -> (Vec<ModeCard>, String) {
    let lang = state.lang;
    let wanted = match state.store.get(&["output", "mode"]) {
        Some(Setting::Text(text)) if !text.trim().is_empty() => text.trim().to_string(),
        _ => "auto".to_string(),
    };
    let wish = veyron_core::config::ModeWish::parse(&wanted);
    let output = match veyron_ipc::request_default(&veyron_ipc::Request::Outputs) {
        Ok(veyron_ipc::Response::Outputs { outputs }) => outputs.into_iter().next(),
        _ => None,
    };
    let mut cards = Vec::new();
    let mut texts = Vec::new();
    let preferred = output
        .as_ref()
        .and_then(|output| output.modes.iter().find(|mode| mode.preferred).copied());
    cards.push(ModeCard {
        title: lang.pick(("Automatic", "Automático")).into(),
        detail: match preferred {
            Some(mode) => format!(
                "{} · {} × {} · {}",
                lang.pick(("What the screen recommends", "O que a tela recomenda")),
                mode.width,
                mode.height,
                hertz(mode.refresh_mhz, lang)
            ),
            None => lang
                .pick(("What the screen recommends", "O que a tela recomenda"))
                .to_string(),
        }
        .into(),
        badge: SharedString::new(),
        active: wish.is_none(),
    });
    texts.push("auto".to_string());

    let Some(output) = output else {
        // Not under Veyron: at least the mode the file asks for.
        if let Some(wish) = wish {
            cards.push(ModeCard {
                title: format!("{} × {}", wish.width, wish.height).into(),
                detail: wish
                    .refresh_mhz
                    .map(|mhz| hertz(mhz, lang))
                    .unwrap_or_default()
                    .into(),
                badge: SharedString::new(),
                active: true,
            });
            texts.push(wanted);
        }
        *state.display.borrow_mut() = DisplayModes {
            texts,
            switchable: false,
        };
        let note = lang.pick((
            "Veyron is not running here: open this page in a Veyron session to see the screen's modes.",
            "O Veyron não está rodando aqui: abra esta página numa sessão do Veyron para ver os modos da tela.",
        ));
        return (cards, note.to_string());
    };

    let sizes: Vec<(i32, i32, i32)> = output
        .modes
        .iter()
        .map(|mode| (mode.width, mode.height, mode.refresh_mhz))
        .collect();
    let picked = wish.and_then(|wish| wish.pick(&sizes));
    for (index, mode) in output.modes.iter().enumerate() {
        let current = output.current.is_some_and(|current| {
            (current.width, current.height, current.refresh_mhz)
                == (mode.width, mode.height, mode.refresh_mhz)
        });
        let mut detail = hertz(mode.refresh_mhz, lang);
        if current {
            detail.push_str(lang.pick((" · on screen now", " · na tela agora")));
        }
        cards.push(ModeCard {
            title: format!("{} × {}", mode.width, mode.height).into(),
            detail: detail.into(),
            badge: if mode.preferred {
                lang.pick(("Recommended", "Recomendado")).into()
            } else {
                SharedString::new()
            },
            active: picked == Some(index),
        });
        texts.push(veyron_core::config::mode_text(
            mode.width,
            mode.height,
            mode.refresh_mhz,
        ));
    }
    let mut note = format!("{} · {} {}", output.name, output.make, output.model);
    if wish.is_some() && picked.is_none() {
        note.push_str(lang.pick((
            ". The mode in the file is not one this screen offers; it runs at the recommended one.",
            ". O modo no arquivo não é um que esta tela oferece; ela usa o recomendado.",
        )));
    }
    if !output.switchable {
        note = lang
            .pick((
                "This session cannot change the mode (it runs in a window): the choice applies in a Veyron session started from a TTY.",
                "Esta sessão não muda o modo (roda numa janela): a escolha vale numa sessão do Veyron iniciada pelo TTY.",
            ))
            .to_string();
    }
    *state.display.borrow_mut() = DisplayModes {
        texts,
        switchable: output.switchable,
    };
    (cards, note)
}

/// Show the question after a mode change, or hide it.
fn show_revert(app: &App, state: &Shared) {
    let lang = state.lang;
    match &state.revert {
        Some(revert) => {
            app.set_confirm_left(revert.left as i32);
            app.set_confirm_text(
                format!(
                    "{} {} s.",
                    lang.pick((
                        "Keep this mode? Going back to the previous one in",
                        "Manter este modo? Voltando ao anterior em",
                    )),
                    revert.left
                )
                .into(),
            );
        }
        None => app.set_confirm_left(0),
    }
}

/// Put `[output] mode` back as it was before the change.
fn put_back_mode(app: &App, state: &mut Shared, previous: Option<String>) {
    match previous {
        Some(text) => state.store.set(&["output", "mode"], &Setting::Text(text)),
        None => state.store.reset(&["output", "mode"]),
    }
    commit(app, state);
}

/// Veyron's mark for the sidebar.
fn logo() -> slint::Image {
    let side = 56;
    let pixels = veyron_core::logo::render(side, veyron_core::logo::LogoStyle::Orb);
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    buffer.make_mut_bytes().copy_from_slice(&pixels);
    slint::Image::from_rgba8(buffer)
}

/// The Icons page's cards: "follow the desktop", then every theme.
fn icon_theme_list(lang: Lang) -> Vec<(String, String, Vec<slint::Image>)> {
    let desktop = icon_themes::desktop();
    let installed = icon_themes::installed();
    let desktop_name = installed
        .iter()
        .find(|theme| theme.id == desktop)
        .map_or(desktop.clone(), |theme| theme.name.clone());
    let mut list = vec![(
        String::new(),
        format!(
            "{} · {desktop_name}",
            lang.pick(("Follow the desktop", "Seguir o sistema"))
        ),
        icon_themes::preview(&desktop),
    )];
    list.extend(installed.into_iter().map(|theme| {
        let preview = icon_themes::preview(&theme.id);
        (theme.id, theme.name, preview)
    }));
    list
}

fn icon_theme_cards(state: &Shared) -> Vec<IconThemeCard> {
    let chosen = match state.store.get(&["theme", "icons"]) {
        Some(Setting::Text(text)) => text.trim().to_string(),
        _ => String::new(),
    };
    state
        .icon_themes
        .get_or_init(|| icon_theme_list(state.lang))
        .iter()
        .map(|(id, name, icons)| IconThemeCard {
            name: name.into(),
            id: id.into(),
            active: *id == chosen,
            icons: ModelRc::new(VecModel::from(icons.clone())),
        })
        .collect()
}

type State = Rc<RefCell<Shared>>;

fn config_path() -> PathBuf {
    std::env::args()
        .skip_while(|argument| argument != "--config" && argument != "-c")
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(veyron_core::Config::default_path)
}

/// Lower case without accents, so "animacoes" finds "Animações".
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'ê' | 'è' => 'e',
            'í' | 'î' => 'i',
            'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// The card of one entry.
fn row(store: &Store, page: usize, index: usize, entry: &Entry, lang: Lang, where_: &str) -> Row {
    let value = store.get(entry.key);
    let mut row = Row {
        page: page as i32,
        index: index as i32,
        label: lang.pick(entry.label).into(),
        help: lang.pick(entry.help).into(),
        r#where: where_.into(),
        is_set: store.is_set(entry.key),
        ..Row::default()
    };
    match entry.kind {
        Kind::Toggle => {
            row.kind = 0;
            row.on = matches!(value, Some(Setting::Bool(true)));
        }
        Kind::Choice(options) => {
            row.kind = 1;
            let current = match &value {
                Some(Setting::Text(text)) => text.clone(),
                _ => String::new(),
            };
            let mut labels: Vec<SharedString> = options
                .iter()
                .map(|(_, en, pt)| lang.pick((en, pt)).into())
                .collect();
            row.choice = match options.iter().position(|(stored, _, _)| *stored == current) {
                Some(index) => index as i32,
                // A value the list does not know (a custom colour): show it
                // as an extra choice.
                None => {
                    labels.push(current.as_str().into());
                    labels.len() as i32 - 1
                }
            };
            row.options = ModelRc::new(VecModel::from(labels));
        }
        Kind::Int { min, max, step } => {
            row.kind = 2;
            row.number = match value {
                Some(Setting::Int(number)) => number as f32,
                _ => min as f32,
            };
            (row.min, row.max, row.step) = (min as f32, max as f32, step as f32);
        }
        Kind::Float { min, max, step } => {
            row.kind = 3;
            row.number = match value {
                Some(Setting::Float(number)) => number as f32,
                Some(Setting::Int(number)) => number as f32,
                _ => min as f32,
            };
            (row.min, row.max, row.step) = (min as f32, max as f32, step as f32);
        }
        Kind::Text => {
            row.kind = 4;
            row.text = match value {
                Some(Setting::Text(text)) => text.into(),
                _ => SharedString::new(),
            };
        }
    }
    row
}

/// The cards on screen: the page's, or every match of the search.
fn rows(state: &Shared, page: usize) -> Vec<Row> {
    let lang = state.lang;
    let query = fold(state.view.search.trim());
    if query.is_empty() {
        return PAGES[page]
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| row(&state.store, page, index, entry, lang, ""))
            .collect();
    }
    catalog::all_entries()
        .filter(|(page, _, entry)| {
            [
                entry.label.0,
                entry.label.1,
                entry.help.0,
                entry.help.1,
                PAGES[*page].title.0,
                PAGES[*page].title.1,
            ]
            .iter()
            .any(|text| fold(text).contains(&query))
                || entry.key.join(".").contains(&query)
        })
        .map(|(page, index, entry)| {
            row(
                &state.store,
                page,
                index,
                entry,
                lang,
                lang.pick(PAGES[page].title),
            )
        })
        .collect()
}

/// `super+shift+b` as `Super + Shift + B`.
fn pretty_chord(chord: &str) -> String {
    chord
        .split('+')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// The setting a preset value writes.
fn setting_of(value: Value) -> Setting {
    match value {
        Value::Text(text) => Setting::Text(text.to_string()),
        Value::Int(number) => Setting::Int(number),
        Value::Float(number) => Setting::Float(number),
    }
}

fn apply_preset(store: &mut Store, preset: &Preset) {
    for (key, value) in preset.values {
        store.set(key, &setting_of(*value));
    }
}

/// A card for every preset, in the colours it would give.
fn preset_cards(store: &Store, lang: Lang) -> Vec<PresetCard> {
    PRESETS
        .iter()
        .map(|preset| {
            let mut trial = store.clone();
            apply_preset(&mut trial, preset);
            let active = preset
                .values
                .iter()
                .all(|(key, value)| store.get(key) == Some(setting_of(*value)));
            let radius = preset
                .values
                .iter()
                .find_map(|(key, value)| match (key, value) {
                    (["theme", "corner_radius"], Value::Int(radius)) => Some(*radius as i32),
                    _ => None,
                })
                .unwrap_or(12);
            PresetCard {
                name: preset.name.into(),
                tag: "".into(),
                about: lang.pick(preset.about).into(),
                active,
                radius,
                colours: theme(&trial, None),
                picture: slint::Image::default(),
                has_picture: false,
            }
        })
        .chain(rice_cards(store, lang))
        .collect()
}

/// A card for every rice, in the colours it would give; after the presets.
fn rice_cards(store: &Store, lang: Lang) -> Vec<PresetCard> {
    let current = veyron_core::rice::current();
    veyron_core::rice::list()
        .into_iter()
        .filter_map(|rice| {
            let text = rice_text(&rice)?;
            let (merged, _) =
                veyron_core::rice::overlay(&store.text(), &text, rice.dir.as_deref()).ok()?;
            let trial = Store::from_str(store.path(), &merged).ok()?;
            let radius = match trial.get(&["theme", "corner_radius"]) {
                Some(Setting::Int(radius)) => radius as i32,
                _ => 12,
            };
            let about = match lang {
                Lang::Pt if !rice.description_pt.is_empty() => &rice.description_pt,
                _ => &rice.description,
            };
            let picture = rice_picture(&rice, &trial);
            Some(PresetCard {
                name: rice.name.clone().into(),
                tag: "Rice".into(),
                about: about.clone().into(),
                active: current.as_deref() == Some(rice.slug.as_str()),
                radius,
                colours: theme(&trial, None),
                has_picture: picture.is_some(),
                picture: picture.unwrap_or_default(),
            })
        })
        .collect()
}

/// The picture on a rice's card: the built-in ones carry theirs (drawn by
/// the compositor's shader at the rice's colours); one on disk shows its
/// `preview.png` or `preview.jpg`, else its wallpaper picture. Decoded once.
fn rice_picture(rice: &veyron_core::rice::RiceInfo, trial: &Store) -> Option<slint::Image> {
    thread_local! {
        static PICTURES: RefCell<std::collections::HashMap<String, Option<slint::Image>>> =
            RefCell::default();
    }
    let source: Option<(String, Vec<u8>)> = match &rice.dir {
        None => veyron_core::rice::builtin_picture(&rice.slug)
            .map(|bytes| (format!("builtin:{}", rice.slug), bytes.to_vec())),
        Some(dir) => {
            let wallpaper = match trial.get(&["wallpaper", "image"]) {
                Some(Setting::Text(path)) if !path.is_empty() => Some(PathBuf::from(path)),
                _ => None,
            };
            ["preview.png", "preview.jpg"]
                .iter()
                .map(|name| dir.join(name))
                .chain(wallpaper)
                .find(|path| path.is_file())
                .and_then(|path| {
                    // Pictures past 40 MB are not worth the wait.
                    let small = std::fs::metadata(&path).ok()?.len() < 40 << 20;
                    let key = path.display().to_string();
                    let cached = PICTURES.with(|cache| cache.borrow().contains_key(&key));
                    if cached || !small {
                        return Some((key, Vec::new()));
                    }
                    Some((key, std::fs::read(&path).ok()?))
                })
        }
    };
    let (key, bytes) = source?;
    PICTURES.with(|cache| {
        cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let picture = image::load_from_memory(&bytes)
                    .ok()?
                    .thumbnail(320, 180)
                    .to_rgba8();
                let (width, height) = picture.dimensions();
                Some(slint::Image::from_rgba8(
                    slint::SharedPixelBuffer::clone_from_slice(picture.as_raw(), width, height),
                ))
            })
            .clone()
    })
}

/// The `rice.toml` of a rice, built in or on disk.
fn rice_text(rice: &veyron_core::rice::RiceInfo) -> Option<String> {
    match &rice.dir {
        Some(dir) => std::fs::read_to_string(dir.join("rice.toml")).ok(),
        None => veyron_core::rice::builtin_text(&rice.slug).map(str::to_string),
    }
}

/// The window colours: the Material You scheme the configuration describes.
fn theme(store: &Store, light: Option<bool>) -> Theme {
    let mut config = store
        .validate()
        .map(|config| config.theme)
        .unwrap_or_else(|_| veyron_core::Config::default().theme);
    if let Some(light) = light {
        config.mode = if light {
            veyron_core::ThemeMode::Light
        } else {
            veyron_core::ThemeMode::Dark
        };
    }
    let light = config.mode == veyron_core::ThemeMode::Light;
    let palette = config.palette();
    let colour = |role: &str| {
        palette
            .rgba(role)
            .map(|[r, g, b, a]| Color::from_argb_f32(a, r, g, b))
            .unwrap_or_else(|| Color::from_rgb_u8(128, 128, 128))
    };
    // Light: white cards on a grey window, so the parts stand apart (an
    // all-white page loses them).
    let (background, surface, surface_high) = if light {
        (
            colour("surface_container_high"),
            colour("surface_container_lowest"),
            colour("surface_container"),
        )
    } else {
        (
            colour("background"),
            colour("surface_container"),
            colour("surface_container_highest"),
        )
    };
    Theme {
        background,
        surface,
        surface_high,
        primary: colour("primary"),
        on_primary: colour("on_primary"),
        secondary: colour("secondary"),
        tertiary: colour("tertiary"),
        on_surface: colour("on_surface"),
        on_surface_variant: colour("on_surface_variant"),
        outline: colour("outline"),
    }
}

fn current_page(app: &App) -> usize {
    (app.get_current_page().max(0) as usize).min(PAGES.len() - 1)
}

/// A field of a list entry as the card shows it.
fn field_row(table: &toml_edit::Table, field: &catalog::Field, lang: Lang) -> FieldRow {
    let value = store::field(table, field.key);
    let unset = lang.pick(("—", "—"));
    let mut row = FieldRow {
        label: lang.pick(field.label).into(),
        ..FieldRow::default()
    };
    let choice = |options: Vec<SharedString>, index: usize| -> (ModelRc<SharedString>, i32) {
        (ModelRc::new(VecModel::from(options)), index as i32)
    };
    match field.kind {
        FieldKind::Text | FieldKind::Int | FieldKind::Float => {
            row.kind = 0;
            row.text = match value {
                Some(Setting::Text(text)) => text.into(),
                Some(Setting::Int(number)) => number.to_string().into(),
                Some(Setting::Float(number)) => number.to_string().into(),
                Some(Setting::Bool(on)) => on.to_string().into(),
                None => SharedString::new(),
            };
        }
        FieldKind::Bool => {
            row.kind = 1;
            let options = vec![
                unset.into(),
                lang.pick(("On", "Ligado")).into(),
                lang.pick(("Off", "Desligado")).into(),
            ];
            let index = match value {
                Some(Setting::Bool(true)) => 1,
                Some(Setting::Bool(false)) => 2,
                _ => 0,
            };
            (row.options, row.choice) = choice(options, index);
        }
        FieldKind::Choice(options) => {
            row.kind = 1;
            let current = match value {
                Some(Setting::Text(text)) => text,
                _ => String::new(),
            };
            let mut labels: Vec<SharedString> = vec![unset.into()];
            labels.extend(
                options
                    .iter()
                    .map(|(_, en, pt)| SharedString::from(lang.pick((en, pt)))),
            );
            let index = options
                .iter()
                .position(|(stored, _, _)| *stored == current)
                .map_or(0, |index| index + 1);
            (row.options, row.choice) = choice(labels, index);
        }
    }
    row
}

fn refresh(app: &App, state: &Shared) {
    let lang = state.lang;
    let page = current_page(app);
    let searching = !state.view.search.trim().is_empty();
    app.set_searching(searching);
    let rows = rows(state, page);
    if searching {
        app.set_heading(lang.pick(("Search", "Busca")).into());
        app.set_subtitle(SharedString::new());
    } else {
        app.set_heading(lang.pick(PAGES[page].title).into());
        let changed = PAGES[page]
            .entries
            .iter()
            .filter(|entry| state.store.is_set(entry.key))
            .count();
        app.set_subtitle(match changed {
            0 => SharedString::new(),
            1 => lang.pick(("1 setting changed", "1 ajuste alterado")).into(),
            n => format!(
                "{n} {}",
                lang.pick(("settings changed", "ajustes alterados"))
            )
            .into(),
        });
    }
    app.set_rows(ModelRc::new(VecModel::from(rows)));
    app.set_show_preview(PAGES[page].id == "appearance" || PAGES[page].id == "windows");
    if let Ok(config) = state.store.validate() {
        let design = config.theme.design();
        app.set_preview_radius(design.corner_radius);
        app.set_preview_border(design.border_width);
    }

    let (mode, pairs, items, first, second, add): (
        i32,
        Vec<Pair>,
        Vec<TableItem>,
        Words,
        Words,
        Words,
    ) = match PAGES[page].list {
        List::None => (
            0,
            Vec::new(),
            Vec::new(),
            ("", ""),
            ("", ""),
            ("Add", "Adicionar"),
        ),
        List::Modes => (6, Vec::new(), Vec::new(), ("", ""), ("", ""), ("", "")),
        List::IconThemes => (
            5,
            Vec::new(),
            Vec::new(),
            ("", ""),
            ("", ""),
            ("Install from file…", "Instalar de arquivo…"),
        ),
        List::Presets => (
            4,
            Vec::new(),
            Vec::new(),
            ("", ""),
            ("", ""),
            ("Apply", "Aplicar"),
        ),
        List::Bindings => {
            let filter = fold(state.view.filter.trim());
            let pairs = state
                .store
                .bindings()
                .into_iter()
                .enumerate()
                .map(|(index, (chord, action))| {
                    let about = veyron_core::describe::describe(&action, lang == Lang::Pt);
                    (index, chord, action, about)
                })
                .filter(|(_, chord, action, about)| {
                    filter.is_empty()
                        || fold(chord).contains(&filter)
                        || fold(action).contains(&filter)
                        || fold(about).contains(&filter)
                        || fold(&pretty_chord(chord)).contains(&filter)
                })
                .map(|(index, chord, action, about)| Pair {
                    index: index as i32,
                    shown: pretty_chord(&chord).into(),
                    first: chord.into(),
                    second: action.into(),
                    about: about.into(),
                })
                .collect();
            (
                1,
                pairs,
                Vec::new(),
                ("", ""),
                ("Action, e.g. spawn firefox", "Ação, ex. spawn firefox"),
                ("Add", "Adicionar"),
            )
        }
        List::Strings { key, hint } => {
            let pairs = state
                .store
                .strings(key)
                .into_iter()
                .enumerate()
                .map(|(index, text)| Pair {
                    index: index as i32,
                    first: text.into(),
                    ..Pair::default()
                })
                .collect();
            (2, pairs, Vec::new(), hint, ("", ""), ("Add", "Adicionar"))
        }
        List::Tables {
            key,
            fields,
            title,
            add,
            ..
        } => {
            let items = state
                .store
                .tables(key)
                .iter()
                .enumerate()
                .map(|(index, table)| TableItem {
                    title: match store::field(table, title) {
                        Some(Setting::Text(text)) if !text.is_empty() => text.into(),
                        _ => format!("#{}", index + 1).into(),
                    },
                    fields: ModelRc::new(VecModel::from(
                        fields
                            .iter()
                            .map(|field| field_row(table, field, lang))
                            .collect::<Vec<_>>(),
                    )),
                })
                .collect();
            (3, Vec::new(), items, ("", ""), ("", ""), add)
        }
    };
    app.set_list_mode(mode);
    app.set_rice_undo_label(
        if mode == 4 && veyron_core::rice::state_dir().join("undo.toml").is_file() {
            lang.pick(("Undo the last rice", "Desfazer o último rice"))
                .into()
        } else {
            "".into()
        },
    );
    app.set_presets(ModelRc::new(VecModel::from(if mode == 4 {
        preset_cards(&state.store, lang)
    } else {
        Vec::new()
    })));
    let (modes, modes_note) = if mode == 6 {
        display_cards(state)
    } else {
        (Vec::new(), String::new())
    };
    app.set_modes(ModelRc::new(VecModel::from(modes)));
    app.set_modes_note(modes_note.into());
    show_revert(app, state);
    app.set_icon_themes(ModelRc::new(VecModel::from(if mode == 5 {
        icon_theme_cards(state)
    } else {
        Vec::new()
    })));
    app.set_pairs(ModelRc::new(VecModel::from(pairs)));
    app.set_items(ModelRc::new(VecModel::from(items)));
    app.set_first_hint(lang.pick(first).into());
    app.set_second_hint(lang.pick(second).into());
    app.set_add_label(lang.pick(add).into());
    app.set_new_chord(pretty_chord(&state.view.new_chord).into());
    // The app follows the desktop's light or dark mode.
    let light = state
        .store
        .validate()
        .is_ok_and(|config| config.theme.mode == veyron_core::ThemeMode::Light);
    app.set_theme(theme(&state.store, None));
    app.set_light(light);
}

/// Validate and save, or put the file back and explain.
fn commit(app: &App, state: &mut Shared) {
    let lang = state.lang;
    match state.store.save() {
        Ok(()) => {
            app.set_status(
                lang.pick((
                    "Saved: Veyron applies it in a moment (super+r in the lite edition).",
                    "Salvo: o Veyron aplica em instantes (super+r na edição lite).",
                ))
                .into(),
            );
            app.set_status_error(false);
        }
        Err(error) => {
            if let Ok(previous) = Store::load(state.store.path()) {
                state.store = previous;
            }
            app.set_status(error.into());
            app.set_status_error(true);
        }
    }
    refresh(app, state);
}

fn refuse(app: &App, message: String) {
    app.set_status(message.into());
    app.set_status_error(true);
}

/// Read the simple list of the current page, let `edit` change it, write it.
fn edit_list(app: &App, state: &mut Shared, edit: impl FnOnce(&mut Vec<(String, String)>)) {
    match PAGES[current_page(app)].list {
        List::Bindings => {
            let mut bindings = state.store.bindings();
            edit(&mut bindings);
            state.store.set_bindings(&bindings);
        }
        List::Strings { key, .. } => {
            let mut list: Vec<(String, String)> = state
                .store
                .strings(key)
                .into_iter()
                .map(|text| (text, String::new()))
                .collect();
            edit(&mut list);
            let list: Vec<String> = list.into_iter().map(|(text, _)| text).collect();
            state.store.set_strings(key, &list);
        }
        _ => return,
    }
    commit(app, state);
}

/// Read the list of tables of the current page, let `edit` change it, write it.
fn edit_tables(
    app: &App,
    state: &mut Shared,
    edit: impl FnOnce(&mut Vec<toml_edit::Table>, &'static [catalog::Field]),
) {
    let List::Tables { key, fields, .. } = PAGES[current_page(app)].list else {
        return;
    };
    let mut tables = state.store.tables(key);
    edit(&mut tables, fields);
    state.store.set_tables(key, tables);
    commit(app, state);
}

/// The binding a key press makes, or `None` while only modifiers are down.
/// `Some(Err)` means the recording was cancelled (Escape alone).
fn chord_of(
    text: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
) -> Option<Result<String, ()>> {
    let ch = text.chars().next()?;
    let special = |key: Key| ch == char::from(key);
    let modifiers = [
        Key::Shift,
        Key::ShiftR,
        Key::Control,
        Key::ControlR,
        Key::Alt,
        Key::AltGr,
        Key::Meta,
        Key::MetaR,
    ];
    if modifiers.into_iter().any(special) {
        return None;
    }
    if special(Key::Escape) && !(ctrl || alt || shift || meta) {
        return Some(Err(()));
    }
    let named = [
        (Key::Return, "return"),
        (Key::Tab, "tab"),
        (Key::Backspace, "backspace"),
        (Key::Delete, "delete"),
        (Key::Escape, "escape"),
        (Key::Home, "home"),
        (Key::End, "end"),
        (Key::PageUp, "prior"),
        (Key::PageDown, "next"),
        (Key::LeftArrow, "left"),
        (Key::RightArrow, "right"),
        (Key::UpArrow, "up"),
        (Key::DownArrow, "down"),
        (Key::Insert, "insert"),
        (Key::Space, "space"),
        (Key::F1, "f1"),
        (Key::F2, "f2"),
        (Key::F3, "f3"),
        (Key::F4, "f4"),
        (Key::F5, "f5"),
        (Key::F6, "f6"),
        (Key::F7, "f7"),
        (Key::F8, "f8"),
        (Key::F9, "f9"),
        (Key::F10, "f10"),
        (Key::F11, "f11"),
        (Key::F12, "f12"),
    ];
    let name: String = if let Some((_, name)) = named.iter().find(|(key, _)| special(*key)) {
        (*name).to_string()
    } else {
        // Shift changes the character; bindings name the key itself.
        let base = match ch {
            '!' => '1',
            '@' => '2',
            '#' => '3',
            '$' => '4',
            '%' => '5',
            '^' => '6',
            '&' => '7',
            '*' => '8',
            '(' => '9',
            ')' => '0',
            '_' => '-',
            '+' => '=',
            '{' => '[',
            '}' => ']',
            '|' => '\\',
            ':' => ';',
            '"' => '\'',
            '<' => ',',
            '>' => '.',
            '?' => '/',
            '~' => '`',
            other => other.to_lowercase().next().unwrap_or(other),
        };
        match base {
            '-' => "minus".into(),
            '=' => "equal".into(),
            '[' => "bracketleft".into(),
            ']' => "bracketright".into(),
            '\\' => "backslash".into(),
            ';' => "semicolon".into(),
            '\'' => "apostrophe".into(),
            ',' => "comma".into(),
            '.' => "period".into(),
            '/' => "slash".into(),
            '`' => "grave".into(),
            'ç' => "ccedilla".into(),
            c if c.is_alphanumeric() => c.to_string(),
            // Keys Slint names with private characters we do not know.
            _ => return None,
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    if meta {
        parts.push("super");
    }
    if ctrl {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    parts.push(&name);
    Some(Ok(parts.join("+")))
}

/// Parse what was typed into a field of a list entry; `None` clears it.
fn parse_field(kind: FieldKind, text: &str) -> Result<Option<Setting>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(match kind {
        FieldKind::Int => Setting::Int(text.parse().map_err(|_| ())?),
        FieldKind::Float => Setting::Float(text.replace(',', ".").parse().map_err(|_| ())?),
        _ => Setting::Text(text.to_string()),
    }))
}

const HELP: &str = "\
Veyron Settings: edit the VEYRON WM configuration in a window

Usage: veyron-settings [OPTIONS]

Options:
  -c, --config <PATH>   Configuration file (default: $XDG_CONFIG_HOME/veyron/veyron.toml)
  -p, --page <ID>       Open on a page: themes, appearance, windows, layout, motion,
                        behavior, input, menu, dashboard, volume, wallpaper,
                        shortcuts, corners, workspaces, rules, profiles, startup
      --search          Put the cursor in the shortcuts filter
  -h, --help            Print this help
  -V, --version         Print the version
";

/// The page `--page <ID>` asks for (an id from the catalog, or a page
/// title in either language), if any.
fn start_page(args: &[String]) -> Option<usize> {
    let wanted = args
        .iter()
        .skip_while(|argument| *argument != "--page" && *argument != "-p")
        .nth(1)?
        .to_lowercase();
    let alias = match wanted.as_str() {
        "theme" | "look" => "appearance",
        "keyboard" | "mouse" => "input",
        "bindings" | "keys" => "shortcuts",
        "orb" | "sphere" => "menu",
        "widgets" => "dashboard",
        "osd" | "sound" => "volume",
        "hot-corners" => "corners",
        other => other,
    };
    PAGES.iter().position(|page| {
        page.id == alias
            || page.title.0.to_lowercase() == wanted
            || page.title.1.to_lowercase() == wanted
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Answered without opening a window, so scripts and packaging checks
    // work without a display.
    if std::env::args().any(|argument| argument == "-h" || argument == "--help") {
        print!("{HELP}");
        return Ok(());
    }
    if std::env::args().any(|argument| argument == "-V" || argument == "--version") {
        println!("veyron-settings {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let lang = Lang::detect();
    let path = config_path();
    let state: State = Rc::new(RefCell::new(Shared {
        store: Store::load(&path)?,
        view: View::default(),
        lang,
        icon_themes: std::cell::OnceCell::new(),
        display: RefCell::default(),
        revert: None,
    }));
    let snapshot = std::env::var_os("VEYRON_SETTINGS_SNAPSHOT").map(PathBuf::from);
    let snapshot_window = match snapshot {
        Some(_) => Some(snapshot::install()?),
        None => None,
    };
    let app = App::new()?;
    app.set_logo(logo());

    app.set_pages(ModelRc::new(VecModel::from(
        PAGES
            .iter()
            .map(|page| PageInfo {
                title: lang.pick(page.title).into(),
                icon: page.icon.into(),
            })
            .collect::<Vec<_>>(),
    )));
    let args: Vec<String> = std::env::args().collect();
    if let Some(page) = start_page(&args) {
        app.set_current_page(page as i32);
    }
    // `--search`: straight to the filter (the sphere's "Shortcuts" row).
    app.set_focus_filter(args.iter().any(|argument| argument == "--search"));
    app.set_config_path(path.display().to_string().into());
    app.set_reset_label(lang.pick(("Reset to default", "Voltar ao padrão")).into());
    app.set_reset_all_label(lang.pick(("Restore defaults", "Restaurar padrões")).into());
    app.set_search_hint(lang.pick(("Search settings", "Buscar ajustes")).into());
    app.set_nothing_found(lang.pick(("Nothing found.", "Nada encontrado.")).into());
    app.set_in_use_label(lang.pick(("In use", "Em uso")).into());
    app.set_keep_label(lang.pick(("Keep", "Manter")).into());
    app.set_revert_label(lang.pick(("Go back", "Voltar")).into());
    app.set_apply_label(lang.pick(("Use", "Usar")).into());
    app.set_empty_label(
        lang.pick((
            "Nothing here yet: add the first one below.",
            "Nada aqui ainda: adicione o primeiro abaixo.",
        ))
        .into(),
    );
    app.set_filter_hint(lang.pick(("Filter shortcuts", "Filtrar atalhos")).into());
    app.set_record_label(
        lang.pick(("Click and press keys", "Clique e aperte as teclas"))
            .into(),
    );
    app.set_record_hint(
        lang.pick((
            "Press the keys… (Esc cancels)",
            "Aperte as teclas… (Esc cancela)",
        ))
        .into(),
    );
    refresh(&app, &state.borrow());

    // Each callback runs with the app and the state.
    macro_rules! on {
        ($setter:ident, |$app:ident, $state:ident $(, $arg:ident)*| $body:block) => {{
            let weak = app.as_weak();
            let shared = state.clone();
            app.$setter(move |$($arg),*| {
                let Some($app) = weak.upgrade() else { return };
                let $state = &mut *shared.borrow_mut();
                $body
            });
        }};
    }
    let entry_at = |page: i32, index: i32| -> Option<&'static Entry> {
        PAGES
            .get(page.max(0) as usize)?
            .entries
            .get(index.max(0) as usize)
    };

    // The moon and sun switch the whole desktop between dark and light.
    on!(on_look_toggled, |app, state| {
        let light = state
            .store
            .validate()
            .is_ok_and(|config| config.theme.mode == veyron_core::ThemeMode::Light);
        let mode = if light { "dark" } else { "light" };
        state
            .store
            .set(&["theme", "mode"], &Setting::Text(mode.into()));
        commit(&app, state);
        refresh(&app, state);
    });

    on!(on_page_selected, |app, state, _page| {
        state.view.search.clear();
        state.view.filter.clear();
        state.view.new_chord.clear();
        app.set_recording(-1);
        app.set_status(SharedString::new());
        refresh(&app, state);
    });

    on!(on_search_changed, |app, state, text| {
        state.view.search = text.to_string();
        refresh(&app, state);
    });

    on!(on_filter_changed, |app, state, text| {
        state.view.filter = text.to_string();
        refresh(&app, state);
    });

    on!(on_toggled, |app, state, page, index, on| {
        let Some(entry) = entry_at(page, index) else {
            return;
        };
        state.store.set(entry.key, &Setting::Bool(on));
        commit(&app, state);
    });

    on!(on_chosen, |app, state, page, index, choice| {
        let Some(entry) = entry_at(page, index) else {
            return;
        };
        let Kind::Choice(options) = entry.kind else {
            return;
        };
        // The extra entry for an unknown value keeps that value.
        let Some((stored, _, _)) = options.get(choice.max(0) as usize) else {
            return;
        };
        state
            .store
            .set(entry.key, &Setting::Text((*stored).to_string()));
        commit(&app, state);
    });

    on!(on_number, |app, state, page, index, value| {
        let Some(entry) = entry_at(page, index) else {
            return;
        };
        let setting = match entry.kind {
            Kind::Int { min, max, .. } => {
                Setting::Int((f64::from(value).round() as i64).clamp(min, max))
            }
            Kind::Float { min, max, .. } => {
                // Two decimals, so the file reads 0.85 instead of 0.8500000238.
                let rounded = (f64::from(value) * 100.0).round() / 100.0;
                Setting::Float(rounded.clamp(min, max))
            }
            _ => return,
        };
        state.store.set(entry.key, &setting);
        commit(&app, state);
    });

    on!(on_edited, |app, state, page, index, text| {
        let Some(entry) = entry_at(page, index) else {
            return;
        };
        let text = text.trim();
        // A key without a default (a hot corner) goes when emptied.
        if text.is_empty() && catalog::OPTIONAL.contains(&entry.key) {
            state.store.reset(entry.key);
        } else {
            state.store.set(entry.key, &Setting::Text(text.to_string()));
        }
        commit(&app, state);
    });

    on!(on_reset, |app, state, page, index| {
        let Some(entry) = entry_at(page, index) else {
            return;
        };
        state.store.reset(entry.key);
        commit(&app, state);
    });

    on!(on_pair_edited, |app, state, index, first, second| {
        edit_list(&app, state, |list| {
            if let Some(pair) = list.get_mut(index.max(0) as usize) {
                *pair = (first.trim().to_string(), second.trim().to_string());
            }
        });
    });

    on!(on_pair_removed, |app, state, index| {
        edit_list(&app, state, |list| {
            let index = index.max(0) as usize;
            if index < list.len() {
                list.remove(index);
            }
        });
    });

    on!(on_pair_added, |app, state, _shown, text| {
        let text = text.trim().to_string();
        let lang = state.lang;
        match PAGES[current_page(&app)].list {
            List::Bindings => {
                let chord = state.view.new_chord.clone();
                if chord.is_empty() {
                    refuse(
                        &app,
                        lang.pick(("Record the keys first.", "Grave as teclas primeiro."))
                            .to_string(),
                    );
                    return;
                }
                if text.is_empty() {
                    refuse(
                        &app,
                        lang.pick(("Type the action.", "Digite a ação."))
                            .to_string(),
                    );
                    return;
                }
                if let Some((_, action)) = state
                    .store
                    .bindings()
                    .into_iter()
                    .find(|(used, _)| *used == chord)
                {
                    refuse(
                        &app,
                        format!(
                            "{} {action}",
                            lang.pick(("Already used by", "Já usado por"))
                        ),
                    );
                    return;
                }
                state.view.new_chord.clear();
                edit_list(&app, state, |list| list.push((chord, text)));
            }
            List::Strings { .. } if !text.is_empty() => {
                edit_list(&app, state, |list| list.push((text, String::new())));
            }
            _ => {}
        }
    });

    on!(on_pairs_reset, |app, state| {
        match PAGES[current_page(&app)].list {
            List::Bindings => state.store.reset(&["bindings"]),
            List::Strings { key, .. } => state.store.set_strings(key, &[]),
            _ => return,
        }
        commit(&app, state);
    });

    on!(on_key_recorded, |app,
                          state,
                          text,
                          ctrl,
                          alt,
                          shift,
                          meta| {
        let target = app.get_recording();
        let Some(result) = chord_of(&text, ctrl, alt, shift, meta) else {
            return;
        };
        app.set_recording(-1);
        let Ok(chord) = result else {
            refresh(&app, state);
            return;
        };
        let lang = state.lang;
        let bindings = state.store.bindings();
        if let Some((index, (_, action))) = bindings
            .iter()
            .enumerate()
            .find(|(_, (used, _))| *used == chord)
        {
            if index as i32 != target {
                refuse(
                    &app,
                    format!(
                        "{}: {} {action}",
                        pretty_chord(&chord),
                        lang.pick(("already used by", "já usado por"))
                    ),
                );
            }
            return;
        }
        if target == -2 {
            state.view.new_chord = chord;
            refresh(&app, state);
        } else if target >= 0 {
            edit_list(&app, state, |list| {
                if let Some(pair) = list.get_mut(target as usize) {
                    pair.0 = chord;
                }
            });
        }
    });

    on!(on_field_text, |app, state, item, field, text| {
        let lang = state.lang;
        let List::Tables { fields, .. } = PAGES[current_page(&app)].list else {
            return;
        };
        let Some(spec) = fields.get(field.max(0) as usize) else {
            return;
        };
        let Ok(value) = parse_field(spec.kind, &text) else {
            refuse(
                &app,
                format!(
                    "{}: {}",
                    lang.pick(spec.label),
                    lang.pick(("not a number", "não é um número"))
                ),
            );
            return;
        };
        edit_tables(&app, state, |tables, fields| {
            if let (Some(table), Some(spec)) = (
                tables.get_mut(item.max(0) as usize),
                fields.get(field.max(0) as usize),
            ) {
                store::set_field(table, spec.key, value.as_ref());
            }
        });
    });

    on!(on_field_choice, |app, state, item, field, choice| {
        edit_tables(&app, state, |tables, fields| {
            let (Some(table), Some(spec)) = (
                tables.get_mut(item.max(0) as usize),
                fields.get(field.max(0) as usize),
            ) else {
                return;
            };
            let value = match (spec.kind, choice) {
                (_, 0) => None,
                (FieldKind::Bool, 1) => Some(Setting::Bool(true)),
                (FieldKind::Bool, _) => Some(Setting::Bool(false)),
                (FieldKind::Choice(options), n) => options
                    .get(n as usize - 1)
                    .map(|(stored, _, _)| Setting::Text((*stored).to_string())),
                _ => return,
            };
            store::set_field(table, spec.key, value.as_ref());
        });
    });

    on!(on_item_added, |app, state| {
        let List::Tables {
            template, title, ..
        } = PAGES[current_page(&app)].list
        else {
            return;
        };
        edit_tables(&app, state, |tables, _| {
            let mut entry = store::template(template);
            // A name already taken gets a number, so the entry is valid.
            if let Some(Setting::Text(name)) = store::field(&entry, title) {
                let taken = |candidate: &str| {
                    tables.iter().any(|table| {
                        store::field(table, title) == Some(Setting::Text(candidate.to_string()))
                    })
                };
                let mut candidate = name.clone();
                let mut number = 2;
                while taken(&candidate) {
                    candidate = format!("{name}-{number}");
                    number += 1;
                }
                store::set_field(&mut entry, title, Some(&Setting::Text(candidate)));
            }
            tables.push(entry);
        });
    });

    on!(on_preset_applied, |app, state, index| {
        let index = index.max(0) as usize;
        if index >= PRESETS.len() {
            let Some(rice) = veyron_core::rice::list()
                .into_iter()
                .nth(index - PRESETS.len())
            else {
                return;
            };
            let lang = state.lang;
            let path = state.store.path().to_path_buf();
            match veyron_core::rice::apply_rice(&path, &rice)
                .map_err(|error| error.to_string())
                .and_then(|_| Store::load(&path))
            {
                Ok(store) => {
                    state.store = store;
                    let status = match lang {
                        Lang::Pt => format!(
                            "Rice “{}” aplicado. Desfazer volta o visual de antes.",
                            rice.name
                        ),
                        Lang::En => format!(
                            "Rice “{}” applied. Undo puts the earlier look back.",
                            rice.name
                        ),
                    };
                    app.set_status(status.into());
                    app.set_status_error(false);
                }
                Err(error) => {
                    app.set_status(error.into());
                    app.set_status_error(true);
                }
            }
            refresh(&app, state);
            return;
        }
        let Some(preset) = PRESETS.get(index) else {
            return;
        };
        apply_preset(&mut state.store, preset);
        commit(&app, state);
    });

    on!(on_rice_undone, |app, state| {
        let path = state.store.path().to_path_buf();
        match veyron_core::rice::undo(&path)
            .map_err(|error| error.to_string())
            .and_then(|()| Store::load(&path))
        {
            Ok(store) => {
                state.store = store;
                app.set_status(
                    state
                        .lang
                        .pick(("The earlier look is back.", "O visual de antes voltou."))
                        .into(),
                );
                app.set_status_error(false);
            }
            Err(error) => {
                app.set_status(error.into());
                app.set_status_error(true);
            }
        }
        refresh(&app, state);
    });

    on!(on_mode_picked, |app, state, index| {
        let (text, switchable) = {
            let display = state.display.borrow();
            let Some(text) = display.texts.get(index.max(0) as usize).cloned() else {
                return;
            };
            (text, display.switchable)
        };
        let previous = match state.store.get(&["output", "mode"]) {
            Some(Setting::Text(previous)) if !previous.trim().is_empty() => {
                Some(previous.trim().to_string())
            }
            _ => None,
        };
        if previous.as_deref().unwrap_or("auto") == text {
            return;
        }
        if text == "auto" {
            state.store.reset(&["output", "mode"]);
        } else {
            state.store.set(&["output", "mode"], &Setting::Text(text));
        }
        // A screen that goes dark cannot answer: without "Keep" it comes back.
        // An earlier change still waiting keeps its own way back.
        if switchable {
            let previous = state
                .revert
                .take()
                .map_or(previous, |revert| revert.previous);
            state.revert = Some(Revert {
                previous,
                left: REVERT_SECONDS,
            });
        }
        commit(&app, state);
    });

    on!(on_mode_kept, |app, state| {
        state.revert = None;
        refresh(&app, state);
    });

    on!(on_mode_reverted, |app, state| {
        if let Some(revert) = state.revert.take() {
            put_back_mode(&app, state, revert.previous);
        }
    });

    on!(on_icon_theme_picked, |app, state, index| {
        let Some((id, ..)) = state
            .icon_themes
            .get()
            .and_then(|list| list.get(index.max(0) as usize))
            .cloned()
        else {
            return;
        };
        if id.is_empty() {
            state.store.reset(&["theme", "icons"]);
        } else {
            state.store.set(&["theme", "icons"], &Setting::Text(id));
        }
        commit(&app, state);
    });

    on!(on_icon_theme_install, |app, state| {
        if !icon_themes::can_choose() {
            refuse(
                &app,
                state
                    .lang
                    .pick((
                        "Install kdialog or zenity to pick a file.",
                        "Instale o kdialog ou o zenity para escolher um arquivo.",
                    ))
                    .into(),
            );
            return;
        }
        let lang = state.lang;
        let weak = app.as_weak();
        // The chooser and the unpacking run beside the window.
        let _ = std::thread::Builder::new()
            .name("veyron-settings-icons".into())
            .spawn(move || {
                let title = lang.pick(("Icon theme archive", "Arquivo do tema de ícones"));
                let Some(archive) = icon_themes::choose_archive(title) else {
                    return;
                };
                let message = match icon_themes::install(&archive) {
                    Ok(new) if new.is_empty() => lang
                        .pick((
                            "Unpacked, but no new icon theme was found in it.",
                            "Desempacotado, mas nenhum tema de ícones novo foi encontrado.",
                        ))
                        .to_string(),
                    Ok(new) => format!(
                        "{} {}",
                        lang.pick(("Installed:", "Instalado:")),
                        new.iter()
                            .map(|theme| theme.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    Err(error) => format!("! {error}"),
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = weak.upgrade() {
                        app.invoke_icon_themes_installed(message.into());
                    }
                });
            });
    });

    on!(on_icon_themes_installed, |app, state, message| {
        state.icon_themes = std::cell::OnceCell::new();
        refresh(&app, state);
        match message.strip_prefix("! ") {
            Some(error) => refuse(&app, error.into()),
            None => {
                app.set_status(message);
                app.set_status_error(false);
            }
        }
    });

    on!(on_item_removed, |app, state, item| {
        edit_tables(&app, state, |tables, _| {
            let item = item.max(0) as usize;
            if item < tables.len() {
                tables.remove(item);
            }
        });
    });

    on!(on_item_moved, |app, state, item, delta| {
        edit_tables(&app, state, |tables, _| {
            let from = item.max(0) as usize;
            let to = from as i64 + i64::from(delta);
            if from < tables.len() && (0..tables.len() as i64).contains(&to) {
                tables.swap(from, to as usize);
            }
        });
    });

    // The Display page's countdown after a mode change.
    let countdown = slint::Timer::default();
    {
        let weak = app.as_weak();
        let shared = state.clone();
        countdown.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(1),
            move || {
                let Some(app) = weak.upgrade() else { return };
                let state = &mut *shared.borrow_mut();
                let Some(revert) = &mut state.revert else {
                    return;
                };
                revert.left = revert.left.saturating_sub(1);
                if revert.left == 0 {
                    let previous = state.revert.take().and_then(|revert| revert.previous);
                    put_back_mode(&app, state, previous);
                } else {
                    // Also picks up the mode once Veyron switched to it.
                    refresh(&app, state);
                }
            },
        );
    }

    if let (Some(path), Some(window)) = (snapshot, snapshot_window) {
        app.show()?;
        return snapshot::save(&window, &path);
    }
    app.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter()
            .map(|argument| (*argument).to_string())
            .collect()
    }

    #[test]
    fn the_page_option_picks_pages_by_id_alias_or_title() {
        let id = |page: &str| PAGES.iter().position(|p| p.id == page);
        assert_eq!(
            start_page(&args(&["veyron-settings", "--page", "menu"])),
            id("menu")
        );
        assert_eq!(
            start_page(&args(&["veyron-settings", "-p", "osd"])),
            id("volume")
        );
        assert_eq!(
            start_page(&args(&["veyron-settings", "-p", "theme"])),
            id("appearance")
        );
        assert_eq!(
            start_page(&args(&["veyron-settings", "-p", "Atalhos"])),
            id("shortcuts")
        );
        assert_eq!(
            start_page(&args(&["veyron-settings", "-p", "nonsense"])),
            None
        );
        assert_eq!(start_page(&args(&["veyron-settings"])), None);
    }

    #[test]
    fn key_presses_become_bindings() {
        let key = |k: Key| String::from(char::from(k));
        assert_eq!(
            chord_of("q", false, false, false, true),
            Some(Ok("super+q".into()))
        );
        assert_eq!(
            chord_of("B", false, false, true, true),
            Some(Ok("super+shift+b".into()))
        );
        assert_eq!(
            chord_of("!", true, false, true, false),
            Some(Ok("ctrl+shift+1".into()))
        );
        assert_eq!(
            chord_of("-", false, true, false, true),
            Some(Ok("super+alt+minus".into()))
        );
        assert_eq!(
            chord_of(&key(Key::LeftArrow), false, false, false, true),
            Some(Ok("super+left".into()))
        );
        assert_eq!(
            chord_of(&key(Key::F5), false, false, false, false),
            Some(Ok("f5".into()))
        );
        assert_eq!(chord_of(&key(Key::Meta), false, false, false, true), None);
        assert_eq!(
            chord_of(&key(Key::Escape), false, false, false, false),
            Some(Err(()))
        );
        // Every recorded chord is one the compositor understands.
        let mut store =
            Store::load(std::path::Path::new("/nonexistent/veyron.toml")).expect("defaults");
        let mut bindings = store.bindings();
        for chord in [
            "super+shift+b",
            "ctrl+shift+1",
            "super+alt+minus",
            "super+left",
            "f5",
            "super+prior",
        ] {
            bindings.push((chord.into(), "terminal".into()));
        }
        store.set_bindings(&bindings);
        store.validate().expect("valid chords");
    }

    #[test]
    fn search_ignores_case_and_accents() {
        let state = Shared {
            store: Store::load(std::path::Path::new("/nonexistent/veyron.toml")).expect("defaults"),
            view: View {
                search: "ANIMAÇÕES".into(),
                ..View::default()
            },
            lang: Lang::Pt,
            icon_themes: std::cell::OnceCell::new(),
            display: RefCell::default(),
            revert: None,
        };
        let found = rows(&state, 0);
        assert!(found.iter().any(|row| row.label == "Animações"));
        assert!(found.iter().all(|row| !row.r#where.is_empty()));
    }

    #[test]
    fn list_fields_parse_numbers_and_clear_when_empty() {
        assert_eq!(
            parse_field(FieldKind::Int, " 4 "),
            Ok(Some(Setting::Int(4)))
        );
        assert_eq!(
            parse_field(FieldKind::Float, "0,8"),
            Ok(Some(Setting::Float(0.8)))
        );
        assert_eq!(parse_field(FieldKind::Text, ""), Ok(None));
        assert!(parse_field(FieldKind::Int, "four").is_err());
    }
}

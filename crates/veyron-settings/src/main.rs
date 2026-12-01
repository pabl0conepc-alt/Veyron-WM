//! VEYRON WM settings app: edit `veyron.toml` from a window.
//!
//! The pages come from [`catalog::PAGES`]; every change is validated with the
//! compositor's own parser and saved at once (see [`store::Store`]), and the
//! app repaints in the theme the configuration now describes.

// No `forbid(unsafe_code)`: the code Slint generates allows it locally. The
// workspace lint (`deny`) still rejects unsafe code written here.

mod catalog;
mod store;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use catalog::{Kind, Special, PAGES};
use store::{Setting, Store};

/// The code Slint generates from `ui/app.slint`.
#[allow(
    missing_debug_implementations,
    clippy::unwrap_used,
    clippy::todo,
    clippy::all
)]
mod ui {
    slint::include_modules!();
}
use ui::{App, PageInfo, Pair, Row, Theme};

/// Interface language, from the locale (Portuguese or English).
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

    fn pick(self, (en, pt): (&'static str, &'static str)) -> &'static str {
        match self {
            Lang::En => en,
            Lang::Pt => pt,
        }
    }
}

fn config_path() -> PathBuf {
    std::env::args()
        .skip_while(|argument| argument != "--config" && argument != "-c")
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(veyron_core::Config::default_path)
}

/// The rows of `page` as the interface shows them.
fn rows(store: &Store, page: usize, lang: Lang) -> Vec<Row> {
    PAGES[page]
        .entries
        .iter()
        .map(|entry| {
            let value = store.get(entry.key);
            let mut row = Row {
                label: lang.pick(entry.label).into(),
                help: lang.pick(entry.help).into(),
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
                    row.choice = match options.iter().position(|(stored, _, _)| *stored == current)
                    {
                        Some(index) => index as i32,
                        // A value the list does not know (a custom colour):
                        // show it as an extra choice.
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
        })
        .collect()
}

/// The window colours: the Material You scheme the configuration describes.
fn theme(store: &Store) -> Theme {
    let palette = store
        .validate()
        .map(|config| config.theme.palette())
        .unwrap_or_else(|_| veyron_core::Config::default().theme.palette());
    let colour = |role: &str| {
        palette
            .rgba(role)
            .map(|[r, g, b, a]| Color::from_argb_f32(a, r, g, b))
            .unwrap_or_else(|| Color::from_rgb_u8(128, 128, 128))
    };
    Theme {
        background: colour("background"),
        surface: colour("surface_container"),
        surface_high: colour("surface_container_highest"),
        primary: colour("primary"),
        on_primary: colour("on_primary"),
        on_surface: colour("on_surface"),
        on_surface_variant: colour("on_surface_variant"),
        outline: colour("outline"),
    }
}

/// Apply one edit: validate and save, or put the file back and explain.
fn commit(app: &App, store: &mut Store, lang: Lang) {
    match store.save() {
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
            if let Ok(previous) = Store::load(store.path()) {
                *store = previous;
            }
            app.set_status(error.into());
            app.set_status_error(true);
        }
    }
    refresh(app, store, lang);
}

fn refresh(app: &App, store: &Store, lang: Lang) {
    let page = current_page(app);
    app.set_heading(lang.pick(PAGES[page].title).into());
    app.set_rows(ModelRc::new(VecModel::from(rows(store, page, lang))));
    let (mode, pairs, first, second) = match PAGES[page].special {
        Special::None => (0, Vec::new(), ("", ""), ("", "")),
        Special::Bindings => (
            1,
            store
                .bindings()
                .into_iter()
                .map(|(chord, action)| Pair {
                    first: chord.into(),
                    second: action.into(),
                })
                .collect(),
            ("Keys, e.g. super+shift+b", "Teclas, ex. super+shift+b"),
            ("Action, e.g. spawn firefox", "Ação, ex. spawn firefox"),
        ),
        Special::Startup => (
            2,
            store
                .startup()
                .into_iter()
                .map(|command| Pair {
                    first: command.into(),
                    second: SharedString::new(),
                })
                .collect(),
            ("Command, e.g. waybar", "Comando, ex. waybar"),
            ("", ""),
        ),
    };
    app.set_page_mode(mode);
    app.set_pairs(ModelRc::new(VecModel::from(pairs)));
    app.set_first_hint(lang.pick(first).into());
    app.set_second_hint(lang.pick(second).into());
    app.set_theme(theme(store));
}

fn current_page(app: &App) -> usize {
    (app.get_current_page().max(0) as usize).min(PAGES.len() - 1)
}

/// Read the list of the current page, let `edit` change it, write it back.
fn edit_list(
    app: &App,
    store: &mut Store,
    lang: Lang,
    edit: impl FnOnce(&mut Vec<(String, String)>),
) {
    match PAGES[current_page(app)].special {
        Special::Bindings => {
            let mut bindings = store.bindings();
            edit(&mut bindings);
            store.set_bindings(&bindings);
        }
        Special::Startup => {
            let mut commands: Vec<(String, String)> = store
                .startup()
                .into_iter()
                .map(|command| (command, String::new()))
                .collect();
            edit(&mut commands);
            let commands: Vec<String> = commands.into_iter().map(|(command, _)| command).collect();
            store.set_startup(&commands);
        }
        Special::None => return,
    }
    commit(app, store, lang);
}

fn icon(name: &str) -> &'static str {
    match name {
        "palette" => "◐",
        "grid" => "▦",
        "tune" => "⚙",
        "keyboard" => "⌨",
        "keys" => "⌘",
        "rocket" => "▶",
        "menu" => "◉",
        _ => "•",
    }
}

const HELP: &str = "\
Veyron Settings: edit the VEYRON WM configuration in a window

Usage: veyron-settings [OPTIONS]

Options:
  -c, --config <PATH>   Configuration file (default: $XDG_CONFIG_HOME/veyron/veyron.toml)
  -p, --page <ID>       Open on a page: appearance, windows, behavior, input,
                        menu, shortcuts, startup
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
        "wallpaper" | "dashboard" => "menu",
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
    let store = Rc::new(RefCell::new(Store::load(&path)?));
    let app = App::new()?;

    app.set_pages(ModelRc::new(VecModel::from(
        PAGES
            .iter()
            .map(|page| PageInfo {
                title: lang.pick(page.title).into(),
                icon: icon(page.icon).into(),
            })
            .collect::<Vec<_>>(),
    )));
    let args: Vec<String> = std::env::args().collect();
    if let Some(page) = start_page(&args) {
        app.set_current_page(page as i32);
    }
    app.set_config_path(path.display().to_string().into());
    app.set_reset_label(lang.pick(("Reset to default", "Voltar ao padrão")).into());
    app.set_add_label(lang.pick(("Add", "Adicionar")).into());
    app.set_reset_all_label(lang.pick(("Restore defaults", "Restaurar padrões")).into());
    refresh(&app, &store.borrow(), lang);

    // Every callback edits the entry at `index` of the current page.
    let entry = |app: &App, index: i32| {
        let page = (app.get_current_page().max(0) as usize).min(PAGES.len() - 1);
        PAGES[page].entries.get(index.max(0) as usize).copied()
    };

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_page_selected(move |_| {
        if let Some(app) = weak.upgrade() {
            app.set_status(SharedString::new());
            refresh(&app, &shared.borrow(), lang);
        }
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_toggled(move |index, on| {
        let Some(app) = weak.upgrade() else { return };
        let Some(entry) = entry(&app, index) else {
            return;
        };
        let mut store = shared.borrow_mut();
        store.set(entry.key, &Setting::Bool(on));
        commit(&app, &mut store, lang);
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_chosen(move |index, choice| {
        let Some(app) = weak.upgrade() else { return };
        let Some(entry) = entry(&app, index) else {
            return;
        };
        let Kind::Choice(options) = entry.kind else {
            return;
        };
        // The extra entry for an unknown value keeps that value.
        let Some((stored, _, _)) = options.get(choice.max(0) as usize) else {
            return;
        };
        let mut store = shared.borrow_mut();
        store.set(entry.key, &Setting::Text((*stored).to_string()));
        commit(&app, &mut store, lang);
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_number(move |index, value| {
        let Some(app) = weak.upgrade() else { return };
        let Some(entry) = entry(&app, index) else {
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
        let mut store = shared.borrow_mut();
        store.set(entry.key, &setting);
        commit(&app, &mut store, lang);
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_edited(move |index, text| {
        let Some(app) = weak.upgrade() else { return };
        let Some(entry) = entry(&app, index) else {
            return;
        };
        let mut store = shared.borrow_mut();
        store.set(entry.key, &Setting::Text(text.trim().to_string()));
        commit(&app, &mut store, lang);
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_reset(move |index| {
        let Some(app) = weak.upgrade() else { return };
        let Some(entry) = entry(&app, index) else {
            return;
        };
        let mut store = shared.borrow_mut();
        store.reset(entry.key);
        commit(&app, &mut store, lang);
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_pair_edited(move |index, first, second| {
        let Some(app) = weak.upgrade() else { return };
        let mut store = shared.borrow_mut();
        edit_list(&app, &mut store, lang, |list| {
            if let Some(pair) = list.get_mut(index.max(0) as usize) {
                *pair = (first.trim().to_string(), second.trim().to_string());
            }
        });
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_pair_removed(move |index| {
        let Some(app) = weak.upgrade() else { return };
        let mut store = shared.borrow_mut();
        edit_list(&app, &mut store, lang, |list| {
            let index = index.max(0) as usize;
            if index < list.len() {
                list.remove(index);
            }
        });
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_pair_added(move |first, second| {
        let Some(app) = weak.upgrade() else { return };
        if first.trim().is_empty() {
            return;
        }
        let mut store = shared.borrow_mut();
        edit_list(&app, &mut store, lang, |list| {
            list.push((first.trim().to_string(), second.trim().to_string()));
        });
    });

    let weak = app.as_weak();
    let shared = store.clone();
    app.on_pairs_reset(move || {
        let Some(app) = weak.upgrade() else { return };
        let mut store = shared.borrow_mut();
        match PAGES[current_page(&app)].special {
            Special::Bindings => store.reset(&["bindings"]),
            Special::Startup => store.set_startup(&[]),
            Special::None => return,
        }
        commit(&app, &mut store, lang);
    });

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
            start_page(&args(&["veyron-settings", "-p", "wallpaper"])),
            id("menu")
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
}

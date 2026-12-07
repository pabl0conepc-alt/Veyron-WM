//! Every setting the app shows, as data: the pages are built from this list,
//! so adding a setting is one entry here.

/// How a setting is edited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// On / off switch.
    Toggle,
    /// One value out of a fixed list: (stored value, English, Portuguese).
    Choice(&'static [(&'static str, &'static str, &'static str)]),
    /// Whole number in a range.
    Int { min: i64, max: i64, step: i64 },
    /// Decimal number in a range.
    Float { min: f64, max: f64, step: f64 },
    /// Free text (a command, a colour).
    Text,
}

/// One setting: where it lives in `veyron.toml` and how it is presented.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    /// Table and key, for example `["theme", "seed"]`.
    pub key: &'static [&'static str],
    pub kind: Kind,
    /// Label and one-line help, in English and Portuguese.
    pub label: (&'static str, &'static str),
    pub help: (&'static str, &'static str),
}

/// What a page shows besides plain setting cards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Special {
    /// Setting cards from `entries`.
    None,
    /// The key binding table (chord, action).
    Bindings,
    /// The startup command list.
    Startup,
}

/// A page of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub id: &'static str,
    pub special: Special,
    /// Material Symbols-like glyph name drawn as the page icon.
    pub icon: &'static str,
    pub title: (&'static str, &'static str),
    pub entries: &'static [Entry],
}

const MODES: &[(&str, &str, &str)] = &[("dark", "Dark", "Escuro"), ("light", "Light", "Claro")];

const SEEDS: &[(&str, &str, &str)] = &[
    ("material", "Material (violet)", "Material (violeta)"),
    ("ocean", "Ocean", "Oceano"),
    ("forest", "Forest", "Floresta"),
    ("ember", "Ember", "Brasa"),
    ("amber", "Amber", "Âmbar"),
    ("teal", "Teal", "Verde-azulado"),
    ("rose", "Rose", "Rosa"),
    ("slate", "Slate", "Ardósia"),
];

const VARIANTS: &[(&str, &str, &str)] = &[
    ("tonal-spot", "Tonal spot", "Tonal"),
    ("vibrant", "Vibrant", "Vibrante"),
    ("expressive", "Expressive", "Expressivo"),
    ("fidelity", "Fidelity", "Fiel"),
    ("content", "Content", "Conteúdo"),
    ("neutral", "Neutral", "Neutro"),
    ("monochrome", "Monochrome", "Monocromático"),
    ("rainbow", "Rainbow", "Arco-íris"),
    ("fruit-salad", "Fruit salad", "Salada de frutas"),
];

const DESIGNS: &[(&str, &str, &str)] = &[
    ("material", "Material", "Material"),
    ("glass", "Glass", "Vidro"),
    ("flat", "Flat", "Plano"),
    ("neon", "Neon", "Neon"),
    ("minimal", "Minimal", "Minimalista"),
];

const MENU_MODES: &[(&str, &str, &str)] = &[
    (
        "compact",
        "Compact (only the dot or sphere)",
        "Compacto (só a bolinha ou a esfera)",
    ),
    (
        "normal",
        "Expanded (pieces at the top)",
        "Expandido (peças no topo)",
    ),
    ("off", "Off", "Desligado"),
];

const LAYOUTS: &[(&str, &str, &str)] = &[
    (
        "tree",
        "Pointer tiling (Hyprland)",
        "Tiling pelo mouse (Hyprland)",
    ),
    ("spiral", "Fibonacci spiral", "Espiral Fibonacci"),
    ("dwindle", "Dwindle", "Dwindle"),
    ("master-stack", "Master and stack", "Mestre e pilha"),
    ("center-tile", "Centred master", "Mestre central"),
    ("grid", "Grid", "Grade"),
    ("deck", "Deck", "Baralho"),
    ("monocle", "Monocle", "Monóculo"),
    (
        "scroll",
        "Scrolling columns (niri)",
        "Colunas com rolagem (niri)",
    ),
    ("floating", "Infinite canvas", "Desktop infinito"),
    ("auto", "Automatic", "Automático"),
];

pub const PAGES: &[Page] = &[
    Page {
        special: Special::None,
        id: "appearance",
        icon: "palette",
        title: ("Appearance", "Aparência"),
        entries: &[
            Entry {
                key: &["theme", "mode"],
                kind: Kind::Choice(MODES),
                label: ("Mode", "Modo"),
                help: (
                    "Dark or light colours everywhere.",
                    "Cores escuras ou claras em tudo.",
                ),
            },
            Entry {
                key: &["theme", "seed"],
                kind: Kind::Choice(SEEDS),
                label: ("Accent colour", "Cor de destaque"),
                help: (
                    "The colour the whole Material You scheme grows from.",
                    "A cor de onde nasce todo o esquema Material You.",
                ),
            },
            Entry {
                key: &["theme", "variant"],
                kind: Kind::Choice(VARIANTS),
                label: ("Scheme style", "Estilo do esquema"),
                help: (
                    "How colourful the generated scheme is (full edition).",
                    "O quanto o esquema gerado é colorido (edição completa).",
                ),
            },
            Entry {
                key: &["theme", "design"],
                kind: Kind::Choice(DESIGNS),
                label: ("Window style", "Estilo das janelas"),
                help: (
                    "Borders, corners and shadows of windows.",
                    "Bordas, cantos e sombras das janelas.",
                ),
            },
            Entry {
                key: &["theme", "corner_radius"],
                kind: Kind::Int {
                    min: 0,
                    max: 64,
                    step: 2,
                },
                label: ("Corner radius", "Arredondamento"),
                help: (
                    "Rounded window corners, in pixels.",
                    "Cantos arredondados, em pixels.",
                ),
            },
            Entry {
                key: &["theme", "border_width"],
                kind: Kind::Int {
                    min: 0,
                    max: 32,
                    step: 1,
                },
                label: ("Border width", "Largura da borda"),
                help: ("0 hides window borders.", "0 esconde as bordas."),
            },
            Entry {
                key: &["theme", "inactive_opacity"],
                kind: Kind::Float {
                    min: 0.1,
                    max: 1.0,
                    step: 0.05,
                },
                label: ("Unfocused opacity", "Opacidade sem foco"),
                help: (
                    "Make windows without focus see-through.",
                    "Deixa as janelas sem foco transparentes.",
                ),
            },
            Entry {
                key: &["theme", "dim_inactive"],
                kind: Kind::Float {
                    min: 0.0,
                    max: 0.9,
                    step: 0.05,
                },
                label: ("Dim unfocused", "Escurecer sem foco"),
                help: (
                    "Darken windows without focus.",
                    "Escurece as janelas sem foco.",
                ),
            },
        ],
    },
    Page {
        special: Special::None,
        id: "windows",
        icon: "grid",
        title: ("Windows", "Janelas"),
        entries: &[
            Entry {
                key: &["layout", "mode"],
                kind: Kind::Choice(LAYOUTS),
                label: ("Arrangement", "Organização"),
                help: (
                    "How new workspaces arrange windows (super+alt+0..8 changes it live).",
                    "Como os workspaces novos organizam as janelas (super+alt+0..8 muda na hora).",
                ),
            },
            Entry {
                key: &["layout", "gap"],
                kind: Kind::Int {
                    min: 0,
                    max: 64,
                    step: 2,
                },
                label: ("Gap between windows", "Espaço entre janelas"),
                help: ("In pixels.", "Em pixels."),
            },
            Entry {
                key: &["layout", "outer_margin"],
                kind: Kind::Int {
                    min: 0,
                    max: 64,
                    step: 2,
                },
                label: ("Screen margin", "Margem da tela"),
                help: (
                    "Space around the screen edges.",
                    "Espaço nas bordas da tela.",
                ),
            },
            Entry {
                key: &["layout", "smart_gaps"],
                kind: Kind::Toggle,
                label: ("Smart gaps", "Espaços inteligentes"),
                help: (
                    "No gaps when a single window is on screen.",
                    "Sem espaços quando há só uma janela.",
                ),
            },
            Entry {
                key: &["layout", "master_ratio"],
                kind: Kind::Float {
                    min: 0.1,
                    max: 0.9,
                    step: 0.05,
                },
                label: ("Master size", "Tamanho do mestre"),
                help: (
                    "Share of the screen for the master window.",
                    "Parte da tela da janela mestre.",
                ),
            },
            Entry {
                key: &["motion", "enabled"],
                kind: Kind::Toggle,
                label: ("Animations", "Animações"),
                help: (
                    "Animate windows moving and opening (full edition).",
                    "Anima janelas se movendo e abrindo (edição completa).",
                ),
            },
        ],
    },
    Page {
        special: Special::None,
        id: "behavior",
        icon: "tune",
        title: ("Behaviour", "Comportamento"),
        entries: &[
            Entry {
                key: &["behavior", "super_tap"],
                kind: Kind::Text,
                label: ("Tap on super", "Toque no super"),
                help: (
                    "Action of a lone super tap; empty does nothing.",
                    "Ação de um toque só no super; vazio não faz nada.",
                ),
            },
            Entry {
                key: &["behavior", "launcher"],
                kind: Kind::Text,
                label: ("App launcher", "Lançador de apps"),
                help: (
                    "Command to run; empty picks fuzzel, wofi, rofi or bemenu.",
                    "Comando a rodar; vazio escolhe fuzzel, wofi, rofi ou bemenu.",
                ),
            },
            Entry {
                key: &["behavior", "focus_follows_mouse"],
                kind: Kind::Toggle,
                label: ("Focus follows mouse", "Foco segue o mouse"),
                help: (
                    "Focus the window under the pointer without clicking.",
                    "Foca a janela sob o ponteiro sem clicar.",
                ),
            },
            Entry {
                key: &["behavior", "cursor_hide_after"],
                kind: Kind::Int {
                    min: 0,
                    max: 3600,
                    step: 1,
                },
                label: ("Hide idle pointer", "Esconder ponteiro parado"),
                help: ("Seconds; 0 never hides it.", "Segundos; 0 nunca esconde."),
            },
            Entry {
                key: &["behavior", "notifications"],
                kind: Kind::Toggle,
                label: ("Notifications", "Notificações"),
                help: (
                    "Cards in the top-left corner when the colours, layout or canvas change.",
                    "Avisos no canto superior esquerdo quando cores, layout ou canvas mudam.",
                ),
            },
            Entry {
                key: &["behavior", "notification_timeout"],
                kind: Kind::Int {
                    min: 1,
                    max: 60,
                    step: 1,
                },
                label: ("Notification time", "Tempo das notificações"),
                help: (
                    "Seconds before a notification rises and fades away.",
                    "Segundos até a notificação subir e sumir.",
                ),
            },
            Entry {
                key: &["behavior", "touchpad_gestures"],
                kind: Kind::Toggle,
                label: ("Touchpad gestures", "Gestos do touchpad"),
                help: (
                    "Swipes switch columns and workspaces, pinch zooms.",
                    "Deslizar troca colunas e workspaces, pinça dá zoom.",
                ),
            },
            Entry {
                key: &["behavior", "remove_empty_workspaces"],
                kind: Kind::Toggle,
                label: ("Remove empty workspaces", "Remover workspaces vazios"),
                help: (
                    "Empty workspaces you walked through go away.",
                    "Workspaces vazios por onde você passou somem.",
                ),
            },
            Entry {
                key: &["behavior", "remember_geometry"],
                kind: Kind::Toggle,
                label: ("Remember window size", "Lembrar tamanho das janelas"),
                help: (
                    "Floating windows reopen where they were.",
                    "Janelas flutuantes reabrem onde estavam.",
                ),
            },
            Entry {
                key: &["behavior", "xwayland"],
                kind: Kind::Toggle,
                label: ("X11 apps (XWayland)", "Apps X11 (XWayland)"),
                help: (
                    "Run X11 apps through xwayland-satellite (full edition).",
                    "Roda apps X11 pelo xwayland-satellite (edição completa).",
                ),
            },
        ],
    },
    Page {
        special: Special::None,
        id: "input",
        icon: "keyboard",
        title: ("Keyboard and mouse", "Teclado e mouse"),
        entries: &[
            Entry {
                key: &["input", "keyboard_layout"],
                kind: Kind::Text,
                label: ("Keyboard layout", "Layout do teclado"),
                help: (
                    "For example br, us; empty follows the system.",
                    "Por exemplo br, us; vazio segue o sistema.",
                ),
            },
            Entry {
                key: &["input", "keyboard_variant"],
                kind: Kind::Text,
                label: ("Layout variant", "Variante do layout"),
                help: ("For example abnt2, intl.", "Por exemplo abnt2, intl."),
            },
            Entry {
                key: &["input", "repeat_delay"],
                kind: Kind::Int {
                    min: 100,
                    max: 2000,
                    step: 25,
                },
                label: ("Key repeat delay", "Atraso da repetição"),
                help: (
                    "Milliseconds before a held key repeats.",
                    "Milissegundos até a tecla repetir.",
                ),
            },
            Entry {
                key: &["input", "repeat_rate"],
                kind: Kind::Int {
                    min: 1,
                    max: 100,
                    step: 1,
                },
                label: ("Key repeat rate", "Velocidade da repetição"),
                help: ("Repeats per second.", "Repetições por segundo."),
            },
            Entry {
                key: &["input", "pointer_speed"],
                kind: Kind::Float {
                    min: -1.0,
                    max: 1.0,
                    step: 0.1,
                },
                label: ("Pointer speed", "Velocidade do ponteiro"),
                help: ("-1 slowest, 1 fastest.", "-1 mais lento, 1 mais rápido."),
            },
            Entry {
                key: &["input", "tap_to_click"],
                kind: Kind::Toggle,
                label: ("Tap to click", "Tocar para clicar"),
                help: ("Touchpad taps click.", "Toques no touchpad clicam."),
            },
            Entry {
                key: &["input", "natural_scroll"],
                kind: Kind::Toggle,
                label: ("Natural scrolling", "Rolagem natural"),
                help: ("Content follows the fingers.", "O conteúdo segue os dedos."),
            },
            Entry {
                key: &["input", "disable_while_typing"],
                kind: Kind::Toggle,
                label: (
                    "Disable touchpad while typing",
                    "Desligar touchpad ao digitar",
                ),
                help: ("Avoid accidental touches.", "Evita toques acidentais."),
            },
        ],
    },
    Page {
        special: Special::None,
        id: "menu",
        icon: "menu",
        title: ("Menu and wallpaper", "Menu e papel de parede"),
        entries: &[
            Entry {
                key: &["menu", "mode"],
                kind: Kind::Choice(MENU_MODES),
                label: ("Menu", "Menu"),
                help: (
                    "Compact: only the dot (lite) or the sphere (full). Expanded: the full edition hangs three pieces from the top: apps, dashboard, clock. Super+Shift+M switches.",
                    "Compacto: só a bolinha (lite) ou a esfera (completo). Expandido: o completo pendura três peças no topo: apps, painel e relógio. Super+Shift+M alterna.",
                ),
            },
            Entry {
                key: &["menu", "orb", "sway"],
                kind: Kind::Toggle,
                label: ("Sphere sways", "Esfera balançando"),
                help: (
                    "Full edition: the sphere floats gently while you are near it.",
                    "Completo: a esfera flutua de leve quando você está perto dela.",
                ),
            },
            Entry {
                key: &["menu", "orb", "radius"],
                kind: Kind::Float {
                    min: 8.0,
                    max: 40.0,
                    step: 1.0,
                },
                label: ("Sphere size", "Tamanho da esfera"),
                help: ("Radius in pixels.", "Raio em pixels."),
            },
            Entry {
                key: &["menu", "orb", "clock_card"],
                kind: Kind::Toggle,
                label: ("Dashboard: time", "Painel: hora"),
                help: (
                    "The big clock, the date and the uptime.",
                    "O relógio grande, a data e há quanto tempo está ligado.",
                ),
            },
            Entry {
                key: &["menu", "orb", "meters_card"],
                kind: Kind::Toggle,
                label: ("Dashboard: usage rings", "Painel: anéis de uso"),
                help: (
                    "Processor, memory and battery.",
                    "Processador, memória e bateria.",
                ),
            },
            Entry {
                key: &["menu", "orb", "system_card"],
                kind: Kind::Toggle,
                label: ("Dashboard: system", "Painel: sistema"),
                help: (
                    "Machine, kernel and the latest notification.",
                    "Máquina, kernel e a última notificação.",
                ),
            },
            Entry {
                key: &["menu", "float"],
                kind: Kind::Toggle,
                label: ("Floating bars", "Barras flutuando"),
                help: (
                    "The open bars drift up and down a little.",
                    "As barras abertas balançam de leve para cima e para baixo.",
                ),
            },
            Entry {
                key: &["wallpaper", "image"],
                kind: Kind::Text,
                label: ("Wallpaper", "Papel de parede"),
                help: (
                    "PNG, JPEG or WebP file; empty uses the background colour. The picker (Super+W) sets it too.",
                    "Arquivo PNG, JPEG ou WebP; vazio usa a cor de fundo. O seletor (Super+W) também define.",
                ),
            },
        ],
    },
    Page {
        special: Special::Bindings,
        id: "shortcuts",
        icon: "keys",
        title: ("Shortcuts", "Atalhos"),
        entries: &[],
    },
    Page {
        special: Special::Startup,
        id: "startup",
        icon: "rocket",
        title: ("Startup", "Inicialização"),
        entries: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Setting, Store};

    #[test]
    fn every_entry_exists_in_the_default_configuration_with_its_kind() {
        let store =
            Store::load(std::path::Path::new("/nonexistent/veyron.toml")).expect("defaults load");
        for page in PAGES {
            for entry in page.entries {
                let value = store.get(entry.key);
                let ok = match (entry.kind, &value) {
                    (Kind::Toggle, Some(Setting::Bool(_))) => true,
                    (Kind::Int { .. }, Some(Setting::Int(_))) => true,
                    (Kind::Float { .. }, Some(Setting::Float(_))) => true,
                    (Kind::Text, Some(Setting::Text(_))) => true,
                    (Kind::Choice(options), Some(Setting::Text(text))) => {
                        options.iter().any(|(stored, _, _)| stored == text)
                    }
                    _ => false,
                };
                assert!(
                    ok,
                    "{:?}: default {value:?} does not fit {:?}",
                    entry.key, entry.kind
                );
            }
        }
    }

    #[test]
    fn every_choice_and_range_value_is_accepted_by_the_compositor() {
        let path = std::path::Path::new("/nonexistent/veyron.toml");
        for page in PAGES {
            for entry in page.entries {
                let samples: Vec<Setting> = match entry.kind {
                    Kind::Choice(options) => options
                        .iter()
                        .map(|(stored, _, _)| Setting::Text((*stored).to_string()))
                        .collect(),
                    Kind::Int { min, max, .. } => vec![Setting::Int(min), Setting::Int(max)],
                    Kind::Float { min, max, .. } => vec![Setting::Float(min), Setting::Float(max)],
                    Kind::Toggle => vec![Setting::Bool(true), Setting::Bool(false)],
                    Kind::Text => continue,
                };
                for sample in samples {
                    let mut store = Store::load(path).expect("defaults load");
                    store.set(entry.key, &sample);
                    assert!(
                        store.validate().is_ok(),
                        "{:?} = {sample:?} is refused: {:?}",
                        entry.key,
                        store.validate().err()
                    );
                }
            }
        }
    }
}

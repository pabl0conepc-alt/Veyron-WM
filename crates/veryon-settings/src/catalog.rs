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

/// One setting: where it lives in `veryon.toml` and how it is presented.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    /// Table and key, for example `["theme", "seed"]`.
    pub key: &'static [&'static str],
    pub kind: Kind,
    /// Label and one-line help, in English and Portuguese.
    pub label: (&'static str, &'static str),
    pub help: (&'static str, &'static str),
}

/// A label or a line of help, in English and Portuguese.
pub type Words = (&'static str, &'static str);

/// One field of an entry in a list of tables (a window rule, a profile).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field {
    /// Path inside the entry, for example `["layout", "gap"]`.
    pub key: &'static [&'static str],
    pub kind: FieldKind,
    pub label: Words,
}

/// How a field of a list entry is edited. Every field may be left empty
/// (unset), so on/off fields have three states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    Text,
    Int,
    Float,
    Bool,
    Choice(&'static [(&'static str, &'static str, &'static str)]),
}

/// The list a page shows under its setting cards, if any.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum List {
    None,
    /// The key binding table (chord, action), with recording.
    Bindings,
    /// The theme presets.
    Presets,
    /// The installed icon themes, each with a few of its icons.
    IconThemes,
    /// The screen's modes (`[output] mode`), read from the running Veryon.
    Modes,
    /// A list of strings (commands, folders).
    Strings {
        key: &'static [&'static str],
        hint: Words,
    },
    /// A list of tables (`[[rules]]`). `template` is the TOML of a new entry
    /// (an inline table) and `title` the field that names an entry.
    Tables {
        key: &'static [&'static str],
        fields: &'static [Field],
        template: &'static str,
        title: &'static [&'static str],
        add: Words,
    },
}

/// A value a theme preset writes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Text(&'static str),
    Int(i64),
    Float(f64),
}

/// A ready-made look: several settings written at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub about: Words,
    pub values: &'static [(&'static [&'static str], Value)],
}

/// A page of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub id: &'static str,
    /// Glyph drawn as the page icon.
    pub icon: &'static str,
    pub title: Words,
    pub entries: &'static [Entry],
    pub list: List,
}

const fn toggle(key: &'static [&'static str], label: Words, help: Words) -> Entry {
    Entry {
        key,
        kind: Kind::Toggle,
        label,
        help,
    }
}

const fn text(key: &'static [&'static str], label: Words, help: Words) -> Entry {
    Entry {
        key,
        kind: Kind::Text,
        label,
        help,
    }
}

const fn choice(
    key: &'static [&'static str],
    options: &'static [(&'static str, &'static str, &'static str)],
    label: Words,
    help: Words,
) -> Entry {
    Entry {
        key,
        kind: Kind::Choice(options),
        label,
        help,
    }
}

const fn int(
    key: &'static [&'static str],
    (min, max, step): (i64, i64, i64),
    label: Words,
    help: Words,
) -> Entry {
    Entry {
        key,
        kind: Kind::Int { min, max, step },
        label,
        help,
    }
}

const fn float(
    key: &'static [&'static str],
    (min, max, step): (f64, f64, f64),
    label: Words,
    help: Words,
) -> Entry {
    Entry {
        key,
        kind: Kind::Float { min, max, step },
        label,
        help,
    }
}

const fn field(key: &'static [&'static str], kind: FieldKind, label: Words) -> Field {
    Field { key, kind, label }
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
    ("orbit", "Dynamic canvas", "Canvas dinâmico"),
    ("auto", "Automatic", "Automático"),
];

const CENTERING: &[(&str, &str, &str)] = &[
    ("never", "Never", "Nunca"),
    ("always", "Always", "Sempre"),
    ("on-overflow", "When it does not fit", "Quando não cabe"),
];

const SPHERES: &[(&str, &str, &str)] = &[
    ("siri", "Orb of light", "Orbe de luz"),
    ("liquid", "Liquid drop", "Gota líquida"),
    ("pearl", "Glass pearl", "Pérola de vidro"),
    ("flat", "Flat disc", "Disco plano"),
    ("classic", "Classic", "Clássica"),
];

const SHELL_STYLES: &[(&str, &str, &str)] = &[
    (
        "veryon",
        "Sphere and hanging pieces",
        "Esfera e peças penduradas",
    ),
    (
        "glass",
        "Glass: menu bar and dock",
        "Vidro: barra de menu e dock",
    ),
    (
        "fluent",
        "Fluent: taskbar and start menu",
        "Fluent: barra de tarefas e menu Iniciar",
    ),
];

const TASKBAR_ALIGNS: &[(&str, &str, &str)] =
    &[("center", "Centre", "Centro"), ("left", "Left", "Esquerda")];

const OSD_STYLES: &[(&str, &str, &str)] = &[
    (
        "compact",
        "Compact bar at the top",
        "Barra compacta no topo",
    ),
    ("expanded", "Classic square", "Quadrado clássico"),
];

const AUDIO: &[(&str, &str, &str)] = &[
    ("auto", "Automatic", "Automático"),
    ("pipewire", "PipeWire (wpctl)", "PipeWire (wpctl)"),
    ("pulseaudio", "PulseAudio (pactl)", "PulseAudio (pactl)"),
];

const RULE_FIELDS: &[Field] = &[
    field(&["app_id"], FieldKind::Text, ("App id", "App id")),
    field(&["title"], FieldKind::Text, ("Title", "Título")),
    field(&["floating"], FieldKind::Bool, ("Floating", "Flutuante")),
    field(&["opacity"], FieldKind::Float, ("Opacity", "Opacidade")),
    field(&["blur"], FieldKind::Bool, ("Blur", "Desfoque")),
    field(
        &["scratchpad"],
        FieldKind::Bool,
        ("Scratchpad", "Scratchpad"),
    ),
    field(&["workspace"], FieldKind::Text, ("Workspace", "Workspace")),
    field(
        &["layout"],
        FieldKind::Choice(LAYOUTS),
        ("Layout", "Layout"),
    ),
    field(&["animation"], FieldKind::Bool, ("Animation", "Animação")),
];

const PROFILE_FIELDS: &[Field] = &[
    field(&["name"], FieldKind::Text, ("Name", "Nome")),
    field(
        &["layout", "mode"],
        FieldKind::Choice(LAYOUTS),
        ("Layout", "Layout"),
    ),
    field(&["layout", "gap"], FieldKind::Int, ("Gap", "Espaço")),
    field(
        &["layout", "outer_margin"],
        FieldKind::Int,
        ("Outer margin", "Margem externa"),
    ),
    field(
        &["layout", "smart_gaps"],
        FieldKind::Bool,
        ("Smart gaps", "Espaço inteligente"),
    ),
    field(
        &["layout", "master_ratio"],
        FieldKind::Float,
        ("Master ratio", "Proporção do mestre"),
    ),
    field(
        &["motion", "enabled"],
        FieldKind::Bool,
        ("Animations", "Animações"),
    ),
    field(
        &["motion", "duration_ms"],
        FieldKind::Int,
        ("Duration (ms)", "Duração (ms)"),
    ),
];

const WORKSPACE_FIELDS: &[Field] = &[
    field(&["name"], FieldKind::Text, ("Name", "Nome")),
    field(&["x"], FieldKind::Int, ("Column (x)", "Coluna (x)")),
    field(&["y"], FieldKind::Int, ("Row (y)", "Linha (y)")),
    field(
        &["layout"],
        FieldKind::Choice(LAYOUTS),
        ("Layout", "Layout"),
    ),
];

const ORB_ITEM_FIELDS: &[Field] = &[
    field(&["label"], FieldKind::Text, ("Label", "Nome")),
    field(&["action"], FieldKind::Text, ("Action", "Ação")),
];

const WIDGET_FIELDS: &[Field] = &[
    field(&["name"], FieldKind::Text, ("Name", "Nome")),
    field(&["command"], FieldKind::Text, ("Command", "Comando")),
    field(&["every"], FieldKind::Int, ("Every (s)", "A cada (s)")),
];

const DESKTOP_KINDS: &[(&str, &str, &str)] = &[
    ("clock", "Clock", "Relógio"),
    ("analog-clock", "Clock face", "Relógio de ponteiros"),
    ("calendar", "Calendar", "Calendário"),
    ("system", "System", "Sistema"),
    ("battery", "Battery", "Bateria"),
    ("weather", "Weather", "Clima"),
    ("media", "Music", "Música"),
    ("note", "Note", "Nota"),
    ("command", "Command", "Comando"),
];

const DESKTOP_STYLES: &[(&str, &str, &str)] = &[
    ("glass", "Glass", "Vidro"),
    ("solid", "Solid", "Sólido"),
    ("none", "No card", "Sem fundo"),
];

const DESKTOP_WIDGET_FIELDS: &[Field] = &[
    field(
        &["kind"],
        FieldKind::Choice(DESKTOP_KINDS),
        ("Widget", "Widget"),
    ),
    field(
        &["x"],
        FieldKind::Int,
        ("X (negative: from the right)", "X (negativo: da direita)"),
    ),
    field(
        &["y"],
        FieldKind::Int,
        ("Y (negative: from the bottom)", "Y (negativo: de baixo)"),
    ),
    field(
        &["style"],
        FieldKind::Choice(DESKTOP_STYLES),
        ("Look", "Visual"),
    ),
    field(
        &["text"],
        FieldKind::Text,
        ("Note or command", "Nota ou comando"),
    ),
    field(&["every"], FieldKind::Int, ("Every (s)", "A cada (s)")),
];

/// Settings every preset writes, so applying one replaces the last fully.
macro_rules! look {
    ($seed:expr, $variant:expr, $mode:expr, $design:expr, $radius:expr, $border:expr,
     $shadow:expr, $shadow_opacity:expr, $inactive:expr, $sphere:expr, $osd:expr, $gap:expr,
     $shell:expr) => {
        &[
            (&["theme", "seed"], Value::Text($seed)),
            (&["theme", "variant"], Value::Text($variant)),
            (&["theme", "mode"], Value::Text($mode)),
            (&["theme", "design"], Value::Text($design)),
            (&["theme", "corner_radius"], Value::Int($radius)),
            (&["theme", "border_width"], Value::Int($border)),
            (&["theme", "shadow_size"], Value::Int($shadow)),
            (&["theme", "shadow_opacity"], Value::Float($shadow_opacity)),
            (&["theme", "inactive_opacity"], Value::Float($inactive)),
            (&["menu", "orb", "style"], Value::Text($sphere)),
            (&["osd", "style"], Value::Text($osd)),
            (&["layout", "gap"], Value::Int($gap)),
            (&["shell", "style"], Value::Text($shell)),
        ]
    };
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Fluent",
        about: (
            "A centred taskbar, a start menu and quick settings over a tinted wallpaper, with square-ish corners.",
            "Barra de tarefas centralizada, menu Iniciar e configurações rápidas sobre o papel de parede tingido, cantos discretos.",
        ),
        values: look!("#0067c0", "tonal-spot", "dark", "flat", 8, 1, 24, 0.3, 1.0, "flat", "compact", 8, "fluent"),
    },
    Preset {
        name: "Liquid Glass",
        about: (
            "Translucent glass, large soft corners, gentle shadows, the classic volume square: inspired by macOS.",
            "Vidro translúcido, cantos grandes e suaves, sombras leves, o quadrado clássico de volume: inspirado no macOS.",
        ),
        values: look!("#0a84ff", "content", "dark", "glass", 16, 1, 40, 0.35, 0.92, "pearl", "expanded", 10, "glass"),
    },
    Preset {
        name: "Breeze",
        about: (
            "KDE Plasma's blue, thin borders and small corners.",
            "O azul do KDE Plasma, bordas finas e cantos pequenos.",
        ),
        values: look!("#3daee9", "tonal-spot", "dark", "flat", 6, 1, 16, 0.3, 1.0, "flat", "compact", 6, "veryon"),
    },
    Preset {
        name: "Adwaita",
        about: (
            "GNOME's blue, round corners, no borders.",
            "O azul do GNOME, cantos redondos, sem bordas.",
        ),
        values: look!("#3584e4", "tonal-spot", "dark", "material", 12, 0, 24, 0.4, 1.0, "flat", "compact", 8, "veryon"),
    },
    Preset {
        name: "Nord",
        about: (
            "Frosty blue-grey, calm and low in contrast.",
            "Azul-acinzentado gelado, calmo e de pouco contraste.",
        ),
        values: look!("#88c0d0", "neutral", "dark", "minimal", 8, 2, 12, 0.25, 0.95, "flat", "compact", 8, "veryon"),
    },
    Preset {
        name: "Catppuccin",
        about: (
            "Soft pastel mauve, cosy and rounded.",
            "Malva pastel suave, aconchegante e arredondado.",
        ),
        values: look!("#cba6f7", "tonal-spot", "dark", "material", 12, 2, 24, 0.35, 0.95, "liquid", "compact", 10, "veryon"),
    },
    Preset {
        name: "Dracula",
        about: (
            "Vivid purple and pink on deep dark.",
            "Roxo e rosa vivos no escuro profundo.",
        ),
        values: look!("#bd93f9", "vibrant", "dark", "neon", 8, 2, 20, 0.4, 0.95, "liquid", "compact", 8, "veryon"),
    },
    Preset {
        name: "Material You",
        about: (
            "Veryon's own: violet tonal scheme, the liquid sphere.",
            "O do Veryon: esquema tonal violeta, a esfera líquida.",
        ),
        values: look!("material", "tonal-spot", "dark", "material", 12, 2, 24, 0.35, 1.0, "liquid", "compact", 8, "veryon"),
    },
];

pub const PAGES: &[Page] = &[
    Page {
        id: "themes",
        icon: "◆",
        title: ("Themes", "Temas"),
        list: List::Presets,
        entries: &[],
    },
    Page {
        id: "icons",
        icon: "▦",
        title: ("Icons", "Ícones"),
        list: List::IconThemes,
        entries: &[text(
            &["theme", "icons"],
            ("Icon theme", "Tema de ícones"),
            (
                "Folder name of the theme the dock, app grid and launcher use; empty follows KDE or GTK.",
                "Nome da pasta do tema usado no dock, na grade de apps e no lançador; vazio segue o KDE ou o GTK.",
            ),
        )],
    },
    Page {
        id: "appearance",
        icon: "◐",
        title: ("Appearance", "Aparência"),
        list: List::None,
        entries: &[
            choice(
                &["theme", "mode"],
                MODES,
                ("Mode", "Modo"),
                (
                    "Dark or light colours everywhere.",
                    "Cores escuras ou claras em tudo.",
                ),
            ),
            choice(
                &["theme", "seed"],
                SEEDS,
                ("Accent colour", "Cor de destaque"),
                (
                    "The colour the whole Material You scheme grows from.",
                    "A cor de onde nasce todo o esquema Material You.",
                ),
            ),
            choice(
                &["theme", "variant"],
                VARIANTS,
                ("Scheme style", "Estilo do esquema"),
                (
                    "How colourful the generated scheme is.",
                    "O quanto o esquema gerado é colorido.",
                ),
            ),
            float(
                &["theme", "contrast"],
                (-1.0, 1.0, 0.1),
                ("Contrast", "Contraste"),
                (
                    "Lower or raise the contrast of the scheme.",
                    "Diminui ou aumenta o contraste do esquema.",
                ),
            ),
            toggle(
                &["theme", "use_surface_background"],
                ("Scheme background", "Fundo do esquema"),
                (
                    "Paint the background with the scheme instead of the colour below.",
                    "Pinta o fundo com o esquema em vez da cor abaixo.",
                ),
            ),
            text(
                &["appearance", "background"],
                ("Background colour", "Cor de fundo"),
                (
                    "Shown where there is no wallpaper, like #101014.",
                    "Aparece onde não há papel de parede, como #101014.",
                ),
            ),
            toggle(
                &["theme", "export"],
                ("Share the colours", "Compartilhar as cores"),
                (
                    "Write the scheme for GTK, Qt, terminals and bars.",
                    "Grava o esquema para GTK, Qt, terminais e barras.",
                ),
            ),
        ],
    },
    Page {
        id: "windows",
        icon: "▢",
        title: ("Windows", "Janelas"),
        list: List::None,
        entries: &[
            choice(
                &["theme", "design"],
                DESIGNS,
                ("Window style", "Estilo das janelas"),
                (
                    "Borders, corners and shadows, all at once.",
                    "Bordas, cantos e sombras de uma vez.",
                ),
            ),
            int(
                &["theme", "corner_radius"],
                (0, 64, 2),
                ("Corner radius", "Arredondamento"),
                (
                    "Rounded corners, in pixels.",
                    "Cantos arredondados, em pixels.",
                ),
            ),
            int(
                &["theme", "border_width"],
                (0, 32, 1),
                ("Border width", "Largura da borda"),
                ("0 hides it.", "0 esconde a borda."),
            ),
            int(
                &["theme", "shadow_size"],
                (0, 96, 2),
                ("Shadow size", "Tamanho da sombra"),
                (
                    "How far the shadow spreads, in pixels.",
                    "Até onde a sombra vai, em pixels.",
                ),
            ),
            float(
                &["theme", "shadow_opacity"],
                (0.0, 1.0, 0.05),
                ("Shadow strength", "Força da sombra"),
                ("0 is no shadow at all.", "0 é sem sombra."),
            ),
            float(
                &["theme", "inactive_opacity"],
                (0.1, 1.0, 0.05),
                ("Unfocused opacity", "Opacidade sem foco"),
                (
                    "Windows without focus become see-through.",
                    "Janelas sem foco ficam transparentes.",
                ),
            ),
            float(
                &["theme", "dim_inactive"],
                (0.0, 0.9, 0.05),
                ("Dim unfocused", "Escurecer sem foco"),
                (
                    "Darken windows without focus.",
                    "Escurece as janelas sem foco.",
                ),
            ),
        ],
    },
    Page {
        id: "layout",
        icon: "▦",
        title: ("Layout", "Layout"),
        list: List::None,
        entries: &[
            choice(
                &["layout", "mode"],
                LAYOUTS,
                ("Layout", "Layout"),
                (
                    "How new windows are arranged.",
                    "Como as janelas novas se organizam.",
                ),
            ),
            int(
                &["layout", "gap"],
                (0, 64, 2),
                ("Gap", "Espaço entre janelas"),
                (
                    "Between windows, in pixels.",
                    "Entre as janelas, em pixels.",
                ),
            ),
            int(
                &["layout", "outer_margin"],
                (0, 64, 2),
                ("Outer margin", "Margem externa"),
                (
                    "Between windows and the screen edge.",
                    "Entre as janelas e a borda da tela.",
                ),
            ),
            toggle(
                &["layout", "smart_gaps"],
                ("Smart gaps", "Espaço inteligente"),
                (
                    "No gaps when a window is alone.",
                    "Sem espaço quando há uma janela só.",
                ),
            ),
            float(
                &["layout", "master_ratio"],
                (0.1, 0.9, 0.05),
                ("Master size", "Tamanho do mestre"),
                (
                    "Share of the screen of the main window.",
                    "Parte da tela da janela principal.",
                ),
            ),
            float(
                &["layout", "default_column_ratio"],
                (0.2, 1.0, 0.05),
                ("New column width", "Largura da coluna nova"),
                (
                    "Scrolling columns: share of the screen.",
                    "Colunas com rolagem: parte da tela.",
                ),
            ),
            float(
                &["layout", "min_column_ratio"],
                (0.1, 0.5, 0.05),
                ("Narrowest column", "Coluna mais estreita"),
                ("Resizing stops here.", "O redimensionamento para aqui."),
            ),
            float(
                &["layout", "max_column_ratio"],
                (0.5, 1.0, 0.05),
                ("Widest column", "Coluna mais larga"),
                ("Resizing stops here.", "O redimensionamento para aqui."),
            ),
            choice(
                &["layout", "center_focused_column"],
                CENTERING,
                ("Centre the focused column", "Centralizar a coluna em foco"),
                ("Scrolling columns only.", "Só nas colunas com rolagem."),
            ),
        ],
    },
    Page {
        id: "motion",
        icon: "≈",
        title: ("Motion", "Movimento"),
        list: List::None,
        entries: &[
            toggle(
                &["motion", "enabled"],
                ("Animations", "Animações"),
                (
                    "Windows glide instead of jumping.",
                    "Janelas deslizam em vez de pular.",
                ),
            ),
            int(
                &["motion", "duration_ms"],
                (0, 1000, 10),
                ("Duration", "Duração"),
                (
                    "Of each animation, in milliseconds.",
                    "De cada animação, em milissegundos.",
                ),
            ),
            toggle(
                &["motion", "reduce_motion"],
                ("Reduce motion", "Reduzir movimento"),
                ("Fades instead of slides.", "Esmaecer em vez de deslizar."),
            ),
            float(
                &["motion", "spring", "stiffness"],
                (50.0, 600.0, 10.0),
                ("Spring stiffness", "Rigidez da mola"),
                ("Higher is faster.", "Mais alto é mais rápido."),
            ),
            float(
                &["motion", "spring", "damping"],
                (5.0, 60.0, 1.0),
                ("Spring damping", "Amortecimento da mola"),
                ("Lower bounces more.", "Mais baixo balança mais."),
            ),
            float(
                &["motion", "spring", "mass"],
                (0.5, 3.0, 0.1),
                ("Spring mass", "Massa da mola"),
                ("Higher feels heavier.", "Mais alto parece mais pesado."),
            ),
        ],
    },
    Page {
        id: "behavior",
        icon: "⚙",
        title: ("Behaviour", "Comportamento"),
        list: List::None,
        entries: &[
            text(
                &["behavior", "super_tap"],
                ("Tap on super", "Toque no super"),
                (
                    "Action of a lone super tap; empty does nothing.",
                    "Ação de um toque só no super; vazio não faz nada.",
                ),
            ),
            text(
                &["behavior", "super_shift_tap"],
                ("Tap on super+shift", "Toque no super+shift"),
                (
                    "Action of a lone super+shift tap.",
                    "Ação de um toque só no super+shift.",
                ),
            ),
            text(
                &["behavior", "launcher"],
                ("Launcher command", "Comando do lançador"),
                (
                    "Empty uses the built-in launcher.",
                    "Vazio usa o lançador embutido.",
                ),
            ),
            toggle(
                &["behavior", "focus_follows_mouse"],
                ("Focus follows the mouse", "Foco segue o mouse"),
                (
                    "The window under the pointer gets the keyboard.",
                    "A janela sob o ponteiro recebe o teclado.",
                ),
            ),
            toggle(
                &["behavior", "smart_workspace"],
                ("Smart workspaces", "Workspaces inteligentes"),
                (
                    "Open apps on the workspace their rules name.",
                    "Abre apps no workspace das regras.",
                ),
            ),
            int(
                &["behavior", "cursor_hide_after"],
                (0, 3600, 1),
                ("Hide the pointer after", "Esconder o ponteiro após"),
                (
                    "Seconds without moving; 0 never hides.",
                    "Segundos parado; 0 nunca esconde.",
                ),
            ),
            toggle(
                &["behavior", "notifications"],
                ("Notifications", "Notificações"),
                (
                    "Show notifications from apps.",
                    "Mostra as notificações dos apps.",
                ),
            ),
            int(
                &["behavior", "notification_timeout"],
                (1, 60, 1),
                ("Notifications last", "Notificações duram"),
                ("Seconds on screen.", "Segundos na tela."),
            ),
            toggle(
                &["behavior", "touchpad_gestures"],
                ("Touchpad gestures", "Gestos do touchpad"),
                (
                    "Swipe to change workspace and more.",
                    "Deslizar para trocar de workspace e mais.",
                ),
            ),
            toggle(
                &["behavior", "remove_empty_workspaces"],
                ("Remove empty workspaces", "Remover workspaces vazios"),
                (
                    "A workspace goes when its last window closes.",
                    "O workspace some quando a última janela fecha.",
                ),
            ),
            toggle(
                &["behavior", "remember_geometry"],
                ("Remember window sizes", "Lembrar tamanho das janelas"),
                (
                    "Floating windows reopen where they were.",
                    "Janelas flutuantes reabrem onde estavam.",
                ),
            ),
            toggle(
                &["behavior", "xwayland"],
                ("X11 apps", "Apps X11"),
                (
                    "Run older X11 apps through Xwayland.",
                    "Roda apps X11 antigos pelo Xwayland.",
                ),
            ),
        ],
    },
    Page {
        id: "input",
        icon: "⌨",
        title: ("Keyboard and mouse", "Teclado e mouse"),
        list: List::None,
        entries: &[
            text(
                &["input", "keyboard_layout"],
                ("Keyboard layout", "Layout do teclado"),
                ("Like br, us or us,br.", "Como br, us ou us,br."),
            ),
            text(
                &["input", "keyboard_variant"],
                ("Layout variant", "Variante do layout"),
                ("Like abnt2 or intl.", "Como abnt2 ou intl."),
            ),
            text(
                &["input", "keyboard_model"],
                ("Keyboard model", "Modelo do teclado"),
                (
                    "Like pc105; empty for the default.",
                    "Como pc105; vazio para o padrão.",
                ),
            ),
            text(
                &["input", "keyboard_options"],
                ("Keyboard options", "Opções do teclado"),
                (
                    "XKB options, like caps:escape.",
                    "Opções do XKB, como caps:escape.",
                ),
            ),
            int(
                &["input", "repeat_delay"],
                (100, 2000, 25),
                ("Repeat delay", "Atraso da repetição"),
                (
                    "Milliseconds before a held key repeats.",
                    "Milissegundos até a tecla segura repetir.",
                ),
            ),
            int(
                &["input", "repeat_rate"],
                (1, 100, 1),
                ("Repeat rate", "Velocidade da repetição"),
                ("Repeats per second.", "Repetições por segundo."),
            ),
            float(
                &["input", "pointer_speed"],
                (-1.0, 1.0, 0.1),
                ("Pointer speed", "Velocidade do ponteiro"),
                ("From slow to fast.", "Do lento ao rápido."),
            ),
            toggle(
                &["input", "flat_acceleration"],
                ("Flat acceleration", "Aceleração plana"),
                (
                    "The pointer moves as much as the mouse.",
                    "O ponteiro anda o mesmo que o mouse.",
                ),
            ),
            toggle(
                &["input", "tap_to_click"],
                ("Tap to click", "Tocar para clicar"),
                (
                    "Touchpad taps are clicks.",
                    "Toques no touchpad são cliques.",
                ),
            ),
            toggle(
                &["input", "natural_scroll"],
                ("Natural scrolling", "Rolagem natural"),
                ("Content follows the fingers.", "O conteúdo segue os dedos."),
            ),
            toggle(
                &["input", "disable_while_typing"],
                ("Touchpad off while typing", "Touchpad parado ao digitar"),
                (
                    "Ignore the touchpad while keys are pressed.",
                    "Ignora o touchpad enquanto digita.",
                ),
            ),
        ],
    },
    Page {
        id: "menu",
        icon: "◉",
        title: ("Bars and sphere", "Barras e esfera"),
        list: List::Tables {
            key: &["menu", "orb", "items"],
            fields: ORB_ITEM_FIELDS,
            template: r#"{ label = "Terminal", action = "terminal" }"#,
            title: &["label"],
            add: ("Add a menu item", "Adicionar item ao menu"),
        },
        entries: &[
            choice(
                &["menu", "mode"],
                MENU_MODES,
                ("Top of the screen", "Topo da tela"),
                (
                    "Only the sphere, or the pieces too.",
                    "Só a esfera, ou as peças também.",
                ),
            ),
            toggle(
                &["menu", "autohide"],
                ("Hide behind windows", "Esconder atrás das janelas"),
                (
                    "Pieces leave when a window touches them; the top edge brings them back.",
                    "As peças saem quando uma janela encosta; a borda de cima traz de volta.",
                ),
            ),
            toggle(
                &["menu", "float"],
                ("Floating pieces", "Peças flutuantes"),
                (
                    "Pieces float over windows instead of taking space.",
                    "Peças flutuam sobre as janelas em vez de ocupar espaço.",
                ),
            ),
            choice(
                &["menu", "orb", "style"],
                SPHERES,
                ("Sphere look", "Visual da esfera"),
                (
                    "The ball in the top-left corner.",
                    "A bola do canto superior esquerdo.",
                ),
            ),
            float(
                &["menu", "orb", "radius"],
                (8.0, 40.0, 1.0),
                ("Sphere size", "Tamanho da esfera"),
                ("Radius at rest, in pixels.", "Raio parado, em pixels."),
            ),
            toggle(
                &["menu", "orb", "sway"],
                ("Sphere sways", "Esfera balança"),
                ("It breathes gently.", "Ela respira de leve."),
            ),
        ],
    },
    Page {
        id: "dashboard",
        icon: "▤",
        title: ("Dashboard", "Painel"),
        list: List::Tables {
            key: &["menu", "widgets"],
            fields: WIDGET_FIELDS,
            template: r#"{ name = "weather", command = "curl -s 'wttr.in?format=3'", every = 900 }"#,
            title: &["name"],
            add: ("Add a widget", "Adicionar widget"),
        },
        entries: &[
            toggle(
                &["menu", "orb", "clock_card"],
                ("Clock card", "Cartão do relógio"),
                ("The time and the date.", "A hora e a data."),
            ),
            toggle(
                &["menu", "orb", "meters_card"],
                ("Meters card", "Cartão de medidores"),
                (
                    "Processor, memory and battery rings.",
                    "Anéis de processador, memória e bateria.",
                ),
            ),
            toggle(
                &["menu", "orb", "system_card"],
                ("System card", "Cartão do sistema"),
                ("The latest notifications.", "As últimas notificações."),
            ),
            toggle(
                &["menu", "orb", "media_card"],
                ("Music card", "Cartão de música"),
                (
                    "What is playing, with its buttons.",
                    "O que está tocando, com os botões.",
                ),
            ),
            toggle(
                &["menu", "orb", "calendar_card"],
                ("Calendar card", "Cartão do calendário"),
                ("The month, today marked.", "O mês, com hoje marcado."),
            ),
            toggle(
                &["menu", "orb", "weather_card"],
                ("Weather card", "Cartão do clima"),
                (
                    "From wttr.in, every 30 minutes.",
                    "Do wttr.in, a cada 30 minutos.",
                ),
            ),
        ],
    },
    Page {
        id: "shell",
        icon: "▭",
        title: ("Desktop shell", "Shell"),
        list: List::Strings {
            key: &["shell", "dock"],
            hint: (
                "App kept in the dock, e.g. firefox",
                "App fixo no dock, ex. firefox",
            ),
        },
        entries: &[
            choice(
                &["shell", "style"],
                SHELL_STYLES,
                ("Shell", "Shell"),
                (
                    "Glass swaps the sphere for a menu bar and a dock; Fluent for a taskbar and a start menu.",
                    "Vidro troca a esfera por barra de menu e dock; Fluent por barra de tarefas e menu Iniciar.",
                ),
            ),
            choice(
                &["shell", "taskbar_align"],
                TASKBAR_ALIGNS,
                ("Taskbar icons", "Ícones da barra"),
                (
                    "Fluent: where the start button and the apps sit.",
                    "Fluent: onde ficam o botão Iniciar e os apps.",
                ),
            ),
            int(
                &["shell", "dock_size"],
                (32, 96, 4),
                ("Dock icons", "Ícones do dock"),
                ("Size in pixels.", "Tamanho em pixels."),
            ),
            toggle(
                &["shell", "magnify"],
                ("Magnify", "Ampliar"),
                (
                    "Icons grow under the pointer.",
                    "Ícones crescem sob o ponteiro.",
                ),
            ),
            toggle(
                &["shell", "dock_autohide"],
                ("Hide the dock", "Esconder o dock"),
                (
                    "It comes back at the bottom edge.",
                    "Ele volta pela borda de baixo.",
                ),
            ),
            toggle(
                &["shell", "titlebars"],
                ("Title bars", "Barras de título"),
                (
                    "Close, minimise and maximise buttons over each window.",
                    "Botões de fechar, minimizar e maximizar em cada janela.",
                ),
            ),
        ],
    },
    Page {
        id: "volume",
        icon: "♪",
        title: ("Volume", "Volume"),
        list: List::None,
        entries: &[
            choice(
                &["osd", "style"],
                OSD_STYLES,
                ("On-screen volume", "Volume na tela"),
                (
                    "What the volume keys show.",
                    "O que as teclas de volume mostram.",
                ),
            ),
            choice(
                &["osd", "backend"],
                AUDIO,
                ("Sound server", "Servidor de som"),
                (
                    "Automatic picks PipeWire, else PulseAudio.",
                    "Automático escolhe PipeWire, senão PulseAudio.",
                ),
            ),
            int(
                &["osd", "step"],
                (1, 25, 1),
                ("Step", "Passo"),
                ("Percent per key press.", "Porcento por toque na tecla."),
            ),
            int(
                &["osd", "max"],
                (100, 500, 10),
                ("Maximum", "Máximo"),
                (
                    "Above 100% the bar turns red.",
                    "Acima de 100% a barra fica vermelha.",
                ),
            ),
            float(
                &["osd", "timeout"],
                (0.3, 10.0, 0.1),
                ("Stays for", "Fica por"),
                ("Seconds on screen.", "Segundos na tela."),
            ),
        ],
    },
    Page {
        id: "wallpaper",
        icon: "▨",
        title: ("Wallpaper", "Papel de parede"),
        list: List::Strings {
            key: &["wallpaper", "folders"],
            hint: (
                "Folder, e.g. ~/Pictures/Wallpapers",
                "Pasta, ex. ~/Imagens/Wallpapers",
            ),
        },
        entries: &[
            text(
                &["wallpaper", "image"],
                ("Picture", "Imagem"),
                (
                    "The file in use; the picker in the menu changes it.",
                    "O arquivo em uso; o seletor no menu troca.",
                ),
            ),
            text(
                &["wallpaper", "video"],
                ("Video", "Vídeo"),
                (
                    "Played in a loop without sound in place of the picture (needs ffmpeg).",
                    "Toca em loop, sem som, no lugar da imagem (precisa do ffmpeg).",
                ),
            ),
            text(
                &["wallpaper", "shader"],
                ("Animated wallpaper", "Papel de parede animado"),
                (
                    "aurora, flow, waves, or the path of a GLSL shader. In the theme's colours.",
                    "aurora, flow, waves, ou o caminho de um shader GLSL. Nas cores do tema.",
                ),
            ),
            int(
                &["wallpaper", "fps"],
                (1, 60, 1),
                ("Frames per second", "Quadros por segundo"),
                (
                    "For the video and the animation. Fewer spare the processor.",
                    "Do vídeo e da animação. Menos poupa o processador.",
                ),
            ),
            toggle(
                &["wallpaper", "pause_on_battery"],
                ("Still on battery", "Parado na bateria"),
                (
                    "The video and the animation stop while unplugged.",
                    "O vídeo e a animação param fora da tomada.",
                ),
            ),
        ],
    },
    Page {
        id: "display",
        icon: "▭",
        title: ("Display", "Tela"),
        list: List::Modes,
        entries: &[],
    },
    Page {
        id: "night-light",
        icon: "☾",
        title: ("Night light", "Luz noturna"),
        list: List::None,
        entries: &[
            toggle(
                &["night_light", "enabled"],
                ("On a schedule", "No horário"),
                (
                    "Warmer colours between the times below (Veryon sessions from a TTY). The night-light toggle action also switches it by hand.",
                    "Cores mais quentes entre os horários abaixo (sessão do Veryon pelo TTY). A ação night-light toggle também liga e desliga na mão.",
                ),
            ),
            int(
                &["night_light", "temperature"],
                (1500, 6500, 100),
                ("Warmth (kelvin)", "Calor (kelvin)"),
                (
                    "Lower is warmer: 6500 is neutral, 4500 gentle, 3000 strong.",
                    "Menos é mais quente: 6500 é neutro, 4500 suave, 3000 forte.",
                ),
            ),
            text(
                &["night_light", "start"],
                ("Starts at", "Começa às"),
                ("HH:MM, local time.", "HH:MM, hora local."),
            ),
            text(
                &["night_light", "end"],
                ("Ends at", "Termina às"),
                (
                    "HH:MM; earlier than the start means the next morning.",
                    "HH:MM; antes do começo quer dizer a manhã seguinte.",
                ),
            ),
        ],
    },
    Page {
        id: "desktop",
        icon: "▦",
        title: ("Desktop widgets", "Widgets da área de trabalho"),
        list: List::Tables {
            key: &["desktop", "widgets"],
            fields: DESKTOP_WIDGET_FIELDS,
            template: r#"{ kind = "clock", x = 48, y = 64 }"#,
            title: &["kind"],
            add: ("Add a widget", "Adicionar widget"),
        },
        entries: &[],
    },
    Page {
        id: "shortcuts",
        icon: "⌘",
        title: ("Shortcuts", "Atalhos"),
        list: List::Bindings,
        entries: &[],
    },
    Page {
        id: "corners",
        icon: "◰",
        title: ("Hot corners", "Cantos ativos"),
        list: List::None,
        entries: &[
            text(
                &["hot_corners", "top_left"],
                ("Top left", "Superior esquerdo"),
                (
                    "Action when the pointer is pushed there, like overview.",
                    "Ação ao empurrar o ponteiro ali, como overview.",
                ),
            ),
            text(
                &["hot_corners", "top_right"],
                ("Top right", "Superior direito"),
                ("Empty does nothing.", "Vazio não faz nada."),
            ),
            text(
                &["hot_corners", "bottom_left"],
                ("Bottom left", "Inferior esquerdo"),
                ("Empty does nothing.", "Vazio não faz nada."),
            ),
            text(
                &["hot_corners", "bottom_right"],
                ("Bottom right", "Inferior direito"),
                ("Empty does nothing.", "Vazio não faz nada."),
            ),
        ],
    },
    Page {
        id: "workspaces",
        icon: "▣",
        title: ("Workspaces", "Workspaces"),
        list: List::Tables {
            key: &["workspaces"],
            fields: WORKSPACE_FIELDS,
            template: r#"{ name = "web" }"#,
            title: &["name"],
            add: ("Add a workspace", "Adicionar workspace"),
        },
        entries: &[],
    },
    Page {
        id: "rules",
        icon: "☰",
        title: ("Window rules", "Regras de janela"),
        list: List::Tables {
            key: &["rules"],
            fields: RULE_FIELDS,
            template: r#"{ app_id = "pavucontrol", floating = true }"#,
            title: &["app_id"],
            add: ("Add a rule", "Adicionar regra"),
        },
        entries: &[],
    },
    Page {
        id: "profiles",
        icon: "◇",
        title: ("Profiles", "Perfis"),
        list: List::Tables {
            key: &["profiles"],
            fields: PROFILE_FIELDS,
            template: r#"{ name = "focus", layout = { mode = "monocle" } }"#,
            title: &["name"],
            add: ("Add a profile", "Adicionar perfil"),
        },
        entries: &[text(
            &["default_profile"],
            ("Profile at start", "Perfil ao iniciar"),
            (
                "Name of a profile below; empty uses none.",
                "Nome de um perfil abaixo; vazio não usa nenhum.",
            ),
        )],
    },
    Page {
        id: "startup",
        icon: "▶",
        title: ("Startup", "Inicialização"),
        list: List::Strings {
            key: &["startup"],
            hint: ("Command, e.g. waybar", "Comando, ex. waybar"),
        },
        entries: &[],
    },
];

/// Every entry of every page with where it is: (page, index, entry).
pub fn all_entries() -> impl Iterator<Item = (usize, usize, &'static Entry)> {
    PAGES.iter().enumerate().flat_map(|(page, p)| {
        p.entries
            .iter()
            .enumerate()
            .map(move |(index, entry)| (page, index, entry))
    })
}

/// Keys with no default value: the entry shows empty until it is set.
pub const OPTIONAL: &[&[&str]] = &[
    &["hot_corners", "top_left"],
    &["hot_corners", "top_right"],
    &["hot_corners", "bottom_left"],
    &["hot_corners", "bottom_right"],
    &["default_profile"],
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Setting, Store};

    #[test]
    fn every_entry_exists_in_the_default_configuration_with_its_kind() {
        let store =
            Store::load(std::path::Path::new("/nonexistent/veryon.toml")).expect("defaults load");
        for page in PAGES {
            for entry in page.entries {
                let value = store.get(entry.key);
                let ok = match (entry.kind, &value) {
                    (Kind::Toggle, Some(Setting::Bool(_))) => true,
                    (Kind::Int { .. }, Some(Setting::Int(_))) => true,
                    (Kind::Float { .. }, Some(Setting::Float(_))) => true,
                    (Kind::Text, Some(Setting::Text(_))) => true,
                    (Kind::Text, None) => OPTIONAL.contains(&entry.key),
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

    /// Every setting the compositor reads has a place in the app: a new
    /// field in the configuration fails here until it gets one.
    #[test]
    fn every_setting_of_the_configuration_has_a_place() {
        fn walk(table: &toml_edit::Table, path: &mut Vec<String>, out: &mut Vec<String>) {
            for (key, item) in table.iter() {
                path.push(key.to_string());
                match item {
                    toml_edit::Item::Table(table) => walk(table, path, out),
                    _ => out.push(path.join(".")),
                }
                path.pop();
            }
        }
        let defaults: toml_edit::DocumentMut = veryon_core::Config::default()
            .to_toml_string()
            .expect("defaults serialize")
            .parse()
            .expect("defaults parse");
        let mut keys = Vec::new();
        walk(defaults.as_table(), &mut Vec::new(), &mut keys);
        let mut covered: Vec<String> = all_entries()
            .map(|(_, _, entry)| entry.key.join("."))
            .collect();
        for page in PAGES {
            match page.list {
                List::Strings { key, .. } | List::Tables { key, .. } => covered.push(key.join(".")),
                List::Bindings => covered.push("bindings".into()),
                List::Modes => covered.push("output.mode".into()),
                List::None | List::Presets | List::IconThemes => {}
            }
        }
        let missing: Vec<&String> = keys
            .iter()
            .filter(|key| !covered.contains(key) && !key.starts_with("bindings."))
            .collect();
        assert!(
            missing.is_empty(),
            "settings without a place in the app: {missing:?}"
        );
        // The lists that are empty by default (so absent above) too.
        for list in [
            "menu.orb.items",
            "menu.widgets",
            "desktop.widgets",
            "wallpaper.folders",
            "rules",
            "profiles",
            "workspaces",
            "startup",
        ] {
            assert!(covered.contains(&list.to_string()), "{list}");
        }
    }

    #[test]
    fn every_new_list_entry_is_accepted_by_the_compositor() {
        let path = std::path::Path::new("/nonexistent/veryon.toml");
        for page in PAGES {
            if let List::Tables {
                key,
                template,
                fields,
                ..
            } = page.list
            {
                let mut store = Store::load(path).expect("defaults load");
                let entry = crate::store::template(template);
                assert!(!entry.is_empty(), "{template}");
                for (name, _) in entry.iter() {
                    assert!(
                        fields.iter().any(|field| field.key[0] == name),
                        "{name} of {template} has no field"
                    );
                }
                store.set_tables(key, vec![entry]);
                assert!(
                    store.validate().is_ok(),
                    "{template}: {:?}",
                    store.validate().err()
                );
            }
        }
    }

    #[test]
    fn every_preset_is_accepted_and_names_known_settings() {
        let path = std::path::Path::new("/nonexistent/veryon.toml");
        let known: Vec<&[&str]> = all_entries().map(|(_, _, entry)| entry.key).collect();
        for preset in PRESETS {
            let mut store = Store::load(path).expect("defaults load");
            for (key, value) in preset.values {
                assert!(
                    known.contains(key),
                    "{}: {key:?} is not a setting",
                    preset.name
                );
                store.set(key, &crate::setting_of(*value));
            }
            assert!(
                store.validate().is_ok(),
                "{}: {:?}",
                preset.name,
                store.validate().err()
            );
        }
    }

    #[test]
    fn every_choice_and_range_value_is_accepted_by_the_compositor() {
        let path = std::path::Path::new("/nonexistent/veryon.toml");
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

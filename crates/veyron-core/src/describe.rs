//! What a binding's action does, in words, so the shortcuts can be found
//! by what they do ("abrir terminal") and not only by their action text.
//! The settings app and the compositor's shortcut sheet both use it.

/// A direction in words.
fn direction(word: &str, pt: bool) -> String {
    let named = match (word, pt) {
        ("left" | "l" | "h", true) => "à esquerda",
        ("right" | "r", true) => "à direita",
        ("up" | "u" | "k", true) => "acima",
        ("down" | "d" | "j", true) => "abaixo",
        ("next", true) => "seguinte",
        ("prev" | "previous", true) => "anterior",
        ("left" | "l" | "h", false) => "left",
        ("right" | "r", false) => "right",
        ("up" | "u" | "k", false) => "up",
        ("down" | "d" | "j", false) => "down",
        ("prev", false) => "previous",
        (other, _) => other,
    };
    named.to_string()
}

/// `action` in words without its direction, for one line that stands for
/// the same action in all four directions ("Focar a janela").
pub fn describe_without_direction(action: &str, pt: bool) -> String {
    let full = describe(action, pt);
    let Some(word) = action.split_whitespace().nth(1) else {
        return full;
    };
    let named = direction(word, pt);
    match full.strip_suffix(&named) {
        Some(rest) if named != word || full.ends_with(word) => rest.trim_end().to_string(),
        // `move-floating left 32`: the direction is inside; the verb alone.
        _ if full.contains(word) => {
            let verb = action.split_whitespace().next().unwrap_or_default();
            let alone = describe(verb, pt);
            if alone.is_empty() {
                full
            } else {
                alone
            }
        }
        _ => full,
    }
}

/// `action` in a short sentence, or an empty string when it is not known.
pub fn describe(action: &str, pt: bool) -> String {
    let mut words = action.split_whitespace();
    let verb = words.next().unwrap_or_default();
    let rest: Vec<&str> = words.collect();
    let arg = rest.join(" ");
    let first = rest.first().copied().unwrap_or_default();
    let say = |en: &str, pt_text: &str| if pt { pt_text } else { en }.to_string();
    let with = |en: &str, pt_text: &str| {
        let base = if pt { pt_text } else { en };
        if arg.is_empty() {
            base.to_string()
        } else {
            format!("{base} {}", direction(&arg, pt))
        }
    };
    match verb {
        "terminal" | "spawn-terminal" => say("Open a terminal", "Abrir o terminal"),
        "close" | "close-window" => say("Close the window", "Fechar a janela"),
        "focus" => with("Focus the window", "Focar a janela"),
        "move" => with("Move the window", "Mover a janela"),
        "move-floating" => with("Move the floating window", "Mover a janela flutuante"),
        "column-width" | "width" | "resize" | "height" => {
            with("Resize the window", "Redimensionar a janela")
        }
        "workspace" => match first {
            "next" | "prev" | "previous" | "left" | "right" | "up" | "down" => {
                with("Go to the workspace", "Ir para o workspace")
            }
            _ => with("Go to workspace", "Ir para o workspace"),
        },
        "move-workspace" | "send-to-workspace" | "move-to-workspace" | "movetoworkspace" => with(
            "Send the window to workspace",
            "Enviar a janela para o workspace",
        ),
        "output" | "focus-output" => with("Focus another screen", "Focar outra tela"),
        "move-output" | "move-to-output" => with(
            "Send the window to another screen",
            "Enviar a janela para outra tela",
        ),
        "workspace-output" | "move-workspace-to-output" => with(
            "Send the workspace to the screen",
            "Enviar o workspace para a tela",
        ),
        "special" => with("Show the special workspace", "Mostrar o workspace especial"),
        "profile" | "apply-profile" => with("Apply the profile", "Aplicar o perfil"),
        "layout" | "set-layout" | "layout-next" | "next-layout" => {
            with("Change the layout", "Trocar o layout")
        }
        "scratchpad" | "toggle-scratchpad" => say("Show the scratchpad", "Mostrar o scratchpad"),
        "toggle-fullscreen" | "fullscreen" => say("Fullscreen", "Tela cheia"),
        "toggle-floating" | "floating" => {
            say("Float or tile the window", "Flutuar ou encaixar a janela")
        }
        "orbit-focus" => say(
            "Bring the window up or back to the ring",
            "Trazer a janela para a frente ou de volta ao anel",
        ),
        "orbit-mode" => say("Turn the ring or stop it", "Girar ou parar o anel"),
        "center" | "center-column" => say("Centre the column", "Centralizar a coluna"),
        "center-floating" | "centerwindow" => say("Centre the window", "Centralizar a janela"),
        "snap" => with("Snap the window", "Encaixar a janela"),
        "pip" | "toggle-pip" | "picture-in-picture" => {
            say("Picture in picture", "Imagem sobre imagem")
        }
        "focus-previous" | "focus-last" | "last-window" => {
            say("Back to the last window", "Voltar à última janela")
        }
        "focus-cycle" | "cycle" | "cyclenext" => with("Switch windows", "Alternar entre janelas"),
        "group" if matches!(first, "next" | "prev" | "previous") => {
            say("Switch tab in the group", "Trocar de aba no grupo")
        }
        "group" | "toggle-group" => say("Group the windows", "Agrupar as janelas"),
        "group-next" | "group-prev" | "group-previous" => {
            say("Switch tab in the group", "Trocar de aba no grupo")
        }
        "pin" | "toggle-pin" | "sticky" => {
            say("Pin on every workspace", "Fixar em todos os workspaces")
        }
        "maximize" | "toggle-maximize" => say("Maximise", "Maximizar"),
        "minimize" | "minimise" => say("Minimise", "Minimizar"),
        "mark" | "unmark" | "focus-mark" => with("Window mark", "Marca da janela"),
        "gaps" => with("Change the gaps", "Mudar os espaços"),
        "opacity" => with("Change the opacity", "Mudar a opacidade"),
        "theme" => with("Change the theme", "Mudar o tema"),
        "infinite" | "toggle-infinite" | "canvas-mode" => {
            say("Infinite canvas", "Desktop infinito")
        }
        "canvas" | "canvas-pan" => with("Pan the canvas", "Mover o desktop infinito"),
        "zoom" => match arg.as_str() {
            "in" => say("Zoom in", "Aproximar a tela"),
            "out" => say("Zoom out", "Afastar a tela"),
            "reset" => say("Reset the zoom", "Tirar o zoom"),
            _ => with("Zoom", "Zoom"),
        },
        "launcher" | "app-launcher" | "apps" => {
            say("Open the app launcher", "Abrir o lançador de apps")
        }
        "snap-layouts" | "layouts" => say("Snap layouts", "Layouts de encaixe"),
        "task-view" | "tasks" => say("Task view", "Visão de tarefas"),
        "menu" | "toggle-menu" | "dashboard" => say("Open the dashboard", "Abrir o painel"),
        "menu-edit" | "edit-menu" => say("Edit the menu", "Editar o menu"),
        "orb-menu" | "sphere-menu" => say("Open the sphere menu", "Abrir o menu da esfera"),
        "wallpaper-picker" | "wallpapers" => {
            say("Choose a wallpaper", "Escolher o papel de parede")
        }
        "keys" | "shortcuts" | "cheatsheet" | "cheat-sheet" => {
            say("Show the shortcuts", "Mostrar os atalhos")
        }
        "desktop-edit" | "widgets" | "edit-widgets" => say(
            "Edit the desktop widgets",
            "Editar os widgets da área de trabalho",
        ),
        "clipboard" | "clipboard-history" => {
            say("Clipboard history", "Histórico da área de transferência")
        }
        "welcome" => say("Show the welcome screen", "Mostrar as boas-vindas"),
        "quiet" | "dnd" | "do-not-disturb" => match first {
            "on" => say("Do not disturb on", "Ligar o não perturbe"),
            "off" => say("Do not disturb off", "Desligar o não perturbe"),
            "" | "toggle" => say("Do not disturb", "Não perturbe"),
            _ => with("Do not disturb for", "Não perturbe por"),
        },
        "night-light" | "nightlight" => match first {
            "on" => say("Night light on", "Ligar a luz noturna"),
            "off" => say("Night light off", "Desligar a luz noturna"),
            "auto" | "schedule" => say("Night light on schedule", "Luz noturna no horário"),
            _ => say("Night light", "Luz noturna"),
        },
        "wallpaper" | "set-wallpaper" => say("Set the wallpaper", "Trocar o papel de parede"),
        "rice" => match first {
            "next" => say("Next rice", "Próximo rice"),
            "random" => say("Random rice", "Rice aleatório"),
            "undo" => say("Undo the rice", "Desfazer o rice"),
            "save" => with("Save the look as a rice", "Salvar o visual como rice"),
            _ => with("Apply a rice", "Aplicar um rice"),
        },
        "volume" => match first {
            "up" | "+" | "raise" => say("Raise the volume", "Aumentar o volume"),
            "down" | "-" | "lower" => say("Lower the volume", "Baixar o volume"),
            _ => say("Mute", "Silenciar"),
        },
        "notify" => say("Show a notification", "Mostrar uma notificação"),
        "spawn" | "exec" => {
            let program = rest
                .first()
                .map(|path| path.rsplit('/').next().unwrap_or(path))
                .unwrap_or_default();
            match program {
                "veyron-settings" => say("Open the settings", "Abrir as configurações"),
                "grim" | "slurp" | "spectacle" | "flameshot" => {
                    say("Take a screenshot", "Tirar print da tela")
                }
                "" => String::new(),
                program => format!("{} {program}", if pt { "Abrir" } else { "Open" }),
            }
        }
        "reload" | "reload-config" => say("Reload the configuration", "Recarregar a configuração"),
        "quit" | "exit" => say("Leave Veyron", "Sair do Veyron"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_read_as_sentences() {
        assert_eq!(describe("terminal", true), "Abrir o terminal");
        assert_eq!(describe("focus left", true), "Focar a janela à esquerda");
        assert_eq!(describe("workspace 3", false), "Go to workspace 3");
        assert_eq!(describe("volume up", true), "Aumentar o volume");
        assert_eq!(
            describe("spawn /usr/bin/firefox --new", true),
            "Abrir firefox"
        );
        assert_eq!(
            describe("spawn veyron-settings", false),
            "Open the settings"
        );
        assert_eq!(describe("nonsense", true), "");
        assert_eq!(
            describe_without_direction("focus left", true),
            "Focar a janela"
        );
        assert_eq!(
            describe_without_direction("move-floating left 32", true),
            "Mover a janela flutuante"
        );
        assert_eq!(describe("group next", true), "Trocar de aba no grupo");
    }

    #[test]
    fn every_default_binding_is_described() {
        let missing: Vec<String> = crate::Config::default()
            .bindings
            .iter()
            .map(|binding| (binding.chord(), binding.action.to_string()))
            .filter(|(_, action)| describe(action, true).is_empty())
            .map(|(chord, action)| format!("{chord} = {action}"))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}

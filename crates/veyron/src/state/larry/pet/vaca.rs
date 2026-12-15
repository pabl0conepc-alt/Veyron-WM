//! A vaca do cowsay em texto, pose por pose, e o balão de fala.

/// O que a vaca está fazendo neste quadro.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pose {
    /// Andando; `true` no quadro com a pata para a frente.
    Anda(bool),
    Parada,
    Pisca,
    Mastiga,
    Senta,
    Atenta,
    Brava,
    Tonta,
    /// Pendurada no mouse; o ângulo (rad) entra no desenho, não aqui.
    Pendurada(f32),
    /// Comendo o vírus, do quadro 0 ao 3.
    Come(u8),
    Arrota,
    Feliz,
}

/// As 5 linhas da vaca. `virada`: olhando para a direita.
pub fn vaca(pose: Pose, virada: bool) -> Vec<String> {
    let olhos = match pose {
        Pose::Pisca | Pose::Senta => "(--)",
        Pose::Atenta | Pose::Pendurada(_) => "(OO)",
        Pose::Brava => "(><)",
        Pose::Tonta => "(xx)",
        Pose::Feliz | Pose::Arrota => "(^^)",
        _ => "(oo)",
    };
    let boca = match pose {
        Pose::Mastiga | Pose::Brava => "(  )",
        Pose::Come(q) if q % 2 == 1 => "(  )",
        Pose::Arrota | Pose::Pendurada(_) => "(()",
        _ => "(__)",
    };
    let pernas = match pose {
        Pose::Anda(true) => "     /|     |\\",
        Pose::Senta => "     ==     ==",
        Pose::Pendurada(_) => "     \\/     \\/",
        Pose::Tonta => "     /\\     /\\",
        _ => "     ||     ||",
    };
    let chifres = match pose {
        Pose::Brava => " ^##^",
        _ => " ^__^",
    };
    let linhas = [
        chifres.to_string(),
        format!(" {olhos}\\_______"),
        format!(" {boca}\\       )\\/\\"),
        "     ||----w |".to_string(),
        pernas.to_string(),
    ];
    if !virada {
        return linhas.to_vec();
    }
    let largura = linhas.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    linhas
        .iter()
        .map(|l| {
            let mut v: Vec<char> = l.chars().collect();
            v.resize(largura, ' ');
            v.iter().rev().map(|&c| espelho(c)).collect()
        })
        .collect()
}

fn espelho(c: char) -> char {
    match c {
        '/' => '\\',
        '\\' => '/',
        '(' => ')',
        ')' => '(',
        '<' => '>',
        '>' => '<',
        outro => outro,
    }
}

/// Quebra em linhas de até `largura` letras, palavra por palavra.
fn quebrar(texto: &str, largura: usize) -> Vec<String> {
    let largura = largura.max(4);
    let mut linhas = Vec::new();
    let mut atual = String::new();
    for palavra in texto.split_whitespace() {
        let mut palavra: Vec<char> = palavra.chars().collect();
        while palavra.len() > largura {
            if !atual.is_empty() {
                linhas.push(std::mem::take(&mut atual));
            }
            linhas.push(palavra.drain(..largura).collect());
        }
        let palavra: String = palavra.into_iter().collect();
        let n = atual.chars().count();
        if n > 0 && n + 1 + palavra.chars().count() > largura {
            linhas.push(std::mem::take(&mut atual));
        }
        if !atual.is_empty() {
            atual.push(' ');
        }
        atual.push_str(&palavra);
    }
    if !atual.is_empty() || linhas.is_empty() {
        linhas.push(atual);
    }
    linhas
}

/// O balão do cowsay com as primeiras `digitados` letras de `texto`. A
/// largura é a do texto inteiro, para o balão não crescer enquanto digita.
pub fn balao(texto: &str, digitados: usize, largura_max: usize) -> Vec<String> {
    let linhas = quebrar(texto, largura_max);
    let dentro = linhas.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let n = linhas.len();
    let mut resto = digitados;
    let mut out = vec![format!(" {}", "_".repeat(dentro + 2))];
    for (i, l) in linhas.iter().enumerate() {
        let tam = l.chars().count();
        let parte: String = l.chars().take(resto.min(tam)).collect();
        resto = resto.saturating_sub(tam + 1);
        let (a, b) = match (n, i) {
            (1, _) => ('<', '>'),
            (_, 0) => ('/', '\\'),
            (_, i) if i == n - 1 => ('\\', '/'),
            _ => ('|', '|'),
        };
        let pad = dentro - parte.chars().count();
        out.push(format!("{a} {parte}{} {b}", " ".repeat(pad)));
    }
    out.push(format!(" {}", "-".repeat(dentro + 2)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaca_parada_e_a_do_cowsay() {
        assert_eq!(
            vaca(Pose::Parada, false),
            vec![
                " ^__^",
                " (oo)\\_______",
                " (__)\\       )\\/\\",
                "     ||----w |",
                "     ||     ||",
            ]
        );
    }

    #[test]
    fn vaca_virada_espelha() {
        let v = vaca(Pose::Parada, true);
        let largura = v[2].chars().count();
        assert!(v.iter().all(|l| l.chars().count() == largura));
        assert_eq!(v[1].trim(), "_______/(oo)");
    }

    #[test]
    fn poses_tem_olhos_proprios() {
        for (pose, olhos) in [
            (Pose::Pisca, "(--)"),
            (Pose::Brava, "(><)"),
            (Pose::Tonta, "(xx)"),
            (Pose::Atenta, "(OO)"),
            (Pose::Feliz, "(^^)"),
        ] {
            assert!(vaca(pose, false)[1].contains(olhos), "{pose:?}");
        }
    }

    #[test]
    fn balao_uma_linha() {
        assert_eq!(balao("muu", 3, 40), vec![" _____", "< muu >", " -----"]);
    }

    #[test]
    fn balao_digita_aos_poucos() {
        assert_eq!(balao("muu", 1, 40)[1], "< m   >");
    }

    #[test]
    fn balao_quebra() {
        let texto = "vaca ".repeat(12);
        let b = balao(texto.trim(), usize::MAX, 20);
        assert!(b.len() > 3);
        assert!(b[1].starts_with('/') && b[1].ends_with('\\'));
        assert!(b[2].starts_with('|'));
        assert!(b[b.len() - 2].starts_with('\\') && b[b.len() - 2].ends_with('/'));
        let largura = b[1].chars().count();
        assert!(b[1..b.len() - 1]
            .iter()
            .all(|l| l.chars().count() == largura));
    }
}

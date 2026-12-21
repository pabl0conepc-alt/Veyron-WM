//! O que a vaca fala. `{nome}` vira o nome do arquivo.

/// Em que situação ela fala.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fala {
    /// Levou um clique.
    Reclama,
    /// Está pendurada no mouse.
    MeSolta,
    /// Caiu com força.
    Tombo,
    /// Passeando, sem nada acontecendo.
    Toa,
    /// Vermelho ou preto: algo atacando.
    Brava,
    /// Amarelo: algo suspeito.
    Atenta,
    /// O agente bloqueou: ela comeu.
    Comeu,
}

const RECLAMA: &[&str] = &[
    "ei, isso dói",
    "para de me cutucar",
    "tô trabalhando aqui",
    "de novo? sério?",
    "minha orelha não é botão",
    "eu mordo, hein",
    "muuu. me deixa",
    "vai clicar em outra coisa",
];
const ME_SOLTA: &[&str] = &[
    "me põe no chão!",
    "socorro, altura!",
    "eu não sou pipa",
    "ai ai ai ai",
    "vou vomitar capim",
    "me solta, doido",
];
const TOMBO: &[&str] = &[
    "ui. minhas costelas",
    "quem jogou isso?",
    "tô vendo estrela",
    "chão duro, hein",
    "isso vai ter volta",
];
const TOA: &[&str] = &[
    "nenhum vírus por aqui",
    "o capim tá acabando",
    "tô de olho nos teus downloads",
    "tudo limpo. por enquanto",
    "alguém viu meu sino?",
    "muuu",
    "fiscalizando",
];
const BRAVA: &[&str] = &[
    "{nome} tá aprontando",
    "{nome}? aqui não",
    "segurei o {nome}. tô de olho",
    "quem deixou {nome} entrar?",
];
const ATENTA: &[&str] = &[
    "{nome} tá estranho",
    "hum. {nome} não me cheira bem",
    "olhando {nome} de perto",
];
const COMEU: &[&str] = &[
    "comi {nome}. tava ruim",
    "engoli {nome}. nem senti o gosto",
    "{nome} já era",
];

/// Uma fala do tipo pedido; `semente` escolhe qual.
pub fn fala(tipo: Fala, semente: u64) -> &'static str {
    let banco = match tipo {
        Fala::Reclama => RECLAMA,
        Fala::MeSolta => ME_SOLTA,
        Fala::Tombo => TOMBO,
        Fala::Toa => TOA,
        Fala::Brava => BRAVA,
        Fala::Atenta => ATENTA,
        Fala::Comeu => COMEU,
    };
    banco[(semente % banco.len() as u64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toda_fala_cabe_no_atlas() {
        for tipo in [
            Fala::Reclama,
            Fala::MeSolta,
            Fala::Tombo,
            Fala::Toa,
            Fala::Brava,
            Fala::Atenta,
            Fala::Comeu,
        ] {
            for semente in 0..20 {
                let f = fala(tipo, semente);
                assert!(!f.is_empty() && f.chars().count() <= 40, "{f}");
                assert!(f.chars().all(|c| (c as u32) < 0x100 || c == '…'), "{f}");
            }
        }
    }
}

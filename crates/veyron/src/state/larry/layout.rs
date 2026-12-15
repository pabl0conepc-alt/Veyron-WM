//! Onde cada coisa da barra fica na tela.

use super::Aba;

/// Largura da visão normal.
pub const NORMAL_L: f64 = 304.0;
/// O painel largo.
pub const PAINEL_L: f64 = 480.0;
pub const PAINEL_A: f64 = 540.0;
/// Folga mínima entre a peça e as bordas de cima e de baixo.
pub const MARGEM: f64 = 16.0;
/// A alça: a faixa que pega o mouse.
pub const ALCA_L: f64 = 14.0;
pub const ALCA_A: f64 = 78.0;

/// Um retângulo em pontos lógicos.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contem(&self, (px, py): (f64, f64)) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    #[cfg(test)]
    pub fn centro(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// O mesmo retângulo deslocado.
    pub fn mais(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// O que um clique dentro da barra aciona.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alvo {
    Fechar,
    AbrirPainel,
    Aba(Aba),
    /// Uma verificação da lista (índice em `Dados::vereditos`).
    Linha(usize),
    /// Do detalhe de volta à lista.
    Voltar,
    /// "Mostrar tudo" numa mensagem do chat (índice em `Dados::chat`).
    MostrarTudo(usize),
    Aprovar(u64, bool),
    CampoChat,
    Enviar,
    /// "ligado", "escalar" ou "prov:<nome>".
    Interruptor(String),
    CampoChave(String),
    CampoModelos(String),
    OrdemEscalada,
    Salvar,
    /// Abre ou fecha um bloco recolhível (o relatório, por exemplo).
    Expandir(String),
}

/// Que peça está aberta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tamanho {
    Normal,
    Painel,
}

/// A alça, no meio da borda direita; com a barra aberta ela fica colada à
/// esquerda da peça (`aberta` é quanto a peça saiu da borda).
pub fn alca((w, h): (i32, i32), aberta: f64) -> Rect {
    let (w, h) = (f64::from(w), f64::from(h));
    Rect::new(
        w - aberta - ALCA_L,
        (h / 2.0 - ALCA_A / 2.0).round(),
        ALCA_L,
        ALCA_A,
    )
}

/// A peça inteira já fora da borda: a visão normal tem a altura do seu
/// conteúdo; o painel, a fixa. As duas cabem na tela.
pub fn peca((w, h): (i32, i32), t: Tamanho, conteudo_h: f64) -> Rect {
    let (w, h) = (f64::from(w), f64::from(h));
    let (largura, altura) = match t {
        Tamanho::Normal => (NORMAL_L, conteudo_h.min(h - 2.0 * MARGEM)),
        Tamanho::Painel => (PAINEL_L, PAINEL_A.min((h * 0.8).floor())),
    };
    let altura = altura.max(0.0);
    Rect::new(
        w - largura,
        (h / 2.0 - altura / 2.0).round(),
        largura,
        altura,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alca_no_meio_da_borda() {
        let a = alca((1366, 768), 0.0);
        assert_eq!(
            (a.x, a.y, a.w, a.h),
            (1366.0 - 14.0, 384.0 - 39.0, 14.0, 78.0)
        );
        assert!(a.contem((1365.0, 384.0)));
        assert!(!a.contem((1351.0, 384.0)));
    }

    #[test]
    fn alca_acompanha_a_peca() {
        let a = alca((1366, 768), 304.0);
        assert_eq!(a.x, 1366.0 - 304.0 - 14.0);
    }

    #[test]
    fn pecas_coladas_a_direita() {
        let n = peca((1366, 768), Tamanho::Normal, 400.0);
        assert_eq!((n.x, n.w, n.h), (1366.0 - 304.0, 304.0, 400.0));
        assert_eq!(n.y, 384.0 - 200.0);
        let p = peca((1366, 768), Tamanho::Painel, 0.0);
        assert_eq!((p.x, p.w, p.h), (1366.0 - 480.0, 480.0, 540.0));
        // Tela baixa: no máximo 80 %.
        let p = peca((1280, 600), Tamanho::Painel, 0.0);
        assert_eq!(p.h, 480.0);
        // A visão normal também não passa da tela.
        let n = peca((1280, 600), Tamanho::Normal, 900.0);
        assert_eq!(n.h, 600.0 - 2.0 * MARGEM);
    }
}

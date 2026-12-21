//! Um campo de texto de uma linha (a caixa do chat, as chaves de API, as
//! listas de modelos). O cursor conta caracteres, não bytes.

/// Uma tecla já traduzida para o campo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tecla {
    Char(char),
    Backspace,
    Delete,
    Esquerda,
    Direita,
    Inicio,
    Fim,
    Enter,
    Esc,
    /// Texto colado (ctrl+v).
    Colar(String),
    /// ctrl+a: a próxima digitação substitui tudo.
    TudoSelecionado,
}

/// O que o campo pede de volta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saida {
    Enviar(String),
    Fechar,
}

#[derive(Debug, Clone, Default)]
pub struct Campo {
    texto: String,
    /// Em caracteres.
    cursor: usize,
    mascarado: bool,
    /// Em caracteres.
    limite: usize,
    tudo: bool,
}

impl Campo {
    pub fn novo(limite: usize, mascarado: bool) -> Campo {
        Campo {
            limite,
            mascarado,
            ..Campo::default()
        }
    }

    pub fn texto(&self) -> &str {
        &self.texto
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Tudo selecionado (ctrl+a) esperando a próxima tecla.
    pub fn tudo(&self) -> bool {
        self.tudo
    }

    /// O que desenhar: `•` por caractere quando mascarado.
    pub fn visivel(&self) -> String {
        if self.mascarado {
            "•".repeat(self.texto.chars().count())
        } else {
            self.texto.clone()
        }
    }

    /// Troca o conteúdo (um valor carregado da config), cursor no fim.
    pub fn definir(&mut self, t: &str) {
        self.texto = t.chars().take(self.limite).collect();
        self.cursor = self.texto.chars().count();
        self.tudo = false;
    }

    fn byte(&self, ch: usize) -> usize {
        self.texto
            .char_indices()
            .nth(ch)
            .map_or(self.texto.len(), |(i, _)| i)
    }

    fn inserir(&mut self, t: &str) {
        let cabe = self.limite.saturating_sub(self.texto.chars().count());
        let t: String = t.chars().take(cabe).collect();
        let i = self.byte(self.cursor);
        self.texto.insert_str(i, &t);
        self.cursor += t.chars().count();
    }

    pub fn tecla(&mut self, t: Tecla) -> Option<Saida> {
        let tudo = std::mem::take(&mut self.tudo);
        let substitui = matches!(
            t,
            Tecla::Char(_) | Tecla::Backspace | Tecla::Delete | Tecla::Colar(_)
        );
        if tudo && substitui {
            self.texto.clear();
            self.cursor = 0;
            if matches!(t, Tecla::Backspace | Tecla::Delete) {
                return None;
            }
        }
        let n = self.texto.chars().count();
        match t {
            Tecla::Char(c) if !c.is_control() => self.inserir(c.encode_utf8(&mut [0; 4])),
            Tecla::Char(_) => {}
            Tecla::Backspace if self.cursor > 0 => {
                let i = self.byte(self.cursor - 1);
                self.texto.remove(i);
                self.cursor -= 1;
            }
            Tecla::Delete if self.cursor < n => {
                let i = self.byte(self.cursor);
                self.texto.remove(i);
            }
            Tecla::Backspace | Tecla::Delete => {}
            Tecla::Esquerda => self.cursor = self.cursor.saturating_sub(1),
            Tecla::Direita => self.cursor = (self.cursor + 1).min(n),
            Tecla::Inicio => self.cursor = 0,
            Tecla::Fim => self.cursor = n,
            Tecla::Enter => {
                if self.texto.trim().is_empty() {
                    return None;
                }
                let t = std::mem::take(&mut self.texto);
                self.cursor = 0;
                return Some(Saida::Enviar(t));
            }
            Tecla::Esc => return Some(Saida::Fechar),
            Tecla::Colar(t) => {
                let limpo: String = t
                    .chars()
                    .filter(|&c| c != '\r')
                    .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
                    .filter(|c| !c.is_control())
                    .collect();
                self.inserir(&limpo);
            }
            Tecla::TudoSelecionado => self.tudo = !self.texto.is_empty(),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digitar(c: &mut Campo, t: &str) {
        for ch in t.chars() {
            c.tecla(Tecla::Char(ch));
        }
    }

    #[test]
    fn digita_e_apaga_acentos() {
        let mut c = Campo::novo(100, false);
        digitar(&mut c, "ação");
        assert_eq!(c.tecla(Tecla::Backspace), None);
        assert_eq!(c.texto(), "açã");
        assert_eq!(c.cursor(), 3);
    }

    #[test]
    fn setas_e_inicio_fim() {
        let mut c = Campo::novo(100, false);
        digitar(&mut c, "abc");
        c.tecla(Tecla::Esquerda);
        c.tecla(Tecla::Esquerda);
        c.tecla(Tecla::Char('x'));
        assert_eq!(c.texto(), "axbc");
        c.tecla(Tecla::Inicio);
        assert_eq!(c.cursor(), 0);
        c.tecla(Tecla::Esquerda);
        assert_eq!(c.cursor(), 0, "não passa do começo");
        c.tecla(Tecla::Delete);
        assert_eq!(c.texto(), "xbc");
        c.tecla(Tecla::Fim);
        assert_eq!(c.cursor(), 3);
        c.tecla(Tecla::Direita);
        assert_eq!(c.cursor(), 3, "não passa do fim");
        c.tecla(Tecla::Delete);
        assert_eq!(c.texto(), "xbc");
    }

    #[test]
    fn enter_envia_e_limpa() {
        let mut c = Campo::novo(100, false);
        digitar(&mut c, "oi");
        assert_eq!(c.tecla(Tecla::Enter), Some(Saida::Enviar("oi".into())));
        assert_eq!(c.texto(), "");
        assert_eq!(c.cursor(), 0);
    }

    #[test]
    fn enter_vazio_nao_envia() {
        let mut c = Campo::novo(100, false);
        assert_eq!(c.tecla(Tecla::Enter), None);
        digitar(&mut c, "   ");
        assert_eq!(c.tecla(Tecla::Enter), None);
    }

    #[test]
    fn esc_fecha() {
        let mut c = Campo::novo(100, false);
        assert_eq!(c.tecla(Tecla::Esc), Some(Saida::Fechar));
    }

    #[test]
    fn colar_respeita_limite() {
        let mut c = Campo::novo(10, false);
        c.tecla(Tecla::Colar("a\r\nb".repeat(10)));
        assert_eq!(c.texto().chars().count(), 10);
        assert_eq!(c.texto(), "a ba ba ba");
        digitar(&mut c, "zz");
        assert_eq!(c.texto().chars().count(), 10, "cheio não aceita mais");
    }

    #[test]
    fn mascarado_mostra_bolinhas() {
        let mut c = Campo::novo(100, true);
        digitar(&mut c, "sk-1é");
        assert_eq!(c.visivel(), "•••••");
        assert_eq!(c.texto(), "sk-1é");
        let mut d = Campo::novo(100, false);
        digitar(&mut d, "ab");
        assert_eq!(d.visivel(), "ab");
    }

    #[test]
    fn ctrl_a_substitui() {
        let mut c = Campo::novo(100, false);
        digitar(&mut c, "velho");
        c.tecla(Tecla::TudoSelecionado);
        assert!(c.tudo());
        c.tecla(Tecla::Char('n'));
        assert_eq!(c.texto(), "n");
        assert!(!c.tudo());
        c.tecla(Tecla::TudoSelecionado);
        c.tecla(Tecla::Backspace);
        assert_eq!(c.texto(), "");
        digitar(&mut c, "abc");
        c.tecla(Tecla::TudoSelecionado);
        c.tecla(Tecla::Esquerda);
        assert!(!c.tudo(), "seta desfaz a seleção");
        assert_eq!(c.texto(), "abc");
    }

    #[test]
    fn definir_poe_cursor_no_fim() {
        let mut c = Campo::novo(5, false);
        c.definir("123456789");
        assert_eq!(c.texto(), "12345");
        assert_eq!(c.cursor(), 5);
    }
}

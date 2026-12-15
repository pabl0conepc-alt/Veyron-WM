//! A barra do Larry (antivírus e chat com a IA) desenhada pelo próprio
//! Veyron, presa à borda direita. O agente (`larry agente`) continua um
//! processo à parte; a barra conversa com ele pelo socket.

// Partes ainda sem uso enquanto a barra é montada (sai na Task 7 do plano).
#![allow(dead_code)]

mod dados;

use std::time::Instant;

use smithay::backend::renderer::gles::GlesRenderer;
use veyron_core::LarryOp;

use super::ZoomElement;

/// O que a barra mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Modo {
    /// Só a alça na borda.
    #[default]
    Fechada,
    /// A visão normal (antivírus), estreita.
    Normal,
    /// O painel largo com as abas.
    Painel,
}

/// As abas do painel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aba {
    #[default]
    Processos,
    Chat,
    Config,
}

/// A barra do Larry.
#[derive(Debug, Default)]
pub struct Larry {
    modo: Modo,
    aba: Aba,
}

impl Larry {
    pub fn modo(&self) -> Modo {
        self.modo
    }

    pub fn aba(&self) -> Aba {
        self.aba
    }

    /// Uma ação vinda de um atalho ou do `veyronctl`.
    pub fn acao(&mut self, op: LarryOp, _now: Instant) {
        match op {
            LarryOp::Toggle => {
                self.modo = if self.modo == Modo::Fechada {
                    Modo::Normal
                } else {
                    Modo::Fechada
                };
            }
            LarryOp::Open => self.modo = Modo::Normal,
            LarryOp::Chat => {
                self.modo = Modo::Painel;
                self.aba = Aba::Chat;
            }
            LarryOp::Close => self.modo = Modo::Fechada,
        }
    }

    /// O que desenhar, da frente para trás.
    pub fn elements(&self, _renderer: &mut GlesRenderer, _now: Instant) -> Vec<ZoomElement> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acoes_abrem_e_fecham() {
        let mut l = Larry::default();
        let t = Instant::now();
        l.acao(LarryOp::Toggle, t);
        assert_eq!(l.modo(), Modo::Normal);
        l.acao(LarryOp::Toggle, t);
        assert_eq!(l.modo(), Modo::Fechada);
        l.acao(LarryOp::Chat, t);
        assert_eq!(l.modo(), Modo::Painel);
        assert_eq!(l.aba(), Aba::Chat);
        l.acao(LarryOp::Close, t);
        assert_eq!(l.modo(), Modo::Fechada);
    }
}

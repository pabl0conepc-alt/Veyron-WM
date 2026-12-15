//! A barra do Larry (antivírus e chat com a IA) desenhada pelo próprio
//! Veyron, presa à borda direita. O agente (`larry agente`) continua um
//! processo à parte; a barra conversa com ele pelo socket.

// Partes ainda sem uso enquanto a barra é montada (sai na Task 7 do plano).
#![allow(dead_code)]

mod agente;
mod campo;
mod dados;

use std::time::Instant;

use calloop::LoopHandle;
use smithay::backend::renderer::gles::GlesRenderer;
use veyron_core::LarryOp;

use super::{Veyron, ZoomElement};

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
    dados: dados::Dados,
    /// A conversa com o agente (sem ela nos testes de lógica).
    agente: Option<agente::Agente>,
}

impl Larry {
    /// Liga a barra ao loop: o que vem do agente chega por um canal.
    pub fn ligar(handle: &LoopHandle<'static, Veyron>) -> Larry {
        let (tx, rx) = calloop::channel::channel::<agente::DoAgente>();
        let ligado = handle.insert_source(rx, |evento, _, state: &mut Veyron| {
            if let calloop::channel::Event::Msg(m) = evento {
                state.larry.do_agente(m, Instant::now());
                state.needs_redraw = true;
            }
        });
        if let Err(e) = ligado {
            tracing::warn!(error = %e, "the Larry sidebar could not listen to the agent");
            return Larry::default();
        }
        Larry {
            agente: agente::Agente::iniciar(tx),
            ..Larry::default()
        }
    }

    /// Algo chegou do agente.
    pub fn do_agente(&mut self, m: agente::DoAgente, _now: Instant) {
        match m {
            agente::DoAgente::Foto(v) => self.dados = dados::Dados::de_foto(&v),
            agente::DoAgente::Evento(v) => {
                self.dados.evento(&v);
            }
            agente::DoAgente::Caiu => self.dados.conectado = false,
            agente::DoAgente::Resposta { .. } => {}
        }
    }

    pub fn dados(&self) -> &dados::Dados {
        &self.dados
    }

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
    fn foto_e_queda_do_agente() {
        let mut l = Larry::default();
        let t = Instant::now();
        assert!(!l.dados().conectado);
        l.do_agente(
            agente::DoAgente::Foto(serde_json::json!({"tipo": "estado"})),
            t,
        );
        assert!(l.dados().conectado);
        let chat = serde_json::json!({"tipo": "chat", "quem": "larry", "texto": "oi"});
        l.do_agente(agente::DoAgente::Evento(chat), t);
        assert_eq!(l.dados().chat.len(), 1);
        l.do_agente(agente::DoAgente::Caiu, t);
        assert!(!l.dados().conectado);
        assert_eq!(
            l.dados().chat.len(),
            1,
            "a conversa fica até a próxima foto"
        );
    }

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

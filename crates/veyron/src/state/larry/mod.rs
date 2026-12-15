//! A barra do Larry (antivírus e chat com a IA) desenhada pelo próprio
//! Veyron, presa à borda direita. O agente (`larry agente`) continua um
//! processo à parte; a barra conversa com ele pelo socket.

// Partes ainda sem uso enquanto a barra é montada (sai na Task 7 do plano).
#![allow(dead_code)]

mod agente;
mod ajustes;
mod campo;
mod dados;
mod layout;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use calloop::LoopHandle;
use serde_json::{json, Value};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Logical, Point};
use veyron_core::motion::{Spring, SpringConfig};
use veyron_core::LarryOp;

use ajustes::Ajustes;
use campo::{Campo, Saida, Tecla};
use layout::{Alvo, Rect, Tamanho};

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

/// O mouse parado na alça por isto abre a visão normal.
const HOVER: Duration = Duration::from_millis(500);
/// Aberta pelo hover, o mouse fora por isto fecha.
const SAIR: Duration = Duration::from_millis(350);
/// Um quadro, para acordar enquanto algo se mexe.
const QUADRO: Duration = Duration::from_millis(16);
/// Depois de uma pausa, a animação anda no máximo isto de uma vez.
const PASSO_MAX: f64 = 0.5;

/// Abrir é rápido, com um tiquinho de passada (as molas do shell)...
const ABRIR: SpringConfig = SpringConfig {
    stiffness: 300.0,
    damping: 25.0,
    mass: 1.0,
};
/// ...e fechar é mais rápido ainda, sem passada.
const FECHAR: SpringConfig = SpringConfig {
    stiffness: 460.0,
    damping: 43.0,
    mass: 1.0,
};

/// Por onde a barra fala com o agente (o [`agente::Agente`] de verdade, ou
/// um gravador nos testes).
pub trait Canal {
    /// Pedido sem resposta.
    fn mandar(&self, v: Value);
    /// Pedido com resposta; ela chega em [`Larry::do_agente`] com este número.
    fn pedir(&self, v: Value) -> u64;
}

impl Canal for agente::Agente {
    fn mandar(&self, v: Value) {
        agente::Agente::mandar(self, v);
    }
    fn pedir(&self, v: Value) -> u64 {
        agente::Agente::pedir(self, v)
    }
}

/// O que um clique fez.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toque {
    /// Não era com a barra: segue para quem está embaixo.
    Fora,
    /// Foi na barra ou na alça.
    Dentro,
    /// Fechou a barra presa: o clique não vai para a janela embaixo.
    FechouPorFora,
}

/// Que campo recebe as teclas.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Foco {
    Chat,
    Chave(String),
    Modelos(String),
}

/// A barra do Larry.
pub struct Larry {
    modo: Modo,
    /// A peça que está saindo ou entrando (fica a mesma enquanto fecha).
    tamanho: Tamanho,
    aba: Aba,
    /// Aberta por clique, atalho ou ação: só fecha quando pedem.
    por_clique: bool,
    dados: dados::Dados,
    canal: Option<Box<dyn Canal>>,
    saida: (i32, i32),
    /// Desde quando o mouse está parado na alça (fechada).
    hover_desde: Option<Instant>,
    /// O hover pode abrir: depois de fechar, só quando o mouse sair da alça.
    armado: bool,
    /// Desde quando o mouse está fora (aberta pelo hover).
    fora_desde: Option<Instant>,
    /// Um clique foi da barra: o soltar também é.
    segurando: bool,
    /// Quanto a peça saiu da borda: 0 escondida, 1 toda para fora.
    abertura: Spring,
    ultimo_tick: Option<Instant>,
    /// A altura do conteúdo da visão normal (vem do desenho).
    altura_normal: f64,
    /// A verificação aberta na aba Processos.
    detalhe: Option<usize>,
    /// Blocos recolhíveis abertos.
    abertos: HashSet<String>,
    /// Mensagens longas do chat mostradas inteiras.
    inteiras: HashSet<usize>,
    rolagem: f64,
    campo_chat: Campo,
    foco: Option<Foco>,
    ajustes: Option<Ajustes>,
    aviso_config: Option<String>,
    pedido_config: Option<u64>,
    pedido_salvar: Option<u64>,
    /// O que cada pedaço da vista aciona, em coordenadas da peça.
    alvos: Vec<(Rect, Alvo)>,
}

impl Default for Larry {
    fn default() -> Larry {
        Larry {
            modo: Modo::Fechada,
            tamanho: Tamanho::Normal,
            aba: Aba::Processos,
            por_clique: false,
            dados: dados::Dados::default(),
            canal: None,
            saida: (0, 0),
            hover_desde: None,
            armado: true,
            fora_desde: None,
            segurando: false,
            abertura: Spring::new(0.0),
            ultimo_tick: None,
            altura_normal: 440.0,
            detalhe: None,
            abertos: HashSet::new(),
            inteiras: HashSet::new(),
            rolagem: 0.0,
            campo_chat: Campo::novo(4000, false),
            foco: None,
            ajustes: None,
            aviso_config: None,
            pedido_config: None,
            pedido_salvar: None,
            alvos: Vec::new(),
        }
    }
}

impl std::fmt::Debug for Larry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Larry")
            .field("modo", &self.modo)
            .field("aba", &self.aba)
            .field("por_clique", &self.por_clique)
            .field("conectado", &self.dados.conectado)
            .finish_non_exhaustive()
    }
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
        match agente::Agente::iniciar(tx) {
            Some(a) => Larry::com_canal(Box::new(a)),
            None => Larry::default(),
        }
    }

    pub fn com_canal(canal: Box<dyn Canal>) -> Larry {
        Larry {
            canal: Some(canal),
            ..Larry::default()
        }
    }

    fn mandar(&self, v: Value) {
        if let Some(c) = &self.canal {
            c.mandar(v);
        }
    }

    fn pedir(&self, v: Value) -> Option<u64> {
        self.canal.as_ref().map(|c| c.pedir(v))
    }

    /// Algo chegou do agente.
    pub fn do_agente(&mut self, m: agente::DoAgente, _now: Instant) {
        match m {
            agente::DoAgente::Foto(v) => self.dados = dados::Dados::de_foto(&v),
            agente::DoAgente::Evento(v) => {
                self.dados.evento(&v);
            }
            agente::DoAgente::Caiu => self.dados.conectado = false,
            agente::DoAgente::Resposta { id, v } => self.resposta(id, v),
        }
    }

    fn resposta(&mut self, id: u64, v: Option<Value>) {
        if Some(id) == self.pedido_config {
            self.pedido_config = None;
            match v.as_ref().map(|v| &v["config"]).filter(|c| c.is_object()) {
                Some(c) => {
                    self.ajustes = Some(Ajustes::de(c));
                    self.aviso_config = None;
                }
                None => self.aviso_config = Some("Não carregou: agente parado".into()),
            }
        } else if Some(id) == self.pedido_salvar {
            self.pedido_salvar = None;
            self.aviso_config = Some(match v {
                None => "Não salvou: agente parado".into(),
                Some(v) if v["tipo"] == "erro" => {
                    format!("Não salvou: {}", v["msg"].as_str().unwrap_or("erro"))
                }
                Some(v) => {
                    if v["config"].is_object() {
                        self.ajustes = Some(Ajustes::de(&v["config"]));
                    }
                    "Salvo".into()
                }
            });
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

    pub fn detalhe(&self) -> Option<usize> {
        self.detalhe
    }

    pub fn aviso_config(&self) -> Option<&str> {
        self.aviso_config.as_deref()
    }

    fn aberta(&self) -> bool {
        self.modo != Modo::Fechada
    }

    pub fn set_output(&mut self, w: i32, h: i32) {
        self.saida = (w, h);
    }

    /// A peça como está agora (pode estar saindo ou entrando da borda).
    pub fn peca_rect(&self) -> Rect {
        let cheia = layout::peca(self.saida, self.tamanho, self.altura_normal);
        let fora = cheia.w * self.abertura.position().max(0.0);
        Rect::new(f64::from(self.saida.0) - fora, cheia.y, cheia.w, cheia.h)
    }

    pub fn alca_rect(&self) -> Rect {
        let p = self.peca_rect();
        layout::alca(self.saida, f64::from(self.saida.0) - p.x)
    }

    /// Algo da barra aparece além da alça.
    fn visivel(&self) -> bool {
        self.aberta() || self.abertura.position() > 0.002
    }

    fn abrir(&mut self, tamanho: Tamanho, por_clique: bool, now: Instant) {
        if !self.aberta() {
            self.detalhe = None;
            self.rolagem = 0.0;
        }
        self.modo = match tamanho {
            Tamanho::Normal => Modo::Normal,
            Tamanho::Painel => Modo::Painel,
        };
        if self.tamanho != tamanho {
            self.rolagem = 0.0;
        }
        self.tamanho = tamanho;
        self.por_clique = por_clique;
        self.hover_desde = None;
        self.fora_desde = None;
        if tamanho == Tamanho::Normal {
            self.foco = None;
        }
        self.ultimo_tick.get_or_insert(now);
    }

    fn fechar(&mut self, now: Instant) {
        self.modo = Modo::Fechada;
        self.por_clique = false;
        self.foco = None;
        self.hover_desde = None;
        self.fora_desde = None;
        self.armado = false;
        self.ultimo_tick.get_or_insert(now);
    }

    fn ir_aba(&mut self, aba: Aba) {
        self.aba = aba;
        self.rolagem = 0.0;
        self.foco = (aba == Aba::Chat).then_some(Foco::Chat);
        if aba == Aba::Config && self.ajustes.is_none() && self.pedido_config.is_none() {
            self.pedido_config = self.pedir(json!({"tipo": "config"}));
            self.aviso_config = Some(if self.pedido_config.is_some() {
                "Carregando…".into()
            } else {
                "Não carregou: agente parado".into()
            });
        }
    }

    /// Uma ação vinda de um atalho ou do `veyronctl`.
    pub fn acao(&mut self, op: LarryOp, now: Instant) {
        match op {
            LarryOp::Toggle if self.aberta() => self.fechar(now),
            LarryOp::Toggle | LarryOp::Open => self.abrir(Tamanho::Normal, true, now),
            LarryOp::Chat => {
                self.abrir(Tamanho::Painel, true, now);
                self.ir_aba(Aba::Chat);
            }
            LarryOp::Close => self.fechar(now),
        }
    }

    /// Um clique num pedaço da vista.
    pub fn acionar(&mut self, alvo: Alvo, now: Instant) {
        match alvo {
            Alvo::Fechar => self.fechar(now),
            Alvo::AbrirPainel => {
                self.abrir(Tamanho::Painel, true, now);
                self.detalhe = None;
                self.ir_aba(Aba::Processos);
            }
            Alvo::Aba(a) => self.ir_aba(a),
            Alvo::Linha(i) => {
                self.abrir(Tamanho::Painel, true, now);
                self.ir_aba(Aba::Processos);
                self.detalhe = Some(i);
            }
            Alvo::Voltar => {
                self.detalhe = None;
                self.rolagem = 0.0;
            }
            Alvo::MostrarTudo(i) => {
                self.inteiras.insert(i);
            }
            Alvo::Expandir(k) => {
                if !self.abertos.remove(&k) {
                    self.abertos.insert(k);
                }
            }
            Alvo::Aprovar(id, sim) => self.mandar(json!({"tipo": "aprovar", "id": id, "sim": sim})),
            Alvo::CampoChat => self.foco = Some(Foco::Chat),
            Alvo::Enviar => {
                if let Some(Saida::Enviar(t)) = self.campo_chat.tecla(Tecla::Enter) {
                    self.mandar(json!({"tipo": "chat", "texto": t}));
                }
            }
            Alvo::Interruptor(k) => {
                if let Some(a) = &mut self.ajustes {
                    a.alternar(&k);
                }
            }
            Alvo::CampoChave(n) => self.foco = Some(Foco::Chave(n)),
            Alvo::CampoModelos(n) => self.foco = Some(Foco::Modelos(n)),
            Alvo::OrdemEscalada => {
                if let Some(a) = &mut self.ajustes {
                    a.inverter_escalada();
                }
            }
            Alvo::Salvar => self.salvar(),
        }
    }

    fn salvar(&mut self) {
        let Some(a) = &self.ajustes else { return };
        let pedido = json!({"tipo": "config_gravar", "config": a.para_json()});
        self.pedido_salvar = self.pedir(pedido);
        self.aviso_config = Some(if self.pedido_salvar.is_some() {
            "Salvando…".into()
        } else {
            "Não salvou: agente parado".into()
        });
    }

    /// O mouse andou. `true` se está na barra ou na alça.
    pub fn pointer_moved(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        let ponto = (p.x, p.y);
        let na_alca = self.alca_rect().contem(ponto);
        if !self.aberta() {
            if na_alca {
                if self.armado && self.hover_desde.is_none() {
                    self.hover_desde = Some(now);
                }
            } else {
                self.hover_desde = None;
                self.armado = true;
            }
            return na_alca || (self.visivel() && self.peca_rect().contem(ponto));
        }
        let dentro = na_alca || self.peca_rect().contem(ponto);
        if dentro {
            self.fora_desde = None;
        } else if self.fora_desde.is_none() {
            self.fora_desde = Some(now);
        }
        dentro
    }

    /// Um clique (botão apertado).
    pub fn press(&mut self, p: Point<f64, Logical>, now: Instant) -> Toque {
        let ponto = (p.x, p.y);
        let na_alca = self.alca_rect().contem(ponto);
        if !self.aberta() {
            if na_alca {
                self.abrir(Tamanho::Normal, true, now);
                self.segurando = true;
                return Toque::Dentro;
            }
            return Toque::Fora;
        }
        if na_alca {
            if self.por_clique {
                self.fechar(now);
            } else {
                self.por_clique = true;
            }
            self.segurando = true;
            return Toque::Dentro;
        }
        let peca = self.peca_rect();
        if peca.contem(ponto) {
            self.por_clique = true;
            self.segurando = true;
            let local = (ponto.0 - peca.x, ponto.1 - peca.y);
            let alvo = self
                .alvos
                .iter()
                .find(|(r, _)| r.contem(local))
                .map(|(_, a)| a.clone());
            if let Some(a) = alvo {
                self.acionar(a, now);
            }
            return Toque::Dentro;
        }
        let presa = self.por_clique;
        self.fechar(now);
        if presa {
            self.segurando = true;
            Toque::FechouPorFora
        } else {
            Toque::Fora
        }
    }

    /// O botão solto: `true` se o clique tinha sido da barra.
    pub fn release(&mut self, _p: Point<f64, Logical>, _now: Instant) -> bool {
        std::mem::take(&mut self.segurando)
    }

    /// A roda do mouse em cima da barra aberta.
    pub fn scroll(&mut self, p: Point<f64, Logical>, dy: f64) -> bool {
        if !self.aberta() || !self.peca_rect().contem((p.x, p.y)) {
            return false;
        }
        self.rolagem = (self.rolagem + dy).max(0.0);
        true
    }

    /// As teclas vão para a barra (aberta por clique e com um campo).
    pub fn quer_teclado(&self) -> bool {
        self.aberta() && self.por_clique && self.foco.is_some()
    }

    /// Esc: fecha, se aberta.
    pub fn esc(&mut self, now: Instant) -> bool {
        if !self.aberta() {
            return false;
        }
        self.fechar(now);
        true
    }

    /// Uma tecla para o campo focado.
    pub fn tecla(&mut self, t: Tecla, now: Instant) {
        let saida = match self.foco.clone() {
            Some(Foco::Chat) => self.campo_chat.tecla(t),
            Some(Foco::Chave(n)) => self
                .ajustes
                .as_mut()
                .and_then(|a| a.provedor_mut(&n))
                .and_then(|p| p.chave.tecla(t)),
            Some(Foco::Modelos(n)) => self
                .ajustes
                .as_mut()
                .and_then(|a| a.provedor_mut(&n))
                .and_then(|p| p.modelos.tecla(t)),
            None => (t == Tecla::Esc).then_some(Saida::Fechar),
        };
        match saida {
            Some(Saida::Fechar) => self.fechar(now),
            Some(Saida::Enviar(texto)) => match self.foco {
                Some(Foco::Chat) => self.mandar(json!({"tipo": "chat", "texto": texto})),
                // Enter num campo da config salva; o texto volta para o campo.
                Some(Foco::Chave(ref n)) | Some(Foco::Modelos(ref n)) => {
                    let n = n.clone();
                    let chave = matches!(self.foco, Some(Foco::Chave(_)));
                    if let Some(p) = self.ajustes.as_mut().and_then(|a| a.provedor_mut(&n)) {
                        if chave {
                            p.chave.definir(&texto);
                        } else {
                            p.modelos.definir(&texto);
                        }
                    }
                    self.salvar();
                }
                None => {}
            },
            None => {}
        }
    }

    /// Anda o tempo: hover, mouse fora e as molas. `true` se mudou algo.
    pub fn tick(&mut self, now: Instant) -> bool {
        let antes = (self.modo, self.abertura.position());
        if !self.aberta() && self.armado {
            if let Some(t) = self.hover_desde {
                if now.saturating_duration_since(t) >= HOVER {
                    self.abrir(Tamanho::Normal, false, now);
                }
            }
        }
        if self.aberta() && !self.por_clique {
            if let Some(t) = self.fora_desde {
                if now.saturating_duration_since(t) >= SAIR {
                    self.fechar(now);
                }
            }
        }
        let alvo = if self.aberta() { 1.0 } else { 0.0 };
        let mola = if self.aberta() { &ABRIR } else { &FECHAR };
        if let Some(t) = self.ultimo_tick {
            let mut resto = now
                .saturating_duration_since(t)
                .as_secs_f64()
                .min(PASSO_MAX);
            while resto > 0.0 {
                let dt = resto.min(1.0 / 240.0);
                self.abertura.step(alvo, dt, mola);
                resto -= dt;
            }
            if self.abertura.is_settled(alvo, mola) {
                self.abertura.set_position(alvo);
                self.ultimo_tick = None;
            } else {
                self.ultimo_tick = Some(now);
            }
        }
        antes != (self.modo, self.abertura.position())
    }

    /// Quando acordar de novo sem nenhum evento.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if self.ultimo_tick.is_some() {
            return Some(QUADRO);
        }
        let falta = |desde: Instant, espera: Duration| {
            espera.saturating_sub(now.saturating_duration_since(desde))
        };
        if !self.aberta() && self.armado {
            if let Some(t) = self.hover_desde {
                return Some(falta(t, HOVER));
            }
        }
        if self.aberta() && !self.por_clique {
            if let Some(t) = self.fora_desde {
                return Some(falta(t, SAIR));
            }
        }
        None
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

    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    const ALCA: (f64, f64) = (1360.0, 384.0);
    const LONGE: (f64, f64) = (400.0, 300.0);

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    fn pt((x, y): (f64, f64)) -> Point<f64, Logical> {
        Point::from((x, y))
    }

    /// Um canal falso: guarda o que a barra mandou e pediu.
    #[derive(Clone, Default)]
    struct Gravador(Rc<RefCell<Vec<Value>>>);

    impl Canal for Gravador {
        fn mandar(&self, v: Value) {
            self.0.borrow_mut().push(v);
        }
        fn pedir(&self, v: Value) -> u64 {
            self.0.borrow_mut().push(v);
            self.0.borrow().len() as u64
        }
    }

    fn barra() -> (Larry, Gravador) {
        let g = Gravador::default();
        let mut l = Larry::com_canal(Box::new(g.clone()));
        l.set_output(1366, 768);
        (l, g)
    }

    /// Abre pelo hover e devolve o instante em que abriu.
    /// O mouse vem de longe (o hover só arma depois de sair da alça) e a
    /// peça termina de sair da borda.
    fn abrir_por_hover(l: &mut Larry, t: Instant) -> Instant {
        l.pointer_moved(pt(LONGE), t);
        l.pointer_moved(pt(ALCA), t);
        l.tick(ms(t, 501));
        assert_eq!(l.modo(), Modo::Normal);
        l.tick(ms(t, 1000));
        ms(t, 1000)
    }

    #[test]
    fn hover_abre_e_sair_fecha() {
        let (mut l, _) = barra();
        let t = Instant::now();
        assert!(l.pointer_moved(pt(ALCA), t), "a alça é da barra");
        l.tick(ms(t, 499));
        assert_eq!(l.modo(), Modo::Fechada);
        l.tick(ms(t, 501));
        assert_eq!(l.modo(), Modo::Normal);
        let t1 = ms(t, 600);
        assert!(!l.pointer_moved(pt(LONGE), t1));
        l.tick(ms(t1, 349));
        assert_eq!(l.modo(), Modo::Normal);
        l.tick(ms(t1, 351));
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn hover_interrompido_nao_abre() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.pointer_moved(pt(ALCA), t);
        l.pointer_moved(pt(LONGE), ms(t, 300));
        l.tick(ms(t, 600));
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn clique_dentro_prende() {
        let (mut l, _) = barra();
        let t = abrir_por_hover(&mut l, Instant::now());
        let dentro = pt((1366.0 - 150.0, 384.0));
        l.pointer_moved(dentro, t);
        assert_eq!(l.press(dentro, t), Toque::Dentro);
        assert!(l.release(dentro, t));
        l.pointer_moved(pt(LONGE), ms(t, 10));
        l.tick(ms(t, 2000));
        assert_eq!(l.modo(), Modo::Normal, "presa não fecha com o mouse fora");
    }

    #[test]
    fn clique_fora_presa_engole() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        assert_eq!(l.press(pt(LONGE), t), Toque::FechouPorFora);
        assert!(l.release(pt(LONGE), t), "o soltar também é engolido");
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn clique_fora_por_hover_passa() {
        let (mut l, _) = barra();
        let t = abrir_por_hover(&mut l, Instant::now());
        assert_eq!(l.press(pt(LONGE), t), Toque::Fora);
        assert!(!l.release(pt(LONGE), t));
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn fechada_nao_pega_cliques() {
        let (mut l, _) = barra();
        let t = Instant::now();
        assert_eq!(l.press(pt(LONGE), t), Toque::Fora);
        assert!(!l.scroll(pt(LONGE), 10.0));
    }

    #[test]
    fn alca_tres_estados() {
        let (mut l, _) = barra();
        let t = Instant::now();
        // Fechada: abre presa.
        assert_eq!(l.press(pt(ALCA), t), Toque::Dentro);
        l.release(pt(ALCA), t);
        assert_eq!(l.modo(), Modo::Normal);
        l.pointer_moved(pt(LONGE), t);
        l.tick(ms(t, 2000));
        assert_eq!(l.modo(), Modo::Normal, "abriu presa");
        // Presa: a alça (agora à esquerda da peça) fecha.
        let t = ms(t, 3000);
        l.tick(t);
        let alca = l.alca_rect().centro();
        assert!(alca.0 < 1366.0 - 300.0, "a alça acompanha a peça: {alca:?}");
        assert_eq!(l.press(pt(alca), t), Toque::Dentro);
        assert_eq!(l.modo(), Modo::Fechada);
        // Aberta por hover: a alça prende.
        let (mut l, _) = barra();
        let t = abrir_por_hover(&mut l, Instant::now());
        let t = ms(t, 1000);
        l.tick(t);
        let alca = l.alca_rect().centro();
        l.pointer_moved(pt(alca), t);
        assert_eq!(l.press(pt(alca), t), Toque::Dentro);
        assert_eq!(l.modo(), Modo::Normal);
        l.pointer_moved(pt(LONGE), t);
        l.tick(ms(t, 2000));
        assert_eq!(l.modo(), Modo::Normal, "ficou presa");
    }

    #[test]
    fn esc_fecha() {
        let (mut l, _) = barra();
        let t = Instant::now();
        assert!(!l.esc(t), "fechada não usa o Esc");
        l.acao(LarryOp::Chat, t);
        assert!(l.esc(t));
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn reabrir_logo_apos_fechar_nao_abre_por_hover() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.press(pt(ALCA), t);
        l.release(pt(ALCA), t);
        let t = ms(t, 1000);
        l.tick(t);
        let alca = l.alca_rect().centro();
        l.pointer_moved(pt(alca), t);
        l.press(pt(alca), t);
        assert_eq!(l.modo(), Modo::Fechada);
        // O mouse ficou parado onde a alça volta: não reabre sozinha.
        l.pointer_moved(pt(ALCA), ms(t, 10));
        l.tick(ms(t, 2000));
        assert_eq!(l.modo(), Modo::Fechada);
        // Sai e volta: aí abre.
        l.pointer_moved(pt(LONGE), ms(t, 2100));
        l.pointer_moved(pt(ALCA), ms(t, 2200));
        l.tick(ms(t, 2701));
        assert_eq!(l.modo(), Modo::Normal);
    }

    #[test]
    fn quer_teclado_so_com_campo() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        assert!(!l.quer_teclado(), "visão normal não tem campo");
        l.acionar(Alvo::AbrirPainel, t);
        assert_eq!((l.modo(), l.aba()), (Modo::Painel, Aba::Processos));
        assert!(!l.quer_teclado());
        l.acionar(Alvo::Aba(Aba::Chat), t);
        assert!(l.quer_teclado());
        l.acao(LarryOp::Close, t);
        assert!(!l.quer_teclado());
        // Aberto por hover, mesmo no chat, o teclado fica com a janela.
        let t = abrir_por_hover(&mut l, ms(t, 1000));
        l.acionar(Alvo::AbrirPainel, t);
        l.acionar(Alvo::Aba(Aba::Chat), t);
        assert!(l.quer_teclado(), "Abrir painel é um clique: prende");
    }

    #[test]
    fn chat_manda_pelo_canal() {
        let (mut l, g) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Chat, t);
        for c in "oi".chars() {
            l.tecla(Tecla::Char(c), t);
        }
        l.tecla(Tecla::Enter, t);
        assert_eq!(
            g.0.borrow().as_slice(),
            &[json!({"tipo": "chat", "texto": "oi"})]
        );
        l.tecla(Tecla::Esc, t);
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn aprovar_manda_pelo_canal() {
        let (mut l, g) = barra();
        let t = Instant::now();
        l.acionar(Alvo::Aprovar(7, false), t);
        assert_eq!(
            g.0.borrow()[0],
            json!({"tipo": "aprovar", "id": 7, "sim": false})
        );
    }

    #[test]
    fn linha_abre_o_detalhe() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        l.acionar(Alvo::Linha(2), t);
        assert_eq!(
            (l.modo(), l.aba(), l.detalhe()),
            (Modo::Painel, Aba::Processos, Some(2))
        );
        l.acionar(Alvo::Voltar, t);
        assert_eq!(l.detalhe(), None);
    }

    #[test]
    fn config_carrega_e_salva() {
        let (mut l, g) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        l.acionar(Alvo::AbrirPainel, t);
        l.acionar(Alvo::Aba(Aba::Config), t);
        assert_eq!(g.0.borrow()[0], json!({"tipo": "config"}));
        assert_eq!(l.aviso_config(), Some("Carregando…"));
        let id = g.0.borrow().len() as u64;
        let cfg = json!({"ligado": true, "escalar": true, "escalada": ["claude", "opencode"],
            "provedor": [{"nome": "nvidia", "tipo": "api", "chave": "••••abcd", "modelos": ["a"], "ligado": true}]});
        l.do_agente(
            agente::DoAgente::Resposta {
                id,
                v: Some(json!({"tipo": "config", "config": cfg})),
            },
            t,
        );
        assert_eq!(l.aviso_config(), None);
        l.acionar(Alvo::Interruptor("ligado".into()), t);
        l.acionar(Alvo::Salvar, t);
        assert_eq!(l.aviso_config(), Some("Salvando…"));
        let enviado = g.0.borrow().last().cloned().expect("pedido");
        assert_eq!(enviado["tipo"], "config_gravar");
        assert_eq!(enviado["config"]["ligado"], false);
        assert_eq!(
            enviado["config"]["provedor"][0]["chave"], "••••abcd",
            "chave não mexida volta mascarada"
        );
        let id = g.0.borrow().len() as u64;
        l.do_agente(agente::DoAgente::Resposta { id, v: None }, t);
        assert_eq!(l.aviso_config(), Some("Não salvou: agente parado"));
    }
}

//! A barra do Larry (antivírus e chat com a IA) desenhada pelo próprio
//! Veryon, presa à borda direita. O agente (`larry agente`) continua um
//! processo à parte; a barra conversa com ele pelo socket.

// Partes ainda sem uso enquanto a barra é montada (sai na Task 7 do plano).

mod agente;
mod ajustes;
mod campo;
mod dados;
mod desenho;
mod layout;
mod pet;

pub use pet::EsconderPor;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use calloop::LoopHandle;
use serde_json::{json, Value};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::input::keyboard::{Keysym, ModifiersState};
use smithay::utils::{Logical, Point};
use veryon_core::motion::{Spring, SpringConfig};
use veryon_core::{LarryOp, Palette, PetAcao};

use super::menu::empty_buffer;
use super::orb::{push, upload};

use ajustes::Ajustes;
pub use campo::Tecla;
use campo::{Campo, Saida};
use layout::{Alvo, Rect, Tamanho};

use super::{Veryon, ZoomElement};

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
/// A alça crescendo sob o mouse.
const TOQUE: SpringConfig = SpringConfig {
    stiffness: 420.0,
    damping: 26.0,
    mass: 1.0,
};
/// A alça: em repouso, em alerta e sob o mouse.
const ALCA_REPOUSO: f64 = 6.0;
const ALCA_ALERTA: f64 = 8.0;
const ALCA_PERTO: f64 = 11.0;
/// A alça pulsa em alerta a este passo.
const PULSO: Duration = Duration::from_millis(33);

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
    /// Diferença do fuso local para UTC, em segundos (`date +%z`).
    fuso: i64,
    /// O `relatorio.txt` da verificação aberta, quando expandido.
    relatorio_txt: Option<String>,
    cores: desenho::Cores,
    peca_buf: MemoryRenderBuffer,
    peca_tam: (i32, i32),
    alca_buf: MemoryRenderBuffer,
    alca_tam: (i32, i32),
    /// A peça precisa ser redesenhada.
    sujo: bool,
    /// O conteúdo rolável do painel, guardado para rolar sem redesenhar.
    conteudo: Option<desenho::Vista>,
    conteudo_sujo: bool,
    rolagem_max: f64,
    /// A largura da alça e o que foi desenhado nela por último.
    alca_larg: Spring,
    alca_feita: Option<(f64, f32, dados::Nivel, bool)>,
    /// O mouse está sobre a alça.
    sobre_alca: bool,
    /// Um risco chegou com a barra fechada: a alça pulsa desde então.
    alerta: Option<Instant>,
    /// Tela bloqueada ou janela em tela cheia: nem a alça aparece.
    escondida: bool,
    /// Por onde o texto colado (ctrl+v) volta ao laço de eventos.
    colar_tx: Option<calloop::channel::Sender<String>>,
    /// A vaca do cowsay que passeia pela tela.
    pet: pet::Pet,
    pet_buf: MemoryRenderBuffer,
    pet_tam: (i32, i32),
    /// Onde o quadro da vaca fica em relação à origem dela.
    pet_desloca: (f64, f64),
    /// O botão apertado na vaca.
    pet_segura: bool,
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
            fuso: 0,
            relatorio_txt: None,
            cores: desenho::Cores::de(None),
            peca_buf: empty_buffer(),
            peca_tam: (1, 1),
            alca_buf: empty_buffer(),
            alca_tam: (1, 1),
            sujo: true,
            conteudo: None,
            conteudo_sujo: true,
            rolagem_max: 0.0,
            alca_larg: Spring::new(ALCA_REPOUSO),
            alca_feita: None,
            sobre_alca: false,
            alerta: None,
            escondida: false,
            colar_tx: None,
            pet: pet::Pet::new(),
            pet_buf: empty_buffer(),
            pet_tam: (1, 1),
            pet_desloca: (0.0, 0.0),
            pet_segura: false,
        }
    }
}

/// A tecla que a barra recebe quando está com o teclado. `None`: a tecla
/// segue o caminho de sempre (atalhos, janela focada). ctrl+v volta como
/// `Tecla::Colar` vazio: quem chama busca a área de transferência.
pub fn tecla_de(sym: Keysym, mods: &ModifiersState) -> Option<Tecla> {
    use smithay::input::keyboard::xkb::keysyms as k;
    if mods.logo {
        return None;
    }
    let raw = sym.raw();
    if mods.ctrl && !mods.alt {
        return match raw {
            k::KEY_v | k::KEY_V => Some(Tecla::Colar(String::new())),
            k::KEY_a | k::KEY_A => Some(Tecla::TudoSelecionado),
            _ => None,
        };
    }
    if mods.ctrl {
        return None;
    }
    match raw {
        k::KEY_Escape => Some(Tecla::Esc),
        k::KEY_Return | k::KEY_KP_Enter => Some(Tecla::Enter),
        k::KEY_BackSpace => Some(Tecla::Backspace),
        k::KEY_Delete | k::KEY_KP_Delete => Some(Tecla::Delete),
        k::KEY_Left | k::KEY_KP_Left => Some(Tecla::Esquerda),
        k::KEY_Right | k::KEY_KP_Right => Some(Tecla::Direita),
        k::KEY_Home | k::KEY_KP_Home => Some(Tecla::Inicio),
        k::KEY_End | k::KEY_KP_End => Some(Tecla::Fim),
        _ => sym.key_char().filter(|c| !c.is_control()).map(Tecla::Char),
    }
}

/// Agora em segundos Unix.
fn agora_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A diferença do fuso local para UTC em segundos (`date +%z`: `-0300`).
fn ler_fuso() -> i64 {
    let saida = std::process::Command::new("date").arg("+%z").output();
    let texto = saida
        .ok()
        .filter(|s| s.status.success())
        .map(|s| String::from_utf8_lossy(&s.stdout).trim().to_string())
        .unwrap_or_default();
    let (sinal, resto) = match texto.split_at_checked(1) {
        Some(("-", r)) => (-1, r),
        Some(("+", r)) => (1, r),
        _ => return 0,
    };
    let h: i64 = resto.get(0..2).and_then(|v| v.parse().ok()).unwrap_or(0);
    let m: i64 = resto.get(2..4).and_then(|v| v.parse().ok()).unwrap_or(0);
    sinal * (h * 3600 + m * 60)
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
    pub fn ligar(handle: &LoopHandle<'static, Veryon>) -> Larry {
        let (tx, rx) = calloop::channel::channel::<agente::DoAgente>();
        let ligado = handle.insert_source(rx, |evento, _, state: &mut Veryon| {
            if let calloop::channel::Event::Msg(m) = evento {
                state.larry.do_agente(m, Instant::now());
                state.needs_redraw = true;
            }
        });
        if let Err(e) = ligado {
            tracing::warn!(error = %e, "the Larry sidebar could not listen to the agent");
            return Larry::default();
        }
        let mut l = match agente::Agente::iniciar(tx) {
            Some(a) => Larry::com_canal(Box::new(a)),
            None => Larry::default(),
        };
        l.fuso = ler_fuso();
        let (tx, rx) = calloop::channel::channel::<String>();
        let ligado = handle.insert_source(rx, |evento, _, state: &mut Veryon| {
            if let calloop::channel::Event::Msg(texto) = evento {
                state.larry.tecla(Tecla::Colar(texto), Instant::now());
                state.needs_redraw = true;
            }
        });
        match ligado {
            Ok(_) => l.colar_tx = Some(tx),
            Err(e) => tracing::warn!(error = %e, "the Larry sidebar cannot paste"),
        }
        l
    }

    /// Lê o que a área de transferência escreve em `leitor` (no máximo
    /// 64 KiB, por no máximo 1 s) numa thread, e entrega como `Colar`.
    pub fn ler_colado(&self, leitor: std::os::fd::OwnedFd) {
        use smithay::reexports::rustix::fs::{fcntl_setfl, OFlags};
        use std::io::Read;
        const LIMITE: usize = 64 * 1024;
        const PRAZO: Duration = Duration::from_secs(1);
        let Some(tx) = self.colar_tx.clone() else {
            return;
        };
        if fcntl_setfl(&leitor, OFlags::NONBLOCK).is_err() {
            return;
        }
        let ido = std::thread::Builder::new()
            .name("larry-colar".into())
            .spawn(move || {
                let mut arquivo = std::fs::File::from(leitor);
                let fim = Instant::now() + PRAZO;
                let mut bytes = Vec::new();
                let mut pedaco = [0u8; 4096];
                while bytes.len() < LIMITE && Instant::now() < fim {
                    match arquivo.read(&mut pedaco) {
                        Ok(0) => break,
                        Ok(n) => bytes.extend_from_slice(&pedaco[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                bytes.truncate(LIMITE);
                let texto = String::from_utf8_lossy(&bytes).into_owned();
                if !texto.is_empty() {
                    let _ = tx.send(texto);
                }
            });
        if let Err(e) = ido {
            tracing::warn!(error = %e, "the Larry sidebar could not read the clipboard");
        }
    }

    /// Esconde tudo (tela bloqueada, tela cheia), fechando o que estiver
    /// aberto; `Nada` traz a alça de volta. Em tela cheia a vaca ainda
    /// aparece por cima para avisar de risco.
    pub fn esconder(&mut self, por: EsconderPor, now: Instant) {
        self.pet.esconder(por, now);
        let sim = por != EsconderPor::Nada;
        if sim == self.escondida {
            return;
        }
        if sim && self.aberta() {
            self.fechar(now);
        }
        self.escondida = sim;
        self.sobre_alca = false;
        self.hover_desde = None;
        self.marcar();
    }

    /// O ponto cai na alça ou na peça visível: a janela embaixo não o vê.
    pub fn cobre(&self, p: Point<f64, Logical>) -> bool {
        if self.saida.0 <= 0 {
            return false;
        }
        if self.pet_segura || self.pet.cobre(p) {
            return true;
        }
        if self.escondida {
            return false;
        }
        let ponto = (p.x, p.y);
        self.alca_rect().contem(ponto) || (self.visivel() && self.peca_rect().contem(ponto))
    }

    /// Aberta por clique ou atalho: Esc fecha.
    pub fn presa(&self) -> bool {
        self.aberta() && self.por_clique
    }

    /// O modo como o `veryonctl state` mostra.
    pub fn modo_nome(&self) -> &'static str {
        match self.modo {
            Modo::Fechada => "fechada",
            Modo::Normal => "normal",
            Modo::Painel => "painel",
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
    pub fn do_agente(&mut self, m: agente::DoAgente, now: Instant) {
        // O chat no fim continua no fim quando chega mensagem.
        let no_fim = self.rolagem >= self.rolagem_max - 1.0;
        match m {
            agente::DoAgente::Foto(v) => {
                self.dados = dados::Dados::de_foto(&v);
                if self.canal.is_some() {
                    self.fuso = ler_fuso();
                }
            }
            agente::DoAgente::Evento(v) => {
                let mudou = self.dados.evento(&v);
                if mudou == dados::Mudou::Lista && v["tipo"] == "veredito" {
                    if let Some(r) = self.dados.vereditos.first() {
                        let achado = r.achados.first().map(|a| a.titulo.as_str());
                        self.pet.veredito(r.nivel, &r.nome, achado, r.recusado, now);
                    }
                }
                let risco = self
                    .dados
                    .vereditos
                    .first()
                    .is_some_and(|r| r.nivel >= dados::Nivel::Vermelho);
                if mudou == dados::Mudou::Lista && risco && !self.aberta() {
                    self.alerta = Some(now);
                }
                if matches!(mudou, dados::Mudou::Chat | dados::Mudou::Pendentes)
                    && self.aba == Aba::Chat
                    && no_fim
                {
                    self.rolagem = f64::MAX;
                }
            }
            agente::DoAgente::Caiu => self.dados.conectado = false,
            agente::DoAgente::Resposta { id, v } => self.resposta(id, v),
        }
        self.marcar_conteudo();
    }

    fn marcar(&mut self) {
        self.sujo = true;
    }

    fn marcar_conteudo(&mut self) {
        self.sujo = true;
        self.conteudo_sujo = true;
    }

    /// O tema mudou.
    pub fn restyle(&mut self, palette: &Palette) {
        self.cores = desenho::Cores::de(Some(palette));
        self.alca_feita = None;
        self.marcar_conteudo();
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

    #[cfg(test)]
    pub fn dados(&self) -> &dados::Dados {
        &self.dados
    }

    #[cfg(test)]
    pub fn modo(&self) -> Modo {
        self.modo
    }

    #[cfg(test)]
    pub fn aba(&self) -> Aba {
        self.aba
    }

    #[cfg(test)]
    pub fn detalhe(&self) -> Option<usize> {
        self.detalhe
    }

    #[cfg(test)]
    pub fn aviso_config(&self) -> Option<&str> {
        self.aviso_config.as_deref()
    }

    fn aberta(&self) -> bool {
        self.modo != Modo::Fechada
    }

    pub fn set_output(&mut self, w: i32, h: i32) {
        self.saida = (w, h);
        self.pet.set_output(w, h);
        self.marcar_conteudo();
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
        self.alerta = None;
        self.ultimo_tick.get_or_insert(now);
        self.marcar_conteudo();
    }

    fn fechar(&mut self, now: Instant) {
        self.modo = Modo::Fechada;
        self.por_clique = false;
        self.foco = None;
        self.hover_desde = None;
        self.fora_desde = None;
        self.armado = false;
        self.ultimo_tick.get_or_insert(now);
        self.marcar();
    }

    fn ir_aba(&mut self, aba: Aba) {
        self.aba = aba;
        // O chat abre no fim da conversa.
        self.rolagem = if aba == Aba::Chat { f64::MAX } else { 0.0 };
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

    /// Uma ação vinda de um atalho ou do `veryonctl`.
    pub fn acao(&mut self, op: LarryOp, now: Instant) {
        if let LarryOp::Pet(a) = op {
            let op = match a {
                PetAcao::Alternar => pet::PetOp::Alternar,
                PetAcao::Guardar => pet::PetOp::Guardar,
                PetAcao::Soltar => pet::PetOp::Soltar,
            };
            self.pet.acao(op, now);
            self.pet_segura = false;
            return;
        }
        if self.escondida {
            return;
        }
        match op {
            LarryOp::Toggle if self.aberta() => self.fechar(now),
            LarryOp::Toggle | LarryOp::Open => self.abrir(Tamanho::Normal, true, now),
            LarryOp::Chat => {
                self.abrir(Tamanho::Painel, true, now);
                self.ir_aba(Aba::Chat);
            }
            LarryOp::Close => self.fechar(now),
            LarryOp::Pet(_) => {}
        }
    }

    /// O que a vaca está fazendo, como o `veryonctl state` mostra.
    pub fn pet_nome(&self) -> &'static str {
        self.pet.estado().nome()
    }

    /// A faixa de baixo que a doca ocupa: a vaca anda em cima dela.
    pub fn set_reserva_baixo(&mut self, px: i32) {
        if self.saida.1 > 0 {
            self.pet.set_chao(f64::from(self.saida.1 - px.max(0)));
        }
    }

    /// Um clique de botão esquerdo na vaca (fora da barra e da alça):
    /// `true` se é dela, e o botão solto vai para ela também.
    pub fn press_pet(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        let ponto = (p.x, p.y);
        if !self.escondida
            && (self.alca_rect().contem(ponto)
                || (self.visivel() && self.peca_rect().contem(ponto)))
        {
            return false;
        }
        self.pet_segura = self.pet.press(p, now);
        self.pet_segura
    }

    /// Um clique num pedaço da vista.
    pub fn acionar(&mut self, alvo: Alvo, now: Instant) {
        self.marcar_conteudo();
        match alvo {
            Alvo::Fechar => self.fechar(now),
            Alvo::AbrirPainel => {
                self.abrir(Tamanho::Painel, true, now);
                self.detalhe = None;
                self.ir_aba(Aba::Processos);
            }
            Alvo::Aba(a) => {
                if self.modo != Modo::Painel {
                    self.abrir(Tamanho::Painel, true, now);
                    self.detalhe = None;
                }
                self.ir_aba(a);
            }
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
                    if k == "relatorio" {
                        self.relatorio_txt = self.ler_relatorio();
                    }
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

    /// O `relatorio.txt` da verificação aberta: no máximo 48 KiB e 12 mil
    /// caracteres (arquivo local e pequeno, lido só no clique).
    fn ler_relatorio(&self) -> Option<String> {
        use std::io::Read;
        let v = self.dados.vereditos.get(self.detalhe?)?;
        let pasta = std::path::Path::new(v.relatorio.as_deref()?);
        let mut bytes = Vec::new();
        std::fs::File::open(pasta.join("relatorio.txt"))
            .ok()?
            .take(48 * 1024)
            .read_to_end(&mut bytes)
            .ok()?;
        let texto: String = String::from_utf8_lossy(&bytes)
            .chars()
            .take(12_000)
            .collect();
        (!texto.trim().is_empty()).then_some(texto)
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
        if self.pet_segura {
            self.pet.pointer_moved(p, now);
            return true;
        }
        let na_vaca = self.pet.pointer_moved(p, now);
        if self.escondida {
            return na_vaca;
        }
        let ponto = (p.x, p.y);
        let na_alca = self.alca_rect().contem(ponto);
        self.sobre_alca = na_alca;
        if !self.aberta() {
            if na_alca {
                if self.armado && self.hover_desde.is_none() {
                    self.hover_desde = Some(now);
                }
            } else {
                self.hover_desde = None;
                self.armado = true;
            }
            return na_vaca || na_alca || (self.visivel() && self.peca_rect().contem(ponto));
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
        if self.escondida {
            return Toque::Fora;
        }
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
    pub fn release(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        if std::mem::take(&mut self.pet_segura) {
            self.pet.set_alca(self.alca_rect());
            return self.pet.release(p, now);
        }
        std::mem::take(&mut self.segurando)
    }

    /// A roda do mouse em cima da barra aberta.
    pub fn scroll(&mut self, p: Point<f64, Logical>, dy: f64) -> bool {
        if !self.aberta() || !self.peca_rect().contem((p.x, p.y)) {
            return false;
        }
        self.rolagem = (self.rolagem.min(self.rolagem_max) + dy).clamp(0.0, self.rolagem_max);
        self.marcar();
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
        if self.foco == Some(Foco::Chat) {
            // O campo do chat fica fora do conteúdo rolável.
            self.marcar();
        } else {
            self.marcar_conteudo();
        }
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
        let alca_mexeu = self.tick_alca(now);
        let pet_mexeu = self.tick_pet(now);
        if self.sujo && self.saida.0 > 0 && self.visivel() {
            self.redesenhar();
            self.sujo = false;
            return true;
        }
        pet_mexeu || alca_mexeu || antes != (self.modo, self.abertura.position())
    }

    /// Anda a vaca e redesenha o quadro dela quando muda.
    fn tick_pet(&mut self, now: Instant) -> bool {
        if !self.pet.tick(now) {
            return false;
        }
        let d = pet::desenho::desenhar(&self.pet.celulas(), self.pet.inclinacao(), &self.cores);
        self.pet_desloca = d.desloca;
        upload(&mut self.pet_buf, &mut self.pet_tam, &d.canvas);
        true
    }

    /// A largura da alça e o pulso do alerta; redesenha quando mudam.
    fn tick_alca(&mut self, now: Instant) -> bool {
        // Escondida, a alça não aparece: nada a mexer nem a redesenhar.
        if self.escondida {
            return false;
        }
        let alvo = if self.sobre_alca {
            ALCA_PERTO
        } else if self.alerta.is_some() && !self.aberta() {
            ALCA_ALERTA
        } else {
            ALCA_REPOUSO
        };
        self.alca_larg.step(alvo, 1.0 / 60.0, &TOQUE);
        if self.alca_larg.is_settled(alvo, &TOQUE) {
            self.alca_larg.set_position(alvo);
        }
        let pulso = match self.alerta {
            Some(t) if !self.aberta() => {
                let s = now.saturating_duration_since(t).as_secs_f32();
                0.35 + 0.65 * (s * 4.0).sin().abs()
            }
            _ => 0.9,
        };
        let nivel = self.dados.nivel_hoje(agora_unix(), self.fuso);
        let feito = (
            self.alca_larg.position(),
            pulso,
            nivel,
            self.dados.conectado,
        );
        let igual = self.alca_feita.is_some_and(|(l, p, n, c)| {
            (l - feito.0).abs() < 0.05 && (p - feito.1).abs() < 0.02 && n == feito.2 && c == feito.3
        });
        if igual {
            return false;
        }
        let c = desenho::alca(&self.cores, nivel, feito.3, feito.0, pulso);
        upload(&mut self.alca_buf, &mut self.alca_tam, &c);
        self.alca_feita = Some(feito);
        true
    }

    /// Desenha a peça de novo (o conteúdo do painel só quando mudou).
    fn redesenhar(&mut self) {
        let agora = agora_unix();
        let cores = self.cores;
        let v = match self.tamanho {
            Tamanho::Normal => {
                let v = desenho::normal(self, &cores, agora);
                self.altura_normal = f64::from(v.canvas.height - 2 * desenho::CONCAVO);
                v
            }
            Tamanho::Painel => {
                let altura = layout::peca(self.saida, Tamanho::Painel, 0.0).h as i32;
                let conteudo = match self.conteudo.take() {
                    Some(c) if !self.conteudo_sujo => c,
                    _ => desenho::conteudo(self, &cores, agora),
                };
                self.conteudo_sujo = false;
                let v = desenho::painel_com(self, &cores, agora, altura, &conteudo);
                self.conteudo = Some(conteudo);
                self.rolagem_max = v.rolagem_max;
                if self.rolagem > self.rolagem_max {
                    self.rolagem = self.rolagem_max;
                }
                v
            }
        };
        self.alvos = v.alvos;
        upload(&mut self.peca_buf, &mut self.peca_tam, &v.canvas);
    }

    /// Quando acordar de novo sem nenhum evento.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        match (self.next_wake_barra(now), self.pet.next_wake(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn next_wake_barra(&self, now: Instant) -> Option<Duration> {
        let alca_alvo = if self.sobre_alca {
            ALCA_PERTO
        } else {
            self.alca_larg.position()
        };
        if self.ultimo_tick.is_some()
            || (self.sujo && self.visivel())
            || (!self.escondida
                && ((self.alca_larg.position() - alca_alvo).abs() > 0.05
                    || self.alca_larg.velocity().abs() > 0.01))
        {
            return Some(QUADRO);
        }
        if self.alerta.is_some() && !self.aberta() && !self.escondida {
            return Some(PULSO);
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

    /// O que desenhar, da frente para trás: a alça, a peça e a vaca.
    pub fn elements(&self, renderer: &mut GlesRenderer, _now: Instant) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if self.saida.0 <= 0 {
            return elements;
        }
        if !self.escondida {
            self.elements_barra(renderer, &mut elements);
        }
        if !self.pet.celulas().is_empty() {
            let (ox, oy) = self.pet.origem();
            let canto = Point::from((
                (ox + self.pet_desloca.0).round(),
                (oy + self.pet_desloca.1).round(),
            ));
            push(
                &mut elements,
                renderer,
                &self.pet_buf,
                canto,
                1.0,
                canto,
                (1.0, 1.0),
            );
        }
        elements
    }

    fn elements_barra(&self, renderer: &mut GlesRenderer, elements: &mut Vec<ZoomElement>) {
        let a = self.alca_rect();
        let canto = Point::from((a.x, a.y));
        push(
            elements,
            renderer,
            &self.alca_buf,
            canto,
            1.0,
            canto,
            (1.0, 1.0),
        );
        if self.visivel() {
            let p = self.peca_rect();
            let canto = Point::from((p.x, p.y - f64::from(desenho::CONCAVO)));
            push(
                elements,
                renderer,
                &self.peca_buf,
                canto,
                1.0,
                canto,
                (1.0, 1.0),
            );
        }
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

    /// O centro de um alvo desenhado, em coordenadas da tela.
    fn onde(l: &Larry, a: &Alvo) -> (f64, f64) {
        let p = l.peca_rect();
        let (r, _) = l
            .alvos
            .iter()
            .find(|(_, b)| b == a)
            .expect("alvo desenhado");
        (p.x + r.x + r.w / 2.0, p.y + r.y + r.h / 2.0)
    }

    #[test]
    fn cliques_nos_alvos_desenhados() {
        let (mut l, g) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        l.tick(ms(t, 1));
        l.tick(ms(t, 600));
        assert!(!l.alvos.is_empty(), "o tick desenhou");
        // Abrir painel, depois a aba Chat, depois o ✕.
        let t = ms(t, 700);
        assert_eq!(l.press(pt(onde(&l, &Alvo::AbrirPainel)), t), Toque::Dentro);
        l.tick(ms(t, 600));
        assert_eq!(l.modo(), Modo::Painel);
        l.press(pt(onde(&l, &Alvo::Aba(Aba::Chat))), ms(t, 700));
        l.tick(ms(t, 710));
        assert_eq!(l.aba(), Aba::Chat);
        for c in "oi".chars() {
            l.tecla(Tecla::Char(c), ms(t, 720));
        }
        l.tick(ms(t, 730));
        l.press(pt(onde(&l, &Alvo::Enviar)), ms(t, 740));
        assert_eq!(
            g.0.borrow().last(),
            Some(&json!({"tipo": "chat", "texto": "oi"}))
        );
        l.press(pt(onde(&l, &Alvo::Fechar)), ms(t, 750));
        assert_eq!(l.modo(), Modo::Fechada);
    }

    #[test]
    fn rolar_tem_limite() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.acao(LarryOp::Chat, t);
        l.tick(ms(t, 600));
        let dentro = pt((1366.0 - 200.0, 384.0));
        assert!(l.scroll(dentro, 500.0));
        assert!(l.rolagem <= l.rolagem_max);
        assert!(l.scroll(dentro, -1000.0));
        assert_eq!(l.rolagem, 0.0);
    }

    #[test]
    fn tecla_de_mapeia() {
        use smithay::input::keyboard::{xkb, ModifiersState};
        let sym = xkb::Keysym::new;
        let nada = ModifiersState::default();
        let ctrl = ModifiersState {
            ctrl: true,
            ..ModifiersState::default()
        };
        let logo = ModifiersState {
            logo: true,
            ..ModifiersState::default()
        };
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_v), &ctrl),
            Some(Tecla::Colar(String::new()))
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_a), &ctrl),
            Some(Tecla::TudoSelecionado)
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_a), &nada),
            Some(Tecla::Char('a'))
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_ccedilla), &nada),
            Some(Tecla::Char('ç'))
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_Return), &nada),
            Some(Tecla::Enter)
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_Escape), &nada),
            Some(Tecla::Esc)
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_BackSpace), &nada),
            Some(Tecla::Backspace)
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_Left), &nada),
            Some(Tecla::Esquerda)
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_l), &logo),
            None,
            "super+l é atalho"
        );
        assert_eq!(
            tecla_de(sym(xkb::keysyms::KEY_t), &ctrl),
            None,
            "ctrl+t não é texto"
        );
        assert_eq!(tecla_de(sym(xkb::keysyms::KEY_F5), &nada), None);
    }

    #[test]
    fn escondida_nao_abre_nem_pega_clique() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.esconder(EsconderPor::TelaCheia, t);
        l.acao(LarryOp::Chat, t);
        assert_eq!(l.modo(), Modo::Fechada);
        assert_eq!(l.press(pt((1365.0, 384.0)), t), Toque::Fora);
        assert!(!l.cobre(pt((1365.0, 384.0))));
        l.esconder(EsconderPor::Nada, t);
        assert!(l.cobre(pt((1365.0, 384.0))), "a alça volta");
        l.acao(LarryOp::Chat, t);
        assert_eq!(l.modo(), Modo::Painel);
        // Esconder fecha o que estava aberto.
        l.esconder(EsconderPor::TelaCheia, t);
        assert_eq!(l.modo(), Modo::Fechada);
        assert!(!l.quer_teclado());
    }

    #[test]
    fn escondida_nao_acorda_para_pulsar() {
        let (mut l, _) = barra();
        let t = Instant::now();
        l.alerta = Some(t);
        l.esconder(EsconderPor::TelaCheia, t);
        for i in 1..=40 {
            l.tick(ms(t, i * 16));
        }
        let depois = ms(t, 700);
        assert!(!l.tick(depois), "nada a redesenhar escondida");
        assert_eq!(
            l.next_wake(depois),
            None,
            "não acorda para pulsar escondida"
        );
    }
}

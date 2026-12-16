//! O pet do Larry: a vaca do cowsay passeando pela tela. Ela passeia no
//! rodapé, reclama no clique, fica pendurada no mouse e pode ser jogada,
//! fica brava com vírus e come o que o agente bloqueia.

#![allow(dead_code)]

pub mod desenho;
mod falas;
mod fisica;
mod vaca;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use smithay::utils::{Logical, Point};

use super::dados::Nivel;
use super::layout::Rect;
pub use falas::Fala;
use fisica::{balancar, cair, Corpo, Pendulo};
pub use vaca::Pose;

/// Uma célula da grade de texto, em px.
pub const CELULA: (f64, f64) = (9.0, 18.0);
/// A vaca: 17 colunas por 5 linhas.
pub const TAM: (f64, f64) = (17.0 * CELULA.0, 5.0 * CELULA.1);
/// Um quadro de animação (12 por segundo).
pub const QUADRO: Duration = Duration::from_millis(83);
/// Um quadro de física (voando, pendurada).
const QUADRO_FISICA: Duration = Duration::from_millis(16);
/// Andando e correndo, em px/s.
const ANDAR: f64 = 40.0;
const CORRER: f64 = 220.0;
/// Letras por segundo no balão, e quanto ele fica depois de completo.
const CPS: f64 = 55.0;
const FALA_FICA: Duration = Duration::from_millis(2500);
const TONTA: Duration = Duration::from_millis(1500);
const COME: Duration = Duration::from_millis(1000);
const ARROTA: Duration = Duration::from_millis(500);
/// Em tela cheia, o aviso fica isto por cima.
const AVISO_TELA_CHEIA: Duration = Duration::from_secs(6);
/// Brava no meio da tela, fica parada isto.
const BRAVA_PARADA: Duration = Duration::from_secs(6);
/// Uma batida no chão acima disto (px/s) deixa tonta.
const TOMBO_FORTE: f64 = 900.0;
/// Arrastar começa depois disto (px) com o botão apertado.
const ARRASTO_MIN: f64 = 6.0;
/// Largura máxima do texto no balão, em letras.
const LARGURA_BALAO: usize = 34;
/// Na fila de avisos cabem no máximo estes.
const FILA_MAX: usize = 3;

/// O que a vaca está fazendo, como o `veyronctl state` mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Estado {
    Guardada,
    Passeia,
    Fala,
    Pendurada,
    Voando,
    Tonta,
    Come,
}

impl Estado {
    pub fn nome(self) -> &'static str {
        match self {
            Estado::Guardada => "guardada",
            Estado::Passeia => "passeia",
            Estado::Fala => "fala",
            Estado::Pendurada => "pendurada",
            Estado::Voando => "voando",
            Estado::Tonta => "tonta",
            Estado::Come => "come",
        }
    }
}

/// `larry pet`, `larry pet guardar`, `larry pet soltar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PetOp {
    Alternar,
    Guardar,
    Soltar,
}

/// Por que a vaca some.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EsconderPor {
    #[default]
    Nada,
    /// Janela em tela cheia: some, mas avisa risco por cima.
    TelaCheia,
    /// Tela bloqueada: some sem exceção.
    Bloqueio,
}

/// A cor de cada caractere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tinta {
    Vaca,
    Balao,
    Virus,
    Faisca,
}

/// Um aviso do antivírus esperando a vez de falar.
#[derive(Debug, Clone)]
struct Aviso {
    grav: u8,
    texto: String,
    pose: Pose,
}

#[derive(Debug, Clone)]
struct FalaAtual {
    texto: String,
    desde: Instant,
    pose: Pose,
    /// Aviso do antivírus (uma reação não interrompe um aviso).
    aviso: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Base {
    Guardada,
    Passeia,
    Pendurada,
    Voando,
    Tonta(Instant),
    Come(Instant, String),
}

/// O que mudou desde o último quadro desenhado.
type Marca = (i64, i64, String, usize, bool, bool);

/// A vaca.
#[derive(Debug)]
pub struct Pet {
    saida: (f64, f64),
    chao: Option<f64>,
    posicionada: bool,
    alca: Option<Rect>,
    base: Base,
    corpo: Corpo,
    virada: bool,
    pend: Pendulo,
    pega: (f64, f64),
    apertado: Option<(Point<f64, Logical>, Instant)>,
    mouse: Option<(Point<f64, Logical>, Instant)>,
    mouse_vel: (f64, f64),
    mouse_acel_x: f64,
    fala: Option<FalaAtual>,
    fila: VecDeque<Aviso>,
    parada: Option<(Pose, Instant)>,
    andar_ate: Option<Instant>,
    alvo_x: Option<f64>,
    escondida: EsconderPor,
    aviso_ate: Option<Instant>,
    ultimo: Option<Instant>,
    agora: Option<Instant>,
    fase: f64,
    semente: u64,
    paradas: u32,
    marca: Option<Marca>,
}

impl Default for Pet {
    fn default() -> Self {
        Pet::new()
    }
}

impl Pet {
    pub fn new() -> Pet {
        let semente = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        Pet::com_semente(semente)
    }

    pub fn com_semente(semente: u64) -> Pet {
        Pet {
            saida: (0.0, 0.0),
            chao: None,
            posicionada: false,
            alca: None,
            base: Base::Passeia,
            corpo: Corpo {
                pos: (0.0, 0.0),
                vel: (0.0, 0.0),
            },
            virada: false,
            pend: Pendulo::default(),
            pega: (0.0, 0.0),
            apertado: None,
            mouse: None,
            mouse_vel: (0.0, 0.0),
            mouse_acel_x: 0.0,
            fala: None,
            fila: VecDeque::new(),
            parada: None,
            andar_ate: None,
            alvo_x: None,
            escondida: EsconderPor::Nada,
            aviso_ate: None,
            ultimo: None,
            agora: None,
            fase: 0.0,
            semente: semente | 1,
            paradas: 0,
            marca: None,
        }
    }

    fn sorte(&mut self) -> u64 {
        // xorshift64
        let mut x = self.semente;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.semente = x;
        x
    }

    /// Um tempo ao acaso entre `de` e `ate` ms.
    fn entre(&mut self, de: u64, ate: u64) -> Duration {
        Duration::from_millis(de + self.sorte() % (ate - de).max(1))
    }

    fn chao(&self) -> f64 {
        self.chao.unwrap_or(self.saida.1)
    }

    fn no_chao(&self) -> f64 {
        (self.chao() - TAM.1).max(0.0)
    }

    pub fn set_output(&mut self, w: i32, h: i32) {
        self.saida = (f64::from(w), f64::from(h));
        if !self.posicionada {
            self.corpo.pos = ((self.saida.0 - TAM.0 - 40.0).max(0.0), self.no_chao());
            self.posicionada = true;
        }
        self.reposicionar();
    }

    /// Onde fica o chão (acima da doca, por exemplo).
    pub fn set_chao(&mut self, y: f64) {
        if self.chao == Some(y) {
            return;
        }
        self.chao = Some(y);
        self.reposicionar();
    }

    /// A alça da barra: soltar a vaca em cima dela guarda.
    pub fn set_alca(&mut self, r: Rect) {
        self.alca = Some(r);
    }

    fn reposicionar(&mut self) {
        self.corpo.pos.0 = self.corpo.pos.0.clamp(0.0, (self.saida.0 - TAM.0).max(0.0));
        if self.base == Base::Passeia {
            self.corpo.pos.1 = self.no_chao();
        } else {
            self.corpo.pos.1 = self.corpo.pos.1.clamp(0.0, self.no_chao());
        }
    }

    pub fn estado(&self) -> Estado {
        match self.base {
            Base::Guardada => Estado::Guardada,
            Base::Passeia if self.fala.is_some() => Estado::Fala,
            Base::Passeia => Estado::Passeia,
            Base::Pendurada => Estado::Pendurada,
            Base::Voando => Estado::Voando,
            Base::Tonta(_) => Estado::Tonta,
            Base::Come(..) => Estado::Come,
        }
    }

    pub fn fala_texto(&self) -> Option<&str> {
        self.fala.as_ref().map(|f| f.texto.as_str())
    }

    /// O ângulo de quando está pendurada (o desenho inclina a vaca).
    pub fn inclinacao(&self) -> f32 {
        match self.base {
            Base::Pendurada => self.pend.ang,
            _ => 0.0,
        }
    }

    fn passo(&self) -> bool {
        (self.fase * 6.0) as i64 % 2 == 0
    }

    fn digitados(&self) -> usize {
        match (&self.fala, self.agora) {
            (Some(f), Some(agora)) => {
                (agora.saturating_duration_since(f.desde).as_secs_f64() * CPS) as usize
            }
            _ => 0,
        }
    }

    pub fn pose(&self) -> Pose {
        let agora = self.agora;
        match &self.base {
            Base::Guardada => Pose::Parada,
            Base::Pendurada => Pose::Pendurada(self.pend.ang),
            Base::Voando => Pose::Atenta,
            Base::Tonta(_) => Pose::Tonta,
            Base::Come(desde, _) => {
                let t = agora.map_or(Duration::ZERO, |a| a.saturating_duration_since(*desde));
                if t < COME {
                    Pose::Come((t.as_secs_f64() / COME.as_secs_f64() * 4.0) as u8)
                } else {
                    Pose::Arrota
                }
            }
            Base::Passeia => {
                if let Some(f) = &self.fala {
                    let digitando = self.digitados() < f.texto.chars().count();
                    if f.pose == Pose::Parada && digitando && !self.passo() {
                        return Pose::Mastiga;
                    }
                    return f.pose;
                }
                if self.alvo_x.is_some() {
                    return Pose::Anda(self.passo());
                }
                match self.parada {
                    Some((Pose::Mastiga, _)) if self.passo() => Pose::Parada,
                    Some((pose, _)) => pose,
                    None => Pose::Anda(self.passo()),
                }
            }
        }
    }

    fn visivel(&self) -> bool {
        match self.escondida {
            EsconderPor::Bloqueio => false,
            EsconderPor::TelaCheia => self.aviso_ate.is_some() && self.base != Base::Guardada,
            EsconderPor::Nada => self.base != Base::Guardada,
        }
    }

    /// Linhas do balão (0 sem fala).
    fn linhas_balao(&self) -> usize {
        self.fala
            .as_ref()
            .map_or(0, |f| vaca::balao(&f.texto, 0, LARGURA_BALAO).len() + 1)
    }

    /// O canto de cima, à esquerda, da grade (balão incluído), em px.
    pub fn origem(&self) -> (f64, f64) {
        let linhas = self.linhas_balao() as f64;
        (self.corpo.pos.0, self.corpo.pos.1 - linhas * CELULA.1)
    }

    /// Os caracteres a desenhar: coluna, linha, caractere e tinta, a
    /// partir de [`Self::origem`]. Só os que não são espaço.
    pub fn celulas(&self) -> Vec<(i32, i32, char, Tinta)> {
        let mut out = Vec::new();
        if !self.visivel() {
            return out;
        }
        let mut topo = 0i32;
        if let Some(f) = &self.fala {
            let b = vaca::balao(&f.texto, self.digitados(), LARGURA_BALAO);
            for (lin, linha) in b.iter().enumerate() {
                for (col, c) in linha.chars().enumerate() {
                    if c != ' ' {
                        out.push((col as i32, lin as i32, c, Tinta::Balao));
                    }
                }
            }
            let (col, c) = if self.virada { (14, '/') } else { (2, '\\') };
            out.push((col, b.len() as i32, c, Tinta::Balao));
            topo = b.len() as i32 + 1;
        }
        for (lin, linha) in vaca::vaca(self.pose(), self.virada).iter().enumerate() {
            for (col, c) in linha.chars().enumerate() {
                if c != ' ' {
                    out.push((col as i32, topo + lin as i32, c, Tinta::Vaca));
                }
            }
        }
        if let Pose::Come(q) = self.pose() {
            let virus = ["\\*/", "\\*", "*", "."][usize::from(q.min(3))];
            for (i, c) in virus.chars().enumerate() {
                out.push((i as i32 - 4, topo + 2, c, Tinta::Virus));
            }
            if (self.fase * 10.0) as i64 % 3 != 0 {
                out.push((-2, topo + 1, '*', Tinta::Faisca));
            }
        }
        out
    }

    /// O ponto cai num caractere da vaca ou do balão.
    pub fn cobre(&self, p: Point<f64, Logical>) -> bool {
        if !self.visivel() {
            return false;
        }
        let (ox, oy) = self.origem();
        let col = ((p.x - ox) / CELULA.0).floor() as i32;
        let lin = ((p.y - oy) / CELULA.1).floor() as i32;
        self.celulas()
            .iter()
            .any(|&(c, l, ..)| c == col && l == lin)
    }

    fn falar(&mut self, texto: String, pose: Pose, aviso: bool, now: Instant) {
        self.fala = Some(FalaAtual {
            texto,
            desde: now,
            pose,
            aviso,
        });
    }

    /// Uma reação (clique, tombo): não interrompe um aviso.
    fn reagir(&mut self, tipo: Fala, pose: Pose, now: Instant) {
        if self.fala.as_ref().is_some_and(|f| f.aviso) {
            return;
        }
        let semente = self.sorte();
        self.falar(falas::fala(tipo, semente).to_string(), pose, false, now);
    }

    fn enfileirar(&mut self, aviso: Aviso, now: Instant) {
        if !self.fala.as_ref().is_some_and(|f| f.aviso) {
            self.falar(aviso.texto, aviso.pose, true, now);
            return;
        }
        self.fila.push_back(aviso);
        if self.fila.len() > FILA_MAX {
            let menor = self
                .fila
                .iter()
                .enumerate()
                .min_by_key(|(_, a)| a.grav)
                .map(|(i, _)| i);
            if let Some(i) = menor {
                self.fila.remove(i);
            }
        }
    }

    /// Um veredito chegou do agente.
    pub fn veredito(
        &mut self,
        nivel: Nivel,
        nome: &str,
        achado: Option<&str>,
        recusado: bool,
        now: Instant,
    ) {
        if self.escondida == EsconderPor::Bloqueio || self.base == Base::Guardada {
            return;
        }
        let tipo = match nivel {
            Nivel::Verde | Nivel::Amarelo if recusado => {
                if self.base == Base::Passeia && self.escondida == EsconderPor::Nada {
                    self.base = Base::Come(now, nome.to_string());
                    self.fala = None;
                    self.alvo_x = None;
                    self.parada = None;
                    self.virada = false;
                }
                return;
            }
            Nivel::Verde => return,
            Nivel::Amarelo => Fala::Atenta,
            Nivel::Vermelho | Nivel::Preto => Fala::Brava,
        };
        let semente = self.sorte();
        let mut texto = falas::fala(tipo, semente).replace("{nome}", nome);
        if let Some(a) = achado.filter(|a| !a.is_empty()) {
            texto = format!("{texto}: {a}");
        }
        let (grav, pose) = match nivel {
            Nivel::Amarelo => (1, Pose::Atenta),
            Nivel::Vermelho => (2, Pose::Brava),
            _ => (3, Pose::Brava),
        };
        let grave = grav >= 2;
        if grave && self.escondida == EsconderPor::TelaCheia {
            // Por cima da tela cheia: no canto de cima, já falando.
            self.falar(texto, pose, true, now);
            self.aviso_ate = Some(now + AVISO_TELA_CHEIA);
            let linhas = self.linhas_balao() as f64;
            self.corpo.pos = (
                (self.saida.0 - TAM.0 - 24.0).max(0.0),
                24.0 + linhas * CELULA.1,
            );
            return;
        }
        if self.escondida == EsconderPor::TelaCheia {
            return;
        }
        if grave && self.base == Base::Passeia {
            self.alvo_x = Some(((self.saida.0 - TAM.0) / 2.0).max(0.0));
            self.parada = None;
        }
        self.enfileirar(Aviso { grav, texto, pose }, now);
    }

    pub fn acao(&mut self, op: PetOp, now: Instant) {
        let guardar = match op {
            PetOp::Guardar => true,
            PetOp::Soltar => false,
            PetOp::Alternar => self.base != Base::Guardada,
        };
        if guardar {
            self.guardar();
        } else if self.base == Base::Guardada {
            self.base = Base::Passeia;
            self.corpo.pos = ((self.saida.0 - TAM.0 - 30.0).max(0.0), self.no_chao());
            self.andar_ate = None;
            self.parada = None;
            self.ultimo = Some(now);
        }
    }

    fn guardar(&mut self) {
        self.base = Base::Guardada;
        self.fala = None;
        self.fila.clear();
        self.apertado = None;
        self.alvo_x = None;
        self.parada = None;
    }

    pub fn esconder(&mut self, por: EsconderPor, now: Instant) {
        if por == self.escondida {
            return;
        }
        self.escondida = por;
        self.aviso_ate = None;
        self.apertado = None;
        if matches!(self.base, Base::Pendurada | Base::Voando) {
            self.base = Base::Passeia;
        }
        match por {
            EsconderPor::Bloqueio => {
                self.fala = None;
                self.fila.clear();
            }
            EsconderPor::TelaCheia => self.fala = None,
            EsconderPor::Nada => {
                self.ultimo = Some(now);
                self.reposicionar();
            }
        }
    }

    /// Joga a vaca de `pos` com `vel`.
    fn jogar(&mut self, pos: (f64, f64), vel: (f64, f64), now: Instant) {
        self.base = Base::Voando;
        self.corpo = Corpo { pos, vel };
        self.ultimo.get_or_insert(now);
    }

    fn parar(&mut self, pose: Pose, ate: Instant) {
        self.parada = Some((pose, ate));
        self.andar_ate = None;
    }

    fn andar(&mut self, ate: Instant) {
        self.parada = None;
        self.andar_ate = Some(ate);
    }

    pub fn press(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        if !self.visivel() || !self.cobre(p) {
            return false;
        }
        self.apertado = Some((p, now));
        self.mouse = Some((p, now));
        self.mouse_vel = (0.0, 0.0);
        self.mouse_acel_x = 0.0;
        true
    }

    /// O mouse andou: `true` se é com a vaca (em cima dela ou segurando).
    pub fn pointer_moved(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        if let Some((q, tq)) = self.mouse {
            let dt = now.saturating_duration_since(tq).as_secs_f64().max(0.001);
            let inst = ((p.x - q.x) / dt, (p.y - q.y) / dt);
            self.mouse_acel_x = (inst.0 - self.mouse_vel.0) / dt;
            self.mouse_vel = (
                0.5 * self.mouse_vel.0 + 0.5 * inst.0,
                0.5 * self.mouse_vel.1 + 0.5 * inst.1,
            );
        }
        self.mouse = Some((p, now));
        if let Some((q, _)) = self.apertado {
            if self.base != Base::Pendurada && (p.x - q.x).hypot(p.y - q.y) > ARRASTO_MIN {
                self.pega = (q.x - self.corpo.pos.0, q.y - self.corpo.pos.1);
                self.base = Base::Pendurada;
                self.pend = Pendulo::default();
                self.alvo_x = None;
                self.parada = None;
                self.fala = self.fala.take().filter(|f| f.aviso);
                self.reagir(Fala::MeSolta, Pose::Pendurada(0.0), now);
            }
        }
        if self.base == Base::Pendurada {
            self.corpo.pos = (p.x - self.pega.0, p.y - self.pega.1);
            return true;
        }
        self.cobre(p)
    }

    pub fn release(&mut self, p: Point<f64, Logical>, now: Instant) -> bool {
        let apertado = self.apertado.take();
        if self.base == Base::Pendurada {
            if self.alca.is_some_and(|r| r.contem((p.x, p.y))) {
                self.guardar();
                return true;
            }
            let vel = (
                self.mouse_vel.0.clamp(-4000.0, 4000.0),
                self.mouse_vel.1.clamp(-4000.0, 4000.0),
            );
            self.jogar(self.corpo.pos, vel, now);
            return true;
        }
        if apertado.is_some() {
            self.reagir(Fala::Reclama, Pose::Brava, now);
            self.fala = self.fala.take().map(|mut f| {
                if !f.aviso {
                    f.pose = Pose::Parada;
                }
                f
            });
            return true;
        }
        false
    }

    /// Anda o tempo. `true` se o desenho mudou.
    pub fn tick(&mut self, now: Instant) -> bool {
        let dt = self
            .ultimo
            .map_or(0.0, |u| now.saturating_duration_since(u).as_secs_f64())
            .min(0.1);
        self.ultimo = Some(now);
        self.agora = Some(now);
        self.fase += dt;
        if self.escondida == EsconderPor::Bloqueio {
            return self.mudou();
        }
        if self.aviso_ate.is_some_and(|ate| now >= ate) {
            self.aviso_ate = None;
            self.fala = None;
        }
        self.tick_fala(now);
        if self.escondida == EsconderPor::TelaCheia {
            return self.mudou();
        }
        match self.base.clone() {
            Base::Guardada => {}
            Base::Pendurada => {
                balancar(&mut self.pend, self.mouse_acel_x, dt);
                self.mouse_acel_x *= 0.5;
            }
            Base::Voando => self.tick_voo(dt, now),
            Base::Tonta(ate) => {
                if now >= ate {
                    self.base = Base::Passeia;
                    self.corpo.pos.1 = self.no_chao();
                }
            }
            Base::Come(desde, nome) => {
                if now.saturating_duration_since(desde) >= COME + ARROTA {
                    self.base = Base::Passeia;
                    let semente = self.sorte();
                    let texto = falas::fala(Fala::Comeu, semente).replace("{nome}", &nome);
                    self.falar(texto, Pose::Feliz, false, now);
                }
            }
            Base::Passeia => self.tick_passeio(dt, now),
        }
        self.mudou()
    }

    fn tick_fala(&mut self, now: Instant) {
        let acabou = self.fala.as_ref().is_some_and(|f| {
            let tempo = f.texto.chars().count() as f64 / CPS;
            now.saturating_duration_since(f.desde) >= Duration::from_secs_f64(tempo) + FALA_FICA
        });
        if !acabou || self.aviso_ate.is_some() {
            return;
        }
        self.fala = None;
        let proximo = self
            .fila
            .iter()
            .enumerate()
            .max_by_key(|(i, a)| (a.grav, std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        if let Some(a) = proximo.and_then(|i| self.fila.remove(i)) {
            self.falar(a.texto, a.pose, true, now);
        }
    }

    fn tick_voo(&mut self, dt: f64, now: Instant) {
        let mut resto = dt;
        while resto > 0.0 {
            let passo = resto.min(1.0 / 120.0);
            resto -= passo;
            let chao = self.chao();
            let batida = cair(&mut self.corpo, passo, chao, self.saida.0, TAM);
            if batida.is_some_and(|b| b > TOMBO_FORTE) {
                self.base = Base::Tonta(now + TONTA);
                self.corpo.vel = (0.0, 0.0);
                self.corpo.pos.1 = self.no_chao();
                self.fala = self.fala.take().filter(|f| f.aviso);
                self.reagir(Fala::Tombo, Pose::Tonta, now);
                return;
            }
            if batida.is_some() && self.corpo.vel.0.abs() < 30.0 && self.corpo.vel.1 == 0.0 {
                self.base = Base::Passeia;
                self.andar_ate = None;
                return;
            }
        }
    }

    fn tick_passeio(&mut self, dt: f64, now: Instant) {
        self.corpo.pos.1 = self.no_chao();
        let direita = (self.saida.0 - TAM.0).max(0.0);
        if let Some(alvo) = self.alvo_x {
            let falta = alvo - self.corpo.pos.0;
            self.virada = falta > 0.0;
            let passo = CORRER * dt;
            if falta.abs() <= passo {
                self.corpo.pos.0 = alvo;
                self.alvo_x = None;
                self.parar(Pose::Brava, now + BRAVA_PARADA);
            } else {
                self.corpo.pos.0 += passo * falta.signum();
            }
            return;
        }
        if self.fala.is_some() {
            return;
        }
        if let Some((_, ate)) = self.parada {
            if now >= ate {
                let d = self.entre(4000, 10_000);
                self.andar(now + d);
                if self.sorte().is_multiple_of(2) {
                    self.virada = !self.virada;
                }
            }
            return;
        }
        let ate = match self.andar_ate {
            Some(ate) => ate,
            None => {
                let d = self.entre(4000, 10_000);
                self.andar_ate = Some(now + d);
                now + d
            }
        };
        if now >= ate {
            let pose = match self.sorte() % 4 {
                0 => Pose::Senta,
                1 => Pose::Mastiga,
                2 => Pose::Pisca,
                _ => Pose::Parada,
            };
            let d = self.entre(2000, 5000);
            self.parar(pose, now + d);
            self.paradas += 1;
            if self.paradas.is_multiple_of(5) {
                let semente = self.sorte();
                self.falar(
                    falas::fala(Fala::Toa, semente).to_string(),
                    Pose::Parada,
                    false,
                    now,
                );
            }
            return;
        }
        let dir = if self.virada { 1.0 } else { -1.0 };
        self.corpo.pos.0 += dir * ANDAR * dt;
        if self.corpo.pos.0 <= 0.0 {
            self.corpo.pos.0 = 0.0;
            self.virada = true;
        } else if self.corpo.pos.0 >= direita {
            self.corpo.pos.0 = direita;
            self.virada = false;
        }
    }

    fn mudou(&mut self) -> bool {
        // Escondida, nada aparece: nada muda na tela.
        let marca: Marca = if !self.visivel() {
            (0, 0, String::new(), 0, false, false)
        } else {
            (
                self.corpo.pos.0.round() as i64,
                self.corpo.pos.1.round() as i64,
                format!("{:?}", self.pose()),
                self.digitados().min(10_000),
                self.visivel(),
                self.virada,
            )
        };
        let mudou = self.marca.as_ref() != Some(&marca);
        self.marca = Some(marca);
        mudou
    }

    /// Quando acordar sem nenhum evento.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        if !self.visivel() {
            return None;
        }
        match self.base {
            Base::Guardada => return None,
            Base::Pendurada | Base::Voando => return Some(QUADRO_FISICA),
            Base::Tonta(_) | Base::Come(..) => return Some(QUADRO),
            Base::Passeia => {}
        }
        if let Some(f) = &self.fala {
            if self.digitados() < f.texto.chars().count() || self.alvo_x.is_some() {
                return Some(QUADRO);
            }
            let tempo = Duration::from_secs_f64(f.texto.chars().count() as f64 / CPS);
            let fim = f.desde + tempo + FALA_FICA;
            return Some(fim.saturating_duration_since(now).max(QUADRO));
        }
        if self.escondida == EsconderPor::TelaCheia {
            return self.aviso_ate.map(|ate| ate.saturating_duration_since(now));
        }
        if self.alvo_x.is_some() {
            return Some(QUADRO);
        }
        match self.parada {
            Some((Pose::Mastiga, _)) => Some(QUADRO),
            Some((_, ate)) => Some(ate.saturating_duration_since(now)),
            None => Some(QUADRO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::utils::{Logical, Point};
    use std::time::{Duration, Instant};

    fn pet() -> Pet {
        let mut p = Pet::com_semente(7);
        p.set_output(1366, 768);
        p
    }

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    fn pt(x: f64, y: f64) -> Point<f64, Logical> {
        Point::from((x, y))
    }

    /// O centro da primeira célula da vaca (não do balão).
    fn na_vaca(p: &Pet) -> Point<f64, Logical> {
        let (ox, oy) = p.origem();
        let (col, lin, ..) = p
            .celulas()
            .into_iter()
            .find(|(_, _, _, tinta)| *tinta == Tinta::Vaca)
            .expect("a vaca aparece");
        pt(
            ox + (f64::from(col) + 0.5) * CELULA.0,
            oy + (f64::from(lin) + 0.5) * CELULA.1,
        )
    }

    fn correr(p: &mut Pet, t: Instant, de: u64, ate: u64) {
        let mut i = de;
        while i <= ate {
            p.tick(ms(t, i));
            i += 16;
        }
    }

    fn e_do_banco(tipo: Fala, texto: &str) -> bool {
        (0..64).any(|s| falas::fala(tipo, s) == texto)
    }

    #[test]
    fn comeca_passeando_no_chao() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        assert_eq!(p.estado(), Estado::Passeia);
        assert!((p.corpo.pos.1 + TAM.1 - 768.0).abs() < 0.5);
    }

    #[test]
    fn clique_reclama() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        let c = na_vaca(&p);
        assert!(p.press(c, t));
        assert!(p.release(c, ms(t, 50)));
        p.tick(ms(t, 60));
        assert_eq!(p.estado(), Estado::Fala);
        assert!(e_do_banco(Fala::Reclama, p.fala_texto().expect("falando")));
    }

    #[test]
    fn segurar_e_arrastar_pendura() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        let c = na_vaca(&p);
        assert!(p.press(c, t));
        p.pointer_moved(pt(c.x + 30.0, c.y), ms(t, 16));
        assert_eq!(p.estado(), Estado::Pendurada);
        assert!(e_do_banco(Fala::MeSolta, p.fala_texto().expect("gritando")));
        let mut x = c.x + 30.0;
        for i in 2..8 {
            x += 24.0;
            p.pointer_moved(pt(x, c.y - 200.0), ms(t, i * 16));
            p.tick(ms(t, i * 16));
        }
        assert!(p.release(pt(x, c.y - 200.0), ms(t, 8 * 16)));
        assert_eq!(p.estado(), Estado::Voando);
        assert!(p.corpo.vel.0 > 500.0, "{:?}", p.corpo.vel);
    }

    #[test]
    fn tombo_forte_fica_tonta() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.jogar((600.0, 768.0 - TAM.1 - 400.0), (0.0, 0.0), t);
        correr(&mut p, t, 16, 800);
        assert_eq!(p.estado(), Estado::Tonta);
        assert_eq!(p.pose(), Pose::Tonta);
        correr(&mut p, t, 816, 3000);
        assert!(matches!(p.estado(), Estado::Passeia | Estado::Fala));
    }

    #[test]
    fn clique_fora_nao_e_dela() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        let c = na_vaca(&p);
        p.press(c, t);
        p.release(c, ms(t, 30));
        p.tick(ms(t, 40));
        // A primeira célula do balão (coluna 0, linha 0) é espaço.
        let (ox, oy) = p.origem();
        let vazio = pt(ox + CELULA.0 / 2.0, oy + CELULA.1 / 2.0);
        assert!(!p.cobre(vazio));
        assert!(!p.press(vazio, ms(t, 100)));
        assert!(!p.press(pt(5.0, 5.0), ms(t, 100)));
    }

    #[test]
    fn vermelho_fica_brava() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.veredito(
            Nivel::Vermelho,
            "miner.sh",
            Some("minera bitcoin"),
            false,
            t,
        );
        p.tick(ms(t, 16));
        assert_eq!(p.pose(), Pose::Brava);
        let texto = p.fala_texto().expect("brava fala");
        assert!(
            texto.contains("miner.sh") && texto.contains("minera bitcoin"),
            "{texto}"
        );
        // Corre para o meio.
        correr(&mut p, t, 32, 8000);
        let meio = (1366.0 - TAM.0) / 2.0;
        assert!((p.corpo.pos.0 - meio).abs() < 20.0, "{:?}", p.corpo.pos);
    }

    #[test]
    fn amarelo_fica_atenta() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.veredito(Nivel::Amarelo, "build.sh", None, false, t);
        p.tick(ms(t, 16));
        assert_eq!(p.pose(), Pose::Atenta);
        assert!(p.fala_texto().expect("atenta fala").contains("build.sh"));
    }

    #[test]
    fn bloqueado_come() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.veredito(Nivel::Verde, "x.sh", None, true, t);
        p.tick(ms(t, 16));
        assert_eq!(p.estado(), Estado::Come);
        assert!(p.celulas().iter().any(|c| c.3 == Tinta::Virus));
        p.tick(ms(t, 1200));
        assert_eq!(p.pose(), Pose::Arrota);
        p.tick(ms(t, 1600));
        assert_eq!(p.estado(), Estado::Fala);
        assert!(p.fala_texto().expect("fala").contains("x.sh"));
    }

    #[test]
    fn verde_sem_bloqueio_nao_fala() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.veredito(Nivel::Verde, "ok.txt", None, false, t);
        p.tick(ms(t, 16));
        assert_eq!(p.fala_texto(), None);
    }

    #[test]
    fn fila_limitada() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        for i in 0..10 {
            p.veredito(Nivel::Vermelho, &format!("v{i}.sh"), None, false, t);
        }
        p.veredito(Nivel::Preto, "pior.sh", None, false, t);
        assert!(p.fila.len() <= 3);
        assert!(
            p.fila.iter().any(|a| a.texto.contains("pior.sh")),
            "o mais grave fica"
        );
    }

    #[test]
    fn guardada_dorme() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.acao(PetOp::Guardar, t);
        assert_eq!(p.estado(), Estado::Guardada);
        assert!(p.celulas().is_empty());
        assert_eq!(p.next_wake(t), None);
        p.veredito(Nivel::Preto, "r.sh", None, false, t);
        assert!(p.celulas().is_empty(), "guardada não aparece");
        p.acao(PetOp::Soltar, t);
        assert_eq!(p.estado(), Estado::Passeia);
        p.acao(PetOp::Alternar, t);
        assert_eq!(p.estado(), Estado::Guardada);
    }

    #[test]
    fn solta_na_alca_guarda() {
        let mut p = pet();
        let t = Instant::now();
        p.set_alca(Rect::new(1352.0, 345.0, 14.0, 78.0));
        p.tick(t);
        let c = na_vaca(&p);
        p.press(c, t);
        p.pointer_moved(pt(c.x + 40.0, c.y), ms(t, 16));
        p.pointer_moved(pt(1359.0, 384.0), ms(t, 32));
        assert!(p.release(pt(1359.0, 384.0), ms(t, 48)));
        assert_eq!(p.estado(), Estado::Guardada);
    }

    #[test]
    fn tela_cheia_some_mas_avisa() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.esconder(EsconderPor::TelaCheia, t);
        assert!(p.celulas().is_empty());
        assert_eq!(p.next_wake(t), None);
        p.veredito(Nivel::Preto, "r.sh", None, false, t);
        p.tick(ms(t, 16));
        assert!(!p.celulas().is_empty());
        let (ox, oy) = p.origem();
        assert!(
            ox > 1366.0 / 2.0 && oy < 768.0 / 2.0,
            "canto de cima: {ox} {oy}"
        );
        correr(&mut p, t, 32, 6600);
        assert!(p.celulas().is_empty());
        p.esconder(EsconderPor::Nada, ms(t, 7000));
        p.tick(ms(t, 7016));
        assert!(!p.celulas().is_empty());
        assert!((p.corpo.pos.1 + TAM.1 - 768.0).abs() < 0.5, "volta ao chão");
    }

    #[test]
    fn bloqueio_some_sempre() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.esconder(EsconderPor::Bloqueio, t);
        p.veredito(Nivel::Preto, "r.sh", None, false, t);
        p.tick(ms(t, 16));
        assert!(p.celulas().is_empty());
        assert_eq!(p.next_wake(t), None);
        assert!(!p.press(pt(683.0, 700.0), t));
    }

    #[test]
    fn sentada_dorme() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.parar(Pose::Senta, ms(t, 3000));
        let espera = p.next_wake(t).expect("acorda para passear");
        assert!(espera >= Duration::from_millis(2900), "{espera:?}");
    }

    #[test]
    fn andando_acorda_em_ritmo_de_quadro() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.andar(ms(t, 5000));
        assert_eq!(p.next_wake(t), Some(QUADRO));
    }

    #[test]
    fn saida_menor_reposiciona() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        p.corpo.pos.0 = 1300.0;
        p.set_output(800, 600);
        assert!(p.corpo.pos.0 <= 800.0 - TAM.0);
        assert!((p.corpo.pos.1 + TAM.1 - 600.0).abs() < 0.5);
    }
}

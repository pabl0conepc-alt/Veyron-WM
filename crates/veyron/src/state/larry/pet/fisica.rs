//! A física da vaca: queda com quique e o balanço pendurada no mouse.

/// Gravidade, em px/s².
const GRAVIDADE: f64 = 2200.0;
/// Quanto da velocidade volta ao bater no chão e nas paredes.
const QUIQUE_CHAO: f64 = 0.35;
const QUIQUE_PAREDE: f64 = 0.6;
/// O chão freia o deslize a cada contato.
const ATRITO: f64 = 0.85;
/// Abaixo disso o quique para.
const PARADA: f64 = 60.0;

/// Posição (canto de cima, à esquerda) e velocidade, em px e px/s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corpo {
    pub pos: (f64, f64),
    pub vel: (f64, f64),
}

/// Um passo de queda livre dentro da tela. Devolve a velocidade com que
/// bateu no chão, se bateu.
pub fn cair(c: &mut Corpo, dt: f64, chao: f64, largura: f64, tam: (f64, f64)) -> Option<f64> {
    c.vel.1 += GRAVIDADE * dt;
    c.pos.0 += c.vel.0 * dt;
    c.pos.1 += c.vel.1 * dt;
    let direita = (largura - tam.0).max(0.0);
    if c.pos.0 < 0.0 {
        c.pos.0 = 0.0;
        c.vel.0 = c.vel.0.abs() * QUIQUE_PAREDE;
    } else if c.pos.0 > direita {
        c.pos.0 = direita;
        c.vel.0 = -c.vel.0.abs() * QUIQUE_PAREDE;
    }
    if c.pos.1 < 0.0 {
        c.pos.1 = 0.0;
        c.vel.1 = c.vel.1.abs() * QUIQUE_PAREDE;
    }
    let fundo = (chao - tam.1).max(0.0);
    if c.pos.1 < fundo || c.vel.1 < 0.0 {
        return None;
    }
    c.pos.1 = fundo;
    let batida = c.vel.1;
    c.vel.1 = if batida * QUIQUE_CHAO < PARADA {
        0.0
    } else {
        -batida * QUIQUE_CHAO
    };
    c.vel.0 *= ATRITO;
    if c.vel.0.abs() < 1.0 {
        c.vel.0 = 0.0;
    }
    Some(batida)
}

/// A vaca pendurada balança como pêndulo.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pendulo {
    pub ang: f32,
    pub vel: f32,
}

/// O maior ângulo, em radianos.
const ANG_MAX: f32 = 1.2;

/// Um passo do pêndulo; o mouse acelerando para um lado joga a vaca para o
/// outro.
pub fn balancar(p: &mut Pendulo, acel_mouse_x: f64, dt: f64) {
    let dt = dt as f32;
    let empurrao = -(acel_mouse_x as f32) * 0.004;
    let acel = -25.0 * p.ang.sin() - 3.0 * p.vel + empurrao;
    p.vel += acel * dt;
    p.ang += p.vel * dt;
    if p.ang.abs() > ANG_MAX {
        p.ang = p.ang.clamp(-ANG_MAX, ANG_MAX);
        p.vel = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAM: (f64, f64) = (153.0, 90.0);

    #[test]
    fn cai_e_para_no_chao() {
        let mut c = Corpo {
            pos: (300.0, 0.0),
            vel: (200.0, 0.0),
        };
        for _ in 0..180 {
            cair(&mut c, 1.0 / 60.0, 700.0, 1366.0, TAM);
        }
        assert!(
            (c.pos.1 + TAM.1 - 700.0).abs() < 0.5,
            "no chão: {:?}",
            c.pos
        );
        assert!(
            c.vel.0.abs() < 1.0 && c.vel.1.abs() < 1.0,
            "parada: {:?}",
            c.vel
        );
    }

    #[test]
    fn jogada_para_fora_volta() {
        let mut c = Corpo {
            pos: (600.0, 300.0),
            vel: (9000.0, -3000.0),
        };
        for _ in 0..120 {
            cair(&mut c, 1.0 / 60.0, 700.0, 1366.0, TAM);
            assert!(c.pos.0 >= 0.0 && c.pos.0 <= 1366.0 - TAM.0, "{:?}", c.pos);
            assert!(c.pos.1 >= 0.0, "{:?}", c.pos);
        }
    }

    #[test]
    fn pendulo_amortece() {
        let mut p = Pendulo { ang: 1.0, vel: 0.0 };
        for _ in 0..240 {
            balancar(&mut p, 0.0, 1.0 / 60.0);
        }
        assert!(p.ang.abs() < 0.05, "{}", p.ang);
    }

    #[test]
    fn pendulo_tem_limite() {
        let mut p = Pendulo { ang: 0.0, vel: 0.0 };
        for _ in 0..60 {
            balancar(&mut p, 900_000.0, 1.0 / 60.0);
            assert!(p.ang.abs() <= 1.2);
        }
    }
}

//! A conversa com o `larry agente` pelo socket. Roda inteira fora da thread
//! do compositor: uma thread fica assinando os eventos (e reconecta sozinha),
//! outra manda os pedidos sem resposta, e cada pedido com resposta ganha a
//! sua. Tudo chega ao loop do Veyron por um canal.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

/// Linha do agente maior que isto é descartada.
const MAX_LINHA: usize = 1 << 20;
/// Espera entre tentativas de reconectar.
const RECONECTAR: Duration = Duration::from_secs(3);
/// Quanto um pedido com resposta espera.
const ESPERA_PEDIDO: Duration = Duration::from_secs(5);

/// O que chega do agente ao loop do Veyron.
#[derive(Debug)]
pub enum DoAgente {
    /// A foto inteira do estado, ao (re)conectar.
    Foto(Value),
    /// Um evento novo (veredito, chat, pendente, resolvido, modelo).
    Evento(Value),
    /// A assinatura caiu (o agente parou); tenta de novo sozinha.
    Caiu,
    /// A resposta de [`Agente::pedir`], ou `None` se o agente não respondeu.
    Resposta { id: u64, v: Option<Value> },
}

/// Para onde as threads mandam o que chega (o canal do calloop no Veyron,
/// um `mpsc` nos testes). `false` quando o outro lado acabou.
pub trait Saida: Send + 'static {
    fn enviar(&self, m: DoAgente) -> bool;
}

impl Saida for calloop::channel::Sender<DoAgente> {
    fn enviar(&self, m: DoAgente) -> bool {
        self.send(m).is_ok()
    }
}

impl Saida for mpsc::Sender<DoAgente> {
    fn enviar(&self, m: DoAgente) -> bool {
        self.send(m).is_ok()
    }
}

/// O socket do agente: `LARRY_SOCKET` (o mesmo nome que o Larry usa), senão
/// `$XDG_RUNTIME_DIR/larry.sock`.
pub fn caminho() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LARRY_SOCKET") {
        return Some(p.into());
    }
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("larry.sock"))
}

/// A ponta da barra na conversa com o agente.
pub struct Agente {
    caminho: PathBuf,
    saida: std::sync::Arc<dyn Fn(DoAgente) -> bool + Send + Sync>,
    mandados: mpsc::Sender<Value>,
    proximo: AtomicU64,
}

impl std::fmt::Debug for Agente {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agente")
            .field("caminho", &self.caminho)
            .finish()
    }
}

impl Agente {
    /// Começa a assinar no caminho de sempre; `None` sem `XDG_RUNTIME_DIR`.
    pub fn iniciar(saida: impl Saida + Clone) -> Option<Agente> {
        Some(Agente::iniciar_em(caminho()?, saida))
    }

    pub fn iniciar_em(caminho: PathBuf, saida: impl Saida + Clone) -> Agente {
        let s = saida.clone();
        let p = caminho.clone();
        let _ = std::thread::Builder::new()
            .name("larry-assinatura".into())
            .spawn(move || assinar(&p, &s));
        let (mandados, fila) = mpsc::channel::<Value>();
        let p = caminho.clone();
        let _ = std::thread::Builder::new()
            .name("larry-mandar".into())
            .spawn(move || {
                for v in fila {
                    if let Ok(mut c) = UnixStream::connect(&p) {
                        let _ = c.set_write_timeout(Some(ESPERA_PEDIDO));
                        let _ = c.write_all(format!("{v}\n").as_bytes());
                    }
                }
            });
        let saida = std::sync::Mutex::new(saida);
        Agente {
            caminho,
            saida: std::sync::Arc::new(move |m| saida.lock().map(|s| s.enviar(m)).unwrap_or(false)),
            mandados,
            proximo: AtomicU64::new(1),
        }
    }

    /// Pedido sem resposta (chat, aprovar).
    pub fn mandar(&self, v: Value) {
        let _ = self.mandados.send(v);
    }

    /// Pedido com resposta. Volta na hora; a resposta chega depois como
    /// [`DoAgente::Resposta`] com o mesmo número.
    pub fn pedir(&self, v: Value) -> u64 {
        let id = self.proximo.fetch_add(1, Ordering::Relaxed);
        let p = self.caminho.clone();
        let saida = self.saida.clone();
        let _ = std::thread::Builder::new()
            .name("larry-pedido".into())
            .spawn(move || {
                saida(DoAgente::Resposta {
                    id,
                    v: pedir(&p, &v),
                });
            });
        id
    }
}

fn pedir(p: &PathBuf, v: &Value) -> Option<Value> {
    let c = UnixStream::connect(p).ok()?;
    c.set_read_timeout(Some(ESPERA_PEDIDO)).ok()?;
    c.set_write_timeout(Some(ESPERA_PEDIDO)).ok()?;
    (&c).write_all(format!("{v}\n").as_bytes()).ok()?;
    let mut r = BufReader::new(c);
    let linha = ler_linha(&mut r).ok()??;
    serde_json::from_slice(&linha).ok()
}

/// Assina para sempre (até o Veyron fechar o canal), reconectando a cada 3 s.
fn assinar(p: &PathBuf, saida: &impl Saida) {
    loop {
        let mut conectou = false;
        let c = UnixStream::connect(p)
            .ok()
            .filter(|c| (&*c).write_all(b"{\"tipo\":\"assinar\"}\n").is_ok());
        if let Some(c) = c {
            let mut r = BufReader::new(c);
            while let Ok(Some(linha)) = ler_linha(&mut r) {
                let Ok(v) = serde_json::from_slice::<Value>(&linha) else {
                    continue;
                };
                let m = if conectou {
                    DoAgente::Evento(v)
                } else {
                    DoAgente::Foto(v)
                };
                conectou = true;
                if !saida.enviar(m) {
                    return;
                }
            }
        }
        if conectou && !saida.enviar(DoAgente::Caiu) {
            return;
        }
        std::thread::sleep(RECONECTAR);
    }
}

/// Uma linha sem o `\n`; uma linha maior que [`MAX_LINHA`] vira vazia (e é
/// descartada por não ser JSON). `Ok(None)` no fim.
fn ler_linha(r: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut linha = Vec::new();
    let n = r
        .by_ref()
        .take(MAX_LINHA as u64 + 1)
        .read_until(b'\n', &mut linha)?;
    if n == 0 {
        return Ok(None);
    }
    if linha.last() == Some(&b'\n') {
        linha.pop();
        return Ok(Some(linha));
    }
    if linha.len() <= MAX_LINHA {
        // Fim sem `\n`.
        return Ok(Some(linha));
    }
    // Grande demais: joga fora até o fim da linha.
    let mut lixo = Vec::new();
    loop {
        lixo.clear();
        let n = r.by_ref().take(64 * 1024).read_until(b'\n', &mut lixo)?;
        if n == 0 || lixo.last() == Some(&b'\n') {
            return Ok(Some(Vec::new()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Uma pasta só deste teste.
    fn pasta(nome: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("veyron-larry-{}-{nome}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("pasta");
        p
    }

    fn proximo(rx: &mpsc::Receiver<DoAgente>, ate: Duration) -> DoAgente {
        rx.recv_timeout(ate).expect("nada chegou")
    }

    /// Um agente falso: aceita a assinatura, manda a foto e as linhas dadas.
    fn falso(l: &UnixListener, linhas: &[Value]) -> std::os::unix::net::UnixStream {
        let (mut c, _) = l.accept().expect("aceita");
        let mut pedido = String::new();
        BufReader::new(c.try_clone().expect("clone"))
            .read_line(&mut pedido)
            .expect("lê");
        assert!(pedido.contains("assinar"), "pediu {pedido}");
        for v in linhas {
            writeln!(c, "{v}").expect("escreve");
        }
        c
    }

    #[test]
    fn recebe_foto_e_eventos() {
        let p = pasta("foto").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, rx) = mpsc::channel();
        let _a = Agente::iniciar_em(p, tx);
        let _c = falso(
            &l,
            &[
                json!({"tipo": "estado"}),
                json!({"tipo": "chat", "quem": "larry", "texto": "a"}),
                json!({"tipo": "modelo", "modelo": "m"}),
            ],
        );
        let s = Duration::from_secs(3);
        assert!(matches!(proximo(&rx, s), DoAgente::Foto(_)));
        assert!(matches!(proximo(&rx, s), DoAgente::Evento(v) if v["tipo"] == "chat"));
        assert!(matches!(proximo(&rx, s), DoAgente::Evento(v) if v["tipo"] == "modelo"));
    }

    #[test]
    fn reconecta_quando_o_agente_volta() {
        let p = pasta("volta").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, rx) = mpsc::channel();
        let _a = Agente::iniciar_em(p.clone(), tx);
        let c = falso(&l, &[json!({"tipo": "estado"})]);
        assert!(matches!(
            proximo(&rx, Duration::from_secs(3)),
            DoAgente::Foto(_)
        ));
        // O agente morre.
        drop(c);
        drop(l);
        std::fs::remove_file(&p).expect("rm");
        assert!(matches!(
            proximo(&rx, Duration::from_secs(3)),
            DoAgente::Caiu
        ));
        // E volta no mesmo caminho.
        let l = UnixListener::bind(&p).expect("bind de novo");
        let t = Instant::now();
        let _c = falso(&l, &[json!({"tipo": "estado", "modelo": "de volta"})]);
        match proximo(&rx, Duration::from_secs(5)) {
            DoAgente::Foto(v) => assert_eq!(v["modelo"], "de volta"),
            _ => panic!("esperava a foto"),
        }
        assert!(t.elapsed() <= Duration::from_secs(4), "{:?}", t.elapsed());
    }

    #[test]
    fn pedido_sem_resposta_nao_trava() {
        let p = pasta("mudo").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, rx) = mpsc::channel();
        let a = Agente::iniciar_em(p, tx);
        // A assinatura é aceita e fica parada; o pedido também.
        let _assinatura = l.accept().expect("assinatura");
        let t = Instant::now();
        let id = a.pedir(json!({"tipo": "config"}));
        assert!(t.elapsed() < Duration::from_millis(50), "pedir bloqueou");
        let _pedido = l.accept().expect("pedido");
        match proximo(&rx, Duration::from_secs(7)) {
            DoAgente::Resposta { id: r, v } => {
                assert_eq!(r, id);
                assert!(v.is_none());
            }
            _ => panic!("esperava a resposta vazia"),
        }
        let e = t.elapsed();
        assert!(
            e >= Duration::from_millis(4500) && e <= Duration::from_secs(6),
            "{e:?}"
        );
    }

    #[test]
    fn pedido_com_resposta() {
        let p = pasta("responde").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, rx) = mpsc::channel();
        let a = Agente::iniciar_em(p, tx);
        let _assinatura = l.accept().expect("assinatura");
        let id = a.pedir(json!({"tipo": "config"}));
        let (mut c, _) = l.accept().expect("pedido");
        let mut linha = String::new();
        BufReader::new(c.try_clone().expect("clone"))
            .read_line(&mut linha)
            .expect("lê");
        assert!(linha.contains("\"config\""));
        writeln!(c, "{}", json!({"tipo": "config", "ok": true})).expect("escreve");
        match proximo(&rx, Duration::from_secs(3)) {
            DoAgente::Resposta { id: r, v } => {
                assert_eq!(r, id);
                assert_eq!(v.expect("resposta")["ok"], true);
            }
            _ => panic!("esperava a resposta"),
        }
    }

    #[test]
    fn mandar_chega_ao_agente() {
        let p = pasta("manda").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, _rx) = mpsc::channel();
        let a = Agente::iniciar_em(p, tx);
        let _assinatura = l.accept().expect("assinatura");
        a.mandar(json!({"tipo": "chat", "texto": "oi"}));
        let (c, _) = l.accept().expect("mandado");
        let mut linha = String::new();
        BufReader::new(c).read_line(&mut linha).expect("lê");
        let v: Value = serde_json::from_str(&linha).expect("json");
        assert_eq!(v, json!({"tipo": "chat", "texto": "oi"}));
    }

    #[test]
    fn linha_gigante_descartada() {
        let p = pasta("gigante").join("larry.sock");
        let l = UnixListener::bind(&p).expect("bind");
        let (tx, rx) = mpsc::channel();
        let _a = Agente::iniciar_em(p, tx);
        let mut c = falso(&l, &[]);
        c.write_all(&vec![b'x'; 2 << 20]).expect("lixo");
        c.write_all(b"\n").expect("fim do lixo");
        writeln!(c, "{}", json!({"tipo": "estado", "modelo": "ok"})).expect("foto");
        match proximo(&rx, Duration::from_secs(5)) {
            DoAgente::Foto(v) => assert_eq!(v["modelo"], "ok"),
            _ => panic!("esperava só a foto"),
        }
    }
}

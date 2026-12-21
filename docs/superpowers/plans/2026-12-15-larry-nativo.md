# Larry dentro do Veyron — plano de implementação

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a barra do Larry passa a ser desenhada e controlada pelo próprio Veyron, sem processo GTK, conversando com o `larry agente` pelo socket.

**Architecture:** módulo `state/larry/` atrás da feature `larry`, no mesmo formato de `Orb`/`Glass`. O estado da barra e o desenho em `Canvas` ficam na thread do compositor. A conversa com o agente roda em duas threads que falam com o loop por `calloop::channel`. O `State` encaminha ponteiro, roda, teclas e ações para a barra antes do shell.

**Tech Stack:** Rust, Smithay 0.7 (vendored), calloop, serde_json, `crate::ui::Canvas` e o atlas de fonte do Veyron.

**Spec:** `docs/superpowers/specs/2026-12-15-larry-nativo-design.md`

## Global Constraints

- Só na edição completa. Feature `larry` no `default`, com `larry = ["orb-shell"]`. A lite (`--no-default-features`) compila sem nada da barra.
- A thread do compositor nunca lê nem escreve no socket do agente.
- Socket: `$XDG_RUNTIME_DIR/larry.sock`, JSON por linha. A variável `LARRY_SOCK` sobrepõe o caminho (testes).
- Protocolo existente do agente:
  - pedidos: `{"tipo":"assinar"}`, `{"tipo":"chat","texto":…}`, `{"tipo":"aprovar","id":…,"sim":…}`, `{"tipo":"config"}`, `{"tipo":"config_gravar","config":…}`;
  - eventos: a primeira linha do `assinar` é a foto do estado; depois vêm eventos com `tipo` em `veredito | chat | pendente | resolvido | modelo`.
  - Ver `~/anexo 1/Shooter/crates/agent/src/servidor.rs` e `estado.rs`.
- Medidas:
  - visão normal: 304 px de largura;
  - painel: 480 × min(540, 80 % da altura da tela);
  - peça: raio 20 e curva côncava 14;
  - alça: 14 × 78, traço de repouso 6 px, 11 px no hover;
  - tempos: hover 500 ms para abrir, 350 ms para fechar com o mouse fora, abrir 280 ms, fechar 170 ms;
  - a partir das 5 últimas verificações, até 6 linhas / 300 caracteres antes de "Mostrar tudo".
- Linha do agente maior que 1 MiB ou JSON inválido: descarta.
- Colar: no máximo 64 KiB; timeout de 1 s.
- Cores só de `Colors::from_palette` (`state/menu.rs`). Os textos da interface são os da barra GTK atual (`~/anexo 1/Shooter/crates/barra/src/main.rs`).
- CI: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo clippy -p veyron-core -p veyron --no-default-features --all-targets --locked -- -D warnings` e `cargo fmt --all -- --check`. Build com `-j2`.
- Commits terminam com `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Sem push.

## Review Focus

1. Agente parado, morto ou reiniciado com a barra aberta: a barra mostra "O agente está parado…", reconecta sozinha em ≤ 3 s e nunca congela. Teste em Task 3 (`reconecta_quando_o_agente_volta`).
2. Agente que responde devagar ou nunca (pedido de config sem resposta): a interface segue respondendo e o pedido vira "Não salvou: agente parado" depois de 5 s. Teste em Task 3 (`pedido_sem_resposta_nao_trava`).
3. Tela fullscreen ou bloqueio de tela: a barra some atrás do bloqueio, não pega teclas nem cliques com a tela bloqueada, e a alça não fica por cima de um vídeo fullscreen. Teste em Task 7 (`bloqueio_esconde_a_barra`).
4. Texto do agente com caracteres fora do atlas (emoji, CJK): desenha o resto, sem pânico. Teste em Task 6 (`texto_fora_do_atlas_nao_quebra`).
5. Clique fora com a barra aberta por clique: fecha e não chega à janela de baixo; aberta por hover, o clique fora vai para a janela normalmente. Teste em Task 7 (`clique_fora_fecha_e_nao_vaza`).

---

### Task 1: feature, ação `larry` e esqueleto ligado ao State

**Files:**
- Modify: `crates/veyron/Cargo.toml` (feature `larry`, no `default`)
- Modify: `crates/veyron-core/src/action.rs` (`Action::Larry { op: LarryOp }`, parse, Display, teste de ida e volta)
- Create: `crates/veyron/src/state/larry/mod.rs`
- Modify: `crates/veyron/src/state.rs`:
  - campo `larry: larry::Larry` sob `#[cfg(feature = "larry")]`;
  - `apply_action`;
  - `shell_elements!`.

**Interfaces:**
- Produces:
  - `pub enum LarryOp { Toggle, Open, Chat, Close }`, texto `larry toggle|open|chat|close` (sem argumento = `toggle`).
  - `pub struct Larry` com `Default` e `pub fn acao(&mut self, op: LarryOp, now: Instant)`.
  - `pub fn modo(&self) -> Modo` com `pub enum Modo { Fechada, Normal, Painel }`.
  - `pub fn elements(&self, renderer: &mut GlesRenderer, now: Instant) -> Vec<ZoomElement>`, vazio por enquanto.
  - Na `State`, `self.larry.elements(..)` entra primeiro no `shell_elements!` (fica na frente do shell).

- [ ] **Step 1: Testes que falham**
  - Em `action.rs`, acrescentar `Action::Larry { op: LarryOp::Toggle }` … `Close` à lista de `every_action_round_trips_through_text`.
  - Em `larry/mod.rs`:
    ```rust
    #[test] fn acoes_abrem_e_fecham() {
        let mut l = Larry::default(); let t = Instant::now();
        l.acao(LarryOp::Toggle, t); assert_eq!(l.modo(), Modo::Normal);
        l.acao(LarryOp::Toggle, t); assert_eq!(l.modo(), Modo::Fechada);
        l.acao(LarryOp::Chat, t); assert_eq!(l.modo(), Modo::Painel); assert_eq!(l.aba(), Aba::Chat);
        l.acao(LarryOp::Close, t); assert_eq!(l.modo(), Modo::Fechada);
    }
    ```
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron-core every_action && cargo test -j2 -p veyron larry::`. Esperado: não compila (`LarryOp` não existe).
- [ ] **Step 3: Implementar.**
  - `Action::Larry` segue o padrão de `Action::Zoom { op }`.
  - `apply_action` chama `self.larry.acao(op, Instant::now())` e marca `needs_redraw`.
  - Na lite, `Action::Larry` é ignorada com um `tracing::debug!`.
  - `pub enum Aba { Processos, Chat, Config }`, com `aba()`.
- [ ] **Step 4: Rodar** os testes acima, mais `cargo clippy -j2 -p veyron-core -p veyron --no-default-features --all-targets --locked -- -D warnings`. Esperado: passa.
- [ ] **Step 5: Commit** `feat(larry): action and empty sidebar module`

### Task 2: modelo de dados (`dados.rs`)

**Files:**
- Create: `crates/veyron/src/state/larry/dados.rs`

**Interfaces:**
- Produces:
  - `pub struct Dados` com `pub fn de_foto(v: &Value) -> Dados`, `pub fn evento(&mut self, v: &Value) -> Mudou` e `pub fn conectado: bool`.
  - Campos que o desenho lê:
    - `vereditos: Vec<Veredito>`, o mais novo primeiro, no máximo 200;
    - `chat: Vec<Msg>`, no máximo 300;
    - `pendentes: Vec<Pedido>`;
    - `modelo: Option<(String, bool)>`, com `bool` = pensando.
  - `pub struct Veredito { nome, caminho, sha256, nivel: Nivel, score: u32, achados: Vec<Achado>, relatorio: Option<String>, quando: SystemTime }`.
  - `pub enum Nivel { Verde, Amarelo, Vermelho, Preto }`.
  - `pub struct Achado { severidade: String, titulo: String, evidencia: String }`, separado de `"[sev] título — evidência"` como `partes_achado` na barra GTK.
  - `pub struct Msg { autor: Autor, texto: String }`, com `pub enum Autor { Pablo, Larry, Reforco(String), Sistema, Terminal }`.
  - `pub struct Pedido { id: u64, cmd: String, root: bool, quem: String }`.
  - `pub fn hoje(&self, agora: SystemTime) -> (usize, usize)`: verificados hoje e com risco, na hora local.
  - `pub fn nivel_hoje(&self, agora: SystemTime) -> Nivel`.
  - `pub fn resumir(t: &str) -> Option<String>`: `Some` com até 6 linhas / 300 caracteres e "…", quando o texto passa disso.
  - `pub enum Mudou { Nada, Lista, Chat, Pendentes, Modelo }`.
  - Os nomes dos campos JSON são os do `estado.rs` do agente. Copiar a leitura de `atualizar`/`Ev` da barra GTK.

- [ ] **Step 1: Testes que falham** (`#[cfg(test)]` no próprio arquivo):
  - `foto_monta_listas`: uma foto com 2 vereditos e 3 mensagens resulta em `vereditos.len()==2` (mais novo primeiro) e `chat.len()==3`.
  - `evento_chat_acrescenta`: retorna `Mudou::Chat`.
  - `resolvido_tira_pendente`.
  - `achado_sem_evidencia`: `"[alto] Baixa e executa"` resulta em `evidencia==""`.
  - `resumir_corta`: 10 linhas resultam em 6 linhas mais "…"; 5 linhas curtas resultam em `None`.
  - `limites`: 500 eventos de chat deixam `chat.len()==300`.
  - `json_estranho_nao_quebra`: `{"tipo":5}` e `{}` resultam em `Mudou::Nada`.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron larry::dados`. Esperado: falha (`Dados` não existe).
- [ ] **Step 3: Implementar** com `serde_json::Value`, sem tipos `Deserialize` rígidos: campo ausente vira padrão.
- [ ] **Step 4: Rodar** de novo. Esperado: passa.
- [ ] **Step 5: Commit** `feat(larry): agent data model`

### Task 3: conversa com o agente (`agente.rs`)

**Files:**
- Create: `crates/veyron/src/state/larry/agente.rs`
- Modify: `crates/veyron/src/main.rs` (registrar o canal no loop, junto do `Control::start`)

**Interfaces:**
- Consumes: `Dados` (Task 2).
- Produces:
  - `pub enum DoAgente { Foto(Value), Evento(Value), Caiu, Resposta { id: u64, v: Option<Value> } }`.
  - `pub struct Agente` com:
    - `pub fn iniciar(tx: calloop::channel::Sender<DoAgente>) -> Agente`, que sobe a thread de assinatura e a de pedidos;
    - `pub fn mandar(&self, v: Value)`, sem resposta;
    - `pub fn pedir(&self, v: Value) -> u64`, cuja resposta chega como `DoAgente::Resposta` com o mesmo `id`.
  - `pub fn caminho() -> Option<PathBuf>` (`LARRY_SOCK`, senão `$XDG_RUNTIME_DIR/larry.sock`).
  - `Larry::do_agente(&mut self, m: DoAgente, now: Instant)` em `mod.rs`, chamado pelo loop.
- Regras:
  - a assinatura reconecta a cada 3 s;
  - leitura com limite de 1 MiB por linha;
  - pedido com timeout de 5 s, que devolve `v: None`;
  - fila de pedidos `std::sync::mpsc`; a thread de pedidos abre uma conexão por pedido.

- [ ] **Step 1: Testes que falham.** Usam um `UnixListener` falso em diretório temporário, apontado por `LARRY_SOCK`, e `std::sync::mpsc` no lugar do canal do calloop, por meio de um `trait Saida` interno ou genérico.
  - `recebe_foto_e_eventos`: o falso manda a foto e 2 eventos; chegam `Foto`, `Evento`, `Evento`.
  - `reconecta_quando_o_agente_volta`: o falso fecha; chega `Caiu`; um novo listener no mesmo caminho manda a foto em ≤ 4 s.
  - `pedido_sem_resposta_nao_trava`: o falso aceita e não responde. `pedir` retorna na hora, e `Resposta{v: None}` chega entre 4,5 e 6 s.
  - `linha_gigante_descartada`: 2 MiB sem `\n`, depois uma foto válida; só a foto chega.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron larry::agente`. Esperado: falha.
- [ ] **Step 3: Implementar.** Em `main.rs`, `channel::<DoAgente>()` com `insert_source` que chama `state.larry.do_agente(m, Instant::now())` e marca `needs_redraw`. A `Larry` guarda `Option<Agente>`, iniciado no começo do loop.
- [ ] **Step 4: Rodar.** Esperado: passa, e o teste completo leva < 15 s.
- [ ] **Step 5: Commit** `feat(larry): agent socket off the compositor thread`

### Task 4: campo de texto (`campo.rs`)

**Files:**
- Create: `crates/veyron/src/state/larry/campo.rs`

**Interfaces:**
- Produces:
  - `pub enum Tecla { Char(char), Backspace, Delete, Esquerda, Direita, Inicio, Fim, Enter, Esc, Colar(String), TudoSelecionado }`.
  - `pub struct Campo { texto: String, cursor: usize, mascarado: bool, limite: usize, tudo: bool }` com:
    - `pub fn novo(limite: usize, mascarado: bool) -> Campo`;
    - `pub fn tecla(&mut self, t: Tecla) -> Option<Saida>`;
    - `pub fn visivel(&self) -> String`, com `•` por caractere quando mascarado;
    - `pub fn texto(&self) -> &str`.
  - `pub enum Saida { Enviar(String), Fechar }`.
  - O cursor conta em caracteres, não em bytes.
  - `Colar` tira `\r`, troca `\n` por espaço nos campos de uma linha e corta no `limite`.
  - `TudoSelecionado` (ctrl+a) faz a próxima `Char`, `Backspace` ou `Colar` substituir tudo.

- [ ] **Step 1: Testes que falham:**
  - `digita_e_apaga_acentos`: "ação" mais Backspace dá "açã", com cursor 3.
  - `setas_e_inicio_fim`.
  - `enter_envia_e_limpa`: dá `Saida::Enviar("oi")` e o texto fica vazio.
  - `enter_vazio_nao_envia`.
  - `colar_respeita_limite`: limite 10, colar 20 caracteres, sobra `len()==10`.
  - `mascarado_mostra_bolinhas`.
  - `ctrl_a_substitui`.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron larry::campo`. Esperado: falha.
- [ ] **Step 3: Implementar.**
- [ ] **Step 4: Rodar.** Esperado: passa.
- [ ] **Step 5: Commit** `feat(larry): text field`

### Task 5: comportamento (abrir, fechar, hover, cliques)

**Files:**
- Modify: `crates/veyron/src/state/larry/mod.rs`
- Create: `crates/veyron/src/state/larry/layout.rs` (retângulos)

**Interfaces:**
- Consumes: `Campo`, `Dados`, `Agente`.
- Produces (chamado pelo `State` na Task 7):
  - `pub fn set_output(&mut self, w: i32, h: i32)`.
  - `pub fn pointer_moved(&mut self, p: Point<f64, Logical>, now: Instant) -> bool`: true se o ponto está na barra ou na alça.
  - `pub fn press(&mut self, p, now) -> Toque`, com `pub enum Toque { Fora, Dentro, FechouPorFora }`:
    - `Fora`: o clique segue para quem está embaixo;
    - `FechouPorFora`: o clique é engolido.
  - `pub fn release(&mut self, p, now) -> bool`.
  - `pub fn scroll(&mut self, p, dy: f64) -> bool`.
  - `pub fn quer_teclado(&self) -> bool`: aberta por clique e com campo focado.
  - `pub fn esc(&mut self, now) -> bool`.
  - `pub fn tecla(&mut self, t: Tecla, now)`.
  - `pub fn tick(&mut self, now: Instant, dt: f64) -> bool`: true se precisa redesenhar.
  - `pub fn next_wake(&self, now: Instant) -> Option<Duration>`.
  - `layout.rs`: `fn alca(out) -> Rect`, `fn peca(out, modo, conteudo_h) -> Rect` e alvos por vista (`fn alvos(&self) -> Vec<(Rect, Alvo)>`), com `pub enum Alvo` cobrindo:
    - `Fechar`, `AbrirPainel`, `Aba(Aba)`;
    - `Linha(usize)`, `Voltar`;
    - `MostrarTudo(usize)`, `Aprovar(u64, bool)`;
    - `CampoChat`, `Enviar`;
    - `Interruptor(String)`, `CampoChave(String)`, `CampoModelos(String)`;
    - `OrdemEscalada`, `Salvar`, `Expandir(String)`.
- Regras da spec:
  - hover na alça por 500 ms abre a visão normal, mas não se a barra fechou há menos de 600 ms;
  - mouse fora por 350 ms fecha, só se abriu por hover;
  - clique dentro prende;
  - clique na alça: fechada → abre presa; aberta por hover → prende; presa → fecha;
  - clique fora, presa → `FechouPorFora`;
  - `Alvo::AbrirPainel` → `Modo::Painel` com a aba Processos;
  - `Alvo::Enviar`/Enter no chat → `agente.mandar({"tipo":"chat","texto":…})`;
  - `Salvar` → `agente.pedir(config_gravar)`, mostra "Salvando…", depois "Salvo", "Não salvou: …" ou "Não salvou: agente parado".

- [ ] **Step 1: Testes que falham.** São só lógica, com `set_output(1366, 768)`, sem renderer:
  - `hover_abre_e_sair_fecha`: mover para a alça; `tick` em +499 ms deixa fechada, em +501 ms abre `Normal`; mover para (400,300) e `tick` em +351 ms fecha.
  - `clique_dentro_prende`: depois do hover, `press` dentro; mover para fora e `tick` em +2 s, segue aberta.
  - `clique_fora_presa_engole`: retorna `Toque::FechouPorFora`; aberta por hover, retorna `Toque::Fora` e fecha.
  - `alca_tres_estados`.
  - `esc_fecha`.
  - `reabrir_logo_apos_fechar_nao_abre_por_hover`.
  - `quer_teclado_so_com_campo`: painel no Chat, aberto por clique, quer teclado; visão normal não.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron larry::tests`. Esperado: falha.
- [ ] **Step 3: Implementar.** Molas de `veyron_core::motion::Spring` com as configs do orb: abrir 300/25, fechar 460/43.
- [ ] **Step 4: Rodar.** Esperado: passa.
- [ ] **Step 5: Commit** `feat(larry): open/close behaviour`

### Task 6: desenho (`desenho.rs`) e prévias

**Files:**
- Create: `crates/veyron/src/state/larry/desenho.rs`
- Modify: `crates/veyron/src/state/larry/mod.rs` (`elements` de verdade, buffers em cache)

**Interfaces:**
- Consumes:
  - `Colors` (`super::super::menu::Colors`);
  - `Canvas`, `font()`, `rounded_rect`, `wrap`, `ellipsize` (`crate::ui`);
  - `upload`/`push` de `super::super::orb`, tornados `pub(super)` se ainda não forem.
- Produces:
  - `fn peca(w: i32, h: i32, c: &Colors) -> Canvas`: corpo de raio 20, fundido à borda direita com curvas côncavas de 14, fundo `background`, contorno `border`.
  - `fn alca(c: &Colors, nivel: Nivel, largura: f64, pulso: f64) -> Canvas`.
  - `fn vaca(escala: i32, piscando: bool) -> Canvas`: matriz copiada de `~/anexo 1/Shooter/crates/tui/src/art.rs` como `const VACA`.
  - `fn normal(d: &Dados, c: &Colors, agora: SystemTime) -> (Canvas, Vec<(Rect, Alvo)>)`.
  - `fn painel(l: &Larry, c: &Colors, …) -> (Canvas, Vec<(Rect, Alvo)>)`, um por aba e o detalhe de Processos.
  - Os textos e a ordem dos blocos são os da barra GTK atual. A rolagem é um deslocamento `y` dentro de um canvas maior, recortado na altura visível.
  - A animação mexe em posição e alfa no `push`; o texto só é redesenhado quando `Mudou` ou a vista muda.

- [ ] **Step 1: Testes que falham:**
  - `peca_tem_cantos_concavos`: no canvas 304×254, o pixel (303,0) é opaco (colado na borda) e o (0,0) transparente.
  - `texto_fora_do_atlas_nao_quebra`: chat com `"ok 🚀 你好"` desenha sem pânico.
  - `vistas_desenham_sem_panico`: normal vazia, normal com 5 vereditos, e as quatro vistas do painel, com dados de exemplo.
  - `preview_larry`: com `VEYRON_PREVIEW=dir`, salva `larry-normal.png`, `larry-processos.png`, `larry-detalhe.png`, `larry-chat.png` e `larry-config.png`, como no `mod preview` do orb.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron larry::desenho`. Esperado: falha.
- [ ] **Step 3: Implementar.**
- [ ] **Step 4: Rodar,** depois `VEYRON_PREVIEW=/tmp/claude-1000/s/496089960947/scratchpad/larry-prev cargo test -j2 -p veyron preview_larry`, e conferir os PNGs lendo cada um. Esperado:
  - forma igual às peças do shell;
  - cores do tema;
  - nada espremido nem cortado.
- [ ] **Step 5: Commit** `feat(larry): draw the sidebar`

### Task 7: ligar ao compositor (entrada, colar, camadas) e testes headless

**Files:**
- Modify: `crates/veyron/src/state.rs`:
  - `pointer_moved`, `pointer_button`, eixo do ponteiro;
  - filtro de teclado com `KeyAction::Larry(Tecla)`;
  - `tick` e `next_wake`;
  - `restyle`, `set_output`;
  - esconder com o bloqueio e com fullscreen.
- Modify: `crates/veyron/src/state/control.rs` (o hook ganha `debug-key text <s>|escape|enter|backspace|paste <s>`, também só com `VEYRON_DEBUG_INPUT`)
- Modify: `crates/veyron/tests/headless.rs` (`Harness::start_with_env`)

**Interfaces:**
- Consumes: Tasks 1–6.
- Produces:
  - `fn tecla_de(sym: Keysym, mods: &ModifiersState) -> Option<Tecla>`, pura e testável. Mapeia `ctrl+v` → pede colar, `ctrl+a` → `TudoSelecionado`, e Esc, Enter, Backspace, Delete, setas, Home e End.
  - `fn colar(&mut self)`:
    - abre um pipe;
    - chama `request_data_device_client_selection(&seat, "text/plain;charset=utf-8".into(), fd)`;
    - lê numa thread com limite de 64 KiB e 1 s;
    - entrega o texto por um canal próprio, `channel::<String>()`, que vira `Tecla::Colar` na barra.
- Ordem:
  - ponteiro: o bloqueio de tela vem antes de tudo; depois a barra, antes de `wallpaper`/`glass`/`orb`/`menu`/notificações. Para a barra antes das notificações, ver a spec, decisão 4: a barra fica abaixo das notificações no desenho, mas o clique na área da barra é dela.
  - desenho: notificações > barra > shell.

- [ ] **Step 1: Testes que falham:**
  - Unitário `tecla_de_mapeia`: `ctrl+v` → colar; `a` → `Char('a')`; `super+l` → `None`.
  - Headless em `headless.rs`, com `VEYRON_DEBUG_INPUT=1` e `LARRY_SOCK` apontando para um agente falso do próprio teste, que manda a foto e grava as linhas recebidas:
    - `larry_hover_e_clique_fora`: mover para (1279, 400) na saída 1280×800 → a barra abre (lê `veyronctl state`, campo novo `larry: "normal"` no `StateReport`); clicar dentro, mover para fora, clicar → `"fechada"`.
    - `clique_fora_fecha_e_nao_vaza`: uma janela de teste embaixo; aberta por clique, o clique fora fecha e a janela não recebe `wl_pointer.button`; aberta por hover, recebe.
    - `larry_chat_manda`: ação `larry chat`, `debug-key text oi`, `debug-key enter` → o falso recebe `{"tipo":"chat","texto":"oi"}`.
    - `bloqueio_esconde_a_barra`: com a tela bloqueada, `larry open` deixa `"fechada"` e as teclas vão para o bloqueio.
- [ ] **Step 2: Rodar** `cargo test -j2 -p veyron --test headless larry`. Esperado: falha.
- [ ] **Step 3: Implementar.** `StateReport` ganha `larry: Option<String>` (serde default, compatível com clientes antigos).
- [ ] **Step 4: Rodar** a suíte inteira, os dois clippy e o fmt do CI. Esperado: tudo verde.
- [ ] **Step 5: Commit** `feat(larry): wire the sidebar into input and rendering`

### Task 8: troca na sessão real

**Files:**
- Modify: `~/.config/veyron/veyron.toml`, com backup `veyron.toml.bak-larry-nativo`:
  - tirar `/home/pablo/.local/bin/larry-barra` do `startup`;
  - `"super+l" = "larry toggle"`.
- Modify: `DEVELOPMENT_LOG.md` e `KNOWN_ISSUES.md` (a barra nativa e o que falta).
- Modify: `~/.cache/veyron-pkg/PKGBUILD` (branch `feat/larry-nativo`).

- [ ] **Step 1:** `veyron --check-config` com a config nova. Esperado: `ok`.
- [ ] **Step 2:** `makepkg -f --nocheck` em `~/.cache/veyron-pkg`. Esperado: pacote `r…` novo.
- [ ] **Step 3:** **Pedir OK ao Pablo** e instalar com `SUDO_ASKPASS=/usr/bin/ksshaskpass sudo -A pacman -U`. Avisar que vale depois de relogar e que a `larry-barra` GTK não sobe mais.
- [ ] **Step 4:** Depois de ele relogar, conferir com `grim`: alça visível, `larry open` / `larry close`, e `pgrep -x larry-barra` vazio.
- [ ] **Step 5: Commit** `docs: Larry sidebar is native` e nota de sessão no Obsidian.

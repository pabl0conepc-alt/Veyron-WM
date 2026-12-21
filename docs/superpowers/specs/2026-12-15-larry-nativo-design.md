# Larry dentro do Veryon (barra nativa)

Data: 2026-12-15. Branch: `feat/larry-nativo` (parte de `dev/debug-pointer`,
que já tem o backport do Smithay e o hook de clique para testes).

## Intenção

A barra do Larry (antivírus + chat com a IA) hoje é um app GTK à parte
(`larry-barra`). Ela travava, morria e dava para matar com `pkill`. O Pablo
quer que ela seja parte do Veryon: desenhada pelo compositor, como a pílula,
o relógio e o launcher, sem processo próprio para finalizar.

Sucesso: a barra abre e fecha sempre, não some com `pkill`, segue o tema do
Veryon e tem o mesmo conteúdo da barra GTK atual.

## Objetivos

- Alça no meio da borda direita. Abre com o mouse parado 0,5 s ou com um
  clique; clique de novo prende aberta.
- Visão normal (304 px): estado do dia, resumo, 5 últimas verificações,
  pedidos esperando aprovação, botão "Abrir painel".
- Painel (480 × até 540 px, no máximo 80 % da tela) com três abas:
  - **Processos**: lista → detalhe (nível, nota, achados com
    severidade, relatório recolhível, SHA-256).
  - **Chat**: balões, blocos de comando, texto longo recolhido com
    "Mostrar tudo", cartões Aprovar/Recusar, campo de mensagem.
  - **Config**: liga/desliga o Larry, a escalada e a ordem Claude/OpenCode;
    por provedor: liga/desliga, chave (mascarada) e modelos; Salvar.
- Fechar: clique fora, Esc, ✕, clique na alça, `super+l`, e mouse fora
  quando abriu pelo hover.
- Forma igual à das peças do shell: corpo de raio 20 fundido à borda direita
  com cantos côncavos de 14 (o `hanging` do orb, girado para a borda direita).
- Cores do `Palette` do Veryon (`Colors::from_palette`), trocando junto com
  o tema; fonte do atlas do Veryon.
- Animações com as molas do shell: a peça sai da borda, as linhas entram
  em sequência, as abas deslizam, a alça cresce no hover e pulsa em alerta.
- Ações de IPC/atalho: `larry toggle`, `larry open`, `larry chat`,
  `larry close`. `super+l` passa a ser `larry toggle`.

## Fora do escopo

- O agente de IA continua processo à parte (`larry agente`, serviço systemd
  com `Restart=always`). Rotação de modelos, terminal e pedido de root não
  entram no compositor: uma falha ou um comando travado derrubaria a sessão.
- Edição lite: a barra fica só na edição completa.
- Várias telas: a barra aparece na tela principal, como o resto do shell.

## Anti-objetivos

- Qualquer bloqueio da thread do compositor por causa do agente (socket,
  JSON grande, agente lento). Isso congelaria a sessão inteira, pior que a
  barra GTK travando.
- Texto espremido: o mesmo limite de informação por tela da barra GTK
  redesenhada.

## Abordagens consideradas

- **A. Barra desenhada pelo Veryon** (escolhida pelo Pablo): sem processo
  da barra; precisa de campo de texto no compositor.
- B. O Veryon supervisiona a barra GTK (reabre se morrer): barato, mas
  continua sendo um app que dá para matar.
- C. Meio a meio (visão normal nativa, chat/config em GTK): menos código,
  mas duas interfaces diferentes para manter.

## Como é feito

### Módulos

- Feature nova `larry` em `crates/veryon/Cargo.toml`, ligada no `default`,
  dependendo de `orb-shell` (que traz `ipc` e `serde_json`).
- `crates/veryon/src/state/larry/`:
  - `mod.rs` (struct `Larry`): o estado da barra (modo, aba, por clique,
    molas, rolagem) e a API que `State` chama, no mesmo formato de
    `Orb`/`Glass`: `pointer_moved`, `press`, `release`, `scroll`, `key`,
    `tick`, `next_wake`, `elements`, `restyle`, `set_output`, `toggle`.
  - `agente.rs`: conexão com o agente.
  - `desenho.rs`: a forma, a alça e as vistas em `Canvas`.
  - `campo.rs`: campo de texto.
  - `dados.rs`: o modelo (vereditos, chat, pedidos, config), portado da
    barra GTK, com testes.
- `State` chama a barra antes do orb/glass nos eventos de ponteiro e
  desenha a barra acima deles (abaixo do bloqueio de tela e das
  notificações).

### Conversa com o agente

- Thread própria abre `$XDG_RUNTIME_DIR/larry.sock`, manda `assinar` e lê os
  eventos linha a linha. Os eventos chegam ao loop do compositor por um
  `calloop::channel`. Reconecta sozinha a cada 3 s.
- Pedidos (chat, aprovar, config, config_gravar) saem por uma segunda
  thread com fila, também devolvendo a resposta pelo canal. A thread do
  compositor nunca lê nem escreve no socket.
- Linha maior que 1 MiB ou JSON inválido: ignora a linha.

### Desenho

- Cada vista vira um `Canvas` (como o dashboard), refeito só quando o
  conteúdo muda; a animação mexe na posição e na opacidade dos elementos
  já desenhados, sem redesenhar texto a cada quadro.
- A vaca em pixel art vem da mesma matriz da TUI (`art::larry`, copiada como
  constante no módulo, para o Veryon não depender do repo do Larry).

### Entrada

- Ponteiro: a barra recebe primeiro quando o ponto está nela ou na alça.
  Com a barra aberta por clique, um clique fora fecha e não vai para a
  janela embaixo (como o véu fazia).
- Teclado: com a barra aberta por clique e um campo focado, as teclas vão
  para a barra (como `KeyAction::Launchpad`): caracteres, Backspace, Delete,
  setas, Home/End, Enter (manda), Esc (fecha), `ctrl+v` (cola), `ctrl+a`.
  Sem campo focado, só Esc vai para a barra; o resto vai para a janela.
- Colar: o Veryon pede a seleção atual em `text/plain;charset=utf-8` por um
  pipe, lido numa thread com limite de 64 KiB e timeout de 1 s.
- Rolagem: roda do mouse nas listas e no chat.

### Saída do GTK

- `larry-barra` sai do `startup` do `veryon.toml`, e `super+l` passa a
  `larry toggle`. O crate `barra` fica no repo do Larry até a barra nativa
  ser aprovada na sessão real; depois é removido.

## Testes

- Unitários em `dados.rs` (eventos → modelo, texto longo, nível) e em
  `campo.rs` (edição, cursor, colar, limite).
- Headless com o hook `debug-pointer` e um agente falso (socket de teste):
  hover abre, mouse fora fecha, clique fora fecha, ✕, alça, troca de aba,
  digitar e mandar no chat (precisa de um `debug-key` no mesmo hook),
  aprovar.
- Prévias PNG das vistas pelo módulo `preview` (como o do orb), conferidas
  antes de entregar.
- `cargo clippy -D warnings` (completo e lite) e `fmt`, como o CI.

## Fica com quem implementa

- Medidas finas e curvas das molas, dentro das do shell.
- Como dividir o código entre os arquivos acima.

## Decisões minhas (para o Pablo conferir)

1. A barra só na edição completa, não na lite.
2. Colar com `ctrl+v` entra já na primeira versão (as chaves de API são
   coladas).
3. A barra GTK fica no repo até a nativa ser aprovada; depois é apagada.
4. A barra fica acima do shell e abaixo das notificações do Veryon.

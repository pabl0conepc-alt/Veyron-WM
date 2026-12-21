# Veryon 0.5 — ideias de funções e plano de lançamento

> Análise feita em 2026-12-15 sobre `veryon-wm-git 0.3.0.r89.g4ac5746` (branch `release/0.5`).
> **[0.5]** entra no lançamento, **[0.6]** fica para depois.

## Contexto

O Pablo quer lançar a Veryon 0.5. Hoje roda `veryon-wm-git 0.3.0.r89.g4ac5746-1`, compilado da branch local
`feat/larry-pet` (HEAD `4ac5746`). Esse código **não está no GitHub**: o `origin/main` ainda é a 0.3.0 + PRs até #25,
a pilha #30→#33 (shell-v2, settings-v2, glass-shell, glass-icons) está aberta, e `feat/glass-polish`,
`fix/esconder-camada`, `dev/debug-pointer`, `feat/larry-nativo` e `feat/larry-pet` só existem na máquina.

O pedido: analisar o que existe e propor funções e sub-funções novas em 9 eixos: shell estilo Windows 11, rices,
papel de parede em vídeo, widgets estilo KDE, utilidades, UX, `install.sh` mais claro, design e animações.

### O que já existe (base para reaproveitar)
- Shells: `[shell] style = "veryon"` (esfera + painéis presos ao topo, `state/orb*`) e `"glass"` (barra de menu,
  dock, Central de Controle, Launchpad, `state/glass/`). Enum `ShellStyle` em `crates/veryon-core/src/config.rs:541`.
- Vidro fosco barato: desfoca o papel de parede uma vez e não a cada quadro (`state/glass.rs`). Serve para o Mica do Win 11.
- Papel de parede: PNG/JPEG/WebP, seletor em cartas inclinadas, transição em onda (`state/wallpaper.rs`), camada
  `Layer::Background` do layer-shell já desenhada (`state.rs:4652`).
- Widgets: só `[[menu.widgets]]` (`CustomWidget`: saída de comando dentro do menu) e cards fixos do dashboard
  (`state/orb/dashboard.rs`, `feeds.rs`: relógio, anéis, sistema, mídia MPRIS, calendário, clima wttr.in).
- Núcleo: `snap.rs`, `overview.rs`, `gesture.rs`, `motion.rs`, `session.rs`, `rules.rs`, `logo.rs`, `theme.rs`
  (Material You a partir de uma semente), 5 designs (`material`, `glass`, `flat`, `neon`, `minimal`).
- `veryon-settings` (Slint) cobre toda a config, com página Temas (7 presets) e Ícones.
- `install.sh` (957 linhas): TUI com menu de setas, spinner, plano, `--lite`, `--from-source`, `--dry-run`, `--uninstall`, Nix.
- Máquina-alvo: i3-2370M, 3,7 GiB, Intel HD 3000 (GLES, sem Vulkan). VA-API (i965) decodifica **só H.264**.
  Sem `mpv`/`mpvpaper`; há `ffmpeg` e GStreamer.

### Problemas que a análise encontrou
1. Config inválida em **uma** chave faz o Veryon recusar o arquivo inteiro (ex.: binário antigo com `larry toggle`).
2. Três cópias soltas dentro do repo (`Veryon-WM-pacote/`, `Veryon-WM-taskbar/`, `Veryon-WM-wall/`, untracked, com `target/`).
3. Cada shell tem os próprios botões, sliders e cards. Não há componente compartilhado, então o visual diverge.
4. A versão diz 0.3.0 com 89 commits a mais e cinco branches que não estão em lugar nenhum além desta máquina.

---

## Ideias por eixo (função → sub-funções)

Marcação: **[0.5]** entra no lançamento · **[0.6]** depois.

### 1. Shell "Fluent" (inspirado no Windows 11) — `[shell] style = "fluent"`, módulo `state/fluent/`
Só o layout e a ideia de material. Nenhum logo, ícone ou asset da Microsoft: o botão Iniciar usa a marca Veryon (`logo.rs`).
- **Barra de tarefas [0.5]**
  - ícones centralizados ou à esquerda (`taskbar_align`), fixados + abertos, agrupados por app
  - indicador em pílula sob o app: ponto = aberto, traço longo = em foco, com mola ao trocar
  - prévia em miniatura ao passar o mouse (textura da janela, já renderizada), fechar pela prévia
  - selo de notificação no ícone; clique do meio abre nova instância; arrastar para reordenar
  - esconder sozinha; a janela maximizada encosta na barra (como o dock do glass já faz)
- **Menu Iniciar [0.5]**
  - busca no topo: apps, ações do Veryon, arquivos recentes (`recently-used.xbel`), calculadora
  - grade "Fixados" paginada com arrastar e soltar; "Todos os apps" A–Z com salto por letra
  - "Recomendados": apps e arquivos abertos há pouco
  - rodapé: usuário, pasta pessoal, energia (bloquear, sair, suspender, reiniciar, desligar)
- **Configurações rápidas e bandeja [0.5]** (reaproveita `glass/control.rs`)
  - botões Wi-Fi, Bluetooth, modo avião, economia de energia, luz noturna, não perturbe; ordem editável
  - sliders de volume e brilho; cartão de mídia MPRIS; bateria com tempo restante
- **Central de notificações + calendário [0.5]**: clique no relógio; usa as notificações do compositor
- **Snap Layouts [0.5]**: segurar sobre o botão maximizar ou `Super+Z` mostra 6 grades; "grupos de snap" voltam
  juntos pela barra. Base: `veryon-core/snap.rs`
- **Visão de tarefas [0.5]**: `Super+Tab` = `overview.rs` com as mesas em fila embaixo; renomear e arrastar janela entre mesas
- **Barras de título Fluent [0.5]**: minimizar/maximizar/fechar à direita, fechar fica vermelho no hover, Mica na barra
- **Alt+Tab com miniaturas [0.5]**
- **Painel de widgets [0.6]**: `Super+W`, desliza da esquerda, usa os widgets do eixo 4
- Material **Mica**: papel de parede desfocado uma vez e tingido com a cor do tema (custo zero por quadro);
  **Acrylic** (blur real) fica fora, pesado demais para a HD 3000

### 2. Rices (tema completo em um pacote)
- **Formato de rice [0.5]**: pasta `~/.local/share/veryon/rices/<nome>/` com `rice.toml` (shell, design, paleta, raio,
  fonte, ícones, cursor, animações), papel de parede (imagem ou vídeo) e `preview.png`
- **Comandos [0.5]**: `veryonctl rice list|apply|save|export|import|random`; `export` gera `.tar.zst` para compartilhar
- **Desfazer [0.5]**: aplicar guarda o toml anterior; "Desfazer" no toast por 10 s e `veryonctl rice undo`
- **Tematizar apps [0.5]**: a paleta (Material You já calcula) vai para kitty, GTK (`gtk.css`), Qt (`kdeglobals`),
  fuzzel, oh-my-posh e pfetch. Um interruptor por app; arquivo do usuário recebe backup antes
- **Rices embutidos [0.5]**: Veryon Noir, Glass Dia, Fluent, Neon, mais paletas públicas (Catppuccin, Nord, Gruvbox, Rosé Pine)
- **Galeria nas configurações [0.5]**: cards com prévia, aplicar em um clique, "Aleatório"
- **Agenda [0.6]**: rice de dia e de noite por horário
- **Prévia gerada sozinha [0.6]**: render headless do shell com o rice para gerar o `preview.png`

### 3. Papel de parede em vídeo
- **Config [0.5]**: `[wallpaper] video = "~/Vídeos/x.mp4"`; o seletor mostra vídeos com o 1º quadro e um ▶
- **Motor leve [0.5]**: processo separado `veryon-wallvideo` (ffmpeg com `-hwaccel vaapi`, H.264) entrega quadros NV12
  por memória compartilhada (memfd) na resolução da tela; o compositor sobe a textura e converte YUV→RGB no shader
  (1,5 MB por quadro em vez de 4 MB)
- **Economia (obrigatória com 4 GiB) [0.5]**
  - pausa quando uma janela cobre a tela, em tela cheia, com a tela bloqueada, ociosa ou na bateria
  - `fps` máximo (padrão 24) e laço sem engasgo no fim do vídeo
  - cache: na 1ª vez transcodifica para H.264 na resolução da tela em `~/.cache/veryon/wallvideo/` (VP9/HEVC viram H.264)
  - sem áudio; se o decodificador falhar, volta para o 1º quadro como imagem
- **Papéis animados em shader [0.5]**: gradiente que flui, aurora, partículas. GLSL puro, sem vídeo, quase sem CPU
- **Um papel por mesa [0.6]** e por monitor

### 4. Widgets de área de trabalho (estilo plasmoides do KDE)
- **Camada de widgets [0.5]**: entre o papel de parede e as janelas; posições em `~/.local/state/veryon/desktop-widgets.toml`
- **Modo edição [0.5]** (mesma ideia do modo edição do menu): arrastar, redimensionar pela alça, encaixe em grade,
  menu "Configurar / Remover", galeria "Adicionar widget" com busca
- **Catálogo [0.5]**: relógio (digital, analógico), calendário, clima, monitor do sistema (gráficos de CPU, RAM, rede),
  disco, bateria, notas adesivas editáveis, player MPRIS, pasta (ícones de `~/Desktop`), lançador rápido,
  comando (o `CustomWidget` atual), status do Larry
- **Aparência por widget [0.5]**: vidro, sólido ou sem fundo; opacidade; cor de destaque
- **Um código só [0.5]**: um trait `Widget` usado pelo desktop, pelo dashboard da esfera e pelo painel Fluent
- **Widgets de terceiros [0.6]**: script que imprime JSON (`{"text","icon","value","graph"}`)
- Custo: redesenhar só quando o dado muda; nada roda com o widget escondido

### 5. Utilidades
- **Captura [0.5]**: região, janela ou tela; editor rápido (seta, retângulo, texto, borrar); copiar ou salvar
  (substitui o `veryon-print` externo); gravação de tela com `wf-recorder` se instalado
- **Histórico da área de transferência [0.5]**: `Super+V`, busca, fixar itens, imagens, limpar
- **Paleta de comandos [0.5]**: busca universal (apps, ações do `veryonctl`, configurações, cálculo, unidades)
- **Luz noturna [0.5]**: temperatura de cor no shader de saída, com horário
- **Não perturbe e foco [0.5]**: com timer; segura as notificações e mostra depois
- **Seletor de cor [0.6]**, **emoji** (`Super+.`) [0.6], **OCR** na captura (tesseract, opcional) [0.6]
- **Perfis de energia [0.6]**: `powerprofilesctl` e aviso de bateria baixa
- **"Lembrar este app" [0.6]**: cria regra de janela (`rules.rs`) pelo menu da barra de título

### 6. UX
- **Config tolerante [0.5]**: chave inválida ignora só aquela seção, usa o padrão dela e mostra toast com arquivo e linha
  (corrige o problema 1)
- **Boas-vindas no 1º login [0.5]**: escolher shell (Veryon, Glass, Fluent), rice, tiling ou flutuante, teclado;
  mostra os 5 atalhos principais
- **Folha de atalhos [0.5]**: `Super+/`, gerada dos `[bindings]` reais, com busca
- **Configurações [0.5]**: busca global, mudança ao vivo, "Desfazer" por 10 s, prévia ao passar sobre um tema
- **Gestos do touchpad [0.6]**: 3 dedos troca mesa, 4 dedos abre a visão de tarefas (`gesture.rs`)
- **Acessibilidade [0.5]**: reduzir movimento (desliga animações em todos os shells), escala de texto, cursor grande,
  alto contraste

### 7. `install.sh` mais claro
- **1ª tela com 4 escolhas [0.5]**: Instalar completo · Instalar Lite (máquina fraca) · Atualizar · Remover
- **Recomendação explicada [0.5]**: detecta RAM, GPU e VA-API e diz por quê ("3,7 GiB de RAM e sem Vulkan: Lite recomendado")
- **Escolhas de desktop [0.5]**: shell e rice no instalador, escritos num toml inicial (nunca sobrescreve um existente)
- **Progresso real [0.5]**: "Passo 3 de 7", barra do cargo lendo `Compiling (n/N)`, tempo estimado pelo nº de núcleos
- **Erros legíveis [0.5]**: log completo em `~/.cache/veryon/install.log`; na falha mostra as últimas 15 linhas e a causa
  provável (falta de memória → sugere `-j1` e swap; falta de pacote → nome do pacote)
- **Novas opções [0.5]**: `--doctor` (sessão, GPU, VA-API, portais, xwayland-satellite, fontes, seat), `--update`,
  `--rollback` (guarda o binário anterior), `--uninstall --purge`
- **Migração de config 0.3 → 0.5 [0.5]**, com backup antes
- **Idioma [0.5]**: pt-BR ou inglês conforme `LANG`
- **Qualidade [0.5]**: `shellcheck` no CI e um teste do `--dry-run`

### 8. Design
- **Tokens únicos [0.5]** em `veryon-core/theme.rs`: espaçamento 4/8, raios, elevação, cores semânticas, tipografia Inter
  com tamanho mínimo 12–13 px e peso ≥ 500 (o Pablo chama texto pequeno ou fino de feio)
- **Kit de componentes [0.5]** `veryon/src/ui/`: botão, toggle, slider, card, lista, campo de busca, toast. Os três shells
  usam o mesmo kit (corrige o problema 3)
- **Ícones próprios em SVG [0.5]** (resvg já está no projeto) para bandeja e configurações, mesma espessura de traço
- **Prévia em PNG de cada shell e rice [0.5]**, por render headless, antes de entregar. Régua: nível do FORGE ou acima
- Claro/escuro automático em todos os shells [0.5]

### 9. Animações
- **Molas únicas [0.5]**: `motion.rs` com presets `suave`, `rápido`, `elástico` e `reduce_motion`
- **Janelas [0.5]**: abrir (escala 0,92→1 + fade), fechar (inverso), minimizar para o ícone da barra ou do dock,
  maximizar com a geometria transformando, troca de mesa deslizando, reorganização do tiling deslizando
- **Shell [0.5]**: menu Iniciar sobe 12 px com fade, ícone da barra pula ao abrir app, pílula estica, notificação entra
  pela direita com mola, Configurações rápidas abrem em cascata
- **Orçamento [0.5]**: só transformação e opacidade na GPU; 60 fps na HD 3000; se perder quadro, a sombra some durante
  a animação; contador de quadros em `veryonctl state`

---

## Plano de execução

1. **Documento de ideias**: gravar esta lista em `docs/IDEIAS-0.5.md` no repo e no Obsidian
   (`PROJETOS/Veryon-WM/`), atualizar `ROADMAP.md` com a fase 0.5.
2. **Branch `release/0.5`** a partir de `feat/larry-pet` (que já contém a pilha #30→#33, glass-polish e larry).
   Conferir com `git branch --contains` que `fix/esconder-camada` está incluída. `dev/debug-pointer` fica atrás de
   `VERYON_DEBUG_INPUT` (já está assim).
3. **Limpeza**: mover `Veryon-WM-pacote/`, `-taskbar/` e `-wall/` para `~/.cache/veryon-antigos/`. Pedir OK antes,
   porque são pastas do Pablo.
4. **Fundação**: tokens + kit `ui/` + config tolerante + molas. Os itens seguintes dependem disso.
5. **Fluent shell** (eixo 1), reaproveitando `glass/control.rs`, `dock.rs`, `launchpad.rs`, `snap.rs` e `overview.rs`.
6. **Widgets** (eixo 4) com o trait `Widget`, depois o dashboard da esfera migra para ele.
7. **Papel de parede em vídeo e em shader** (eixo 3).
8. **Rices** (eixo 2) e galeria nas configurações.
9. **Utilidades [0.5]** (eixo 5), boas-vindas e folha de atalhos (eixo 6).
10. **Animações** (eixo 9) em todos os shells.
11. **`install.sh`** (eixo 7) e migração de config.
12. **Versão**: `0.5.0` nos `Cargo.toml`, PKGBUILD em `~/.cache/veryon-pkg` apontando para `release/0.5`, `CHANGELOG.md`,
    README com prints dos 3 shells.
13. **Lançamento**: o Pablo testa o pacote na sessão real. Só com o OK dele: push, PR para `main`, tag `v0.5.0`,
    release no GitHub. Nada sobe antes (regra de 2026-12-13).

Commits locais por fase, um por função, sem push.

## Verificação

- `cargo fmt --check`, `cargo clippy --all-features -j2`, `cargo test -j2`; também `--no-default-features --features
  wallpaper,fancy-decorations,screencopy` (lite).
- Testes headless novos em `crates/veryon/tests/headless.rs` para cada shell (`style = "fluent"` sobe, barra e menu Iniciar
  abrem por ação, snap layout aplica a grade), widgets (adicionar, mover, salvar) e config tolerante.
- Prints PNG headless de cada shell e rice, conferidos antes de mostrar.
- Vídeo: medir CPU e RSS com o vídeo tocando e pausado (`pidstat`, `veryonctl state`). Meta: pausado ≈ 0 % de CPU, tocando
  < 25 % num núcleo a 1366×768/24 fps.
- `install.sh --dry-run` e `--doctor` nesta máquina; `shellcheck install.sh`.
- `makepkg` em `~/.cache/veryon-pkg` e instalação com `SUDO_ASKPASS=/usr/bin/ksshaskpass sudo -A`, só com OK.
- Arrastos e cliques: `VERYON_DEBUG_INPUT=1` + `veryonctl action "debug-pointer ..."`; validação final é do Pablo.
- Registrar sessão em `Agents-MEM/Claude Code/sessoes/2026-12-15-veryon-0.5-ideias.md` e atualizar a memória do projeto.

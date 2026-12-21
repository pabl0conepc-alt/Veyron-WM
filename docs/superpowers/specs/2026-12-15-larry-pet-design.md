# Larry pet: a vaca do cowsay andando pela tela

## Intenção

O Pablo quer o Larry como bicho de estimação e antivírus ao mesmo tempo. É a
vaca do cowsay, em texto e animada como a cena da CLI
(`~/anexo 1/Shooter/crates/tui/src/cowanim.rs`), não a cabeça em pixel art da
barra. Ela anda pela tela, avisa quando algo acontece e dá para mexer nela.

## O que o Pablo decidiu

- Ela vive dentro do Veyron, como a barra (feature `larry`). Não é processo à
  parte, então não trava e não precisa de `pkill`.
- Clique nela: ela reclama.
- Vírus atacando (veredito vermelho ou preto): ela fica brava.
- Botão esquerdo segurado: ela fica pendurada no mouse, balançando. Dá para
  arrastar e jogar.
- Em tela cheia (F11) ela some. Se algo estranho acontecer, o aviso dela
  aparece por cima da tela cheia.
- Muitas animações, no estilo da CLI.
- Falas fixas escritas com as skills `humanizer` e `no-ai-slop`. O texto dos
  avisos vem do achado real do agente.

## Comportamento

- **Passeio:** anda no rodapé da tela, por cima das janelas. Para, pisca,
  mastiga, senta, olha em volta e às vezes solta uma fala à toa.
- **Clique** (apertar e soltar sem arrastar): reclama com uma fala do banco
  de reclamações.
- **Segurar e arrastar:** fica pendurada pelo ponto onde foi pega, balança
  como pêndulo conforme o mouse anda e grita uma fala do banco de "me solta".
- **Soltar:** sai com a velocidade do mouse, cai com gravidade, quica nas
  bordas e no chão. Num tombo forte fica tonta (`(xx)`) e depois levanta.
- **Verde:** quando o agente bloqueia algo (`recusado`), ela faz a cena da
  CLI: come o vírus, arrota e fala o que comeu.
- **Amarelo:** fica atenta (olhos arregalados) e fala curto.
- **Vermelho ou preto:** fica brava, corre para o meio do rodapé e fala o
  nome do arquivo e o primeiro achado.
- **Fala:** balão no formato do cowsay (`_`, `< >`, `/ \`, `-`), digitado
  letra por letra como na CLI.
- **Guardar:** ação `larry pet` (alternar), `larry pet guardar` e
  `larry pet soltar`. Ela também entra na alça da barra quando é solta em
  cima dela. Guardada, não aparece nem gasta CPU.
- **Tela cheia:** some. Com um veredito vermelho ou preto, aparece num canto
  de cima, por cima da janela em tela cheia, com o balão. Depois de uns
  segundos, some de novo.
- **Bloqueio de tela:** some, sem exceção.

## Metas e limites

- Clique só é dela onde ela está desenhada. Fora disso, tudo vai para as
  janelas.
- Nunca pega o teclado.
- Guardada, escondida ou parada sentada, não acorda o compositor em ritmo de
  animação.
- Sem novo processo, sem chamada de IA saindo dela, sem som.

## Restrições

- Mesmo módulo da barra (`crates/veyron/src/state/larry/`), feature `larry`;
  a edição lite não muda.
- A fonte da interface (Noto Sans, atlas em `assets/notify-font.bin`) não é
  mono e não tem `ж`. Cada caractere vai numa grade fixa e o vírus usa
  caracteres do atlas.
- Regras do projeto: clippy `-D warnings` (completo e lite), fmt, sem
  `unwrap()`, edition 2021. Build com `-j2`. Sem push. Reinstalar só com OK.

## Abordagens

1. **Dentro do Veyron (escolhida):** não pode ser finalizada, fica por cima
   da tela cheia quando precisa e já tem o canal com o agente.
2. App separado em GTK: descartado. Foi o que travava a barra antiga.
3. No terminal: descartado. Não anda por cima das janelas.

## Fica com quem constrói

Constantes de física, ritmo dos quadros, o conjunto exato de animações e o
texto das falas (dentro do tom acima).

## Bug anotado para o fim

No shell estilo macOS (glass), a barra de cima não some no F11.

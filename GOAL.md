# GOAL: Hrafn

Rascunho derivado de `docs/plano-hrafn.md` e `docs/arquitetura-hrafn.md`. Itens marcados [DECIDIR] dependem do dono do projeto.

## Requisitos funcionais

- RF1 (Fase 0): emulador e PTY funcionando fora de qualquer janela.
- RF2 (Fase 1): daemon local com protocolo JSON-RPC por Unix socket; `<nome> attach` simples (só repassa bytes, para depuração) reata o shell com a tela restaurada; reiniciar o daemon não mata o shell; cliente de teste do protocolo sem interface. Pronto quando: `htop` ou `vim` numa sessão do daemon via `hrafn attach`, desanexar, reanexar e ver a tela repintada pelo snapshot, sem lixo, e os testes do cliente de teste passando em `cargo test`.
- RF3 (Fase 2): multiplexação (sessões, espaços, abas e splits) no daemon, validada pelo cliente de teste e pela CLI (sem TUI, decisão de 17/12). Estado de atenção por painel (bell, OSC 9, OSC 777 e fim de processo) com os eventos `pane.attention` e `pane.attention_cleared` e `hrafn wait --attention`. Pronto quando: `printf '\a'`, `printf '\e]9;teste\a'` e `printf '\e]777;notify;titulo;texto\a'` geram o evento certo com o conteúdo certo, `hrafn wait --attention <painel>` retorna quando um sinal chega ou o processo termina, e o estado continua depois de reanexar e é zerado pelo comando de limpar.
- RF4 (Fase 3): cliente GUI em GPUI, o único cliente com interface, incluindo a exibição das notificações (marca na lateral, notificação do sistema, contador no ícone) e as preferências de notificação, som e prévia, globais e por aba ou painel.
- RF5 (Fase 4): extensões em Lua, com a UI padrão feita nelas.
- RF6 (Fase 5): painéis em outras máquinas por SSH, com reconexão desde o byte N sem perder saída; layout misto Fedora e Windows.
- RF7 (Fase 6): restaurar sessões depois de reiniciar a máquina, com regras de retomada em Lua.

## Requisitos não funcionais

- RNF1: emulador atrás de uma trait (bytes, redimensionar, ler grade), trocável sem mexer no protocolo.
- RNF2: versões fixas de `portable-pty` e do `libghostty-vt` (vendorizado em `vendor/libghostty-vt`, com patches documentados, ver `docs/ligacao-ghostty.md`); build em todos os sistemas exige Zig 0.16.0 no PATH ou na variável `ZIG`.
- RNF3: buffer de 1 MB por painel; snapshot quando N já saiu do buffer.
- RNF4: Linux e Windows testados desde a Fase 1; macOS fora do v0.1.0 (decidido em 16/12: sem Mac para testes). Depois do CI rodar no GitHub, entra um job macOS só de build e teste no runner da GitHub, sem promessa de suporte e sem teste interativo; suporte real só com máquina Apple para testar.
- RNF5: código copiado do herdr mantém a licença Apache 2.0 e o aviso de origem.
- RNF6: licença Apache 2.0, repositório público (decidido em 16/12).

## Definição de pronto (fora do código)

Cada fase só termina quando o "Pronto quando" do plano for demonstrado em build real, validado pelo client agent (não por quem escreveu o código).

- Fase 1: demonstração do attach após fechar o terminal e reiniciar o daemon.
- Fase 5: demonstração do painel remoto no Windows, troca Wi-Fi para 4G, painel volta sozinho.
- Release v0.1.0 (escopo decidido em 16/12: Fase 1, daemon e attach): tag semântica em `main`, release publicada no GitHub com binário Linux; Windows testado conforme RNF4; RPM/COPR, dmg e instalador Windows ficam para a Fase 6.
- Destino de feedback por iteração (decidido em 16/12): artefato de CI no GitHub Actions com o binário Linux baixável a cada PR e push. O workflow só nasce quando existir o `Cargo.toml` (Fase 0).

## Regra do loop

O trabalho só termina quando a linha de chegada da fase em andamento for cruzada e registrada aqui.

## Fases concluídas

### Fase 1: daemon local, protocolo e anexar pela linha de comando (concluída em 18/12/2026)

- Entregue em 10 PRs (#14 a #22): especificação do protocolo v0 (`docs/protocolo-v0.md`), `hrafn-proto`, repintura da tela (`paint` e `continuation`), holder como processo com cauda de 1 MiB, `hrafnd` (lock, adoção do holder, métodos `terminal.*`, eventos numerados, `terminal.attach` com canais e créditos), `hrafn-client` e a CLI (`run`, `ls`, `send`, `read`, `kill`, `connect`, `attach`).
- Validado pelo client agent (container sem rede e sem código-fonte, `validacao/rodar.sh`) sobre o artefato do CI do commit `b555e53`: 12 casos PASSOU, 0 FALHOU, incluindo o daemon com attach, `vi` e `htop` repintados pelo snapshot sem lixo e o reinício do daemon (`kill -9`) sem matar o shell.
- Windows (PR 10, decisão 5, opção a): o job de CI compila e testa `hrafn-proto` e `hrafn-holder` (não obrigatório). `hrafn-emu` ainda não compila no runner Windows: o Zig 0.16 compila o simdutf do libghostty-vt contra o STL do MSVC do runner (VS 18), que exige Clang 22 (erro STL1000). Pendente para a Fase 2 ou quando o Zig tiver Clang 22. Named pipes e ConPTY ficam para depois.
- macOS: o job roda build e teste sem promessa de suporte; passou no PR 24.

### Fase 0: emulador e PTY fora de qualquer janela (concluída em 17/12/2026)

Critério do plano: o binário mostra o prompt do shell lido da grade, e `cargo build` funciona do zero.

- Demonstrado em build real: o binário `fase0` (em `hrafnd`) abre o shell num PTY, passa a saída pelo emulador (`hrafn-emu`, sobre o `libghostty-vt` 1.3.2 vendorizado) e imprime a grade; com o shell do dono a grade mostrou o prompt. Build do zero em diretório limpo: sem erros.
- Validado pelo client agent (container sem rede e sem código-fonte, `validacao/rodar.sh`) sobre o artefato do CI do commit `ea3ce3d`: 8 casos PASSOU (4 de fumaça e 4 da Fase 0), 0 FALHOU, 3 casos da Fase 1 PENDENTES.
- Testes além do CI: corpus de saída real de programas com golden, fuzz com 30 mil iterações por propriedade, estresse do PTY (saída de 1,3 MB, 30 PTYs concorrentes, vazamento de descritores e zumbis), validados por mutação; comparação entre as duas versões do Ghostty em 20 mil entradas (ver `docs/ligacao-ghostty.md`).
- Fora do escopo desta fase e em aberto: Windows (Fase 1), os 6 casos de canto do emulador sem consenso e estilo nas células (quando o GUI precisar).

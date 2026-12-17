# GOAL: Hrafn

Rascunho derivado de `docs/plano-hrafn.md` e `docs/arquitetura-hrafn.md`. Itens marcados [DECIDIR] dependem do dono do projeto.

## Requisitos funcionais

- RF1 (Fase 0): emulador e PTY funcionando fora de qualquer janela.
- RF2 (Fase 1): daemon local com protocolo JSON-RPC por Unix socket; `<nome> attach` reata o shell com a tela restaurada; reiniciar o daemon não mata o shell.
- RF3 (Fase 2): multiplexação (abas e painéis) no daemon e cliente TUI.
- RF4 (Fase 3): cliente GUI em GPUI.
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

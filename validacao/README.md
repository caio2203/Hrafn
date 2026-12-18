# Validacao independente (client agent)

Quem escreve o codigo nao valida o proprio codigo. Aqui o Hrafn e tratado como caixa-preta:
o container nao tem codigo-fonte, toolchain Rust nem rede. Recebe so o binario do CI,
o `GOAL.md` (somente leitura) e o roteiro.

## Uso

    validacao/rodar.sh              # usa a ultima execucao bem-sucedida do CI na main
    validacao/rodar.sh 49945537840  # usa uma execucao especifica

Requisitos: `gh` autenticado e `podman`. O relatorio vai para `validacao/relatorios/`
(ignorado pelo git) e o codigo de saida e 1 se algum caso FALHOU.

## Resultados

- PASSOU: o caso rodou e confere.
- FALHOU: o caso rodou e nao confere, ou o artefato esta incompleto.
- PENDENTE: a fase ainda nao foi implementada. Nao conta como verde: a fase so fecha sem pendentes.

## Uso com binarios locais

    cargo build --release --workspace
    HRAFN_BIN_LOCAL=$PWD/target/release validacao/rodar.sh

Usa os binarios desse diretorio em vez de baixar do CI e grava `relatorio-local-<commit>.md`.
A imagem (`Containerfile`) precisa de rede na primeira construcao, para instalar `python3`,
`htop` e `vim-minimal`; a execucao do roteiro em si roda sem rede.

## O que o roteiro cobre

- Fumaca: `--version` de `hrafn`, `hrafnd` e `hrafn-holder` (codigo 0 e `<nome> <versao>`);
  o `hrafn-gui` ainda e esqueleto.
- Fase 0: grade, cores, tamanho e prompt pelo binario `fase0`.
- Fase 1, com `HOME`, `XDG_RUNTIME_DIR` e `TMPDIR` temporarios (0700): daemon sobe e aceita
  `run`, `ls`, `send`, `read` e `attach`; `vi` e `htop` anexados num PTY (`anexar.py`),
  desanexados pela tecla e reanexados, com a tela repintada pelo snapshot sem escapes crus;
  `kill -9` do `hrafnd` nao mata o shell e o proximo comando adota o terminal.

## Limites atuais

- O `anexar.py` confere o texto e a ausencia de escapes crus na saida do `attach`; nao tem um
  emulador completo para comparar a tela celula a celula (isso e feito nos testes do `hrafnd`).
- O roteiro e escrito por quem desenvolve; a independencia vem de rodar isolado sobre o
  artefato. Quando houver interface para explorar (Fase 3), a opcao e acrescentar
  exploracao automatizada no mesmo container, o que pode exigir credenciais do dono do projeto.

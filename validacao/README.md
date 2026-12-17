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

## Limites atuais

- O roteiro cobre so fumaca (os quatro binarios existem e executam). Os casos da Fase 1
  (attach, reatar com a tela restaurada, reiniciar o daemon sem matar o shell) estao PENDENTES
  e passam a FALHOU assim que `hrafn --version` imprimir algo, para forcar a escrita dos testes.
- O roteiro e escrito por quem desenvolve; a independencia vem de rodar isolado sobre o
  artefato do CI. Quando houver interface para explorar (Fase 2), a opcao e trocar o roteiro por
  um agente com LLM no mesmo container, o que exige chave de API configurada pelo dono do projeto.

#!/usr/bin/env bash
# Roteiro do client agent. Roda DENTRO do container, tratando o Hrafn como caixa-preta:
# so enxerga os binarios em /bin-hrafn e o GOAL.md em /GOAL.md.
# Cada caso termina em PASSOU, FALHOU ou PENDENTE (fase ainda nao implementada).
# Saida: relatorio em markdown no stdout. Codigo de saida 1 se houver FALHOU.
set -u

BIN=/bin-hrafn
falhas=0
linhas=()

registrar() { linhas+=("| $1 | $2 | $3 |"); [ "$2" = "FALHOU" ] && falhas=$((falhas + 1)); return 0; }

# Fase 0/1, fumaca: os quatro binarios do artefato existem e executam.
for b in hrafn hrafnd hrafn-holder hrafn-gui; do
  if [ ! -f "$BIN/$b" ]; then
    registrar "fumaca: $b presente" FALHOU "arquivo ausente no artefato"
    continue
  fi
  chmod +x "$BIN/$b" 2>/dev/null
  if timeout 10 "$BIN/$b" >/dev/null 2>&1; then
    registrar "fumaca: $b executa" PASSOU "saiu com codigo 0"
  else
    registrar "fumaca: $b executa" FALHOU "codigo de saida $?"
  fi
done

# Fase 1 (RF2): so passam a valer quando o daemon e o attach existirem.
# Enquanto o binario nao imprimir nada em --version, os casos ficam PENDENTES, nao verdes
# (o esqueleto sai com 0 para qualquer argumento, entao o codigo de saida nao serve de sinal).
if [ -n "$(timeout 10 "$BIN/hrafn" --version 2>/dev/null)" ]; then
  registrar "fase 1: daemon sobe e aceita attach" FALHOU "caso ainda nao escrito; escrever antes de fechar a fase"
  registrar "fase 1: attach reata com a tela restaurada" FALHOU "caso ainda nao escrito; escrever antes de fechar a fase"
  registrar "fase 1: reiniciar o daemon nao mata o shell" FALHOU "caso ainda nao escrito; escrever antes de fechar a fase"
else
  registrar "fase 1: daemon sobe e aceita attach" PENDENTE "binario ainda sem interface (esqueleto)"
  registrar "fase 1: attach reata com a tela restaurada" PENDENTE "binario ainda sem interface (esqueleto)"
  registrar "fase 1: reiniciar o daemon nao mata o shell" PENDENTE "binario ainda sem interface (esqueleto)"
fi

echo "# Relatorio do client agent"
echo
echo "Binarios testados: $(cd "$BIN" && ls | tr '\n' ' ')"
echo "Linhas do GOAL.md visiveis ao agente: $(wc -l < /GOAL.md)"
echo
echo "| Caso | Resultado | Detalhe |"
echo "| --- | --- | --- |"
printf '%s\n' "${linhas[@]}"
echo
echo "FALHOU: $falhas"
[ "$falhas" -eq 0 ]

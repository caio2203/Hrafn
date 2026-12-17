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

# Fase 0 (RF1): emulador e PTY funcionando fora de qualquer janela.
# O binario fase0 roda um programa num PTY e imprime a grade do emulador como texto.
F0="$BIN/fase0"
chmod +x "$F0" 2>/dev/null
caso_fase0() { # nome, saida esperada, argumentos do fase0
  local nome="$1" esperado="$2"; shift 2
  local obtido
  obtido="$(timeout 20 "$F0" "$@" 2>&1)"
  if [ "$obtido" = "$esperado" ]; then
    registrar "$nome" PASSOU "grade impressa confere"
  else
    registrar "$nome" FALHOU "esperado '$esperado', obtido '$obtido'"
  fi
}
if [ -f "$F0" ]; then
  caso_fase0 "fase 0: comando simples vira grade" $'ola\nmundo' -- sh -c "printf 'ola\\r\\nmundo'"
  caso_fase0 "fase 0: cores nao vazam para o texto" "vermelho ok" -- sh -c "printf '\\033[31mvermelho\\033[0m ok'"
  caso_fase0 "fase 0: respeita colunas e linhas" "7 33" --colunas 33 --linhas 7 -- sh -c "stty size"
  prompt="$(timeout 20 "$F0" --silencio-ms 800 -- env PS1='pronto> ' bash --norc --noprofile -i 2>&1)"
  case "$prompt" in
    *"pronto>"*) registrar "fase 0: prompt do shell lido da grade" PASSOU "prompt encontrado" ;;
    *) registrar "fase 0: prompt do shell lido da grade" FALHOU "grade: '$prompt'" ;;
  esac
else
  registrar "fase 0: binario fase0 presente" FALHOU "fase0 ausente no artefato"
fi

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

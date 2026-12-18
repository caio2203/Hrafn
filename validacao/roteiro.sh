#!/usr/bin/env bash
# Roteiro do client agent. Roda DENTRO do container, tratando o Hrafn como caixa-preta:
# so enxerga os binarios em /bin-hrafn e o GOAL.md em /GOAL.md.
# Cada caso termina em PASSOU, FALHOU ou PENDENTE (fase ainda nao implementada; nunca verde por padrao).
# Saida: relatorio em markdown no stdout. Codigo de saida 1 se houver FALHOU.
set -u

BIN=/bin-hrafn
falhas=0
linhas=()

registrar() { linhas+=("| $1 | $2 | $3 |"); [ "$2" = "FALHOU" ] && falhas=$((falhas + 1)); return 0; }

# Fumaca: os quatro binarios do artefato existem e respondem a --version com codigo 0.
# hrafn, hrafnd e hrafn-holder imprimem "<nome> <versao>"; o hrafn-gui ainda e esqueleto
# (sai com 0 sem imprimir nada). Sem argumentos, hrafnd sobe de verdade e hrafn imprime uso.
for b in hrafn hrafnd hrafn-holder hrafn-gui; do
  if [ ! -f "$BIN/$b" ]; then
    registrar "fumaca: $b presente" FALHOU "arquivo ausente no artefato"
    continue
  fi
  chmod +x "$BIN/$b" 2>/dev/null
  saida="$(timeout 10 "$BIN/$b" --version 2>&1)"
  codigo=$?
  if [ "$codigo" -ne 0 ]; then
    registrar "fumaca: $b --version" FALHOU "codigo de saida $codigo; saida: $saida"
  elif [ "$b" != hrafn-gui ] && ! printf '%s' "$saida" | grep -Eq "^$b [0-9]+\.[0-9]+\.[0-9]+"; then
    registrar "fumaca: $b --version" FALHOU "saida inesperada: '$saida'"
  else
    registrar "fumaca: $b --version" PASSOU "codigo 0${saida:+, saida '$saida'}"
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

# Fase 1 (RF2): daemon, attach, tela restaurada e reinicio do daemon, tudo pelos binarios do
# artefato, num ambiente limpo: HOME, XDG_RUNTIME_DIR e TMPDIR temporarios com 0700 e o
# diretorio de execucao padrao ($XDG_RUNTIME_DIR/hrafn). Sem rede e sem codigo-fonte.
TMP="$(mktemp -d /tmp/hrafn-agente.XXXXXX)"
chmod 700 "$TMP"
mkdir -m 700 "$TMP/home" "$TMP/run" "$TMP/tmp"
export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run" TMPDIR="$TMP/tmp" TERM=xterm-256color
unset HRAFN_DIR HRAFN_HRAFND HRAFN_HOLDER
ANEXAR=/anexar.py

h() { timeout 30 "$BIN/hrafn" "$@"; }

# Roda uma funcao de caso e registra PASSOU/FALHOU com o que ela imprimiu.
caso() {
  local nome="$1" det codigo
  shift
  det="$("$@" 2>&1)"
  codigo=$?
  det="${det//|/\\|}"
  det="$(printf '%s' "$det" | tr '\n' ' ' | cut -c1-400)"
  if [ "$codigo" -eq 0 ]; then registrar "$nome" PASSOU "$det"; else registrar "$nome" FALHOU "$det"; fi
}

esperar_texto() { # terminal, trecho: espera ate 20 s o trecho aparecer no `hrafn read`
  local i
  for i in $(seq 1 100); do
    h read "$1" 2>/dev/null | grep -qF -- "$2" && return 0
    sleep 0.2
  done
  return 1
}

campo() { printf '%s\n' "$2" | sed -n "s/^$1=//p"; } # chave, saida do anexar.py

pid_do_terminal() { h ls | awk -v t="$1" '$1 == t { print $3 }'; }

c_daemon() {
  local t pid r
  t="$(h run -- sh -c 'echo PRONTO; while read x; do echo GOT=$x; done')" || { echo "hrafn run falhou"; return 1; }
  [ -n "$t" ] || { echo "hrafn run nao imprimiu o id"; return 1; }
  echo "$t" > "$TMP/id_shell"
  esperar_texto "$t" PRONTO || { echo "PRONTO nao apareceu no read de $t"; return 1; }
  h ls | awk -v t="$t" '$1 == t && $2 == "vivo"' | grep -q . || { echo "ls nao mostra $t vivo: $(h ls)"; return 1; }
  h send "$t" oi || { echo "hrafn send falhou"; return 1; }
  esperar_texto "$t" GOT=oi || { echo "GOT=oi nao apareceu: $(h read "$t")"; return 1; }
  r="$(python3 "$ANEXAR" "$BIN/hrafn" "$t" --espera GOT=oi --desanexar --saida "$TMP/c_daemon.bin")" || { echo "attach nao viu GOT=oi: $r"; return 1; }
  [ "$(campo EXIT "$r")" = 0 ] || { echo "attach nao saiu com 0 ao desanexar: $r"; return 1; }
  pid="$(pid_do_terminal "$t")"
  echo "terminal $t (pid $pid) criado, ls vivo, send e read conferem, attach viu GOT=oi e desanexou com 0"
}

c_vim() {
  local t r1 r2 tela
  t="$(h run -- vi -u NONE -N -n)" || { echo "hrafn run vi falhou"; return 1; }
  r1="$(python3 "$ANEXAR" "$BIN/hrafn" "$t" --espera '~' --teclas 'ihello-vim-123\x1b' --depois hello-vim-123 --desanexar --saida "$TMP/vim1.bin")" \
    || { echo "primeiro attach: $r1"; return 1; }
  [ "$(campo EXIT "$r1")" = 0 ] || { echo "primeiro attach nao saiu com 0: $r1"; return 1; }
  # Reanexa: o texto tem de voltar so pelo snapshot (nada foi digitado agora).
  r2="$(python3 "$ANEXAR" "$BIN/hrafn" "$t" --espera hello-vim-123 --desanexar --saida "$TMP/vim2.bin")" \
    || { echo "reanexar nao repintou o texto: $r2"; return 1; }
  [ "$(campo EXIT "$r2")" = 0 ] || { echo "segundo attach nao saiu com 0: $r2"; return 1; }
  [ "$(campo ESC_CRU "$r2")" = 0 ] || { echo "escapes crus na repintura: $r2"; return 1; }
  [ "$(campo SGR_SOLTO "$r2")" = 0 ] || { echo "restos de SGR na repintura: $r2"; return 1; }
  grep -aq $'\x1b\\[?1049h' "$TMP/vim2.bin" || { echo "o snapshot nao entrou na tela alternativa do vim"; return 1; }
  tela="$(h read "$t")"
  printf '%s' "$tela" | grep -qF hello-vim-123 || { echo "hrafn read nao mostra o texto: $tela"; return 1; }
  h kill "$t" >/dev/null 2>&1
  echo "vi: texto digitado reapareceu na repintura ($(campo BYTES "$r2") bytes), tela alternativa, sem escapes crus nem restos de SGR"
}

c_htop() {
  local t r1 r2 tela
  t="$(h run -- htop)" || { echo "hrafn run htop falhou"; return 1; }
  r1="$(python3 "$ANEXAR" "$BIN/hrafn" "$t" --espera Tasks --desanexar --saida "$TMP/htop1.bin")" \
    || { echo "primeiro attach nao viu Tasks: $r1; tela: $(h read "$t" | head -5)"; return 1; }
  [ "$(campo EXIT "$r1")" = 0 ] || { echo "primeiro attach nao saiu com 0: $r1"; return 1; }
  r2="$(python3 "$ANEXAR" "$BIN/hrafn" "$t" --espera Tasks --desanexar --saida "$TMP/htop2.bin")" \
    || { echo "reanexar nao repintou o cabecalho: $r2"; return 1; }
  [ "$(campo EXIT "$r2")" = 0 ] || { echo "segundo attach nao saiu com 0: $r2"; return 1; }
  [ "$(campo ESC_CRU "$r2")" = 0 ] || { echo "escapes crus na repintura: $r2"; return 1; }
  [ "$(campo SGR_SOLTO "$r2")" = 0 ] || { echo "restos de SGR na repintura: $r2"; return 1; }
  tela="$(h read "$t")"
  printf '%s' "$tela" | grep -qF Tasks || { echo "hrafn read nao mostra o cabecalho do htop: $tela"; return 1; }
  h kill "$t" >/dev/null 2>&1
  echo "htop: cabecalho 'Tasks' na repintura ($(campo BYTES "$r2") bytes), sem escapes crus nem restos de SGR"
}

c_reinicio() {
  local t pid dpid novo
  t="$(cat "$TMP/id_shell" 2>/dev/null)"
  [ -n "$t" ] || { echo "sem terminal do primeiro caso"; return 1; }
  pid="$(pid_do_terminal "$t")"
  dpid="$(pgrep -x hrafnd | head -1)"
  [ -n "$pid" ] && [ -n "$dpid" ] || { echo "sem pid do shell ($pid) ou do daemon ($dpid)"; return 1; }
  kill -9 "$dpid"
  sleep 1
  kill -0 "$dpid" 2>/dev/null && { echo "o hrafnd $dpid sobreviveu ao kill -9"; return 1; }
  kill -0 "$pid" 2>/dev/null || { echo "o shell $pid morreu junto com o hrafnd"; return 1; }
  # O proximo comando sobe outro hrafnd, que adota o holder.
  esperar_texto "$t" GOT=oi || { echo "hrafn read nao mostra mais o que estava na tela: $(h read "$t")"; return 1; }
  novo="$(pgrep -x hrafnd | head -1)"
  [ -n "$novo" ] && [ "$novo" != "$dpid" ] || { echo "nao subiu um hrafnd novo (antigo $dpid, agora '$novo')"; return 1; }
  [ "$(pid_do_terminal "$t")" = "$pid" ] || { echo "o terminal mudou de pid depois do reinicio"; return 1; }
  h send "$t" depois || { echo "send falhou depois do reinicio"; return 1; }
  esperar_texto "$t" GOT=depois || { echo "o terminal nao respondeu depois do reinicio: $(h read "$t")"; return 1; }
  echo "hrafnd $dpid morto com kill -9; shell $pid seguiu vivo; hrafnd novo $novo adotou o terminal $t, read mostra a tela antiga e o send funciona"
}

caso "fase 1: daemon sobe e aceita attach" c_daemon
caso "fase 1: attach reata com a tela restaurada (vi)" c_vim
caso "fase 1: attach reata com a tela restaurada (htop)" c_htop
caso "fase 1: reiniciar o daemon nao mata o shell" c_reinicio
pkill -9 -f "$BIN/" 2>/dev/null
rm -rf "$TMP"

echo "# Relatorio do client agent"
echo
echo "Commit: ${HRAFN_COMMIT:-desconhecido}"
echo "Binarios testados: $(cd "$BIN" && ls | tr '\n' ' ')"
echo "Linhas do GOAL.md visiveis ao agente: $(wc -l < /GOAL.md)"
echo
echo "| Caso | Resultado | Detalhe |"
echo "| --- | --- | --- |"
printf '%s\n' "${linhas[@]}"
echo
echo "FALHOU: $falhas"
[ "$falhas" -eq 0 ]

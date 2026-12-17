#!/usr/bin/env bash
# Referencia independente: roda os bytes de um arquivo num painel do tmux (80x24) e imprime a
# tela e o cursor no mesmo formato do exemplo `tela` do hrafn-emu. Uso: referencia-tmux.sh ARQ.bin
# O socket fica dentro do repositorio (.cache), nunca em /tmp. Evite LF solto na entrada: o PTY
# converte para CR LF, o que o emulador nao faz.
set -euo pipefail
arq="$(realpath "$1")"
raiz="$(cd "$(dirname "$0")/.." && pwd)"
sock="$raiz/.cache/tmux-ref.sock"
mkdir -p "$raiz/.cache"
t() { tmux -S "$sock" -f /dev/null "$@"; }
t kill-server 2>/dev/null || true
t new-session -d -x 80 -y 24 -s ref "cat '$arq'; sleep 3"
sleep 0.6
t capture-pane -p -t ref | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' | sed 's/[[:space:]]*$//'
echo "cursor=$(t display-message -p -t ref '#{cursor_x},#{cursor_y}')"
t kill-server 2>/dev/null || true

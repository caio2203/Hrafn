#!/usr/bin/env python3
"""Gera as fixtures do emulador: saida bruta de programas reais rodando num PTY 80x24.

Cada caso roda `bash -c <comando>` num PTY e grava os bytes exatos que o programa escreveu
(com as conversoes do terminal, como \\r\\n) em crates/hrafn-emu/tests/fixtures/<nome>.bin.
Os arquivos .bin sao versionados: os testes nunca executam esses comandos, so reproduzem os
bytes. Rode este script so para criar ou atualizar fixtures, depois gere os golden com
HRAFN_ATUALIZAR_GOLDEN=1 cargo test -p hrafn-emu --test corpus e revise o resultado a olho.
"""
import fcntl
import os
import pty
import struct
import subprocess
import sys
import termios

DESTINO = os.path.join(os.path.dirname(__file__), "..", "crates", "hrafn-emu", "tests", "fixtures")

CASOS = {
    "cores": r"printf '\033[1mnegrito\033[0m \033[31mverm\033[0m \033[38;5;208mlaranja\033[0m \033[38;2;10;20;30mtrue\033[0m fim\n'",
    "rolagem": "seq 1 60",
    "ls_cores": "ls --color=always -la /usr/share/licenses/Box2D /usr/share/licenses/bzip2",
    "tela_alternativa": r"printf 'principal\n'; tput smcup; printf 'alt'; tput cup 3 5; printf 'X'; tput rmcup; printf 'volta\n'",
    "cursor": r"printf 'abcdef\033[3D\033[2CZ\033[2;1HLinha2\033[K\n'",
    "regiao_de_rolagem": r"printf '\033[2;5r\033[2;1H'; for i in 1 2 3 4 5 6 7 8; do printf 'l%s\n' $i; done; printf '\033[r'",
    "utf8": r"printf '日本語 ok\né ñ ü\n👨‍👩‍👧 familia\ne\xcc\x81 combinado\n'",
    "tabs_e_backspace": r"printf 'a\tb\tc\nabc\b\bX\rZ\n'",
    "progresso": r"for i in 1 2 3; do printf '\rprogresso %s/3' $i; done; printf '\n'",
    "osc_titulo_e_pwd": r"printf '\033]0;titulo\007\033]7;file:///tmp\007texto\n'",
    "apagar_tela": r"printf 'sujo\033[2J\033[Hlimpo\n'",
    "linha_longa": r"printf '%0200d\n' 7",
    "inserir_apagar": r"printf 'abcdef\033[3D\033[2@XY\033[2P\033[1;1H\033[2L\033[1M\n'",
}


def rodar(comando):
    mestre, escravo = pty.openpty()
    fcntl.ioctl(escravo, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    env = dict(os.environ, TERM="xterm-256color", LC_ALL="C.UTF-8", LANG="C.UTF-8")
    proc = subprocess.Popen(
        ["bash", "--norc", "--noprofile", "-c", comando],
        stdin=escravo, stdout=escravo, stderr=escravo, env=env, close_fds=True,
        start_new_session=True,
    )
    os.close(escravo)
    saida = bytearray()
    while True:
        try:
            pedaco = os.read(mestre, 4096)
        except OSError:
            break
        if not pedaco:
            break
        saida += pedaco
    proc.wait()
    os.close(mestre)
    return bytes(saida)


def main():
    os.makedirs(DESTINO, exist_ok=True)
    nomes = sys.argv[1:] or list(CASOS)
    for nome in nomes:
        dados = rodar(CASOS[nome])
        with open(os.path.join(DESTINO, nome + ".bin"), "wb") as f:
            f.write(dados)
        print(f"{nome}: {len(dados)} bytes")


if __name__ == "__main__":
    main()

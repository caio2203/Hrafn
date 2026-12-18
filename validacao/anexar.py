#!/usr/bin/env python3
"""Driver de PTY do client agent: roda `hrafn attach` num terminal de verdade, digita e desanexa.

Roda dentro do container, so com a biblioteca padrao do Python. Imprime linhas CHAVE=valor:
EXIT (codigo do attach, ou VIVO se nao saiu), FALTOU (textos esperados que nao apareceram),
ESC_CRU (escapes que sobraram depois de tirar as sequencias bem formadas), SGR_SOLTO
(restos de SGR como "[0m" no texto) e BYTES. Codigo de saida 0 so se nada faltou.
"""
import argparse
import fcntl
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time

CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
OSC = re.compile(rb"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
OUTRAS = re.compile(rb"\x1b[ -/]*[0-~]")  # ESC 7, ESC 8, ESC =, ESC ( B e parecidos
SGR_SOLTO = re.compile(r"\[[0-9;]+m")


def limpo(bruto: bytes) -> bytes:
    for rx in (OSC, CSI, OUTRAS):
        bruto = rx.sub(b"", bruto)
    return bruto


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("hrafn")
    ap.add_argument("terminal")
    ap.add_argument("--espera", action="append", default=[], help="texto esperado antes das teclas")
    ap.add_argument("--teclas", default="", help="enviado depois das esperas (escapes estilo Python)")
    ap.add_argument("--depois", action="append", default=[], help="texto esperado depois das teclas")
    ap.add_argument("--prazo", type=float, default=25.0)
    ap.add_argument("--saida", required=True, help="arquivo que recebe os bytes crus")
    ap.add_argument("--desanexar", action="store_true", help="envia Ctrl+\\ no fim")
    a = ap.parse_args()

    mestre, escravo = pty.openpty()
    fcntl.ioctl(escravo, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    filho = subprocess.Popen(
        [a.hrafn, "attach", a.terminal],
        stdin=escravo,
        stdout=escravo,
        stderr=escravo,
        start_new_session=True,
        close_fds=True,
    )
    os.close(escravo)
    bruto = bytearray()

    def coletar(ate: float, ate_ter: list) -> list:
        """Le ate o prazo ou ate todos os textos de `ate_ter` aparecerem. Devolve os que faltam.
        Com `ate_ter` vazio so drena a saida ate o prazo."""
        faltam = list(ate_ter)
        while True:
            faltam = [t for t in faltam if t.encode() not in limpo(bytes(bruto))]
            if (ate_ter and not faltam) or time.monotonic() >= ate:
                return faltam
            pronto, _, _ = select.select([mestre], [], [], 0.1)
            if pronto:
                try:
                    dados = os.read(mestre, 65536)
                except OSError:
                    return faltam
                if not dados:
                    return faltam
                bruto.extend(dados)

    fim = time.monotonic() + a.prazo
    faltou = coletar(fim, a.espera)
    if not faltou and a.teclas:
        os.write(mestre, a.teclas.encode().decode("unicode_escape").encode("latin-1"))
        faltou = coletar(time.monotonic() + a.prazo, a.depois)
    elif not a.teclas and a.depois:
        faltou = coletar(time.monotonic() + a.prazo, a.depois)

    codigo = "VIVO"
    if a.desanexar:
        os.write(mestre, b"\x1c")
        limite = time.monotonic() + 10
        while filho.poll() is None and time.monotonic() < limite:
            coletar(time.monotonic() + 0.2, [])
        if filho.poll() is not None:
            codigo = str(filho.returncode)
            coletar(time.monotonic() + 0.3, [])
    if filho.poll() is None:
        filho.send_signal(signal.SIGKILL)
        filho.wait()

    with open(a.saida, "wb") as f:
        f.write(bytes(bruto))
    texto = limpo(bytes(bruto))
    esc_cru = texto.count(b"\x1b")
    print(f"EXIT={codigo}")
    print("FALTOU=" + ",".join(faltou))
    print(f"ESC_CRU={esc_cru}")
    print(f"SGR_SOLTO={len(SGR_SOLTO.findall(texto.decode('utf-8', 'replace')))}")
    print(f"BYTES={len(bruto)}")
    return 1 if faltou else 0


if __name__ == "__main__":
    sys.exit(main())

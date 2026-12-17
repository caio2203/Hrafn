#!/usr/bin/env python3
"""Classifica divergencias entre duas versoes do emulador usando o tmux como arbitro.

Uso: classificar-divergencias.py ANTIGO_BIN NOVO_BIN DIR SEMENTES_CSV
DIR contem <semente>.bin (gravados pelo teste `gravar_entradas_das_sementes`). Para cada
semente: minimiza a entrada, roda as duas versoes e o tmux, e diz quem concorda com quem.
"""
import importlib.util
import os
import subprocess
import sys
from collections import Counter

aqui = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("minimizar", os.path.join(aqui, "minimizar-divergencia.py"))
minimizar_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(minimizar_mod)


def normalizar(texto: bytes) -> str:
    linhas = [l.rstrip() for l in texto.decode("utf-8", "replace").split("\n")]
    cursor = [l for l in linhas if l.startswith("cursor=")]
    tela = [l for l in linhas if not l.startswith("cursor=")]
    while tela and not tela[-1]:
        tela.pop()
    return "\n".join(tela) + "\n" + (cursor[-1] if cursor else "")


def tmux(caminho: str) -> str:
    saida = subprocess.run([os.path.join(aqui, "referencia-tmux.sh"), caminho],
                           capture_output=True, timeout=30).stdout
    return normalizar(saida)


def main():
    antigo, novo, dir_, sementes = sys.argv[1:5]
    contagem = Counter()
    for semente in [s for s in sementes.split(",") if s]:
        caminho = os.path.join(dir_, f"{semente}.bin")
        dados = open(caminho, "rb").read()
        minimo = minimizar_mod.minimizar(antigo, novo, dados)
        mpath = os.path.join(dir_, f"{semente}.min")
        open(mpath, "wb").write(minimo)
        a = normalizar(minimizar_mod.rodar(antigo, minimo))
        n = normalizar(minimizar_mod.rodar(novo, minimo))
        if b"\n" in minimo:
            classe = "LF cru (tmux nao comparavel)"
        else:
            t = tmux(mpath)
            if n == t and a != t:
                classe = "novo concorda com tmux (antigo difere)"
            elif a == t and n != t:
                classe = "REGRESSAO: antigo concorda com tmux, novo nao"
            elif a != t and n != t:
                classe = "nenhum concorda com tmux"
            else:
                classe = "tmux igual aos dois (diferenca so de normalizacao)"
        contagem[classe] += 1
        print(f"[{semente}] {classe}\n    minimo({len(minimo)}): {minimo!r}")
    print("\nRESUMO")
    for classe, qtd in contagem.most_common():
        print(f"  {qtd:3d}  {classe}")


if __name__ == "__main__":
    main()

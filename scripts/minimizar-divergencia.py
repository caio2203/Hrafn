#!/usr/bin/env python3
"""Minimiza uma entrada que faz duas versoes do emulador divergirem (delta debugging).

Uso: minimizar-divergencia.py ANTIGO_BIN NOVO_BIN ENTRADA.bin
Os dois binarios sao o exemplo `tela` compilado contra versoes diferentes do libghostty-vt.
Escreve o menor trecho que ainda diverge em ENTRADA.min e mostra as duas telas.
"""
import subprocess
import sys


def rodar(binario, dados):
    return subprocess.run([binario], input=dados, capture_output=True, timeout=20).stdout


def diverge(antigo, novo, dados):
    return rodar(antigo, dados) != rodar(novo, dados)


def minimizar(antigo, novo, dados):
    # ddmin simplificado: remove blocos de tamanho decrescente enquanto continuar divergindo.
    n = 2
    while len(dados) >= 2:
        tamanho = max(1, len(dados) // n)
        reduziu = False
        for inicio in range(0, len(dados), tamanho):
            candidato = dados[:inicio] + dados[inicio + tamanho:]
            if candidato and diverge(antigo, novo, candidato):
                dados = candidato
                n = max(n - 1, 2)
                reduziu = True
                break
        if not reduziu:
            if tamanho == 1:
                break
            n = min(len(dados), n * 2)
    return dados


def main():
    antigo, novo, caminho = sys.argv[1:4]
    dados = open(caminho, "rb").read()
    if not diverge(antigo, novo, dados):
        print("a entrada nao diverge")
        return
    minimo = minimizar(antigo, novo, dados)
    open(caminho + ".min", "wb").write(minimo)
    print(f"minimo: {len(minimo)} bytes: {minimo!r}")
    print("--- ANTIGO\n" + rodar(antigo, minimo).decode("utf-8", "replace"))
    print("--- NOVO\n" + rodar(novo, minimo).decode("utf-8", "replace"))


if __name__ == "__main__":
    main()

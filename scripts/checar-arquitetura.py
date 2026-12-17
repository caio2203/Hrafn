#!/usr/bin/env python3
"""Compara o grafo de dependencias internas do workspace com arquitetura.toml.

Falha se houver dependencia interna nao permitida, crate sem regra ou regra sem crate.
Ciclos entre crates ja sao recusados pelo proprio Cargo.
"""
import json
import subprocess
import sys
import tomllib
from pathlib import Path

raiz = Path(__file__).resolve().parent.parent
regras = tomllib.loads((raiz / "arquitetura.toml").read_text())["allow"]

if len(sys.argv) > 1:
    meta = json.loads(Path(sys.argv[1]).read_text())
else:
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=raiz))

membros = {p["name"]: p for p in meta["packages"]}
erros = []

for nome in sorted(membros.keys() - regras.keys()):
    erros.append(f"crate sem regra em arquitetura.toml: {nome}")
for nome in sorted(regras.keys() - membros.keys()):
    erros.append(f"regra para crate inexistente: {nome}")

for nome, pkg in membros.items():
    if nome not in regras:
        continue
    usadas = {d["name"] for d in pkg["dependencies"] if d["name"] in membros}
    for extra in sorted(usadas - set(regras[nome])):
        erros.append(f"dependencia nao permitida: {nome} -> {extra}")

if erros:
    print("Violacoes de arquitetura:", file=sys.stderr)
    for e in erros:
        print(f"  - {e}", file=sys.stderr)
    sys.exit(1)
print(f"Arquitetura ok: {len(membros)} crates, grafo dentro de arquitetura.toml")

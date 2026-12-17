#!/usr/bin/env bash
# Client agent local: baixa o artefato do CI (sem codigo-fonte), sobe um container isolado
# sem rede e roda validacao/roteiro.sh. Uso: validacao/rodar.sh [id-da-execucao-do-CI]
set -euo pipefail

raiz="$(cd "$(dirname "$0")/.." && pwd)"
trabalho="$(mktemp -d "${TMPDIR:-/tmp}/hrafn-validacao.XXXXXX")"
trap 'rm -rf "$trabalho"' EXIT
saida="$raiz/validacao/relatorios"
mkdir -p "$saida"

id="${1:-$(gh run list --workflow CI --branch "${RAMO:-main}" --status success --limit 1 --json databaseId -q '.[0].databaseId')}"
[ -n "$id" ] || { echo "nenhuma execucao de CI bem-sucedida na main" >&2; exit 1; }
echo "Execucao do CI: $id" >&2

mkdir -p "$trabalho/bin"
gh run download "$id" -n hrafn-linux-x86_64 -D "$trabalho/bin"
# upload-artifact nao preserva o bit de execucao; o roteiro faz chmod, entao o volume e gravavel.
chmod -R u+rwX "$trabalho/bin"

podman build -q -t hrafn-client-agent -f "$raiz/validacao/Containerfile" "$raiz/validacao" >/dev/null

relatorio="$saida/relatorio-ci-$id.md"
set +e
podman run --rm --network=none --read-only --tmpfs /tmp \
  -v "$trabalho/bin:/bin-hrafn:Z" \
  -v "$raiz/GOAL.md:/GOAL.md:ro,Z" \
  -v "$raiz/validacao/roteiro.sh:/roteiro.sh:ro,Z" \
  hrafn-client-agent bash /roteiro.sh | tee "$relatorio"
status=${PIPESTATUS[0]}
set -e
echo "Relatorio: $relatorio" >&2
rm -rf "$trabalho"
exit "$status"

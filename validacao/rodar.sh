#!/usr/bin/env bash
# Client agent local: baixa o artefato do CI (sem codigo-fonte), sobe um container isolado
# sem rede e roda validacao/roteiro.sh. Uso: validacao/rodar.sh [id-da-execucao-do-CI]
# Com HRAFN_BIN_LOCAL=<diretorio> usa os binarios desse diretorio (ex.: target/release) em vez
# de baixar do CI; o relatorio vai com o commit atual no nome.
set -euo pipefail

raiz="$(cd "$(dirname "$0")/.." && pwd)"
trabalho="$(mktemp -d "${TMPDIR:-/tmp}/hrafn-validacao.XXXXXX")"
trap 'rm -rf "$trabalho"' EXIT
saida="$raiz/validacao/relatorios"
mkdir -p "$saida"

mkdir -p "$trabalho/bin"
if [ -n "${HRAFN_BIN_LOCAL:-}" ]; then
  id="local-$(git -C "$raiz" rev-parse --short HEAD)"
  commit="$(git -C "$raiz" rev-parse HEAD)"
  for b in hrafn hrafnd hrafn-holder hrafn-gui fase0; do
    cp "$HRAFN_BIN_LOCAL/$b" "$trabalho/bin/$b"
  done
else
  id="${1:-$(gh run list --workflow CI --branch "${RAMO:-main}" --status success --limit 1 --json databaseId -q '.[0].databaseId')}"
  [ -n "$id" ] || { echo "nenhuma execucao de CI bem-sucedida na main" >&2; exit 1; }
  commit="$(gh run view "$id" --json headSha -q .headSha 2>/dev/null || echo desconhecido)"
  gh run download "$id" -n hrafn-linux-x86_64 -D "$trabalho/bin"
fi
echo "Execucao: $id (commit $commit)" >&2
# upload-artifact nao preserva o bit de execucao; o roteiro faz chmod, entao o volume e gravavel.
chmod -R u+rwX "$trabalho/bin"

podman build -q -t hrafn-client-agent -f "$raiz/validacao/Containerfile" "$raiz/validacao" >/dev/null

case "$id" in local-*) relatorio="$saida/relatorio-$id.md" ;; *) relatorio="$saida/relatorio-ci-$id.md" ;; esac
set +e
podman run --rm --network=none --read-only --tmpfs /tmp \
  -v "$trabalho/bin:/bin-hrafn:Z" \
  -v "$raiz/GOAL.md:/GOAL.md:ro,Z" \
  -v "$raiz/validacao/roteiro.sh:/roteiro.sh:ro,Z" \
  -v "$raiz/validacao/anexar.py:/anexar.py:ro,Z" \
  -e HRAFN_COMMIT="$commit" \
  hrafn-client-agent bash /roteiro.sh | tee "$relatorio"
status=${PIPESTATUS[0]}
set -e
echo "Relatorio: $relatorio" >&2
rm -rf "$trabalho"
exit "$status"

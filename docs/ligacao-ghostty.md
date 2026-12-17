# Ligacao com o Ghostty (libghostty-vt)

Decisao de 17/12 (substitui as mencoes a `ghostty-vt` do crates.io e ao Zig 0.17 do plano): o
Hrafn usa a ligacao com o `libghostty-vt` do herdr, vendorizada neste repositorio, em vez da crate
publicada `ghostty-vt` 0.9.0.

## O que e

- `crates/ghostty-vt`: ligacao Rust (copiada do herdr, adaptada). O `Terminal` e `Send`.
- `vendor/libghostty-vt`: codigo-fonte do libghostty-vt 1.3.2 (Ghostty, commit `44f2a44df`) com
  os patches do herdr aplicados. Compilado com Zig 0.16.0 pelo `build.rs` do crate.
- `vendor/patches` e `vendor/libghostty-vt.patches.md`: cada patch local, com motivo e como
  verificar. O patch do Hrafn e o `hrafn-0001`.
- Quem usa: so `hrafn-emu` (regra em `arquitetura.toml` e `deny.toml`). O resto do projeto ve a
  trait `Emulador`.

Origem e licencas: `NOTICE`.

## Como compilar

Zig 0.16.0 no `PATH` ou na variavel `ZIG`. Baixe de https://ziglang.org/download/ e confira o
sha256 do `index.json`. O primeiro build compila o libghostty-vt (cerca de 1 minuto).

## Por que trocar

Mesma biblioteca de base do herdr, com os patches que ele ja testa em producao, versao mais nova
(1.3.2 contra 1.0.1), controle do commit exato (sem depender de um mantenedor externo da crate) e
um `Terminal` que pode trocar de thread. O custo e manter o codigo vendorizado (22 MB) e os
patches ao atualizar.

## Como foi validada a troca

1. Antes: testes do emulador sobre a ligacao antiga (fixtures com golden conferido a mao,
   propriedades com entrada aleatoria, estresse). Depois: os mesmos testes sobre a nova, sem
   mudar nenhum golden.
2. Comparacao entre as duas versoes sobre as mesmas 20.000 entradas aleatorias (resumo da tela por
   semente, `propriedades.rs`, testes `#[ignore]`). Inicialmente 63 divergiam (0,3%).
3. Cada divergencia foi reduzida ao menor trecho (`scripts/minimizar-divergencia.py`) e comparada
   com o tmux 3.8 como referencia independente (`scripts/referencia-tmux.sh`,
   `scripts/classificar-divergencias.py`).

Resultado:

- 1 bug do upstream na 1.3.2: `CSI g` sem parametro era ignorado. Corrigido pelo patch
  `hrafn-0001`, com teste de regressao em `hrafn-emu`. Restaram 32 divergencias.
- 26 divergencias em que a 1.3.2 concorda com o tmux e a 1.0.1 e que difere (`ESC 9` e `ESC 6`,
  marcas combinantes hebraicas): a nova esta certa.
- 6 em que os tres discordam entre si: caractere largo na ultima coluna com autowrap desligado
  (`CSI ? 7 l`). Caso de canto sem consenso; nao tratado.
- Nenhuma regressao em relacao ao tmux alem do bug corrigido.

## Como repetir ao atualizar o libghostty-vt

```sh
# Em cada versao (antigo e novo), gravar o resumo da tela por semente:
HRAFN_ITERACOES=20000 HRAFN_DIGESTS_OUT=/caminho/antigo.txt \
  cargo test --release -p hrafn-emu --test propriedades -- --ignored gravar_resumos
# idem para o novo e comparar:
diff antigo.txt novo.txt
# Para classificar as divergencias (precisa do exemplo `tela` compilado nas duas versoes e do tmux):
cargo build --release -p hrafn-emu --example tela
HRAFN_SEMENTES=1,2,3 HRAFN_ENTRADAS_DIR=/caminho cargo test --release -p hrafn-emu \
  --test propriedades -- --ignored gravar_entradas_das_sementes
scripts/classificar-divergencias.py ANTIGO_BIN NOVO_BIN /caminho 1,2,3
```

## Pendencias conhecidas

- A `Celula` ainda so tem texto e a marca de espacadora (sem cor nem estilo). A ligacao ja
  expoe estilo; sera usado quando o TUI e o GUI precisarem.
- Windows: o build com Zig no Windows (MSVC) tem patches do herdr (`0004`) mas nao foi testado
  aqui. Entra na Fase 1.
- Os 6 casos de canto acima.

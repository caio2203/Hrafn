//! Corpus de saida real de programas: os bytes gravados em `tests/fixtures/*.bin` (ver
//! `scripts/gerar-fixtures.py`) precisam produzir exatamente a tela gravada em `*.txt`
//! (golden), qualquer que seja a forma de fatiar os bytes na entrada.
//!
//! Para criar ou atualizar os golden depois de mudar as fixtures:
//!     HRAFN_ATUALIZAR_GOLDEN=1 cargo test -p hrafn-emu --test corpus
//! e revise o resultado a olho antes de versionar: o golden nao e verdade absoluta, e so a
//! tela que o emulador produziu.

use hrafn_emu::{Emulador, GhosttyEmu};
use std::fs;
use std::path::PathBuf;

const COLUNAS: u16 = 80;
const LINHAS: u16 = 24;

fn dir_fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let mut lista: Vec<(String, Vec<u8>)> = fs::read_dir(dir_fixtures())
        .expect("ler tests/fixtures")
        .filter_map(|e| {
            let caminho = e.ok()?.path();
            if caminho.extension()? != "bin" {
                return None;
            }
            let nome = caminho.file_stem()?.to_string_lossy().into_owned();
            Some((nome, fs::read(&caminho).expect("ler fixture")))
        })
        .collect();
    lista.sort();
    lista
}

/// Alimenta o emulador em pedacos de `pedaco` bytes e devolve a tela mais o cursor como texto.
fn renderizar(bytes: &[u8], pedaco: usize) -> String {
    let mut e = GhosttyEmu::novo(COLUNAS, LINHAS).unwrap();
    for parte in bytes.chunks(pedaco.max(1)) {
        e.alimentar(parte);
    }
    let g = e.ler_grade().unwrap();
    format!(
        "{}\n--\ncursor={},{}\n",
        g.para_texto(),
        g.cursor.0,
        g.cursor.1
    )
}

fn tela(nome: &str) -> String {
    let (_, bytes) = fixtures()
        .into_iter()
        .find(|(n, _)| n == nome)
        .unwrap_or_else(|| panic!("fixture {nome} ausente"));
    renderizar(&bytes, bytes.len())
}

#[test]
fn ha_fixtures_suficientes() {
    // Protege contra um diretorio vazio fazer todos os testes passarem sem testar nada.
    assert!(fixtures().len() >= 12, "fixtures: {}", fixtures().len());
}

#[test]
fn corpus_confere_com_o_golden_em_qualquer_fatiamento() {
    let atualizar = std::env::var_os("HRAFN_ATUALIZAR_GOLDEN").is_some();
    for (nome, bytes) in fixtures() {
        let golden = dir_fixtures().join(format!("{nome}.txt"));
        let inteiro = renderizar(&bytes, bytes.len());
        if atualizar {
            fs::write(&golden, &inteiro).expect("gravar golden");
            continue;
        }
        let esperado = fs::read_to_string(&golden).unwrap_or_else(|_| {
            panic!("golden {nome}.txt ausente; gere com HRAFN_ATUALIZAR_GOLDEN=1")
        });
        assert_eq!(inteiro, esperado, "fixture {nome}, entrada inteira");
        for pedaco in [1, 2, 3, 5, 7, 16, 64, 1000] {
            assert_eq!(
                renderizar(&bytes, pedaco),
                esperado,
                "fixture {nome}, pedacos de {pedaco} bytes"
            );
        }
    }
}

// Verificacoes escritas a mao a partir do que o programa deve mostrar, independentes do golden.

#[test]
fn rolagem_mostra_o_fim_da_saida() {
    let t = tela("rolagem");
    let linhas: Vec<&str> = t.lines().collect();
    // 60 linhas numa tela de 24: sobram as ultimas 23 mais a linha do cursor, vazia.
    assert_eq!(linhas[0], "38");
    assert_eq!(linhas[22], "60");
    assert!(t.ends_with("cursor=0,23\n"), "{t}");
}

#[test]
fn cursor_move_e_sobrescreve() {
    let t = tela("cursor");
    let linhas: Vec<&str> = t.lines().collect();
    assert_eq!(linhas[0], "abcdeZ");
    assert_eq!(linhas[1], "Linha2");
}

#[test]
fn utf8_largo_e_combinante() {
    let t = tela("utf8");
    let linhas: Vec<&str> = t.lines().collect();
    assert_eq!(linhas[0], "日本語 ok");
    assert_eq!(linhas[1], "é ñ ü");
    assert!(linhas[2].ends_with("familia"), "{:?}", linhas[2]);
    assert_eq!(linhas[3], "e\u{301} combinado");
}

#[test]
fn tabs_backspace_e_retorno_de_carro() {
    let t = tela("tabs_e_backspace");
    let linhas: Vec<&str> = t.lines().collect();
    assert_eq!(linhas[0], "a       b       c");
    assert_eq!(linhas[1], "ZXc");
}

#[test]
fn tela_alternativa_restaura_a_principal() {
    let t = tela("tela_alternativa");
    let linhas: Vec<&str> = t.lines().collect();
    assert_eq!(linhas[0], "principal");
    assert_eq!(linhas[1], "volta");
    assert!(!t.contains('X'), "conteudo da tela alternativa vazou: {t}");
}

#[test]
fn limpar_tela_e_progresso() {
    assert!(tela("apagar_tela").starts_with("limpo\n"));
    assert!(tela("progresso").starts_with("progresso 3/3\n"));
}

#[test]
fn linha_longa_quebra_em_80_colunas() {
    let t = tela("linha_longa");
    let linhas: Vec<&str> = t.lines().collect();
    assert_eq!(linhas[0].len(), 80);
    assert_eq!(linhas[1].len(), 80);
    assert_eq!(linhas[2].len(), 40);
    assert!(linhas[2].ends_with('7'));
}

//! Propriedade da repintura: `repintar(A)` alimentado num emulador novo B deixa B com a mesma
//! grade e o mesmo cursor de A, sobre entrada aleatoria e sobre a saida gravada de programas reais.
//! Mais iteracoes: HRAFN_ITERACOES=5000 cargo test -p hrafn-emu --test repintura

mod comum;
use comum::{fatiar, gerar_entrada, Aleatorio};
use hrafn_emu::{Emulador, GhosttyEmu, Repintura};
use std::fs;
use std::path::PathBuf;

const HISTORICO: usize = 1000;

fn iteracoes(padrao: usize) -> usize {
    std::env::var("HRAFN_ITERACOES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(padrao)
}

fn conferir(a: &GhosttyEmu, colunas: u16, linhas: u16, contexto: &str) {
    let pintura = a.repintar(HISTORICO).expect("repintar");
    let mut b = GhosttyEmu::novo(colunas, linhas).unwrap();
    b.alimentar(&pintura);
    // O historico tambem tem de chegar: repintar B tem de dar a mesma pintura que repintar A.
    assert_eq!(
        b.repintar(HISTORICO).unwrap(),
        pintura,
        "historico diferente: {contexto}"
    );
    let (ga, gb) = (a.ler_grade().unwrap(), b.ler_grade().unwrap());
    assert_eq!(
        gb.para_texto(),
        ga.para_texto(),
        "tela diferente: {contexto}"
    );
    assert_eq!(gb.cursor, ga.cursor, "cursor diferente: {contexto}");
    // Estilo (cor e atributos) ainda nao esta na grade; as celulas devem coincidir no texto.
    // Celula vazia e celula com espaco sao a mesma coisa na tela: a pintura escreve espacos.
    let norm = |t: &str| {
        if t == " " {
            String::new()
        } else {
            t.to_string()
        }
    };
    let igual = |i: usize| {
        // O marcador "espacadora" de uma celula vazia (cabeca de caractere largo que quebrou a
        // linha) e detalhe interno que a pintura nao reproduz e nao muda o que se ve.
        norm(&ga.celulas[i].texto) == norm(&gb.celulas[i].texto)
    };
    if let Some(i) = (0..ga.celulas.len()).find(|&i| !igual(i)) {
        panic!(
            "celula {i} (col {}, linha {}) diferente: {:?} contra {:?}: {contexto}",
            i % usize::from(colunas),
            i / usize::from(colunas),
            ga.celulas[i],
            gb.celulas[i]
        );
    }
}

#[test]
fn repintura_de_entrada_aleatoria_reproduz_a_tela() {
    for it in 0..iteracoes(300) {
        let mut r = Aleatorio::novo(0xA11CE + it as u64);
        let (colunas, linhas) = (r.faixa(2, 100) as u16, r.faixa(2, 40) as u16);
        let entrada = gerar_entrada(&mut r, 4000);
        let mut a = GhosttyEmu::novo(colunas, linhas).unwrap();
        for parte in fatiar(&mut r, &entrada) {
            a.alimentar(&parte);
        }
        conferir(&a, colunas, linhas, &format!("iteracao {it}"));
    }
}

#[test]
fn repintura_das_gravacoes_de_programas_reais() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for e in fs::read_dir(dir).unwrap() {
        let caminho = e.unwrap().path();
        if caminho.extension().is_none_or(|x| x != "bin") {
            continue;
        }
        let mut a = GhosttyEmu::novo(80, 24).unwrap();
        a.alimentar(&fs::read(&caminho).unwrap());
        conferir(&a, 80, 24, &caminho.display().to_string());
        n += 1;
    }
    assert!(n >= 13, "esperava as fixtures, achei {n}");
}

#[test]
fn historico_e_tela_alternativa() {
    let mut a = GhosttyEmu::novo(40, 10).unwrap();
    for i in 0..50 {
        a.alimentar(format!("linha {i}\r\n").as_bytes());
    }
    a.alimentar(b"\x1b[?1049h\x1b[2J\x1b[5;5Hvim aberto\x1b]2;meu titulo\x07");
    conferir(&a, 40, 10, "alternativa");
    let p = a.repintar(HISTORICO).unwrap();
    assert!(String::from_utf8_lossy(&p).contains("meu titulo"));
    // saindo da alternativa, o historico da primaria aparece na pintura
    a.alimentar(b"\x1b[?1049l");
    let p = a.repintar(HISTORICO).unwrap();
    assert!(
        String::from_utf8_lossy(&p).contains("linha 3\r"),
        "historico ausente"
    );
    conferir(&a, 40, 10, "primaria com historico");
}

#[test]
fn continuacao_guarda_o_escape_incompleto() {
    let mut a = GhosttyEmu::novo(40, 5).unwrap();
    a.alimentar(b"abc");
    assert!(a.continuacao().unwrap().is_empty());
    a.alimentar(b"\x1b[3");
    let c = a.continuacao().unwrap();
    assert!(c.ends_with(b"\x1b[3"), "continuacao: {c:?}");
}

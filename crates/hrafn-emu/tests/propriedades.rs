//! Testes de propriedades do emulador com entrada aleatoria (semente fixa, reproduzivel).
//!
//! Nao comparam com uma tela esperada: verificam o que deve valer para QUALQUER entrada.
//! Para rodar mais iteracoes: HRAFN_ITERACOES=5000 cargo test -p hrafn-emu --test propriedades
//! Se um teste falhar, a mensagem traz a semente e a iteracao para reproduzir.

use hrafn_emu::{Emulador, GhosttyEmu, Grade};

/// Gerador xorshift64*: sem dependencias externas e totalmente deterministico.
struct Aleatorio(u64);

impl Aleatorio {
    fn novo(semente: u64) -> Self {
        Self(semente.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn proximo(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn ate(&mut self, limite: usize) -> usize {
        (self.proximo() % limite as u64) as usize
    }
    fn faixa(&mut self, minimo: usize, maximo: usize) -> usize {
        minimo + self.ate(maximo - minimo + 1)
    }
}

/// Trechos que um terminal de verdade recebe: texto, controles, CSI, OSC, UTF-8 e lixo.
fn gerar_entrada(r: &mut Aleatorio, tamanho_max: usize) -> Vec<u8> {
    let alvo = r.faixa(0, tamanho_max);
    let mut saida = Vec::with_capacity(alvo + 16);
    while saida.len() < alvo {
        match r.ate(10) {
            0 | 1 => {
                for _ in 0..r.faixa(1, 20) {
                    saida.push(0x20 + r.ate(0x5F) as u8);
                }
            }
            2 => saida.extend_from_slice(b"\r\n"),
            3 => saida.push([0x07, 0x08, 0x09, 0x0B, 0x0C, 0x0E, 0x0F, 0x1A][r.ate(8)]),
            4 | 5 => {
                // CSI com parametros numericos: ESC [ n ; m <final>
                saida.extend_from_slice(b"\x1b[");
                for i in 0..r.ate(4) {
                    if i > 0 {
                        saida.push(b';');
                    }
                    saida.extend_from_slice(r.ate(300).to_string().as_bytes());
                }
                let finais = b"@ABCDEFGHJKLMPSTXZ`abdefghlmnpqrstu";
                saida.push(finais[r.ate(finais.len())]);
            }
            6 => {
                // OSC terminado por BEL ou ST
                saida.extend_from_slice(b"\x1b]");
                saida.extend_from_slice(r.ate(10).to_string().as_bytes());
                saida.push(b';');
                for _ in 0..r.ate(30) {
                    saida.push(b'a' + r.ate(26) as u8);
                }
                if r.ate(2) == 0 {
                    saida.push(0x07);
                } else {
                    saida.extend_from_slice(b"\x1b\\");
                }
            }
            7 => {
                let trecho = [
                    "日本語",
                    "é",
                    "e\u{301}",
                    "👨\u{200d}👩\u{200d}👧",
                    "ñ",
                    "🙂",
                    "\u{200b}",
                ];
                saida.extend_from_slice(trecho[r.ate(trecho.len())].as_bytes());
            }
            8 => {
                // Lixo: bytes arbitrarios, inclusive UTF-8 invalido.
                for _ in 0..r.faixa(1, 8) {
                    saida.push(r.ate(256) as u8);
                }
            }
            _ => {
                // Modos e escolha de tela: DECSET/DECRST, RIS, DECSTBM, alt screen.
                let c: &[u8] = [
                    &b"\x1b[?1049h"[..],
                    b"\x1b[?1049l",
                    b"\x1b[?25l",
                    b"\x1b[?25h",
                    b"\x1b[?7l",
                    b"\x1b[?7h",
                    b"\x1b[?2004h",
                    b"\x1bc",
                    b"\x1b[3;20r",
                    b"\x1b[r",
                    b"\x1b7",
                    b"\x1b8",
                    b"\x1bM",
                    b"\x1b[c",
                    b"\x1b[6n",
                ][r.ate(15)];
                saida.extend_from_slice(c);
            }
        }
    }
    saida
}

fn iteracoes(padrao: usize) -> usize {
    std::env::var("HRAFN_ITERACOES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(padrao)
}

fn fatiar(r: &mut Aleatorio, bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut partes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let n = r.faixa(1, 17).min(bytes.len() - i);
        partes.push(bytes[i..i + n].to_vec());
        i += n;
    }
    partes
}

fn invariantes(g: &Grade, colunas: u16, linhas: u16, contexto: &str) {
    assert_eq!(
        (g.colunas, g.linhas),
        (colunas, linhas),
        "tamanho: {contexto}"
    );
    assert_eq!(
        g.celulas.len(),
        usize::from(colunas) * usize::from(linhas),
        "celulas: {contexto}"
    );
    assert!(g.cursor.0 < colunas, "cursor x fora da grade: {contexto}");
    assert!(g.cursor.1 < linhas, "cursor y fora da grade: {contexto}");
    for (i, c) in g.celulas.iter().enumerate() {
        assert!(!c.texto.contains('\0'), "NUL na celula {i}: {contexto}");
        assert!(
            !(c.espacadora && !c.texto.is_empty()),
            "espacadora com texto na celula {i}: {contexto}"
        );
    }
    // Nao pode entrar em panico nem devolver linhas fora da grade.
    let _ = g.para_texto();
    assert!(g.linha_como_texto(linhas).is_none());
}

fn novo(colunas: u16, linhas: u16) -> GhosttyEmu {
    GhosttyEmu::novo(colunas, linhas).expect("criar emulador")
}

#[test]
fn entrada_aleatoria_nunca_quebra_as_invariantes() {
    for it in 0..iteracoes(300) {
        let mut r = Aleatorio::novo(1000 + it as u64);
        let entrada = gerar_entrada(&mut r, 4096);
        let mut e = novo(80, 24);
        e.alimentar(&entrada);
        let g = e.ler_grade().unwrap();
        invariantes(&g, 80, 24, &format!("semente {} iteracao {it}", 1000 + it));
    }
}

#[test]
fn fatiar_a_entrada_nao_muda_o_resultado() {
    for it in 0..iteracoes(300) {
        let mut r = Aleatorio::novo(50_000 + it as u64);
        let entrada = gerar_entrada(&mut r, 3000);
        let mut inteiro = novo(80, 24);
        inteiro.alimentar(&entrada);
        let mut picado = novo(80, 24);
        for parte in fatiar(&mut r, &entrada) {
            picado.alimentar(&parte);
        }
        assert_eq!(
            inteiro.ler_grade().unwrap(),
            picado.ler_grade().unwrap(),
            "semente {} iteracao {it}: o fatiamento mudou a tela",
            50_000 + it
        );
    }
}

#[test]
fn mesma_entrada_da_mesma_tela() {
    for it in 0..iteracoes(100) {
        let mut r = Aleatorio::novo(90_000 + it as u64);
        let entrada = gerar_entrada(&mut r, 3000);
        let (mut a, mut b) = (novo(80, 24), novo(80, 24));
        a.alimentar(&entrada);
        b.alimentar(&entrada);
        assert_eq!(
            a.ler_grade().unwrap(),
            b.ler_grade().unwrap(),
            "iteracao {it}"
        );
    }
}

#[test]
fn redimensionar_no_meio_do_fluxo_mantem_as_invariantes() {
    for it in 0..iteracoes(200) {
        let semente = 200_000 + it as u64;
        let mut r = Aleatorio::novo(semente);
        let (mut colunas, mut linhas) = (80u16, 24u16);
        let mut e = novo(colunas, linhas);
        for passo in 0..r.faixa(2, 8) {
            e.alimentar(&gerar_entrada(&mut r, 800));
            colunas = r.faixa(1, 250) as u16;
            linhas = r.faixa(1, 80) as u16;
            e.redimensionar(colunas, linhas).unwrap();
            let g = e.ler_grade().unwrap();
            invariantes(
                &g,
                colunas,
                linhas,
                &format!("semente {semente} passo {passo} tamanho {colunas}x{linhas}"),
            );
        }
    }
}

#[test]
fn respostas_ao_pty_ficam_dentro_do_teto() {
    for it in 0..iteracoes(100) {
        let mut r = Aleatorio::novo(300_000 + it as u64);
        let mut e = novo(80, 24);
        for _ in 0..20 {
            e.alimentar(&gerar_entrada(&mut r, 2000));
        }
        let total: usize = e.respostas_pendentes().iter().map(Vec::len).sum();
        assert!(total <= 64 * 1024, "iteracao {it}: {total} bytes pendentes");
    }
}

#[test]
fn sequencia_gigante_sem_fim_nao_trava_e_o_terminal_se_recupera() {
    // Um programa hostil abre OSC, DCS e APC e despeja megabytes sem terminar. O emulador nao
    // pode travar nem crescer sem limite, e deve voltar ao normal quando o terminador chegar.
    let lixo = vec![b'a'; 3 * 1024 * 1024];
    for abertura in [&b"\x1b]0;"[..], b"\x1bP", b"\x1b_G"] {
        let mut e = novo(80, 24);
        e.alimentar(abertura);
        e.alimentar(&lixo);
        e.alimentar(b"\x1b\\");
        e.alimentar(b"\x1b[2J\x1b[Hvivo");
        let g = e.ler_grade().unwrap();
        invariantes(&g, 80, 24, "sequencia gigante");
        assert!(
            g.para_texto().contains("vivo"),
            "terminal nao se recuperou depois de {abertura:?}: {:?}",
            g.para_texto()
        );
    }
}

#[test]
fn muita_saida_comum_termina_e_a_tela_mostra_o_fim() {
    let mut e = novo(80, 24);
    let mut texto = Vec::new();
    for i in 0..200_000 {
        texto.extend_from_slice(format!("linha {i}\r\n").as_bytes());
    }
    e.alimentar(&texto);
    let g = e.ler_grade().unwrap();
    invariantes(&g, 80, 24, "muita saida");
    assert!(g.para_texto().contains("linha 199999"));
}

#[test]
fn tamanhos_extremos_sao_aceitos_ou_recusados_sem_panico() {
    for (c, l) in [(1u16, 1u16), (1, 500), (500, 1), (1000, 300), (u16::MAX, 1)] {
        // Recusar o tamanho e aceitavel; entrar em panico nao.
        if let Ok(mut e) = GhosttyEmu::novo(c, l) {
            e.alimentar(b"abc\r\ndef\x1b[5;5Hx");
            if let Ok(g) = e.ler_grade() {
                invariantes(&g, c, l, &format!("{c}x{l}"));
            }
        }
    }
}

// ---- Comparacao entre versoes do libghostty-vt -------------------------------------------
// Nao fazem parte da suite normal (#[ignore]). Servem para trocar a ligacao com o Ghostty:
// grava-se o resumo da tela por semente antes e depois da troca, e comparam-se os arquivos.
//   HRAFN_DIGESTS_OUT=/caminho/antes.txt cargo test --release -p hrafn-emu --test propriedades \
//       -- --ignored gravar_resumos
// Para ver uma semente que divergiu: HRAFN_SEMENTE=123 ... -- --ignored mostrar_semente

fn resumo(g: &Grade) -> u64 {
    // FNV-1a de 64 bits sobre tamanho, cursor e cada celula.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mistura = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mistura(&g.colunas.to_le_bytes());
    mistura(&g.linhas.to_le_bytes());
    mistura(&g.cursor.0.to_le_bytes());
    mistura(&g.cursor.1.to_le_bytes());
    for c in &g.celulas {
        mistura(c.texto.as_bytes());
        mistura(&[u8::from(c.espacadora), 0xff]);
    }
    h
}

fn tela_da_semente(semente: u64) -> Grade {
    let mut r = Aleatorio::novo(semente);
    let mut e = novo(80, 24);
    e.alimentar(&gerar_entrada(&mut r, 4096));
    e.ler_grade().unwrap()
}

#[test]
#[ignore]
fn gravar_resumos() {
    let destino = std::env::var("HRAFN_DIGESTS_OUT").expect("defina HRAFN_DIGESTS_OUT");
    let mut saida = String::new();
    for semente in 0..iteracoes(5000) as u64 {
        saida.push_str(&format!(
            "{semente} {:016x}\n",
            resumo(&tela_da_semente(semente))
        ));
    }
    std::fs::write(destino, saida).unwrap();
}

#[test]
#[ignore]
fn mostrar_semente() {
    let semente: u64 = std::env::var("HRAFN_SEMENTE").unwrap().parse().unwrap();
    let mut r = Aleatorio::novo(semente);
    let entrada = gerar_entrada(&mut r, 4096);
    if let Ok(destino) = std::env::var("HRAFN_ENTRADA_OUT") {
        std::fs::write(destino, &entrada).unwrap();
    }
    println!("ENTRADA {:?}", String::from_utf8_lossy(&entrada));
    let g = tela_da_semente(semente);
    println!("CURSOR {:?}\n{}", g.cursor, g.para_texto());
}

#[test]
#[ignore]
fn gravar_entradas_das_sementes() {
    // HRAFN_SEMENTES="171,303" HRAFN_ENTRADAS_DIR=/caminho: grava <semente>.bin para cada uma.
    let lista = std::env::var("HRAFN_SEMENTES").expect("defina HRAFN_SEMENTES");
    let dir = std::env::var("HRAFN_ENTRADAS_DIR").expect("defina HRAFN_ENTRADAS_DIR");
    for semente in lista
        .split(',')
        .filter_map(|s| s.trim().parse::<u64>().ok())
    {
        let mut r = Aleatorio::novo(semente);
        std::fs::write(format!("{dir}/{semente}.bin"), gerar_entrada(&mut r, 4096)).unwrap();
    }
}

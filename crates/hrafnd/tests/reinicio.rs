//! Reinicio do daemon no meio de saida grande: binarios reais, holder real, `kill -9` so do
//! hrafnd. Cobre a cauda inteira ate o ultimo byte, a grade refeita na adocao e a cauda de
//! 1 MiB cortada no meio de um escape.

mod comum;

use comum::*;
use hrafn_holder::proto as hp;
use hrafn_proto::quadro::{self, SNAPSHOT};
use serde_json::json;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::thread::sleep;
use std::time::{Duration, Instant};

const CAUDA: u64 = 1 << 20;
const PRAZO_LONGO: Duration = Duration::from_secs(60);

fn vivo(pid: i32) -> bool {
    // SAFETY: kill com sinal 0 so testa a existencia.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Conexao direta com o holder (so valida com o daemon morto: o holder atende uma por vez).
struct ViaHolder {
    fluxo: UnixStream,
    dec: hp::Decodificador,
}

impl ViaHolder {
    fn conectar(amb: &Ambiente) -> Self {
        let fluxo =
            UnixStream::connect(hrafn_proto::caminhos::socket_holder(&amb.dir)).expect("holder");
        fluxo
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut h = Self {
            fluxo,
            dec: hp::Decodificador::default(),
        };
        h.enviar(0, &hp::Comando::Hello { versao: hp::VERSAO });
        match h.proximo() {
            hp::Evento::Welcome { .. } => {}
            o => panic!("esperava WELCOME, veio {o:?}"),
        }
        h
    }

    fn enviar(&mut self, id: u32, c: &hp::Comando) {
        self.fluxo.write_all(&c.codificar(id)).unwrap();
    }

    fn proximo(&mut self) -> hp::Evento {
        let q = hrafn_holder::servidor::ler_quadro(&mut self.fluxo, &mut self.dec)
            .expect("ler do holder")
            .expect("holder fechou");
        hp::Evento::de_quadro(&q).expect("evento do holder")
    }

    fn lista(&mut self) -> Vec<hp::InfoTerminal> {
        self.enviar(0, &hp::Comando::List);
        loop {
            if let hp::Evento::Lista(l) = self.proximo() {
                return l;
            }
        }
    }

    /// Espera o terminal `id` ter emitido `total` bytes e devolve `(inicio, cauda)`.
    fn cauda_ate(&mut self, id: u32, total: Option<u64>) -> (u64, Vec<u8>) {
        let fim = Instant::now() + PRAZO_LONGO;
        let info = loop {
            let i = self
                .lista()
                .into_iter()
                .find(|i| i.terminal == id)
                .expect("terminal no holder");
            if total.is_none_or(|t| i.fim == t) {
                break i;
            }
            assert!(
                Instant::now() < fim,
                "holder parou em fim={}, esperado {total:?}",
                i.fim
            );
            sleep(Duration::from_millis(100));
        };
        self.enviar(
            id,
            &hp::Comando::Attach {
                offset: info.inicio,
            },
        );
        let mut dados = Vec::new();
        while info.inicio + (dados.len() as u64) < info.fim {
            if let hp::Evento::Output { offset, dados: d } = self.proximo() {
                assert_eq!(offset, info.inicio + dados.len() as u64, "saida com buraco");
                dados.extend_from_slice(&d);
            }
        }
        (info.inicio, dados)
    }
}

/// Tira escapes CSI e OSC de uma sequencia de bytes (o suficiente para ler o texto de um snapshot).
fn texto_puro(b: &[u8]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != 0x1b {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b.get(i) {
            Some(b'[') => {
                i += 1;
                while i < b.len() && !(0x40..=0x7e).contains(&b[i]) {
                    i += 1;
                }
                i += 1;
            }
            Some(b']') => {
                i += 1;
                while i < b.len() && b[i] != 0x07 && !(b[i] == 0x1b && b.get(i + 1) == Some(&b'\\'))
                {
                    i += 1;
                }
                i += if b.get(i) == Some(&0x07) { 1 } else { 2 };
            }
            Some(_) => i += 1,
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Anexa e devolve o texto puro do SNAPSHOT e o texto da grade do visor depois dele.
fn snapshot_do_anexo(c: &mut Cliente, terminal: &str, colunas: u16) -> (String, String) {
    let (canal, _) = c.attach(terminal, colunas, 24);
    let mut v = Visor::novo();
    let mut bytes_snap = Vec::new();
    c.consumir_com(Duration::from_millis(800), 10_000, true, |q| {
        if q.canal != canal {
            return;
        }
        if q.tipo == SNAPSHOT {
            bytes_snap = quadro::ler_snapshot(&q.corpo).unwrap().1.to_vec();
        }
        v.aplicar(q);
    });
    let grade = v.texto();
    c.detach(canal);
    (texto_puro(&bytes_snap), grade)
}

/// Roda `script` (bash) num terminal `colunas` x 24 e devolve o id.
fn rodar_bash(c: &mut Cliente, script: &str, colunas: u16) -> String {
    c.run(json!({"comando": ["bash", "-c", script], "colunas": colunas, "linhas": 24}))
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "o PTY do macOS acrescenta \\r em saida grande e o teste confere o total exato de bytes; nao da para validar sem um Mac"
)]
fn reinicio_no_meio_de_saida_grande_mantem_a_cauda_inteira() {
    const N: u64 = 60_000;
    // Linha: "L%07d " (9) + 61 'x' = 70 colunas, mais \r\n do PTY = 72 bytes.
    const POR_LINHA: u64 = 72;
    const FINAL: &str = "FIM-DA-SAIDA";
    let total = N * POR_LINHA + (FINAL.len() as u64 + 2);

    let amb = Ambiente::novo();
    let mut d1 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let script = format!(
        "P=$(printf 'x%.0s' $(seq 1 61)); \
         for ((i=1;i<={N};i++)); do printf 'L%07d %s\\n' $i \"$P\"; \
           if ((i % 3000 == 0)); then sleep 0.25; fi; done; \
         echo {FINAL}; read x; echo \"GOT=$x\"; exec sleep 600"
    );
    let t = rodar_bash(&mut c, &script, 80);
    let pid = c.info(&t)["pid"].as_i64().unwrap() as i32;

    // Espera a saida passar de ~1/4 e mata o daemon no meio dela.
    let fim = Instant::now() + PRAZO_LONGO;
    loop {
        let tela = c.ler_texto(&t);
        let ultimo = tela
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix('L')?.get(..7)?.parse::<u64>().ok());
        if ultimo.is_some_and(|n| n >= N / 4) {
            assert!(ultimo.unwrap() < N, "a saida acabou antes do kill");
            break;
        }
        assert!(Instant::now() < fim, "saida nao andou; tela:\n{tela}");
        sleep(Duration::from_millis(20));
    }
    drop(c);
    d1.matar();
    assert!(vivo(pid), "o shell morreu junto com o hrafnd");

    // O holder segue recebendo: a cauda tem de acabar exatamente no ultimo byte produzido.
    let id_holder: u32 = t.trim_start_matches('t').parse().unwrap();
    let (inicio, cauda) = ViaHolder::conectar(&amb).cauda_ate(id_holder, Some(total));
    assert_eq!(cauda.len() as u64, CAUDA, "a cauda deve ter exatos 1 MiB");
    assert_eq!(inicio, total - CAUDA);
    assert!(
        cauda.ends_with(format!("{FINAL}\r\n").as_bytes()),
        "a cauda nao termina no marcador final"
    );
    // Tudo que esta na cauda e linha numerada em sequencia (a primeira pode estar cortada).
    let texto = String::from_utf8(cauda).expect("cauda UTF-8");
    let mut esperado: Option<u64> = None;
    for l in texto.split("\r\n").skip(1) {
        if l == FINAL || l.is_empty() {
            continue;
        }
        let n: u64 = l[1..8].parse().expect("linha numerada");
        if let Some(e) = esperado {
            assert_eq!(n, e, "buraco na cauda");
        }
        esperado = Some(n + 1);
    }
    assert_eq!(esperado, Some(N + 1), "a cauda nao chega na ultima linha");
    assert!(vivo(pid));

    // Novo hrafnd: adota, refaz a grade e o terminal segue funcionando.
    let _d2 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let tela = c.esperar_texto(&t, FINAL, PRAZO_LONGO);
    let linhas: Vec<&str> = tela.lines().collect();
    assert_eq!(*linhas.last().unwrap(), FINAL, "tela:\n{tela}");
    for (k, l) in linhas[..linhas.len() - 1].iter().rev().enumerate() {
        let n = N - k as u64;
        assert_eq!(*l, format!("L{n:07} {}", "x".repeat(61)), "linha {k}");
    }
    assert_eq!(c.info(&t)["pid"].as_i64().unwrap() as i32, pid);
    c.ok("terminal.send", json!({"terminal": t, "texto": "ping\n"}));
    let tela = c.esperar_texto(&t, "GOT=ping", PRAZO);

    // Um attach novo recebe um snapshot igual a grade do daemon.
    let (_, grade) = snapshot_do_anexo(&mut c, &t, 80);
    assert_eq!(grade, tela, "o snapshot do attach difere de terminal.read");
}

/// Programa de uma variante: gera linhas numeradas com escapes longos, marcador final, e dorme.
struct Variante {
    nome: &'static str,
    /// Trecho de bash que imprime a linha `$i` (sem o fim de linha).
    linha: &'static str,
    /// Texto visivel esperado da linha `n`.
    visivel: fn(u32) -> String,
    n: u32,
    colunas: u16,
    /// Bytes de cada linha (com o \r\n do PTY).
    bytes_linha: u64,
    /// Posicao dentro da linha onde o corte da cauda de 1 MiB deve cair.
    corte_em: u64,
    /// Confere que o corte caiu onde o teste quer (dentro do escape ou do caractere).
    corte_ok: fn(&[u8]) -> bool,
}

const TITULO: &str = "T"; // repetido 1500 vezes pelo script

fn rodar_variante(v: &Variante) {
    // Uma linha de enchimento no comeco faz o corte da cauda cair em `corte_em` de uma linha.
    let fim_len = ("FIM-".len() + v.nome.len() + 2) as u64;
    let sem_enchimento = v.n as u64 * v.bytes_linha + fim_len;
    let l = v.bytes_linha as i128;
    let mut enchimento =
        (v.corte_em as i128 + CAUDA as i128 - sem_enchimento as i128).rem_euclid(l) as u64;
    if enchimento < 3 {
        enchimento += v.bytes_linha;
    }
    let amb = Ambiente::novo();
    let mut d1 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let script = format!(
        "printf 'a%.0s' $(seq 1 {}); printf '\\n'; \
         T=$(printf '{TITULO}%.0s' $(seq 1 1500)); \
         PAR=$(printf '1;2;3;4;5;6;7;8;9;%.0s' $(seq 1 150)); \
         U=$(printf '\u{65e5}%.0s' $(seq 1 450)); \
         for ((i=1;i<={};i++)); do {}; printf '\\n'; done; \
         echo FIM-{}; exec sleep 600",
        enchimento - 2,
        v.n,
        v.linha,
        v.nome
    );
    let t = rodar_bash(&mut c, &script, v.colunas);
    let marca = format!("FIM-{}", v.nome);
    let antes = c.esperar_texto(&t, &marca, PRAZO_LONGO);
    let pid = c.info(&t)["pid"].as_i64().unwrap() as i32;
    drop(c);
    d1.matar();
    assert!(vivo(pid));

    // O corte tem de cair no meio do escape (ou do caractere): confere antes de adotar.
    let id_holder: u32 = t.trim_start_matches('t').parse().unwrap();
    let (inicio, cauda) = ViaHolder::conectar(&amb).cauda_ate(id_holder, None);
    assert!(inicio > 0, "{}: a saida nao passou da cauda", v.nome);
    assert!(
        (v.corte_ok)(&cauda),
        "{}: o corte nao caiu onde o teste quer; inicio da cauda: {:?}",
        v.nome,
        String::from_utf8_lossy(&cauda[..cauda.len().min(40)])
    );

    let _d2 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let depois = c.esperar_texto(&t, &marca, PRAZO_LONGO);
    assert_eq!(
        depois, antes,
        "{}: a grade refeita difere da antiga",
        v.nome
    );

    // O historico do snapshot (a tela de rolagem) nao pode ter lixo: toda linha e a esperada.
    let (snap, _) = snapshot_do_anexo(&mut c, &t, v.colunas);
    let linhas: Vec<&str> = snap
        .split(['\r', '\n'])
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert!(linhas.len() > 100, "{}: snapshot sem historico", v.nome);
    let mut anterior: Option<u32> = None;
    for l in &linhas {
        if *l == marca {
            continue;
        }
        let n: u32 = l
            .get(1..7)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("{}: lixo no snapshot: {l:?}", v.nome));
        assert_eq!(**l, (v.visivel)(n), "{}: linha com lixo", v.nome);
        if let Some(a) = anterior {
            assert_eq!(n, a + 1, "{}: buraco no historico", v.nome);
        }
        anterior = Some(n);
    }
    assert_eq!(anterior, Some(v.n), "{}: faltou a ultima linha", v.nome);
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "o PTY do macOS acrescenta \\r em saida grande e o teste posiciona o corte da cauda por contagem exata de bytes; nao da para validar sem um Mac"
)]
fn cauda_cortada_no_meio_de_osc_longo_nao_deixa_lixo() {
    rodar_variante(&Variante {
        nome: "OSC",
        linha: "printf '\\033]0;%s\\007L%06d texto' \"$T\" $i",
        visivel: |n| format!("L{n:06} texto"),
        n: 1400,
        colunas: 80,
        bytes_linha: 4 + 1500 + 1 + 12 + 2,
        corte_em: 100,
        // Cauda comeca no meio do titulo: ha 'T' antes do primeiro ESC.
        corte_ok: |c| c.first() == Some(&b'T'),
    });
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "o PTY do macOS acrescenta \\r em saida grande e o teste posiciona o corte da cauda por contagem exata de bytes; nao da para validar sem um Mac"
)]
fn cauda_cortada_no_meio_de_csi_com_muitos_parametros_nao_deixa_lixo() {
    rodar_variante(&Variante {
        nome: "CSI",
        linha: "printf '\\033[%s;1mL%06d texto\\033[0m' \"$PAR\" $i",
        visivel: |n| format!("L{n:06} texto"),
        n: 1000,
        colunas: 80,
        bytes_linha: 2 + 2700 + 3 + 12 + 4 + 2,
        corte_em: 1000,
        // Cauda comeca nos parametros: digitos ou ';' antes do primeiro ESC.
        corte_ok: |c| c.first().is_some_and(|b| b.is_ascii_digit() || *b == b';'),
    });
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "o PTY do macOS acrescenta \\r em saida grande e o teste posiciona o corte da cauda por contagem exata de bytes; nao da para validar sem um Mac"
)]
fn cauda_cortada_no_meio_de_utf8_multibyte_nao_deixa_lixo() {
    rodar_variante(&Variante {
        nome: "UTF8",
        linha: "printf 'L%06d %s' $i \"$U\"",
        visivel: |n| format!("L{n:06} {}", "\u{65e5}".repeat(450)),
        n: 1000,
        colunas: 1000,
        bytes_linha: 7 + 450 * 3 + 2,
        // Segundo byte do primeiro caractere (continuacao de UTF-8).
        corte_em: 8,
        // Cauda comeca num byte de continuacao de UTF-8 (10xxxxxx).
        corte_ok: |c| c.first().is_some_and(|b| b & 0xC0 == 0x80),
    });
}

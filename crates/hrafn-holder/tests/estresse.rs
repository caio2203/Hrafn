//! Testes de estresse do PTY: integridade com saida grande, concorrencia, vazamento de
//! descritores e de processos, e redimensionamento em rajada. Dependem de sh, seq e stty.
#![cfg(unix)]

use hrafn_holder::Pty;
use std::io::Read;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn cmd(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_string()).collect()
}

/// Abre um PTY tentando de novo por ate 15 s se o sistema recusar por falta de recurso.
/// O runner de macOS do CI recusou `openpty` (erro -6) com varios PTYs abertos ao mesmo tempo;
/// os PTYs dos outros testes terminam em milissegundos, entao esperar libera vaga. Se o erro
/// persistir apos o prazo, o teste falha mostrando o ultimo erro.
fn abrir_com_tentativas(args: &[&str]) -> Pty {
    let inicio = std::time::Instant::now();
    loop {
        match Pty::abrir(Some(&cmd(args)), 80, 24) {
            Ok(pty) => return pty,
            Err(_) if inicio.elapsed() < Duration::from_secs(15) => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("nao foi possivel abrir o PTY em 15 s: {e:?}"),
        }
    }
}

/// Le tudo ate o fim de arquivo, com prazo para o teste nunca travar a suite.
fn ler_tudo(pty: &Pty, prazo: Duration) -> Vec<u8> {
    let mut leitor = pty.leitor().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut tudo = Vec::new();
        let mut buf = [0u8; 65536];
        while let Ok(n) = leitor.read(&mut buf) {
            if n == 0 {
                break;
            }
            tudo.extend_from_slice(&buf[..n]);
        }
        let _ = tx.send(tudo);
    });
    rx.recv_timeout(prazo)
        .unwrap_or_else(|_| panic!("leitura nao terminou em {prazo:?}"))
}

/// Linhas da saida sem os `\r` do tty. O macOS insere um `\r` a mais em pontos fixos da saida
/// grande (observado no CI), entao a traducao exata de fim de linha so e exigida no Linux;
/// aqui se verifica que nenhum dado se perdeu nem trocou de ordem.
fn linhas_normalizadas(bytes: &[u8]) -> Vec<String> {
    let texto = String::from_utf8(bytes.to_vec()).expect("saida UTF-8");
    #[cfg(target_os = "linux")]
    assert!(!texto.contains("\r\r"), "\\r duplicado no Linux");
    texto
        .replace('\r', "")
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn saida_grande_chega_inteira_e_em_ordem() {
    // ~1,3 MB: bem acima do buffer do PTY, entao o leitor precisa acompanhar o programa.
    const N: usize = 200_000;
    let mut pty = Pty::abrir(Some(&cmd(&["seq", "1", &N.to_string()])), 80, 24).unwrap();
    let bytes = ler_tudo(&pty, Duration::from_secs(60));
    assert_eq!(pty.esperar().unwrap(), 0);
    let linhas = linhas_normalizadas(&bytes);
    assert_eq!(linhas.len(), N, "perdeu ou sobrou linhas");
    for (i, linha) in linhas.iter().enumerate() {
        assert_eq!(
            *linha,
            (i + 1).to_string(),
            "linha {i} fora de ordem ou perdida"
        );
    }
}

#[test]
fn saida_antes_de_sair_nao_se_perde() {
    // O programa escreve e sai na hora: o leitor ainda precisa receber tudo antes do EOF.
    for _ in 0..50 {
        let mut pty = Pty::abrir(Some(&cmd(&["sh", "-c", "seq 1 3000; exit 5"])), 80, 24).unwrap();
        let bytes = ler_tudo(&pty, Duration::from_secs(20));
        assert_eq!(pty.esperar().unwrap(), 5);
        let texto = String::from_utf8(bytes).unwrap();
        assert!(
            texto.ends_with("3000\r\n"),
            "fim perdido: {:?}",
            &texto[texto.len().saturating_sub(40)..]
        );
        assert_eq!(texto.matches("\r\n").count(), 3000);
    }
}

#[test]
fn varios_ptys_ao_mesmo_tempo_nao_se_misturam() {
    const PTYS: usize = 30;
    const LINHAS: usize = 4000;
    let mut threads = Vec::new();
    for k in 0..PTYS {
        threads.push(thread::spawn(move || {
            let formato = format!("T{k}_%g");
            let mut pty = abrir_com_tentativas(&["seq", "-f", &formato, "1", &LINHAS.to_string()]);
            let bytes = ler_tudo(&pty, Duration::from_secs(60));
            pty.esperar().unwrap();
            let linhas = linhas_normalizadas(&bytes);
            assert_eq!(linhas.len(), LINHAS, "pty {k}: contagem de linhas");
            for (i, l) in linhas.iter().enumerate() {
                assert_eq!(
                    *l,
                    format!("T{k}_{}", i + 1),
                    "pty {k}: linha {i} misturada"
                );
            }
        }));
    }
    for t in threads {
        t.join().expect("thread de pty entrou em panico");
    }
}

#[cfg(target_os = "linux")]
fn descritores_abertos() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

#[cfg(target_os = "linux")]
#[test]
fn abrir_e_fechar_muitos_ptys_nao_vaza_descritores() {
    // Aquece (threads de teste, caches do runtime) antes de medir.
    for _ in 0..5 {
        let mut p = Pty::abrir(Some(&cmd(&["true"])), 80, 24).unwrap();
        let _ = ler_tudo(&p, Duration::from_secs(10));
        p.esperar().unwrap();
    }
    let antes = descritores_abertos();
    for _ in 0..300 {
        let mut p = Pty::abrir(Some(&cmd(&["sh", "-c", "echo oi"])), 80, 24).unwrap();
        let _ = ler_tudo(&p, Duration::from_secs(10));
        p.esperar().unwrap();
    }
    // Margem pequena para descritores de outros testes rodando em paralelo na mesma suite.
    let depois = descritores_abertos();
    assert!(
        depois <= antes + 20,
        "vazamento de descritores: {antes} antes, {depois} depois de 300 PTYs"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn soltar_o_pty_encerra_o_programa_sem_deixar_zumbi() {
    let mut pids = Vec::new();
    for _ in 0..40 {
        let pty = Pty::abrir(Some(&cmd(&["sleep", "300"])), 80, 24).unwrap();
        pids.push(pty.pid().expect("pid do filho"));
        drop(pty);
    }
    for pid in pids {
        // Se o filho tivesse sobrado vivo ou zumbi, /proc/<pid> ainda existiria.
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "processo {pid} sobrou depois de soltar o Pty"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn programa_que_termina_e_esperado_nao_vira_zumbi() {
    let mut pids = Vec::new();
    for _ in 0..40 {
        let mut pty = Pty::abrir(Some(&cmd(&["true"])), 80, 24).unwrap();
        pids.push(pty.pid().unwrap());
        let _ = ler_tudo(&pty, Duration::from_secs(10));
        pty.esperar().unwrap();
        drop(pty);
    }
    for pid in pids {
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "processo {pid} sobrou"
        );
    }
}

#[test]
fn fim_do_programa_e_ok_zero_e_nunca_erro() {
    // O helper ler_tudo trata erro como fim; aqui o fim PRECISA ser Ok(0), sem Err (EIO).
    for _ in 0..30 {
        let mut pty = Pty::abrir(Some(&cmd(&["sh", "-c", "echo fim"])), 80, 24).unwrap();
        let mut leitor = pty.leitor().unwrap();
        let mut buf = [0u8; 4096];
        let mut total = 0;
        loop {
            match leitor.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(e) => panic!("fim do programa virou erro em vez de Ok(0): {e}"),
            }
        }
        assert!(total >= 5);
        pty.esperar().unwrap();
    }
}

#[test]
fn rajada_de_redimensionamentos_termina_no_tamanho_final() {
    let mut pty = Pty::abrir(Some(&cmd(&["sh", "-c", "read x; stty size"])), 80, 24).unwrap();
    for i in 0..2000u16 {
        pty.redimensionar(20 + i % 200, 5 + i % 60).unwrap();
    }
    pty.redimensionar(123, 45).unwrap();
    pty.escrever(b"\n").unwrap();
    let saida = String::from_utf8(ler_tudo(&pty, Duration::from_secs(20))).unwrap();
    assert!(saida.contains("45 123"), "saida: {saida:?}");
    pty.esperar().unwrap();
}

#[test]
fn matar_e_esperar_funcionam_mesmo_com_filho_ignorando_sigterm() {
    let mut pty = Pty::abrir(
        Some(&cmd(&["sh", "-c", "trap '' TERM HUP; sleep 300"])),
        80,
        24,
    )
    .unwrap();
    pty.matar().unwrap(); // SIGKILL nao pode ser ignorado
    assert_ne!(pty.esperar().unwrap(), 0);
}

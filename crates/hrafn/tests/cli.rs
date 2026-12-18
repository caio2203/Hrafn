//! A CLI de ponta a ponta: o binario `hrafn` real contra um hrafnd e um holder reais.

mod comum;

use comum::*;
use std::io::{Read, Write};
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[test]
fn run_ls_send_read() {
    let amb = Ambiente::novo();
    // O primeiro comando sobe o daemon sozinho.
    let t = amb.sh("read x; echo GOT=$x; sleep 30");
    assert!(t.starts_with('t'), "id inesperado: {t:?}");
    let ls = amb.ok(&["ls"]);
    let mut linhas = ls.lines();
    let cab = linhas.next().unwrap();
    for c in ["ID", "ESTADO", "PID", "PROCESSO"] {
        assert!(cab.contains(c), "cabecalho sem {c}: {cab}");
    }
    let l = linhas
        .find(|l| l.starts_with(&t))
        .unwrap_or_else(|| panic!("{t} nao esta no ls:\n{ls}"));
    assert!(l.contains("vivo"), "{l}");
    // O texto vai com Enter por padrao e o programa o le.
    amb.ok(&["send", &t, "abc", "def"]);
    let tela = amb.esperar_texto(&t, "GOT=abc def");
    assert!(tela.contains("GOT=abc def"));
    amb.ok(&["read", "--history", &t]);
}

#[test]
fn send_sem_enter_e_com_enter() {
    let amb = Ambiente::novo();
    let t = amb.sh("read x; echo GOT=$x; sleep 30");
    amb.ok(&["send", "--no-enter", &t, "xyz"]);
    // O eco do PTY mostra o que foi digitado, mas o programa ainda nao leu a linha.
    amb.esperar_texto(&t, "xyz");
    sleep(Duration::from_millis(500));
    assert!(!amb.ok(&["read", &t]).contains("GOT="));
    amb.ok(&["send", &t]); // so o Enter
    amb.esperar_texto(&t, "GOT=xyz");
}

#[test]
fn run_com_opcoes() {
    let amb = Ambiente::novo();
    let t = amb.run(&["sh", "-c", "pwd; sleep 30"]);
    amb.esperar_texto(&t, "/");
    let o = amb.hrafn(&[
        "run",
        "--cols",
        "90",
        "--rows",
        "20",
        "--cwd",
        "/",
        "--label",
        "meu",
        "--",
        "sh",
        "-c",
        "pwd; stty size; sleep 30",
    ]);
    assert!(o.status.success());
    let t2 = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let tela = amb.esperar_texto(&t2, "20 90");
    assert!(tela.lines().next().unwrap().trim() == "/", "{tela}");
}

#[test]
fn kill_encerra_o_terminal() {
    let amb = Ambiente::novo();
    let t = amb.sh("sleep 60");
    amb.ok(&["kill", &t]);
    let fim = Instant::now() + Duration::from_secs(20);
    loop {
        let ls = amb.ok(&["ls"]);
        let l = ls.lines().find(|l| l.starts_with(&t)).unwrap().to_string();
        if l.contains("saiu") {
            break;
        }
        assert!(Instant::now() < fim, "terminal nao encerrou: {l}");
        sleep(Duration::from_millis(100));
    }
}

#[test]
fn terminal_inexistente_da_codigo_1_e_mensagem() {
    let amb = Ambiente::novo();
    for args in [
        vec!["read", "t999"],
        vec!["send", "t999", "x"],
        vec!["kill", "t999"],
    ] {
        let o = amb.hrafn(&args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains("terminal inexistente: t999"), "{args:?}: {e}");
        assert!(o.stdout.is_empty());
    }
}

#[test]
fn erros_de_uso_dao_codigo_1() {
    let amb = Ambiente::novo();
    for args in [
        vec![],
        vec!["voar"],
        vec!["run", "--cols", "0"],
        vec!["kill"],
        vec!["send"],
    ] {
        let o = amb.hrafn(&args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).starts_with("hrafn: erro:"));
    }
    // Erro de uso nao precisa de daemon: nada foi iniciado.
    assert!(!amb.dir().exists());
}

#[test]
fn help_mostra_uso_e_aviso_de_seguranca() {
    let amb = Ambiente::novo();
    for flag in ["--help", "-h"] {
        let o = amb.hrafn(&[flag]);
        assert_eq!(o.status.code(), Some(0));
        let s = String::from_utf8_lossy(&o.stdout);
        assert!(s.contains("Uso:"));
        assert!(s.contains("AVISO DE SEGURANÇA"));
        assert!(s.contains("sem filtrar"));
        for c in [
            "run",
            "ls",
            "send",
            "read",
            "kill",
            "attach",
            "connect",
            "--detach-key",
        ] {
            assert!(s.contains(c), "ajuda sem {c}");
        }
    }
    assert!(!amb.dir().exists());
}

fn quadro(canal: u32, tipo: u8, corpo: &[u8]) -> Vec<u8> {
    let mut v = canal.to_le_bytes().to_vec();
    v.push(tipo);
    v.extend_from_slice(&(corpo.len() as u32).to_le_bytes());
    v.extend_from_slice(corpo);
    v
}

fn ler_quadro(r: &mut impl Read) -> (u32, u8, Vec<u8>) {
    let mut h = [0u8; 9];
    r.read_exact(&mut h).expect("cabecalho do quadro");
    let canal = u32::from_le_bytes(h[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(h[5..9].try_into().unwrap()) as usize;
    let mut corpo = vec![0u8; len];
    r.read_exact(&mut corpo).expect("corpo do quadro");
    (canal, h[4], corpo)
}

#[test]
fn connect_e_uma_ponte_de_bytes() {
    let amb = Ambiente::novo();
    let mut filho = amb
        .comando(&["connect"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("rodar hrafn connect");
    let mut entrada = filho.stdin.take().unwrap();
    let mut saida = filho.stdout.take().unwrap();
    let hello = br#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"versao_proto":0,"nome_cliente":"teste","recursos":[]}}"#;
    entrada.write_all(&quadro(0, 0, hello)).unwrap();
    entrada.flush().unwrap();
    let (canal, tipo, corpo) = ler_quadro(&mut saida);
    assert_eq!((canal, tipo), (0, 0));
    let v: serde_json::Value = serde_json::from_slice(&corpo).unwrap();
    assert_eq!(v["id"], 1);
    assert_eq!(v["result"]["versao_proto"], 0);
    // Uma segunda chamada pela mesma ponte: ls devolve a lista (vazia).
    let ls = br#"{"jsonrpc":"2.0","id":2,"method":"terminal.ls","params":{}}"#;
    entrada.write_all(&quadro(0, 0, ls)).unwrap();
    let (_, _, corpo) = ler_quadro(&mut saida);
    let v: serde_json::Value = serde_json::from_slice(&corpo).unwrap();
    assert_eq!(v["id"], 2);
    assert!(v["result"]["terminais"].is_array());
    // Fim da entrada: a ponte encerra com 0.
    drop(entrada);
    let fim = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(st) = filho.try_wait().unwrap() {
            assert!(st.success(), "connect terminou com {st:?}");
            break;
        }
        assert!(Instant::now() < fim, "connect nao terminou");
        sleep(Duration::from_millis(50));
    }
}

#[test]
fn version_dos_tres_binarios_sai_com_zero_sem_efeito_colateral() {
    let amb = Ambiente::novo();
    let b = binarios();
    let casos = [
        (std::path::PathBuf::from(HRAFN), "hrafn 0.0.0"),
        (b.hrafnd.clone(), "hrafnd 0.0.0"),
        (b.holder.clone(), "hrafn-holder 0.0.0"),
    ];
    for (exe, esperado) in casos {
        let o = std::process::Command::new(&exe)
            .arg("--version")
            .envs(amb.env())
            .stdin(Stdio::null())
            .output()
            .expect("rodar --version");
        assert!(o.status.success(), "{exe:?}: {:?}", o.status);
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), esperado);
    }
    // Nenhum daemon foi iniciado: o diretorio de execucao nem existe.
    assert!(!amb.dir().exists());
}

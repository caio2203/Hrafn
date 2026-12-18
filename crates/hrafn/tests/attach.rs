//! `hrafn attach` dentro de um PTY de teste: o PTY faz o papel do terminal do usuario.

mod comum;

use comum::*;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

const PRAZO: Duration = Duration::from_secs(30);

/// Um `hrafn attach` rodando no PTY de teste. `saida` acumula tudo que o attach escreveu.
struct Sessao {
    master: Box<dyn MasterPty + Send>,
    filho: Box<dyn Child + Send + Sync>,
    escrita: Box<dyn Write + Send>,
    saida: Arc<Mutex<Vec<u8>>>,
}

fn tamanho(linhas: u16, colunas: u16) -> PtySize {
    PtySize {
        rows: linhas,
        cols: colunas,
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl Sessao {
    fn anexar(amb: &Ambiente, extra: &[&str], terminal: &str, t: PtySize) -> Sessao {
        let par = native_pty_system().openpty(t).expect("abrir pty de teste");
        let mut cmd = CommandBuilder::new(HRAFN);
        cmd.arg("attach");
        for a in extra {
            cmd.arg(a);
        }
        cmd.arg(terminal);
        for (k, v) in amb.env() {
            cmd.env(k, v);
        }
        let filho = par.slave.spawn_command(cmd).expect("rodar hrafn attach");
        drop(par.slave);
        let mut leitor = par.master.try_clone_reader().unwrap();
        let escrita = par.master.take_writer().unwrap();
        let saida = Arc::new(Mutex::new(Vec::new()));
        let s2 = saida.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            // Termina com erro (EIO) quando o filho fecha o terminal.
            while let Ok(n) = leitor.read(&mut buf) {
                if n == 0 {
                    break;
                }
                s2.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Sessao {
            master: par.master,
            filho,
            escrita,
            saida,
        }
    }

    fn marca(&self) -> usize {
        self.saida.lock().unwrap().len()
    }

    fn desde(&self, ini: usize) -> Vec<u8> {
        self.saida.lock().unwrap()[ini..].to_vec()
    }

    fn esperar(&self, trecho: &str, desde: usize) {
        let fim = Instant::now() + PRAZO;
        loop {
            if contem(&self.desde(desde), trecho.as_bytes()) {
                return;
            }
            assert!(
                Instant::now() < fim,
                "{trecho:?} nao apareceu na saida do attach: {:?}",
                String::from_utf8_lossy(&self.desde(desde))
            );
            sleep(Duration::from_millis(20));
        }
    }

    fn digitar(&mut self, bytes: &[u8]) {
        self.escrita.write_all(bytes).unwrap();
        self.escrita.flush().unwrap();
    }

    /// Flags locais do terminal (c_lflag), lidas pelo lado master.
    fn lflag(&self) -> libc::tcflag_t {
        let fd = self.master.as_raw_fd().expect("fd do master");
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `t` e um termios valido e `fd` e o master aberto.
        assert_eq!(unsafe { libc::tcgetattr(fd, &mut t) }, 0);
        t.c_lflag
    }

    fn esta_raw(&self) -> bool {
        self.lflag() & (libc::ICANON | libc::ECHO) == 0
    }

    fn esta_cozido(&self) -> bool {
        self.lflag() & (libc::ICANON | libc::ECHO) == (libc::ICANON | libc::ECHO)
    }

    /// Espera o processo do attach sair e devolve o codigo.
    fn esperar_saida(&mut self) -> u32 {
        let fim = Instant::now() + PRAZO;
        loop {
            if let Some(st) = self.filho.try_wait().unwrap() {
                return st.exit_code();
            }
            assert!(
                Instant::now() < fim,
                "attach nao saiu; saida: {:?}",
                String::from_utf8_lossy(&self.desde(0))
            );
            sleep(Duration::from_millis(20));
        }
    }

    fn pid(&self) -> i32 {
        self.filho.process_id().unwrap() as i32
    }
}

fn contem(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

fn tira_escapes(b: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != 0x1b {
            out.push(b[i] as char);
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
    out
}

const RESET_FIM: &[u8] = b"\x1b[0 q";

#[test]
fn saida_entrada_desanexar_e_restaurar() {
    let amb = Ambiente::novo();
    let t = amb.sh("printf 'AAA\\n'; read x; echo \"GOT=$x\"; sleep 60");
    amb.esperar_texto(&t, "AAA");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s.esperar("AAA", 0);
    assert!(
        s.esta_raw(),
        "o terminal local deveria estar em modo raw durante o attach"
    );
    // O que o usuario digita chega ao programa e a resposta volta.
    let m = s.marca();
    s.digitar(b"hello\r");
    s.esperar("GOT=hello", m);
    // Ctrl+\ desanexa.
    s.digitar(&[0x1c]);
    assert_eq!(s.esperar_saida(), 0, "attach deve sair com 0 ao desanexar");
    s.esperar("desanexado", 0);
    assert!(
        s.esta_cozido(),
        "o terminal local deveria voltar ao modo normal"
    );
    // O RESET foi escrito (mouse, colar entre aspas, tela alternativa, cursor).
    let tudo = s.desde(0);
    for seq in [
        "\x1b[?1049l",
        "\x1b[?1000l",
        "\x1b[?2004l",
        "\x1b[?25h",
        "\x1b[0m",
    ] {
        assert!(contem(&tudo, seq.as_bytes()), "RESET sem {seq:?}");
    }
    assert!(contem(&tudo, RESET_FIM));
    // O terminal do daemon continua vivo.
    assert!(amb
        .ok(&["ls"])
        .lines()
        .any(|l| l.starts_with(&t) && l.contains("vivo")));
}

#[test]
fn desanexar_em_todas_as_codificacoes_e_chave_configuravel() {
    let amb = Ambiente::novo();
    // `stty quit undef`: o Ctrl+\ que passar ao PTY do daemon nao mata o programa (SIGQUIT).
    let t = amb.sh("stty quit undef; sleep 120");
    for seq in [&b"\x1b[92;5u"[..], b"\x1b[27;5;92~", b"\x1b[92;5:1u"] {
        let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
        let fim = Instant::now() + PRAZO;
        while !s.esta_raw() {
            assert!(Instant::now() < fim, "attach nao ligou o modo raw");
            sleep(Duration::from_millis(20));
        }
        s.digitar(seq);
        assert_eq!(s.esperar_saida(), 0, "{:?}", String::from_utf8_lossy(seq));
    }
    // --detach-key ctrl+q: o padrao Ctrl+\ deixa de desanexar.
    let mut s = Sessao::anexar(&amb, &["--detach-key", "ctrl+q"], &t, tamanho(24, 80));
    let fim = Instant::now() + PRAZO;
    while !s.esta_raw() {
        assert!(Instant::now() < fim, "attach nao ligou o modo raw");
        sleep(Duration::from_millis(20));
    }
    s.digitar(&[0x1c]);
    sleep(Duration::from_millis(500));
    assert!(
        s.filho.try_wait().unwrap().is_none(),
        "Ctrl+\\ nao deveria desanexar com ctrl+q"
    );
    s.digitar(&[0x11]);
    assert_eq!(s.esperar_saida(), 0);
}

#[test]
fn reanexar_repinta_a_tela_alternativa_sem_lixo() {
    let amb = Ambiente::novo();
    let t = amb.sh("printf '\\033[?1049h\\033[5;5HMARCA'; sleep 120");
    amb.esperar_texto(&t, "MARCA");
    let mut s1 = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s1.esperar("MARCA", 0);
    s1.digitar(&[0x1c]);
    assert_eq!(s1.esperar_saida(), 0);
    // Reanexa: a tela volta pelo snapshot.
    let mut s2 = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s2.esperar("MARCA", 0);
    sleep(Duration::from_millis(500));
    let bytes = s2.desde(0);
    assert!(
        contem(&bytes, b"\x1b[?1049h"),
        "o snapshot deveria entrar na tela alternativa"
    );
    let visivel: String = tira_escapes(&bytes)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(
        visivel,
        "MARCA",
        "lixo na repintura: {:?}",
        String::from_utf8_lossy(&bytes)
    );
    s2.digitar(&[0x1c]);
    assert_eq!(s2.esperar_saida(), 0);
}

#[test]
fn attach_morto_com_sigkill_nao_mata_o_terminal() {
    let amb = Ambiente::novo();
    let t = amb.sh("printf 'AAA\\n'; while read x; do echo \"GOT=$x\"; done");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s.esperar("AAA", 0);
    // SAFETY: sinal para o processo de teste que nos mesmos iniciamos.
    unsafe { libc::kill(s.pid(), libc::SIGKILL) };
    let _ = s.filho.wait();
    // O terminal segue vivo e responde.
    amb.ok(&["send", &t, "depois"]);
    amb.esperar_texto(&t, "GOT=depois");
    assert!(amb
        .ok(&["ls"])
        .lines()
        .any(|l| l.starts_with(&t) && l.contains("vivo")));
    // E pode ser anexado de novo, como lider (o anexo morto foi solto pelo daemon).
    let mut s2 = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s2.esperar("GOT=depois", 0);
    let m = s2.marca();
    s2.digitar(b"outra\r");
    s2.esperar("GOT=outra", m);
    s2.digitar(&[0x1c]);
    assert_eq!(s2.esperar_saida(), 0);
}

#[test]
fn resize_do_terminal_local_chega_ao_terminal_do_daemon() {
    let amb = Ambiente::novo();
    let t = amb.sh("while read x; do stty size; done");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(30, 100));
    let fim = Instant::now() + PRAZO;
    // Tamanho inicial: o do terminal local, nao o 24x80 do run.
    loop {
        amb.ok(&["send", &t, "a"]);
        if amb.ok(&["read", &t]).contains("30 100") {
            break;
        }
        assert!(
            Instant::now() < fim,
            "tamanho inicial nao chegou: {}",
            amb.ok(&["read", &t])
        );
        sleep(Duration::from_millis(100));
    }
    // Mudar o tamanho do terminal local gera SIGWINCH, que vira RESIZE.
    s.master.resize(tamanho(40, 120)).unwrap();
    loop {
        amb.ok(&["send", &t, "b"]);
        if amb.ok(&["read", &t]).contains("40 120") {
            break;
        }
        assert!(
            Instant::now() < fim,
            "resize nao chegou: {}",
            amb.ok(&["read", &t])
        );
        sleep(Duration::from_millis(100));
    }
    s.digitar(&[0x1c]);
    assert_eq!(s.esperar_saida(), 0);
}

#[test]
fn processo_que_acaba_restaura_o_terminal() {
    let amb = Ambiente::novo();
    let t = amb.sh("printf 'FIM\\n'; sleep 2");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s.esperar("FIM", 0);
    assert_eq!(
        s.esperar_saida(),
        0,
        "saida do programa: attach termina com 0"
    );
    s.esperar("encerrou", 0);
    assert!(s.esta_cozido());
    assert!(contem(&s.desde(0), RESET_FIM));
}

#[test]
fn sigterm_tambem_restaura_o_terminal() {
    let amb = Ambiente::novo();
    let t = amb.sh("sleep 120");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    let fim = Instant::now() + PRAZO;
    while !s.esta_raw() {
        assert!(Instant::now() < fim, "attach nao ligou o modo raw");
        sleep(Duration::from_millis(20));
    }
    // SAFETY: sinal para o processo de teste que nos mesmos iniciamos.
    unsafe { libc::kill(s.pid(), libc::SIGTERM) };
    assert_eq!(s.esperar_saida(), 0);
    assert!(s.esta_cozido(), "SIGTERM deixou o terminal em modo raw");
    s.esperar_reset();
}

impl Sessao {
    fn esperar_reset(&self) {
        self.esperar("\x1b[0 q", 0);
    }
}

#[test]
fn sequencia_de_escape_cortada_nao_engole_o_reset() {
    let amb = Ambiente::novo();
    // A saida termina no meio de uma sequencia CSI (ESC [ 3, sem o byte final).
    let t = amb.sh("sleep 1; printf 'ok\\n'; printf '\\033[3'; sleep 120");
    // Caminho do DATA: anexa antes do programa escrever.
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s.esperar("ok", 0);
    sleep(Duration::from_millis(300));
    s.digitar(&[0x1c]);
    assert_eq!(s.esperar_saida(), 0);
    s.esperar_reset();
    let tudo = s.desde(0);
    assert!(
        !contem(&tudo, b"\x1b[3\x1b[?2026l"),
        "a sequencia incompleta engoliu o RESET: {:?}",
        String::from_utf8_lossy(&tudo)
    );
    // Caminho do SNAPSHOT: anexa depois.
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s.esperar("ok", 0);
    sleep(Duration::from_millis(300));
    s.digitar(&[0x1c]);
    assert_eq!(s.esperar_saida(), 0);
    s.esperar_reset();
    let tudo = s.desde(0);
    assert!(
        !contem(&tudo, b"\x1b[3\x1b[?2026l"),
        "a sequencia incompleta engoliu o RESET (snapshot): {:?}",
        String::from_utf8_lossy(&tudo)
    );
}

#[test]
fn attach_sem_terminal_ou_em_terminal_inexistente_da_codigo_1() {
    let amb = Ambiente::novo();
    // Sem tty (stdin nulo): recusa com mensagem.
    let o = amb.hrafn(&["attach", "t1"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("terminal interativo"));
    // Com tty mas terminal inexistente.
    let mut s = Sessao::anexar(&amb, &[], "t999", tamanho(24, 80));
    assert_eq!(s.esperar_saida(), 1);
    s.esperar("terminal inexistente: t999", 0);
    assert!(s.esta_cozido());
}

/// Programa que imprime `n` linhas numeradas em ritmo lento, um marcador e espera entrada.
fn saida_numerada(n: u32) -> String {
    format!(
        "for ((i=1;i<={n};i++)); do printf 'L%06d\\n' $i; if ((i % 500 == 0)); then sleep 0.2; fi; done; \
         echo FIM-NUMERADO; read x; echo \"GOT=$x\"; sleep 120"
    )
}

fn pids_do_hrafnd(amb: &Ambiente) -> Vec<i32> {
    let o = std::process::Command::new("pgrep")
        .args(["-f", "--"])
        .arg(format!("hrafnd --dir {}", amb.dir().display()))
        .output()
        .expect("rodar pgrep");
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

fn vivo(pid: i32) -> bool {
    // SAFETY: kill com sinal 0 so testa a existencia.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Numero da ultima linha `Lnnnnnn` da saida do attach (sem escapes).
fn ultima_linha(s: &Sessao) -> Option<u32> {
    let t = tira_escapes(&s.desde(0));
    t.split(['\r', '\n'])
        .filter_map(|l| l.strip_prefix('L')?.get(..6)?.parse().ok())
        .next_back()
}

#[test]
fn attach_morto_no_meio_de_saida_grande_e_novo_attach_mostra_a_tela_certa() {
    const N: u32 = 6000;
    let amb = Ambiente::novo();
    let t = amb.run(&["bash", "-c", &saida_numerada(N)]);
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    let fim = Instant::now() + PRAZO;
    while !ultima_linha(&s).is_some_and(|n| n >= 1000) {
        assert!(Instant::now() < fim, "a saida nao andou");
        sleep(Duration::from_millis(20));
    }
    assert!(
        ultima_linha(&s).unwrap() < N,
        "a saida acabou antes do kill"
    );
    let daemon = pids_do_hrafnd(&amb);
    assert_eq!(daemon.len(), 1, "esperava um hrafnd: {daemon:?}");
    // SAFETY: sinal para o processo de teste que nos mesmos iniciamos.
    unsafe { libc::kill(s.pid(), libc::SIGKILL) };
    let _ = s.filho.wait();

    // Daemon e shell seguem; a saida continua sendo consumida sem ninguem anexado.
    assert!(vivo(daemon[0]), "o hrafnd morreu junto com o attach");
    let tela = amb.esperar_texto(&t, "FIM-NUMERADO");
    assert!(tela.contains(&format!("L{N:06}")), "tela:\n{tela}");
    assert!(amb
        .ok(&["ls"])
        .lines()
        .any(|l| l.starts_with(&t) && l.contains("vivo")));

    // Novo attach: o snapshot traz a tela exatamente como o `read` a mostra.
    let mut s2 = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s2.esperar("FIM-NUMERADO", 0);
    sleep(Duration::from_millis(300));
    let visivel = tira_escapes(&s2.desde(0));
    let linhas: Vec<&str> = tela.lines().collect();
    for l in &linhas {
        assert!(visivel.contains(l), "linha {l:?} ausente do snapshot");
    }
    let m = s2.marca();
    s2.digitar(b"oi\r");
    s2.esperar("GOT=oi", m);
    s2.digitar(&[0x1c]);
    assert_eq!(s2.esperar_saida(), 0);
}

#[test]
fn daemon_morto_no_meio_da_saida_o_shell_sobrevive_e_a_cli_readota() {
    const N: u32 = 6000;
    let amb = Ambiente::novo();
    let t = amb.run(&["bash", "-c", &saida_numerada(N)]);
    let pid_shell: i32 = amb
        .ok(&["ls"])
        .lines()
        .find(|l| l.starts_with(&t))
        .and_then(|l| l.split_whitespace().nth(2))
        .and_then(|p| p.parse().ok())
        .expect("pid do shell no ls");
    let mut s = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    let fim = Instant::now() + PRAZO;
    while !ultima_linha(&s).is_some_and(|n| n >= 1000) {
        assert!(Instant::now() < fim, "a saida nao andou");
        sleep(Duration::from_millis(20));
    }
    let daemon = pids_do_hrafnd(&amb);
    assert_eq!(daemon.len(), 1, "esperava um hrafnd: {daemon:?}");
    // SAFETY: sinal para o hrafnd que o proprio teste fez subir.
    unsafe { libc::kill(daemon[0], libc::SIGKILL) };

    // O attach percebe a queda e sai restaurando o terminal local.
    s.esperar_saida();
    assert!(s.esta_cozido(), "o attach deixou o terminal em modo raw");
    assert!(vivo(pid_shell), "o shell morreu junto com o hrafnd");

    // O proximo comando sobe outro hrafnd, que adota o holder e refaz a tela.
    let tela = amb.esperar_texto(&t, "FIM-NUMERADO");
    assert!(tela.contains(&format!("L{N:06}")), "tela:\n{tela}");
    let novo = pids_do_hrafnd(&amb);
    assert_eq!(novo.len(), 1);
    assert_ne!(novo[0], daemon[0]);
    assert!(vivo(pid_shell));
    amb.ok(&["send", &t, "depois"]);
    amb.esperar_texto(&t, "GOT=depois");

    let mut s2 = Sessao::anexar(&amb, &[], &t, tamanho(24, 80));
    s2.esperar("GOT=depois", 0);
    let visivel = tira_escapes(&s2.desde(0));
    assert!(visivel.contains(&format!("L{N:06}")), "snapshot: {visivel}");
    s2.digitar(&[0x1c]);
    assert_eq!(s2.esperar_saida(), 0);
}

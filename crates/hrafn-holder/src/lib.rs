//! Biblioteca do holder: dono dos PTYs.
//!
//! Na Fase 0 so envolve o `portable-pty`: abrir um shell (ou comando), ler a saida, escrever
//! a entrada, redimensionar e esperar o fim. Na Fase 1 a crate ganhou o processo holder
//! separado, que sobrevive ao daemon: [`proto`] (protocolo), [`servidor`] (estado, cauda e
//! conexao) e [`destacar`] (subir o processo destacado).

#[cfg(unix)]
pub mod destacar;
pub mod proto;
#[cfg(unix)]
pub mod servidor;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::fmt;
use std::io::{self, Read, Write};

/// Valor de `TERM` dado ao programa dentro do PTY.
const TERM: &str = "xterm-256color";

/// Erro ao abrir ou operar um PTY.
#[derive(Debug)]
pub struct ErroPty(pub String);

impl fmt::Display for ErroPty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "erro de PTY: {}", self.0)
    }
}

impl std::error::Error for ErroPty {}

fn erro<E: fmt::Display>(e: E) -> ErroPty {
    ErroPty(e.to_string())
}

fn tamanho(colunas: u16, linhas: u16) -> PtySize {
    PtySize {
        rows: linhas,
        cols: colunas,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Como o programa terminou: `(codigo, sinal)`; com sinal, o codigo e `None`.
pub type SaidaPty = (Option<i32>, Option<String>);

/// Um programa rodando dentro de um PTY. Ao soltar o `Pty`, o programa e encerrado.
pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    filho: Box<dyn Child + Send + Sync>,
    escritor: Box<dyn Write + Send>,
}

impl fmt::Debug for Pty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pty")
            .field("pid", &self.filho.process_id())
            .finish_non_exhaustive()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // Evita filho orfao e zumbi quando o Pty some por erro ou panico.
        let _ = self.filho.kill();
        let _ = self.filho.wait();
    }
}

impl Pty {
    /// Abre um PTY e roda `comando` (programa e argumentos). Com `None` ou lista vazia,
    /// roda o shell padrao do usuario.
    pub fn abrir(comando: Option<&[String]>, colunas: u16, linhas: u16) -> Result<Self, ErroPty> {
        Self::abrir_em(comando, None, &[], colunas, linhas)
    }

    /// Como [`Pty::abrir`], com diretorio de trabalho e variaveis de ambiente extras.
    /// Sem `cwd`, o programa herda o diretorio atual.
    pub fn abrir_em(
        comando: Option<&[String]>,
        cwd: Option<&std::path::Path>,
        env: &[(String, String)],
        colunas: u16,
        linhas: u16,
    ) -> Result<Self, ErroPty> {
        let par = native_pty_system()
            .openpty(tamanho(colunas, linhas))
            .map_err(erro)?;
        let mut cmd = match comando {
            Some([programa, args @ ..]) => {
                let mut cmd = CommandBuilder::new(programa);
                cmd.args(args);
                cmd
            }
            _ => CommandBuilder::new_default_prog(),
        };
        cmd.env("TERM", TERM);
        // O portable-pty usa o diretorio home por padrao; o programa herda o diretorio atual.
        if let Some(dir) = cwd {
            cmd.cwd(dir);
        } else if let Ok(dir) = std::env::current_dir() {
            cmd.cwd(dir);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let filho = par.slave.spawn_command(cmd).map_err(erro)?;
        // O lado slave precisa fechar aqui; senao o leitor nunca recebe fim de arquivo.
        drop(par.slave);
        let escritor = par.master.take_writer().map_err(erro)?;
        Ok(Self {
            master: par.master,
            filho,
            escritor,
        })
    }

    /// Identificador do processo filho, se o sistema o informa.
    pub fn pid(&self) -> Option<u32> {
        self.filho.process_id()
    }

    /// Novo leitor da saida do programa. Pode ser entregue a outra thread.
    pub fn leitor(&self) -> Result<LeitorPty, ErroPty> {
        let interno = self.master.try_clone_reader().map_err(erro)?;
        Ok(LeitorPty { interno })
    }

    /// Escreve bytes na entrada do programa (como se digitados).
    pub fn escrever(&mut self, bytes: &[u8]) -> Result<(), ErroPty> {
        self.escritor.write_all(bytes).map_err(erro)?;
        self.escritor.flush().map_err(erro)
    }

    /// Muda o tamanho do terminal; o programa recebe SIGWINCH.
    pub fn redimensionar(&self, colunas: u16, linhas: u16) -> Result<(), ErroPty> {
        self.master.resize(tamanho(colunas, linhas)).map_err(erro)
    }

    /// Espera o programa terminar e devolve o codigo de saida.
    pub fn esperar(&mut self) -> Result<u32, ErroPty> {
        let status = self.filho.wait().map_err(erro)?;
        Ok(status.exit_code())
    }

    /// Consulta sem bloquear: `Some((codigo, sinal))` se o programa ja terminou. Com sinal, o
    /// codigo e `None`.
    pub fn tentar_esperar(&mut self) -> Result<Option<SaidaPty>, ErroPty> {
        Ok(self
            .filho
            .try_wait()
            .map_err(erro)?
            .map(|s| match s.signal() {
                Some(sinal) => (None, Some(sinal.to_string())),
                None => (Some(s.exit_code() as i32), None),
            }))
    }

    /// Grupo de processos em primeiro plano do terminal (`tcgetpgrp` no portable-pty).
    pub fn grupo_foreground(&self) -> Option<i32> {
        #[cfg(unix)]
        return self.master.process_group_leader();
        // Sem grupos de processo fora do Unix (ConPTY): sem informacao.
        #[cfg(not(unix))]
        None
    }

    /// Manda `sinal` ao grupo do programa (o portable-pty o torna lider de sessao e de grupo,
    /// entao o pid vale como pgid). Se o grupo nao existe, tenta so o processo.
    #[cfg(unix)]
    pub fn sinalizar(&self, sinal: i32) -> Result<(), ErroPty> {
        let Some(pid) = self.filho.process_id() else {
            return Ok(());
        };
        let pid = pid as i32;
        // SAFETY: kill so envia um sinal; os argumentos sao inteiros validos.
        if unsafe { libc::kill(-pid, sinal) } == 0 {
            return Ok(());
        }
        if unsafe { libc::kill(pid, sinal) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ESRCH) {
            // Ja terminou: nada a fazer.
            return Ok(());
        }
        Err(erro(e))
    }

    /// Encerra o programa a forca (no Unix o portable-pty manda SIGHUP, nao SIGKILL: um
    /// programa que ignora SIGHUP continua vivo; use [`Pty::sinalizar`] com 9 para garantir).
    pub fn matar(&mut self) -> Result<(), ErroPty> {
        self.filho.kill().map_err(erro)
    }
}

/// Leitor da saida de um [`Pty`]. O fim do programa chega como `Ok(0)`: quem converte o EIO
/// do Linux em fim de arquivo e o proprio `portable-pty` (`unix.rs`), e um teste de estresse
/// garante esse comportamento. Aqui so se repete a leitura interrompida por sinal.
pub struct LeitorPty {
    interno: Box<dyn Read + Send>,
}

impl fmt::Debug for LeitorPty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LeitorPty").finish_non_exhaustive()
    }
}

impl Read for LeitorPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.interno.read(buf) {
                // Sinal interrompeu a leitura: tenta de novo, nao e fim de arquivo.
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                outro => return outro,
            }
        }
    }
}

#[cfg(all(test, unix))]
mod testes {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    fn cmd(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| (*s).to_string()).collect()
    }

    /// Leitor numa thread propria; os pedacos chegam por canal, para o teste nunca travar.
    fn fluxo(mut leitor: LeitorPty) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = leitor.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        rx
    }

    /// Acumula a saida ate `pronto` aceitar o texto, ou ate o fim de arquivo (canal fechado).
    fn ler_ate(rx: &mpsc::Receiver<Vec<u8>>, pronto: impl Fn(&str) -> bool) -> String {
        let mut saida = String::new();
        while !pronto(&saida) {
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(pedaco) => saida.push_str(&String::from_utf8_lossy(&pedaco)),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("sem saida em 10s: {saida:?}"),
            }
        }
        saida
    }

    /// Le ate o fim de arquivo.
    fn ler_tudo(leitor: LeitorPty) -> String {
        ler_ate(&fluxo(leitor), |_| false)
    }

    #[test]
    fn comando_simples_devolve_a_saida_e_o_codigo() {
        let mut pty = Pty::abrir(Some(&cmd(&["sh", "-c", "printf ola; exit 3"])), 80, 24).unwrap();
        let saida = ler_tudo(pty.leitor().unwrap());
        assert_eq!(saida, "ola");
        assert_eq!(pty.esperar().unwrap(), 3);
    }

    #[test]
    fn programa_recebe_term_e_tem_terminal() {
        let mut pty = Pty::abrir(
            Some(&cmd(&[
                "sh",
                "-c",
                "printf '%s ' \"$TERM\"; test -t 0 && printf tty",
            ])),
            80,
            24,
        )
        .unwrap();
        let saida = ler_tudo(pty.leitor().unwrap());
        assert_eq!(saida, "xterm-256color tty");
        pty.esperar().unwrap();
    }

    #[test]
    fn escrever_chega_ao_programa() {
        let mut pty = Pty::abrir(
            Some(&cmd(&["sh", "-c", "read x; printf 'got:%s' \"$x\""])),
            80,
            24,
        )
        .unwrap();
        pty.escrever(b"abc\n").unwrap();
        let saida = ler_tudo(pty.leitor().unwrap());
        assert!(saida.ends_with("got:abc"), "saida inesperada: {saida:?}");
        pty.esperar().unwrap();
    }

    #[test]
    fn tamanho_inicial_e_redimensionamento_chegam_ao_programa() {
        let mut pty = Pty::abrir(
            Some(&cmd(&["sh", "-c", "stty size; read x; stty size"])),
            40,
            10,
        )
        .unwrap();
        let rx = fluxo(pty.leitor().unwrap());
        // Espera o primeiro tamanho antes de redimensionar, senao o shell pode ler ja o novo.
        let primeiro = ler_ate(&rx, |s| s.contains("10 40"));
        assert!(primeiro.contains("10 40"), "saida: {primeiro:?}");
        pty.redimensionar(100, 30).unwrap();
        pty.escrever(b"\n").unwrap();
        let resto = ler_ate(&rx, |s| s.contains("30 100"));
        assert!(resto.contains("30 100"), "saida: {resto:?}");
        pty.esperar().unwrap();
    }

    #[test]
    fn matar_encerra_o_programa() {
        let mut pty = Pty::abrir(Some(&cmd(&["sleep", "30"])), 80, 24).unwrap();
        pty.matar().unwrap();
        assert_ne!(pty.esperar().unwrap(), 0);
    }

    #[test]
    fn programa_herda_o_diretorio_atual() {
        let mut pty = Pty::abrir(Some(&cmd(&["pwd", "-P"])), 200, 24).unwrap();
        let saida = ler_tudo(pty.leitor().unwrap());
        let esperado = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(saida.trim(), esperado.to_str().unwrap());
        pty.esperar().unwrap();
    }

    #[test]
    fn programa_inexistente_e_erro() {
        assert!(Pty::abrir(Some(&cmd(&["/nao/existe/hrafn"])), 80, 24).is_err());
    }

    #[test]
    fn sem_comando_abre_o_shell_padrao() {
        let mut pty = Pty::abrir(None, 80, 24).unwrap();
        pty.escrever(b"exit 7\n").unwrap();
        let _ = ler_tudo(pty.leitor().unwrap());
        assert_eq!(pty.esperar().unwrap(), 7);
    }
}

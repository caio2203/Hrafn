// Origem: baseado em `spawn_detached` de crates/herdr-core/src/platform/unix.rs do herdr-core
// (https://github.com/herdrdev/herdr-core, commit 0a7e36a, Apache License 2.0). Alteracoes:
// sem log em arquivo, sem limpeza de ambiente e sem servicos do sistema; devolve o `Child` e
// espera o socket responder antes de retornar.

//! Subir o processo holder destacado do terminal de quem o chamou.

use std::io;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Sobe `exe --socket <socket>` em uma nova sessao (setsid), sem stdin/stdout/stderr, e espera
/// ate 5 s o socket aceitar conexoes. Devolve o `Child`: quem chama decide se o espera.
pub fn spawn_detached(exe: &Path, socket: &Path) -> io::Result<Child> {
    let mut cmd = Command::new(exe);
    cmd.arg("--socket")
        .arg(socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: so chama setsid, que e async-signal-safe, entre o fork e o exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut filho = cmd.spawn()?;
    let inicio = Instant::now();
    loop {
        if UnixStream::connect(socket).is_ok() {
            return Ok(filho);
        }
        if let Some(status) = filho.try_wait()? {
            return Err(io::Error::other(format!(
                "o holder terminou antes de abrir o socket: {status}"
            )));
        }
        if inicio.elapsed() > Duration::from_secs(5) {
            let _ = filho.kill();
            let _ = filho.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "o holder nao abriu o socket em 5 s",
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

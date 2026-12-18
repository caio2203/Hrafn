//! Abrir o socket do daemon, subindo o `hrafnd` quando ninguem responde (decisao 6 do plano:
//! quem sobe o daemon e o cliente, nao um supervisor).

use crate::caminho::conferir_dir;
use crate::conexao::{Configuracao, ErroConexao};
use hrafn_proto::caminhos;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PRAZO_SUBIDA: Duration = Duration::from_secs(10);

/// Uma tentativa de conectar. `Ok(None)` quando ninguem escuta (socket ausente ou recusado).
/// Se o diretorio existe, confere dono e modo antes de qualquer conexao.
fn tentar(dir: &Path, sock: &Path) -> Result<Option<UnixStream>, ErroConexao> {
    if std::fs::symlink_metadata(dir).is_ok() {
        conferir_dir(dir).map_err(ErroConexao::Dir)?;
    }
    match UnixStream::connect(sock) {
        Ok(s) => Ok(Some(s)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(ErroConexao::Io(format!("{}: {e}", sock.display()))),
    }
}

fn achar_hrafnd(cfg: &Configuracao) -> Result<PathBuf, ErroConexao> {
    let exe = if let Some(p) = &cfg.hrafnd {
        p.clone()
    } else if let Some(p) = std::env::var_os("HRAFN_HRAFND").filter(|p| !p.is_empty()) {
        PathBuf::from(p)
    } else {
        let atual = std::env::current_exe()
            .map_err(|e| ErroConexao::Subida(format!("nao achei o executavel atual: {e}")))?;
        atual
            .parent()
            .map(|p| p.join("hrafnd"))
            .unwrap_or_else(|| PathBuf::from("hrafnd"))
    };
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(ErroConexao::Subida(format!(
            "nao encontrei o hrafnd em {} (defina HRAFN_HRAFND)",
            exe.display()
        )))
    }
}

/// Inicia o `hrafnd` destacado (nova sessao, stdio para /dev/null) e nao o espera.
fn subir_hrafnd(cfg: &Configuracao, dir: &Path) -> Result<Child, ErroConexao> {
    let exe = achar_hrafnd(cfg)?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--dir")
        .arg(dir)
        .envs(cfg.env.iter().map(|(k, v)| (k, v)))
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
    cmd.spawn().map_err(|e| {
        ErroConexao::Subida(format!("nao foi possivel iniciar {}: {e}", exe.display()))
    })
}

/// Conecta ao socket do daemon em `dir`; se ninguem responde, sobe o `hrafnd` e espera ate 10 s.
pub fn abrir_socket(cfg: &Configuracao) -> Result<UnixStream, ErroConexao> {
    let dir = cfg.dir_efetivo();
    let sock = caminhos::socket(&dir);
    if let Some(s) = tentar(&dir, &sock)? {
        return Ok(s);
    }
    let mut filho = subir_hrafnd(cfg, &dir)?;
    let fim = Instant::now() + PRAZO_SUBIDA;
    let mut saiu: Option<String> = None;
    loop {
        if let Some(s) = tentar(&dir, &sock)? {
            return Ok(s);
        }
        // Se o filho saiu, outro hrafnd pode ter vencido a corrida do lock: continua tentando.
        if saiu.is_none() {
            if let Ok(Some(st)) = filho.try_wait() {
                saiu = Some(st.to_string());
            }
        }
        if Instant::now() >= fim {
            let extra = saiu
                .map(|s| format!(" (o hrafnd iniciado terminou com {s})"))
                .unwrap_or_default();
            return Err(ErroConexao::Subida(format!(
                "o hrafnd nao respondeu em {} em {} s{extra}",
                sock.display(),
                PRAZO_SUBIDA.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

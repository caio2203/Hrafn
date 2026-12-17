//! Diretorio de execucao (0700, dono conferido) e lock de instancia unica.

use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

/// Limite conservador do caminho de um socket Unix (104 no macOS, 108 no Linux).
const MAX_CAMINHO_SOCKET: usize = 104;

pub fn uid_atual() -> u32 {
    // SAFETY: getuid nao tem pre-condicoes e nunca falha.
    unsafe { libc::getuid() }
}

/// Diretorio padrao, calculado do ambiente (secao 1 do protocolo).
pub fn dir_padrao() -> PathBuf {
    let xdg = std::env::var("XDG_RUNTIME_DIR").ok();
    let tmp = std::env::var("TMPDIR").ok();
    hrafn_proto::caminhos::dir_execucao(xdg.as_deref(), tmp.as_deref(), uid_atual())
}

/// Cria o diretorio com 0700 se faltar e confere dono e permissao. Recusa symlink, dono
/// diferente do usuario atual e qualquer acesso para grupo ou outros.
pub fn preparar_dir(dir: &Path) -> Result<(), String> {
    let socket = hrafn_proto::caminhos::socket(dir);
    if socket.as_os_str().len() >= MAX_CAMINHO_SOCKET {
        return Err(format!(
            "o caminho do socket passa de {MAX_CAMINHO_SOCKET} bytes: {}",
            socket.display()
        ));
    }
    match std::fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("nao foi possivel criar {}: {e}", dir.display()))?;
        }
        Err(e) => return Err(format!("nao foi possivel ler {}: {e}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} nao e um diretorio", dir.display()));
    }
    if meta.uid() != uid_atual() {
        return Err(format!(
            "{} pertence ao uid {}, nao ao usuario atual ({})",
            dir.display(),
            meta.uid(),
            uid_atual()
        ));
    }
    let modo = meta.mode() & 0o777;
    if modo & 0o077 != 0 {
        return Err(format!(
            "{} tem permissao {modo:o}: grupo e outros nao podem ter acesso (use chmod 700)",
            dir.display()
        ));
    }
    Ok(())
}

/// Pega o lock exclusivo do diretorio. O `File` deve ficar vivo enquanto o processo viver:
/// o kernel solta o lock quando o processo morre, inclusive com `kill -9`.
pub fn travar_instancia(dir: &Path) -> Result<File, String> {
    let caminho = hrafn_proto::caminhos::lock(dir);
    let arquivo = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&caminho)
        .map_err(|e| format!("nao foi possivel abrir {}: {e}", caminho.display()))?;
    // SAFETY: o descritor e valido enquanto `arquivo` existe.
    let r = unsafe { libc::flock(arquivo.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            format!(
                "ja existe um hrafnd rodando em {} (lock {} ocupado)",
                dir.display(),
                caminho.display()
            )
        } else {
            format!("flock em {}: {e}", caminho.display())
        });
    }
    Ok(arquivo)
}

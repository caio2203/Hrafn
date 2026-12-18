//! Diretorio de execucao do daemon e a conferencia de dono e permissao.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub fn uid_atual() -> u32 {
    // SAFETY: getuid nao tem pre-condicoes e nunca falha.
    unsafe { libc::getuid() }
}

/// Escolha pura do diretorio: `HRAFN_DIR` (para testes) vence; depois a ordem da secao 1 do protocolo.
pub fn dir_de(
    hrafn_dir: Option<&str>,
    xdg: Option<&str>,
    tmpdir: Option<&str>,
    uid: u32,
) -> PathBuf {
    match hrafn_dir.filter(|s| !s.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => hrafn_proto::caminhos::dir_execucao(xdg, tmpdir, uid),
    }
}

/// Diretorio padrao, lido do ambiente.
pub fn dir_padrao() -> PathBuf {
    let g = |k| std::env::var(k).ok();
    dir_de(
        g("HRAFN_DIR").as_deref(),
        g("XDG_RUNTIME_DIR").as_deref(),
        g("TMPDIR").as_deref(),
        uid_atual(),
    )
}

/// Confere que `dir` e um diretorio (nao symlink) do usuario atual e sem acesso para grupo e
/// outros. E a unica autenticacao da v0 (secao 1 do protocolo).
pub fn conferir_dir(dir: &Path) -> Result<(), String> {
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

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn hrafn_dir_vence_e_vazio_e_ignorado() {
        assert_eq!(
            dir_de(Some("/x/y"), Some("/run/user/1"), None, 7),
            PathBuf::from("/x/y")
        );
        assert_eq!(
            dir_de(Some(""), Some("/run/user/1"), None, 7),
            PathBuf::from("/run/user/1/hrafn")
        );
    }

    #[test]
    fn recuo_para_tmpdir_com_uid() {
        assert_eq!(
            dir_de(None, None, Some("/var/tmp"), 7),
            PathBuf::from("/var/tmp/hrafn-7")
        );
        assert_eq!(dir_de(None, None, None, 7), PathBuf::from("/tmp/hrafn-7"));
    }
}

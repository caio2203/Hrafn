//! Diretorio de execucao do daemon (secao 1 do protocolo). Funcao pura: quem chama le o ambiente.
//! A conferencia de dono e permissao 0700 fica no hrafnd, que tem o uid.

use std::path::PathBuf;

pub fn dir_execucao(xdg_runtime_dir: Option<&str>, tmpdir: Option<&str>, uid: u32) -> PathBuf {
    let vazio = |s: &&str| !s.is_empty();
    if let Some(x) = xdg_runtime_dir.filter(vazio) {
        return PathBuf::from(x).join("hrafn");
    }
    let base = tmpdir.filter(vazio).unwrap_or("/tmp");
    PathBuf::from(base).join(format!("hrafn-{uid}"))
}

pub fn socket(dir: &std::path::Path) -> PathBuf {
    dir.join("hrafnd.sock")
}
pub fn socket_holder(dir: &std::path::Path) -> PathBuf {
    dir.join("holder.sock")
}
pub fn lock(dir: &std::path::Path) -> PathBuf {
    dir.join("hrafnd.lock")
}

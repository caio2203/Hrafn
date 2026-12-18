//! Emulador de terminal atras de uma trait.
//!
//! A trait [`Emulador`] tem tres funcoes (receber bytes, redimensionar, ler a grade), como
//! manda `docs/arquitetura-hrafn.md`. Trocar o emulador nao deve exigir mexer no protocolo
//! nem nos clientes. A unica implementacao hoje e [`GhosttyEmu`], sobre a crate `ghostty-vt`,
//! cujos handles sao `!Send`: cada emulador vive a vida inteira numa thread so.

mod ghostty;
mod grade;

pub use ghostty::GhosttyEmu;
pub use grade::{Celula, Grade};

use std::fmt;

/// Erro de qualquer implementacao de [`Emulador`].
#[derive(Debug)]
pub struct ErroEmu(pub String);

impl fmt::Display for ErroEmu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "erro do emulador: {}", self.0)
    }
}

impl std::error::Error for ErroEmu {}

/// Contrato minimo de um emulador de terminal.
pub trait Emulador {
    /// Entrega ao emulador bytes crus lidos do PTY.
    fn alimentar(&mut self, bytes: &[u8]);

    /// Muda o tamanho da tela, em colunas e linhas.
    fn redimensionar(&mut self, colunas: u16, linhas: u16) -> Result<(), ErroEmu>;

    /// Copia a tela visivel como grade de celulas.
    fn ler_grade(&self) -> Result<Grade, ErroEmu>;
}

/// Capacidade extra, fora da trait [`Emulador`] (que fica com tres funcoes): gerar os bytes
/// que o daemon manda a quem anexa (decisao 1 do plano da Fase 1).
pub trait Repintura {
    /// Bytes que, alimentados num emulador novo do mesmo tamanho, o levam ao mesmo estado de
    /// tela, cursor e modos, com ate `historico` linhas de rolagem (so na tela primaria).
    fn repintar(&self, historico: usize) -> Result<Vec<u8>, ErroEmu>;

    /// Bytes do escape incompleto que o parser ainda espera (vazio num limite limpo). Serve para
    /// refazer a tela depois de reiniciar o daemon com uma cauda cortada no meio de um escape.
    fn continuacao(&self) -> Result<Vec<u8>, ErroEmu>;
}

/// Capacidade extra, fora da trait [`Emulador`]: o que o programa informou sobre si pelo
/// terminal (titulo por OSC 0 e 2, diretorio por OSC 7).
pub trait Metadados {
    /// Titulo atual; `None` se o programa nunca definiu um (ou o limpou).
    fn titulo(&self) -> Option<String>;

    /// Ultimo diretorio informado por OSC 7, ja como caminho (sem `file://` nem host).
    fn cwd_reportado(&self) -> Option<String>;
}

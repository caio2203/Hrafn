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

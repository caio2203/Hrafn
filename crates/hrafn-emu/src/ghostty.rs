//! Implementacao de [`Emulador`] sobre a crate `ghostty-vt`.

use crate::{Celula, Emulador, ErroEmu, Grade};
use ghostty_vt::screen::CellWide;
use ghostty_vt::terminal::{Point, PointCoordinate};
use ghostty_vt::{Terminal, TerminalOptions};

/// Maximo de pontos de codigo lidos por celula (grafema com marcas combinantes).
const MAX_GRAFEMA: usize = 32;

/// Teto de bytes de respostas pendentes (respostas alem disso sao descartadas).
const MAX_RESPOSTAS_BYTES: usize = 64 * 1024;

fn erro<E: std::fmt::Debug>(e: E) -> ErroEmu {
    ErroEmu(format!("{e:?}"))
}

/// Emulador baseado no `ghostty-vt`. Nao e `Send`: crie e use na mesma thread.
#[derive(Debug)]
pub struct GhosttyEmu {
    terminal: Terminal,
    /// Bytes que o emulador quer devolver ao programa (respostas a consultas como DA).
    respostas: Vec<Vec<u8>>,
}

impl GhosttyEmu {
    /// Cria um emulador com o tamanho dado. Colunas e linhas devem ser maiores que zero.
    pub fn novo(colunas: u16, linhas: u16) -> Result<Self, ErroEmu> {
        let terminal = Terminal::new(TerminalOptions {
            cols: colunas,
            rows: linhas,
            ..TerminalOptions::default()
        })
        .map_err(erro)?;
        Ok(Self {
            terminal,
            respostas: Vec::new(),
        })
    }

    /// Bytes acumulados que devem ser escritos de volta no PTY, na ordem. Esvazia a fila.
    ///
    /// Fica fora da trait de proposito (a arquitetura fixa tres funcoes), mas quem liga o
    /// emulador a um PTY real precisa escreve-los, senao programas que consultam o terminal
    /// podem travar esperando a resposta.
    pub fn respostas_pendentes(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.respostas)
    }
}

impl Emulador for GhosttyEmu {
    fn alimentar(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
        for evento in self.terminal.events() {
            if let ghostty_vt::Event::PtyWrite(resposta) = evento {
                // Fila limitada: quem nunca drena (so usa a trait) nao enche a memoria.
                let usado: usize = self.respostas.iter().map(Vec::len).sum();
                if usado + resposta.len() <= MAX_RESPOSTAS_BYTES {
                    self.respostas.push(resposta);
                }
            }
        }
    }

    fn redimensionar(&mut self, colunas: u16, linhas: u16) -> Result<(), ErroEmu> {
        // Tamanho de celula em pixels desconhecido na Fase 0.
        self.terminal.resize(colunas, linhas, 0, 0).map_err(erro)
    }

    fn ler_grade(&self) -> Result<Grade, ErroEmu> {
        let colunas = self.terminal.cols().map_err(erro)?;
        let linhas = self.terminal.rows().map_err(erro)?;
        let mut celulas = Vec::with_capacity(usize::from(colunas) * usize::from(linhas));
        let mut buf = ['\0'; MAX_GRAFEMA];
        for y in 0..linhas {
            for x in 0..colunas {
                let ponto = Point::Active(PointCoordinate { x, y: u32::from(y) });
                let ref_celula = self.terminal.grid_ref(ponto).map_err(erro)?;
                let n = ref_celula.graphemes(&mut buf).map_err(erro)?;
                let espacadora = matches!(
                    ref_celula.cell().map_err(erro)?.wide().map_err(erro)?,
                    CellWide::SpacerTail | CellWide::SpacerHead
                );
                celulas.push(Celula {
                    texto: buf[..n].iter().collect(),
                    espacadora,
                });
            }
        }
        let cursor = (
            self.terminal.cursor_x().map_err(erro)?,
            self.terminal.cursor_y().map_err(erro)?,
        );
        Ok(Grade {
            colunas,
            linhas,
            celulas,
            cursor,
        })
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn emu(colunas: u16, linhas: u16) -> GhosttyEmu {
        GhosttyEmu::novo(colunas, linhas).expect("criar emulador")
    }

    #[test]
    fn texto_simples_e_quebra_de_linha() {
        let mut e = emu(20, 5);
        e.alimentar(b"ola\r\nmundo");
        let g = e.ler_grade().unwrap();
        assert_eq!(g.linha_como_texto(0).as_deref(), Some("ola"));
        assert_eq!(g.linha_como_texto(1).as_deref(), Some("mundo"));
        assert_eq!(g.cursor, (5, 1));
    }

    #[test]
    fn sequencias_de_cor_nao_aparecem_no_texto() {
        let mut e = emu(20, 2);
        e.alimentar(b"\x1b[31mvermelho\x1b[0m normal");
        let g = e.ler_grade().unwrap();
        assert_eq!(g.linha_como_texto(0).as_deref(), Some("vermelho normal"));
    }

    #[test]
    fn caractere_largo_ocupa_duas_celulas_e_a_segunda_fica_vazia() {
        let mut e = emu(10, 1);
        e.alimentar("日本".as_bytes());
        let g = e.ler_grade().unwrap();
        assert_eq!(g.celulas[0].texto, "日");
        assert!(!g.celulas[0].espacadora);
        assert_eq!(g.celulas[1].texto, "");
        assert!(g.celulas[1].espacadora);
        assert_eq!(g.celulas[2].texto, "本");
        assert_eq!(g.linha_como_texto(0).as_deref(), Some("日本"));
    }

    #[test]
    fn bytes_em_pedacos_dao_o_mesmo_resultado() {
        let mut e = emu(10, 1);
        let utf8 = "é".as_bytes();
        e.alimentar(&utf8[..1]);
        e.alimentar(&utf8[1..]);
        assert_eq!(
            e.ler_grade().unwrap().linha_como_texto(0).as_deref(),
            Some("é")
        );
    }

    #[test]
    fn redimensionar_muda_a_grade() {
        let mut e = emu(10, 3);
        e.redimensionar(20, 6).unwrap();
        let g = e.ler_grade().unwrap();
        assert_eq!((g.colunas, g.linhas), (20, 6));
        assert_eq!(g.celulas.len(), 120);
    }

    #[test]
    fn limpar_tela_apaga_o_conteudo() {
        let mut e = emu(10, 2);
        e.alimentar(b"sujo");
        e.alimentar(b"\x1b[2J\x1b[H");
        assert_eq!(e.ler_grade().unwrap().para_texto(), "");
    }

    #[test]
    fn consulta_de_atributos_gera_resposta_para_o_pty() {
        let mut e = emu(10, 2);
        e.alimentar(b"\x1b[c");
        let respostas = e.respostas_pendentes();
        assert!(!respostas.is_empty(), "esperava resposta a DA1");
        assert!(respostas[0].starts_with(b"\x1b["));
        assert!(e.respostas_pendentes().is_empty(), "fila deve esvaziar");
    }

    #[test]
    fn fila_de_respostas_tem_teto() {
        let mut e = emu(10, 2);
        // Cada DA1 gera uma resposta; sem drenar, a fila nao passa do teto.
        for _ in 0..20_000 {
            e.alimentar(b"\x1b[c");
        }
        let total: usize = e.respostas_pendentes().iter().map(Vec::len).sum();
        assert!(total <= MAX_RESPOSTAS_BYTES, "fila passou do teto: {total}");
        assert!(total > 0);
    }

    #[test]
    fn tamanho_zero_e_erro() {
        assert!(GhosttyEmu::novo(0, 5).is_err());
    }
}

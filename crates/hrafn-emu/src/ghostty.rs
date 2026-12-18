//! Implementacao de [`Emulador`] sobre a ligacao `ghostty-vt` (vendorizada, adaptada do herdr).

use crate::{Celula, Emulador, ErroEmu, Grade, Metadados, Repintura};
use ghostty_vt::{CellWide, Terminal};
use std::sync::{Arc, Mutex};

/// Tamanho maximo do historico de rolagem, em bytes.
const MAX_ROLAGEM_BYTES: usize = 10_000_000;

/// Teto de bytes de respostas pendentes (respostas alem disso sao descartadas).
const MAX_RESPOSTAS_BYTES: usize = 64 * 1024;

fn erro<E: std::fmt::Debug>(e: E) -> ErroEmu {
    ErroEmu(format!("{e:?}"))
}

/// Fila de respostas que o emulador quer devolver ao programa, limitada em bytes.
#[derive(Default)]
struct FilaRespostas {
    itens: Vec<Vec<u8>>,
    bytes: usize,
}

/// Emulador baseado no `ghostty-vt`. A ligacao e `Send`, mas cada instancia deve ser usada por
/// uma thread de cada vez (o `libghostty-vt` nao e thread-safe por dentro).
pub struct GhosttyEmu {
    terminal: Terminal,
    respostas: Arc<Mutex<FilaRespostas>>,
    /// Ultimo diretorio informado por OSC 7 (o ghostty-vt so entrega as mudancas uma vez).
    cwd: Option<String>,
}

impl std::fmt::Debug for GhosttyEmu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhosttyEmu").finish_non_exhaustive()
    }
}

impl GhosttyEmu {
    /// Cria um emulador com o tamanho dado. Colunas e linhas devem ser maiores que zero.
    pub fn novo(colunas: u16, linhas: u16) -> Result<Self, ErroEmu> {
        if colunas == 0 || linhas == 0 {
            return Err(ErroEmu(
                "colunas e linhas devem ser maiores que zero".into(),
            ));
        }
        let mut terminal = Terminal::new(colunas, linhas, MAX_ROLAGEM_BYTES).map_err(erro)?;
        let respostas = Arc::new(Mutex::new(FilaRespostas::default()));
        let fila = Arc::clone(&respostas);
        terminal
            .set_write_pty_callback(move |bytes: &[u8]| {
                // Fila limitada: quem nunca drena (so usa a trait) nao enche a memoria.
                if let Ok(mut f) = fila.lock() {
                    if f.bytes + bytes.len() <= MAX_RESPOSTAS_BYTES {
                        f.bytes += bytes.len();
                        f.itens.push(bytes.to_vec());
                    }
                }
            })
            .map_err(erro)?;
        Ok(Self {
            terminal,
            respostas,
            cwd: None,
        })
    }

    /// Bytes acumulados que devem ser escritos de volta no PTY, na ordem. Esvazia a fila.
    ///
    /// Fica fora da trait de proposito (a arquitetura fixa tres funcoes), mas quem liga o
    /// emulador a um PTY real precisa escreve-los, senao programas que consultam o terminal
    /// podem travar esperando a resposta.
    pub fn respostas_pendentes(&mut self) -> Vec<Vec<u8>> {
        match self.respostas.lock() {
            Ok(mut f) => {
                f.bytes = 0;
                std::mem::take(&mut f.itens)
            }
            Err(_) => Vec::new(),
        }
    }
}

impl Emulador for GhosttyEmu {
    fn alimentar(&mut self, bytes: &[u8]) {
        self.terminal.write(bytes);
        if let Some(url) = self.terminal.take_pwd_changes().pop() {
            self.cwd = caminho_de_url(&url);
        }
    }

    fn redimensionar(&mut self, colunas: u16, linhas: u16) -> Result<(), ErroEmu> {
        if colunas == 0 || linhas == 0 {
            return Err(ErroEmu(
                "colunas e linhas devem ser maiores que zero".into(),
            ));
        }
        // Tamanho de celula em pixels desconhecido na Fase 0.
        self.terminal.resize(colunas, linhas, 0, 0).map_err(erro)
    }

    fn ler_grade(&self) -> Result<Grade, ErroEmu> {
        let colunas = self.terminal.cols().map_err(erro)?;
        let linhas = self.terminal.rows().map_err(erro)?;
        // A tela ativa e o fim da tela total (historico + tela ativa).
        let total = self.terminal.total_rows().map_err(erro)?;
        let inicio = total.saturating_sub(usize::from(linhas));
        let mut celulas = Vec::with_capacity(usize::from(colunas) * usize::from(linhas));
        for y in 0..usize::from(linhas) {
            let linha = u32::try_from(inicio + y).map_err(erro)?;
            let antes = celulas.len();
            self.terminal
                .for_each_screen_row_cell(linha, |largura, pontos| {
                    celulas.push(Celula {
                        texto: pontos.iter().filter_map(|&p| char::from_u32(p)).collect(),
                        espacadora: matches!(largura, CellWide::SpacerTail | CellWide::SpacerHead),
                    });
                })
                .map_err(erro)?;
            // Uma linha ausente do historico vem vazia: completa com celulas vazias.
            celulas.resize(antes + usize::from(colunas), Celula::default());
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

impl Metadados for GhosttyEmu {
    fn titulo(&self) -> Option<String> {
        let t = self.terminal.title().ok()?;
        (!t.is_empty()).then(|| String::from_utf8_lossy(&t).into_owned())
    }

    fn cwd_reportado(&self) -> Option<String> {
        self.cwd.clone()
    }
}

/// `file://host/caminho%20x` vira `/caminho x`. Outro esquema ou URL sem caminho: `None`.
fn caminho_de_url(url: &[u8]) -> Option<String> {
    let resto = url.strip_prefix(b"file://")?;
    let inicio = resto.iter().position(|&b| b == b'/')?;
    let bruto = &resto[inicio..];
    let mut out = Vec::with_capacity(bruto.len());
    let mut i = 0;
    while i < bruto.len() {
        if bruto[i] == b'%' && i + 2 < bruto.len() {
            let hex = std::str::from_utf8(&bruto[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bruto[i]);
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

impl Repintura for GhosttyEmu {
    fn repintar(&self, historico: usize) -> Result<Vec<u8>, ErroEmu> {
        self.terminal.paint(historico).map_err(erro)
    }

    fn continuacao(&self) -> Result<Vec<u8>, ErroEmu> {
        self.terminal.continuation().map_err(erro)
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
    fn tbc_sem_parametro_limpa_a_tabulacao_atual() {
        // Regressao: o libghostty-vt vendorizado ignorava `CSI g` sem parametro (patch
        // hrafn-0001). Pela especificacao VT vale 0: limpa a tabulacao na coluna do cursor.
        let mut e = emu(40, 2);
        e.alimentar(b"abcdefgh\x1b[g\x1b[1G\t");
        assert_eq!(e.ler_grade().unwrap().cursor, (16, 0));
        // Controle: com o parametro explicito o resultado e o mesmo.
        let mut e2 = emu(40, 2);
        e2.alimentar(b"abcdefgh\x1b[0g\x1b[1G\t");
        assert_eq!(e2.ler_grade().unwrap().cursor, (16, 0));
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

    #[test]
    fn titulo_e_cwd_reportados_pelo_programa() {
        let mut e = emu(20, 2);
        assert_eq!(e.titulo(), None);
        assert_eq!(e.cwd_reportado(), None);
        e.alimentar(b"\x1b]2;meu titulo\x07");
        assert_eq!(e.titulo().as_deref(), Some("meu titulo"));
        e.alimentar(b"\x1b]7;file://maquina/tmp/a%20b\x07");
        assert_eq!(e.cwd_reportado().as_deref(), Some("/tmp/a b"));
        // A informacao persiste depois de alimentar outros bytes.
        e.alimentar(b"texto");
        assert_eq!(e.cwd_reportado().as_deref(), Some("/tmp/a b"));
        assert_eq!(e.titulo().as_deref(), Some("meu titulo"));
    }

    #[test]
    fn url_de_cwd_invalida_vira_none() {
        assert_eq!(caminho_de_url(b"http://x/y"), None);
        assert_eq!(caminho_de_url(b"file://semcaminho"), None);
        assert_eq!(caminho_de_url(b"file:///tmp").as_deref(), Some("/tmp"));
        assert_eq!(
            caminho_de_url(b"file:///a%zz%4").as_deref(),
            Some("/a%zz%4")
        );
    }
}

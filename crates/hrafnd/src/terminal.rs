//! Registro de terminais e a thread dona de cada emulador.
//!
//! O `GhosttyEmu` nao e `Sync` e o libghostty-vt nao e thread-safe por dentro: cada emulador
//! vive numa thread so, que recebe [`Msg`] por canal. Quem quer a tela manda `Msg::Ler` e
//! espera a resposta por outro canal.

use hrafn_emu::{Emulador, GhosttyEmu};
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

pub fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Um panico em outra thread nao deve derrubar o daemon inteiro.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tela lida do emulador.
#[derive(Debug, Clone)]
pub struct Leitura {
    pub texto: String,
    pub colunas: u16,
    pub linhas: u16,
    pub cursor: (u16, u16),
    /// Posicao na saida do terminal (em bytes) onde a tela termina.
    pub saida_seq: u64,
}

pub enum Msg {
    /// Saida do PTY que comeca no offset absoluto dado.
    Bytes(u64, Vec<u8>),
    Redimensionar(u16, u16),
    Ler(Sender<Option<Leitura>>),
}

/// Estado mutavel de um terminal, atras de um lock pequeno (nunca segurado durante E/S).
#[derive(Debug, Clone)]
pub struct Estado {
    pub vivo: bool,
    pub codigo: Option<i32>,
    pub sinal: Option<String>,
    pub colunas: u16,
    pub linhas: u16,
    /// Offset logo apos o ultimo byte recebido do holder.
    pub recebido: u64,
}

pub struct Terminal {
    pub id: u32,
    pub pid: u32,
    pub rotulo: Option<String>,
    pub cwd: Option<String>,
    pub estado: Mutex<Estado>,
    pub emu: Sender<Msg>,
}

impl Terminal {
    pub fn nome(&self) -> String {
        format!("t{}", self.id)
    }
}

/// Cria o terminal e a thread do emulador. Em adocao, `vivo` e o que o holder informou.
pub fn criar(
    id: u32,
    pid: u32,
    colunas: u16,
    linhas: u16,
    vivo: bool,
    rotulo: Option<String>,
    cwd: Option<String>,
) -> Result<Arc<Terminal>, String> {
    let emu = GhosttyEmu::novo(colunas, linhas).map_err(|e| e.to_string())?;
    let (tx, rx) = channel::<Msg>();
    thread::Builder::new()
        .name(format!("emu-t{id}"))
        .spawn(move || laco_emulador(emu, rx))
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(Terminal {
        id,
        pid,
        rotulo,
        cwd,
        estado: Mutex::new(Estado {
            vivo,
            codigo: None,
            sinal: None,
            colunas,
            linhas,
            recebido: 0,
        }),
        emu: tx,
    }))
}

fn laco_emulador(mut emu: GhosttyEmu, rx: std::sync::mpsc::Receiver<Msg>) {
    let mut seq = 0u64;
    for msg in rx {
        match msg {
            Msg::Bytes(offset, dados) => {
                emu.alimentar(&dados);
                seq = offset + dados.len() as u64;
                // Decisao 2: so o cliente responde as consultas do terminal. Esvazia a fila
                // para ela nao acumular, e descarta o conteudo.
                drop(emu.respostas_pendentes());
            }
            Msg::Redimensionar(c, l) => {
                let _ = emu.redimensionar(c, l);
            }
            Msg::Ler(resp) => {
                let leitura = emu.ler_grade().ok().map(|g| Leitura {
                    texto: g.para_texto(),
                    colunas: g.colunas,
                    linhas: g.linhas,
                    cursor: g.cursor,
                    saida_seq: seq,
                });
                let _ = resp.send(leitura);
            }
        }
    }
}

/// Registro de todos os terminais, indexado pelo id numerico do holder.
#[derive(Default)]
pub struct Registro {
    mapa: Mutex<BTreeMap<u32, Arc<Terminal>>>,
}

impl Registro {
    pub fn inserir(&self, t: Arc<Terminal>) {
        travar(&self.mapa).insert(t.id, t);
    }

    pub fn obter(&self, id: u32) -> Option<Arc<Terminal>> {
        travar(&self.mapa).get(&id).cloned()
    }

    /// Procura por `t<N>`.
    pub fn por_nome(&self, nome: &str) -> Option<Arc<Terminal>> {
        let n: u32 = nome.strip_prefix('t')?.parse().ok()?;
        // Formato estrito: rejeita "t007" e "t+7".
        (nome == format!("t{n}")).then(|| self.obter(n)).flatten()
    }

    pub fn todos(&self) -> Vec<Arc<Terminal>> {
        travar(&self.mapa).values().cloned().collect()
    }
}

//! Registro de terminais e a thread dona de cada emulador.
//!
//! O `GhosttyEmu` nao e `Sync` e o libghostty-vt nao e thread-safe por dentro: cada emulador
//! vive numa thread so, que recebe [`Msg`] por canal. Quem quer a tela manda `Msg::Ler` e
//! espera a resposta por outro canal.

use crate::eventos::Barramento;
use hrafn_emu::{Emulador, GhosttyEmu, Metadados};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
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
    /// Titulo informado pelo programa (OSC 0 e 2).
    pub titulo: Option<String>,
    /// Diretorio informado pelo programa (OSC 7); vence o `cwd` do `terminal.run`.
    pub cwd_osc: Option<String>,
    /// Nome do processo em primeiro plano.
    pub processo: Option<String>,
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
pub struct Novo {
    pub id: u32,
    pub pid: u32,
    pub colunas: u16,
    pub linhas: u16,
    pub vivo: bool,
    pub rotulo: Option<String>,
    pub cwd: Option<String>,
}

pub fn criar(n: Novo, bus: &Arc<Barramento>) -> Result<Arc<Terminal>, String> {
    let Novo {
        id,
        pid,
        colunas,
        linhas,
        vivo,
        rotulo,
        cwd,
    } = n;
    let emu = GhosttyEmu::novo(colunas, linhas).map_err(|e| e.to_string())?;
    let (tx, rx) = channel::<Msg>();
    let t = Arc::new(Terminal {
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
            titulo: None,
            cwd_osc: None,
            processo: None,
        }),
        emu: tx,
    });
    // A thread guarda so um `Weak`: o terminal nao fica preso por ela.
    let fraco = Arc::downgrade(&t);
    let bus = bus.clone();
    thread::Builder::new()
        .name(format!("emu-t{id}"))
        .spawn(move || laco_emulador(emu, rx, fraco, bus))
        .map_err(|e| e.to_string())?;
    Ok(t)
}

/// Objeto de terminal do protocolo (`terminal.ls`, `terminal.criado`, estado da assinatura).
pub fn info(t: &Terminal) -> Value {
    let e = travar(&t.estado).clone();
    let mut v = json!({
        "id": t.nome(),
        "pid": t.pid,
        "vivo": e.vivo,
        "colunas": e.colunas,
        "linhas": e.linhas,
    });
    let o = v.as_object_mut().expect("objeto");
    if let Some(r) = &t.rotulo {
        o.insert("rotulo".into(), json!(r));
    }
    if let Some(c) = e.cwd_osc.as_ref().or(t.cwd.as_ref()) {
        o.insert("cwd".into(), json!(c));
    }
    if let Some(x) = &e.titulo {
        o.insert("titulo".into(), json!(x));
    }
    if let Some(x) = &e.processo {
        o.insert("processo".into(), json!(x));
    }
    if let Some(c) = e.codigo {
        o.insert("codigo_saida".into(), json!(c));
    }
    v
}

fn laco_emulador(
    mut emu: GhosttyEmu,
    rx: std::sync::mpsc::Receiver<Msg>,
    terminal: Weak<Terminal>,
    bus: Arc<Barramento>,
) {
    let mut seq = 0u64;
    // O que ja foi publicado (ou ja estava la), para so ir ao barramento quando muda.
    let mut ult_titulo: Option<String> = None;
    let mut ult_cwd: Option<String> = None;
    for msg in rx {
        match msg {
            Msg::Bytes(offset, dados) => {
                emu.alimentar(&dados);
                seq = offset + dados.len() as u64;
                // Decisao 2: so o cliente responde as consultas do terminal. Esvazia a fila
                // para ela nao acumular, e descarta o conteudo.
                drop(emu.respostas_pendentes());
                // ponytail: titulo apagado (OSC 2 vazio) nao gera evento; so valores novos.
                let titulo = emu.titulo().filter(|t| Some(t) != ult_titulo.as_ref());
                let cwd = emu.cwd_reportado().filter(|c| Some(c) != ult_cwd.as_ref());
                if titulo.is_some() || cwd.is_some() {
                    if let Some(t) = terminal.upgrade() {
                        if let Some(novo) = titulo {
                            ult_titulo = Some(novo.clone());
                            publicar_campo(&bus, &t, "terminal.titulo", "titulo", novo, |e| {
                                &mut e.titulo
                            });
                        }
                        if let Some(novo) = cwd {
                            ult_cwd = Some(novo.clone());
                            publicar_campo(&bus, &t, "terminal.cwd", "cwd", novo, |e| {
                                &mut e.cwd_osc
                            });
                        }
                    }
                }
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

/// Grava um campo de texto do estado e publica o evento, so se o valor mudou de verdade.
pub fn publicar_campo(
    bus: &Barramento,
    t: &Terminal,
    tipo: &'static str,
    campo: &'static str,
    novo: String,
    sel: impl FnOnce(&mut Estado) -> &mut Option<String>,
) {
    bus.mudar(|| {
        let mut e = travar(&t.estado);
        let atual = sel(&mut e);
        if atual.as_deref() == Some(novo.as_str()) {
            return None;
        }
        *atual = Some(novo.clone());
        Some((tipo, json!({ "terminal": t.nome(), campo: novo })))
    });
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

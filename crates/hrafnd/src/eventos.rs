//! Barramento de eventos numerados e a fila limitada de cada assinante (`eventos.assinar`).
//!
//! Desenho (so o desenho, nenhum codigo copiado; ver NOTICE): `Events` do herdr-core. Aqui so
//! threads e `std`.
//!
//! Regras:
//! - Quem muda o estado de um terminal chama [`Barramento::mudar`]: a mudanca e a publicacao
//!   acontecem sob o mesmo lock do barramento. Por isso quem assina (que captura o estado sob
//!   esse lock) nunca ve uma mudanca no estado e depois o evento dela de novo, nem perde uma.
//! - Ordem de locks: barramento, depois registro, depois estado do terminal, depois fila do
//!   assinante. Nada segura um lock mais interno e pede um mais externo.
//! - O produtor nunca espera ninguem: publicar so mexe em memoria. A fila de cada assinante vai
//!   ate `limite` eventos; ao passar disso ela e descartada inteira e fica um unico `perdidos`
//!   com o estado atual.
//! - O `seq` de cada assinante e atribuido na hora de escrever no socket: cresce de um em um,
//!   sem buracos, mesmo com o filtro `tipos` e mesmo depois de um `perdidos` (que ocupa o lugar
//!   dos descartados). A base e o `seq` global (contador de eventos publicados) da resposta de
//!   `eventos.assinar`, entao o primeiro evento entregue tem `seq` da resposta mais 1.
//!   ponytail: `desde` e aceito e ignorado; historico para reconexao fica para a Fase 5.

use crate::terminal::{info, travar, Registro};
use hrafn_proto::quadro::{self, DATA, MAX_PAYLOAD};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};

/// Tamanho da fila de cada assinante, pela spec.
pub const FILA_PADRAO: usize = 1024;

pub enum Item {
    Evento { tipo: String, dados: Value },
    Perdidos(Vec<Value>),
}

struct Fila {
    itens: VecDeque<Item>,
    fechado: bool,
}

pub struct Assinante {
    tipos: Option<Vec<String>>,
    fila: Mutex<Fila>,
    cv: Condvar,
}

impl Assinante {
    fn quer(&self, tipo: &str) -> bool {
        self.tipos
            .as_ref()
            .is_none_or(|t| t.iter().any(|x| x == tipo))
    }

    fn fechar(&self) {
        travar(&self.fila).fechado = true;
        self.cv.notify_all();
    }
}

struct Interno {
    seq: u64,
    assinantes: Vec<Arc<Assinante>>,
}

pub struct Barramento {
    epoca: String,
    limite: usize,
    registro: Arc<Registro>,
    interno: Mutex<Interno>,
}

/// Texto aleatorio curto, novo a cada subida do daemon.
fn gerar_epoca() -> String {
    let mut b = [0u8; 8];
    let lido = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_ok();
    if !lido {
        // Sem /dev/urandom: hora e pid ja distinguem duas subidas.
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        b = (t ^ (u64::from(std::process::id()) << 40)).to_le_bytes();
    }
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("e-{hex}")
}

impl Barramento {
    pub fn novo(registro: Arc<Registro>, limite: usize) -> Arc<Self> {
        Arc::new(Self {
            epoca: gerar_epoca(),
            limite: limite.max(2),
            registro,
            interno: Mutex::new(Interno {
                seq: 0,
                assinantes: Vec::new(),
            }),
        })
    }

    fn estado(&self) -> Vec<Value> {
        self.registro.todos().iter().map(|t| info(t)).collect()
    }

    /// Aplica uma mudanca de estado e publica o evento dela, tudo sob o lock do barramento.
    /// `f` faz a mudanca e devolve o evento, ou `None` se nada mudou de fato.
    pub fn mudar<F: FnOnce() -> Option<(&'static str, Value)>>(&self, f: F) {
        let mut b = travar(&self.interno);
        let Some((tipo, dados)) = f() else { return };
        b.seq += 1;
        for a in b.assinantes.iter().filter(|a| a.quer(tipo)) {
            let mut fila = travar(&a.fila);
            if fila.fechado {
                continue;
            }
            if fila.itens.len() >= self.limite {
                // Assinante lento: o estado atual (que ja inclui esta mudanca) substitui tudo.
                fila.itens.clear();
                fila.itens.push_back(Item::Perdidos(self.estado()));
            } else {
                fila.itens.push_back(Item::Evento {
                    tipo: tipo.to_string(),
                    dados: dados.clone(),
                });
            }
            drop(fila);
            a.cv.notify_one();
        }
    }

    /// Registra o assinante e captura o estado sob o mesmo lock. Devolve
    /// `(assinante, epoca, seq, terminais)`.
    pub fn assinar(&self, tipos: Option<Vec<String>>) -> (Arc<Assinante>, String, u64, Vec<Value>) {
        let mut b = travar(&self.interno);
        let a = Arc::new(Assinante {
            tipos,
            fila: Mutex::new(Fila {
                itens: VecDeque::new(),
                fechado: false,
            }),
            cv: Condvar::new(),
        });
        b.assinantes.push(a.clone());
        (a, self.epoca.clone(), b.seq, self.estado())
    }

    pub fn remover(&self, a: &Arc<Assinante>) {
        a.fechar();
        travar(&self.interno)
            .assinantes
            .retain(|x| !Arc::ptr_eq(x, a));
    }
}

/// Corpo JSON-RPC (notificacao `evento`) de um item, ja com o `seq` do assinante.
fn notificacao(seq: u64, item: Item) -> Vec<u8> {
    let (tipo, dados) = match item {
        Item::Evento { tipo, dados } => (tipo, dados),
        Item::Perdidos(t) => ("perdidos".to_string(), json!({ "terminais": t })),
    };
    let v = json!({
        "jsonrpc": "2.0",
        "method": "evento",
        "params": { "seq": seq, "tipo": tipo, "dados": dados },
    });
    serde_json::to_vec(&v).expect("evento sempre serializa")
}

/// Thread de escrita de um assinante: tira itens da fila e escreve no socket. Se a escrita
/// falha (cliente morto, ou parado alem do prazo do socket), derruba so a conexao dele.
pub fn servir(bus: Arc<Barramento>, a: Arc<Assinante>, escrita: Arc<Mutex<UnixStream>>, base: u64) {
    let mut seq = base;
    loop {
        let itens: Vec<Item> = {
            let mut f = travar(&a.fila);
            while f.itens.is_empty() && !f.fechado {
                f = a.cv.wait(f).unwrap_or_else(|e| e.into_inner());
            }
            if f.fechado {
                return;
            }
            f.itens.drain(..).collect()
        };
        let mut buf = Vec::new();
        for item in itens {
            seq += 1;
            let corpo = notificacao(seq, item);
            if corpo.len() > MAX_PAYLOAD {
                // Nao cabe num quadro: o assinante nao tem como continuar sem buraco.
                derrubar(&bus, &a, &escrita);
                return;
            }
            buf.extend_from_slice(&quadro::codificar(0, DATA, &corpo));
        }
        let mut s = travar(&escrita);
        if s.write_all(&buf).is_err() {
            drop(s);
            derrubar(&bus, &a, &escrita);
            return;
        }
    }
}

fn derrubar(bus: &Barramento, a: &Arc<Assinante>, escrita: &Mutex<UnixStream>) {
    bus.remover(a);
    let _ = travar(escrita).shutdown(Shutdown::Both);
}

#[cfg(test)]
mod testes {
    use super::*;

    fn bus(limite: usize) -> Arc<Barramento> {
        Barramento::novo(Arc::new(Registro::default()), limite)
    }

    fn tipos(a: &Assinante) -> Vec<String> {
        travar(&a.fila)
            .itens
            .iter()
            .map(|i| match i {
                Item::Evento { tipo, .. } => tipo.clone(),
                Item::Perdidos(_) => "perdidos".into(),
            })
            .collect()
    }

    #[test]
    fn epocas_diferentes_a_cada_barramento() {
        assert_ne!(bus(4).epoca, bus(4).epoca);
    }

    #[test]
    fn fila_cheia_vira_um_perdidos_e_nao_afeta_o_outro_assinante() {
        let b = bus(3);
        let (lento, _, seq0, _) = b.assinar(None);
        let (outro, _, _, _) = b.assinar(None);
        assert_eq!(seq0, 0);
        for i in 0..3 {
            b.mudar(|| Some(("terminal.titulo", json!({ "i": i }))));
            // O "outro" assinante drena sempre.
            travar(&outro.fila).itens.clear();
        }
        assert_eq!(tipos(&lento).len(), 3);
        b.mudar(|| Some(("terminal.titulo", json!({}))));
        assert_eq!(tipos(&lento), ["perdidos"]);
        assert_eq!(tipos(&outro), ["terminal.titulo"]);
        // Depois do perdidos a fila volta a crescer normalmente.
        b.mudar(|| Some(("terminal.cwd", json!({}))));
        assert_eq!(tipos(&lento), ["perdidos", "terminal.cwd"]);
    }

    #[test]
    fn filtro_de_tipos_e_mudanca_sem_evento() {
        let b = bus(8);
        let (a, _, _, _) = b.assinar(Some(vec!["terminal.cwd".into()]));
        b.mudar(|| Some(("terminal.titulo", json!({}))));
        b.mudar(|| None);
        b.mudar(|| Some(("terminal.cwd", json!({}))));
        assert_eq!(tipos(&a), ["terminal.cwd"]);
        assert_eq!(travar(&b.interno).seq, 2);
    }

    #[test]
    fn perdidos_tem_o_formato_da_spec() {
        let v: Value =
            serde_json::from_slice(&notificacao(5, Item::Perdidos(vec![json!({"id": "t1"})])))
                .unwrap();
        assert_eq!(v["method"], "evento");
        assert_eq!(v["params"]["seq"], 5);
        assert_eq!(v["params"]["tipo"], "perdidos");
        assert_eq!(v["params"]["dados"]["terminais"][0]["id"], "t1");
    }
}

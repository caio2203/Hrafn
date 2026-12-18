//! Canais de terminal de uma conexao: filas por canal, creditos e a thread que escreve no socket.
//!
//! Desenho (so o desenho, nenhum codigo copiado; ver NOTICE): `viewers.rs` e `wire.rs`
//! (`Outbox`, credito) do herdr-core.
//!
//! Regras:
//! - Quem produz (a thread dona do emulador, ou uma thread de conexao) so mexe em memoria: empurra
//!   itens na fila do canal sob o lock da [`Saida`] e acorda a thread de escrita. Nunca escreve
//!   no socket, entao um cliente lento nao segura o PTY, o holder nem outros clientes.
//! - Cada canal tem fila propria. `Data` e `Snapshot` gastam creditos (`WINDOW` no inicio, o
//!   cliente repoe com `CREDIT`); sem credito a fila espera. `Tamanho` e `Fim` nao gastam, mas
//!   mantem a ordem em relacao aos bytes.
//! - A fila limita-se a `MAX_PENDING`: quem produz detecta o estouro ([`Saida::dados`]) e
//!   troca a fila por um snapshot novo ([`Saida::reiniciar`]); so o ultimo snapshot vale.
//! - Um canal novo nasce retido: a resposta JSON-RPC do attach tem de sair antes dos quadros do
//!   canal, entao a conexao so o libera depois de escrever a resposta.
//! - Um `Snapshot` e um quadro so e nao pode ser partido: ele sai se ainda ha credito positivo e
//!   pode deixar o saldo negativo (o cliente repoe ao consumi-lo). `Data` e partido para caber.

use crate::terminal::travar;
use hrafn_proto::quadro::{self, CLOSE, DATA, MAX_PENDING, SNAPSHOT, TAMANHO, WINDOW};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

/// Maior corpo de `DATA` por quadro.
const FATIA: usize = 64 * 1024;
/// Quanto um `Tamanho` pesa na fila, para o limite cobrir quem so manda `RESIZE`.
const PESO_TAMANHO: usize = 1024;

pub enum Item {
    Tamanho(u16, u16, bool),
    Snapshot(u64, Vec<u8>),
    Data(Vec<u8>),
    /// `CLOSE` com `{"motivo":"saiu"}`: o processo do terminal acabou.
    Fim,
}

struct Fila {
    itens: VecDeque<Item>,
    /// Soma dos pesos dos itens que nao sao `Snapshot`.
    peso: usize,
    credito: i64,
    liberado: bool,
}

struct Est {
    filas: BTreeMap<u32, Fila>,
    fechado: bool,
}

/// Saida de uma conexao para os canais de terminal.
pub struct Saida {
    est: Mutex<Est>,
    cv: Condvar,
}

fn peso(i: &Item) -> usize {
    match i {
        Item::Data(v) => v.len(),
        Item::Tamanho(..) => PESO_TAMANHO,
        Item::Snapshot(..) | Item::Fim => 0,
    }
}

impl Saida {
    /// Cria a saida e a thread que escreve em `escrita` (o mesmo socket das respostas JSON-RPC).
    pub fn nova(escrita: Arc<Mutex<UnixStream>>) -> Result<Arc<Self>, String> {
        let s = Arc::new(Self {
            est: Mutex::new(Est {
                filas: BTreeMap::new(),
                fechado: false,
            }),
            cv: Condvar::new(),
        });
        let t = s.clone();
        thread::Builder::new()
            .name("saida".into())
            .spawn(move || t.laco_escrita(escrita))
            .map_err(|e| e.to_string())?;
        Ok(s)
    }

    /// Abre o canal, retido ate [`Saida::liberar`].
    pub fn abrir(&self, canal: u32) {
        let mut e = travar(&self.est);
        if e.fechado {
            return;
        }
        e.filas.insert(
            canal,
            Fila {
                itens: VecDeque::new(),
                peso: 0,
                credito: WINDOW as i64,
                liberado: false,
            },
        );
    }

    pub fn empurrar(&self, canal: u32, item: Item) {
        let mut e = travar(&self.est);
        if let Some(f) = e.filas.get_mut(&canal) {
            Self::por(f, item);
        }
        drop(e);
        self.cv.notify_one();
    }

    fn por(f: &mut Fila, item: Item) {
        f.peso += peso(&item);
        f.itens.push_back(item);
    }

    /// Empurra bytes de saida. Devolve `true` (sem empurrar nada) se a fila estouraria
    /// `MAX_PENDING`: quem chamou deve chamar [`Saida::reiniciar`].
    pub fn dados(&self, canal: u32, bytes: &[u8]) -> bool {
        let mut e = travar(&self.est);
        let Some(f) = e.filas.get_mut(&canal) else {
            return false;
        };
        if f.peso + bytes.len() > MAX_PENDING {
            return true;
        }
        // Junta com o ultimo `Data` enquanto ele e pequeno: menos quadros e menos alocacoes.
        if let Some(Item::Data(v)) = f.itens.back_mut() {
            if v.len() + bytes.len() <= FATIA {
                v.extend_from_slice(bytes);
                f.peso += bytes.len();
                drop(e);
                self.cv.notify_one();
                return false;
            }
        }
        Self::por(f, Item::Data(bytes.to_vec()));
        drop(e);
        self.cv.notify_one();
        false
    }

    /// Descarta tudo o que esta na fila do canal e poe so o tamanho atual e um snapshot novo.
    pub fn reiniciar(
        &self,
        canal: u32,
        colunas: u16,
        linhas: u16,
        lider: bool,
        seq: u64,
        snap: Vec<u8>,
    ) {
        let mut e = travar(&self.est);
        if let Some(f) = e.filas.get_mut(&canal) {
            f.itens.clear();
            f.peso = 0;
            Self::por(f, Item::Tamanho(colunas, linhas, lider));
            Self::por(f, Item::Snapshot(seq, snap));
        }
        drop(e);
        self.cv.notify_one();
    }

    pub fn liberar(&self, canal: u32) {
        if let Some(f) = travar(&self.est).filas.get_mut(&canal) {
            f.liberado = true;
        }
        self.cv.notify_one();
    }

    pub fn remover(&self, canal: u32) {
        travar(&self.est).filas.remove(&canal);
    }

    pub fn creditar(&self, canal: u32, n: u32) {
        if let Some(f) = travar(&self.est).filas.get_mut(&canal) {
            f.credito = f.credito.saturating_add(i64::from(n));
        }
        self.cv.notify_one();
    }

    /// Encerra a thread de escrita e descarta o que estava na fila.
    pub fn fechar(&self) {
        let mut e = travar(&self.est);
        e.fechado = true;
        e.filas.clear();
        drop(e);
        self.cv.notify_all();
    }

    /// Tira dos canais liberados o que o credito deixa sair, em ordem, no maximo uma fatia de
    /// bytes por canal (justica entre canais).
    fn coletar(e: &mut Est) -> Vec<Vec<u8>> {
        let mut quadros = Vec::new();
        let mut acabados = Vec::new();
        for (&canal, f) in e.filas.iter_mut() {
            if !f.liberado {
                continue;
            }
            let mut gasto = 0usize;
            while gasto < FATIA {
                match f.itens.front_mut() {
                    None => break,
                    Some(Item::Tamanho(c, l, lider)) => {
                        quadros.push(quadro::codificar(
                            canal,
                            TAMANHO,
                            &quadro::corpo_tamanho(*c, *l, *lider),
                        ));
                        f.peso -= PESO_TAMANHO;
                        f.itens.pop_front();
                    }
                    Some(Item::Fim) => {
                        quadros.push(quadro::codificar(canal, CLOSE, br#"{"motivo":"saiu"}"#));
                        acabados.push(canal);
                        break;
                    }
                    Some(Item::Snapshot(..)) => {
                        if f.credito <= 0 {
                            break;
                        }
                        let Some(Item::Snapshot(seq, bytes)) = f.itens.pop_front() else {
                            unreachable!()
                        };
                        let corpo = quadro::corpo_snapshot(seq, &bytes);
                        f.credito -= corpo.len() as i64;
                        gasto += corpo.len();
                        quadros.push(quadro::codificar(canal, SNAPSHOT, &corpo));
                    }
                    Some(Item::Data(v)) => {
                        if f.credito <= 0 {
                            break;
                        }
                        let n = v.len().min(f.credito as usize).min(FATIA);
                        let parte: Vec<u8> = if n == v.len() {
                            match f.itens.pop_front() {
                                Some(Item::Data(v)) => v,
                                _ => unreachable!(),
                            }
                        } else {
                            v.drain(..n).collect()
                        };
                        f.peso -= n;
                        f.credito -= n as i64;
                        gasto += n;
                        quadros.push(quadro::codificar(canal, DATA, &parte));
                    }
                }
            }
        }
        for c in acabados {
            e.filas.remove(&c);
        }
        quadros
    }

    fn laco_escrita(self: Arc<Self>, escrita: Arc<Mutex<UnixStream>>) {
        loop {
            let lote = {
                let mut e = travar(&self.est);
                loop {
                    if e.fechado {
                        return;
                    }
                    let l = Self::coletar(&mut e);
                    if !l.is_empty() {
                        break l;
                    }
                    e = self.cv.wait(e).unwrap_or_else(|x| x.into_inner());
                }
            };
            let mut s = travar(&escrita);
            for q in lote {
                if s.write_all(&q).is_err() {
                    // Cliente que nao le (prazo de escrita) ou que fechou: derruba so a conexao
                    // dele; a thread da conexao ve o erro de leitura e desanexa tudo.
                    let _ = s.shutdown(Shutdown::Both);
                    drop(s);
                    self.fechar();
                    return;
                }
            }
        }
    }
}

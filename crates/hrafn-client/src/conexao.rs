//! Conexao com o daemon: thread leitora, chamadas JSON-RPC e despacho de quadros.

use crate::anexo::Anexo;
use crate::caminho::dir_padrao;
use crate::subir::abrir_socket;
use hrafn_proto::quadro::{self, Decodificador, Quadro, DATA};
use hrafn_proto::rpc::{ErroRpc, HelloParams, HelloResultado, Pedido, Resposta, VERSAO_PROTO};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Codigo de `ErroRpc` usado quando a conexao com o daemon caiu (nao existe no protocolo).
pub const CONEXAO_PERDIDA: i64 = -1;

#[derive(Debug)]
pub enum ErroConexao {
    /// Diretorio de execucao recusado (dono ou permissao).
    Dir(String),
    /// Nao foi possivel subir o `hrafnd` ou ele nao respondeu.
    Subida(String),
    Io(String),
    /// O daemon recusou o `hello`.
    Rpc(ErroRpc),
}

impl std::fmt::Display for ErroConexao {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dir(m) | Self::Subida(m) | Self::Io(m) => f.write_str(m),
            Self::Rpc(e) => write!(f, "{} (codigo {})", e.message, e.code),
        }
    }
}

impl std::error::Error for ErroConexao {}

/// Como conectar. O padrao le o ambiente (`HRAFN_DIR`, `HRAFN_HRAFND`, XDG, TMPDIR).
#[derive(Debug, Clone)]
pub struct Configuracao {
    pub dir: Option<PathBuf>,
    /// Executavel do `hrafnd`; se ausente, `HRAFN_HRAFND` e depois o que esta ao lado do executavel atual.
    pub hrafnd: Option<PathBuf>,
    /// Variaveis de ambiente a mais para o `hrafnd` que for iniciado.
    pub env: Vec<(String, String)>,
    pub versao_proto: u32,
    pub nome_cliente: String,
}

impl Default for Configuracao {
    fn default() -> Self {
        Self {
            dir: None,
            hrafnd: None,
            env: Vec::new(),
            versao_proto: VERSAO_PROTO,
            nome_cliente: "hrafn-client".into(),
        }
    }
}

impl Configuracao {
    pub fn dir_efetivo(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(dir_padrao)
    }
}

/// Estado compartilhado entre o `Cliente`, os `Anexo`s e a thread leitora.
pub(crate) struct Nucleo {
    escrita: Mutex<UnixStream>,
    prox_id: AtomicU64,
    pendentes: Mutex<HashMap<u64, Pendente>>,
    canais: Mutex<HashMap<u32, Sender<Quadro>>>,
    fechada: AtomicBool,
}

struct Pendente {
    resp: Sender<Entrega>,
    attach: bool,
}

struct Entrega {
    resposta: Resposta,
    canal: Option<Receiver<Quadro>>,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Nucleo {
    pub(crate) fn escrever(&self, canal: u32, tipo: u8, corpo: &[u8]) -> std::io::Result<()> {
        let bytes = quadro::codificar(canal, tipo, corpo);
        travar(&self.escrita).write_all(&bytes)
    }

    pub(crate) fn soltar_canal(&self, canal: u32) {
        travar(&self.canais).remove(&canal);
    }

    fn encerrar(&self) {
        self.fechada.store(true, Ordering::SeqCst);
        travar(&self.pendentes).clear();
        travar(&self.canais).clear();
    }
}

/// O que uma mensagem JSON do canal 0 e.
#[derive(Debug, PartialEq)]
pub(crate) enum Mensagem {
    Resposta(Resposta),
    /// `params` da notificacao `evento`.
    Evento(Value),
    Ignorar,
}

pub(crate) fn classificar(corpo: &[u8]) -> Mensagem {
    let Ok(v) = serde_json::from_slice::<Value>(corpo) else {
        return Mensagem::Ignorar;
    };
    if v["method"] == "evento" {
        return Mensagem::Evento(v["params"].clone());
    }
    if v.get("method").is_some() || v.get("id").is_none() {
        return Mensagem::Ignorar;
    }
    match serde_json::from_value::<Resposta>(v) {
        Ok(r) => Mensagem::Resposta(r),
        Err(_) => Mensagem::Ignorar,
    }
}

fn despachar(n: &Nucleo, eventos: &Sender<Value>, q: Quadro) {
    if q.canal == 0 {
        if q.tipo != DATA {
            return;
        }
        match classificar(&q.corpo) {
            Mensagem::Evento(p) => {
                let _ = eventos.send(p);
            }
            Mensagem::Resposta(r) => {
                let Some(id) = r.id.as_u64() else { return };
                let Some(p) = travar(&n.pendentes).remove(&id) else {
                    return;
                };
                // O canal novo e registrado aqui, antes de acordar quem chamou: quadros do canal
                // (TAMANHO e SNAPSHOT) podem chegar logo atras da resposta.
                let mut canal = None;
                if p.attach {
                    if let Some(c) = r.result.as_ref().and_then(|v| v["canal"].as_u64()) {
                        let (tx, rx) = channel();
                        travar(&n.canais).insert(c as u32, tx);
                        canal = Some(rx);
                    }
                }
                let _ = p.resp.send(Entrega { resposta: r, canal });
            }
            Mensagem::Ignorar => {}
        }
        return;
    }
    let fim = q.tipo == quadro::CLOSE;
    let canal = q.canal;
    let tx = travar(&n.canais).get(&canal).cloned();
    if let Some(tx) = tx {
        let _ = tx.send(q);
    }
    if fim {
        // O receptor ainda le o CLOSE ja enfileirado e depois ve o canal encerrado.
        travar(&n.canais).remove(&canal);
    }
}

fn laco_leitura(n: Arc<Nucleo>, mut fluxo: UnixStream, eventos: Sender<Value>) {
    let mut dec = Decodificador::default();
    let mut buf = vec![0u8; 64 * 1024];
    'fora: loop {
        match fluxo.read(&mut buf) {
            Ok(0) => break,
            Ok(k) => {
                dec.empurrar(&buf[..k]);
                loop {
                    match dec.proximo() {
                        Ok(Some(q)) => despachar(&n, &eventos, q),
                        Ok(None) => break,
                        Err(_) => break 'fora,
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    n.encerrar();
}

#[derive(Debug, Clone, Default)]
pub struct OpcoesRun {
    /// Vazio abre o shell do usuario.
    pub comando: Vec<String>,
    pub cwd: Option<String>,
    pub rotulo: Option<String>,
    pub colunas: Option<u16>,
    pub linhas: Option<u16>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct InfoTerminal {
    pub id: String,
    pub rotulo: Option<String>,
    pub titulo: Option<String>,
    pub cwd: Option<String>,
    pub pid: u32,
    pub vivo: bool,
    pub codigo_saida: Option<i64>,
    pub colunas: u16,
    pub linhas: u16,
    pub processo: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Leitura {
    pub texto: String,
    pub colunas: u16,
    pub linhas: u16,
    pub saida_seq: u64,
}

pub struct Cliente {
    nucleo: Arc<Nucleo>,
    eventos: Mutex<Receiver<Value>>,
    pub hello: HelloResultado,
}

impl Cliente {
    /// Conecta com a configuracao padrao (le o ambiente) e sobe o `hrafnd` se preciso.
    pub fn conectar() -> Result<Cliente, ErroConexao> {
        Self::conectar_com(&Configuracao::default())
    }

    pub fn conectar_com(cfg: &Configuracao) -> Result<Cliente, ErroConexao> {
        let fluxo = abrir_socket(cfg)?;
        Self::de_fluxo(fluxo, cfg)
    }

    fn de_fluxo(fluxo: UnixStream, cfg: &Configuracao) -> Result<Cliente, ErroConexao> {
        let io = |e: std::io::Error| ErroConexao::Io(e.to_string());
        let leitura = fluxo.try_clone().map_err(io)?;
        let nucleo = Arc::new(Nucleo {
            escrita: Mutex::new(fluxo),
            prox_id: AtomicU64::new(1),
            pendentes: Mutex::new(HashMap::new()),
            canais: Mutex::new(HashMap::new()),
            fechada: AtomicBool::new(false),
        });
        let (tx, rx) = channel();
        let n = nucleo.clone();
        std::thread::Builder::new()
            .name("hrafn-leitor".into())
            .spawn(move || laco_leitura(n, leitura, tx))
            .map_err(io)?;
        let mut c = Cliente {
            nucleo,
            eventos: Mutex::new(rx),
            hello: HelloResultado {
                versao_proto: 0,
                maquina_id: String::new(),
                versao_daemon: String::new(),
                recursos: vec![],
            },
        };
        let params = serde_json::to_value(HelloParams {
            versao_proto: cfg.versao_proto,
            nome_cliente: cfg.nome_cliente.clone(),
            recursos: vec![],
        })
        .expect("hello serializa");
        let r = c.chamar("hello", params).map_err(ErroConexao::Rpc)?;
        c.hello = serde_json::from_value(r)
            .map_err(|e| ErroConexao::Io(format!("resposta do hello invalida: {e}")))?;
        Ok(c)
    }

    fn pedir(&self, metodo: &str, params: Value, attach: bool) -> Result<Entrega, ErroRpc> {
        let perdida = || ErroRpc {
            code: CONEXAO_PERDIDA,
            message: "conexao com o hrafnd perdida".into(),
            data: None,
        };
        let n = &self.nucleo;
        let id = n.prox_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        travar(&n.pendentes).insert(id, Pendente { resp: tx, attach });
        // A leitora marca `fechada` antes de limpar os pendentes: se ja caiu, nao espera.
        if n.fechada.load(Ordering::SeqCst) {
            travar(&n.pendentes).remove(&id);
            return Err(perdida());
        }
        let corpo =
            serde_json::to_vec(&Pedido::novo(id, metodo, params)).expect("pedido serializa");
        if n.escrever(0, DATA, &corpo).is_err() {
            travar(&n.pendentes).remove(&id);
            return Err(perdida());
        }
        rx.recv().map_err(|_| perdida())
    }

    /// Chamada JSON-RPC generica: devolve o `result` ou o erro do daemon.
    pub fn chamar(&self, metodo: &str, params: Value) -> Result<Value, ErroRpc> {
        let e = self.pedir(metodo, params, false)?;
        resultado(e.resposta)
    }

    pub fn run(&self, o: &OpcoesRun) -> Result<(String, u32), ErroRpc> {
        let mut p = json!({});
        if !o.comando.is_empty() {
            p["comando"] = json!(o.comando);
        }
        if let Some(v) = &o.cwd {
            p["cwd"] = json!(v);
        }
        if let Some(v) = &o.rotulo {
            p["rotulo"] = json!(v);
        }
        if let Some(v) = o.colunas {
            p["colunas"] = json!(v);
        }
        if let Some(v) = o.linhas {
            p["linhas"] = json!(v);
        }
        let r = self.chamar("terminal.run", p)?;
        let id = r["terminal"].as_str().unwrap_or_default().to_string();
        Ok((id, r["pid"].as_u64().unwrap_or(0) as u32))
    }

    pub fn ls(&self) -> Result<Vec<InfoTerminal>, ErroRpc> {
        let r = self.chamar("terminal.ls", json!({}))?;
        serde_json::from_value(r["terminais"].clone()).map_err(invalida)
    }

    /// `sinal`: `None` ou "TERM" ou "KILL".
    pub fn kill(&self, terminal: &str, sinal: Option<&str>) -> Result<(), ErroRpc> {
        let mut p = json!({ "terminal": terminal });
        if let Some(s) = sinal {
            p["sinal"] = json!(s);
        }
        self.chamar("terminal.kill", p).map(|_| ())
    }

    pub fn resize(&self, terminal: &str, colunas: u16, linhas: u16) -> Result<(), ErroRpc> {
        let p = json!({ "terminal": terminal, "colunas": colunas, "linhas": linhas });
        self.chamar("terminal.resize", p).map(|_| ())
    }

    /// Escreve `texto` no PTY exatamente como veio (nenhum Enter e acrescentado aqui).
    pub fn send(&self, terminal: &str, texto: &str) -> Result<(), ErroRpc> {
        self.chamar(
            "terminal.send",
            json!({ "terminal": terminal, "texto": texto }),
        )
        .map(|_| ())
    }

    pub fn read(&self, terminal: &str, historico: bool) -> Result<Leitura, ErroRpc> {
        let r = self.chamar(
            "terminal.read",
            json!({ "terminal": terminal, "historico": historico }),
        )?;
        serde_json::from_value(r).map_err(invalida)
    }

    /// `eventos.assinar`: devolve `{ epoca, seq, terminais }`; os eventos seguintes saem de `proximo_evento`.
    pub fn assinar_eventos(&self) -> Result<Value, ErroRpc> {
        self.chamar("eventos.assinar", json!({}))
    }

    /// Proximo evento (`params` da notificacao `evento`) em ate `prazo`. Notificacoes que chegam no
    /// meio de uma chamada ficam na fila.
    pub fn proximo_evento(&self, prazo: Duration) -> Option<Value> {
        travar(&self.eventos).recv_timeout(prazo).ok()
    }

    pub fn attach(&self, terminal: &str, colunas: u16, linhas: u16) -> Result<Anexo, ErroRpc> {
        let p = json!({ "terminal": terminal, "colunas": colunas, "linhas": linhas });
        let e = self.pedir("terminal.attach", p, true)?;
        let r = resultado(e.resposta)?;
        let canal = r["canal"].as_u64().ok_or_else(|| invalida("sem canal"))? as u32;
        let rx = e.canal.ok_or_else(|| invalida("canal nao registrado"))?;
        Ok(Anexo::novo(
            self.nucleo.clone(),
            rx,
            canal,
            r["lider"].as_bool().unwrap_or(false),
            r["colunas"].as_u64().unwrap_or(0) as u16,
            r["linhas"].as_u64().unwrap_or(0) as u16,
        ))
    }

    /// Verdadeiro depois que a conexao com o daemon caiu.
    pub fn perdida(&self) -> bool {
        self.nucleo.fechada.load(Ordering::SeqCst)
    }
}

fn invalida(e: impl std::fmt::Display) -> ErroRpc {
    ErroRpc {
        code: hrafn_proto::rpc::ERRO_INTERNO,
        message: format!("resposta inesperada do hrafnd: {e}"),
        data: None,
    }
}

fn resultado(r: Resposta) -> Result<Value, ErroRpc> {
    match (r.result, r.error) {
        (_, Some(e)) => Err(e),
        (Some(v), None) => Ok(v),
        (None, None) => Ok(Value::Null),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn classifica_resposta_evento_e_lixo() {
        let r = classificar(br#"{"jsonrpc":"2.0","id":3,"result":{"x":1}}"#);
        match r {
            Mensagem::Resposta(r) => assert_eq!(r.id, json!(3)),
            outro => panic!("{outro:?}"),
        }
        let e = classificar(
            br#"{"jsonrpc":"2.0","method":"evento","params":{"seq":5,"tipo":"terminal.saiu"}}"#,
        );
        assert_eq!(e, Mensagem::Evento(json!({"seq":5,"tipo":"terminal.saiu"})));
        assert_eq!(classificar(b"nao e json"), Mensagem::Ignorar);
        assert_eq!(
            classificar(br#"{"jsonrpc":"2.0","method":"outra","params":{}}"#),
            Mensagem::Ignorar
        );
        assert_eq!(classificar(br#"{"jsonrpc":"2.0"}"#), Mensagem::Ignorar);
    }

    #[test]
    fn resposta_de_erro_vira_erro_rpc() {
        let r = Resposta::erro(json!(1), -32003, "terminal_inexistente", None);
        let e = resultado(r).unwrap_err();
        assert_eq!(e.code, -32003);
        let ok = resultado(Resposta::ok(json!(1), json!({"a":1}))).unwrap();
        assert_eq!(ok["a"], 1);
    }

    #[test]
    fn despacho_entrega_resposta_e_registra_canal_do_attach() {
        let (a, _b) = UnixStream::pair().unwrap();
        let n = Nucleo {
            escrita: Mutex::new(a),
            prox_id: AtomicU64::new(1),
            pendentes: Mutex::new(HashMap::new()),
            canais: Mutex::new(HashMap::new()),
            fechada: AtomicBool::new(false),
        };
        let (tx_ev, _rx_ev) = channel();
        let (tx, rx) = channel();
        travar(&n.pendentes).insert(
            7,
            Pendente {
                resp: tx,
                attach: true,
            },
        );
        let corpo = br#"{"jsonrpc":"2.0","id":7,"result":{"canal":3,"lider":true}}"#;
        despachar(
            &n,
            &tx_ev,
            Quadro {
                canal: 0,
                tipo: DATA,
                corpo: corpo.to_vec(),
            },
        );
        let e = rx.try_recv().expect("resposta entregue");
        let canal = e
            .canal
            .expect("canal registrado antes de acordar o chamador");
        // Um quadro do canal 3 logo depois da resposta ja tem para onde ir.
        despachar(
            &n,
            &tx_ev,
            Quadro {
                canal: 3,
                tipo: DATA,
                corpo: b"oi".to_vec(),
            },
        );
        assert_eq!(canal.try_recv().unwrap().corpo, b"oi");
        // CLOSE entrega o quadro e solta o canal.
        despachar(
            &n,
            &tx_ev,
            Quadro {
                canal: 3,
                tipo: quadro::CLOSE,
                corpo: vec![],
            },
        );
        assert_eq!(canal.try_recv().unwrap().tipo, quadro::CLOSE);
        assert!(canal.try_recv().is_err());
        assert!(travar(&n.canais).is_empty());
    }
}

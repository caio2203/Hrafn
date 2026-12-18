//! Atendimento de uma conexao de cliente: quadros, JSON-RPC e os metodos da v0.

use crate::anexo::Saida;
use crate::base64;
use crate::eventos::{self, Barramento};
use crate::holder::Holder;
use crate::terminal::{info, travar, Anexo, Leitura, Msg, Terminal};
use hrafn_holder::proto::{Comando, PedidoSpawn};
use hrafn_proto::quadro::{self, Decodificador, Quadro, CLOSE, CREDIT, DATA, MAX_CONTROL, RESIZE};
use hrafn_proto::rpc::{self, Pedido, Resposta};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Se o cliente nao le a resposta por tanto tempo, a conexao e derrubada (so a dele).
const PRAZO_ESCRITA: Duration = Duration::from_secs(10);
const PRAZO_LEITURA_TELA: Duration = Duration::from_secs(5);

pub struct Contexto {
    pub holder: Arc<Holder>,
    pub bus: Arc<Barramento>,
    pub maquina_id: String,
}

fn erro(id: Value, code: i64, msg: &str) -> Resposta {
    Resposta::erro(id, code, msg, None)
}

/// Estado de uma conexao. A escrita e compartilhada com a thread de eventos, entao cada
/// quadro sai inteiro sob o lock.
struct Conexao {
    id: u64,
    escrita: Arc<Mutex<UnixStream>>,
    assinante: Option<Arc<eventos::Assinante>>,
    /// Criada no primeiro attach, junto com a thread que escreve os canais de terminal.
    saida: Option<Arc<Saida>>,
    /// Canais de terminal desta conexao (u32 a partir de 1, nunca reutilizados).
    canais: BTreeMap<u32, Arc<Terminal>>,
    prox_canal: u32,
}

static PROXIMA_CONEXAO: AtomicU64 = AtomicU64::new(1);

fn enviar(fluxo: &mut UnixStream, r: &Resposta) -> std::io::Result<()> {
    let corpo = serde_json::to_vec(r).expect("resposta sempre serializa");
    if corpo.len() > MAX_CONTROL || corpo.len() > quadro::MAX_PAYLOAD {
        return Err(std::io::Error::other("resposta grande demais"));
    }
    fluxo.write_all(&quadro::codificar(0, DATA, &corpo))
}

/// Atende a conexao ate ela fechar ou ela violar o protocolo.
pub fn atender(ctx: Arc<Contexto>, fluxo: UnixStream) {
    let Ok(escrita) = fluxo.try_clone() else {
        return;
    };
    let _ = escrita.set_write_timeout(Some(PRAZO_ESCRITA));
    let mut conn = Conexao {
        id: PROXIMA_CONEXAO.fetch_add(1, Ordering::Relaxed),
        escrita: Arc::new(Mutex::new(escrita)),
        assinante: None,
        saida: None,
        canais: BTreeMap::new(),
        prox_canal: 1,
    };
    laco_conexao(&ctx, fluxo, &mut conn);
    if let Some(a) = conn.assinante.take() {
        ctx.bus.remover(&a);
    }
    // Fechar a conexao desanexa tudo (e pode promover um novo lider em cada terminal).
    for (canal, t) in std::mem::take(&mut conn.canais) {
        desanexar(&ctx, &t, conn.id, canal, None);
    }
    if let Some(s) = conn.saida.take() {
        s.fechar();
    }
    // A thread de eventos pode ainda ter uma copia do socket: fecha de fato.
    let _ = travar(&conn.escrita).shutdown(std::net::Shutdown::Both);
}

fn laco_conexao(ctx: &Arc<Contexto>, mut fluxo: UnixStream, conn: &mut Conexao) {
    let mut dec = Decodificador::default();
    let mut buf = vec![0u8; 64 * 1024];
    let mut ola = false;
    loop {
        loop {
            match dec.proximo() {
                Ok(Some(q)) => {
                    if q.canal != 0 {
                        tratar_canal(ctx, conn, q);
                        continue;
                    }
                    // Canal 0 so usa DATA; o resto e ignorado (secao 2 do protocolo).
                    if q.tipo != DATA {
                        continue;
                    }
                    if let Some(r) = tratar(ctx, conn, &q.corpo, &mut ola) {
                        let mut s = travar(&conn.escrita);
                        if enviar(&mut s, &r).is_err() {
                            return;
                        }
                    }
                }
                Ok(None) => break,
                // Tamanho absurdo: nao da para resincronizar, fecha.
                Err(_) => return,
            }
        }
        match fluxo.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => dec.empurrar(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Quadro em canal de terminal. Canal que nao existe (corrida depois de um CLOSE) e tipo
/// desconhecido sao ignorados.
fn tratar_canal(ctx: &Arc<Contexto>, conn: &mut Conexao, q: Quadro) {
    let Some(t) = conn.canais.get(&q.canal).cloned() else {
        return;
    };
    match q.tipo {
        DATA => {
            if !q.corpo.is_empty() && travar(&t.estado).vivo {
                let _ = ctx.holder.enviar(t.id, &Comando::Input(q.corpo));
            }
        }
        CREDIT => {
            if let (Some(n), Some(s)) = (quadro::ler_credito(&q.corpo), &conn.saida) {
                s.creditar(q.canal, n);
            }
        }
        CLOSE => {
            conn.canais.remove(&q.canal);
            desanexar(ctx, &t, conn.id, q.canal, conn.saida.as_deref());
        }
        RESIZE => {
            if let Some((c, l)) = quadro::ler_dimensoes(&q.corpo) {
                // So o lider redimensiona; de observador e ignorado.
                let lider = {
                    let mut lista = travar(&t.anexos);
                    match lista
                        .iter_mut()
                        .find(|a| a.conexao == conn.id && a.canal == q.canal && a.lider)
                    {
                        Some(a) => {
                            a.colunas = c;
                            a.linhas = l;
                            true
                        }
                        None => false,
                    }
                };
                if lider {
                    aplicar_tamanho(ctx, &t, c, l);
                }
            }
        }
        _ => {}
    }
}

/// Tira o canal da lista do terminal. Se era o lider, o anexo mais antigo assume e o PTY passa
/// a ter o tamanho dele.
fn desanexar(ctx: &Contexto, t: &Terminal, conexao: u64, canal: u32, saida: Option<&Saida>) {
    if let Some(s) = saida {
        s.remover(canal);
    }
    let promovido = {
        let mut lista = travar(&t.anexos);
        let Some(pos) = lista
            .iter()
            .position(|a| a.conexao == conexao && a.canal == canal)
        else {
            return;
        };
        let era_lider = lista.remove(pos).lider;
        match lista.first_mut() {
            Some(novo) if era_lider => {
                novo.lider = true;
                Some((novo.colunas, novo.linhas))
            }
            _ => None,
        }
    };
    if let Some((c, l)) = promovido {
        aplicar_tamanho(ctx, t, c, l);
    }
}

/// Tamanho no PTY e no estado, so se mudou.
fn aplicar_pty(ctx: &Contexto, t: &Terminal, c: u16, l: u16) -> Result<(), String> {
    if !travar(&t.estado).vivo {
        return Ok(());
    }
    if {
        let e = travar(&t.estado);
        (e.colunas, e.linhas) == (c, l)
    } {
        return Ok(());
    }
    ctx.holder.enviar(
        t.id,
        &Comando::Resize {
            colunas: c,
            linhas: l,
        },
    )?;
    let mut e = travar(&t.estado);
    e.colunas = c;
    e.linhas = l;
    Ok(())
}

/// PTY, emulador e `TAMANHO` para todos os anexados.
fn aplicar_tamanho(ctx: &Contexto, t: &Terminal, c: u16, l: u16) {
    let _ = aplicar_pty(ctx, t, c, l);
    let _ = t.emu.send(Msg::Redimensionar(c, l));
}

fn tratar(
    ctx: &Arc<Contexto>,
    conn: &mut Conexao,
    corpo: &[u8],
    ola: &mut bool,
) -> Option<Resposta> {
    let valor: Value = match serde_json::from_slice(corpo) {
        Ok(v) => v,
        Err(_) => return Some(erro(Value::Null, rpc::PARSE, "json invalido")),
    };
    if !valor.is_object() {
        // Inclui lotes, que a v0 nao aceita.
        return Some(erro(
            Value::Null,
            rpc::REQUISICAO_INVALIDA,
            "esperava um objeto",
        ));
    }
    let id_bruto = valor.get("id").cloned();
    let pedido: Pedido = match serde_json::from_value::<Pedido>(valor) {
        Ok(p) if p.jsonrpc == "2.0" => p,
        _ => {
            return Some(erro(
                id_bruto.unwrap_or(Value::Null),
                rpc::REQUISICAO_INVALIDA,
                "requisicao invalida",
            ))
        }
    };
    // Notificacao (sem id): nenhum metodo da v0 a usa; nao ha resposta.
    let id = pedido.id.clone()?;
    if pedido.method == "hello" {
        let r = rpc::responder_hello(
            id,
            &pedido.params,
            &ctx.maquina_id,
            env!("CARGO_PKG_VERSION"),
        );
        if r.error.is_none() {
            *ola = true;
        }
        return Some(r);
    }
    if !*ola {
        return Some(erro(id, rpc::HELLO_NECESSARIO, "hello_necessario"));
    }
    if pedido.method == "eventos.assinar" {
        return assinar(ctx, conn, id, &pedido.params);
    }
    if pedido.method == "terminal.attach" {
        return anexar(ctx, conn, id, &pedido.params);
    }
    let r = match pedido.method.as_str() {
        "terminal.detach" => detach(ctx, conn, &pedido.params),
        "terminal.run" => run(ctx, &pedido.params),
        "terminal.ls" => Ok(ls(ctx)),
        "terminal.kill" => kill(ctx, &pedido.params),
        "terminal.resize" => resize(ctx, conn.id, &pedido.params),
        "terminal.send" => send(ctx, &pedido.params),
        "terminal.read" => ler(ctx, &pedido.params),
        _ => Err((rpc::METODO_INEXISTENTE, "metodo inexistente".to_string())),
    };
    Some(match r {
        Ok(v) => Resposta::ok(id, v),
        Err((c, m)) => erro(id, c, &m),
    })
}

type Res = Result<Value, (i64, String)>;

fn parametros<T: serde::de::DeserializeOwned>(p: &Value) -> Result<T, (i64, String)> {
    // `null` (sem params) e tratado como objeto vazio: campos obrigatorios ausentes dao -32602.
    let p = if p.is_null() { json!({}) } else { p.clone() };
    serde_json::from_value(p).map_err(|e| (rpc::PARAMS_INVALIDOS, e.to_string()))
}

fn dimensao_valida(n: u16) -> bool {
    (1..=1000).contains(&n)
}

fn achar(ctx: &Contexto, nome: &str) -> Result<Arc<Terminal>, (i64, String)> {
    ctx.holder
        .registro
        .por_nome(nome)
        .ok_or((rpc::TERMINAL_INEXISTENTE, "terminal_inexistente".into()))
}

fn vivo(t: &Terminal) -> Result<(), (i64, String)> {
    if travar(&t.estado).vivo {
        Ok(())
    } else {
        Err((rpc::TERMINAL_ENCERRADO, "terminal_encerrado".into()))
    }
}

/// `eventos.assinar`. Devolve `None` porque a resposta ja foi escrita aqui: o lock da escrita
/// fica preso do registro do assinante ate a resposta sair, e a thread de eventos so escreve
/// depois dela.
fn assinar(ctx: &Arc<Contexto>, conn: &mut Conexao, id: Value, p: &Value) -> Option<Resposta> {
    #[derive(serde::Deserialize)]
    struct P {
        // ponytail: `desde` e aceito e ignorado; o historico fica para a Fase 5 (decisao 8).
        #[allow(dead_code)]
        desde: Option<u64>,
        tipos: Option<Vec<String>>,
    }
    let p: P = match parametros(p) {
        Ok(p) => p,
        Err((c, m)) => return Some(erro(id, c, &m)),
    };
    if conn.assinante.is_some() {
        return Some(erro(
            id,
            rpc::PARAMS_INVALIDOS,
            "esta conexao ja assinou os eventos",
        ));
    }
    let mut s = travar(&conn.escrita);
    let (a, epoca, seq, terminais) = ctx.bus.assinar(p.tipos);
    let r = Resposta::ok(
        id,
        json!({ "epoca": epoca, "seq": seq, "terminais": terminais }),
    );
    if enviar(&mut s, &r).is_err() {
        drop(s);
        ctx.bus.remover(&a);
        return None;
    }
    conn.assinante = Some(a.clone());
    let (bus, esc) = (ctx.bus.clone(), conn.escrita.clone());
    if thread::Builder::new()
        .name("eventos".into())
        .spawn(move || eventos::servir(bus, a, esc, seq))
        .is_err()
    {
        eprintln!("hrafnd: nao foi possivel criar a thread de eventos");
    }
    None
}

fn run(ctx: &Contexto, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        comando: Option<Vec<String>>,
        cwd: Option<String>,
        env: Option<BTreeMap<String, String>>,
        colunas: Option<u16>,
        linhas: Option<u16>,
        rotulo: Option<String>,
    }
    let p: P = parametros(p)?;
    let (colunas, linhas) = (p.colunas.unwrap_or(80), p.linhas.unwrap_or(24));
    if !dimensao_valida(colunas) || !dimensao_valida(linhas) {
        return Err((
            rpc::PARAMS_INVALIDOS,
            "colunas e linhas devem ficar em 1..=1000".into(),
        ));
    }
    let pedido = PedidoSpawn {
        comando: p.comando.filter(|c| !c.is_empty()),
        cwd: p.cwd,
        env: p.env,
        colunas,
        linhas,
    };
    match ctx.holder.spawn(pedido, p.rotulo) {
        Ok((id, pid)) => Ok(json!({ "terminal": format!("t{id}"), "pid": pid })),
        Err(m) => Err((rpc::SEM_RECURSO, m)),
    }
}

fn ls(ctx: &Contexto) -> Value {
    let v: Vec<Value> = ctx
        .holder
        .registro
        .todos()
        .iter()
        .map(|t| info(t))
        .collect();
    json!({ "terminais": v })
}

fn kill(ctx: &Contexto, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        terminal: String,
        sinal: Option<String>,
    }
    let p: P = parametros(p)?;
    let sinal = match p.sinal.as_deref() {
        None | Some("TERM") => 15,
        Some("KILL") => 9,
        Some(_) => return Err((rpc::PARAMS_INVALIDOS, "sinal deve ser TERM ou KILL".into())),
    };
    let t = achar(ctx, &p.terminal)?;
    vivo(&t)?;
    ctx.holder
        .enviar(t.id, &Comando::Kill { sinal })
        .map_err(|m| (rpc::ERRO_INTERNO, m))?;
    Ok(json!({}))
}

fn resize(ctx: &Contexto, conexao: u64, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        terminal: String,
        colunas: u16,
        linhas: u16,
    }
    let p: P = parametros(p)?;
    if !dimensao_valida(p.colunas) || !dimensao_valida(p.linhas) {
        return Err((
            rpc::PARAMS_INVALIDOS,
            "colunas e linhas devem ficar em 1..=1000".into(),
        ));
    }
    let t = achar(ctx, &p.terminal)?;
    vivo(&t)?;
    {
        // Com anexados, so o lider (por qualquer um dos canais dele) redimensiona. A conferencia
        // e a atualizacao do tamanho do lider ficam sob o mesmo lock.
        let mut lista = travar(&t.anexos);
        if !lista.is_empty() {
            match lista.iter_mut().find(|a| a.lider && a.conexao == conexao) {
                Some(a) => {
                    a.colunas = p.colunas;
                    a.linhas = p.linhas;
                }
                None => return Err((rpc::NAO_E_LIDER, "nao_e_lider".into())),
            }
        }
    }
    aplicar_pty(ctx, &t, p.colunas, p.linhas).map_err(|m| (rpc::ERRO_INTERNO, m))?;
    let _ = t.emu.send(Msg::Redimensionar(p.colunas, p.linhas));
    Ok(json!({}))
}

fn send(ctx: &Contexto, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        terminal: String,
        texto: Option<String>,
        bytes: Option<String>,
    }
    let p: P = parametros(p)?;
    let dados = match (p.texto, p.bytes) {
        (Some(t), None) => t.into_bytes(),
        (None, Some(b)) => base64::decodificar(&b).ok_or((
            rpc::PARAMS_INVALIDOS,
            "bytes nao e base64 valido".to_string(),
        ))?,
        _ => {
            return Err((
                rpc::PARAMS_INVALIDOS,
                "informe exatamente um entre texto e bytes".into(),
            ))
        }
    };
    let t = achar(ctx, &p.terminal)?;
    vivo(&t)?;
    ctx.holder
        .enviar(t.id, &Comando::Input(dados))
        .map_err(|m| (rpc::ERRO_INTERNO, m))?;
    Ok(json!({}))
}

fn ler(ctx: &Contexto, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        terminal: String,
        // ponytail: `historico` e aceito e ignorado; o texto de rolagem entra quando houver
        // quem o peca (a grade headless de hoje so expoe a tela visivel).
        #[allow(dead_code)]
        historico: Option<bool>,
    }
    let p: P = parametros(p)?;
    let t = achar(ctx, &p.terminal)?;
    let (tx, rx) = channel();
    t.emu
        .send(Msg::Ler(tx))
        .map_err(|_| (rpc::ERRO_INTERNO, "emulador parado".to_string()))?;
    let l: Leitura = rx
        .recv_timeout(PRAZO_LEITURA_TELA)
        .ok()
        .flatten()
        .ok_or((rpc::ERRO_INTERNO, "nao foi possivel ler a tela".to_string()))?;
    Ok(json!({
        "texto": l.texto,
        "colunas": l.colunas,
        "linhas": l.linhas,
        "cursor": { "coluna": l.cursor.0, "linha": l.cursor.1 },
        "saida_seq": l.saida_seq,
    }))
}

/// `terminal.attach`. Escreve a resposta aqui e so depois libera o canal para a thread de
/// escrita, entao a resposta sai antes de qualquer quadro do canal. Devolve `None` quando a
/// resposta foi escrita.
fn anexar(ctx: &Arc<Contexto>, conn: &mut Conexao, id: Value, p: &Value) -> Option<Resposta> {
    #[derive(serde::Deserialize)]
    struct P {
        terminal: String,
        // ponytail: `desde` e aceito e ignorado; a continuacao desde um byte fica para a Fase 5.
        #[allow(dead_code)]
        desde: Option<u64>,
        colunas: u16,
        linhas: u16,
    }
    let preparar = |conn: &mut Conexao| -> Result<(u32, Anexo, Arc<Saida>), (i64, String)> {
        let p: P = parametros(p)?;
        if !dimensao_valida(p.colunas) || !dimensao_valida(p.linhas) {
            return Err((
                rpc::PARAMS_INVALIDOS,
                "colunas e linhas devem ficar em 1..=1000".into(),
            ));
        }
        let t = achar(ctx, &p.terminal)?;
        let saida = match &conn.saida {
            Some(s) => s.clone(),
            None => {
                let s = Saida::nova(conn.escrita.clone()).map_err(|m| (rpc::ERRO_INTERNO, m))?;
                conn.saida = Some(s.clone());
                s
            }
        };
        let canal = conn.prox_canal;
        conn.prox_canal += 1;
        let (tx, rx) = channel();
        t.emu
            .send(Msg::Anexar {
                conexao: conn.id,
                canal,
                saida: saida.clone(),
                colunas: p.colunas,
                linhas: p.linhas,
                resp: tx,
            })
            .map_err(|_| (rpc::ERRO_INTERNO, "emulador parado".to_string()))?;
        let a = rx
            .recv_timeout(PRAZO_LEITURA_TELA)
            .map_err(|_| {
                (
                    rpc::ERRO_INTERNO,
                    "nao foi possivel gerar o snapshot".to_string(),
                )
            })?
            .map_err(|m| (rpc::ERRO_INTERNO, m))?;
        conn.canais.insert(canal, t.clone());
        if a.lider {
            // O emulador ja tem o tamanho do lider (snapshot feito nele); falta o PTY.
            let _ = aplicar_pty(ctx, &t, a.colunas, a.linhas);
        }
        Ok((canal, a, saida))
    };
    let (canal, a, saida) = match preparar(conn) {
        Ok(x) => x,
        Err((c, m)) => return Some(erro(id, c, &m)),
    };
    let r = Resposta::ok(
        id,
        json!({
            "canal": canal,
            "lider": a.lider,
            "colunas": a.colunas,
            "linhas": a.linhas,
            "modo": "snapshot",
        }),
    );
    let escrito = enviar(&mut travar(&conn.escrita), &r).is_ok();
    if escrito {
        saida.liberar(canal);
    }
    None
}

fn detach(ctx: &Contexto, conn: &mut Conexao, p: &Value) -> Res {
    #[derive(serde::Deserialize)]
    struct P {
        canal: u32,
    }
    let p: P = parametros(p)?;
    let t = conn
        .canais
        .remove(&p.canal)
        .ok_or((rpc::CANAL_INEXISTENTE, "canal_inexistente".to_string()))?;
    desanexar(ctx, &t, conn.id, p.canal, conn.saida.as_deref());
    Ok(json!({}))
}

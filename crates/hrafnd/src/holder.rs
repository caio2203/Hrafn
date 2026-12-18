//! Ligacao do daemon com o holder: achar o executavel, subir ou adotar, e a thread que
//! distribui a saida dos terminais.

use crate::eventos::Barramento;
use crate::terminal::{self, info, travar, Msg, Registro};
use hrafn_holder::proto::{
    self, Comando, Decodificador, Evento, InfoTerminal, PedidoSpawn, VERSAO,
};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// De quanto em quanto tempo o daemon pergunta ao holder qual o processo em primeiro plano.
const INTERVALO_PROCESSO: Duration = Duration::from_secs(1);

const PRAZO_HANDSHAKE: Duration = Duration::from_secs(10);
const PRAZO_SPAWN: Duration = Duration::from_secs(15);

/// Dados que o daemon guarda de um `terminal.run` ate o holder responder com o id.
struct Pendente {
    colunas: u16,
    linhas: u16,
    rotulo: Option<String>,
    cwd: Option<String>,
    resp: Sender<Result<(u32, u32), String>>,
}

/// Quanto do inicio de uma cauda cortada o daemon aceita descartar procurando um ponto seguro.
const LIMITE_CORTE: usize = 256 * 1024;

/// Estado de um terminal adotado cuja cauda nao comeca no byte 0 da saida: o corte de 1 MiB pode
/// ter caido no meio de um escape (OSC, CSI) ou de um caractere UTF-8, e o emulador novo, que
/// comeca no estado "chao", imprimiria o resto como texto. Descarta-se o inicio ate um ponto
/// seguro: depois de um LF, no proximo ESC (que sempre abre uma sequencia nova) ou depois de um
/// ST (`ESC \`).
#[derive(Debug, Default)]
pub struct Corte {
    descartados: usize,
    /// O ultimo byte descartado foi um ESC e ainda nao se sabe se abre sequencia ou fecha string.
    esc_pendente: bool,
}

/// O que fazer com um pedaco de saida de terminal com cauda cortada.
#[derive(Debug, PartialEq, Eq)]
pub struct Aparo {
    /// Bytes do inicio do pedaco a descartar.
    pub pular: usize,
    /// Um ESC descartado no pedaco anterior precisa voltar na frente do que sobrar.
    pub devolver_esc: bool,
    /// O ponto seguro foi achado: nao ha mais o que aparar neste terminal.
    pub pronto: bool,
}

impl Corte {
    pub fn aparar(&mut self, dados: &[u8]) -> Aparo {
        let mut i = 0;
        if self.esc_pendente {
            self.esc_pendente = false;
            return match dados.first() {
                Some(b'\\') => self.achou(1, false),
                Some(_) => self.achou(0, true),
                None => {
                    self.esc_pendente = true;
                    self.pular_tudo(dados)
                }
            };
        }
        while i < dados.len() {
            match dados[i] {
                b'\n' => return self.achou(i + 1, false),
                0x1b if i + 1 < dados.len() => {
                    return if dados[i + 1] == b'\\' {
                        self.achou(i + 2, false)
                    } else {
                        self.achou(i, false)
                    }
                }
                0x1b => {
                    self.esc_pendente = true;
                    return self.pular_tudo(dados);
                }
                _ => i += 1,
            }
        }
        self.pular_tudo(dados)
    }

    fn achou(&mut self, pular: usize, devolver_esc: bool) -> Aparo {
        Aparo {
            pular,
            devolver_esc,
            pronto: true,
        }
    }

    /// Nao achou ponto seguro neste pedaco: descarta tudo, ate o limite. Passado o limite desiste
    /// de procurar e so garante que o resto nao comece no meio de um caractere UTF-8.
    fn pular_tudo(&mut self, dados: &[u8]) -> Aparo {
        self.descartados += dados.len();
        if self.descartados <= LIMITE_CORTE {
            return Aparo {
                pular: dados.len(),
                devolver_esc: false,
                pronto: false,
            };
        }
        self.esc_pendente = false;
        let continuacao = dados.iter().take_while(|b| **b & 0xC0 == 0x80).count();
        Aparo {
            pular: 0,
            devolver_esc: false,
            pronto: true,
        }
        .com_pular(continuacao)
    }
}

impl Aparo {
    fn com_pular(mut self, n: usize) -> Self {
        self.pular = n;
        self
    }
}

pub struct Holder {
    /// Terminais adotados com cauda cortada, ate o ponto seguro ser achado.
    cortes: Mutex<HashMap<u32, Corte>>,
    escrita: Mutex<UnixStream>,
    /// Serializa `terminal.run`: so um SPAWN em voo por vez, porque o SPAWNED nao carrega
    /// o pedido de volta.
    spawn_lock: Mutex<()>,
    pendente: Mutex<Option<Pendente>>,
    pub registro: Arc<Registro>,
    pub bus: Arc<Barramento>,
}

/// Onde esta o executavel do holder: `HRAFN_HOLDER`, senao ao lado do `hrafnd`.
pub fn achar_executavel() -> Result<PathBuf, String> {
    if let Some(v) = std::env::var_os("HRAFN_HOLDER").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(v));
    }
    let atual = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let ao_lado = atual
        .parent()
        .map(|d| d.join("hrafn-holder"))
        .ok_or("o executavel do hrafnd nao tem diretorio pai")?;
    if ao_lado.exists() {
        Ok(ao_lado)
    } else {
        Err(format!(
            "nao encontrei o hrafn-holder em {} (defina HRAFN_HOLDER)",
            ao_lado.display()
        ))
    }
}

fn ler_quadro_prazo(
    fluxo: &mut UnixStream,
    dec: &mut Decodificador,
) -> Result<proto::Quadro, String> {
    match hrafn_holder::servidor::ler_quadro(fluxo, dec) {
        Ok(Some(q)) => Ok(q),
        Ok(None) => Err("o holder fechou a conexao".into()),
        Err(e) => Err(format!("erro lendo do holder: {e}")),
    }
}

/// Conecta ao holder (subindo-o se preciso), faz o HELLO e adota os terminais existentes.
pub fn conectar(
    dir: &Path,
    registro: Arc<Registro>,
    bus: Arc<Barramento>,
) -> Result<Arc<Holder>, String> {
    let sock = hrafn_proto::caminhos::socket_holder(dir);
    let mut fluxo = match UnixStream::connect(&sock) {
        Ok(f) => f,
        Err(_) => {
            let exe = achar_executavel()?;
            hrafn_holder::destacar::spawn_detached(&exe, &sock)
                .map_err(|e| format!("nao foi possivel subir o holder {}: {e}", exe.display()))?;
            UnixStream::connect(&sock)
                .map_err(|e| format!("holder subiu mas nao aceita conexao: {e}"))?
        }
    };
    fluxo
        .set_read_timeout(Some(PRAZO_HANDSHAKE))
        .map_err(|e| e.to_string())?;
    let mut dec = Decodificador::default();
    fluxo
        .write_all(&Comando::Hello { versao: VERSAO }.codificar(0))
        .map_err(|e| format!("erro falando com o holder: {e}"))?;
    let q = ler_quadro_prazo(&mut fluxo, &mut dec)?;
    match Evento::de_quadro(&q) {
        Ok(Evento::Welcome { versao, .. }) if versao == VERSAO => {}
        Ok(Evento::Welcome { versao, .. }) => {
            return Err(format!(
                "versao do holder ({versao}) diferente da do daemon ({VERSAO}); o holder segue vivo, nada foi encerrado"
            ))
        }
        Ok(Evento::Erro { mensagem }) => {
            return Err(format!("o holder recusou o HELLO: {mensagem}"))
        }
        other => return Err(format!("resposta inesperada ao HELLO: {other:?}")),
    }

    fluxo
        .write_all(&Comando::List.codificar(0))
        .map_err(|e| format!("erro falando com o holder: {e}"))?;
    let lista: Vec<InfoTerminal> = loop {
        let q = ler_quadro_prazo(&mut fluxo, &mut dec)?;
        match Evento::de_quadro(&q) {
            Ok(Evento::Lista(l)) => break l,
            Ok(Evento::Erro { mensagem }) => {
                return Err(format!("o holder recusou LIST: {mensagem}"))
            }
            _ => {}
        }
    };

    // Adocao: um emulador novo por terminal, alimentado com a cauda a partir do inicio.
    // O ATTACH vem depois de todos registrados, e antes da thread leitora existir; a saida
    // fica no socket ate ela ler.
    for info in &lista {
        let t = terminal::criar(
            terminal::Novo {
                id: info.terminal,
                pid: info.pid,
                colunas: info.colunas,
                linhas: info.linhas,
                vivo: info.vivo,
                rotulo: None,
                cwd: None,
            },
            &bus,
        )?;
        registro.inserir(t);
    }
    for info in &lista {
        fluxo
            .write_all(
                &Comando::Attach {
                    offset: info.inicio,
                }
                .codificar(info.terminal),
            )
            .map_err(|e| format!("erro falando com o holder: {e}"))?;
    }
    fluxo.set_read_timeout(None).map_err(|e| e.to_string())?;

    let cortes = lista
        .iter()
        .filter(|i| i.inicio > 0)
        .map(|i| (i.terminal, Corte::default()))
        .collect();
    let holder = Arc::new(Holder {
        cortes: Mutex::new(cortes),
        escrita: Mutex::new(fluxo.try_clone().map_err(|e| e.to_string())?),
        spawn_lock: Mutex::new(()),
        pendente: Mutex::new(None),
        registro,
        bus,
    });
    let h = holder.clone();
    thread::Builder::new()
        .name("holder-leitor".into())
        .spawn(move || h.laco_leitura(fluxo, dec))
        .map_err(|e| e.to_string())?;
    let h = holder.clone();
    thread::Builder::new()
        .name("holder-processo".into())
        .spawn(move || h.laco_processo())
        .map_err(|e| e.to_string())?;
    Ok(holder)
}

impl Holder {
    /// Escreve um comando no holder. O lock existe so para serializar as escritas.
    pub fn enviar(&self, id: u32, cmd: &Comando) -> Result<(), String> {
        travar(&self.escrita)
            .write_all(&cmd.codificar(id))
            .map_err(|e| format!("erro falando com o holder: {e}"))
    }

    /// Pede um terminal novo e espera o holder responder. Devolve `(id, pid)`.
    pub fn spawn(&self, p: PedidoSpawn, rotulo: Option<String>) -> Result<(u32, u32), String> {
        let _um_por_vez = travar(&self.spawn_lock);
        let (tx, rx) = channel();
        *travar(&self.pendente) = Some(Pendente {
            colunas: p.colunas,
            linhas: p.linhas,
            rotulo,
            cwd: p.cwd.clone(),
            resp: tx,
        });
        if let Err(e) = self.enviar(0, &Comando::Spawn(p)) {
            *travar(&self.pendente) = None;
            return Err(e);
        }
        let r = rx.recv_timeout(PRAZO_SPAWN);
        *travar(&self.pendente) = None;
        r.map_err(|_| "o holder nao respondeu ao SPAWN".to_string())?
    }

    /// Tira o inicio da cauda de um terminal adotado ate um ponto seguro (ver [`Corte`]).
    /// `None` quando o pedaco todo foi descartado.
    fn aparar(&self, id: u32, offset: u64, dados: Vec<u8>) -> Option<(u64, Vec<u8>)> {
        let mut cortes = travar(&self.cortes);
        let Some(corte) = cortes.get_mut(&id) else {
            return Some((offset, dados));
        };
        let a = corte.aparar(&dados);
        if a.pronto {
            cortes.remove(&id);
        }
        if a.pular >= dados.len() && !a.devolver_esc {
            return None;
        }
        if a.devolver_esc {
            let mut novo = Vec::with_capacity(dados.len() + 1);
            novo.push(0x1b);
            novo.extend_from_slice(&dados[a.pular..]);
            return Some((offset - 1, novo));
        }
        Some((offset + a.pular as u64, dados[a.pular..].to_vec()))
    }

    /// Thread leitora: distribui OUTPUT e EXIT. Se a conexao cai, o daemon encerra.
    fn laco_leitura(&self, mut fluxo: UnixStream, mut dec: Decodificador) {
        let mut buf = vec![0u8; 64 * 1024];
        let motivo = 'fora: loop {
            loop {
                match dec.proximo() {
                    Ok(Some(q)) => self.tratar(q),
                    Ok(None) => break,
                    Err(e) => break 'fora format!("quadro invalido do holder: {e}"),
                }
            }
            match fluxo.read(&mut buf) {
                Ok(0) => break "o holder fechou a conexao".to_string(),
                Ok(n) => dec.empurrar(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break format!("erro lendo do holder: {e}"),
            }
        };
        // A reconexao automatica fica para depois: registra e encerra.
        eprintln!("hrafnd: conexao com o holder perdida: {motivo}");
        crate::encerrar_com_erro();
    }

    /// Thread que, a cada segundo, pede ao holder o grupo em primeiro plano de cada terminal
    /// vivo. A resposta (`FOREGROUND_IS`) cai em `tratar`.
    fn laco_processo(&self) {
        loop {
            thread::sleep(INTERVALO_PROCESSO);
            for t in self.registro.todos() {
                if travar(&t.estado).vivo {
                    let _ = self.enviar(t.id, &Comando::Foreground);
                }
            }
        }
    }

    fn tratar(&self, q: proto::Quadro) {
        let id = q.terminal;
        let ev = match Evento::de_quadro(&q) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("hrafnd: evento invalido do holder (tipo {}): {e}", q.tipo);
                return;
            }
        };
        match ev {
            Evento::Output { offset, dados } => {
                if let Some(t) = self.registro.obter(id) {
                    travar(&t.estado).recebido = offset + dados.len() as u64;
                    if let Some((offset, dados)) = self.aparar(id, offset, dados) {
                        let _ = t.emu.send(Msg::Bytes(offset, dados));
                    }
                }
            }
            Evento::Exit { codigo, sinal } => {
                if let Some(t) = self.registro.obter(id) {
                    self.bus.mudar(|| {
                        let mut e = travar(&t.estado);
                        // Terminal adotado ja morto: o EXIT repetido so completa o codigo,
                        // sem evento (ninguem estava assinando quando ele saiu).
                        let estava_vivo = e.vivo;
                        e.vivo = false;
                        e.codigo = codigo;
                        e.sinal = sinal.clone();
                        if !estava_vivo {
                            return None;
                        }
                        let mut d = json!({ "terminal": t.nome() });
                        if let Some(c) = codigo {
                            d["codigo"] = json!(c);
                        }
                        if let Some(x) = sinal {
                            d["sinal"] = json!(x);
                        }
                        Some(("terminal.saiu", d))
                    });
                    // Depois de todo o OUTPUT (mesmo canal, mesma ordem): os anexados levam
                    // o CLOSE depois do ultimo DATA.
                    let _ = t.emu.send(Msg::Saiu);
                }
            }
            Evento::Spawned { pid } => {
                let Some(p) = travar(&self.pendente).take() else {
                    eprintln!("hrafnd: SPAWNED sem pedido pendente (terminal {id})");
                    return;
                };
                // Registra antes do ATTACH: o holder so manda saida depois dele.
                let r = terminal::criar(
                    terminal::Novo {
                        id,
                        pid,
                        colunas: p.colunas,
                        linhas: p.linhas,
                        vivo: true,
                        rotulo: p.rotulo,
                        cwd: p.cwd,
                    },
                    &self.bus,
                )
                .and_then(|t| {
                    // Inserir e publicar sob o lock do barramento: quem assina agora ve
                    // o terminal no estado ou recebe o evento, nunca os dois.
                    self.bus.mudar(|| {
                        self.registro.inserir(t.clone());
                        Some(("terminal.criado", info(&t)))
                    });
                    self.enviar(id, &Comando::Attach { offset: 0 })
                })
                .map(|_| (id, pid));
                let _ = p.resp.send(r);
            }
            Evento::Erro { mensagem } if id == 0 => {
                if let Some(p) = travar(&self.pendente).take() {
                    let _ = p.resp.send(Err(mensagem));
                } else {
                    eprintln!("hrafnd: erro do holder: {mensagem}");
                }
            }
            Evento::Erro { mensagem } => {
                eprintln!("hrafnd: erro do holder no terminal {id}: {mensagem}");
            }
            // Ignorados depois do handshake.
            Evento::ForegroundIs { pgid } => {
                let Some(nome) = pgid.and_then(nome_do_grupo) else {
                    return;
                };
                if let Some(t) = self.registro.obter(id) {
                    terminal::publicar_campo(
                        &self.bus,
                        &t,
                        "terminal.processo",
                        "processo",
                        nome,
                        |e| &mut e.processo,
                    );
                }
            }
            Evento::Welcome { .. } | Evento::Lista(_) => {}
        }
    }
}

/// Nome do processo lider do grupo em primeiro plano.
#[cfg(target_os = "linux")]
fn nome_do_grupo(pgid: i32) -> Option<String> {
    let n = std::fs::read_to_string(format!("/proc/{pgid}/comm")).ok()?;
    let n = n.trim_end_matches('\n');
    (!n.is_empty()).then(|| n.to_string())
}

/// ponytail: fora do Linux nao ha /proc; rodar `ps -o comm= -p <pgid>` a cada segundo por
/// terminal custa um fork cada vez. O campo `processo` fica ausente ate alguem precisar.
#[cfg(not(target_os = "linux"))]
fn nome_do_grupo(_pgid: i32) -> Option<String> {
    None
}

#[cfg(test)]
mod testes {
    use super::*;

    fn aparar(dados: &[u8]) -> Aparo {
        Corte::default().aparar(dados)
    }

    #[test]
    fn para_depois_do_lf() {
        let a = aparar(b"parte de uma linha\nlinha inteira");
        assert_eq!((a.pular, a.pronto), (19, true));
    }

    #[test]
    fn para_no_proximo_esc() {
        let a = aparar(b"5;resto\x1b[31mvermelho");
        assert_eq!((a.pular, a.pronto), (7, true));
    }

    #[test]
    fn esc_barra_e_st_e_pula_junto() {
        // Cortou dentro de um OSC: o ESC achado e o ST, nao uma sequencia nova.
        let a = aparar(b"titulo\x1b\\texto");
        assert_eq!((a.pular, a.pronto), (8, true));
    }

    #[test]
    fn sem_ponto_seguro_descarta_tudo_e_continua_no_proximo() {
        let mut c = Corte::default();
        let a = c.aparar(b"so parametros;1;2;3");
        assert_eq!((a.pular, a.pronto), (19, false));
        let a = c.aparar(b"m\nproxima");
        assert_eq!((a.pular, a.pronto), (2, true));
    }

    #[test]
    fn esc_no_fim_do_pedaco_decide_no_seguinte() {
        let mut c = Corte::default();
        assert!(!c.aparar(b"xx\x1b").pronto);
        let a = c.aparar(b"\\depois");
        assert_eq!((a.pular, a.devolver_esc, a.pronto), (1, false, true));

        let mut c = Corte::default();
        assert!(!c.aparar(b"xx\x1b").pronto);
        let a = c.aparar(b"[1mnegrito");
        assert_eq!((a.pular, a.devolver_esc, a.pronto), (0, true, true));
    }

    #[test]
    fn passado_o_limite_so_evita_meio_de_caractere() {
        let mut c = Corte::default();
        let grande = vec![b'a'; LIMITE_CORTE];
        assert!(!c.aparar(&grande).pronto);
        let a = c.aparar(&[0xA5, 0x80, b'a', b'b']);
        assert_eq!((a.pular, a.pronto), (2, true));
    }
}

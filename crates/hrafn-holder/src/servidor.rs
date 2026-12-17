// Origem: a ideia (holder que segura os PTYs, cauda de saida com offset absoluto, um daemon por
// vez) vem de crates/herdr-core/src/holder.rs e holder/output.rs do herdr-core
// (https://github.com/herdrdev/herdr-core, commit 0a7e36a, Apache License 2.0). Nenhum codigo
// foi copiado. Diferencas: sem a fila com marcas d'agua, a cauda circular de 1 MiB e o unico
// buffer e cada conexao tem um cursor absoluto por terminal; so threads e `std`, sem tokio.

//! Servidor do holder: estado dos terminais, cauda circular e conexao com o daemon.
//!
//! Regras de projeto:
//! - Uma thread leitora por terminal le o PTY e anexa na cauda SEMPRE, haja ou nao daemon
//!   conectado; o shell nunca bloqueia por falta de leitor e cliente lento nao segura o PTY.
//! - Cada conexao tem uma thread escritora que envia OUTPUT a partir de um cursor absoluto por
//!   terminal. Se o cursor ficou para tras do inicio da cauda, ele pula para o inicio; o OUTPUT
//!   seguinte traz o offset real, e o daemon percebe o buraco pelo offset.
//! - Um daemon por vez: uma conexao nova (com HELLO valido) fecha a anterior.

use crate::proto::{
    Comando, Decodificador, ErroProto, Evento, InfoTerminal, PedidoSpawn, Quadro, VERSAO,
};
use crate::Pty;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

/// Tamanho da cauda guardada por terminal.
pub const TAIL_BYTES: usize = 1 << 20;
/// Maximo de bytes por quadro OUTPUT.
const CHUNK: usize = 64 * 1024;
/// Prazo para o HELLO chegar depois do accept.
const PRAZO_HELLO: Duration = Duration::from_secs(10);

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Uma thread que entrou em panico nao deve derrubar o holder inteiro.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cauda circular com offset absoluto crescente da saida inteira do terminal.
#[derive(Debug, Default)]
pub struct Cauda {
    dados: VecDeque<u8>,
    fim: u64,
}

impl Cauda {
    /// Offset absoluto do primeiro byte guardado.
    pub fn inicio(&self) -> u64 {
        self.fim - self.dados.len() as u64
    }

    /// Offset absoluto logo apos o ultimo byte (total ja emitido).
    pub fn fim(&self) -> u64 {
        self.fim
    }

    pub fn anexar(&mut self, bytes: &[u8]) {
        self.fim += bytes.len() as u64;
        if bytes.len() >= TAIL_BYTES {
            self.dados.clear();
            self.dados.extend(&bytes[bytes.len() - TAIL_BYTES..]);
            return;
        }
        self.dados.extend(bytes);
        let excesso = self.dados.len().saturating_sub(TAIL_BYTES);
        if excesso > 0 {
            self.dados.drain(..excesso);
        }
    }

    /// Copia ate `max` bytes a partir do offset `cursor`. Se o cursor esta antes do inicio da
    /// cauda, comeca no inicio. Devolve o offset real do primeiro byte e os bytes (vazio se o
    /// cursor ja alcancou o fim).
    pub fn ler_de(&self, cursor: u64, max: usize) -> (u64, Vec<u8>) {
        let inicio = self.inicio();
        let de = cursor.max(inicio);
        if de >= self.fim {
            return (self.fim, Vec::new());
        }
        let idx = (de - inicio) as usize;
        let n = max.min(self.dados.len() - idx);
        let mut out = Vec::with_capacity(n);
        let (a, b) = self.dados.as_slices();
        if idx < a.len() {
            let ate = (idx + n).min(a.len());
            out.extend_from_slice(&a[idx..ate]);
        }
        if out.len() < n {
            let falta = n - out.len();
            let ini_b = idx.saturating_sub(a.len());
            out.extend_from_slice(&b[ini_b..ini_b + falta]);
        }
        (de, out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Saida {
    codigo: Option<i32>,
    sinal: Option<String>,
}

struct Estado {
    cauda: Cauda,
    vivo: bool,
    saida: Option<Saida>,
    colunas: u16,
    linhas: u16,
}

struct Terminal {
    pid: u32,
    pty: Mutex<Pty>,
    estado: Mutex<Estado>,
}

/// Cursor de uma conexao para um terminal.
struct Cursor {
    pos: u64,
    exit_enviado: bool,
}

/// Estado de uma conexao com o daemon.
struct Conexao {
    id: u64,
    escrita: Mutex<UnixStream>,
    /// Copia do socket so para `shutdown` ao substituir a conexao.
    corte: UnixStream,
    viva: AtomicBool,
    cursores: Mutex<HashMap<u32, Cursor>>,
}

impl Conexao {
    fn enviar(&self, bytes: &[u8]) -> io::Result<()> {
        travar(&self.escrita).write_all(bytes)
    }

    fn encerrar(&self) {
        self.viva.store(false, Ordering::SeqCst);
        let _ = self.corte.shutdown(std::net::Shutdown::Both);
    }
}

/// Estado compartilhado do holder.
pub struct Holder {
    terminais: Mutex<BTreeMap<u32, Arc<Terminal>>>,
    proximo_id: AtomicU32,
    proxima_conexao: AtomicU64,
    atual: Mutex<Option<Arc<Conexao>>>,
    /// Contador de mudancas: acorda as threads escritoras.
    mudancas: Mutex<u64>,
    acordar: Condvar,
}

impl Default for Holder {
    fn default() -> Self {
        Self::novo()
    }
}

impl Holder {
    pub fn novo() -> Self {
        Self {
            terminais: Mutex::new(BTreeMap::new()),
            proximo_id: AtomicU32::new(1),
            proxima_conexao: AtomicU64::new(1),
            atual: Mutex::new(None),
            mudancas: Mutex::new(0),
            acordar: Condvar::new(),
        }
    }

    fn avisar(&self) {
        *travar(&self.mudancas) += 1;
        self.acordar.notify_all();
    }

    fn terminal(&self, id: u32) -> Option<Arc<Terminal>> {
        travar(&self.terminais).get(&id).cloned()
    }

    /// Atende uma conexao ate ela fechar. Bloqueia a thread chamadora.
    pub fn atender(self: &Arc<Self>, fluxo: UnixStream) {
        let _ = self.atender_io(fluxo);
    }

    fn atender_io(self: &Arc<Self>, fluxo: UnixStream) -> io::Result<()> {
        let mut leitura = fluxo.try_clone()?;
        leitura.set_read_timeout(Some(PRAZO_HELLO))?;
        let mut dec = Decodificador::default();
        let mut buf = vec![0u8; CHUNK];

        // 1) HELLO obrigatorio e primeiro.
        let hello = loop {
            match dec.proximo() {
                Ok(Some(q)) => break q,
                Ok(None) => {}
                Err(_) => return Ok(()),
            }
            let n = leitura.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            dec.empurrar(&buf[..n]);
        };
        let con = Arc::new(Conexao {
            id: self.proxima_conexao.fetch_add(1, Ordering::SeqCst),
            corte: fluxo.try_clone()?,
            escrita: Mutex::new(fluxo),
            viva: AtomicBool::new(true),
            cursores: Mutex::new(HashMap::new()),
        });
        match Comando::de_quadro(&hello) {
            Ok(Comando::Hello { versao }) if versao == VERSAO => {}
            Ok(Comando::Hello { versao }) => {
                let msg = format!("versao {versao} nao suportada; o holder fala {VERSAO}");
                let _ = con.enviar(&Evento::Erro { mensagem: msg }.codificar(0));
                con.encerrar();
                return Ok(());
            }
            _ => {
                let msg = "o primeiro quadro deve ser HELLO".to_string();
                let _ = con.enviar(&Evento::Erro { mensagem: msg }.codificar(0));
                con.encerrar();
                return Ok(());
            }
        }
        leitura.set_read_timeout(None)?;

        // 2) Esta conexao substitui a anterior.
        if let Some(antiga) = travar(&self.atual).replace(con.clone()) {
            antiga.encerrar();
        }
        self.avisar();
        let bem_vindo = Evento::Welcome {
            versao: VERSAO,
            pid: std::process::id(),
        };
        con.enviar(&bem_vindo.codificar(0))?;

        let escritor = {
            let h = self.clone();
            let c = con.clone();
            thread::spawn(move || h.escrever_saida(&c))
        };

        // 3) Laco de comandos.
        let resultado = self.laco_comandos(&con, &mut leitura, &mut dec, &mut buf);
        con.encerrar();
        {
            let mut atual = travar(&self.atual);
            if atual.as_ref().is_some_and(|a| a.id == con.id) {
                *atual = None;
            }
        }
        self.avisar();
        let _ = escritor.join();
        resultado
    }

    fn laco_comandos(
        self: &Arc<Self>,
        con: &Arc<Conexao>,
        leitura: &mut UnixStream,
        dec: &mut Decodificador,
        buf: &mut [u8],
    ) -> io::Result<()> {
        loop {
            loop {
                match dec.proximo() {
                    Ok(Some(q)) => self.tratar(con, q)?,
                    Ok(None) => break,
                    // Tamanho absurdo: nao da para resincronizar o fluxo; fecha.
                    Err(e) => {
                        let _ = con.enviar(
                            &Evento::Erro {
                                mensagem: e.to_string(),
                            }
                            .codificar(0),
                        );
                        return Ok(());
                    }
                }
            }
            let n = match leitura.read(buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            dec.empurrar(&buf[..n]);
        }
    }

    fn erro(con: &Conexao, terminal: u32, mensagem: impl Into<String>) -> io::Result<()> {
        con.enviar(
            &Evento::Erro {
                mensagem: mensagem.into(),
            }
            .codificar(terminal),
        )
    }

    fn tratar(self: &Arc<Self>, con: &Arc<Conexao>, q: Quadro) -> io::Result<()> {
        let id = q.terminal;
        let cmd = match Comando::de_quadro(&q) {
            Ok(c) => c,
            Err(ErroProto::Invalido(m)) => return Self::erro(con, id, m),
            Err(e) => return Self::erro(con, id, e.to_string()),
        };
        match cmd {
            Comando::Hello { .. } => Self::erro(con, id, "HELLO repetido"),
            Comando::Spawn(p) => self.spawn(con, p),
            Comando::List => {
                let lista = self.listar();
                con.enviar(&Evento::Lista(lista).codificar(0))
            }
            outro => {
                let Some(t) = self.terminal(id) else {
                    return Self::erro(con, id, format!("terminal {id} nao existe"));
                };
                self.comando_de_terminal(con, id, &t, outro)
            }
        }
    }

    fn comando_de_terminal(
        self: &Arc<Self>,
        con: &Arc<Conexao>,
        id: u32,
        t: &Arc<Terminal>,
        cmd: Comando,
    ) -> io::Result<()> {
        match cmd {
            Comando::Input(bytes) => {
                if let Err(e) = travar(&t.pty).escrever(&bytes) {
                    return Self::erro(con, id, e.to_string());
                }
                Ok(())
            }
            Comando::Resize { colunas, linhas } => {
                if colunas == 0 || linhas == 0 {
                    return Self::erro(con, id, "tamanho zero");
                }
                if let Err(e) = travar(&t.pty).redimensionar(colunas, linhas) {
                    return Self::erro(con, id, e.to_string());
                }
                let mut e = travar(&t.estado);
                e.colunas = colunas;
                e.linhas = linhas;
                Ok(())
            }
            Comando::Kill { sinal } => {
                // 15: SIGTERM ao grupo do programa; 9: SIGKILL ao grupo.
                if let Err(e) = travar(&t.pty).sinalizar(i32::from(sinal)) {
                    return Self::erro(con, id, e.to_string());
                }
                Ok(())
            }
            Comando::Attach { offset } => {
                travar(&con.cursores).insert(
                    id,
                    Cursor {
                        pos: offset,
                        exit_enviado: false,
                    },
                );
                self.avisar();
                Ok(())
            }
            Comando::Foreground => {
                let pgid = travar(&t.pty).grupo_foreground();
                con.enviar(&Evento::ForegroundIs { pgid }.codificar(id))
            }
            Comando::Remover => {
                if travar(&t.estado).vivo {
                    return Self::erro(con, id, "terminal ainda vivo");
                }
                travar(&self.terminais).remove(&id);
                travar(&con.cursores).remove(&id);
                Ok(())
            }
            // Tratados antes de chegar aqui.
            Comando::Hello { .. } | Comando::Spawn(_) | Comando::List => Ok(()),
        }
    }

    fn listar(&self) -> Vec<InfoTerminal> {
        let terminais: Vec<(u32, Arc<Terminal>)> = travar(&self.terminais)
            .iter()
            .map(|(i, t)| (*i, t.clone()))
            .collect();
        terminais
            .into_iter()
            .map(|(id, t)| {
                let e = travar(&t.estado);
                InfoTerminal {
                    terminal: id,
                    pid: t.pid,
                    vivo: e.vivo,
                    colunas: e.colunas,
                    linhas: e.linhas,
                    inicio: e.cauda.inicio(),
                    fim: e.cauda.fim(),
                }
            })
            .collect()
    }

    fn spawn(self: &Arc<Self>, con: &Arc<Conexao>, p: PedidoSpawn) -> io::Result<()> {
        if p.colunas == 0 || p.linhas == 0 {
            return Self::erro(con, 0, "tamanho zero");
        }
        let env: Vec<(String, String)> = p.env.unwrap_or_default().into_iter().collect();
        let cwd = p.cwd.map(PathBuf::from);
        let pty = match Pty::abrir_em(
            p.comando.as_deref(),
            cwd.as_deref(),
            &env,
            p.colunas,
            p.linhas,
        ) {
            Ok(pty) => pty,
            Err(e) => return Self::erro(con, 0, e.to_string()),
        };
        let leitor = match pty.leitor() {
            Ok(l) => l,
            Err(e) => return Self::erro(con, 0, e.to_string()),
        };
        let pid = pty.pid().unwrap_or(0);
        let id = self.proximo_id.fetch_add(1, Ordering::SeqCst);
        let t = Arc::new(Terminal {
            pid,
            pty: Mutex::new(pty),
            estado: Mutex::new(Estado {
                cauda: Cauda::default(),
                vivo: true,
                saida: None,
                colunas: p.colunas,
                linhas: p.linhas,
            }),
        });
        travar(&self.terminais).insert(id, t.clone());
        let h = self.clone();
        thread::spawn(move || h.ler_pty(&t, leitor));
        con.enviar(&Evento::Spawned { pid }.codificar(id))
    }

    /// Thread leitora do PTY: anexa na cauda ate o fim, depois registra a saida do programa.
    fn ler_pty(&self, t: &Terminal, mut leitor: crate::LeitorPty) {
        let mut buf = vec![0u8; CHUNK];
        loop {
            match leitor.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    travar(&t.estado).cauda.anexar(&buf[..n]);
                    self.avisar();
                }
            }
        }
        // EOF no PTY: espera o programa terminar sem segurar o lock do Pty por muito tempo.
        let saida = loop {
            match travar(&t.pty).tentar_esperar() {
                Ok(Some((codigo, sinal))) => break Saida { codigo, sinal },
                Ok(None) => {}
                Err(_) => {
                    break Saida {
                        codigo: None,
                        sinal: None,
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        };
        {
            let mut e = travar(&t.estado);
            e.vivo = false;
            e.saida = Some(saida);
        }
        self.avisar();
    }

    /// Thread escritora de uma conexao: manda OUTPUT e EXIT conforme os cursores.
    fn escrever_saida(&self, con: &Arc<Conexao>) {
        while con.viva.load(Ordering::SeqCst) {
            let visto = *travar(&self.mudancas);
            let ids: Vec<u32> = travar(&con.cursores).keys().copied().collect();
            let mut trabalhou = false;
            for id in ids {
                let Some(t) = self.terminal(id) else {
                    travar(&con.cursores).remove(&id);
                    continue;
                };
                let (pos, exit_enviado) = match travar(&con.cursores).get(&id) {
                    Some(c) => (c.pos, c.exit_enviado),
                    None => continue,
                };
                let (offset, dados, vivo, saida) = {
                    let e = travar(&t.estado);
                    let (o, d) = e.cauda.ler_de(pos, CHUNK);
                    (o, d, e.vivo, e.saida.clone())
                };
                if !dados.is_empty() {
                    let novo = offset + dados.len() as u64;
                    let quadro = Evento::Output { offset, dados }.codificar(id);
                    if con.enviar(&quadro).is_err() {
                        con.encerrar();
                        return;
                    }
                    // So avanca se um ATTACH nao reposicionou o cursor no meio do envio.
                    if let Some(c) = travar(&con.cursores).get_mut(&id) {
                        if c.pos == pos {
                            c.pos = novo;
                        }
                    }
                    trabalhou = true;
                } else if !vivo && !exit_enviado {
                    let s = saida.unwrap_or(Saida {
                        codigo: None,
                        sinal: None,
                    });
                    let quadro = Evento::Exit {
                        codigo: s.codigo,
                        sinal: s.sinal,
                    }
                    .codificar(id);
                    if con.enviar(&quadro).is_err() {
                        con.encerrar();
                        return;
                    }
                    if let Some(c) = travar(&con.cursores).get_mut(&id) {
                        if c.pos == pos {
                            c.exit_enviado = true;
                        }
                    }
                    trabalhou = true;
                }
            }
            if !trabalhou {
                let g = travar(&self.mudancas);
                let _g = self
                    .acordar
                    .wait_timeout_while(g, Duration::from_secs(1), |m| {
                        *m == visto && con.viva.load(Ordering::SeqCst)
                    })
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

/// Prepara o socket: remove socket morto, recusa se alguem responde, cria com permissao 0600.
pub fn preparar_socket(caminho: &Path) -> io::Result<UnixListener> {
    if caminho.exists() {
        if UnixStream::connect(caminho).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("ja existe um holder respondendo em {}", caminho.display()),
            ));
        }
        std::fs::remove_file(caminho)?;
    }
    // umask restritiva enquanto o socket nasce, para nao existir janela com permissao larga.
    // SAFETY: umask e uma chamada simples; restauramos o valor logo depois.
    let antiga = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(caminho);
    unsafe { libc::umask(antiga) };
    let listener = listener?;
    std::fs::set_permissions(caminho, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Aceita conexoes para sempre, uma thread por conexao.
pub fn servir(listener: UnixListener) -> io::Result<()> {
    let holder = Arc::new(Holder::novo());
    for fluxo in listener.incoming() {
        match fluxo {
            Ok(f) => {
                let h = holder.clone();
                thread::spawn(move || h.atender(f));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // Falta de descritores e transitoria: nao derruba os PTYs.
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
    Ok(())
}

/// Sobe o limite de descritores abertos (soft) ate o maximo permitido (limitado a 8192, abaixo
/// do OPEN_MAX do macOS, onde pedir "infinito" falha).
pub fn subir_limite_de_descritores() -> io::Result<()> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `lim` e uma estrutura valida para o kernel preencher.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let alvo = lim.rlim_cur.max(lim.rlim_max.min(8192));
    if alvo == lim.rlim_cur {
        return Ok(());
    }
    lim.rlim_cur = alvo;
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Prepara o processo (nova sessao, SIGPIPE ignorado, limite de descritores), cria o socket e
/// serve. So retorna em erro.
pub fn executar(caminho: &Path) -> io::Result<()> {
    // SAFETY: setsid falha com EPERM se ja somos lider de grupo; nesse caso tudo bem.
    unsafe {
        libc::setsid();
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let _ = subir_limite_de_descritores();
    let listener = preparar_socket(caminho)?;
    servir(listener)
}

/// Cliente minimo do protocolo para uso de testes e do daemon: leitura de quadros bloqueante.
pub fn ler_quadro(fluxo: &mut impl Read, dec: &mut Decodificador) -> io::Result<Option<Quadro>> {
    let mut buf = [0u8; 65536];
    loop {
        match dec.proximo() {
            Ok(Some(q)) => return Ok(Some(q)),
            Ok(None) => {}
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
        }
        let n = fluxo.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        dec.empurrar(&buf[..n]);
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cauda_guarda_exatamente_o_limite_e_offsets_batem() {
        let mut c = Cauda::default();
        let total = TAIL_BYTES * 2 + 123;
        let tudo: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        for parte in tudo.chunks(777) {
            c.anexar(parte);
        }
        assert_eq!(c.fim(), total as u64);
        assert_eq!(c.inicio(), (total - TAIL_BYTES) as u64);
        let (off, bytes) = c.ler_de(0, usize::MAX);
        assert_eq!(off, c.inicio());
        assert_eq!(bytes, tudo[total - TAIL_BYTES..]);
    }

    #[test]
    fn ler_de_atravessa_a_emenda_do_anel() {
        let mut c = Cauda::default();
        let tudo: Vec<u8> = (0..TAIL_BYTES + 5000).map(|i| (i % 253) as u8).collect();
        c.anexar(&tudo[..TAIL_BYTES - 10]);
        c.anexar(&tudo[TAIL_BYTES - 10..]);
        let inicio = c.inicio() as usize;
        for de in [
            inicio,
            inicio + 1,
            TAIL_BYTES - 11,
            TAIL_BYTES,
            tudo.len() - 3,
        ] {
            let (off, bytes) = c.ler_de(de as u64, 100_000_000);
            assert_eq!(off, de as u64);
            assert_eq!(bytes, tudo[de..], "a partir de {de}");
        }
        let (off, vazio) = c.ler_de(tudo.len() as u64, 10);
        assert_eq!((off, vazio.len()), (tudo.len() as u64, 0));
        let (_, pedaco) = c.ler_de(inicio as u64, 7);
        assert_eq!(pedaco, tudo[inicio..inicio + 7]);
    }

    #[test]
    fn anexo_maior_que_a_cauda_fica_so_com_o_fim() {
        let mut c = Cauda::default();
        c.anexar(b"antigo");
        let grande = vec![7u8; TAIL_BYTES * 3];
        c.anexar(&grande);
        assert_eq!(c.fim(), (6 + TAIL_BYTES * 3) as u64);
        assert_eq!(c.inicio(), c.fim() - TAIL_BYTES as u64);
    }

    #[test]
    fn cursor_atras_do_inicio_pula_para_o_inicio() {
        let mut c = Cauda::default();
        c.anexar(&vec![1u8; TAIL_BYTES + 100]);
        let (off, bytes) = c.ler_de(0, 10);
        assert_eq!(off, 100);
        assert_eq!(bytes.len(), 10);
    }
}

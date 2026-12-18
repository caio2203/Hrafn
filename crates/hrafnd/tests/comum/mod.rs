//! Apoio dos testes de integracao do hrafnd: ambiente temporario, processos com guard e o
//! cliente de teste do protocolo.
//!
//! O cliente fala so pelo `hrafn-proto` (quadros e JSON-RPC) sobre `UnixStream`, sem tokio e
//! sem `hrafn-client` (a regra de `arquitetura.toml` proibe o `hrafnd` de depender dele).
//!
//! Sobre o holder: o binario de outra crate nao aparece em `CARGO_BIN_EXE_*` do `hrafnd`, entao
//! `holder_exe` roda `cargo build -p hrafn-holder` uma vez por processo de teste e usa o binario
//! que fica ao lado do `hrafnd` em `target/<perfil>/` (mesmo perfil, mesmo diretorio).
#![allow(dead_code)]

use hrafn_emu::{Emulador, GhosttyEmu};
use hrafn_holder::proto as hp;
use hrafn_proto::quadro::{self, Decodificador, CLOSE, CREDIT, DATA, RESIZE, SNAPSHOT, TAMANHO};
use hrafn_proto::rpc::Resposta;
use serde_json::{json, Value};
use std::fs::File;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const BIN_HRAFND: &str = env!("CARGO_BIN_EXE_hrafnd");

pub fn holder_exe() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = Command::new(cargo)
            .args(["build", "-p", "hrafn-holder"])
            .status()
            .expect("rodar cargo build -p hrafn-holder");
        assert!(st.success(), "cargo build -p hrafn-holder falhou");
        let exe = Path::new(BIN_HRAFND).parent().unwrap().join("hrafn-holder");
        assert!(exe.exists(), "nao achei {}", exe.display());
        exe
    })
}

/// Diretorio de execucao temporario (0700). Ao soltar, mata o holder e apaga o diretorio.
pub struct Ambiente {
    pub dir: PathBuf,
}

impl Ambiente {
    pub fn novo() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hd-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self { dir }
    }

    pub fn socket(&self) -> PathBuf {
        hrafn_proto::caminhos::socket(&self.dir)
    }

    pub fn arquivo_erro(&self) -> PathBuf {
        self.dir.join("hrafnd.err")
    }

    /// Sobe um hrafnd com o holder real e espera o socket aceitar conexoes.
    pub fn subir(&self) -> Daemon {
        let d = self.iniciar();
        d.esperar_pronto(&self.socket());
        d
    }

    /// Como `subir`, com variaveis de ambiente a mais para o daemon.
    pub fn subir_com_env(&self, env: &[(&str, &str)]) -> Daemon {
        let d = self.iniciar_com_env(env);
        d.esperar_pronto(&self.socket());
        d
    }

    /// Sobe um hrafnd sem esperar (para casos em que ele deve falhar). Erros vao para `hrafnd.err`.
    pub fn iniciar(&self) -> Daemon {
        self.iniciar_com_env(&[])
    }

    pub fn iniciar_com_env(&self, env: &[(&str, &str)]) -> Daemon {
        // Cada processo tem seu proprio arquivo de erro (o segundo nao apaga o do primeiro).
        static N: AtomicU32 = AtomicU32::new(0);
        let erro = self
            .dir
            .join(format!("hrafnd-{}.err", N.fetch_add(1, Ordering::SeqCst)));
        let f = File::create(&erro).unwrap();
        let filho = Command::new(BIN_HRAFND)
            .arg("--dir")
            .arg(&self.dir)
            .env("HRAFN_HOLDER", holder_exe())
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(f)
            .spawn()
            .expect("subir hrafnd");
        Daemon {
            filho: Some(filho),
            erro,
        }
    }

    /// Pid do holder, perguntando pelo HELLO (substitui a conexao do daemon, so para limpeza).
    fn pid_do_holder(&self) -> Option<u32> {
        let mut s = UnixStream::connect(hrafn_proto::caminhos::socket_holder(&self.dir)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        use std::io::Write;
        s.write_all(&hp::Comando::Hello { versao: hp::VERSAO }.codificar(0))
            .ok()?;
        let mut dec = hp::Decodificador::default();
        let q = hrafn_holder::servidor::ler_quadro(&mut s, &mut dec).ok()??;
        match hp::Evento::de_quadro(&q).ok()? {
            hp::Evento::Welcome { pid, .. } => Some(pid),
            _ => None,
        }
    }
}

impl Drop for Ambiente {
    fn drop(&mut self) {
        if let Some(pid) = self.pid_do_holder() {
            // SAFETY: sinal para um processo que nos mesmos subimos.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Um hrafnd em execucao. Ao soltar, e morto (SIGKILL) e recolhido.
pub struct Daemon {
    pub filho: Option<Child>,
    pub erro: PathBuf,
}

impl Daemon {
    pub fn pid(&self) -> u32 {
        self.filho.as_ref().unwrap().id()
    }

    pub fn esperar_pronto(&self, socket: &Path) {
        let fim = Instant::now() + Duration::from_secs(30);
        while Instant::now() < fim {
            if UnixStream::connect(socket).is_ok() {
                return;
            }
            sleep(Duration::from_millis(30));
        }
        panic!(
            "hrafnd nao abriu o socket em 30 s; stderr: {}",
            self.stderr()
        );
    }

    pub fn stderr(&self) -> String {
        std::fs::read_to_string(&self.erro).unwrap_or_default()
    }

    /// Espera o processo sair (ate `prazo`) e devolve o status.
    pub fn esperar_saida(&mut self, prazo: Duration) -> std::process::ExitStatus {
        let fim = Instant::now() + prazo;
        loop {
            if let Some(st) = self.filho.as_mut().unwrap().try_wait().unwrap() {
                return st;
            }
            assert!(Instant::now() < fim, "hrafnd nao saiu em {prazo:?}");
            sleep(Duration::from_millis(20));
        }
    }

    /// SIGKILL e recolhe (simula queda do daemon).
    pub fn matar(&mut self) {
        if let Some(mut f) = self.filho.take() {
            let _ = f.kill();
            let _ = f.wait();
        }
    }

    /// SIGTERM e espera sair.
    pub fn terminar(&mut self) -> std::process::ExitStatus {
        // SAFETY: sinal para um filho nosso.
        unsafe { libc::kill(self.pid() as i32, libc::SIGTERM) };
        self.esperar_saida(Duration::from_secs(10))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.matar();
    }
}

/// Cliente de teste do protocolo v0.
pub struct Cliente {
    pub fluxo: UnixStream,
    dec: Decodificador,
    prox: u64,
    /// Notificacoes `evento` que chegaram enquanto se esperava uma resposta.
    eventos: std::collections::VecDeque<Value>,
    /// `seq` do ultimo evento entregue (ou da resposta de `eventos.assinar`).
    seq_evento: Option<u64>,
    /// Quadros de canais de terminal que chegaram enquanto se esperava outra coisa.
    quadros: std::collections::VecDeque<quadro::Quadro>,
    /// Proximo canal que o daemon vai alocar: quadro dele antes da resposta do attach e erro.
    pub prox_canal: u32,
    pub fechada: bool,
}

/// Resultado de esperar um quadro com prazo.
pub enum Lido {
    Quadro(quadro::Quadro),
    Timeout,
    Fechada,
}

/// Soma do que `consumir` leu.
#[derive(Default, Debug)]
pub struct Consumo {
    pub quadros: usize,
    /// Bytes dos corpos de DATA e SNAPSHOT (o que gasta credito).
    pub bytes: u64,
    pub fechou: bool,
}

/// Emulador do lado do cliente: reconstroi a tela com TAMANHO, SNAPSHOT e DATA, como o
/// `hrafn-client` fara.
pub struct Visor {
    emu: Option<GhosttyEmu>,
    pub colunas: u16,
    pub linhas: u16,
    pub lider: bool,
    /// Posicao na saida do terminal onde o visor esta (SNAPSHOT mais soma dos DATA).
    pub seq: u64,
    pub seq_snapshot: u64,
    pub snapshots: usize,
    pub tamanhos: Vec<(u16, u16, bool)>,
    pub motivo_fim: Option<String>,
    /// Bytes de DATA recebidos desde o ultimo SNAPSHOT.
    pub dados: Vec<u8>,
}

impl Visor {
    pub fn novo() -> Self {
        Self {
            emu: None,
            colunas: 80,
            linhas: 24,
            lider: false,
            seq: 0,
            seq_snapshot: 0,
            snapshots: 0,
            tamanhos: Vec::new(),
            motivo_fim: None,
            dados: Vec::new(),
        }
    }

    pub fn aplicar(&mut self, q: &quadro::Quadro) {
        match q.tipo {
            TAMANHO => {
                assert_eq!(q.corpo.len(), 5, "TAMANHO deve ter 5 bytes");
                let (c, l) = quadro::ler_dimensoes(&q.corpo).expect("TAMANHO com dimensoes");
                self.colunas = c;
                self.linhas = l;
                self.lider = q.corpo[4] & 1 == 1;
                self.tamanhos.push((c, l, self.lider));
                if let Some(e) = self.emu.as_mut() {
                    let _ = e.redimensionar(c, l);
                }
            }
            SNAPSHOT => {
                let (seq, bytes) = quadro::ler_snapshot(&q.corpo).expect("SNAPSHOT valido");
                let mut e = GhosttyEmu::novo(self.colunas, self.linhas).unwrap();
                e.alimentar(bytes);
                drop(e.respostas_pendentes());
                self.emu = Some(e);
                self.seq = seq;
                self.seq_snapshot = seq;
                self.snapshots += 1;
                self.dados.clear();
            }
            DATA => {
                let e = self.emu.as_mut().expect("DATA antes do SNAPSHOT");
                e.alimentar(&q.corpo);
                drop(e.respostas_pendentes());
                self.seq += q.corpo.len() as u64;
                self.dados.extend_from_slice(&q.corpo);
            }
            CLOSE => {
                let v: Value = serde_json::from_slice(&q.corpo).unwrap_or(Value::Null);
                self.motivo_fim = Some(v["motivo"].as_str().unwrap_or("").to_string());
            }
            outro => panic!("quadro inesperado do daemon: tipo {outro}"),
        }
    }

    pub fn tem_tela(&self) -> bool {
        self.emu.is_some()
    }

    pub fn texto(&self) -> String {
        self.emu
            .as_ref()
            .expect("sem snapshot")
            .ler_grade()
            .unwrap()
            .para_texto()
    }
}

pub fn conectar(dir: &Path) -> Cliente {
    let fluxo =
        UnixStream::connect(hrafn_proto::caminhos::socket(dir)).expect("conectar ao hrafnd");
    fluxo
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    fluxo
        .set_write_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    Cliente {
        fluxo,
        dec: Decodificador::default(),
        prox: 1,
        eventos: Default::default(),
        seq_evento: None,
        quadros: Default::default(),
        prox_canal: 1,
        fechada: false,
    }
}

impl Cliente {
    pub fn enviar_bruto(&mut self, bytes: &[u8]) {
        use std::io::Write;
        self.fluxo.write_all(bytes).expect("escrever no socket");
    }

    /// Le o proximo quadro; `None` se a conexao fechou.
    pub fn ler_quadro(&mut self) -> Option<quadro::Quadro> {
        use std::io::Read;
        let mut buf = [0u8; 65536];
        loop {
            match self.dec.proximo() {
                Ok(Some(q)) => return Some(q),
                Ok(None) => {}
                Err(_) => return None,
            }
            match self.fluxo.read(&mut buf) {
                Ok(0) => return None,
                Ok(n) => self.dec.empurrar(&buf[..n]),
                Err(e) => panic!("erro lendo do hrafnd: {e}"),
            }
        }
    }

    /// Le um quadro esperando no maximo `prazo`.
    pub fn ler_quadro_prazo(&mut self, prazo: Duration) -> Lido {
        use std::io::Read;
        let mut buf = [0u8; 65536];
        let _ = self.fluxo.set_read_timeout(Some(prazo));
        let r = loop {
            match self.dec.proximo() {
                Ok(Some(q)) => break Lido::Quadro(q),
                Ok(None) => {}
                Err(_) => {
                    self.fechada = true;
                    break Lido::Fechada;
                }
            }
            match self.fluxo.read(&mut buf) {
                Ok(0) => {
                    self.fechada = true;
                    break Lido::Fechada;
                }
                Ok(n) => self.dec.empurrar(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break Lido::Timeout
                }
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                    self.fechada = true;
                    break Lido::Fechada;
                }
                Err(e) => panic!("erro lendo do hrafnd: {e}"),
            }
        };
        // No macOS, ajustar opcao de um socket cujo par ja fechou da EINVAL; nesse caso a
        // conexao acabou e o prazo ja nao importa.
        let _ = self.fluxo.set_read_timeout(Some(Duration::from_secs(20)));
        r
    }

    /// Proximo quadro de canal de terminal (eventos que chegam no meio ficam guardados).
    pub fn proximo_canal(&mut self, prazo: Duration) -> Lido {
        if let Some(q) = self.quadros.pop_front() {
            return Lido::Quadro(q);
        }
        loop {
            match self.ler_quadro_prazo(prazo) {
                Lido::Quadro(q) if q.canal == 0 => {
                    let v: Value = serde_json::from_slice(&q.corpo).expect("JSON");
                    assert_eq!(v["method"], "evento", "canal 0 inesperado: {v}");
                    self.eventos.push_back(v["params"].clone());
                }
                outro => return outro,
            }
        }
    }

    pub fn enviar_quadro(&mut self, canal: u32, tipo: u8, corpo: &[u8]) {
        self.enviar_bruto(&quadro::codificar(canal, tipo, corpo));
    }
    pub fn enviar_dados(&mut self, canal: u32, bytes: &[u8]) {
        self.enviar_quadro(canal, DATA, bytes);
    }
    pub fn enviar_credito(&mut self, canal: u32, n: u32) {
        self.enviar_quadro(canal, CREDIT, &quadro::corpo_credito(n));
    }
    pub fn enviar_resize(&mut self, canal: u32, c: u16, l: u16) {
        self.enviar_quadro(canal, RESIZE, &quadro::corpo_resize(c, l));
    }
    pub fn enviar_close(&mut self, canal: u32) {
        self.enviar_quadro(canal, CLOSE, &[]);
    }

    /// `terminal.attach` exigindo sucesso. Devolve `(canal, resposta)`.
    pub fn attach(&mut self, terminal: &str, colunas: u16, linhas: u16) -> (u32, Value) {
        let v = self.ok(
            "terminal.attach",
            json!({"terminal": terminal, "colunas": colunas, "linhas": linhas}),
        );
        let canal = v["canal"].as_u64().expect("canal") as u32;
        assert_eq!(
            canal, self.prox_canal,
            "canais sao sequenciais a partir de 1"
        );
        self.prox_canal = canal + 1;
        assert_eq!(v["modo"], "snapshot");
        (canal, v)
    }

    /// `terminal.detach` exigindo sucesso; descarta o que ja tinha chegado daquele canal.
    pub fn detach(&mut self, canal: u32) {
        self.ok("terminal.detach", json!({ "canal": canal }));
        self.quadros.retain(|q| q.canal != canal);
    }

    /// Le quadros e entrega a `f` ate `max` quadros, ou ate ficar `silencio` sem nenhum, ou ate
    /// um CLOSE (que tambem e entregue). Com `creditar`, repoe o credito do que consumiu.
    pub fn consumir_com(
        &mut self,
        silencio: Duration,
        max: usize,
        creditar: bool,
        mut f: impl FnMut(&quadro::Quadro),
    ) -> Consumo {
        let mut c = Consumo::default();
        while c.quadros < max {
            match self.proximo_canal(silencio) {
                Lido::Quadro(q) => {
                    c.quadros += 1;
                    f(&q);
                    if q.tipo == DATA || q.tipo == SNAPSHOT {
                        c.bytes += q.corpo.len() as u64;
                        if creditar {
                            self.enviar_credito(q.canal, q.corpo.len() as u32);
                        }
                    }
                    if q.tipo == CLOSE {
                        c.fechou = true;
                        break;
                    }
                }
                Lido::Timeout => break,
                Lido::Fechada => {
                    c.fechou = true;
                    break;
                }
            }
        }
        c
    }

    /// Como `consumir_com`, aplicando tudo num visor (so do `canal`; os outros sao ignorados).
    pub fn consumir(
        &mut self,
        canal: u32,
        v: &mut Visor,
        silencio: Duration,
        max: usize,
        creditar: bool,
    ) -> Consumo {
        self.consumir_com(silencio, max, creditar, |q| {
            if q.canal == canal {
                v.aplicar(q);
            }
        })
    }

    /// Consome ate o visor ter `trecho` na tela, ou estoura `prazo`.
    pub fn esperar_no_visor(&mut self, canal: u32, v: &mut Visor, trecho: &str, prazo: Duration) {
        let fim = Instant::now() + prazo;
        loop {
            if v.tem_tela() && v.texto().contains(trecho) {
                return;
            }
            assert!(
                Instant::now() < fim,
                "{trecho:?} nao apareceu no visor em {prazo:?}; tela:\n{}",
                if v.tem_tela() {
                    v.texto()
                } else {
                    "(sem snapshot)".into()
                }
            );
            let c = self.consumir(canal, v, Duration::from_millis(100), 64, true);
            if c.fechou {
                assert!(
                    v.texto().contains(trecho),
                    "canal fechou antes de {trecho:?}"
                );
            }
        }
    }

    pub fn ler_resposta(&mut self) -> Resposta {
        loop {
            let q = self
                .ler_quadro()
                .expect("a conexao fechou antes da resposta");
            if q.canal != 0 {
                assert_ne!(
                    q.canal, self.prox_canal,
                    "quadro do canal novo antes da resposta do attach"
                );
                self.quadros.push_back(q);
                continue;
            }
            assert_eq!(q.tipo, DATA);
            let v: Value = serde_json::from_slice(&q.corpo).expect("JSON");
            if v["method"] == "evento" {
                self.eventos.push_back(v["params"].clone());
                continue;
            }
            return serde_json::from_value(v).expect("resposta JSON-RPC");
        }
    }

    /// `eventos.assinar` exigindo sucesso; guarda o `seq` da resposta como base da conferencia.
    pub fn assinar(&mut self, params: Value) -> Value {
        let v = self.ok("eventos.assinar", params);
        self.seq_evento = Some(v["seq"].as_u64().unwrap());
        v
    }

    /// Proximo evento (`params` da notificacao) em ate `prazo`, ou `None`. Confere que o `seq`
    /// cresce de um em um a partir da resposta de `assinar`.
    pub fn evento(&mut self, prazo: Duration) -> Option<Value> {
        let p = loop {
            if let Some(p) = self.eventos.pop_front() {
                break p;
            }
            match self.ler_quadro_prazo(prazo) {
                Lido::Quadro(q) if q.canal != 0 => self.quadros.push_back(q),
                Lido::Quadro(q) => {
                    let v: Value = serde_json::from_slice(&q.corpo).expect("JSON");
                    assert_eq!(v["method"], "evento", "esperava notificacao: {v}");
                    break v["params"].clone();
                }
                Lido::Timeout | Lido::Fechada => return None,
            }
        };
        let seq = p["seq"].as_u64().expect("seq");
        if let Some(ant) = self.seq_evento {
            assert_eq!(seq, ant + 1, "seq com buraco ou repeticao: {p}");
        }
        self.seq_evento = Some(seq);
        Some(p)
    }

    /// Le eventos ate um satisfazer `quer` (descartando os outros) ou estourar `prazo`.
    pub fn esperar_evento(&mut self, prazo: Duration, quer: impl Fn(&Value) -> bool) -> Value {
        let fim = Instant::now() + prazo;
        loop {
            let resto = fim.saturating_duration_since(Instant::now());
            match self.evento(resto.max(Duration::from_millis(10))) {
                Some(p) if quer(&p) => return p,
                Some(_) => {}
                None => panic!("evento esperado nao chegou em {prazo:?}"),
            }
        }
    }

    pub fn enviar_json(&mut self, v: &Value) {
        self.enviar_bruto(&quadro::codificar(0, DATA, &serde_json::to_vec(v).unwrap()));
    }

    pub fn chamar(&mut self, metodo: &str, params: Value) -> Resposta {
        let id = self.prox;
        self.prox += 1;
        self.enviar_json(&json!({"jsonrpc":"2.0","id":id,"method":metodo,"params":params}));
        let r = self.ler_resposta();
        assert_eq!(r.id, json!(id), "resposta com id trocado");
        r
    }

    pub fn hello(&mut self) -> Resposta {
        self.chamar(
            "hello",
            json!({"versao_proto": 0, "nome_cliente": "teste", "recursos": []}),
        )
    }

    /// Chama e exige sucesso.
    pub fn ok(&mut self, metodo: &str, params: Value) -> Value {
        let r = self.chamar(metodo, params);
        match (r.result, r.error) {
            (Some(v), None) => v,
            (_, e) => panic!("{metodo} falhou: {e:?}"),
        }
    }

    /// Chama e exige erro; devolve o codigo.
    pub fn erro(&mut self, metodo: &str, params: Value) -> i64 {
        self.chamar(metodo, params)
            .error
            .unwrap_or_else(|| panic!("{metodo} deveria falhar"))
            .code
    }

    /// `terminal.run` tolerando falta de recurso de PTY (-32006) por ate 15 s.
    pub fn run(&mut self, params: Value) -> String {
        let fim = Instant::now() + Duration::from_secs(15);
        loop {
            let r = self.chamar("terminal.run", params.clone());
            if let Some(v) = r.result {
                return v["terminal"].as_str().unwrap().to_string();
            }
            let e = r.error.unwrap();
            assert!(
                e.code == -32006 && Instant::now() < fim,
                "terminal.run falhou: {e:?}"
            );
            sleep(Duration::from_millis(200));
        }
    }

    pub fn ler_texto(&mut self, terminal: &str) -> String {
        self.ok("terminal.read", json!({ "terminal": terminal }))["texto"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Espera `trecho` aparecer na grade (terminal.read) por ate `prazo`.
    pub fn esperar_texto(&mut self, terminal: &str, trecho: &str, prazo: Duration) -> String {
        let fim = Instant::now() + prazo;
        loop {
            let t = self.ler_texto(terminal);
            if t.contains(trecho) {
                return t;
            }
            assert!(
                Instant::now() < fim,
                "texto {trecho:?} nao apareceu em {prazo:?}; tela:\n{t}"
            );
            sleep(Duration::from_millis(50));
        }
    }

    pub fn info(&mut self, terminal: &str) -> Value {
        let v = self.ok("terminal.ls", json!({}));
        v["terminais"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == terminal)
            .cloned()
            .unwrap_or_else(|| panic!("{terminal} nao esta no ls: {v}"))
    }

    /// Espera o terminal terminar (vivo=false) e devolve o objeto do ls.
    pub fn esperar_fim(&mut self, terminal: &str, prazo: Duration) -> Value {
        let fim = Instant::now() + prazo;
        loop {
            let i = self.info(terminal);
            if i["vivo"] == false {
                return i;
            }
            assert!(Instant::now() < fim, "terminal {terminal} continua vivo");
            sleep(Duration::from_millis(50));
        }
    }
}

pub const PRAZO: Duration = Duration::from_secs(20);

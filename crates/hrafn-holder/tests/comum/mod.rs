//! Apoio dos testes de integracao: sobe o binario `hrafn-holder` de verdade e fala o protocolo.
#![allow(dead_code)]

use hrafn_holder::proto::{Comando, Decodificador, Evento, InfoTerminal, PedidoSpawn, VERSAO};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant};

/// Holder rodando num diretorio temporario; ao soltar, mata o processo e apaga o diretorio.
pub struct HolderDeTeste {
    pub dir: PathBuf,
    pub socket: PathBuf,
    pub filho: Option<Child>,
}

impl HolderDeTeste {
    pub fn novo(nome: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hh-{}-{nome}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        let filho = hrafn_holder::destacar::spawn_detached(
            std::path::Path::new(env!("CARGO_BIN_EXE_hrafn-holder")),
            &socket,
        )
        .expect("subir o holder");
        Self {
            dir,
            socket,
            filho: Some(filho),
        }
    }

    pub fn conectar(&self) -> Cliente {
        Cliente::conectar(&self.socket)
    }
}

impl Drop for HolderDeTeste {
    fn drop(&mut self) {
        if let Some(mut f) = self.filho.take() {
            let _ = f.kill();
            let _ = f.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Cliente {
    pub fluxo: UnixStream,
    dec: Decodificador,
    pub pid_holder: u32,
}

impl Cliente {
    pub fn conectar(socket: &std::path::Path) -> Self {
        let fluxo = UnixStream::connect(socket).expect("conectar ao holder");
        let mut c = Self {
            fluxo,
            dec: Decodificador::default(),
            pid_holder: 0,
        };
        c.enviar(0, &Comando::Hello { versao: VERSAO });
        match c.proximo(Duration::from_secs(5)) {
            Some((_, Evento::Welcome { versao, pid })) => {
                assert_eq!(versao, VERSAO);
                c.pid_holder = pid;
            }
            outro => panic!("esperava WELCOME, veio {outro:?}"),
        }
        c
    }

    pub fn enviar(&mut self, terminal: u32, cmd: &Comando) {
        self.fluxo
            .write_all(&cmd.codificar(terminal))
            .expect("enviar comando");
    }

    /// Proximo evento ou `None` se o prazo estourou ou a conexao fechou.
    pub fn proximo(&mut self, prazo: Duration) -> Option<(u32, Evento)> {
        let fim = Instant::now() + prazo;
        let mut buf = vec![0u8; 65536];
        loop {
            if let Some(q) = self.dec.proximo().expect("quadro valido do holder") {
                let ev = Evento::de_quadro(&q).expect("evento valido do holder");
                return Some((q.terminal, ev));
            }
            let resta = fim.checked_duration_since(Instant::now())?;
            self.fluxo
                .set_read_timeout(Some(resta.max(Duration::from_millis(1))))
                .unwrap();
            match self.fluxo.read(&mut buf) {
                Ok(0) => return None,
                Ok(n) => self.dec.empurrar(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return None
                }
                Err(_) => return None,
            }
        }
    }

    /// Cria um terminal, tentando de novo por ate 15 s se o sistema recusar o PTY.
    pub fn spawn(&mut self, comando: &[&str]) -> (u32, u32) {
        let inicio = Instant::now();
        loop {
            self.enviar(
                0,
                &Comando::Spawn(PedidoSpawn {
                    comando: Some(comando.iter().map(|s| s.to_string()).collect()),
                    cwd: None,
                    env: None,
                    colunas: 80,
                    linhas: 24,
                }),
            );
            let resposta = loop {
                match self.proximo(Duration::from_secs(10)) {
                    // OUTPUT e EXIT de terminais ja anexados podem chegar no meio.
                    Some((_, Evento::Output { .. } | Evento::Exit { .. })) => {}
                    outro => break outro,
                }
            };
            match resposta {
                Some((id, Evento::Spawned { pid })) => return (id, pid),
                Some((_, Evento::Erro { mensagem }))
                    if inicio.elapsed() < Duration::from_secs(15) =>
                {
                    eprintln!("spawn recusado, tentando de novo: {mensagem}");
                    std::thread::sleep(Duration::from_millis(100));
                }
                outro => panic!("esperava SPAWNED, veio {outro:?}"),
            }
        }
    }

    pub fn listar(&mut self) -> Vec<InfoTerminal> {
        self.enviar(0, &Comando::List);
        loop {
            match self.proximo(Duration::from_secs(5)) {
                Some((_, Evento::Lista(l))) => return l,
                Some(_) => continue, // OUTPUT/EXIT intercalado
                None => panic!("LIST sem resposta"),
            }
        }
    }

    pub fn info(&mut self, terminal: u32) -> InfoTerminal {
        self.listar()
            .into_iter()
            .find(|i| i.terminal == terminal)
            .unwrap_or_else(|| panic!("terminal {terminal} ausente da lista"))
    }

    /// Espera o terminal morrer (por LIST), com prazo.
    pub fn esperar_morrer(&mut self, terminal: u32, prazo: Duration) -> InfoTerminal {
        let fim = Instant::now() + prazo;
        loop {
            let i = self.info(terminal);
            if !i.vivo {
                return i;
            }
            assert!(
                Instant::now() < fim,
                "terminal {terminal} ainda vivo apos {prazo:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Le OUTPUT do terminal ate o EXIT dele. Devolve (offset do primeiro OUTPUT, bytes
    /// concatenados, lista de (offset, tamanho) de cada OUTPUT).
    pub fn ler_ate_exit(&mut self, terminal: u32, prazo: Duration) -> Leitura {
        let fim = Instant::now() + prazo;
        let mut l = Leitura::default();
        loop {
            let resta = fim
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("EXIT do terminal {terminal} nao chegou a tempo"));
            match self.proximo(resta) {
                Some((t, Evento::Output { offset, dados })) if t == terminal => {
                    l.pedacos.push((offset, dados.len()));
                    l.bytes.extend_from_slice(&dados);
                }
                Some((t, Evento::Exit { codigo, sinal })) if t == terminal => {
                    l.codigo = codigo;
                    l.sinal = sinal;
                    return l;
                }
                Some(_) => {}
                None => {
                    panic!("conexao fechou ou prazo estourou antes do EXIT do terminal {terminal}")
                }
            }
        }
    }
}

#[derive(Default, Debug)]
pub struct Leitura {
    pub bytes: Vec<u8>,
    pub pedacos: Vec<(u64, usize)>,
    pub codigo: Option<i32>,
    pub sinal: Option<String>,
}

impl Leitura {
    pub fn primeiro_offset(&self) -> Option<u64> {
        self.pedacos.first().map(|p| p.0)
    }

    /// Offset logo apos o ultimo byte recebido.
    pub fn fim(&self) -> Option<u64> {
        self.pedacos.last().map(|p| p.0 + p.1 as u64)
    }
}

/// O processo existe? (`kill -0`)
pub fn processo_existe(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

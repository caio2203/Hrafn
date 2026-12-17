// Origem: o formato de quadros e a divisao de mensagens daemon<->holder seguem a ideia de
// crates/herdr-core/src/holder_proto.rs do herdr-core (https://github.com/herdrdev/herdr-core,
// commit 0a7e36a, Apache License 2.0). Nenhum codigo foi copiado: o formato foi reimplementado
// (quadro `kind u8 | terminal u32 | len u32 | payload`, tipos numericos e mensagens proprios,
// decodificador incremental sem E/S).

//! Protocolo entre o daemon e o holder. Sem E/S: so codifica e decodifica.
//!
//! Quadro: `kind u8 | terminal u32 LE | len u32 LE | payload`. O payload maximo e
//! [`MAX_PAYLOAD`]; um tamanho maior e erro e nunca causa alocacao.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Versao do protocolo daemon<->holder.
pub const VERSAO: u32 = 1;
/// Tamanho do cabecalho do quadro.
pub const CABECALHO: usize = 9;
/// Tamanho maximo do payload de um quadro.
pub const MAX_PAYLOAD: usize = 16 << 20;

/// Tipos de quadro. Daemon para holder: 1 a 9. Holder para daemon: 101 em diante.
pub mod tipo {
    pub const HELLO: u8 = 1;
    pub const SPAWN: u8 = 2;
    pub const INPUT: u8 = 3;
    pub const RESIZE: u8 = 4;
    pub const KILL: u8 = 5;
    pub const LIST: u8 = 6;
    pub const ATTACH: u8 = 7;
    pub const FOREGROUND: u8 = 8;
    pub const REMOVER: u8 = 9;
    pub const WELCOME: u8 = 101;
    pub const SPAWNED: u8 = 102;
    pub const OUTPUT: u8 = 104;
    pub const EXIT: u8 = 105;
    pub const LISTA: u8 = 106;
    pub const FOREGROUND_IS: u8 = 108;
    pub const ERRO: u8 = 109;
}

/// Erro de protocolo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroProto {
    /// Tamanho declarado acima de [`MAX_PAYLOAD`]: a conexao deve ser fechada.
    Grande(usize),
    /// Quadro bem formado, mas com tipo ou conteudo invalido.
    Invalido(String),
}

impl fmt::Display for ErroProto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroProto::Grande(n) => write!(f, "quadro grande demais: {n} bytes"),
            ErroProto::Invalido(m) => write!(f, "quadro invalido: {m}"),
        }
    }
}

impl std::error::Error for ErroProto {}

fn invalido<T>(msg: impl Into<String>) -> Result<T, ErroProto> {
    Err(ErroProto::Invalido(msg.into()))
}

/// Um quadro cru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quadro {
    pub tipo: u8,
    pub terminal: u32,
    pub payload: Vec<u8>,
}

/// Monta os bytes de um quadro.
pub fn codificar(tipo: u8, terminal: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(CABECALHO + payload.len());
    out.push(tipo);
    out.extend_from_slice(&terminal.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Decodificador incremental: o chamador empurra o que leu e puxa quadros. O buffer so cresce
/// com bytes realmente recebidos, entao um tamanho falso nunca aloca.
#[derive(Default, Debug)]
pub struct Decodificador {
    buf: Vec<u8>,
    pos: usize,
}

impl Decodificador {
    pub fn empurrar(&mut self, bytes: &[u8]) {
        if self.pos > 0 && self.pos >= self.buf.len() / 2 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// `Ok(None)` quando falta byte. Depois de `Err` a conexao deve ser fechada.
    pub fn proximo(&mut self) -> Result<Option<Quadro>, ErroProto> {
        let disp = &self.buf[self.pos..];
        if disp.len() < CABECALHO {
            return Ok(None);
        }
        let len = u32::from_le_bytes(disp[5..9].try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return Err(ErroProto::Grande(len));
        }
        if disp.len() < CABECALHO + len {
            return Ok(None);
        }
        let q = Quadro {
            tipo: disp[0],
            terminal: u32::from_le_bytes(disp[1..5].try_into().unwrap()),
            payload: disp[CABECALHO..CABECALHO + len].to_vec(),
        };
        self.pos += CABECALHO + len;
        Ok(Some(q))
    }

    /// Bytes recebidos e ainda nao consumidos.
    pub fn pendentes(&self) -> usize {
        self.buf.len() - self.pos
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloJson {
    pub versao: u32,
}

/// Pedido de novo terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoSpawn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comando: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    pub colunas: u16,
    pub linhas: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WelcomeJson {
    pub versao: u32,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnedJson {
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codigo: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sinal: Option<String>,
}

/// Linha da lista de terminais. `inicio` e `fim` sao offsets absolutos da cauda guardada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InfoTerminal {
    pub terminal: u32,
    pub pid: u32,
    pub vivo: bool,
    pub colunas: u16,
    pub linhas: u16,
    pub inicio: u64,
    pub fim: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundJson {
    pub pgid: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErroJson {
    pub mensagem: String,
}

fn json<T: Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).expect("serializar estrutura simples nunca falha")
}

fn de_json<T: for<'a> Deserialize<'a>>(payload: &[u8]) -> Result<T, ErroProto> {
    serde_json::from_slice(payload).or_else(|e| invalido(format!("json: {e}")))
}

fn exigir_vazio(q: &Quadro) -> Result<(), ErroProto> {
    if q.payload.is_empty() {
        Ok(())
    } else {
        invalido(format!("tipo {} nao leva payload", q.tipo))
    }
}

/// Mensagem do daemon para o holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comando {
    Hello {
        versao: u32,
    },
    Spawn(PedidoSpawn),
    Input(Vec<u8>),
    Resize {
        colunas: u16,
        linhas: u16,
    },
    /// Sinal 15 (TERM) ou 9 (KILL).
    Kill {
        sinal: u8,
    },
    List,
    /// Comeca a mandar saida a partir deste offset absoluto.
    Attach {
        offset: u64,
    },
    Foreground,
    Remover,
}

impl Comando {
    pub fn codificar(&self, terminal: u32) -> Vec<u8> {
        match self {
            Comando::Hello { versao } => {
                codificar(tipo::HELLO, terminal, &json(&HelloJson { versao: *versao }))
            }
            Comando::Spawn(p) => codificar(tipo::SPAWN, terminal, &json(p)),
            Comando::Input(b) => codificar(tipo::INPUT, terminal, b),
            Comando::Resize { colunas, linhas } => {
                let mut p = Vec::with_capacity(4);
                p.extend_from_slice(&colunas.to_le_bytes());
                p.extend_from_slice(&linhas.to_le_bytes());
                codificar(tipo::RESIZE, terminal, &p)
            }
            Comando::Kill { sinal } => codificar(tipo::KILL, terminal, &[*sinal]),
            Comando::List => codificar(tipo::LIST, terminal, &[]),
            Comando::Attach { offset } => codificar(tipo::ATTACH, terminal, &offset.to_le_bytes()),
            Comando::Foreground => codificar(tipo::FOREGROUND, terminal, &[]),
            Comando::Remover => codificar(tipo::REMOVER, terminal, &[]),
        }
    }

    pub fn de_quadro(q: &Quadro) -> Result<Self, ErroProto> {
        match q.tipo {
            tipo::HELLO => Ok(Comando::Hello {
                versao: de_json::<HelloJson>(&q.payload)?.versao,
            }),
            tipo::SPAWN => Ok(Comando::Spawn(de_json(&q.payload)?)),
            tipo::INPUT => Ok(Comando::Input(q.payload.clone())),
            tipo::RESIZE => match q.payload[..] {
                [a, b, c, d] => Ok(Comando::Resize {
                    colunas: u16::from_le_bytes([a, b]),
                    linhas: u16::from_le_bytes([c, d]),
                }),
                _ => invalido("RESIZE pede 4 bytes"),
            },
            tipo::KILL => match q.payload[..] {
                [s @ (9 | 15)] => Ok(Comando::Kill { sinal: s }),
                _ => invalido("KILL pede 1 byte: 9 ou 15"),
            },
            tipo::LIST => exigir_vazio(q).map(|_| Comando::List),
            tipo::ATTACH => match <[u8; 8]>::try_from(&q.payload[..]) {
                Ok(b) => Ok(Comando::Attach {
                    offset: u64::from_le_bytes(b),
                }),
                Err(_) => invalido("ATTACH pede 8 bytes"),
            },
            tipo::FOREGROUND => exigir_vazio(q).map(|_| Comando::Foreground),
            tipo::REMOVER => exigir_vazio(q).map(|_| Comando::Remover),
            outro => invalido(format!("tipo de comando desconhecido: {outro}")),
        }
    }
}

/// Mensagem do holder para o daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evento {
    Welcome {
        versao: u32,
        pid: u32,
    },
    Spawned {
        pid: u32,
    },
    Output {
        offset: u64,
        dados: Vec<u8>,
    },
    Exit {
        codigo: Option<i32>,
        sinal: Option<String>,
    },
    Lista(Vec<InfoTerminal>),
    ForegroundIs {
        pgid: Option<i32>,
    },
    Erro {
        mensagem: String,
    },
}

impl Evento {
    pub fn codificar(&self, terminal: u32) -> Vec<u8> {
        match self {
            Evento::Welcome { versao, pid } => codificar(
                tipo::WELCOME,
                terminal,
                &json(&WelcomeJson {
                    versao: *versao,
                    pid: *pid,
                }),
            ),
            Evento::Spawned { pid } => {
                codificar(tipo::SPAWNED, terminal, &json(&SpawnedJson { pid: *pid }))
            }
            Evento::Output { offset, dados } => {
                let mut p = Vec::with_capacity(8 + dados.len());
                p.extend_from_slice(&offset.to_le_bytes());
                p.extend_from_slice(dados);
                codificar(tipo::OUTPUT, terminal, &p)
            }
            Evento::Exit { codigo, sinal } => codificar(
                tipo::EXIT,
                terminal,
                &json(&ExitJson {
                    codigo: *codigo,
                    sinal: sinal.clone(),
                }),
            ),
            Evento::Lista(v) => codificar(tipo::LISTA, terminal, &json(v)),
            Evento::ForegroundIs { pgid } => codificar(
                tipo::FOREGROUND_IS,
                terminal,
                &json(&ForegroundJson { pgid: *pgid }),
            ),
            Evento::Erro { mensagem } => codificar(
                tipo::ERRO,
                terminal,
                &json(&ErroJson {
                    mensagem: mensagem.clone(),
                }),
            ),
        }
    }

    pub fn de_quadro(q: &Quadro) -> Result<Self, ErroProto> {
        match q.tipo {
            tipo::WELCOME => {
                let w: WelcomeJson = de_json(&q.payload)?;
                Ok(Evento::Welcome {
                    versao: w.versao,
                    pid: w.pid,
                })
            }
            tipo::SPAWNED => Ok(Evento::Spawned {
                pid: de_json::<SpawnedJson>(&q.payload)?.pid,
            }),
            tipo::OUTPUT => {
                if q.payload.len() < 8 {
                    return invalido("OUTPUT pede ao menos 8 bytes");
                }
                Ok(Evento::Output {
                    offset: u64::from_le_bytes(q.payload[..8].try_into().unwrap()),
                    dados: q.payload[8..].to_vec(),
                })
            }
            tipo::EXIT => {
                let e: ExitJson = de_json(&q.payload)?;
                Ok(Evento::Exit {
                    codigo: e.codigo,
                    sinal: e.sinal,
                })
            }
            tipo::LISTA => Ok(Evento::Lista(de_json(&q.payload)?)),
            tipo::FOREGROUND_IS => Ok(Evento::ForegroundIs {
                pgid: de_json::<ForegroundJson>(&q.payload)?.pgid,
            }),
            tipo::ERRO => Ok(Evento::Erro {
                mensagem: de_json::<ErroJson>(&q.payload)?.mensagem,
            }),
            outro => invalido(format!("tipo de evento desconhecido: {outro}")),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn todos_comandos() -> Vec<(u32, Comando)> {
        vec![
            (0, Comando::Hello { versao: VERSAO }),
            (
                0,
                Comando::Spawn(PedidoSpawn {
                    comando: Some(vec!["sh".into(), "-c".into(), "echo oi".into()]),
                    cwd: Some("/tmp".into()),
                    env: Some(BTreeMap::from([("A".to_string(), "b".to_string())])),
                    colunas: 80,
                    linhas: 24,
                }),
            ),
            (
                0,
                Comando::Spawn(PedidoSpawn {
                    comando: None,
                    cwd: None,
                    env: None,
                    colunas: 1,
                    linhas: 1,
                }),
            ),
            (7, Comando::Input(b"ls\r".to_vec())),
            (7, Comando::Input(Vec::new())),
            (
                7,
                Comando::Resize {
                    colunas: 120,
                    linhas: 40,
                },
            ),
            (7, Comando::Kill { sinal: 15 }),
            (7, Comando::Kill { sinal: 9 }),
            (0, Comando::List),
            (
                7,
                Comando::Attach {
                    offset: u64::MAX - 3,
                },
            ),
            (7, Comando::Foreground),
            (7, Comando::Remover),
        ]
    }

    fn todos_eventos() -> Vec<(u32, Evento)> {
        vec![
            (
                0,
                Evento::Welcome {
                    versao: VERSAO,
                    pid: 42,
                },
            ),
            (3, Evento::Spawned { pid: 1234 }),
            (
                3,
                Evento::Output {
                    offset: 1 << 40,
                    dados: vec![0, 255, 10],
                },
            ),
            (
                3,
                Evento::Output {
                    offset: 0,
                    dados: Vec::new(),
                },
            ),
            (
                3,
                Evento::Exit {
                    codigo: Some(3),
                    sinal: None,
                },
            ),
            (
                3,
                Evento::Exit {
                    codigo: None,
                    sinal: Some("Terminated".into()),
                },
            ),
            (
                0,
                Evento::Lista(vec![InfoTerminal {
                    terminal: 1,
                    pid: 9,
                    vivo: true,
                    colunas: 80,
                    linhas: 24,
                    inicio: 10,
                    fim: 99,
                }]),
            ),
            (0, Evento::Lista(Vec::new())),
            (3, Evento::ForegroundIs { pgid: Some(77) }),
            (3, Evento::ForegroundIs { pgid: None }),
            (
                3,
                Evento::Erro {
                    mensagem: "falhou".into(),
                },
            ),
        ]
    }

    fn decodificar_um(bytes: &[u8]) -> Quadro {
        let mut d = Decodificador::default();
        d.empurrar(bytes);
        let q = d.proximo().unwrap().expect("quadro completo");
        assert_eq!(d.pendentes(), 0, "sobrou byte apos o quadro");
        q
    }

    #[test]
    fn ida_e_volta_de_cada_comando() {
        for (terminal, c) in todos_comandos() {
            let q = decodificar_um(&c.codificar(terminal));
            assert_eq!(q.terminal, terminal, "{c:?}");
            assert_eq!(Comando::de_quadro(&q).unwrap(), c);
        }
    }

    #[test]
    fn ida_e_volta_de_cada_evento() {
        for (terminal, e) in todos_eventos() {
            let q = decodificar_um(&e.codificar(terminal));
            assert_eq!(q.terminal, terminal, "{e:?}");
            assert_eq!(Evento::de_quadro(&q).unwrap(), e);
        }
    }

    #[test]
    fn truncamento_em_cada_byte_pede_mais_dados() {
        let mut todos: Vec<Vec<u8>> = todos_comandos()
            .iter()
            .map(|(t, c)| c.codificar(*t))
            .collect();
        todos.extend(todos_eventos().iter().map(|(t, e)| e.codificar(*t)));
        for bytes in todos {
            for corte in 0..bytes.len() {
                let mut d = Decodificador::default();
                d.empurrar(&bytes[..corte]);
                assert_eq!(
                    d.proximo(),
                    Ok(None),
                    "corte em {corte} de {} deveria pedir mais bytes",
                    bytes.len()
                );
                // Entregar o resto completa o quadro.
                d.empurrar(&bytes[corte..]);
                assert!(d.proximo().unwrap().is_some(), "corte {corte}");
            }
        }
    }

    #[test]
    fn varios_quadros_colados_e_byte_a_byte() {
        let mut fluxo = Vec::new();
        let comandos = todos_comandos();
        for (t, c) in &comandos {
            fluxo.extend(c.codificar(*t));
        }
        let mut d = Decodificador::default();
        let mut vistos = Vec::new();
        for b in &fluxo {
            d.empurrar(std::slice::from_ref(b));
            while let Some(q) = d.proximo().unwrap() {
                vistos.push(Comando::de_quadro(&q).unwrap());
            }
        }
        let esperados: Vec<Comando> = comandos.into_iter().map(|(_, c)| c).collect();
        assert_eq!(vistos, esperados);
    }

    #[test]
    fn len_gigante_e_recusado_sem_alocar() {
        let mut cab = vec![tipo::INPUT];
        cab.extend_from_slice(&1u32.to_le_bytes());
        cab.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut d = Decodificador::default();
        d.empurrar(&cab);
        assert_eq!(d.proximo(), Err(ErroProto::Grande(u32::MAX as usize)));
        // O buffer interno guarda so o cabecalho recebido.
        assert_eq!(d.pendentes(), CABECALHO);

        // Exatamente no limite ainda e aceito como "falta byte"; um acima e recusado.
        let mut ok = vec![tipo::INPUT, 0, 0, 0, 0];
        ok.extend_from_slice(&(MAX_PAYLOAD as u32).to_le_bytes());
        let mut d = Decodificador::default();
        d.empurrar(&ok);
        assert_eq!(d.proximo(), Ok(None));
        let mut acima = vec![tipo::INPUT, 0, 0, 0, 0];
        acima.extend_from_slice(&(MAX_PAYLOAD as u32 + 1).to_le_bytes());
        let mut d = Decodificador::default();
        d.empurrar(&acima);
        assert!(matches!(d.proximo(), Err(ErroProto::Grande(_))));
    }

    #[test]
    fn payloads_invalidos_sao_recusados() {
        let q = |t: u8, p: &[u8]| Quadro {
            tipo: t,
            terminal: 0,
            payload: p.to_vec(),
        };
        assert!(Comando::de_quadro(&q(tipo::RESIZE, &[1, 2, 3])).is_err());
        assert!(Comando::de_quadro(&q(tipo::KILL, &[1])).is_err());
        assert!(Comando::de_quadro(&q(tipo::KILL, &[])).is_err());
        assert!(Comando::de_quadro(&q(tipo::ATTACH, &[0; 7])).is_err());
        assert!(Comando::de_quadro(&q(tipo::LIST, &[0])).is_err());
        assert!(Comando::de_quadro(&q(tipo::HELLO, b"nao e json")).is_err());
        assert!(Comando::de_quadro(&q(tipo::SPAWN, b"{}")).is_err());
        assert!(Comando::de_quadro(&q(200, &[])).is_err());
        assert!(Evento::de_quadro(&q(tipo::OUTPUT, &[0; 7])).is_err());
        assert!(Evento::de_quadro(&q(tipo::LISTA, b"{}")).is_err());
        assert!(Evento::de_quadro(&q(1, &[])).is_err());
    }

    /// Gerador xorshift determinista (sem dependencia externa).
    struct Sorteio(u64);
    impl Sorteio {
        fn proximo(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn fuzz_de_entrada_hostil_nunca_da_panico() {
        let mut s = Sorteio(0x9E37_79B9_7F4A_7C15);
        for rodada in 0..20_000 {
            let n = (s.proximo() % 64) as usize;
            let mut bytes: Vec<u8> = (0..n).map(|_| s.proximo() as u8).collect();
            // Metade das rodadas comeca com um cabecalho plausivel para chegar ao interpretador.
            if rodada % 2 == 0 && bytes.len() >= CABECALHO {
                bytes[0] = [
                    1u8, 2, 3, 4, 5, 6, 7, 8, 9, 101, 102, 104, 105, 106, 108, 109,
                ][(s.proximo() % 16) as usize];
                let len = (bytes.len() - CABECALHO) as u32;
                bytes[5..9].copy_from_slice(&len.to_le_bytes());
            }
            let mut d = Decodificador::default();
            // Empurra em pedacos de tamanho variavel.
            let mut i = 0;
            while i < bytes.len() {
                let passo = 1 + (s.proximo() % 16) as usize;
                let fim = (i + passo).min(bytes.len());
                d.empurrar(&bytes[i..fim]);
                i = fim;
                loop {
                    match d.proximo() {
                        Ok(Some(q)) => {
                            let _ = Comando::de_quadro(&q);
                            let _ = Evento::de_quadro(&q);
                        }
                        Ok(None) => break,
                        Err(_) => {
                            i = bytes.len();
                            break;
                        }
                    }
                }
            }
        }
    }
}

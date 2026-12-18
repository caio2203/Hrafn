//! Canal de `terminal.attach`: recebe SNAPSHOT e DATA repondo credito sozinho, envia entrada e resize.

use crate::conexao::Nucleo;
use hrafn_proto::quadro::{self, Quadro, CLOSE, CREDIT, DATA, RESIZE, SNAPSHOT, TAMANHO};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// O que o daemon manda em um canal de terminal, ja decodificado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventoAnexo {
    /// Repintura: reinicia a tela de quem exibe. `saida_seq` e a posicao na saida do terminal.
    Snapshot { saida_seq: u64, bytes: Vec<u8> },
    /// Bytes crus do PTY.
    Dados(Vec<u8>),
    /// Tamanho do PTY e se este anexo e o lider.
    Tamanho {
        colunas: u16,
        linhas: u16,
        lider: bool,
    },
    /// O daemon fechou o canal (por exemplo `{ "motivo": "saiu" }`).
    Fim { motivo: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recebido {
    Evento(EventoAnexo),
    Timeout,
    /// O canal acabou sem `CLOSE` do daemon: fechamos nos, ou a conexao caiu.
    Encerrado,
}

pub struct Anexo {
    nucleo: Arc<Nucleo>,
    rx: Mutex<Receiver<Quadro>>,
    pub canal: u32,
    /// Valores da resposta do `terminal.attach`.
    pub lider: bool,
    pub colunas: u16,
    pub linhas: u16,
    tamanho: Mutex<(u16, u16, bool)>,
    fechado: AtomicBool,
}

/// Traduz um quadro de canal. `None` para tipos que o cliente nao conhece ou corpo invalido:
/// a v0 manda ignorar (secao 2 do protocolo).
pub(crate) fn decodificar(q: &Quadro) -> Option<EventoAnexo> {
    match q.tipo {
        DATA => Some(EventoAnexo::Dados(q.corpo.clone())),
        SNAPSHOT => {
            let (saida_seq, bytes) = quadro::ler_snapshot(&q.corpo)?;
            Some(EventoAnexo::Snapshot {
                saida_seq,
                bytes: bytes.to_vec(),
            })
        }
        TAMANHO => {
            let (colunas, linhas) = quadro::ler_dimensoes(&q.corpo)?;
            let lider = q.corpo.get(4).is_some_and(|f| f & 1 == 1);
            Some(EventoAnexo::Tamanho {
                colunas,
                linhas,
                lider,
            })
        }
        CLOSE => {
            let motivo = serde_json::from_slice::<serde_json::Value>(&q.corpo)
                .ok()
                .and_then(|v| v["motivo"].as_str().map(str::to_string));
            Some(EventoAnexo::Fim { motivo })
        }
        _ => None,
    }
}

impl Anexo {
    pub(crate) fn novo(
        nucleo: Arc<Nucleo>,
        rx: Receiver<Quadro>,
        canal: u32,
        lider: bool,
        colunas: u16,
        linhas: u16,
    ) -> Self {
        Self {
            nucleo,
            rx: Mutex::new(rx),
            canal,
            lider,
            colunas,
            linhas,
            tamanho: Mutex::new((colunas, linhas, lider)),
            fechado: AtomicBool::new(false),
        }
    }

    /// Ultimo `TAMANHO` recebido (colunas, linhas, lider); comeca com a resposta do attach.
    pub fn tamanho(&self) -> (u16, u16, bool) {
        *self.tamanho.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Espera o proximo evento do canal por ate `prazo`. SNAPSHOT e DATA gastam a janela de credito
    /// do daemon: o `CREDIT` correspondente sai aqui, ao consumir, para a saida grande nao travar.
    pub fn receber(&self, prazo: Duration) -> Recebido {
        let rx = self.rx.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            let q = match rx.recv_timeout(prazo) {
                Ok(q) => q,
                Err(RecvTimeoutError::Timeout) => return Recebido::Timeout,
                Err(RecvTimeoutError::Disconnected) => return Recebido::Encerrado,
            };
            let Some(ev) = decodificar(&q) else { continue };
            match &ev {
                EventoAnexo::Snapshot { .. } | EventoAnexo::Dados(_) => {
                    let _ = self.nucleo.escrever(
                        self.canal,
                        CREDIT,
                        &quadro::corpo_credito(q.corpo.len() as u32),
                    );
                }
                EventoAnexo::Tamanho {
                    colunas,
                    linhas,
                    lider,
                } => {
                    *self.tamanho.lock().unwrap_or_else(|p| p.into_inner()) =
                        (*colunas, *linhas, *lider);
                }
                EventoAnexo::Fim { .. } => {}
            }
            return Recebido::Evento(ev);
        }
    }

    /// Bloqueia ate o proximo evento; `None` quando o canal acabou.
    pub fn proximo(&self) -> Option<EventoAnexo> {
        loop {
            match self.receber(Duration::from_secs(3600)) {
                Recebido::Evento(e) => return Some(e),
                Recebido::Timeout => {}
                Recebido::Encerrado => return None,
            }
        }
    }

    /// Entrada do usuario para o PTY (quadros `DATA` do cliente para o daemon).
    pub fn enviar_entrada(&self, bytes: &[u8]) -> std::io::Result<()> {
        for parte in bytes.chunks(64 * 1024) {
            self.nucleo.escrever(self.canal, DATA, parte)?;
        }
        Ok(())
    }

    /// Quadro `RESIZE`. So tem efeito se este anexo e o lider.
    pub fn redimensionar(&self, colunas: u16, linhas: u16) -> std::io::Result<()> {
        self.nucleo
            .escrever(self.canal, RESIZE, &quadro::corpo_resize(colunas, linhas))
    }

    /// Manda `CLOSE` e solta o canal. Pode ser chamado mais de uma vez.
    pub fn fechar(&self) {
        if self.fechado.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.nucleo.escrever(self.canal, CLOSE, &[]);
        self.nucleo.soltar_canal(self.canal);
    }
}

impl Drop for Anexo {
    fn drop(&mut self) {
        self.fechar();
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn q(tipo: u8, corpo: &[u8]) -> Quadro {
        Quadro {
            canal: 1,
            tipo,
            corpo: corpo.to_vec(),
        }
    }

    #[test]
    fn decodifica_os_tipos_do_canal() {
        assert_eq!(
            decodificar(&q(DATA, b"abc")),
            Some(EventoAnexo::Dados(b"abc".to_vec()))
        );
        let snap = quadro::corpo_snapshot(42, b"xyz");
        assert_eq!(
            decodificar(&q(SNAPSHOT, &snap)),
            Some(EventoAnexo::Snapshot {
                saida_seq: 42,
                bytes: b"xyz".to_vec()
            })
        );
        assert_eq!(
            decodificar(&q(TAMANHO, &quadro::corpo_tamanho(100, 30, true))),
            Some(EventoAnexo::Tamanho {
                colunas: 100,
                linhas: 30,
                lider: true
            })
        );
        assert_eq!(
            decodificar(&q(CLOSE, br#"{"motivo":"saiu"}"#)),
            Some(EventoAnexo::Fim {
                motivo: Some("saiu".into())
            })
        );
        assert_eq!(
            decodificar(&q(CLOSE, b"")),
            Some(EventoAnexo::Fim { motivo: None })
        );
    }

    #[test]
    fn ignora_tipo_desconhecido_e_corpo_invalido() {
        assert_eq!(decodificar(&q(99, b"x")), None);
        assert_eq!(decodificar(&q(SNAPSHOT, b"curto")), None);
        // Dimensoes fora de 1..=1000 sao ignoradas (secao 2 do protocolo).
        assert_eq!(
            decodificar(&q(TAMANHO, &quadro::corpo_tamanho(0, 30, true))),
            None
        );
    }
}

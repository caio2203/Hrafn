//! Apoio dos testes de integracao do hrafn-client: ambiente temporario, binarios reais do
//! daemon e do holder, e limpeza dos processos.
//!
//! Os binarios de outra crate nao aparecem em `CARGO_BIN_EXE_*`; `binarios` roda
//! `cargo build -p hrafnd -p hrafn-holder --message-format=json` uma vez por processo de teste e
//! le os caminhos dos executaveis na saida (funciona qualquer que seja o diretorio de destino).
#![allow(dead_code)]

use hrafn_client::{Anexo, Cliente, Configuracao, EventoAnexo, OpcoesRun, Recebido};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub struct Binarios {
    pub hrafnd: PathBuf,
    pub holder: PathBuf,
}

pub fn binarios() -> &'static Binarios {
    static B: OnceLock<Binarios> = OnceLock::new();
    B.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let saida = Command::new(cargo)
            .args([
                "build",
                "-p",
                "hrafnd",
                "-p",
                "hrafn-holder",
                "--message-format=json",
            ])
            .stderr(std::process::Stdio::inherit())
            .output()
            .expect("rodar cargo build");
        assert!(saida.status.success(), "cargo build falhou");
        let (mut hrafnd, mut holder) = (None, None);
        for linha in String::from_utf8_lossy(&saida.stdout).lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(linha) else {
                continue;
            };
            let Some(exe) = v["executable"].as_str() else {
                continue;
            };
            match v["target"]["name"].as_str() {
                Some("hrafnd") => hrafnd = Some(PathBuf::from(exe)),
                Some("hrafn-holder") => holder = Some(PathBuf::from(exe)),
                _ => {}
            }
        }
        Binarios {
            hrafnd: hrafnd.expect("executavel do hrafnd"),
            holder: holder.expect("executavel do hrafn-holder"),
        }
    })
}

/// Raiz temporaria; o diretorio de execucao e `raiz/d` e nao existe de inicio.
/// Ao soltar, mata tudo que foi iniciado com a raiz na linha de comando (daemon e holder).
pub struct Ambiente {
    pub raiz: PathBuf,
}

impl Ambiente {
    pub fn novo() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let raiz = std::env::temp_dir().join(format!(
            "hc-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&raiz);
        std::fs::create_dir_all(&raiz).unwrap();
        Self { raiz }
    }

    pub fn dir(&self) -> PathBuf {
        self.raiz.join("d")
    }

    pub fn config(&self) -> Configuracao {
        let b = binarios();
        Configuracao {
            dir: Some(self.dir()),
            hrafnd: Some(b.hrafnd.clone()),
            env: vec![("HRAFN_HOLDER".into(), b.holder.display().to_string())],
            nome_cliente: "teste".into(),
            ..Default::default()
        }
    }

    pub fn conectar(&self) -> Cliente {
        Cliente::conectar_com(&self.config()).expect("conectar ao hrafnd")
    }
}

impl Drop for Ambiente {
    fn drop(&mut self) {
        let _ = Command::new("pkill")
            .args(["-9", "-f", "--"])
            // A barra final evita casar "hc-1" com "hc-10" (outro ambiente do mesmo processo).
            .arg(format!("{}/", self.raiz.display()))
            .status();
        let _ = std::fs::remove_dir_all(&self.raiz);
    }
}

pub fn opcoes_sh(script: &str) -> OpcoesRun {
    OpcoesRun {
        comando: vec!["sh".into(), "-c".into(), script.into()],
        ..Default::default()
    }
}

/// `run` tolerando falta de recurso de PTY (-32006) por ate 15 s.
pub fn run(c: &Cliente, o: &OpcoesRun) -> String {
    let fim = Instant::now() + Duration::from_secs(15);
    loop {
        match c.run(o) {
            Ok((id, _)) => return id,
            Err(e) => {
                assert!(
                    e.code == -32006 && Instant::now() < fim,
                    "terminal.run falhou: {e:?}"
                );
                sleep(Duration::from_millis(200));
            }
        }
    }
}

pub fn esperar_texto(c: &Cliente, terminal: &str, trecho: &str) -> String {
    let fim = Instant::now() + Duration::from_secs(30);
    loop {
        let t = c.read(terminal, false).expect("read").texto;
        if t.contains(trecho) {
            return t;
        }
        assert!(Instant::now() < fim, "{trecho:?} nao apareceu; tela:\n{t}");
        sleep(Duration::from_millis(50));
    }
}

/// Recebe eventos do anexo ate o acumulado de DATA e SNAPSHOT conter `trecho` (ou 30 s).
/// Devolve todos os eventos recebidos e o texto acumulado.
pub fn receber_ate(a: &Anexo, trecho: &str) -> (Vec<EventoAnexo>, Vec<u8>) {
    let fim = Instant::now() + Duration::from_secs(30);
    let (mut evs, mut acc) = (Vec::new(), Vec::new());
    let alvo = trecho.as_bytes();
    while Instant::now() < fim {
        match a.receber(Duration::from_millis(200)) {
            Recebido::Evento(e) => {
                // So procura na emenda e no pedaco novo: reprocurar tudo seria quadratico.
                let mut achou = false;
                if let EventoAnexo::Snapshot { bytes, .. } | EventoAnexo::Dados(bytes) = &e {
                    let ini = acc.len().saturating_sub(alvo.len());
                    acc.extend_from_slice(bytes);
                    achou = acc[ini..].windows(alvo.len()).any(|w| w == alvo);
                }
                let fecha = matches!(e, EventoAnexo::Fim { .. });
                evs.push(e);
                if achou || fecha {
                    return (evs, acc);
                }
            }
            Recebido::Timeout => {}
            Recebido::Encerrado => break,
        }
    }
    (evs, acc)
}

pub fn contem(acc: &[u8], trecho: &str) -> bool {
    acc.windows(trecho.len()).any(|w| w == trecho.as_bytes())
}

pub fn _usa(_: &Path) {}

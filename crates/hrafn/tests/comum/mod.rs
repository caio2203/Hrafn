//! Apoio dos testes da CLI: ambiente temporario, binarios reais do daemon e do holder, e limpeza.
//!
//! Os binarios de outra crate nao aparecem em `CARGO_BIN_EXE_*`; `binarios` roda
//! `cargo build -p hrafnd -p hrafn-holder --message-format=json` uma vez por processo de teste e
//! le os caminhos dos executaveis na saida.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const HRAFN: &str = env!("CARGO_BIN_EXE_hrafn");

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
            .stderr(Stdio::inherit())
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

/// Raiz temporaria; o diretorio de execucao e `raiz/d` e nao existe de inicio: o primeiro
/// comando da CLI sobe o daemon. Ao soltar, mata tudo que tem a raiz na linha de comando.
pub struct Ambiente {
    pub raiz: PathBuf,
}

impl Ambiente {
    pub fn novo() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let raiz = std::env::temp_dir().join(format!(
            "hx-{}-{}",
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

    /// Variaveis de ambiente que apontam a CLI para este daemon e para os binarios reais.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        let b = binarios();
        vec![
            ("HRAFN_DIR", self.dir().display().to_string()),
            ("HRAFN_HRAFND", b.hrafnd.display().to_string()),
            ("HRAFN_HOLDER", b.holder.display().to_string()),
        ]
    }

    pub fn comando(&self, args: &[&str]) -> Command {
        let mut c = Command::new(HRAFN);
        c.args(args).envs(self.env());
        c
    }

    pub fn hrafn(&self, args: &[&str]) -> Output {
        self.comando(args)
            .stdin(Stdio::null())
            .output()
            .expect("rodar hrafn")
    }

    /// Roda e exige codigo 0; devolve a saida padrao sem o fim de linha.
    pub fn ok(&self, args: &[&str]) -> String {
        let o = self.hrafn(args);
        assert!(
            o.status.success(),
            "hrafn {args:?} falhou: {:?}\nstderr: {}",
            o.status,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim_end().to_string()
    }

    /// `hrafn run` tolerando falta de recurso de PTY por ate 15 s. Devolve o id.
    pub fn run(&self, comando: &[&str]) -> String {
        let fim = Instant::now() + Duration::from_secs(15);
        loop {
            let mut args = vec!["run", "--"];
            args.extend_from_slice(comando);
            let o = self.hrafn(&args);
            if o.status.success() {
                return String::from_utf8_lossy(&o.stdout).trim().to_string();
            }
            let e = String::from_utf8_lossy(&o.stderr).to_string();
            assert!(
                e.contains("recusou criar") && Instant::now() < fim,
                "hrafn run falhou: {e}"
            );
            sleep(Duration::from_millis(200));
        }
    }

    pub fn sh(&self, script: &str) -> String {
        self.run(&["sh", "-c", script])
    }

    /// Espera `trecho` aparecer no `hrafn read` por ate 30 s.
    pub fn esperar_texto(&self, terminal: &str, trecho: &str) -> String {
        let fim = Instant::now() + Duration::from_secs(30);
        loop {
            let t = self.ok(&["read", terminal]);
            if t.contains(trecho) {
                return t;
            }
            assert!(Instant::now() < fim, "{trecho:?} nao apareceu; tela:\n{t}");
            sleep(Duration::from_millis(100));
        }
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

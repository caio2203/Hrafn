//! Binario da Fase 0: abre um programa (por padrao o shell) num PTY, passa a saida pelo
//! emulador e imprime a grade como texto.
//!
//! Uso: fase0 [--colunas N] [--linhas N] [--silencio-ms N] [--limite-s N] [-- comando args...]
//!
//! Le a saida ate o programa terminar ou ate ficar `silencio-ms` sem saida nova (o que vale
//! para um shell interativo, que nunca termina sozinho). Entao imprime a grade e encerra o
//! programa. `limite-s` e o teto de tempo total.

use hrafn_emu::{Emulador, GhosttyEmu};
use hrafn_holder::Pty;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// O que a thread leitora conta para o laco principal.
enum Evento {
    Dados(Vec<u8>),
    /// Fim de arquivo: o programa terminou.
    Fim,
    /// Erro de leitura que nao e fim de arquivo.
    Falha(String),
}

struct Opcoes {
    colunas: u16,
    linhas: u16,
    silencio: Duration,
    limite: Duration,
    comando: Option<Vec<String>>,
}

fn ler_numero<T: std::str::FromStr>(
    args: &mut impl Iterator<Item = String>,
    nome: &str,
) -> Result<T, String> {
    let valor = args.next().ok_or(format!("falta o valor de {nome}"))?;
    valor
        .parse()
        .map_err(|_| format!("valor invalido para {nome}: {valor}"))
}

fn ler_opcoes(mut args: impl Iterator<Item = String>) -> Result<Opcoes, String> {
    let mut op = Opcoes {
        colunas: 80,
        linhas: 24,
        silencio: Duration::from_millis(500),
        limite: Duration::from_secs(10),
        comando: None,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--colunas" => op.colunas = ler_numero(&mut args, "--colunas")?,
            "--linhas" => op.linhas = ler_numero(&mut args, "--linhas")?,
            "--silencio-ms" => {
                op.silencio = Duration::from_millis(ler_numero(&mut args, "--silencio-ms")?)
            }
            "--limite-s" => op.limite = Duration::from_secs(ler_numero(&mut args, "--limite-s")?),
            "--" => {
                let resto: Vec<String> = args.by_ref().collect();
                if !resto.is_empty() {
                    op.comando = Some(resto);
                }
            }
            outro => return Err(format!("argumento desconhecido: {outro}")),
        }
    }
    if op.colunas == 0 || op.linhas == 0 {
        return Err("colunas e linhas devem ser maiores que zero".into());
    }
    Ok(op)
}

fn executar(op: &Opcoes) -> Result<(), String> {
    let mut pty =
        Pty::abrir(op.comando.as_deref(), op.colunas, op.linhas).map_err(|e| e.to_string())?;
    let mut leitor = pty.leitor().map_err(|e| e.to_string())?;
    let mut emu = GhosttyEmu::novo(op.colunas, op.linhas).map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel::<Evento>();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            let evento = match leitor.read(&mut buf) {
                Ok(0) => Evento::Fim,
                Ok(n) => Evento::Dados(buf[..n].to_vec()),
                Err(e) => Evento::Falha(e.to_string()),
            };
            let ultimo = !matches!(evento, Evento::Dados(_));
            if tx.send(evento).is_err() || ultimo {
                break;
            }
        }
    });

    let inicio = Instant::now();
    let mut recebeu_saida = false;
    let mut terminou = false;
    loop {
        let restante = op.limite.saturating_sub(inicio.elapsed());
        if restante.is_zero() {
            break;
        }
        // Antes da primeira saida espera ate o limite; depois so ate o silencio.
        let espera = if recebeu_saida {
            op.silencio.min(restante)
        } else {
            restante
        };
        match rx.recv_timeout(espera) {
            Ok(Evento::Dados(pedaco)) => {
                recebeu_saida = true;
                emu.alimentar(&pedaco);
                // Consultas do programa ao terminal (ex.: atributos) precisam de resposta.
                // Se o programa ja saiu, a escrita falha e isso nao deve perder a grade.
                for resposta in emu.respostas_pendentes() {
                    let _ = pty.escrever(&resposta);
                }
            }
            Ok(Evento::Fim) => {
                terminou = true;
                break;
            }
            Ok(Evento::Falha(motivo)) => {
                eprintln!("fase0: erro ao ler o PTY: {motivo}");
                break;
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }

    let grade = emu.ler_grade().map_err(|e| e.to_string())?;
    // Stdout fechado (ex.: `| head`) nao deve causar panico.
    let _ = writeln!(std::io::stdout(), "{}", grade.para_texto());

    if !terminou {
        // Nao terminou sozinho (shell interativo ou limite de tempo): encerra a forca.
        let _ = pty.matar();
    }
    let _ = pty.esperar();
    Ok(())
}

fn main() -> ExitCode {
    let resultado = ler_opcoes(std::env::args().skip(1)).and_then(|op| executar(&op));
    match resultado {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("fase0: {msg}");
            ExitCode::from(1)
        }
    }
}

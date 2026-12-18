//! Execucao dos comandos nao interativos.

use crate::cli::{Comando, Linha};
use crate::erros::{mensagem_conexao, mensagem_rpc};
use hrafn_client::{abrir_socket, Cliente, Configuracao, InfoTerminal, OpcoesRun};
use std::io::{Read, Write};

pub fn executar(linha: Linha) -> i32 {
    let cfg = Configuracao {
        dir: linha.dir,
        nome_cliente: "hrafn-cli".into(),
        ..Default::default()
    };
    match linha.comando {
        Comando::Ajuda => 0,
        Comando::Attach { terminal, chave } => crate::attach::executar(&cfg, &terminal, chave),
        Comando::Connect => connect(&cfg),
        outro => {
            let cliente = match Cliente::conectar_com(&cfg) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("hrafn: erro: {}", mensagem_conexao(&e));
                    return 1;
                }
            };
            simples(&cliente, outro)
        }
    }
}

fn simples(c: &Cliente, comando: Comando) -> i32 {
    let (res, terminal) = match comando {
        Comando::Run {
            colunas,
            linhas,
            cwd,
            rotulo,
            comando,
        } => {
            let o = OpcoesRun {
                comando,
                cwd,
                rotulo,
                colunas,
                linhas,
            };
            (
                c.run(&o).map(|(id, _)| {
                    println!("{id}");
                }),
                None,
            )
        }
        Comando::Ls => (c.ls().map(|l| imprimir_tabela(&l)), None),
        Comando::Send {
            terminal,
            texto,
            enter,
        } => {
            // Enter no teclado de um terminal e o byte CR.
            let texto = if enter { format!("{texto}\r") } else { texto };
            (c.send(&terminal, &texto), Some(terminal))
        }
        Comando::Read {
            terminal,
            historico,
        } => (
            c.read(&terminal, historico).map(|l| {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(l.texto.as_bytes());
                if !l.texto.ends_with('\n') {
                    let _ = out.write_all(b"\n");
                }
            }),
            Some(terminal),
        ),
        Comando::Kill { terminal } => (c.kill(&terminal, None), Some(terminal)),
        Comando::Ajuda | Comando::Connect | Comando::Attach { .. } => unreachable!(),
    };
    match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("hrafn: erro: {}", mensagem_rpc(&e, terminal.as_deref()));
            1
        }
    }
}

fn imprimir_tabela(lista: &[InfoTerminal]) {
    let estado = |t: &InfoTerminal| match (t.vivo, t.codigo_saida) {
        (true, _) => "vivo".to_string(),
        (false, Some(c)) => format!("saiu({c})"),
        (false, None) => "saiu".to_string(),
    };
    let linhas: Vec<[String; 5]> = lista
        .iter()
        .map(|t| {
            [
                t.id.clone(),
                estado(t),
                t.pid.to_string(),
                t.titulo.clone().unwrap_or_default(),
                t.processo.clone().unwrap_or_default(),
            ]
        })
        .collect();
    let cab = ["ID", "ESTADO", "PID", "TÍTULO", "PROCESSO"];
    let mut larg = cab.map(|c| c.chars().count());
    for l in &linhas {
        for (i, c) in l.iter().enumerate() {
            larg[i] = larg[i].max(c.chars().count());
        }
    }
    let fmt = |l: &[String]| {
        let mut s = String::new();
        for (i, c) in l.iter().enumerate() {
            if i == l.len() - 1 {
                s.push_str(c);
            } else {
                s.push_str(&format!("{c:<w$}  ", w = larg[i]));
            }
        }
        s.trim_end().to_string()
    };
    println!("{}", fmt(&cab.map(String::from)));
    for l in &linhas {
        println!("{}", fmt(l));
    }
}

/// Ponte de bytes entre stdin/stdout e o socket do daemon, sem reinterpretar nada.
fn connect(cfg: &Configuracao) -> i32 {
    let socket = match abrir_socket(cfg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("hrafn: erro: {}", mensagem_conexao(&e));
            return 1;
        }
    };
    let mut escrita = match socket.try_clone() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("hrafn: erro: {e}");
            return 1;
        }
    };
    // stdin -> socket. No fim da entrada, fecha so a escrita: o daemon encerra a conexao e a
    // leitura abaixo termina.
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        let mut stdin = std::io::stdin().lock();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if escrita.write_all(&buf[..n]).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = escrita.shutdown(std::net::Shutdown::Write);
    });
    // socket -> stdout.
    let mut leitura = socket;
    let mut out = std::io::stdout().lock();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match leitura.read(&mut buf) {
            Ok(0) => return 0,
            Ok(n) => {
                if out.write_all(&buf[..n]).and_then(|_| out.flush()).is_err() {
                    return 1;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return 1,
        }
    }
}

//! `hrafn`: CLI do Hrafn. Comandos nao interativos (`run`, `ls`, `send`, `read`, `kill`, `connect`)
//! e um `attach` simples que so repassa bytes. Depende so do `hrafn-client`.

mod attach;
mod cli;
mod comandos;
mod erros;
mod teclas;
mod tty;

use cli::{interpretar, Comando, AJUDA};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && (args[0] == "--version" || args[0] == "-V") {
        println!("hrafn {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let linha = match interpretar(args) {
        Ok(l) => l,
        Err(m) => {
            eprintln!("hrafn: erro: {m}");
            std::process::exit(1);
        }
    };
    if linha.comando == Comando::Ajuda {
        print!("{AJUDA}");
        return;
    }
    std::process::exit(comandos::executar(linha));
}

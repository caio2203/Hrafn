//! Binario `hrafnd`. Uso: `hrafnd [--dir <caminho>]` ou `hrafnd --version`.

use std::path::PathBuf;

fn main() {
    let mut dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" | "-V" => {
                println!("hrafnd {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--dir" => match args.next() {
                Some(d) => dir = Some(PathBuf::from(d)),
                None => {
                    eprintln!("hrafnd: --dir pede um caminho");
                    std::process::exit(2);
                }
            },
            outro => {
                eprintln!("hrafnd: argumento desconhecido: {outro}\nuso: hrafnd [--dir <caminho>]");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = hrafnd::executar(dir.as_deref()) {
        eprintln!("hrafnd: {e}");
        std::process::exit(1);
    }
}

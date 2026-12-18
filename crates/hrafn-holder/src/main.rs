//! Binario `hrafn-holder`: segura os PTYs e sobrevive ao daemon.
//! Uso: `hrafn-holder --socket <caminho>`.

#[cfg(unix)]
fn main() {
    let mut args = std::env::args().skip(1);
    let mut socket = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" | "-V" => {
                println!("hrafn-holder {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--socket" => socket = args.next(),
            outro => {
                eprintln!("hrafn-holder: argumento desconhecido: {outro}");
                std::process::exit(2);
            }
        }
    }
    let Some(socket) = socket else {
        eprintln!("uso: hrafn-holder --socket <caminho>");
        std::process::exit(2);
    };
    if let Err(e) = hrafn_holder::servidor::executar(std::path::Path::new(&socket)) {
        eprintln!("hrafn-holder: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("hrafn-holder: so ha suporte a Unix por enquanto");
    std::process::exit(1);
}

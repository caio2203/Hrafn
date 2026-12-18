//! Daemon do Hrafn (`hrafnd`): fala o protocolo v0 pelo socket Unix e mantem os terminais.
//!
//! Nesta fase: lock, adocao do holder, registro de terminais e os metodos `hello`,
//! `terminal.run`, `ls`, `kill`, `resize`, `send` e `read`, `eventos.assinar`, e `terminal.attach` e
//! `detach` com canais de terminal (creditos, snapshot, lider e observadores).
//!
//! ponytail: so threads e `std` (uma thread por conexao, uma de escrita dos canais por conexao com attach, uma por
//! emulador, uma leitora do holder), sem tokio, como o holder. A arquitetura previa tokio para o daemon; este desvio e
//! consciente. Teto: algumas centenas de clientes e terminais (cada um custa uma thread e a
//! pilha dela); passando disso, ou quando o attach pedir multiplexar muitos canais por
//! conexao, migrar o laco de conexoes e o dispatch do holder para tokio. O `hrafn-proto`
//! continua puro, entao a troca nao mexe nos formatos.

#[cfg(not(unix))]
compile_error!("o hrafnd so tem suporte a Unix por enquanto");

mod ambiente;
mod anexo;
mod base64;
mod eventos;
mod holder;
mod rpc;
mod terminal;

use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

static PARAR: AtomicBool = AtomicBool::new(false);
static SOCKET: OnceLock<PathBuf> = OnceLock::new();

extern "C" fn ao_receber_sinal(_: libc::c_int) {
    PARAR.store(true, Ordering::SeqCst);
}

/// Remove o socket e sai com erro. Usado quando a conexao com o holder cai.
pub(crate) fn encerrar_com_erro() -> ! {
    if let Some(s) = SOCKET.get() {
        let _ = std::fs::remove_file(s);
    }
    std::process::exit(1);
}

fn maquina_id() -> String {
    let id = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
    let curto: String = id.trim().chars().take(8).collect();
    if curto.is_empty() {
        "m-local".into()
    } else {
        format!("m-{curto}")
    }
}

/// Sobe o daemon e serve ate receber SIGTERM ou SIGINT. `dir` sobrescreve o diretorio padrao.
/// Ao sair, remove o socket; nao mexe no holder nem nos shells.
pub fn executar(dir: Option<&Path>) -> Result<(), String> {
    let dir = dir
        .map(Path::to_path_buf)
        .unwrap_or_else(ambiente::dir_padrao);
    ambiente::preparar_dir(&dir)?;
    // Segura o lock ate o fim do processo (o kernel o solta ate com kill -9).
    let _lock = ambiente::travar_instancia(&dir)?;

    // SAFETY: handler so escreve num atomico; SIGPIPE ignorado para erros virarem Err.
    unsafe {
        libc::signal(
            libc::SIGTERM,
            ao_receber_sinal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            ao_receber_sinal as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let registro = Arc::new(terminal::Registro::default());
    // HRAFN_FILA_EVENTOS so existe para os testes exercitarem o assinante lento sem gerar
    // mil eventos; o valor da spec e 1024.
    let limite = std::env::var("HRAFN_FILA_EVENTOS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(eventos::FILA_PADRAO);
    let bus = eventos::Barramento::novo(registro.clone(), limite);
    let holder = holder::conectar(&dir, registro, bus.clone())?;
    let sock = hrafn_proto::caminhos::socket(&dir);
    let listener: UnixListener = hrafn_holder::servidor::preparar_socket(&sock)
        .map_err(|e| format!("{}: {e}", sock.display()))?;
    let _ = SOCKET.set(sock.clone());
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("socket: {e}"))?;
    let ctx = Arc::new(rpc::Contexto {
        holder,
        bus,
        maquina_id: maquina_id(),
    });
    eprintln!("hrafnd: escutando em {}", sock.display());

    while !PARAR.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((fluxo, _)) => {
                // Em alguns sistemas o socket aceito herda o modo nao bloqueante.
                let _ = fluxo.set_nonblocking(false);
                let c = ctx.clone();
                let _ = thread::Builder::new()
                    .name("cliente".into())
                    .spawn(move || rpc::atender(c, fluxo));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // Falta de descritores e transitoria.
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
    let _ = std::fs::remove_file(&sock);
    Ok(())
}

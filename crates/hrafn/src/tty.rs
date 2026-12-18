//! Terminal local: modo raw com restauracao garantida, tamanho da janela, sinais por um pipe
//! auto-contido e escrita direta em descritores. So Unix, so `libc`.

use crate::teclas::RESET;
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};

pub fn eh_tty(fd: i32) -> bool {
    // SAFETY: isatty aceita qualquer inteiro.
    unsafe { libc::isatty(fd) == 1 }
}

/// Colunas e linhas do terminal em `fd`; `None` se nao for um terminal ou vier zerado.
pub fn tamanho(fd: i32) -> Option<(u16, u16)> {
    let mut w: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: `w` e uma winsize valida e vive durante a chamada.
    let r = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut w) };
    (r == 0 && w.ws_col > 0 && w.ws_row > 0).then_some((w.ws_col, w.ws_row))
}

/// Escreve tudo em `fd`, repetindo em EINTR e esperando em EAGAIN.
pub fn escrever(fd: i32, mut dados: &[u8]) -> io::Result<()> {
    while !dados.is_empty() {
        // SAFETY: ponteiro e tamanho vem de um slice valido.
        let n = unsafe { libc::write(fd, dados.as_ptr().cast(), dados.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            match e.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => {
                    esperar(fd, libc::POLLOUT, 100);
                    continue;
                }
                _ => return Err(e),
            }
        }
        dados = &dados[n as usize..];
    }
    Ok(())
}

/// Le ate `buf.len()` bytes; repete em EINTR. `Ok(0)` e fim de arquivo.
pub fn ler(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        // SAFETY: ponteiro e tamanho vem de um slice mutavel valido.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn esperar(fd: i32, eventos: i16, ms: i32) -> bool {
    let mut p = libc::pollfd {
        fd,
        events: eventos,
        revents: 0,
    };
    // SAFETY: `p` e um pollfd valido e a contagem e 1.
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

/// Espera dados em dois descritores. Devolve (primeiro pronto, segundo pronto); EINTR conta como
/// "nada pronto" e o laco de quem chama tenta de novo. `ms < 0` espera para sempre.
pub fn esperar_dois(a: i32, b: i32, ms: i32) -> (bool, bool) {
    let mut fds = [
        libc::pollfd {
            fd: a,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: b,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: `fds` e um vetor valido de 2 pollfd.
    let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) };
    if r <= 0 {
        return (false, false);
    }
    // POLLHUP e POLLERR tambem acordam: a leitura que vem depois descobre o fim.
    let pronto = |p: &libc::pollfd| p.revents != 0;
    (pronto(&fds[0]), pronto(&fds[1]))
}

/// Modo raw no terminal `fd`. Ao soltar (inclusive em panico) escreve o `RESET` e devolve o
/// termios original.
pub struct ModoRaw {
    fd: i32,
    original: libc::termios,
    saida: i32,
}

impl ModoRaw {
    pub fn ativar(fd: i32, saida: i32) -> io::Result<Self> {
        // SAFETY: termios e um struct de inteiros; tcgetattr o preenche.
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `original` e valido durante a chamada.
        if unsafe { libc::tcgetattr(fd, &mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = original;
        // SAFETY: `raw` e um termios valido.
        unsafe { libc::cfmakeraw(&mut raw) };
        // SAFETY: `raw` e um termios valido.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            fd,
            original,
            saida,
        })
    }
}

impl Drop for ModoRaw {
    fn drop(&mut self) {
        let _ = escrever(self.saida, RESET);
        // SAFETY: `original` veio de tcgetattr neste mesmo descritor.
        unsafe { libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.original) };
    }
}

/// Pipe auto-contido: os handlers de sinal escrevem um byte nele e o laco principal o le junto
/// com o teclado. `W` = SIGWINCH, `T` = pedido de termino (SIGTERM, SIGHUP, SIGINT), `F` = a
/// thread de saida terminou.
static PIPE_ESCRITA: AtomicI32 = AtomicI32::new(-1);

pub struct Acordar {
    pub leitura: i32,
    pub escrita: i32,
}

extern "C" fn ao_receber_sinal(sig: libc::c_int) {
    let b = if sig == libc::SIGWINCH { b'W' } else { b'T' };
    let fd = PIPE_ESCRITA.load(Ordering::Relaxed);
    if fd >= 0 {
        // SAFETY: write e async-signal-safe; `b` vive durante a chamada. Erro e ignorado de proposito.
        unsafe { libc::write(fd, (&b as *const u8).cast(), 1) };
    }
}

pub fn instalar_sinais() -> io::Result<Acordar> {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` tem espaco para os 2 descritores.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        // SAFETY: descritores recem-criados e validos.
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let fl = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }
    PIPE_ESCRITA.store(fds[1], Ordering::SeqCst);
    // SAFETY: sigaction com handler que so chama write (async-signal-safe) e uma mascara vazia.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = ao_receber_sinal as *const () as libc::sighandler_t;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for s in [libc::SIGWINCH, libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    Ok(Acordar {
        leitura: fds[0],
        escrita: fds[1],
    })
}

/// Esvazia o pipe e devolve os bytes que estavam nele.
pub fn drenar(fd: i32) -> Vec<u8> {
    let mut tudo = Vec::new();
    let mut buf = [0u8; 64];
    loop {
        // SAFETY: ponteiro e tamanho de um array valido.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return tudo;
        }
        tudo.extend_from_slice(&buf[..n as usize]);
    }
}

pub fn acordar(fd: i32, b: u8) {
    // SAFETY: ponteiro de um byte local valido.
    unsafe { libc::write(fd, (&b as *const u8).cast(), 1) };
}

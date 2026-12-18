//! `hrafn attach`: liga o terminal local a um terminal do daemon. Nao emula nada: repassa bytes.
//!
//! Teclado em modo raw vai como DATA ao canal; SNAPSHOT e DATA do canal vao ao stdout como vieram;
//! SIGWINCH vira RESIZE; a tecla de desanexar fecha o canal. Ao sair, o terminal local e
//! restaurado (e o `RESET` escrito) por um guard, mesmo em panico ou sinal.

use crate::erros::mensagem_rpc;
use crate::teclas::{achar_desanexar, cauda_incompleta, ChaveDesanexar};
use crate::tty::{self, ModoRaw};
use hrafn_client::{Anexo, Cliente, Configuracao, EventoAnexo};
use std::sync::Arc;

enum Motivo {
    Desanexou,
    Sinal,
    /// O daemon fechou o canal (o processo do terminal saiu).
    Fim(Option<String>),
    /// A conexao com o daemon caiu ou o stdout quebrou.
    Perdido,
}

const STDIN: i32 = 0;
const STDOUT: i32 = 1;

pub fn executar(cfg: &Configuracao, terminal: &str, chave: ChaveDesanexar) -> i32 {
    if !tty::eh_tty(STDIN) || !tty::eh_tty(STDOUT) {
        eprintln!(
            "hrafn: erro: o attach precisa de um terminal interativo (entrada e saída padrão)"
        );
        return 1;
    }
    let cliente: Cliente = match Cliente::conectar_com(cfg) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hrafn: erro: {e}");
            return 1;
        }
    };
    let (colunas, linhas) = tty::tamanho(STDOUT)
        .or_else(|| tty::tamanho(STDIN))
        .unwrap_or((80, 24));
    let anexo = match cliente.attach(terminal, colunas, linhas) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("hrafn: erro: {}", mensagem_rpc(&e, Some(terminal)));
            return 1;
        }
    };
    let acordar = match tty::instalar_sinais() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hrafn: erro: sinais: {e}");
            return 1;
        }
    };
    let raw = match ModoRaw::ativar(STDIN, STDOUT) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("hrafn: erro: não foi possível ligar o modo raw: {e}");
            return 1;
        }
    };

    let saida = {
        let a = anexo.clone();
        let fd_acordar = acordar.escrita;
        std::thread::Builder::new()
            .name("saida".into())
            .spawn(move || {
                let r = laco_saida(&a);
                tty::acordar(fd_acordar, b'F');
                r
            })
    };
    let Ok(saida) = saida else {
        drop(raw);
        eprintln!("hrafn: erro: não foi possível criar a thread de saída");
        return 1;
    };

    let motivo_laco = laco_entrada(&anexo, chave, acordar.leitura, (colunas, linhas));
    // Fecha o canal (idempotente): a thread de saida acorda com o canal encerrado.
    anexo.fechar();
    let motivo_saida = saida.join().unwrap_or(Motivo::Perdido);
    // Restaura o terminal local depois que ninguem mais escreve nele.
    drop(raw);

    let motivo = match (motivo_laco, motivo_saida) {
        (Motivo::Desanexou, _) => Motivo::Desanexou,
        (Motivo::Sinal, _) => Motivo::Sinal,
        (_, m) => m,
    };
    match motivo {
        Motivo::Desanexou | Motivo::Sinal => {
            eprintln!("hrafn: desanexado de {terminal} (o terminal continua no daemon)");
            0
        }
        Motivo::Fim(m) => {
            match m.as_deref() {
                Some("saiu") | None => eprintln!("hrafn: o terminal {terminal} encerrou"),
                Some(outro) => eprintln!("hrafn: o terminal {terminal} foi encerrado ({outro})"),
            }
            0
        }
        Motivo::Perdido => {
            eprintln!(
                "hrafn: erro: conexão com o hrafnd perdida (o terminal {terminal} segue no daemon: hrafn attach {terminal})"
            );
            1
        }
    }
}

/// Repassa a saida do canal ao stdout. Segura no fim de cada pedaco uma sequencia de escape
/// incompleta: se a sessao acabar ali, ela e descartada e nao engole o `RESET`.
fn laco_saida(anexo: &Anexo) -> Motivo {
    let mut cauda: Vec<u8> = Vec::new();
    let escrever = |cauda: &mut Vec<u8>, novos: &[u8]| -> bool {
        let mut tudo = std::mem::take(cauda);
        tudo.extend_from_slice(novos);
        let corte = cauda_incompleta(&tudo);
        *cauda = tudo.split_off(corte);
        tty::escrever(STDOUT, &tudo).is_ok()
    };
    loop {
        match anexo.proximo() {
            Some(EventoAnexo::Snapshot { bytes, .. }) => {
                // Uma repintura recomeca a tela: o que sobrou de antes nao vale mais.
                cauda.clear();
                if !escrever(&mut cauda, &bytes) {
                    return Motivo::Perdido;
                }
            }
            Some(EventoAnexo::Dados(bytes)) => {
                if !escrever(&mut cauda, &bytes) {
                    return Motivo::Perdido;
                }
            }
            Some(EventoAnexo::Tamanho { .. }) => {}
            Some(EventoAnexo::Fim { motivo }) => return Motivo::Fim(motivo),
            None => return Motivo::Perdido,
        }
    }
}

fn laco_entrada(
    anexo: &Anexo,
    chave: ChaveDesanexar,
    pipe: i32,
    mut tamanho: (u16, u16),
) -> Motivo {
    let mut carry: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        // Uma sequencia cortada no fim da leitura espera o resto; 50 ms sem nada novo (o
        // escape-time do tmux) e era um Esc sozinho.
        let espera = if carry.is_empty() { -1 } else { 50 };
        let (teclado, aviso) = tty::esperar_dois(STDIN, pipe, espera);
        if aviso {
            for b in tty::drenar(pipe) {
                match b {
                    b'W' => {
                        if let Some(t) = tty::tamanho(STDOUT).or_else(|| tty::tamanho(STDIN)) {
                            if t != tamanho {
                                tamanho = t;
                                let _ = anexo.redimensionar(t.0, t.1);
                            }
                        }
                    }
                    b'T' => return Motivo::Sinal,
                    // A thread de saida terminou: quem decide o motivo e ela.
                    _ => return Motivo::Perdido,
                }
            }
        }
        let mut entrada = std::mem::take(&mut carry);
        if teclado {
            match tty::ler(STDIN, &mut buf) {
                Ok(0) | Err(_) => return Motivo::Desanexou, // a janela fechou
                Ok(n) => {
                    entrada.extend_from_slice(&buf[..n]);
                    let corte = cauda_incompleta(&entrada);
                    carry = entrada.split_off(corte);
                }
            }
        }
        if entrada.is_empty() {
            continue;
        }
        let achou = achar_desanexar(&entrada, chave);
        if let Some(i) = achou {
            entrada.truncate(i);
        }
        if !entrada.is_empty() && anexo.enviar_entrada(&entrada).is_err() {
            return Motivo::Perdido;
        }
        if achou.is_some() {
            return Motivo::Desanexou;
        }
    }
}

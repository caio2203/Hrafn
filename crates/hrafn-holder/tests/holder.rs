//! Testes do holder de verdade: sobe o binario, fala o protocolo pelo socket e confere a cauda,
//! a reconexao, o cliente lento e o ciclo de vida do processo. Dependem de sh, seq, kill e touch.
#![cfg(unix)]

mod comum;

use comum::{processo_existe, HolderDeTeste};
use hrafn_holder::proto::{Comando, Evento, VERSAO};
/// Valor fixo de proposito: se a constante da biblioteca mudar, o teste precisa falhar.
const TAIL_BYTES: usize = 1_048_576;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const PRAZO: Duration = Duration::from_secs(30);

#[test]
fn cauda_guarda_exatamente_1_mib_e_termina_no_ultimo_byte() {
    let h = HolderDeTeste::novo("cauda");
    let mut c = h.conectar();
    // 150000 linhas de 7 digitos: 9 bytes por linha com o \r do tty = 1.350.000 bytes.
    let (t, _) = c.spawn(&["seq", "-f", "%07g", "1", "150000"]);
    let info = c.esperar_morrer(t, PRAZO);
    assert_eq!(
        info.fim - info.inicio,
        TAIL_BYTES as u64,
        "a cauda guardada deve ter exatamente 1 MiB: {info:?}"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(info.fim, 1_350_000, "total emitido inesperado: {info:?}");
    #[cfg(not(target_os = "linux"))]
    assert!(info.fim >= 1_350_000, "total emitido inesperado: {info:?}");

    // Anexando a partir do inicio da cauda, vem exatamente 1 MiB que termina na ultima linha.
    c.enviar(
        t,
        &Comando::Attach {
            offset: info.inicio,
        },
    );
    let l = c.ler_ate_exit(t, PRAZO);
    assert_eq!(l.primeiro_offset(), Some(info.inicio));
    assert_eq!(l.fim(), Some(info.fim));
    assert_eq!(l.bytes.len(), TAIL_BYTES);
    let texto = String::from_utf8(l.bytes).unwrap().replace('\r', "");
    assert!(texto.ends_with("0150000\n"), "nao termina no ultimo byte");
    // Depois da primeira linha (possivelmente cortada) a sequencia e consecutiva.
    let linhas: Vec<u32> = texto
        .split('\n')
        .skip(1)
        .filter(|l| !l.is_empty())
        .map(|l| l.parse().unwrap_or_else(|_| panic!("linha invalida {l:?}")))
        .collect();
    for par in linhas.windows(2) {
        assert_eq!(par[1], par[0] + 1, "buraco ou repeticao na cauda");
    }
    assert_eq!(*linhas.last().unwrap(), 150_000);

    // Cursor antes do inicio da cauda: o OUTPUT traz o offset real (o inicio), nao o pedido.
    c.enviar(t, &Comando::Attach { offset: 0 });
    let l = c.ler_ate_exit(t, PRAZO);
    assert_eq!(
        l.primeiro_offset(),
        Some(info.inicio),
        "cursor deveria pular"
    );
}

#[test]
fn reconexao_nao_perde_nem_repete_saida() {
    let h = HolderDeTeste::novo("reconexao");
    let mut c = h.conectar();
    let script = "i=1; while [ $i -le 40 ]; do echo L$i; i=$((i+1)); sleep 0.05; done";
    let (t, pid) = c.spawn(&["sh", "-c", script]);
    c.enviar(t, &Comando::Attach { offset: 0 });

    // Recebe um pouco e some (como um daemon que morreu).
    let mut antes: Vec<u8> = Vec::new();
    let mut fim_visto = 0u64;
    while !String::from_utf8_lossy(&antes).contains("L3\r") {
        match c.proximo(Duration::from_secs(10)) {
            Some((_, Evento::Output { offset, dados })) => {
                assert_eq!(offset, fim_visto, "buraco antes da desconexao");
                fim_visto = offset + dados.len() as u64;
                antes.extend_from_slice(&dados);
            }
            outro => panic!("esperava OUTPUT, veio {outro:?}"),
        }
    }
    drop(c);

    assert!(
        processo_existe(pid),
        "o shell deveria seguir vivo sem daemon"
    );
    std::thread::sleep(Duration::from_millis(600));

    let mut c = h.conectar();
    let info = c.info(t);
    assert!(
        info.fim > fim_visto,
        "a saida deveria continuar entrando na cauda sem daemon: {info:?} visto={fim_visto}"
    );
    assert!(info.inicio <= fim_visto, "a cauda ainda cobre o que faltou");
    c.enviar(t, &Comando::Attach { offset: fim_visto });
    let depois = c.ler_ate_exit(t, PRAZO);
    assert_eq!(
        depois.primeiro_offset(),
        Some(fim_visto),
        "buraco na reconexao"
    );
    let mut tudo = antes;
    tudo.extend_from_slice(&depois.bytes);
    let texto = String::from_utf8(tudo).unwrap().replace('\r', "");
    let esperado: String = (1..=40).map(|i| format!("L{i}\n")).collect();
    assert_eq!(texto, esperado, "saida acumulada com buraco ou repeticao");
}

#[test]
fn cliente_lento_nao_trava_o_pty_nem_o_outro_terminal() {
    let h = HolderDeTeste::novo("lento");
    let mut c = h.conectar();
    let marca = h.dir.join("fim-do-primeiro");
    // Primeiro terminal: 600 KB de saida (acima do buffer do PTY) e depois um ritmo normal.
    let script1 = format!(
        "seq 1 100000; i=0; while [ $i -lt 20 ]; do echo L$i; i=$((i+1)); sleep 0.1; done; echo FIM; touch {}",
        marca.display()
    );
    let (t1, _) = c.spawn(&["sh", "-c", &script1]);
    // Segundo terminal: ~2,8 MB, bem acima do buffer do socket mais a cauda.
    let (t2, _) = c.spawn(&["seq", "1", "400000"]);
    c.enviar(t1, &Comando::Attach { offset: 0 });
    c.enviar(t2, &Comando::Attach { offset: 0 });

    // O cliente para de ler por 5 s. O primeiro shell precisa terminar assim mesmo.
    std::thread::sleep(Duration::from_secs(5));
    assert!(
        marca.exists(),
        "o shell do primeiro terminal travou enquanto o cliente nao lia"
    );

    // Volta a ler: tudo chega, com offsets crescentes; o segundo terminal pode ter buraco.
    let mut l1 = comum::Leitura::default();
    let mut l2 = comum::Leitura::default();
    let (mut exit1, mut exit2) = (false, false);
    while !(exit1 && exit2) {
        match c.proximo(PRAZO) {
            Some((t, Evento::Output { offset, dados })) => {
                let l = if t == t1 { &mut l1 } else { &mut l2 };
                if let Some(fim) = l.fim() {
                    assert!(
                        offset >= fim,
                        "offset voltou: {offset} < {fim} (terminal {t})"
                    );
                }
                l.pedacos.push((offset, dados.len()));
                l.bytes.extend_from_slice(&dados);
            }
            Some((t, Evento::Exit { .. })) if t == t1 => exit1 = true,
            Some((t, Evento::Exit { .. })) if t == t2 => exit2 = true,
            outro => panic!("evento inesperado ou prazo estourado: {outro:?}"),
        }
    }
    // Terminal 1 cabe inteiro na cauda: sem buraco e termina em FIM.
    assert_eq!(l1.primeiro_offset(), Some(0));
    let n1: usize = l1.pedacos.iter().map(|p| p.1).sum();
    assert_eq!(l1.fim(), Some(n1 as u64), "terminal 1 com buraco");
    assert!(String::from_utf8_lossy(&l1.bytes).ends_with("FIM\r\n"));
    // Terminal 2 teve que pular: o cursor ficou para tras do inicio da cauda.
    let info2 = c.info(t2);
    assert_eq!(l2.fim(), Some(info2.fim), "o ultimo byte deve chegar");
    let n2: usize = l2.pedacos.iter().map(|p| p.1).sum();
    assert!(
        (n2 as u64) < info2.fim,
        "cliente lento deveria ter perdido parte da saida do terminal 2 ({n2} de {})",
        info2.fim
    );
    assert!(String::from_utf8_lossy(&l2.bytes).ends_with("400000\r\n"));
}

#[test]
fn binario_sobrevive_ao_cliente_e_aceita_nova_conexao() {
    let h = HolderDeTeste::novo("binario");
    let modo = std::fs::metadata(&h.socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(modo, 0o600, "o socket deve ser 0600");
    let mut c = h.conectar();
    let holder_pid = c.pid_holder;
    assert_eq!(Some(holder_pid), h.filho.as_ref().map(|f| f.id()));
    let (t, pid) = c.spawn(&["sh", "-c", "echo pronto; sleep 30"]);
    c.enviar(t, &Comando::Attach { offset: 0 });
    // Entrada chega ao programa: "cat" repete o que recebe.
    let (cat, _) = c.spawn(&["cat"]);
    c.enviar(cat, &Comando::Attach { offset: 0 });
    c.enviar(cat, &Comando::Input(b"ola\n".to_vec()));
    let mut visto = String::new();
    while !visto.contains("ola\r\nola") && !visto.contains("ola\r\n") {
        match c.proximo(Duration::from_secs(10)) {
            Some((i, Evento::Output { dados, .. })) if i == cat => {
                visto.push_str(&String::from_utf8_lossy(&dados));
            }
            Some(_) => {}
            None => panic!("sem eco do cat; visto {visto:?}"),
        }
    }
    // Foreground: o grupo do sh e o proprio pid (lider de sessao).
    c.enviar(t, &Comando::Foreground);
    loop {
        match c.proximo(Duration::from_secs(5)) {
            Some((i, Evento::ForegroundIs { pgid })) if i == t => {
                assert_eq!(pgid, Some(pid as i32));
                break;
            }
            Some(_) => {}
            None => panic!("FOREGROUND sem resposta"),
        }
    }
    // Resize: a lista reflete.
    c.enviar(
        t,
        &Comando::Resize {
            colunas: 100,
            linhas: 30,
        },
    );
    let i = c.info(t);
    assert_eq!((i.colunas, i.linhas), (100, 30));

    // Mata o cliente de forma abrupta e reconecta: o holder segue de pe.
    c.fluxo.shutdown(std::net::Shutdown::Both).unwrap();
    drop(c);
    let mut c2 = h.conectar();
    assert_eq!(c2.pid_holder, holder_pid);
    assert!(processo_existe(pid));
    let lista = c2.listar();
    assert!(lista.iter().any(|i| i.terminal == t && i.vivo));

    // Uma nova conexao substitui a anterior: a velha e fechada.
    let mut c3 = h.conectar();
    let mut b = [0u8; 16];
    c2.fluxo
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    assert!(
        match c2.fluxo.read(&mut b) {
            Ok(n) => n == 0,
            // Prazo estourado significa que a conexao NAO foi fechada.
            Err(e) => !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        },
        "a conexao antiga deveria ter sido fechada"
    );
    let lista3 = c3.listar();
    assert_eq!(lista3.len(), 2, "lista inesperada: {lista3:?}");

    // KILL(15) derruba o grupo; o EXIT chega com sinal; REMOVER esquece o terminal.
    c3.enviar(t, &Comando::Attach { offset: 0 });
    c3.enviar(t, &Comando::Kill { sinal: 15 });
    let l = c3.ler_ate_exit(t, PRAZO);
    assert!(l.sinal.is_some(), "esperava morte por sinal: {l:?}");
    assert!(
        !processo_existe(pid) || {
            std::thread::sleep(Duration::from_millis(200));
            !processo_existe(pid)
        }
    );
    c3.enviar(t, &Comando::Remover);
    assert!(c3.listar().iter().all(|i| i.terminal != t));
    // Remover terminal vivo e recusado.
    c3.enviar(cat, &Comando::Remover);
    loop {
        match c3.proximo(Duration::from_secs(5)) {
            Some((_, Evento::Erro { .. })) => break,
            Some(_) => {}
            None => panic!("REMOVER de terminal vivo deveria dar ERRO"),
        }
    }
}

#[test]
fn versao_errada_no_hello_recebe_erro_e_a_conexao_fecha() {
    let h = HolderDeTeste::novo("versao");
    let mut s = UnixStream::connect(&h.socket).unwrap();
    s.write_all(&Comando::Hello { versao: VERSAO + 1 }.codificar(0))
        .unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut dec = hrafn_holder::proto::Decodificador::default();
    let q = hrafn_holder::servidor::ler_quadro(&mut s, &mut dec)
        .unwrap()
        .expect("deveria vir um ERRO");
    assert!(matches!(Evento::de_quadro(&q), Ok(Evento::Erro { .. })));
    // Depois do ERRO a conexao fecha.
    assert!(matches!(
        hrafn_holder::servidor::ler_quadro(&mut s, &mut dec),
        Ok(None) | Err(_)
    ));
    // E o holder segue servindo quem fala a versao certa.
    let _ = h.conectar();
}

#[test]
fn quadro_gigante_fecha_a_conexao_e_o_holder_continua() {
    let h = HolderDeTeste::novo("gigante");
    let mut c = h.conectar();
    let mut cab = vec![hrafn_holder::proto::tipo::INPUT];
    cab.extend_from_slice(&1u32.to_le_bytes());
    cab.extend_from_slice(&u32::MAX.to_le_bytes());
    c.fluxo.write_all(&cab).unwrap();
    let mut fechou = false;
    for _ in 0..3 {
        match c.proximo(Duration::from_secs(5)) {
            Some((_, Evento::Erro { .. })) => {}
            None => {
                fechou = true;
                break;
            }
            Some(_) => {}
        }
    }
    assert!(fechou, "a conexao deveria fechar apos quadro gigante");
    let _ = h.conectar();
}

#[test]
fn segundo_holder_no_mesmo_socket_recusa_e_socket_morto_e_removido() {
    let h = HolderDeTeste::novo("duplo");
    let saida = std::process::Command::new(env!("CARGO_BIN_EXE_hrafn-holder"))
        .arg("--socket")
        .arg(&h.socket)
        .output()
        .unwrap();
    assert!(
        !saida.status.success(),
        "o segundo holder deveria sair com erro"
    );
    assert!(
        String::from_utf8_lossy(&saida.stderr).contains("ja existe"),
        "mensagem inesperada: {}",
        String::from_utf8_lossy(&saida.stderr)
    );
    // O original segue respondendo.
    let _ = h.conectar();

    // Socket morto (arquivo sem ninguem escutando) e substituido.
    let morto = h.dir.join("morto");
    drop(std::os::unix::net::UnixListener::bind(&morto).unwrap());
    assert!(morto.exists());
    let filho = hrafn_holder::destacar::spawn_detached(
        std::path::Path::new(env!("CARGO_BIN_EXE_hrafn-holder")),
        &morto,
    )
    .expect("subir sobre socket morto");
    let mut filho = filho;
    let c = comum::Cliente::conectar(&morto);
    assert_eq!(c.pid_holder, filho.id());
    let _ = filho.kill();
    let _ = filho.wait();
}

#[test]
#[cfg(target_os = "linux")]
fn holder_destacado_e_lider_da_propria_sessao() {
    let h = HolderDeTeste::novo("sessao");
    let pid = h.filho.as_ref().unwrap().id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    // Campos apos o ")" do nome: estado, ppid, pgrp, session, ...
    let resto = stat.rsplit_once(')').unwrap().1;
    let campos: Vec<&str> = resto.split_whitespace().collect();
    let sessao: u32 = campos[3].parse().unwrap();
    assert_eq!(sessao, pid, "o holder deveria ser lider de sessao (setsid)");
}

#[test]
fn spawn_detached_com_executavel_inexistente_da_erro() {
    let dir = std::env::temp_dir().join(format!("hh-{}-inexistente", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let r = hrafn_holder::destacar::spawn_detached(
        std::path::Path::new("/nao/existe/hrafn-holder"),
        &dir.join("s"),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(r.is_err(), "deveria falhar sem executavel");
}

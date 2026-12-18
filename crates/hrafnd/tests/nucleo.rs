//! Testes de integracao do nucleo do hrafnd: binario real, holder real, diretorio proprio.

mod comum;

use comum::*;
use hrafn_holder::proto as hp;
use serde_json::json;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::time::Duration;

#[test]
fn hello_versao_desconhecida_e_metodo_antes_do_hello() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);

    // Qualquer metodo antes do hello: -32002.
    assert_eq!(c.erro("terminal.ls", json!({})), -32002);

    // Versao desconhecida: -32001 com a lista das suportadas, e a conexao segue aberta.
    let r = c.chamar(
        "hello",
        json!({"versao_proto": 7, "nome_cliente": "t", "recursos": []}),
    );
    let e = r.error.unwrap();
    assert_eq!(e.code, -32001);
    assert_eq!(e.data.unwrap()["suportadas"], json!([0]));
    assert_eq!(c.erro("terminal.ls", json!({})), -32002);

    let r = c.hello().result.unwrap();
    assert_eq!(r["versao_proto"], 0);
    assert!(r["maquina_id"].as_str().unwrap().starts_with("m-"));
    assert_eq!(r["recursos"], json!([]));

    // Terminal inexistente no attach.
    assert_eq!(
        c.erro(
            "terminal.attach",
            json!({"terminal": "t999", "colunas": 80, "linhas": 24})
        ),
        -32003
    );
}

#[test]
fn run_ls_read_send_resize_kill() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();

    // run + read + ls (vivo e depois codigo_saida 0).
    let t = c.run(json!({"comando": ["printf", "ola"], "rotulo": "saudacao"}));
    c.esperar_texto(&t, "ola", PRAZO);
    let i = c.esperar_fim(&t, PRAZO);
    assert_eq!(i["codigo_saida"], 0);
    assert_eq!(i["rotulo"], "saudacao");
    assert_eq!(
        (i["colunas"].as_u64(), i["linhas"].as_u64()),
        (Some(80), Some(24))
    );
    assert!(i["pid"].as_u64().unwrap() > 0);

    // send em encerrado: -32004. kill em encerrado tambem.
    assert_eq!(
        c.erro("terminal.send", json!({"terminal": t, "texto": "x"})),
        -32004
    );
    assert_eq!(c.erro("terminal.kill", json!({"terminal": t})), -32004);
    // read em encerrado continua valendo.
    assert!(c.ler_texto(&t).contains("ola"));

    // Shell: send abre o caminho de entrada. A conta evita casar com o eco do comando.
    let s = c.run(json!({"comando": ["sh"], "colunas": 100, "linhas": 30}));
    assert_ne!(s, t, "ids devem ser unicos");
    c.ok(
        "terminal.send",
        json!({"terminal": s, "texto": "echo $((6*7))\n"}),
    );
    let tela = c.esperar_texto(&s, "42", PRAZO);
    assert!(tela.contains("echo $((6*7))"));
    // bytes em base64 ("echo $((5*5))\n").
    c.ok(
        "terminal.send",
        json!({"terminal": s, "bytes": "ZWNobyAkKCg1KjUpKQo="}),
    );
    c.esperar_texto(&s, "25", PRAZO);
    // texto e bytes juntos, ou nenhum: -32602.
    assert_eq!(
        c.erro(
            "terminal.send",
            json!({"terminal": s, "texto": "a", "bytes": "YQ=="})
        ),
        -32602
    );
    assert_eq!(c.erro("terminal.send", json!({"terminal": s})), -32602);
    assert_eq!(
        c.erro("terminal.send", json!({"terminal": s, "bytes": "@@"})),
        -32602
    );

    // resize muda o ls e a grade lida.
    c.ok(
        "terminal.resize",
        json!({"terminal": s, "colunas": 60, "linhas": 20}),
    );
    let i = c.info(&s);
    assert_eq!(
        (i["colunas"].as_u64(), i["linhas"].as_u64()),
        (Some(60), Some(20))
    );
    let r = c.ok("terminal.read", json!({"terminal": s}));
    assert_eq!(
        (r["colunas"].as_u64(), r["linhas"].as_u64()),
        (Some(60), Some(20))
    );
    assert!(r["saida_seq"].as_u64().unwrap() > 0);
    assert!(r["cursor"]["linha"].is_u64());
    assert_eq!(
        c.erro(
            "terminal.resize",
            json!({"terminal": s, "colunas": 0, "linhas": 5})
        ),
        -32602
    );
    assert_eq!(
        c.erro("terminal.resize", json!({"terminal": s, "colunas": 5})),
        -32602
    );

    // kill termina o terminal.
    c.ok("terminal.kill", json!({"terminal": s, "sinal": "KILL"}));
    let i = c.esperar_fim(&s, PRAZO);
    assert_eq!(i["vivo"], false);
    let dorme = c.run(json!({"comando": ["sleep", "30"]}));
    c.ok("terminal.kill", json!({"terminal": dorme}));
    c.esperar_fim(&dorme, PRAZO);
    assert_eq!(
        c.erro("terminal.kill", json!({"terminal": dorme, "sinal": "HUP"})),
        -32602
    );

    // Inexistente.
    for m in [
        "terminal.kill",
        "terminal.read",
        "terminal.resize",
        "terminal.send",
    ] {
        let p = json!({"terminal": "t999999", "colunas": 80, "linhas": 24, "texto": "x"});
        assert_eq!(c.erro(m, p), -32003, "{m}");
    }
    assert_eq!(c.erro("terminal.read", json!({"terminal": "lixo"})), -32003);
    assert_eq!(c.erro("terminal.read", json!({})), -32602);
    // Dimensoes absurdas no run.
    assert_eq!(c.erro("terminal.run", json!({"colunas": 5000})), -32602);
}

#[test]
fn segundo_hrafnd_no_mesmo_dir_recusa_pelo_lock() {
    let amb = Ambiente::novo();
    let _d1 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();

    let mut d2 = amb.iniciar();
    let st = d2.esperar_saida(Duration::from_secs(15));
    assert!(!st.success());
    let msg = d2.stderr();
    assert!(msg.contains("ja existe um hrafnd"), "stderr: {msg}");

    // O primeiro continua respondendo, na conexao antiga e em uma nova.
    assert!(c.ok("terminal.ls", json!({}))["terminais"].is_array());
    let mut c2 = conectar(&amb.dir);
    assert!(c2.hello().result.is_some());
}

#[test]
fn reinicio_do_daemon_adota_o_holder() {
    let amb = Ambiente::novo();
    let mut d1 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let t = c.run(json!({"comando": ["sh"]}));
    c.ok(
        "terminal.send",
        json!({"terminal": t, "texto": "echo MARCA_$((1+1))\n"}),
    );
    c.esperar_texto(&t, "MARCA_2", PRAZO);
    let pid = c.info(&t)["pid"].as_i64().unwrap() as i32;
    let morto = c.run(json!({"comando": ["printf", "fim"]}));
    c.esperar_fim(&morto, PRAZO);
    drop(c);

    d1.matar();
    // O shell sobrevive ao daemon.
    // SAFETY: kill com sinal 0 so testa a existencia.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        0,
        "o shell morreu junto com o hrafnd"
    );

    let _d2 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let i = c.info(&t);
    assert_eq!(i["vivo"], true);
    assert_eq!(i["pid"].as_i64().unwrap() as i32, pid);
    // A grade foi refeita com o que estava na tela.
    let tela = c.esperar_texto(&t, "MARCA_2", PRAZO);
    assert!(tela.contains("echo MARCA_$((1+1))"), "tela: {tela}");
    // O terminal que ja tinha saido continua listado, com o codigo e a tela.
    let m = c.esperar_fim(&morto, PRAZO);
    assert_eq!(m["codigo_saida"], 0);
    c.esperar_texto(&morto, "fim", PRAZO);
    // E o send continua funcionando.
    c.ok(
        "terminal.send",
        json!({"terminal": t, "texto": "echo DEPOIS_$((2+3))\n"}),
    );
    c.esperar_texto(&t, "DEPOIS_5", PRAZO);
    // Ids novos nao colidem com os adotados.
    let novo = c.run(json!({"comando": ["printf", "x"]}));
    assert!(novo != t && novo != morto);
}

#[test]
fn versao_do_holder_diferente_faz_o_daemon_sair_com_erro() {
    let amb = Ambiente::novo();
    let sock = hrafn_proto::caminhos::socket_holder(&amb.dir);
    let listener = UnixListener::bind(&sock).unwrap();
    let falso = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut dec = hp::Decodificador::default();
        let q = hrafn_holder::servidor::ler_quadro(&mut s, &mut dec)
            .unwrap()
            .unwrap();
        assert_eq!(q.tipo, hp::tipo::HELLO);
        let w = hp::Evento::Welcome {
            versao: hp::VERSAO + 41,
            pid: 1,
        }
        .codificar(0);
        s.write_all(&w).unwrap();
        // Espera o daemon fechar do lado dele.
        let mut b = [0u8; 16];
        let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
        let _ = s.read(&mut b);
    });
    let mut d = amb.iniciar();
    let st = d.esperar_saida(Duration::from_secs(20));
    assert!(!st.success());
    let msg = d.stderr();
    assert!(msg.contains("versao do holder"), "stderr: {msg}");
    // Nao abriu o socket de clientes.
    assert!(!amb.socket().exists());
    falso.join().unwrap();
}

#[test]
fn diretorio_com_permissao_larga_e_recusado() {
    let amb = Ambiente::novo();
    std::fs::set_permissions(&amb.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut d = amb.iniciar();
    let st = d.esperar_saida(Duration::from_secs(15));
    assert!(!st.success());
    assert!(d.stderr().contains("permissao"), "stderr: {}", d.stderr());
    assert!(!amb.socket().exists());
    // Acesso so de grupo tambem e recusado.
    std::fs::set_permissions(&amb.dir, std::fs::Permissions::from_mode(0o710)).unwrap();
    let mut d = amb.iniciar();
    assert!(!d.esperar_saida(Duration::from_secs(15)).success());
    // E com 0700 sobe.
    std::fs::set_permissions(&amb.dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ok = amb.subir();
}

#[test]
fn quadros_hostis_nao_derrubam_o_daemon() {
    let amb = Ambiente::novo();
    let _d = amb.subir();

    // Tamanho gigante: o daemon fecha a conexao sem esperar o corpo.
    let mut c = conectar(&amb.dir);
    let mut cab = Vec::new();
    cab.extend_from_slice(&0u32.to_le_bytes());
    cab.push(0);
    cab.extend_from_slice(&u32::MAX.to_le_bytes());
    c.enviar_bruto(&cab);
    assert!(c.ler_quadro().is_none(), "conexao deveria ter sido fechada");

    // Lixo aleatorio deterministico, em varios tamanhos.
    let mut x = 0x9E3779B97F4A7C15u64;
    for n in [1usize, 8, 9, 100, 5000] {
        let mut lixo = vec![0u8; n];
        for b in lixo.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        let mut c = conectar(&amb.dir);
        c.fluxo
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let _ = c.fluxo.write_all(&lixo);
        let mut b = [0u8; 64];
        let _ = c.fluxo.read(&mut b);
    }

    // JSON invalido, lote, nao objeto, jsonrpc errado: erros certos, conexao segue.
    let mut c = conectar(&amb.dir);
    let q = |c: &mut Cliente, corpo: &[u8]| {
        c.enviar_bruto(&hrafn_proto::quadro::codificar(0, 0, corpo));
        c.ler_resposta().error.unwrap().code
    };
    assert_eq!(q(&mut c, b"{nao e json"), -32700);
    assert_eq!(
        q(
            &mut c,
            b"[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"hello\"}]"
        ),
        -32600
    );
    assert_eq!(q(&mut c, b"42"), -32600);
    assert_eq!(
        q(
            &mut c,
            b"{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"hello\"}"
        ),
        -32600
    );
    assert_eq!(q(&mut c, &[0xff, 0xfe, 0x00]), -32700);

    // Tipo desconhecido, canal inexistente e tipos no canal 0 sao ignorados em silencio.
    c.enviar_bruto(&hrafn_proto::quadro::codificar(0, 99, b"???"));
    c.enviar_bruto(&hrafn_proto::quadro::codificar(0, 1, &[1, 0, 0, 0]));
    c.enviar_bruto(&hrafn_proto::quadro::codificar(77, 0, b"bytes"));
    c.enviar_bruto(&hrafn_proto::quadro::codificar(0, 2, b""));
    // hello com params de tipo errado: -32602. Depois um hello bom na mesma conexao.
    assert_eq!(
        c.chamar("hello", json!({"versao_proto": "zero"}))
            .error
            .unwrap()
            .code,
        -32602
    );
    assert!(c.hello().result.is_some());
    assert!(c.ok("terminal.ls", json!({}))["terminais"].is_array());

    // Notificacao (sem id) nao gera resposta: a proxima resposta e a da chamada seguinte.
    c.enviar_json(&json!({"jsonrpc":"2.0","method":"terminal.ls"}));
    assert!(c.ok("terminal.ls", json!({}))["terminais"].is_array());

    // Outra conexao continua sendo atendida.
    let mut c2 = conectar(&amb.dir);
    assert!(c2.hello().result.is_some());
}

#[test]
fn sigterm_remove_o_socket_e_preserva_o_shell() {
    let amb = Ambiente::novo();
    let mut d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let t = c.run(json!({"comando": ["sh"]}));
    let pid = c.info(&t)["pid"].as_i64().unwrap() as i32;
    drop(c);
    let st = d.terminar();
    assert!(st.success(), "saida: {st:?}");
    assert!(!amb.socket().exists());
    // SAFETY: kill com sinal 0 so testa a existencia.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        0,
        "o shell nao deveria morrer"
    );
    // O holder segue de pe: um novo daemon enxerga o terminal.
    let _d2 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    assert_eq!(c.info(&t)["vivo"], true);
}

#[test]
fn consulta_do_terminal_nao_e_respondida_pelo_daemon() {
    // Decisao 2: so o cliente responde as consultas (DA1 aqui). O bash espera ate 1 s por um
    // caractere de entrada depois da consulta: se o daemon escrevesse a resposta de volta no
    // PTY, `read` o receberia e o tamanho abaixo seria 1.
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let t = c.run(json!({"comando": ["bash", "-c",
        "printf '\\033[c'; read -t 1 -n 1 r; echo \"R=${#r}\"; echo FIM_$((1+1))"]}));
    let tela = c.esperar_texto(&t, "FIM_2", PRAZO);
    assert!(
        tela.contains("R=0"),
        "o daemon respondeu a consulta: {tela}"
    );
}

#[test]
fn diretorio_de_outro_dono_e_recusado() {
    use std::os::unix::fs::MetadataExt;
    // Sem privilegio nao da para criar um diretorio de outro uid: procura um que ja exista,
    // com modo 0700 (para a checagem de dono ser a unica a falhar). Sem candidato, nao testa.
    // SAFETY: getuid nao tem pre-condicoes.
    let eu = unsafe { libc::getuid() };
    let candidato = [
        "/var/lib/private",
        "/root",
        "/var/lib/polkit-1",
        "/var/cache/private",
    ]
    .into_iter()
    .find(|p| {
        std::fs::symlink_metadata(p)
            .map(|m| m.is_dir() && m.uid() != eu && m.mode() & 0o077 == 0)
            .unwrap_or(false)
    });
    let Some(dir) = candidato else {
        eprintln!("nenhum diretorio 0700 de outro dono para testar; ignorado");
        return;
    };
    let amb = Ambiente::novo();
    let mut d = std::process::Command::new(BIN_HRAFND)
        .arg("--dir")
        .arg(dir)
        .env("HRAFN_HOLDER", holder_exe())
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let st = d.wait().unwrap();
    let mut msg = String::new();
    d.stderr.take().unwrap().read_to_string(&mut msg).unwrap();
    drop(amb);
    assert!(!st.success());
    assert!(msg.contains("pertence ao uid"), "stderr: {msg}");
}

//! Testes de integracao do hrafn-client contra um hrafnd e um holder reais.

mod comum;

use comum::*;
use hrafn_client::{Cliente, Configuracao, ErroConexao, EventoAnexo, OpcoesRun};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn sobe_o_daemon_sozinho_e_faz_hello() {
    let amb = Ambiente::novo();
    assert!(!amb.dir().exists(), "nao deve haver daemon nem diretorio");
    let c = amb.conectar();
    assert_eq!(c.hello.versao_proto, 0);
    assert!(!c.hello.maquina_id.is_empty());
    assert!(hrafn_proto::caminhos::socket(&amb.dir()).exists());
    // Uma segunda conexao reaproveita o mesmo daemon (o lock impediria outro de qualquer forma).
    let c2 = amb.conectar();
    assert_eq!(c2.hello.maquina_id, c.hello.maquina_id);
}

#[test]
fn falha_com_mensagem_clara_se_nao_acha_o_hrafnd() {
    let amb = Ambiente::novo();
    let mut cfg = amb.config();
    cfg.hrafnd = Some(amb.raiz.join("nao-existe"));
    match Cliente::conectar_com(&cfg) {
        Err(ErroConexao::Subida(m)) => assert!(m.contains("nao encontrei o hrafnd"), "{m}"),
        outro => panic!("esperava erro de subida: {:?}", outro.err()),
    }
}

#[test]
fn run_ls_send_read() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    let id = run(&c, &opcoes_sh("read x; echo GOT=$x; sleep 30"));
    let lista = c.ls().unwrap();
    let info = lista.iter().find(|t| t.id == id).expect("terminal no ls");
    assert!(info.vivo);
    c.send(&id, "ola\r").unwrap();
    let tela = esperar_texto(&c, &id, "GOT=ola");
    assert!(tela.contains("GOT=ola"));
    c.kill(&id, Some("KILL")).unwrap();
}

#[test]
fn erro_de_versao_e_terminal_inexistente() {
    let amb = Ambiente::novo();
    let mut cfg = amb.config();
    cfg.versao_proto = 99;
    match Cliente::conectar_com(&cfg) {
        Err(ErroConexao::Rpc(e)) => assert_eq!(e.code, -32001),
        outro => panic!("esperava -32001: {:?}", outro.err()),
    }
    let c = amb.conectar();
    let e = c.kill("t999", None).unwrap_err();
    assert_eq!(e.code, -32003);
    let e = c.chamar("nao.existe", serde_json::json!({})).unwrap_err();
    assert_eq!(e.code, -32601);
}

#[test]
fn diretorio_de_outro_dono_e_recusado_sem_subir_daemon() {
    // SAFETY: getuid nao tem pre-condicoes.
    if unsafe { libc::getuid() } == 0 {
        return; // como root o diretorio "/" e do proprio usuario
    }
    let amb = Ambiente::novo();
    let mut cfg = amb.config();
    cfg.dir = Some("/".into());
    match Cliente::conectar_com(&cfg) {
        Err(ErroConexao::Dir(m)) => assert!(m.contains("pertence ao uid"), "{m}"),
        outro => panic!("esperava recusa por dono: {:?}", outro.err()),
    }
}

#[test]
fn diretorio_com_modo_largo_e_recusado() {
    let amb = Ambiente::novo();
    let larga = amb.raiz.join("larga");
    std::fs::create_dir(&larga).unwrap();
    std::fs::set_permissions(&larga, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = Configuracao {
        dir: Some(larga),
        ..amb.config()
    };
    match Cliente::conectar_com(&cfg) {
        Err(ErroConexao::Dir(m)) => assert!(m.contains("permissao 755"), "{m}"),
        outro => panic!("esperava recusa por modo: {:?}", outro.err()),
    }
}

#[test]
fn evento_chega_por_proximo_evento() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    let r = c.assinar_eventos().unwrap();
    assert!(r["seq"].is_u64());
    let id = run(&c, &opcoes_sh("sleep 30"));
    let fim = Instant::now() + Duration::from_secs(20);
    loop {
        let resto = fim.saturating_duration_since(Instant::now());
        let e = c.proximo_evento(resto).expect("terminal.criado nao chegou");
        if e["tipo"] == "terminal.criado" && e["dados"]["id"] == id.as_str() {
            break;
        }
    }
}

#[test]
fn attach_recebe_snapshot_e_dados() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    let id = run(
        &c,
        &opcoes_sh("printf 'AAA\\n'; read x; echo GOT=$x; sleep 30"),
    );
    esperar_texto(&c, &id, "AAA");
    let a = c.attach(&id, 100, 30).unwrap();
    assert!(a.lider);
    assert_eq!((a.colunas, a.linhas), (100, 30));
    let (evs, acc) = receber_ate(&a, "AAA");
    assert!(
        evs.iter().any(|e| matches!(
            e,
            EventoAnexo::Tamanho {
                colunas: 100,
                linhas: 30,
                lider: true
            }
        )),
        "faltou TAMANHO: {evs:?}"
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, EventoAnexo::Snapshot { .. })),
        "faltou SNAPSHOT"
    );
    assert!(contem(&acc, "AAA"));
    assert_eq!(a.tamanho(), (100, 30, true));
    // Entrada vai ao PTY e a saida volta como DATA.
    a.enviar_entrada(b"abc\r").unwrap();
    let (_, acc) = receber_ate(&a, "GOT=abc");
    assert!(contem(&acc, "GOT=abc"));
    // Resize do lider chega ao PTY.
    a.redimensionar(120, 40).unwrap();
    let fim = Instant::now() + Duration::from_secs(20);
    loop {
        let t = c.ls().unwrap().into_iter().find(|t| t.id == id).unwrap();
        if (t.colunas, t.linhas) == (120, 40) {
            break;
        }
        assert!(Instant::now() < fim, "resize nao chegou: {t:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    a.fechar();
    // O terminal continua vivo depois de fechar o canal.
    assert!(c.ls().unwrap().iter().any(|t| t.id == id && t.vivo));
}

#[test]
fn credito_automatico_deixa_a_saida_grande_passar() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    // Mais de 1 MiB de saida: bem acima da janela de 256 KiB, entao sem CREDIT o daemon para.
    let id = run(
        &c,
        &opcoes_sh("printf 'PRONTO\\n'; sleep 2; seq 1 250000; echo FIMGRANDE; sleep 30"),
    );
    esperar_texto(&c, &id, "PRONTO");
    let a = c.attach(&id, 80, 24).unwrap();
    let (_, acc) = receber_ate(&a, "FIMGRANDE");
    assert!(acc.len() > 1_000_000, "so chegaram {} bytes", acc.len());
    assert!(
        contem(&acc, "FIMGRANDE"),
        "a saida grande travou: {} bytes, fim {:?}",
        acc.len(),
        String::from_utf8_lossy(&acc[acc.len().saturating_sub(80)..])
    );
}

#[test]
fn fim_do_processo_chega_como_close() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    let id = run(&c, &opcoes_sh("sleep 2; echo ADEUS"));
    let a = c.attach(&id, 80, 24).unwrap();
    let (evs, _) = receber_ate(&a, "nunca-aparece");
    assert!(
        evs.iter()
            .any(|e| matches!(e, EventoAnexo::Fim { motivo: Some(m) } if m == "saiu")),
        "faltou CLOSE com motivo: {evs:?}"
    );
}

#[test]
fn opcoes_run_aceita_cwd_rotulo_e_tamanho() {
    let amb = Ambiente::novo();
    let c = amb.conectar();
    let o = OpcoesRun {
        comando: vec!["sh".into(), "-c".into(), "pwd; sleep 30".into()],
        cwd: Some("/".into()),
        rotulo: Some("meu".into()),
        colunas: Some(90),
        linhas: Some(20),
    };
    let id = run(&c, &o);
    let t = c.ls().unwrap().into_iter().find(|t| t.id == id).unwrap();
    assert_eq!(t.rotulo.as_deref(), Some("meu"));
    assert_eq!((t.colunas, t.linhas), (90, 20));
}

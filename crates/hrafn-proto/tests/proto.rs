use hrafn_proto::caminhos::*;
use hrafn_proto::quadro::*;
use hrafn_proto::rpc::*;
use serde_json::json;
use std::path::Path;

fn todos(bytes: &[u8]) -> Vec<Quadro> {
    let mut d = Decodificador::default();
    d.empurrar(bytes);
    let mut v = vec![];
    while let Some(q) = d.proximo().unwrap() {
        v.push(q);
    }
    v
}

#[test]
fn ida_e_volta() {
    for (c, t, corpo) in [
        (0, DATA, b"{}".to_vec()),
        (7, CREDIT, corpo_credito(99).to_vec()),
        (u32::MAX, 200, vec![]),
        (1, DATA, vec![0xff; 70_000]),
    ] {
        let q = todos(&codificar(c, t, &corpo));
        assert_eq!(
            q,
            vec![Quadro {
                canal: c,
                tipo: t,
                corpo
            }]
        );
    }
}

#[test]
fn truncado_em_cada_byte_espera_e_completa() {
    let bytes = codificar(3, DATA, b"abcdef");
    for corte in 0..bytes.len() {
        let mut d = Decodificador::default();
        d.empurrar(&bytes[..corte]);
        assert_eq!(d.proximo().unwrap(), None, "corte {corte}");
        d.empurrar(&bytes[corte..]);
        assert_eq!(d.proximo().unwrap().unwrap().corpo, b"abcdef");
    }
}

#[test]
fn tamanho_gigante_recusado_sem_alocar() {
    let mut h = vec![0, 0, 0, 0, DATA];
    h.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut d = Decodificador::default();
    d.empurrar(&h);
    assert_eq!(d.proximo(), Err(ErroQuadro::Grande(u32::MAX as usize)));
    // exatamente no limite ainda e valido (espera o corpo)
    let mut ok = vec![0, 0, 0, 0, DATA];
    ok.extend_from_slice(&(MAX_PAYLOAD as u32).to_le_bytes());
    let mut d = Decodificador::default();
    d.empurrar(&ok);
    assert_eq!(d.proximo(), Ok(None));
}

#[test]
fn varios_quadros_colados_e_tipo_desconhecido() {
    let mut b = codificar(1, 99, b"x");
    b.extend(codificar(2, DATA, b"yz"));
    let v = todos(&b);
    assert_eq!((v[0].tipo, v[1].canal), (99, 2));
}

#[test]
fn fuzz_hostil_nunca_entra_em_panico() {
    let mut s: u64 = 0x9E3779B97F4A7C15;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for _ in 0..3000 {
        let n = (rnd() % 64) as usize;
        let lixo: Vec<u8> = (0..n).map(|_| rnd() as u8).collect();
        let mut d = Decodificador::default();
        // em pedacos aleatorios
        for p in lixo.chunks(1 + (rnd() % 7) as usize) {
            d.empurrar(p);
            loop {
                match d.proximo() {
                    Ok(Some(q)) => assert!(q.corpo.len() <= MAX_PAYLOAD),
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
        // parsers de corpo tambem nao entram em panico
        let _ = (
            ler_credito(&lixo),
            ler_dimensoes(&lixo),
            ler_snapshot(&lixo),
        );
        let _ = serde_json::from_slice::<Pedido>(&lixo);
    }
}

#[test]
fn corpos_pequenos() {
    assert_eq!(ler_credito(&corpo_credito(5)), Some(5));
    assert_eq!(ler_credito(&[1, 2]), None);
    assert_eq!(ler_dimensoes(&corpo_resize(120, 30)), Some((120, 30)));
    assert_eq!(ler_dimensoes(&corpo_resize(0, 30)), None);
    assert_eq!(ler_dimensoes(&corpo_resize(1001, 30)), None);
    assert_eq!(ler_dimensoes(&corpo_tamanho(80, 24, true)), Some((80, 24)));
    assert_eq!(
        ler_snapshot(&corpo_snapshot(42, b"ab")),
        Some((42, &b"ab"[..]))
    );
    assert_eq!(ler_snapshot(&[1, 2, 3]), None);
}

#[test]
fn hello_aceita_versao_0_e_recusa_desconhecida() {
    let ok = responder_hello(
        json!(1),
        &json!({"versao_proto":0,"nome_cliente":"t","recursos":["x"]}),
        "m-1",
        "0.0.0",
    );
    let r: HelloResultado = serde_json::from_value(ok.result.unwrap()).unwrap();
    assert_eq!((r.versao_proto, r.recursos.len()), (0, 0));
    let no = responder_hello(
        json!(2),
        &json!({"versao_proto":9,"nome_cliente":"t"}),
        "m-1",
        "0.0.0",
    );
    let e = no.error.unwrap();
    assert_eq!(e.code, VERSAO_NAO_SUPORTADA);
    assert_eq!(e.data.unwrap()["suportadas"], json!([0]));
    let ruim = responder_hello(json!(3), &json!({"nome_cliente":"t"}), "m-1", "0.0.0");
    assert_eq!(ruim.error.unwrap().code, PARAMS_INVALIDOS);
}

#[test]
fn pedido_ida_e_volta_e_notificacao_sem_id() {
    let p = Pedido::novo(1, "terminal.ls", json!({}));
    let s = serde_json::to_vec(&p).unwrap();
    assert_eq!(serde_json::from_slice::<Pedido>(&s).unwrap(), p);
    let n: Pedido =
        serde_json::from_str(r#"{"jsonrpc":"2.0","method":"evento","params":{"seq":1}}"#).unwrap();
    assert!(n.id.is_none());
}

#[test]
fn caminhos() {
    assert_eq!(
        dir_execucao(Some("/run/user/1000"), None, 1000),
        Path::new("/run/user/1000/hrafn")
    );
    assert_eq!(
        dir_execucao(None, Some("/var/folders/x"), 501),
        Path::new("/var/folders/x/hrafn-501")
    );
    assert_eq!(dir_execucao(Some(""), None, 7), Path::new("/tmp/hrafn-7"));
    assert_eq!(socket(Path::new("/d")), Path::new("/d/hrafnd.sock"));
}

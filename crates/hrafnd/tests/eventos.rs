//! Testes de integracao de `eventos.assinar`: binario real, holder real. O cliente de teste
//! (`comum`) confere sozinho que o `seq` cresce de um em um a partir da resposta da assinatura.

mod comum;

use comum::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const LONGO: Duration = Duration::from_secs(30);

fn tipo(p: &Value) -> &str {
    p["tipo"].as_str().unwrap()
}

fn terminal_de(p: &Value) -> &str {
    p["dados"]["terminal"].as_str().unwrap_or("")
}

#[test]
fn criado_e_saiu_em_ordem_sem_buraco_e_com_codigo() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let r = c.assinar(json!({}));
    assert!(r["epoca"].as_str().unwrap().starts_with("e-"));
    assert_eq!(r["seq"], 0);
    assert_eq!(r["terminais"], json!([]));

    let mut c2 = conectar(&amb.dir);
    c2.hello();
    let mut ids = Vec::new();
    for i in 0..4 {
        ids.push(c2.run(json!({"comando": ["sh", "-c", format!("exit {i}")]})));
    }
    // Primeiro evento: seq da resposta mais 1 (conferido por `evento`).
    let mut criados = Vec::new();
    let mut saidas: BTreeMap<String, Value> = BTreeMap::new();
    while saidas.len() < ids.len() {
        let p = c.evento(LONGO).expect("evento");
        match tipo(&p) {
            "terminal.criado" => {
                criados.push(p["dados"]["id"].as_str().unwrap().to_string());
                assert_eq!(p["dados"]["vivo"], true);
            }
            "terminal.saiu" => {
                let t = terminal_de(&p).to_string();
                assert!(criados.contains(&t), "saiu antes de criado: {p}");
                assert!(
                    saidas.insert(t, p["dados"].clone()).is_none(),
                    "saiu repetido"
                );
            }
            _ => {}
        }
    }
    assert_eq!(criados, ids, "criados na ordem em que foram pedidos");
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(saidas[id]["codigo"], i as i64, "codigo de {id}");
    }
}

#[test]
fn estado_da_resposta_e_eventos_seguintes_nao_deixam_buraco_nem_repeticao() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let dir = amb.dir.clone();
    // Terminais de iteracoes anteriores continuam listados (mortos).
    let mut conhecidos: BTreeSet<String> = BTreeSet::new();

    for rodada in 0..30u64 {
        let dir2 = dir.clone();
        let criador = std::thread::spawn(move || {
            let mut c = conectar(&dir2);
            c.hello();
            let mut ids = Vec::new();
            for _ in 0..6 {
                ids.push(c.run(json!({"comando": ["printf", "x"]})));
            }
            ids
        });
        // Assina em um ponto variavel da criacao.
        std::thread::sleep(Duration::from_micros((rodada * 1300) % 25_000));
        let mut c = conectar(&amb.dir);
        c.hello();
        let r = c.assinar(json!({}));
        let estado: BTreeMap<String, bool> = r["terminais"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["id"].as_str().unwrap().to_string(),
                    t["vivo"].as_bool().unwrap(),
                )
            })
            .collect();
        let novos = criador.join().unwrap();

        let mut esperam_criado: BTreeSet<String> = novos
            .iter()
            .filter(|t| !estado.contains_key(*t))
            .cloned()
            .collect();
        let mut esperam_saiu: BTreeSet<String> = novos
            .iter()
            .filter(|t| estado.get(*t).copied().unwrap_or(true))
            .cloned()
            .collect();
        for id in &novos {
            conhecidos.insert(id.clone());
        }
        let mut ja_criado: BTreeSet<String> = BTreeSet::new();
        let mut ja_saiu: BTreeSet<String> = BTreeSet::new();
        while !esperam_criado.is_empty() || !esperam_saiu.is_empty() {
            let p = c.evento(LONGO).expect("evento");
            let t = terminal_de(&p).to_string();
            match tipo(&p) {
                "terminal.criado" => {
                    let id = p["dados"]["id"].as_str().unwrap().to_string();
                    assert!(
                        !estado.contains_key(&id),
                        "repeticao: {id} ja estava no estado"
                    );
                    assert!(ja_criado.insert(id.clone()), "criado repetido: {id}");
                    esperam_criado.remove(&id);
                }
                "terminal.saiu" => {
                    assert_ne!(
                        estado.get(&t),
                        Some(&false),
                        "saiu de {t}, que o estado ja dava como morto"
                    );
                    assert!(ja_saiu.insert(t.clone()), "saiu repetido: {t}");
                    esperam_saiu.remove(&t);
                }
                _ => {}
            }
        }
    }
    assert_eq!(conhecidos.len(), 180);
}

#[test]
fn titulo_e_cwd_pelo_programa_so_quando_mudam() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    c.assinar(json!({"tipos": ["terminal.titulo", "terminal.cwd"]}));
    let mut c2 = conectar(&amb.dir);
    c2.hello();
    // O mesmo titulo duas vezes seguidas gera um evento so; depois um titulo diferente.
    let script = "printf '\\033]2;meu titulo\\007'; sleep 0.4; printf '\\033]2;meu titulo\\007'; \
                  sleep 0.4; printf '\\033]7;file:///tmp\\007'; sleep 0.4; \
                  printf '\\033]2;outro\\007'; sleep 30";
    let t = c2.run(json!({"comando": ["sh", "-c", script]}));
    let a = c.evento(LONGO).unwrap();
    assert_eq!((tipo(&a), terminal_de(&a)), ("terminal.titulo", t.as_str()));
    assert_eq!(a["dados"]["titulo"], "meu titulo");
    let b = c.evento(LONGO).unwrap();
    assert_eq!(
        tipo(&b),
        "terminal.cwd",
        "titulo repetido nao deve gerar evento: {b}"
    );
    assert_eq!(b["dados"]["cwd"], "/tmp");
    let d = c.evento(LONGO).unwrap();
    assert_eq!(
        (tipo(&d), d["dados"]["titulo"].as_str()),
        ("terminal.titulo", Some("outro"))
    );

    // Os objetos de terminal passam a trazer os campos.
    let i = c2.info(&t);
    assert_eq!(i["titulo"], "outro");
    assert_eq!(i["cwd"], "/tmp");
    let mut c3 = conectar(&amb.dir);
    c3.hello();
    let r = c3.assinar(json!({}));
    let nova = r["terminais"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == t.as_str())
        .unwrap()
        .clone();
    assert_eq!(nova["titulo"], "outro");
    assert_eq!(nova["cwd"], "/tmp");
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "o nome do processo em primeiro plano so existe no Linux (/proc)"
)]
fn processo_em_primeiro_plano_muda() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    c.assinar(json!({"tipos": ["terminal.processo"]}));
    let mut c2 = conectar(&amb.dir);
    c2.hello();
    let t = c2.run(json!({"comando": ["sh"]}));
    let p = c.esperar_evento(LONGO, |p| terminal_de(p) == t);
    assert_eq!(p["dados"]["processo"], "sh");
    // O shell passa a rodar o sleep: o processo em primeiro plano vira "sleep" e depois
    // volta a "sh" (pela troca de grupo; so confere a ida, que e o que importa).
    c2.ok(
        "terminal.send",
        json!({"terminal": t, "texto": "sleep 8\n"}),
    );
    let p = c.esperar_evento(LONGO, |p| terminal_de(p) == t);
    assert_eq!(p["dados"]["processo"], "sleep");
    assert_eq!(c2.info(&t)["processo"], "sleep");
}

#[test]
fn filtro_de_tipos_e_seq_do_assinante_sem_buraco() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    c.assinar(json!({"tipos": ["terminal.saiu"]}));
    let mut c2 = conectar(&amb.dir);
    c2.hello();
    let a = c2.run(json!({"comando": ["printf", "x"]}));
    let b = c2.run(json!({"comando": ["printf", "y"]}));
    // Chegam so `saiu`, e o seq segue de um em um mesmo com `criado` filtrado no meio.
    let p1 = c.evento(LONGO).unwrap();
    let p2 = c.evento(LONGO).unwrap();
    assert_eq!((tipo(&p1), tipo(&p2)), ("terminal.saiu", "terminal.saiu"));
    let mut vistos = [terminal_de(&p1).to_string(), terminal_de(&p2).to_string()];
    vistos.sort();
    assert_eq!(vistos, [a, b]);
    assert_eq!(p2["seq"].as_u64().unwrap(), p1["seq"].as_u64().unwrap() + 1);
}

#[test]
fn assinar_duas_vezes_na_mesma_conexao_e_erro() {
    let amb = Ambiente::novo();
    let _d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    c.assinar(json!({}));
    assert_eq!(c.erro("eventos.assinar", json!({})), -32602);
    assert_eq!(
        c.erro("eventos.assinar", json!({"tipos": ["terminal.saiu"]})),
        -32602
    );
    // A conexao segue boa e a assinatura original continua valendo.
    c.ok("terminal.ls", json!({}));
    let t = c.run(json!({"comando": ["printf", "x"]}));
    c.esperar_evento(LONGO, |p| {
        tipo(p) == "terminal.criado" && p["dados"]["id"] == t.as_str()
    });
    // Parametros invalidos tambem dao -32602.
    let mut c3 = conectar(&amb.dir);
    c3.hello();
    assert_eq!(c3.erro("eventos.assinar", json!({"tipos": "x"})), -32602);
    // `desde` e aceito e ignorado.
    c3.assinar(json!({"desde": 5}));
}

#[test]
fn assinante_lento_recebe_perdidos_e_nao_atrapalha_ninguem() {
    let amb = Ambiente::novo();
    let _d = amb.subir_com_env(&[("HRAFN_FILA_EVENTOS", "16")]);
    // Lento: assina e nao le o socket.
    let mut lento = conectar(&amb.dir);
    lento.hello();
    lento.assinar(json!({"tipos": ["terminal.criado"]}));
    // Normal: le sempre (so os `saiu`, que sao pequenos).
    let mut normal = conectar(&amb.dir);
    normal.hello();
    normal.assinar(json!({"tipos": ["terminal.saiu"]}));

    // Eventos grandes (o rotulo vai no `criado`) enchem o buffer do socket do lento.
    let gordo = "r".repeat(40_000);
    let mut c = conectar(&amb.dir);
    c.hello();
    let mut ids = Vec::new();
    for _ in 0..60 {
        ids.push(c.run(json!({"comando": ["printf", "x"], "rotulo": gordo})));
    }
    // O daemon e o outro assinante seguem normais.
    let mut saiu = BTreeSet::new();
    while saiu.len() < ids.len() {
        let p = normal
            .evento(LONGO)
            .expect("o assinante normal ficou sem eventos");
        assert_eq!(
            tipo(&p),
            "terminal.saiu",
            "o normal nao deve receber perdidos: {p}"
        );
        saiu.insert(terminal_de(&p).to_string());
    }
    c.ok("terminal.ls", json!({}));

    // O lento le agora: tem de aparecer um `perdidos` com o estado, e dai em diante o que
    // falta por criado/estado cobre todos os terminais, sem repeticao.
    let mut perdidos = None;
    let mut criados_depois = BTreeSet::new();
    let mut antes = BTreeSet::new();
    while let Some(p) = lento.evento(Duration::from_secs(3)) {
        match tipo(&p) {
            "perdidos" => {
                assert!(perdidos.is_none(), "so um perdidos era esperado");
                perdidos = Some(p);
            }
            "terminal.criado" => {
                let id = p["dados"]["id"].as_str().unwrap().to_string();
                let novo = if perdidos.is_some() {
                    criados_depois.insert(id)
                } else {
                    antes.insert(id)
                };
                assert!(novo, "criado repetido: {p}");
            }
            outro => panic!("tipo inesperado: {outro}"),
        }
    }
    let perdidos = perdidos.expect("o assinante lento deveria receber perdidos");
    let no_estado: BTreeSet<String> = perdidos["dados"]["terminais"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    assert!(!no_estado.is_empty());
    assert!(
        no_estado.is_disjoint(&criados_depois),
        "estado e eventos seguintes repetem"
    );
    let todos: BTreeSet<String> = no_estado.union(&criados_depois).cloned().collect();
    assert_eq!(
        todos,
        ids.iter().cloned().collect(),
        "buraco depois do perdidos"
    );
}

#[test]
fn epoca_muda_quando_o_daemon_reinicia() {
    let amb = Ambiente::novo();
    let mut d1 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let e1 = c.assinar(json!({}))["epoca"].as_str().unwrap().to_string();
    let mut c1b = conectar(&amb.dir);
    c1b.hello();
    assert_eq!(
        c1b.assinar(json!({}))["epoca"],
        e1.as_str(),
        "mesma subida, mesma epoca"
    );
    drop((c, c1b));
    d1.matar();
    let _d2 = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    let r = c.assinar(json!({}));
    assert_ne!(r["epoca"], e1.as_str());
    assert_eq!(r["seq"], 0, "o seq recomeca a cada epoca");
}

//! Testes de integracao do attach: canais de terminal, creditos, snapshot, lider e observadores.
//! Binario real, holder real, diretorio proprio. So `sh`, `printf` e `sleep`, que existem igual no
//! Ubuntu do CI e no Fedora.

mod comum;

use comum::*;
use hrafn_proto::quadro::{CLOSE, DATA, SNAPSHOT, TAMANHO, WINDOW};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn subir() -> (Ambiente, Daemon, Cliente) {
    let amb = Ambiente::novo();
    let d = amb.subir();
    let mut c = conectar(&amb.dir);
    c.hello();
    (amb, d, c)
}

fn sh(c: &mut Cliente, script: &str) -> String {
    c.run(json!({"comando": ["sh", "-c", script]}))
}

fn leitura(c: &mut Cliente, t: &str) -> Value {
    c.ok("terminal.read", json!({ "terminal": t }))
}

fn iteracoes(padrao: usize) -> usize {
    std::env::var("HRAFN_ITERACOES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(padrao)
}

/// Consome ate o visor mostrar `trecho` (atalho com o prazo padrao).
fn esperar(c: &mut Cliente, canal: u32, v: &mut Visor, trecho: &str) {
    c.esperar_no_visor(canal, v, trecho, PRAZO);
}

/// Consome ate a saida parar (silencio) e devolve o consumo.
fn drenar(c: &mut Cliente, canal: u32, v: &mut Visor) -> Consumo {
    let mut total = Consumo::default();
    loop {
        let k = c.consumir(canal, v, Duration::from_millis(400), 4096, true);
        total.quadros += k.quadros;
        total.bytes += k.bytes;
        total.fechou |= k.fechou;
        if k.quadros == 0 || k.fechou {
            return total;
        }
    }
}

// ---------------------------------------------------------------- a) basico

#[test]
fn attach_basico_snapshot_dados_e_entrada() {
    let (_amb, _d, mut c) = subir();
    let t = sh(&mut c, "printf 'um\\ndois\\n'; sleep 60");
    c.esperar_texto(&t, "dois", PRAZO);

    let (canal, r) = c.attach(&t, 80, 24);
    assert_eq!(r["lider"], true);
    assert_eq!(
        (r["colunas"].as_u64(), r["linhas"].as_u64()),
        (Some(80), Some(24))
    );
    let mut v = Visor::novo();
    esperar(&mut c, canal, &mut v, "dois");
    // Primeiro TAMANHO (lider), depois SNAPSHOT.
    assert_eq!(v.tamanhos[0], (80, 24, true));
    assert_eq!(v.snapshots, 1);
    let rd = leitura(&mut c, &t);
    assert_eq!(v.texto(), rd["texto"].as_str().unwrap());
    assert_eq!(v.seq, rd["saida_seq"].as_u64().unwrap());

    // DATA do cliente vai ao PTY.
    let t2 = sh(&mut c, "read x; echo eco:$x; sleep 60");
    let (c2, _) = c.attach(&t2, 80, 24);
    let mut v2 = Visor::novo();
    c.enviar_dados(c2, b"abc\n");
    esperar(&mut c, c2, &mut v2, "eco:abc");
    c.esperar_texto(&t2, "eco:abc", PRAZO);
    drenar(&mut c, c2, &mut v2);
    assert_eq!(v2.texto(), c.ler_texto(&t2));
}

// ------------------------------------------------- b) invariante de continuidade

/// Confere que as linhas `L0000123` visiveis sao consecutivas (so a ultima pode estar cortada)
/// e devolve a posicao minima, em bytes de saida, que a tela implica (cada linha ocupa 10 bytes
/// com o `\r\n` do PTY). A posicao real fica em `[minima, minima + 2]`.
fn posicao_da_tela(texto: &str) -> Option<u64> {
    let linhas: Vec<&str> = texto
        .lines()
        .filter(|l| l.starts_with('L') && l[1..].bytes().all(|b| b.is_ascii_digit()))
        .collect();
    let (ultima, antes) = linhas.split_last()?;
    let mut prev: Option<u64> = None;
    for l in antes {
        assert_eq!(l.len(), 8, "linha cortada no meio da tela: {l:?}");
        let n: u64 = l[1..].parse().unwrap();
        if let Some(p) = prev {
            assert_eq!(n, p + 1, "numeracao com buraco ou repeticao: {p} -> {n}");
        }
        prev = Some(n);
    }
    let esperada = prev.map_or(1, |p| p + 1);
    let cheia = format!("L{esperada:07}");
    assert!(
        cheia.starts_with(ultima),
        "ultima linha {ultima:?} nao e prefixo da esperada {cheia:?}"
    );
    Some(10 * (esperada - 1) + ultima.len() as u64)
}

fn conferir_posicao(v: &Visor, onde: &str) {
    if let Some(min) = posicao_da_tela(&v.texto()) {
        assert!(
            (min..=min + 2).contains(&v.seq),
            "{onde}: saida_seq {} fora de [{min}, {}] para a tela\n{}",
            v.seq,
            min + 2,
            v.texto()
        );
    }
}

#[test]
fn continuidade_do_snapshot_em_muitos_ciclos() {
    let (amb, _d, mut c) = subir();
    let parar = amb.dir.join("parar");
    let script = format!(
        "i=0; while [ ! -e {} ]; do i=$((i+1)); printf 'L%07d\\n' $i; done; printf 'FIM\\n'; sleep 60",
        parar.display()
    );
    let t = sh(&mut c, &script);
    c.esperar_texto(&t, "L00", PRAZO);

    let ciclos = iteracoes(1000);
    for ciclo in 0..ciclos {
        let (canal, r) = c.attach(&t, 80, 24);
        assert_eq!(r["lider"], true);
        let mut v = Visor::novo();
        // TAMANHO e SNAPSHOT: a posicao do snapshot tem de bater com a tela dele.
        let k = c.consumir(canal, &mut v, PRAZO, 2, true);
        assert_eq!(k.quadros, 2);
        assert_eq!(v.snapshots, 1);
        conferir_posicao(&v, &format!("ciclo {ciclo}, snapshot"));
        let semente = v.seq_snapshot;

        // Alguns DATA e a posicao final continua batendo com a tela (sem buraco nem repeticao).
        c.consumir(canal, &mut v, Duration::from_millis(500), ciclo % 5, true);
        assert_eq!(v.seq, semente + v.dados.len() as u64);
        conferir_posicao(&v, &format!("ciclo {ciclo}, depois dos DATA"));

        c.detach(canal);
        let rd = leitura(&mut c, &t);
        assert!(
            rd["saida_seq"].as_u64().unwrap() >= v.seq,
            "ciclo {ciclo}: o terminal esta atras do que o cliente recebeu"
        );
    }

    // Ultimo ciclo: para a producao, drena tudo e confere exato.
    let (canal, _) = c.attach(&t, 80, 24);
    let mut v = Visor::novo();
    c.consumir(canal, &mut v, PRAZO, 2, true);
    std::fs::write(&parar, b"").unwrap();
    esperar(&mut c, canal, &mut v, "FIM");
    drenar(&mut c, canal, &mut v);
    let rd = leitura(&mut c, &t);
    assert_eq!(
        v.seq_snapshot + v.dados.len() as u64,
        rd["saida_seq"].as_u64().unwrap(),
        "saida_seq do snapshot mais a soma dos DATA tem de ser o saida_seq do terminal"
    );
    assert_eq!(v.texto(), rd["texto"].as_str().unwrap());
    posicao_da_tela(&v.texto());
}

// ------------------------------------------------------- c) cliente que nao le

#[test]
fn cliente_que_nao_le_nao_trava_ninguem_e_ganha_snapshot_novo() {
    let (amb, _d, mut a) = subir();
    let mut b = conectar(&amb.dir);
    b.hello();

    // ~6,5 MiB de saida, bem acima de MAX_PENDING mais a janela e os buffers do socket.
    let t = sh(
        &mut a,
        "read x; i=0; while [ $i -lt 6500 ]; do i=$((i+1)); printf 'L%07d %01000d\\n' $i 0; done; printf 'FIM\\n'; sleep 60",
    );
    let (canal, _) = a.attach(&t, 80, 24);
    let mut v = Visor::novo();
    a.consumir(canal, &mut v, PRAZO, 2, true);
    a.enviar_dados(canal, b"\n");

    // `a` agora nao le nada. Outro cliente segue sendo atendido, inclusive neste terminal.
    let inicio = Instant::now();
    let t2 = sh(&mut b, "printf outro; sleep 60");
    b.esperar_texto(&t2, "outro", PRAZO);
    assert!(
        b.ok("terminal.ls", json!({}))["terminais"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
    // O PTY do terminal que `a` nao le nao trava: a saida chega inteira ao emulador do daemon.
    b.esperar_texto(&t, "FIM", PRAZO);
    let esperado = Duration::from_secs(3);
    if let Some(resto) = esperado.checked_sub(inicio.elapsed()) {
        std::thread::sleep(resto);
    }

    // Agora `a` le (repondo credito) e recebe um snapshot novo no lugar do que foi descartado.
    esperar(&mut a, canal, &mut v, "FIM");
    drenar(&mut a, canal, &mut v);
    assert!(
        v.snapshots >= 2,
        "esperava um snapshot novo depois do estouro da fila, houve {}",
        v.snapshots
    );
    let rd = leitura(&mut b, &t);
    assert_eq!(v.texto(), rd["texto"].as_str().unwrap());
    assert_eq!(v.seq, rd["saida_seq"].as_u64().unwrap());
}

// ----------------------------------------------------------------- d) creditos

#[test]
fn daemon_nao_passa_da_janela_sem_credito() {
    let (_amb, _d, mut c) = subir();
    // ~440 KiB, mais que a janela de 256 KiB.
    let t = sh(
        &mut c,
        "read x; i=0; while [ $i -lt 4000 ]; do i=$((i+1)); printf 'L%07d %0100d\\n' $i 0; done; sleep 60",
    );
    let (canal, _) = c.attach(&t, 80, 24);
    let mut v = Visor::novo();
    // Sem repor credito: conta o snapshot e tudo o que vier.
    let k = c.consumir(canal, &mut v, PRAZO, 2, false);
    assert_eq!(k.quadros, 2);
    let mut gasto = k.bytes;
    c.enviar_dados(canal, b"\n");
    gasto += c
        .consumir(canal, &mut v, Duration::from_millis(1500), 100_000, false)
        .bytes;
    assert_eq!(
        gasto, WINDOW as u64,
        "sem CREDIT o daemon manda exatamente a janela"
    );

    // CREDIT libera mais, e so o que foi reposto.
    c.enviar_credito(canal, 100_000);
    let k = c.consumir(canal, &mut v, Duration::from_millis(1500), 100_000, false);
    assert_eq!(k.bytes, 100_000);
    // E o que ja chegou continua sendo uma sequencia sem buraco.
    assert_eq!(v.seq, v.seq_snapshot + v.dados.len() as u64);
}

// ---------------------------------------------------- e) lider e observadores

fn esperar_tamanho(c: &mut Cliente, canal: u32, v: &mut Visor, quer: (u16, u16, bool)) {
    let fim = Instant::now() + PRAZO;
    while v.tamanhos.last() != Some(&quer) {
        assert!(
            Instant::now() < fim,
            "TAMANHO {quer:?} nao chegou; chegaram {:?}",
            v.tamanhos
        );
        c.consumir(canal, v, Duration::from_millis(100), 64, true);
    }
}

fn contar(texto: &str, trecho: &str) -> usize {
    texto.matches(trecho).count()
}

#[test]
fn lider_observadores_e_promocao() {
    let (amb, _d, mut a) = subir();
    let mut b = conectar(&amb.dir);
    b.hello();
    let mut c = conectar(&amb.dir);
    c.hello();

    let t = a.run(json!({"comando": ["sh", "-c", "while read x; do stty size; done"]}));
    let (ca, ra) = a.attach(&t, 100, 30);
    assert_eq!(ra["lider"], true);
    let (cb, rb) = b.attach(&t, 60, 20);
    // Observador: a resposta traz o tamanho do lider, nao o dele.
    assert_eq!(rb["lider"], false);
    assert_eq!(
        (rb["colunas"].as_u64(), rb["linhas"].as_u64()),
        (Some(100), Some(30))
    );
    let (cc, rc) = c.attach(&t, 50, 15);
    assert_eq!(rc["lider"], false);

    let (mut va, mut vb, mut vc) = (Visor::novo(), Visor::novo(), Visor::novo());
    a.consumir(ca, &mut va, PRAZO, 2, true);
    b.consumir(cb, &mut vb, PRAZO, 2, true);
    c.consumir(cc, &mut vc, PRAZO, 2, true);
    assert_eq!(va.tamanhos[0], (100, 30, true));
    assert_eq!(vb.tamanhos[0], (100, 30, false));
    assert_eq!(vc.tamanhos[0], (100, 30, false));

    // O PTY tem o tamanho do lider.
    a.enviar_dados(ca, b"\n");
    a.esperar_texto(&t, "30 100", PRAZO);

    // RESIZE de observador e ignorado, e `terminal.resize` dele da -32007.
    b.enviar_resize(cb, 40, 10);
    assert_eq!(
        b.erro(
            "terminal.resize",
            json!({"terminal": t, "colunas": 40, "linhas": 10})
        ),
        -32007
    );
    b.enviar_dados(cb, b"\n");
    let fim = Instant::now() + PRAZO;
    while contar(&a.ler_texto(&t), "30 100") < 2 {
        assert!(
            Instant::now() < fim,
            "a segunda resposta do stty nao chegou"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!a.ler_texto(&t).contains("10 40"));
    assert_eq!(
        a.info(&t)["colunas"].as_u64(),
        Some(100),
        "o ls mostra o tamanho do lider"
    );

    // RESIZE do lider (quadro): todos recebem TAMANHO.
    a.enviar_resize(ca, 90, 25);
    esperar_tamanho(&mut a, ca, &mut va, (90, 25, true));
    esperar_tamanho(&mut b, cb, &mut vb, (90, 25, false));
    esperar_tamanho(&mut c, cc, &mut vc, (90, 25, false));
    // `terminal.resize` do lider por RPC tambem vale, mesmo por outro canal da mesma conexao.
    a.ok(
        "terminal.resize",
        json!({"terminal": t, "colunas": 80, "linhas": 24}),
    );
    esperar_tamanho(&mut b, cb, &mut vb, (80, 24, false));

    // O lider sai: o anexo mais antigo (b, nao c) assume, com o tamanho dele.
    a.detach(ca);
    esperar_tamanho(&mut b, cb, &mut vb, (60, 20, true));
    esperar_tamanho(&mut c, cc, &mut vc, (60, 20, false));
    b.enviar_dados(cb, b"\n");
    c.esperar_texto(&t, "20 60", PRAZO);

    // O lider cai (conexao fechada): c assume.
    drop(b);
    esperar_tamanho(&mut c, cc, &mut vc, (50, 15, true));
    c.enviar_dados(cc, b"\n");
    c.esperar_texto(&t, "15 50", PRAZO);
    // Com c anexado, quem nao esta anexado nao e lider: -32007. Sem anexados, o resize e livre.
    assert_eq!(
        a.erro(
            "terminal.resize",
            json!({"terminal": t, "colunas": 70, "linhas": 21})
        ),
        -32007
    );
    c.detach(cc);
    a.ok(
        "terminal.resize",
        json!({"terminal": t, "colunas": 70, "linhas": 21}),
    );
}

// ----------------------------------------------------- f) varios terminais

#[test]
fn varios_terminais_nao_se_misturam() {
    let (_amb, _d, mut c) = subir();
    let letras = ["A", "B", "C", "D", "E", "F", "G", "H"];
    let mut visores: BTreeMap<u32, Visor> = BTreeMap::new();
    let mut por_letra: BTreeMap<&str, (String, u32)> = BTreeMap::new();
    for l in letras {
        let script = format!(
            "i=0; while [ $i -lt 1500 ]; do i=$((i+1)); printf 'X{l}-%05d\\n' $i; done; printf 'FIM{l}\\n'; sleep 60"
        );
        let t = sh(&mut c, &script);
        let (canal, _) = c.attach(&t, 80, 24);
        visores.insert(canal, Visor::novo());
        por_letra.insert(l, (t, canal));
    }
    let fim = Instant::now() + PRAZO;
    loop {
        let pronto = por_letra.iter().all(|(l, (_, canal))| {
            let v = &visores[canal];
            v.tem_tela() && v.texto().contains(&format!("FIM{l}"))
        });
        if pronto {
            break;
        }
        assert!(Instant::now() < fim, "nem todos os terminais terminaram");
        c.consumir_com(Duration::from_millis(100), 256, true, |q| {
            visores
                .get_mut(&q.canal)
                .expect("canal conhecido")
                .aplicar(q);
        });
    }
    c.consumir_com(Duration::from_millis(300), 100_000, true, |q| {
        visores.get_mut(&q.canal).unwrap().aplicar(q);
    });
    for (l, (t, canal)) in &por_letra {
        let v = &visores[canal];
        for outra in por_letra.keys() {
            if outra == l {
                continue;
            }
            let marca = format!("X{outra}-");
            assert!(!v.texto().contains(&marca), "{l} mostra a saida de {outra}");
            assert!(
                !v.dados.windows(marca.len()).any(|w| w == marca.as_bytes()),
                "DATA de {l} traz bytes de {outra}"
            );
        }
        let rd = leitura(&mut c, t);
        assert_eq!(v.texto(), rd["texto"].as_str().unwrap(), "terminal {l}");
        assert_eq!(v.seq, rd["saida_seq"].as_u64().unwrap(), "terminal {l}");
    }
}

// ------------------------------------------- g) fim, encerrado, desanexar e hostis

#[test]
fn close_saiu_e_attach_em_terminal_encerrado() {
    let (_amb, _d, mut c) = subir();
    let t = sh(&mut c, "printf fim");
    let (canal, _) = c.attach(&t, 80, 24);
    let mut v = Visor::novo();
    let k = c.consumir(canal, &mut v, PRAZO, 1000, true);
    assert!(k.fechou, "esperava CLOSE ao fim do processo");
    assert_eq!(v.motivo_fim.as_deref(), Some("saiu"));
    assert!(v.texto().contains("fim"));
    c.esperar_fim(&t, PRAZO);
    let rd = leitura(&mut c, &t);
    assert_eq!(v.texto(), rd["texto"].as_str().unwrap());
    assert_eq!(v.seq, rd["saida_seq"].as_u64().unwrap());

    // Attach em terminal encerrado: TAMANHO, SNAPSHOT da tela final e CLOSE.
    let (canal2, _) = c.attach(&t, 80, 24);
    let mut quadros = Vec::new();
    let k = c.consumir_com(PRAZO, 100, true, |q| quadros.push((q.canal, q.tipo)));
    assert!(k.fechou);
    assert_eq!(
        quadros,
        vec![(canal2, TAMANHO), (canal2, SNAPSHOT), (canal2, CLOSE)]
    );
}

#[test]
fn conexao_fechada_desanexa_e_promove() {
    let (amb, _d, mut a) = subir();
    let t = sh(&mut a, "sleep 60");
    let (_, r) = a.attach(&t, 80, 24);
    assert_eq!(r["lider"], true);
    drop(a);
    // Quem anexa depois que a conexao caiu volta a ser o lider (a limpeza e assincrona).
    let mut b = conectar(&amb.dir);
    b.hello();
    let fim = Instant::now() + PRAZO;
    loop {
        let (canal, r) = b.attach(&t, 80, 24);
        if r["lider"] == true {
            break;
        }
        b.detach(canal);
        assert!(Instant::now() < fim, "a conexao fechada nao desanexou");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn quadros_hostis_em_canais_de_terminal() {
    let (amb, _d, mut c) = subir();
    let t = sh(&mut c, "while read x; do echo got:$x; done");
    let (canal, _) = c.attach(&t, 80, 24);
    let mut v = Visor::novo();
    c.consumir(canal, &mut v, PRAZO, 2, true);

    c.enviar_dados(99, b"canal que nao existe");
    c.enviar_quadro(99, 1, &[1, 0, 0, 0]);
    c.enviar_quadro(99, 2, &[]);
    c.enviar_quadro(canal, 99, b"tipo desconhecido");
    c.enviar_quadro(canal, 4, &[1, 2, 3, 4, 5]); // TAMANHO so vai do daemon para o cliente
    c.enviar_quadro(canal, 5, b"snapshot de cliente");
    c.enviar_quadro(0, 77, b"tipo desconhecido no canal 0");
    c.enviar_quadro(canal, 3, &[0, 0, 0, 0]); // RESIZE 0x0
    c.enviar_resize(canal, 5000, 5000);
    c.enviar_quadro(canal, 3, &[1, 2, 3]); // RESIZE curto
    c.enviar_quadro(canal, 1, &[1, 2]); // CREDIT curto
    c.enviar_quadro(canal, 1, &[]);
    c.enviar_close(77);
    c.enviar_dados(canal, b"oi\n");
    esperar(&mut c, canal, &mut v, "got:oi");
    let i = c.info(&t);
    assert_eq!(i["vivo"], true);
    assert_eq!(
        (i["colunas"].as_u64(), i["linhas"].as_u64()),
        (Some(80), Some(24))
    );

    // Tamanho de quadro absurdo fecha so aquela conexao; o daemon segue.
    c.enviar_bruto(&[1, 0, 0, 0, DATA, 0xff, 0xff, 0xff, 0xff]);
    let fim = Instant::now() + PRAZO;
    while !c.fechada {
        c.proximo_canal(Duration::from_millis(200));
        assert!(Instant::now() < fim, "a conexao nao foi fechada");
    }
    let mut d = conectar(&amb.dir);
    d.hello();
    assert_eq!(d.info(&t)["vivo"], true);
    let (canal2, _) = d.attach(&t, 80, 24);
    let mut v2 = Visor::novo();
    d.enviar_dados(canal2, b"ola\n");
    esperar(&mut d, canal2, &mut v2, "got:ola");
}

#[test]
fn detach_de_canal_inexistente_e_attach_invalido() {
    let (_amb, _d, mut c) = subir();
    assert_eq!(c.erro("terminal.detach", json!({"canal": 42})), -32005);
    assert_eq!(c.erro("terminal.detach", json!({})), -32602);
    assert_eq!(
        c.erro(
            "terminal.attach",
            json!({"terminal": "t999", "colunas": 80, "linhas": 24})
        ),
        -32003
    );
    let t = sh(&mut c, "sleep 60");
    assert_eq!(
        c.erro(
            "terminal.attach",
            json!({"terminal": t, "colunas": 0, "linhas": 24})
        ),
        -32602
    );
    assert_eq!(c.erro("terminal.attach", json!({"terminal": t})), -32602);
    // `desde` e aceito e ignorado.
    let v = c.ok(
        "terminal.attach",
        json!({"terminal": t, "colunas": 80, "linhas": 24, "desde": 12345}),
    );
    assert_eq!(v["modo"], "snapshot");
    let canal = v["canal"].as_u64().unwrap() as u32;
    c.prox_canal = canal + 1;
    c.ok("terminal.detach", json!({ "canal": canal }));
    assert_eq!(c.erro("terminal.detach", json!({"canal": canal})), -32005);
    // `terminal.resize` sem anexados vale.
    c.ok(
        "terminal.resize",
        json!({"terminal": t, "colunas": 70, "linhas": 20}),
    );
}

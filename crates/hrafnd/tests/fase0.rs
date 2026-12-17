//! Testes de integracao do binario `fase0`: caixa-preta, rodando o executavel de verdade.
//! Dependem de sh, bash, stty e env: so rodam em Unix (Windows entra na Fase 1).
#![cfg(unix)]

use std::process::{Command, Output};

fn fase0(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fase0"))
        .args(args)
        .output()
        .expect("rodar fase0")
}

fn saida(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn imprime_a_grade_de_um_comando_simples() {
    let o = fase0(&["--", "sh", "-c", "printf 'ola\\r\\nmundo'"]);
    assert!(o.status.success());
    assert_eq!(saida(&o), "ola\nmundo\n");
}

#[test]
fn sequencias_de_cor_nao_vazam_para_o_texto() {
    let o = fase0(&["--", "sh", "-c", "printf '\\033[31mvermelho\\033[0m ok'"]);
    assert_eq!(saida(&o), "vermelho ok\n");
}

#[test]
fn respeita_o_tamanho_pedido() {
    let o = fase0(&[
        "--colunas",
        "33",
        "--linhas",
        "7",
        "--",
        "sh",
        "-c",
        "stty size",
    ]);
    assert_eq!(saida(&o), "7 33\n");
}

#[test]
fn le_o_prompt_de_um_shell_interativo_pela_grade() {
    let o = fase0(&[
        "--silencio-ms",
        "700",
        "--",
        "env",
        "PS1=pronto> ",
        "bash",
        "--norc",
        "--noprofile",
        "-i",
    ]);
    assert!(
        o.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(saida(&o).contains("pronto>"), "grade: {:?}", saida(&o));
}

#[test]
fn shell_padrao_mostra_algum_prompt() {
    // SHELL fixo para nao depender do shell nem dos arquivos de configuracao de quem roda.
    let o = Command::new(env!("CARGO_BIN_EXE_fase0"))
        .args(["--silencio-ms", "700"])
        .env("SHELL", "/bin/sh")
        .output()
        .expect("rodar fase0");
    assert!(o.status.success());
    assert!(
        !saida(&o).trim().is_empty(),
        "o shell padrao nao mostrou nada"
    );
}

#[test]
fn argumento_desconhecido_e_erro() {
    let o = fase0(&["--nao-existe"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("argumento desconhecido"));
}

#[test]
fn tamanho_zero_e_erro() {
    let o = fase0(&["--colunas", "0"]);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn programa_inexistente_e_erro() {
    let o = fase0(&["--", "/nao/existe/hrafn"]);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn saida_grande_mostra_o_fim_da_rolagem() {
    let o = fase0(&["--limite-s", "30", "--", "seq", "1", "100000"]);
    assert!(o.status.success());
    let texto = saida(&o);
    assert!(texto.trim_end().ends_with("100000"), "grade: {texto:?}");
    assert!(
        texto.starts_with("99978\n"),
        "primeira linha da grade: {texto:?}"
    );
}

#[test]
fn consulta_ao_terminal_nao_trava_o_programa() {
    // O programa pergunta quem e o terminal (DA1) e so segue depois; precisa receber resposta.
    let o = fase0(&[
        "--",
        "bash",
        "-c",
        "printf '\\033[c'; read -t 3 -r -d c resposta && printf 'recebeu' || printf 'semresposta'",
    ]);
    assert!(o.status.success());
    assert!(saida(&o).contains("recebeu"), "grade: {:?}", saida(&o));
}

#[test]
fn limite_de_tempo_encerra_programa_que_nao_termina() {
    let inicio = std::time::Instant::now();
    let o = fase0(&["--limite-s", "1", "--", "sleep", "30"]);
    assert!(o.status.success());
    assert!(
        inicio.elapsed() < std::time::Duration::from_secs(10),
        "demorou {:?}",
        inicio.elapsed()
    );
}

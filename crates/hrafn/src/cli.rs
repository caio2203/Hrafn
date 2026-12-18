//! Interpretacao dos argumentos da linha de comando (sem clap) e o texto de ajuda.

use crate::teclas::{ler_chave, ChaveDesanexar, CTRL_BARRA_INVERTIDA};
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Comando {
    Run {
        colunas: Option<u16>,
        linhas: Option<u16>,
        cwd: Option<String>,
        rotulo: Option<String>,
        comando: Vec<String>,
    },
    Ls,
    Send {
        terminal: String,
        texto: String,
        enter: bool,
    },
    Read {
        terminal: String,
        historico: bool,
    },
    Kill {
        terminal: String,
    },
    Connect,
    Attach {
        terminal: String,
        chave: ChaveDesanexar,
    },
    Ajuda,
}

#[derive(Debug, PartialEq)]
pub struct Linha {
    pub dir: Option<PathBuf>,
    pub comando: Comando,
}

pub const AJUDA: &str = "\
hrafn: linha de comando do Hrafn (protocolo v0)

Uso:
  hrafn [--dir DIR] COMANDO [opções]

Comandos:
  run [--cols N] [--rows N] [--cwd DIR] [--label NOME] [--] [COMANDO...]
      Cria um terminal no daemon e imprime o id. Sem COMANDO abre o shell padrão.
  ls
      Lista os terminais: id, estado, pid, título e processo.
  send [--no-enter] TERMINAL TEXTO...
      Escreve o texto no terminal e acrescenta Enter (use --no-enter para não acrescentar).
      O texto vai como está: não há interpretação de escapes.
  read [--history] TERMINAL
      Imprime o texto da tela do terminal (com o histórico, se --history).
  kill TERMINAL
      Pede o encerramento (SIGTERM) do processo do terminal.
  attach [--detach-key ctrl+X] TERMINAL
      Liga este terminal ao terminal do daemon, em modo raw. A tecla de desanexar é
      Ctrl+\\ (padrão); --detach-key a troca (ctrl+LETRA, ou ctrl+ com um de @ [ \\ ] ^ _).
      Ao desanexar, ou quando o processo termina, o terminal local é restaurado.
  connect
      Liga a entrada e a saída padrão ao socket do daemon, byte a byte, sem interpretar
      nada (é o que `ssh MÁQUINA hrafn connect` usará). Sobe o daemon se preciso.

Opções globais:
  --dir DIR   diretório de execução do daemon (padrão: $HRAFN_DIR, depois
              $XDG_RUNTIME_DIR/hrafn, depois $TMPDIR/hrafn-UID)
  -h, --help  mostra esta ajuda

Ambiente: HRAFN_DIR, HRAFN_HRAFND (caminho do hrafnd), HRAFN_HOLDER (caminho do hrafn-holder).
O daemon é iniciado sozinho quando não está rodando.

Códigos de saída: 0 sucesso (no attach, também ao desanexar); 1 erro de uso ou do daemon.

AVISO DE SEGURANÇA: read e attach repassam bytes arbitrários do terminal do daemon para o seu
terminal, sem filtrar, incluindo sequências de escape (título da janela, área de transferência,
OSC e outras). Um programa malicioso rodando em um terminal pode usá-las contra o terminal de
quem olha. Só use read e attach em terminais cujo conteúdo você confia.
";

fn numero(nome: &str, v: Option<String>) -> Result<u16, String> {
    let v = v.ok_or_else(|| format!("{nome} pede um número"))?;
    match v.parse::<u16>() {
        Ok(n) if (1..=1000).contains(&n) => Ok(n),
        _ => Err(format!("{nome} deve ficar entre 1 e 1000 (recebi {v:?})")),
    }
}

fn valor(nome: &str, v: Option<String>) -> Result<String, String> {
    v.ok_or_else(|| format!("{nome} pede um valor"))
}

pub fn interpretar(args: Vec<String>) -> Result<Linha, String> {
    let mut dir = None;
    let mut it = args.into_iter().peekable();
    // Opcoes globais antes do comando.
    let nome = loop {
        match it.next() {
            None => return Err("falta o comando (veja hrafn --help)".into()),
            Some(a) if a == "--dir" => dir = Some(PathBuf::from(valor("--dir", it.next())?)),
            Some(a) if a == "-h" || a == "--help" || a == "help" => {
                return Ok(Linha {
                    dir,
                    comando: Comando::Ajuda,
                })
            }
            Some(a) => break a,
        }
    };
    let resto: Vec<String> = it.collect();
    if resto.iter().any(|a| a == "-h" || a == "--help") && nome != "run" && nome != "send" {
        return Ok(Linha {
            dir,
            comando: Comando::Ajuda,
        });
    }
    let comando = match nome.as_str() {
        "run" => run(resto)?,
        "ls" => {
            sem_argumentos("ls", &resto)?;
            Comando::Ls
        }
        "connect" => {
            sem_argumentos("connect", &resto)?;
            Comando::Connect
        }
        "kill" => Comando::Kill {
            terminal: so_terminal("kill", resto)?,
        },
        "read" => {
            let mut historico = false;
            let mut pos = Vec::new();
            for a in resto {
                if a == "--history" {
                    historico = true;
                } else if a.starts_with('-') {
                    return Err(format!("read: opção desconhecida: {a}"));
                } else {
                    pos.push(a);
                }
            }
            Comando::Read {
                terminal: so_terminal("read", pos)?,
                historico,
            }
        }
        "send" => send(resto)?,
        "attach" => {
            let mut chave = CTRL_BARRA_INVERTIDA;
            let mut pos = Vec::new();
            let mut it = resto.into_iter();
            while let Some(a) = it.next() {
                if a == "--detach-key" {
                    chave = ler_chave(&valor("--detach-key", it.next())?)?;
                } else if a.starts_with('-') {
                    return Err(format!("attach: opção desconhecida: {a}"));
                } else {
                    pos.push(a);
                }
            }
            Comando::Attach {
                terminal: so_terminal("attach", pos)?,
                chave,
            }
        }
        outro => return Err(format!("comando desconhecido: {outro} (veja hrafn --help)")),
    };
    Ok(Linha { dir, comando })
}

fn sem_argumentos(nome: &str, resto: &[String]) -> Result<(), String> {
    match resto.first() {
        None => Ok(()),
        Some(a) => Err(format!("{nome}: argumento inesperado: {a}")),
    }
}

fn so_terminal(nome: &str, mut pos: Vec<String>) -> Result<String, String> {
    match pos.len() {
        1 => Ok(pos.remove(0)),
        0 => Err(format!("{nome}: falta o id do terminal")),
        _ => Err(format!("{nome}: argumento inesperado: {}", pos[1])),
    }
}

fn run(resto: Vec<String>) -> Result<Comando, String> {
    let (mut colunas, mut linhas, mut cwd, mut rotulo) = (None, None, None, None);
    let mut it = resto.into_iter();
    let mut comando = Vec::new();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cols" => colunas = Some(numero("--cols", it.next())?),
            "--rows" => linhas = Some(numero("--rows", it.next())?),
            "--cwd" => cwd = Some(valor("--cwd", it.next())?),
            "--label" => rotulo = Some(valor("--label", it.next())?),
            "--" => {
                comando.extend(it.by_ref());
            }
            "-h" | "--help" => return Err("use hrafn --help".into()),
            s if s.starts_with('-') => return Err(format!("run: opção desconhecida: {s}")),
            _ => {
                comando.push(a);
                comando.extend(it.by_ref());
            }
        }
    }
    Ok(Comando::Run {
        colunas,
        linhas,
        cwd,
        rotulo,
        comando,
    })
}

fn send(resto: Vec<String>) -> Result<Comando, String> {
    let mut enter = true;
    let mut it = resto.into_iter();
    let mut terminal = None;
    let mut texto: Vec<String> = Vec::new();
    while let Some(a) = it.next() {
        if a == "--" {
            if terminal.is_none() {
                terminal = it.next();
            }
            texto.extend(it.by_ref());
        } else if a == "--no-enter" {
            enter = false;
        } else if terminal.is_none() {
            if a.starts_with('-') {
                return Err(format!("send: opção desconhecida: {a}"));
            }
            terminal = Some(a);
        } else {
            texto.push(a);
        }
    }
    let terminal = terminal.ok_or("send: falta o id do terminal")?;
    if texto.is_empty() && !enter {
        return Err("send: falta o texto (com --no-enter ele é obrigatório)".into());
    }
    Ok(Comando::Send {
        terminal,
        texto: texto.join(" "),
        enter,
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn run_com_opcoes_e_comando() {
        let l = interpretar(v(&[
            "run", "--cols", "100", "--label", "x", "--", "ls", "-la",
        ]))
        .unwrap();
        assert_eq!(
            l.comando,
            Comando::Run {
                colunas: Some(100),
                linhas: None,
                cwd: None,
                rotulo: Some("x".into()),
                comando: v(&["ls", "-la"]),
            }
        );
        // Sem `--`, o primeiro argumento que nao e opcao comeca o comando.
        match interpretar(v(&["run", "sh", "-c", "echo oi"]))
            .unwrap()
            .comando
        {
            Comando::Run { comando, .. } => assert_eq!(comando, v(&["sh", "-c", "echo oi"])),
            outro => panic!("{outro:?}"),
        }
        assert!(matches!(
            interpretar(v(&["run"])).unwrap().comando,
            Comando::Run { comando, .. } if comando.is_empty()
        ));
        assert!(interpretar(v(&["run", "--cols", "0"])).is_err());
        assert!(interpretar(v(&["run", "--cols", "abc"])).is_err());
        assert!(interpretar(v(&["run", "--bobagem"])).is_err());
    }

    #[test]
    fn send_acrescenta_enter_por_padrao() {
        let l = interpretar(v(&["send", "t1", "echo", "oi"])).unwrap();
        assert_eq!(
            l.comando,
            Comando::Send {
                terminal: "t1".into(),
                texto: "echo oi".into(),
                enter: true
            }
        );
        let l = interpretar(v(&["send", "--no-enter", "t1", "abc"])).unwrap();
        assert!(matches!(l.comando, Comando::Send { enter: false, .. }));
        assert!(interpretar(v(&["send", "--no-enter", "t1"])).is_err());
        assert!(interpretar(v(&["send"])).is_err());
    }

    #[test]
    fn dir_global_ajuda_e_erros() {
        let l = interpretar(v(&["--dir", "/x", "ls"])).unwrap();
        assert_eq!(l.dir, Some(PathBuf::from("/x")));
        assert_eq!(l.comando, Comando::Ls);
        assert_eq!(interpretar(v(&["--help"])).unwrap().comando, Comando::Ajuda);
        assert_eq!(
            interpretar(v(&["ls", "--help"])).unwrap().comando,
            Comando::Ajuda
        );
        assert!(interpretar(v(&[])).is_err());
        assert!(interpretar(v(&["voar"])).is_err());
        assert!(interpretar(v(&["ls", "x"])).is_err());
        assert!(interpretar(v(&["kill"])).is_err());
        assert!(interpretar(v(&["kill", "a", "b"])).is_err());
        assert!(interpretar(v(&["--dir"])).is_err());
    }

    #[test]
    fn attach_e_read_aceitam_suas_opcoes() {
        match interpretar(v(&["attach", "--detach-key", "ctrl+q", "t3"]))
            .unwrap()
            .comando
        {
            Comando::Attach { terminal, chave } => {
                assert_eq!(terminal, "t3");
                assert_eq!(chave.byte, 0x11);
            }
            outro => panic!("{outro:?}"),
        }
        assert!(interpretar(v(&["attach", "--detach-key", "ctrl+m", "t3"])).is_err());
        assert!(matches!(
            interpretar(v(&["read", "--history", "t3"]))
                .unwrap()
                .comando,
            Comando::Read {
                historico: true,
                ..
            }
        ));
    }

    #[test]
    fn ajuda_traz_o_aviso_de_seguranca() {
        assert!(AJUDA.contains("AVISO DE SEGURANÇA"));
        assert!(AJUDA.contains("sem filtrar"));
        assert!(AJUDA.contains("Ctrl+\\"));
    }
}

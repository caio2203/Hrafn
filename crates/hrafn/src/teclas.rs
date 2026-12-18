// Origem: baseado em `find_detach`, `incomplete_tail` e `RESET` de crates/herdr-core/src/attach.rs
// do herdr-core (https://github.com/herdrdev/herdr-core, commit 0a7e36a, Apache License 2.0).
// Alteracoes: nomes e comentarios em portugues; `ChaveDesanexar` e o seu parser vem de
// `Config::detach_key` (config.rs) sem o tipo de erro RPC e sem aceitar teclas que o terminal
// confunde com Enter, Tab ou Esc; o `RESET` e uma versao menor (sem as consultas de cor, sem o
// restante da lista de modos do Ghostty); `cauda_incompleta` e `achar_desanexar` ganharam testes
// proprios. Nao foram trazidos `ASK_DISPLAY` nem `take_replies`: a CLI nao emula nada.

//! Pecas puras do `attach`: tecla de desanexar, corte de sequencias de escape e o reset do terminal.

/// Tecla de desanexar: um byte de controle (Ctrl+letra) e o codigo da tecla nos protocolos de
/// teclado estendidos (Kitty `CSI codigo;mods u` e modifyOtherKeys `CSI 27;mods;codigo ~`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChaveDesanexar {
    pub byte: u8,
    pub codigo: u32,
}

/// Padrao: Ctrl+\ (byte 0x1c).
pub const CTRL_BARRA_INVERTIDA: ChaveDesanexar = ChaveDesanexar {
    byte: 0x1c,
    codigo: 92,
};

/// Le `ctrl+<letra>` ou `ctrl+<um de @[\]^_>`. Recusa as teclas que o terminal manda como Enter,
/// Tab e Esc (ctrl+i, ctrl+j, ctrl+m, ctrl+[), porque desanexariam ao digitar Enter.
pub fn ler_chave(spec: &str) -> Result<ChaveDesanexar, String> {
    let erro = || {
        format!(
            "tecla de desanexar invalida: {spec:?} (use algo como \"ctrl+\\\\\", \"ctrl+]\" ou \"ctrl+q\")"
        )
    };
    let resto = spec.strip_prefix("ctrl+").ok_or_else(erro)?;
    let mut cs = resto.chars();
    let c = cs.next().ok_or_else(erro)?.to_ascii_lowercase();
    if cs.next().is_some() || !(c.is_ascii_lowercase() || "@[\\]^_".contains(c)) {
        return Err(erro());
    }
    if "ijm[".contains(c) {
        return Err(format!(
            "tecla de desanexar invalida: {spec:?} (o terminal a envia como Enter, Tab ou Esc)"
        ));
    }
    Ok(ChaveDesanexar {
        byte: c as u8 & 0x1f,
        codigo: c as u32,
    })
}

/// Onde a tecla de desanexar comeca em `entrada`: como byte de controle, como Kitty
/// `CSI codigo;mods[:evento]u` (pressionar ou repetir; teclas de trava ignoradas) ou como
/// modifyOtherKeys `CSI 27;mods;codigo~`. Soltar a tecla (evento 3) nao conta.
pub fn achar_desanexar(entrada: &[u8], chave: ChaveDesanexar) -> Option<usize> {
    let codigo = chave.codigo.to_string();
    // Modificadores: so Ctrl (4), ignorando as travas Caps Lock (64) e Num Lock (128).
    let so_ctrl = |mods: &str| {
        mods.parse::<u32>()
            .is_ok_and(|m| m >= 1 && (m - 1) & !(64 | 128) == 4)
    };
    (0..entrada.len()).find(|&i| {
        if entrada[i] == chave.byte {
            return true;
        }
        let Some(resto) = entrada[i..].strip_prefix(b"\x1b[") else {
            return false;
        };
        let Some(fim) = resto.iter().position(|b| (0x40..=0x7e).contains(b)) else {
            return false;
        };
        let Ok(params) = std::str::from_utf8(&resto[..fim]) else {
            return false;
        };
        let campos: Vec<&str> = params.split(';').collect();
        match (resto[fim], campos.as_slice()) {
            (b'u', [tecla, mods, ..]) => {
                let (mods, evento) = mods.split_once(':').unwrap_or((mods, "1"));
                tecla.split(':').next() == Some(codigo.as_str()) && so_ctrl(mods) && evento != "3"
            }
            (b'~', ["27", mods, tecla]) => *tecla == codigo && so_ctrl(mods),
            _ => false,
        }
    })
}

/// Onde comeca uma sequencia de escape que ainda nao chegou inteira no fim de `entrada`
/// (`entrada.len()` se nao ha): uma leitura nao entrega as sequencias inteiras. Quem segura essa
/// cauda decide, pelo relogio, se era um Esc sozinho.
pub fn cauda_incompleta(entrada: &[u8]) -> usize {
    let mut pos = 0;
    while let Some(achou) = entrada[pos..].iter().position(|b| *b == 0x1b) {
        let esc = pos + achou;
        let resto = &entrada[esc + 1..];
        // Tamanho da sequencia depois do ESC, se ela esta toda aqui.
        let tam = match resto.first() {
            None => None,
            // CSI: parametros e um byte final.
            Some(b'[') => resto[1..]
                .iter()
                .position(|b| (0x40..=0x7e).contains(b))
                .map(|p| p + 2),
            // OSC, DCS e APC: ate BEL ou ST. Uma sequencia sem fim passa em vez de ficar presa.
            Some(b']' | b'P' | b'_') => (1..resto.len())
                .find_map(|j| match resto[j] {
                    0x07 => Some(j + 1),
                    0x1b if resto.get(j + 1) == Some(&b'\\') => Some(j + 2),
                    _ => None,
                })
                .or((resto.len() > 512).then_some(resto.len())),
            Some(b'O') => (resto.len() >= 2).then_some(2),
            Some(_) => Some(1),
        };
        match tam {
            Some(n) => pos = esc + 1 + n,
            None => return esc,
        }
    }
    entrada.len()
}

/// Desfaz o que o programa pode ter mudado no terminal de fora: saida sincronizada (que congela a
/// tela) primeiro, teclado Kitty e modifyOtherKeys, saida da tela alternativa, rato, foco, colar
/// entre aspas, cursor visivel, regiao de rolagem, estilo do cursor, conjunto de caracteres e SGR.
/// A regiao de rolagem leva o cursor para o inicio, entao a posicao e salva em volta (ESC 7 e 8):
/// o proximo prompt segue a ultima linha do programa.
pub const RESET: &[u8] =
    b"\x1b[?2026l\x1b[=0;1u\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b[=0;1u\x1b[>4;0m\
\x1b7\x1b[?1l\x1b>\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1004l\
\x1b[?2004l\x1b[?7h\x1b[?25h\x1b[r\x1b8\x1b[0 q\x1b(B\x1b[0m\r\n";

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn desanexar_acha_a_tecla_em_todas_as_codificacoes() {
        for entrada in [
            &b"ab\x1c"[..],
            b"ab\x1b[92;5u",
            b"ab\x1b[92;5:1u",
            b"ab\x1b[92;69u",
            b"ab\x1b[92;133:2u",
            b"ab\x1b[27;5;92~",
        ] {
            assert_eq!(
                achar_desanexar(entrada, CTRL_BARRA_INVERTIDA),
                Some(2),
                "{:?}",
                String::from_utf8_lossy(entrada)
            );
        }
        for entrada in [
            &b"\x1b[92;5:3u"[..],
            b"\x1b[92;7u",
            b"\x1b[93;5u",
            b"\x1b[92u",
            b"\\",
            b"abc",
        ] {
            assert_eq!(
                achar_desanexar(entrada, CTRL_BARRA_INVERTIDA),
                None,
                "{:?}",
                String::from_utf8_lossy(entrada)
            );
        }
    }

    #[test]
    fn cauda_incompleta_segura_so_o_que_falta() {
        assert_eq!(cauda_incompleta(b"ab\x1b[92;"), 2);
        assert_eq!(cauda_incompleta(b"ab\x1b]11;rgb:ff"), 2);
        assert_eq!(cauda_incompleta(b"ab\x1b]11;rgb:ff\x1b"), 2);
        assert_eq!(cauda_incompleta(b"\x1b[Aab\x1b[1;5"), 5);
        assert_eq!(cauda_incompleta(b"ab\x1b"), 2);
        assert_eq!(cauda_incompleta(b"ab\x1b[A"), 5);
        assert_eq!(cauda_incompleta(b"\x1b]11;rgb:ff\x1b\\x"), 14);
        assert_eq!(cauda_incompleta(b"\x1bx"), 2);
        assert_eq!(cauda_incompleta(b"sem escape"), 10);
        let longa = [b"\x1b]0;".as_slice(), &[b'x'; 600]].concat();
        assert_eq!(
            cauda_incompleta(&longa),
            longa.len(),
            "sequencia sem fim passa"
        );
    }

    #[test]
    fn chave_padrao_e_configuravel() {
        assert_eq!(ler_chave("ctrl+\\").unwrap(), CTRL_BARRA_INVERTIDA);
        assert_eq!(
            ler_chave("ctrl+q").unwrap(),
            ChaveDesanexar {
                byte: 0x11,
                codigo: 113
            }
        );
        assert_eq!(ler_chave("ctrl+]").unwrap().byte, 0x1d);
        for ruim in [
            "", "ctrl+", "q", "ctrl+qq", "ctrl+m", "ctrl+[", "ctrl+1", "alt+q",
        ] {
            assert!(ler_chave(ruim).is_err(), "{ruim:?} deveria ser recusada");
        }
    }

    #[test]
    fn reset_desliga_o_que_o_programa_liga() {
        let r = String::from_utf8_lossy(RESET);
        for modo in [
            "?1049l", "?1000l", "?1006l", "?2004l", "?1004l", "?25h", "[0m",
        ] {
            assert!(r.contains(modo), "RESET sem {modo}");
        }
    }
}

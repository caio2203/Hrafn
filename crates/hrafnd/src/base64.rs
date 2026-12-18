//! Decodificador base64 padrao (RFC 4648, com ou sem preenchimento) para `terminal.send`.

fn valor(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decodifica `texto`; `None` se houver caractere fora do alfabeto ou tamanho impossivel.
pub fn decodificar(texto: &str) -> Option<Vec<u8>> {
    let limpo = texto.trim_end_matches('=').as_bytes();
    if limpo.len() % 4 == 1 {
        return None;
    }
    let mut saida = Vec::with_capacity(limpo.len() * 3 / 4);
    for bloco in limpo.chunks(4) {
        let mut acc = 0u32;
        for &c in bloco {
            acc = (acc << 6) | u32::from(valor(c)?);
        }
        acc <<= 6 * (4 - bloco.len()) as u32;
        let bytes = acc.to_be_bytes();
        saida.extend_from_slice(&bytes[1..bloco.len()]);
    }
    Some(saida)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn casos_conhecidos() {
        assert_eq!(decodificar("").unwrap(), b"");
        assert_eq!(decodificar("Zg==").unwrap(), b"f");
        assert_eq!(decodificar("Zm8=").unwrap(), b"fo");
        assert_eq!(decodificar("Zm9v").unwrap(), b"foo");
        assert_eq!(decodificar("Zm9vYg").unwrap(), b"foob");
        assert_eq!(decodificar("Zm9vYmFy").unwrap(), b"foobar");
    }

    #[test]
    fn rejeita_lixo() {
        assert!(decodificar("Z").is_none());
        assert!(decodificar("Zm9v!").is_none());
    }
}

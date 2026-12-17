//! Gerador aleatorio e entrada hostil compartilhados pelos testes de propriedade.
#![allow(dead_code)]

/// Gerador xorshift64*: sem dependencias externas e totalmente deterministico.
pub struct Aleatorio(pub u64);

impl Aleatorio {
    pub fn novo(semente: u64) -> Self {
        Self(semente.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn proximo(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn ate(&mut self, limite: usize) -> usize {
        (self.proximo() % limite as u64) as usize
    }
    pub fn faixa(&mut self, minimo: usize, maximo: usize) -> usize {
        minimo + self.ate(maximo - minimo + 1)
    }
}

/// Trechos que um terminal de verdade recebe: texto, controles, CSI, OSC, UTF-8 e lixo.
pub fn gerar_entrada(r: &mut Aleatorio, tamanho_max: usize) -> Vec<u8> {
    let alvo = r.faixa(0, tamanho_max);
    let mut saida = Vec::with_capacity(alvo + 16);
    while saida.len() < alvo {
        match r.ate(10) {
            0 | 1 => {
                for _ in 0..r.faixa(1, 20) {
                    saida.push(0x20 + r.ate(0x5F) as u8);
                }
            }
            2 => saida.extend_from_slice(b"\r\n"),
            3 => saida.push([0x07, 0x08, 0x09, 0x0B, 0x0C, 0x0E, 0x0F, 0x1A][r.ate(8)]),
            4 | 5 => {
                // CSI com parametros numericos: ESC [ n ; m <final>
                saida.extend_from_slice(b"\x1b[");
                for i in 0..r.ate(4) {
                    if i > 0 {
                        saida.push(b';');
                    }
                    saida.extend_from_slice(r.ate(300).to_string().as_bytes());
                }
                let finais = b"@ABCDEFGHJKLMPSTXZ`abdefghlmnpqrstu";
                saida.push(finais[r.ate(finais.len())]);
            }
            6 => {
                // OSC terminado por BEL ou ST
                saida.extend_from_slice(b"\x1b]");
                saida.extend_from_slice(r.ate(10).to_string().as_bytes());
                saida.push(b';');
                for _ in 0..r.ate(30) {
                    saida.push(b'a' + r.ate(26) as u8);
                }
                if r.ate(2) == 0 {
                    saida.push(0x07);
                } else {
                    saida.extend_from_slice(b"\x1b\\");
                }
            }
            7 => {
                let trecho = [
                    "日本語",
                    "é",
                    "e\u{301}",
                    "👨\u{200d}👩\u{200d}👧",
                    "ñ",
                    "🙂",
                    "\u{200b}",
                ];
                saida.extend_from_slice(trecho[r.ate(trecho.len())].as_bytes());
            }
            8 => {
                // Lixo: bytes arbitrarios, inclusive UTF-8 invalido.
                for _ in 0..r.faixa(1, 8) {
                    saida.push(r.ate(256) as u8);
                }
            }
            _ => {
                // Modos e escolha de tela: DECSET/DECRST, RIS, DECSTBM, alt screen.
                let c: &[u8] = [
                    &b"\x1b[?1049h"[..],
                    b"\x1b[?1049l",
                    b"\x1b[?25l",
                    b"\x1b[?25h",
                    b"\x1b[?7l",
                    b"\x1b[?7h",
                    b"\x1b[?2004h",
                    b"\x1bc",
                    b"\x1b[3;20r",
                    b"\x1b[r",
                    b"\x1b7",
                    b"\x1b8",
                    b"\x1bM",
                    b"\x1b[c",
                    b"\x1b[6n",
                ][r.ate(15)];
                saida.extend_from_slice(c);
            }
        }
    }
    saida
}

pub fn fatiar(r: &mut Aleatorio, bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut partes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let n = r.faixa(1, 17).min(bytes.len() - i);
        partes.push(bytes[i..i + n].to_vec());
        i += n;
    }
    partes
}

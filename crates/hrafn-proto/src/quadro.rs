//! Quadro: `canal u32 | tipo u8 | tamanho u32 | corpo`, tudo little-endian.

pub const HEADER: usize = 9;
pub const MAX_PAYLOAD: usize = 16 << 20;
/// Credito inicial de cada canal de terminal.
pub const WINDOW: usize = 256 * 1024;
/// Fila maxima por canal antes de descartar e mandar novo snapshot.
pub const MAX_PENDING: usize = 4 << 20;
/// Respostas pendentes por conexao antes de derrubar o cliente.
pub const MAX_CONTROL: usize = 64 << 20;

pub const DATA: u8 = 0;
pub const CREDIT: u8 = 1;
pub const CLOSE: u8 = 2;
pub const RESIZE: u8 = 3;
pub const TAMANHO: u8 = 4;
pub const SNAPSHOT: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quadro {
    pub canal: u32,
    pub tipo: u8,
    pub corpo: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroQuadro {
    /// Tamanho declarado acima de `MAX_PAYLOAD`: a conexao deve ser fechada.
    Grande(usize),
}

pub fn codificar(canal: u32, tipo: u8, corpo: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + corpo.len());
    out.extend_from_slice(&canal.to_le_bytes());
    out.push(tipo);
    out.extend_from_slice(&(corpo.len() as u32).to_le_bytes());
    out.extend_from_slice(corpo);
    out
}

/// Decodificador incremental: o chamador empurra os bytes que leu e puxa quadros.
/// O buffer so cresce com bytes realmente recebidos, entao um tamanho falso nao aloca.
#[derive(Default)]
pub struct Decodificador {
    buf: Vec<u8>,
}

impl Decodificador {
    pub fn empurrar(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// `Ok(None)` quando falta byte. Depois de `Err` a conexao deve ser fechada.
    pub fn proximo(&mut self) -> Result<Option<Quadro>, ErroQuadro> {
        if self.buf.len() < HEADER {
            return Ok(None);
        }
        let len = u32::from_le_bytes(self.buf[5..9].try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return Err(ErroQuadro::Grande(len));
        }
        if self.buf.len() < HEADER + len {
            return Ok(None);
        }
        let canal = u32::from_le_bytes(self.buf[0..4].try_into().unwrap());
        let tipo = self.buf[4];
        let corpo = self.buf[HEADER..HEADER + len].to_vec();
        self.buf.drain(..HEADER + len);
        Ok(Some(Quadro { canal, tipo, corpo }))
    }
}

pub fn corpo_credito(n: u32) -> [u8; 4] {
    n.to_le_bytes()
}
pub fn ler_credito(corpo: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(corpo.try_into().ok()?))
}

/// `RESIZE` e a parte de tamanho do `TAMANHO`: u16 colunas, u16 linhas. Fora de 1..=1000 vira `None`.
pub fn ler_dimensoes(corpo: &[u8]) -> Option<(u16, u16)> {
    let c = corpo.get(0..4)?;
    let (col, lin) = (
        u16::from_le_bytes([c[0], c[1]]),
        u16::from_le_bytes([c[2], c[3]]),
    );
    ((1..=1000).contains(&col) && (1..=1000).contains(&lin)).then_some((col, lin))
}
pub fn corpo_resize(col: u16, lin: u16) -> [u8; 4] {
    let (a, b) = (col.to_le_bytes(), lin.to_le_bytes());
    [a[0], a[1], b[0], b[1]]
}
pub fn corpo_tamanho(col: u16, lin: u16, lider: bool) -> [u8; 5] {
    let r = corpo_resize(col, lin);
    [r[0], r[1], r[2], r[3], lider as u8]
}

pub fn corpo_snapshot(saida_seq: u64, bytes: &[u8]) -> Vec<u8> {
    let mut v = saida_seq.to_le_bytes().to_vec();
    v.extend_from_slice(bytes);
    v
}
pub fn ler_snapshot(corpo: &[u8]) -> Option<(u64, &[u8])> {
    let seq = u64::from_le_bytes(corpo.get(0..8)?.try_into().ok()?);
    Some((seq, &corpo[8..]))
}

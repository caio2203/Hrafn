//! Le bytes do stdin, alimenta o emulador (80x24) e imprime a tela e o cursor.
//! Ferramenta de investigacao: usada pelo minimizador `scripts/minimizar-divergencia.py` para
//! comparar versoes do libghostty-vt. Uso: cargo run -q --release -p hrafn-emu --example tela

use hrafn_emu::{Emulador, GhosttyEmu};
use std::io::{Read, Write};

fn main() {
    let mut entrada = Vec::new();
    std::io::stdin()
        .read_to_end(&mut entrada)
        .expect("ler stdin");
    let mut emu = GhosttyEmu::novo(80, 24).expect("criar emulador");
    emu.alimentar(&entrada);
    let grade = emu.ler_grade().expect("ler grade");
    let mut saida = std::io::stdout();
    let _ = writeln!(saida, "{}", grade.para_texto());
    let _ = writeln!(saida, "cursor={},{}", grade.cursor.0, grade.cursor.1);
}

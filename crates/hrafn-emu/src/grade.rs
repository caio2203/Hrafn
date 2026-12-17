//! Grade de celulas devolvida por um [`crate::Emulador`].

/// Uma celula da tela. `texto` e o grafema (pode ter varios pontos de codigo); vazio quando a
/// celula nao tem texto. `espacadora` marca a segunda metade de um caractere largo: ela ocupa
/// lugar na grade mas nao e um espaco e nao entra no texto da linha.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Celula {
    pub texto: String,
    pub espacadora: bool,
}

/// Tela visivel: `linhas` x `colunas` celulas, em ordem de linha, mais a posicao do cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grade {
    pub colunas: u16,
    pub linhas: u16,
    pub celulas: Vec<Celula>,
    /// Posicao do cursor como (coluna, linha), de zero.
    pub cursor: (u16, u16),
}

impl Grade {
    /// Texto de uma linha, com celulas vazias como espaco e sem espacos no fim.
    /// Devolve `None` se a linha nao existe.
    pub fn linha_como_texto(&self, linha: u16) -> Option<String> {
        if linha >= self.linhas {
            return None;
        }
        let largura = usize::from(self.colunas);
        let inicio = usize::from(linha) * largura;
        let mut texto = String::new();
        for celula in &self.celulas[inicio..inicio + largura] {
            if celula.espacadora {
                continue;
            }
            if celula.texto.is_empty() {
                texto.push(' ');
            } else {
                texto.push_str(&celula.texto);
            }
        }
        Some(texto.trim_end().to_string())
    }

    /// Tela inteira como texto, uma linha por linha da grade, sem linhas vazias no fim.
    pub fn para_texto(&self) -> String {
        let mut linhas: Vec<String> = (0..self.linhas)
            .filter_map(|l| self.linha_como_texto(l))
            .collect();
        while linhas.last().is_some_and(String::is_empty) {
            linhas.pop();
        }
        linhas.join("\n")
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn grade(colunas: u16, linhas: u16, textos: &[&str]) -> Grade {
        let mut celulas = vec![Celula::default(); usize::from(colunas) * usize::from(linhas)];
        for (i, t) in textos.iter().enumerate() {
            celulas[i].texto = (*t).to_string();
        }
        Grade {
            colunas,
            linhas,
            celulas,
            cursor: (0, 0),
        }
    }

    #[test]
    fn linha_vazia_vira_texto_vazio() {
        let g = grade(3, 2, &[]);
        assert_eq!(g.linha_como_texto(0).as_deref(), Some(""));
    }

    #[test]
    fn celula_vazia_no_meio_vira_espaco_e_fim_e_aparado() {
        let g = grade(4, 1, &["a", "", "b"]);
        assert_eq!(g.linha_como_texto(0).as_deref(), Some("a b"));
    }

    #[test]
    fn linha_fora_da_grade_e_none() {
        assert_eq!(grade(2, 1, &[]).linha_como_texto(1), None);
    }

    #[test]
    fn celula_espacadora_nao_vira_espaco_no_texto() {
        let mut g = grade(4, 1, &["日", "", "本"]);
        g.celulas[1].espacadora = true;
        assert_eq!(g.linha_como_texto(0).as_deref(), Some("日本"));
    }

    #[test]
    fn para_texto_descarta_linhas_vazias_do_fim() {
        let g = grade(2, 3, &["o", "k"]);
        assert_eq!(g.para_texto(), "ok");
    }
}

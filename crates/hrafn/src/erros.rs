//! Mensagens de erro para o usuario, em portugues.

use hrafn_client::codigos as c;
use hrafn_client::{ErroConexao, ErroRpc, CONEXAO_PERDIDA};

/// Texto de um erro JSON-RPC. `terminal` e o id usado no comando, quando houver.
pub fn mensagem_rpc(e: &ErroRpc, terminal: Option<&str>) -> String {
    let t = terminal.unwrap_or("?");
    match e.code {
        c::TERMINAL_INEXISTENTE => format!("terminal inexistente: {t}"),
        c::TERMINAL_ENCERRADO => format!("o processo do terminal {t} já encerrou"),
        c::SEM_RECURSO => format!("o sistema recusou criar o terminal: {}", e.message),
        c::NAO_E_LIDER => format!("este cliente não é o líder do terminal {t}"),
        c::PARAMS_INVALIDOS => format!("parâmetros inválidos: {}", e.message),
        CONEXAO_PERDIDA => "conexão com o hrafnd perdida".to_string(),
        _ => format!("{} (código {})", e.message, e.code),
    }
}

pub fn mensagem_conexao(e: &ErroConexao) -> String {
    match e {
        ErroConexao::Rpc(r) if r.code == c::VERSAO_NAO_SUPORTADA => format!(
            "o hrafnd não fala esta versão do protocolo ({})",
            r.data
                .as_ref()
                .map(|d| d.to_string())
                .unwrap_or_else(|| r.message.clone())
        ),
        outro => outro.to_string(),
    }
}

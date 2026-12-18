//! Cliente do protocolo v0 (docs/protocolo-v0.md) para a CLI e, mais tarde, o GUI.
//!
//! Faz o que todo cliente precisa: acha o diretorio de execucao e confere o dono, conecta ao
//! `hrafnd` (subindo-o quando nao ha nenhum), faz o `hello`, e expoe as chamadas do protocolo e o
//! canal de `attach`. Nao emula terminal e nao tem Lua nesta fase.
//!
//! ponytail: so threads e `std` (uma thread leitora do socket por conexao), como o `hrafnd`.

#[cfg(not(unix))]
compile_error!("o hrafn-client so tem suporte a Unix por enquanto");

mod anexo;
mod caminho;
mod conexao;
mod subir;

pub use anexo::{Anexo, EventoAnexo, Recebido};
pub use caminho::{conferir_dir, dir_de, dir_padrao};
pub use conexao::{
    Cliente, Configuracao, ErroConexao, InfoTerminal, Leitura, OpcoesRun, CONEXAO_PERDIDA,
};
pub use subir::abrir_socket;

/// O erro JSON-RPC e os codigos da v0, reexportados para quem so depende do cliente (a CLI).
pub use hrafn_proto::rpc::ErroRpc;
pub mod codigos {
    pub use hrafn_proto::rpc::{
        CANAL_INEXISTENTE, HELLO_NECESSARIO, NAO_E_LIDER, PARAMS_INVALIDOS, SEM_RECURSO,
        TERMINAL_ENCERRADO, TERMINAL_INEXISTENTE, VERSAO_NAO_SUPORTADA,
    };
}

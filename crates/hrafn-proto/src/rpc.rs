//! Envelopes JSON-RPC 2.0 e o `hello`. Os erros de aplicacao seguem a tabela do protocolo.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSAO_PROTO: u32 = 0;
pub const SUPORTADAS: &[u32] = &[0];

pub const PARSE: i64 = -32700;
pub const REQUISICAO_INVALIDA: i64 = -32600;
pub const METODO_INEXISTENTE: i64 = -32601;
pub const PARAMS_INVALIDOS: i64 = -32602;
pub const ERRO_INTERNO: i64 = -32603;
pub const VERSAO_NAO_SUPORTADA: i64 = -32001;
pub const HELLO_NECESSARIO: i64 = -32002;
pub const TERMINAL_INEXISTENTE: i64 = -32003;
pub const TERMINAL_ENCERRADO: i64 = -32004;
pub const CANAL_INEXISTENTE: i64 = -32005;
pub const SEM_RECURSO: i64 = -32006;
pub const NAO_E_LIDER: i64 = -32007;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErroRpc {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub data: Option<Value>,
}

/// Pedido (com `id`) ou notificacao (sem `id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pedido {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resposta {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<ErroRpc>,
}

impl Resposta {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }
    pub fn erro(id: Value, code: i64, message: &str, data: Option<Value>) -> Self {
        let error = ErroRpc {
            code,
            message: message.into(),
            data,
        };
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

impl Pedido {
    pub fn novo(id: u64, method: &str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            method: method.into(),
            params,
            id: Some(id.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloParams {
    pub versao_proto: u32,
    pub nome_cliente: String,
    #[serde(default)]
    pub recursos: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloResultado {
    pub versao_proto: u32,
    pub maquina_id: String,
    pub versao_daemon: String,
    pub recursos: Vec<String>,
}

/// Responde ao `hello`: aceita se a versao e suportada, senao devolve o erro `-32001` pronto.
pub fn responder_hello(
    id: Value,
    params: &Value,
    maquina_id: &str,
    versao_daemon: &str,
) -> Resposta {
    let p: HelloParams = match serde_json::from_value(params.clone()) {
        Ok(p) => p,
        Err(e) => return Resposta::erro(id, PARAMS_INVALIDOS, &e.to_string(), None),
    };
    if !SUPORTADAS.contains(&p.versao_proto) {
        let data = serde_json::json!({ "suportadas": SUPORTADAS });
        return Resposta::erro(id, VERSAO_NAO_SUPORTADA, "versao_nao_suportada", Some(data));
    }
    let r = HelloResultado {
        versao_proto: p.versao_proto,
        maquina_id: maquina_id.into(),
        versao_daemon: versao_daemon.into(),
        recursos: vec![], // v0 nao tem recursos: os desconhecidos do cliente sao ignorados
    };
    Resposta::ok(id, serde_json::to_value(r).unwrap())
}

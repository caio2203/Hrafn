//! Protocolo v0 (docs/protocolo-v0.md): quadros, JSON-RPC e caminhos.
//! Puro: so codifica e decodifica bytes, sem E/S e sem tokio.
//! Formato dos quadros e limites seguem o wire.rs do herdr-core (Apache 2.0), ver NOTICE.

pub mod caminhos;
pub mod quadro;
pub mod rpc;

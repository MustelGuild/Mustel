//! Adaptador MCP somente leitura (`stdio`) do Mustel para agentes de IA.
//!
//! Expõe as 5 tools (`list_servers`, `list_databases`, `get_schema`, `query`, `query_many`) em
//! cima do SDK oficial `rmcp`, garantindo três camadas obrigatórias de somente leitura (allowlist
//! `sqlparser`, preflight no `pg_catalog` e `BEGIN TRANSACTION READ ONLY`) e no máximo uma conexão
//! ativa por servidor.

pub mod executor;
pub mod export;
pub mod pool;
pub mod server;
pub mod tools;

use std::sync::Arc;

use rmcp::ServiceExt;
use rmcp::transport::IntoTransport;

use mustel_core::config::ConfigStore;
use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::executor::{
    DEFAULT_COMMAND_TIMEOUT, filtered_configured_databases, mcp_enabled_servers,
};
use crate::pool::ServerPool;
use crate::server::MustelMcpServer;

/// Resultado da verificação de credencial e privilégios somente leitura de um servidor MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTestOutcome {
    /// Nome do servidor verificado.
    pub server: String,
    /// Role validado no `pg_catalog` ou mensagem de erro acionável.
    pub result: Result<String, String>,
}

/// Inicia o servidor MCP sobre `stdio` até o cliente fechar a entrada ou `token` cancelar.
///
/// Nenhuma linha é escrita em `stdout` fora do protocolo JSON-RPC gerenciado pelo `rmcp`.
pub async fn serve(token: CancellationToken) -> Result<(), CoreError> {
    let store = ConfigStore::with_default_path()?;
    let pool = Arc::new(ServerPool::new());
    let server = MustelMcpServer::from_store(store, pool);
    let shutdown_handle = server.clone();

    let result = serve_on_transport(server, rmcp::transport::io::stdio_pipes(), token).await;
    shutdown_handle.shutdown().await;
    result
}

/// Inicia o servidor MCP sobre um transporte arbitrário (usado nos testes via `duplex`).
pub async fn serve_on_transport<T, E, A>(
    server: MustelMcpServer,
    transport: T,
    token: CancellationToken,
) -> Result<(), CoreError>
where
    T: IntoTransport<rmcp::RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let service = server
        .serve_with_ct(transport, token)
        .await
        .map_err(|error| CoreError::Other(format!("MCP server failed to initialize: {error}")))?;

    service
        .waiting()
        .await
        .map_err(|error| CoreError::Other(format!("MCP server task failed: {error}")))?;

    Ok(())
}

/// Valida conectividade, senha em `mustel.mcp` e preflight somente leitura para um ou todos os
/// servidores habilitados para MCP.
pub async fn test_servers(filter: Option<&str>) -> Result<Vec<ServerTestOutcome>, CoreError> {
    let store = ConfigStore::with_default_path()?;
    let all_servers = store.get_servers()?;
    let pool = ServerPool::new();

    let targets: Vec<_> = match filter.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => {
            let server = executor::find_mcp_server(&all_servers, name)?;
            vec![server]
        }
        None => mcp_enabled_servers(&all_servers),
    };

    let mut outcomes = Vec::with_capacity(targets.len());
    for server in targets {
        let database = if server.fetch_all_databases {
            "postgres".to_string()
        } else {
            filtered_configured_databases(server)
                .into_iter()
                .next()
                .unwrap_or_else(|| "postgres".to_string())
        };

        let result = match pool
            .acquire(server, &database, DEFAULT_COMMAND_TIMEOUT)
            .await
        {
            Ok(guard) => {
                let role = guard.verified_role().to_string();
                guard.finish_clean();
                Ok(role)
            }
            Err(error) => Err(error.to_string()),
        };

        outcomes.push(ServerTestOutcome {
            server: server.name.clone(),
            result,
        });
    }

    pool.close_all().await;
    Ok(outcomes)
}

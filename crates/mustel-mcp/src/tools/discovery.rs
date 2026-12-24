//! Tools de descoberta mínima (`list_servers` e `list_databases`).

use serde::Deserialize;
use serde_json::{Map, Value, json};

use mustel_core::config::ServerConfigEntry;
use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::executor::{
    DEFAULT_COMMAND_TIMEOUT, filtered_configured_databases, find_mcp_server, mcp_enabled_servers,
    resolve_databases,
};
use crate::pool::ServerPool;

/// Parâmetros da tool `list_databases`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct ListDatabasesParams {
    /// Name of an MCP-enabled server returned by `list_servers`.
    pub server: String,
}

/// Executa `list_servers`, omitindo host, porta, usuário e senha.
pub fn list_servers(servers: &[ServerConfigEntry]) -> Value {
    let entries: Vec<Value> = mcp_enabled_servers(servers)
        .into_iter()
        .map(|server| {
            let mut item = Map::new();
            item.insert("name".to_string(), Value::String(server.name.clone()));
            if server.fetch_all_databases {
                item.insert("mode".to_string(), Value::String("discover".to_string()));
            } else {
                item.insert(
                    "databases".to_string(),
                    json!(filtered_configured_databases(server)),
                );
            }
            Value::Object(item)
        })
        .collect();

    json!({ "servers": entries })
}

/// Executa `list_databases` seguindo D13 (lista fixa sem conectar ou catálogo via pool).
pub async fn list_databases(
    servers: &[ServerConfigEntry],
    params: &ListDatabasesParams,
    pool: &ServerPool,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    let server = find_mcp_server(servers, &params.server)?;
    let databases = resolve_databases(server, pool, DEFAULT_COMMAND_TIMEOUT, token).await?;
    Ok(json!({
        "server": server.name,
        "databases": databases,
    }))
}

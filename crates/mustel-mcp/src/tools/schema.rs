//! Tool `get_schema`: visão geral enxuta e detalhe compacto com PK (`*`), `NOT NULL` (`!`) e FKs.

use serde::Deserialize;
use serde_json::Value;

use mustel_core::config::ServerConfigEntry;
use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::executor::{DEFAULT_COMMAND_TIMEOUT, find_mcp_server, run_get_schema};
use crate::pool::ServerPool;

/// Parâmetros da tool `get_schema`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct GetSchemaParams {
    /// Name of an MCP-enabled server.
    pub server: String,
    /// Target database name (must be allowed by the server's configuration).
    pub database: String,
    /// Optional schema name filter (case-insensitive exact match, e.g. `public`).
    #[serde(default)]
    pub schema: Option<String>,
    /// Optional substring filter for table/view names (case-insensitive).
    #[serde(default)]
    pub filter: Option<String>,
    /// Optional list of tables (`"orders"` or `"public.orders"`) to inspect columns and FKs.
    #[serde(default)]
    pub tables: Option<Vec<String>>,
}

/// Executa `get_schema`.
pub async fn get_schema(
    servers: &[ServerConfigEntry],
    params: &GetSchemaParams,
    pool: &ServerPool,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    let server = find_mcp_server(servers, &params.server)?;
    run_get_schema(
        server,
        &params.database,
        params.schema.as_deref(),
        params.filter.as_deref(),
        params.tables.as_deref(),
        pool,
        DEFAULT_COMMAND_TIMEOUT,
        token,
    )
    .await
}

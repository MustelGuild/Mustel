//! Tools de consulta somente leitura (`query` e `query_many`).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use mustel_core::config::ServerConfigEntry;
use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::executor::{
    DEFAULT_COMMAND_TIMEOUT, TargetSpec, find_mcp_server, run_query, run_query_many,
};
use crate::pool::ServerPool;

/// Parâmetros da tool `query` (banco único).
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct QueryParams {
    /// Name of an MCP-enabled server.
    pub server: String,
    /// Target database name (must be allowed by the server's configuration).
    pub database: String,
    /// Single read-only SQL statement (SELECT, VALUES, SHOW, or EXPLAIN without ANALYZE).
    pub sql: String,
    /// Maximum inline rows to return (default 200, max 1000). Ignored when `save_to_file` is true.
    #[serde(default)]
    pub limit: Option<usize>,
    /// When `true`, writes the full result (up to safety caps) to a private JSONL file and
    /// returns its path plus a 20-row sample.
    #[serde(default)]
    pub save_to_file: bool,
}

/// Parâmetros da tool `query_many` (vários bancos/servidores).
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct QueryManyParams {
    /// Target servers and databases. Up to 20 servers and 200 databases total.
    pub targets: Vec<TargetSpec>,
    /// Single read-only SQL statement (SELECT, VALUES, SHOW, or EXPLAIN without ANALYZE).
    pub sql: String,
    /// Maximum inline rows per database (default 100, max 1000). Ignored when `save_to_file` is true.
    #[serde(default)]
    pub limit_per_db: Option<usize>,
    /// When `true`, writes all rows (with `_server` and `_db` fields) to a single private JSONL
    /// file and returns its path plus a 20-row sample.
    #[serde(default)]
    pub save_to_file: bool,
}

/// Executa `query`.
pub async fn query(
    servers: &[ServerConfigEntry],
    params: &QueryParams,
    pool: &ServerPool,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    let server = find_mcp_server(servers, &params.server)?;
    run_query(
        server,
        &params.database,
        &params.sql,
        params.limit,
        params.save_to_file,
        pool,
        DEFAULT_COMMAND_TIMEOUT,
        token,
    )
    .await
}

/// Executa `query_many`.
pub async fn query_many(
    servers: &[ServerConfigEntry],
    params: &QueryManyParams,
    pool: Arc<ServerPool>,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    run_query_many(
        servers,
        &params.targets,
        &params.sql,
        params.limit_per_db,
        params.save_to_file,
        pool,
        DEFAULT_COMMAND_TIMEOUT,
        token,
    )
    .await
}

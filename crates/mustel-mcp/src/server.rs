//! Handler MCP sobre `rmcp` (`server` + `transport-io`).
//!
//! Registra as 5 tools somente leitura com schemas JSON gerados via `schemars`, anotações
//! `read_only_hint = true`, saída estruturada compacta e cancelamento propagado via
//! [`RequestContext`].

use std::sync::Arc;

use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ServerCapabilities, ServerConfig},
    service::{RequestContext, RoleServer},
    tool, tool_handler, tool_router,
};
use serde_json::json;

use mustel_core::config::{ConfigStore, ServerConfigEntry};
use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::pool::ServerPool;
use crate::tools::discovery::{self, ListDatabasesParams};
use crate::tools::query::{self, QueryManyParams, QueryParams};
use crate::tools::schema::{self, GetSchemaParams};

/// Origem do cadastro de servidores (disco real ou lista em memória para testes).
enum ServerSource {
    Store(ConfigStore),
    Fixed(Vec<ServerConfigEntry>),
}

impl ServerSource {
    fn load(&self) -> Result<Vec<ServerConfigEntry>, CoreError> {
        match self {
            Self::Store(store) => Ok(store.get_servers()?),
            Self::Fixed(servers) => Ok(servers.clone()),
        }
    }
}

/// Servidor MCP somente leitura do Mustel.
#[derive(Clone)]
pub struct MustelMcpServer {
    source: Arc<ServerSource>,
    pool: Arc<ServerPool>,
    tool_router: ToolRouter<Self>,
}

impl MustelMcpServer {
    /// Cria o servidor lendo o `mustel.jsonc` do caminho padrão.
    pub fn from_store(store: ConfigStore, pool: Arc<ServerPool>) -> Self {
        Self {
            source: Arc::new(ServerSource::Store(store)),
            pool,
            tool_router: Self::tool_router(),
        }
    }

    /// Cria o servidor com lista fixa de servidores em memória (usado em testes).
    pub fn with_servers(servers: Vec<ServerConfigEntry>, pool: Arc<ServerPool>) -> Self {
        Self {
            source: Arc::new(ServerSource::Fixed(servers)),
            pool,
            tool_router: Self::tool_router(),
        }
    }

    /// Fecha todas as conexões ociosas do pool.
    pub async fn shutdown(&self) {
        self.pool.close_all().await;
    }

    /// Converte um resultado do executor em [`CallToolResult`] estruturado.
    fn to_result(result: Result<serde_json::Value, CoreError>) -> CallToolResult {
        match result {
            Ok(value) => CallToolResult::structured(value),
            Err(error) => CallToolResult::structured_error(json!({ "error": error.to_string() })),
        }
    }

    /// Token combinado para cancelar quando o cliente interrompe a chamada.
    fn request_token(context: &RequestContext<RoleServer>) -> CancellationToken {
        context.ct.clone()
    }
}

#[tool_router]
impl MustelMcpServer {
    /// List PostgreSQL servers enabled for MCP (no hosts, ports, usernames, or passwords).
    #[tool(
        name = "list_servers",
        description = "List PostgreSQL servers enabled for MCP (`mcpUsername` configured). Returns only names and mode/allowed databases, never credentials or hosts.",
        annotations(
            title = "List MCP Servers",
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn list_servers(&self) -> CallToolResult {
        let result = self
            .source
            .load()
            .map(|servers| discovery::list_servers(&servers));
        Self::to_result(result)
    }

    /// List accessible databases on an MCP-enabled server.
    #[tool(
        name = "list_databases",
        description = "List databases available on an MCP-enabled server. Respects the server configuration: fixed list when fetchAllDatabases is false, pg_database discovery when true, always applying excludePatterns.",
        annotations(
            title = "List Databases",
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn list_databases(
        &self,
        Parameters(params): Parameters<ListDatabasesParams>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let token = Self::request_token(&context);
        let result = match self.source.load() {
            Ok(servers) => discovery::list_databases(&servers, &params, &self.pool, &token).await,
            Err(error) => Err(error),
        };
        Self::to_result(result)
    }

    /// Inspect database schema compactly (overview or selected tables with PK `*`, NOT NULL `!`, and FKs `->`).
    #[tool(
        name = "get_schema",
        description = "Inspect PostgreSQL schema compactly in two levels: without `tables`, returns filtered tables/views (with inline columns if <= 20 relations); with `tables`, returns columns (`*` = PK, `!` = NOT NULL) and foreign keys (`col->schema.table.col`).",
        annotations(
            title = "Get Schema",
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn get_schema(
        &self,
        Parameters(params): Parameters<GetSchemaParams>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let token = Self::request_token(&context);
        let result = match self.source.load() {
            Ok(servers) => schema::get_schema(&servers, &params, &self.pool, &token).await,
            Err(error) => Err(error),
        };
        Self::to_result(result)
    }

    /// Execute a single read-only SQL query on one database.
    #[tool(
        name = "query",
        description = "Execute a single read-only SQL query (SELECT, VALUES, SHOW, or EXPLAIN without ANALYZE) on one database. Returns compact tabular JSON (`cols`, `rows`). Set `save_to_file=true` to write large results to a private JSONL file and return its path plus a 20-row sample.",
        annotations(
            title = "Run Read-Only Query",
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn query(
        &self,
        Parameters(params): Parameters<QueryParams>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let token = Self::request_token(&context);
        let result = match self.source.load() {
            Ok(servers) => query::query(&servers, &params, &self.pool, &token).await,
            Err(error) => Err(error),
        };
        Self::to_result(result)
    }

    /// Execute a single read-only SQL query across multiple databases/servers.
    #[tool(
        name = "query_many",
        description = "Execute a single read-only SQL query across multiple databases and servers (parallel across servers, max 1 active connection per server). Returns grouped tabular JSON (`cols`, `results`, `empty_count`, `errors`). Set `save_to_file=true` to export to a single JSONL file with `_server` and `_db` fields.",
        annotations(
            title = "Run Read-Only Query on Many Databases",
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn query_many(
        &self,
        Parameters(params): Parameters<QueryManyParams>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let token = Self::request_token(&context);
        let result = match self.source.load() {
            Ok(servers) => {
                query::query_many(&servers, &params, Arc::clone(&self.pool), &token).await
            }
            Err(error) => Err(error),
        };
        Self::to_result(result)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MustelMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Read-only PostgreSQL MCP server. Always start with `list_servers`, then \
             `list_databases`/`get_schema`, and run compact `query` or `query_many` statements \
             (use WHERE/LIMIT or `save_to_file=true` for large exports). Writes, DDL, COPY, SET, \
             CALL, DO, and EXPLAIN ANALYZE are strictly rejected.",
        )
    }
}

//! Executor híbrido somente leitura do servidor MCP.
//!
//! Centraliza a política de escopo de servidores/bancos (D4, D13), os limites padrão (D12), o
//! corte antecipado no `JsonQueryStream`, a formatação JSON tabular agrupada e a exportação JSONL
//! sob demanda. Não há retry de erro SQL (D10): erros sintáticos, de coluna ou de permissão falham
//! imediatamente.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, Semaphore};

use mustel_core::config::ServerConfigEntry;
use mustel_core::error::CoreError;
use mustel_core::postgres::client::JsonQueryStream;
use mustel_core::query::{discovery, read_only_policy};
use mustel_core::signal::CancellationToken;
use mustel_core::usecases::schema::{self, TableDetail};

use crate::export::{JsonlExporter, MAX_EXPORT_BYTES, MAX_EXPORT_ROWS, export_dir};
use crate::pool::ServerPool;

/// Limite padrão de linhas por consulta única (`query`).
pub const DEFAULT_QUERY_LIMIT: usize = 200;

/// Teto máximo aceito em `limit` para consultas inline (`query` e `query_many`).
pub const MAX_QUERY_LIMIT: usize = 1000;

/// Teto de bytes JSON inline para `query` (32 KB, D12).
pub const QUERY_MAX_INLINE_BYTES: usize = 32 * 1024;

/// Limite padrão de linhas por banco em `query_many`.
pub const DEFAULT_MANY_LIMIT_PER_DB: usize = 100;

/// Teto de bytes JSON inline para `query_many` (64 KB, D12).
pub const MANY_MAX_INLINE_BYTES: usize = 64 * 1024;

/// Máximo de servidores em uma chamada `query_many` (D12).
pub const MAX_SERVERS: usize = 20;

/// Máximo de bancos totais em uma chamada `query_many` (D12).
pub const MAX_DATABASES: usize = 200;

/// Máximo de servidores distintos consultados em paralelo em `query_many` (D12).
pub const MAX_PARALLEL_SERVERS: usize = 4;

/// Timeout padrão por comando SQL no MCP (30 s, D12).
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Quantidade máxima de linhas de amostra devolvidas com `save_to_file: true`.
pub const SAMPLE_ROWS: usize = 20;

/// Limite de relações filtradas para incluir colunas inline na visão geral de `get_schema`.
pub const OVERVIEW_INLINE_THRESHOLD: usize = 20;

/// Alvo de um servidor em `query_many`.
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct TargetSpec {
    /// Registered server name (must have `mcpUsername` configured).
    pub server: String,
    /// Explicit databases to query on this server. When omitted (or `all: true`), uses the
    /// server's configured list or discovers all databases if `fetchAllDatabases` is enabled.
    #[serde(default)]
    pub databases: Option<Vec<String>>,
    /// When `true`, queries every database in the server's scope (fixed list or auto-discovery).
    #[serde(default)]
    pub all: bool,
}

/// Resultado da execução de `query` em um único banco (antes de agrupar).
#[derive(Debug, Clone)]
pub struct SingleDbResult {
    /// Nome do servidor.
    pub server: String,
    /// Nome do banco.
    pub database: String,
    /// Colunas do resultado.
    pub cols: Vec<String>,
    /// Linhas coletadas (até `limit`).
    pub rows: Vec<Vec<Value>>,
    /// Foi truncado pelo limite de linhas ou bytes?
    pub truncated: bool,
}

/// Erro de um banco específico em `query_many`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbError {
    /// Servidor.
    pub server: String,
    /// Banco.
    pub database: String,
    /// Mensagem de erro.
    pub error: String,
}

/// Resultado bruto de um banco dentro de `query_many`.
#[derive(Debug, Clone)]
pub enum ManyDbOutcome {
    /// Consulta concluída (pode ter 0 linhas).
    Rows(SingleDbResult),
    /// Erro específico deste banco (não aborta os demais).
    Error(DbError),
}

/// Retorna apenas os servidores com `mcpUsername` configurado (D4).
pub fn mcp_enabled_servers(servers: &[ServerConfigEntry]) -> Vec<&ServerConfigEntry> {
    servers
        .iter()
        .filter(|server| has_mcp_username(server))
        .collect()
}

/// Indica se o servidor está habilitado para o MCP (`mcpUsername` não vazio).
pub fn has_mcp_username(server: &ServerConfigEntry) -> bool {
    server
        .mcp_username
        .as_deref()
        .is_some_and(|user| !user.trim().is_empty())
}

/// Localiza um servidor pelo nome (case-insensitive) exigindo `mcpUsername` configurado.
pub fn find_mcp_server<'a>(
    servers: &'a [ServerConfigEntry],
    name: &str,
) -> Result<&'a ServerConfigEntry, CoreError> {
    let trimmed = name.trim();
    let Some(server) = servers
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(trimmed))
    else {
        return Err(CoreError::InvalidArgument(format!(
            "Server '{trimmed}' is not registered or not enabled for MCP."
        )));
    };

    if !has_mcp_username(server) {
        return Err(CoreError::InvalidState(format!(
            "Server '{}' is not enabled for MCP (configure `mcpUsername` first).",
            server.name
        )));
    }

    Ok(server)
}

/// Filtra a lista fixa de bancos de um servidor usando `excludePatterns`.
pub fn filtered_configured_databases(server: &ServerConfigEntry) -> Vec<String> {
    discovery::filter_databases(
        server.databases.clone(),
        &server.exclude_patterns,
        &HashSet::new(),
    )
}

/// Valida se `database` pertence ao escopo permitido do servidor (D13).
pub fn ensure_database_allowed(
    server: &ServerConfigEntry,
    database: &str,
) -> Result<(), CoreError> {
    let target = database.trim();
    if target.is_empty() {
        return Err(CoreError::InvalidArgument(
            "Database name cannot be empty.".to_string(),
        ));
    }

    if !server.fetch_all_databases {
        let allowed = filtered_configured_databases(server);
        if !allowed.iter().any(|item| item == target) {
            return Err(CoreError::InvalidArgument(format!(
                "Database '{target}' is outside the configured database list for server '{}'.",
                server.name
            )));
        }
    } else {
        let filtered = discovery::filter_databases(
            vec![target.to_string()],
            &server.exclude_patterns,
            &HashSet::new(),
        );
        if filtered.is_empty() {
            return Err(CoreError::InvalidArgument(format!(
                "Database '{target}' is excluded by excludePatterns for server '{}'.",
                server.name
            )));
        }
    }

    Ok(())
}

/// Resolve os bancos do servidor seguindo D13: lista fixa sem conectar, ou catálogo via `pool`.
pub async fn resolve_databases(
    server: &ServerConfigEntry,
    pool: &ServerPool,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Vec<String>, CoreError> {
    if !server.fetch_all_databases {
        return Ok(filtered_configured_databases(server));
    }

    let guard = tokio::select! {
        result = pool.acquire(server, "postgres", command_timeout) => result?,
        () = token.cancelled() => return Err(CoreError::Cancelled),
    };

    let client = match guard.client() {
        Ok(client) => client,
        Err(error) => {
            guard.discard().await;
            return Err(error);
        }
    };

    let query = "SELECT datname::text FROM pg_database \
                 WHERE datistemplate = false AND datallowconn = true \
                 ORDER BY datname";
    let result = tokio::select! {
        res = tokio::time::timeout(command_timeout, client.query(query, &[])) => res,
        () = token.cancelled() => {
            guard.discard().await;
            return Err(CoreError::Cancelled);
        }
    };

    let rows = match result {
        Ok(Ok(rows)) => rows,
        Ok(Err(error)) => {
            guard.discard().await;
            return Err(mustel_core::postgres::client::map_error(error));
        }
        Err(_) => {
            guard.discard().await;
            return Err(CoreError::Timeout(format!(
                "listing databases exceeded {command_timeout:?}"
            )));
        }
    };

    guard.finish_clean();

    let names: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    Ok(discovery::filter_databases(
        names,
        &server.exclude_patterns,
        &HashSet::new(),
    ))
}

/// Executa `get_schema` em dois níveis (visão geral compacta ou detalhe com PK/FK).
pub async fn run_get_schema(
    server: &ServerConfigEntry,
    database: &str,
    schema_filter: Option<&str>,
    name_filter: Option<&str>,
    tables: Option<&[String]>,
    pool: &ServerPool,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    ensure_database_allowed(server, database)?;

    let guard = tokio::select! {
        result = pool.acquire(server, database, command_timeout) => result?,
        () = token.cancelled() => return Err(CoreError::Cancelled),
    };

    let client = match guard.client() {
        Ok(client) => client,
        Err(error) => {
            guard.discard().await;
            return Err(error);
        }
    };

    let begin_ms = command_timeout.as_millis().clamp(1, i32::MAX as u128);
    let begin_sql =
        format!("BEGIN TRANSACTION READ ONLY; SET LOCAL statement_timeout = '{begin_ms}ms'");
    if let Err(error) = tokio::time::timeout(command_timeout, client.batch_execute(&begin_sql))
        .await
        .map_err(|_| CoreError::Timeout(format!("schema query exceeded {command_timeout:?}")))
        .and_then(|res| res.map_err(mustel_core::postgres::client::map_error))
    {
        guard.discard().await;
        return Err(error);
    }

    let response = if let Some(requested) = tables.filter(|list| !list.is_empty()) {
        let targets: Vec<(Option<String>, String)> = requested
            .iter()
            .map(|item| schema::parse_table_ref(item))
            .collect();
        match tokio::select! {
            res = schema::load_table_details(client, &targets) => res,
            () = token.cancelled() => Err(CoreError::Cancelled),
        } {
            Ok(details) => Ok(format_table_details(&details)),
            Err(error) => Err(error),
        }
    } else {
        match tokio::select! {
            res = schema::list_relations(client, schema_filter, name_filter) => res,
            () = token.cancelled() => Err(CoreError::Cancelled),
        } {
            Ok(relations) if relations.len() <= OVERVIEW_INLINE_THRESHOLD => {
                let targets: Vec<(Option<String>, String)> = relations
                    .iter()
                    .map(|rel| (Some(rel.schema.clone()), rel.name.clone()))
                    .collect();
                match tokio::select! {
                    res = schema::load_table_details(client, &targets) => res,
                    () = token.cancelled() => Err(CoreError::Cancelled),
                } {
                    Ok(details) => Ok(format_table_details(&details)),
                    Err(error) => Err(error),
                }
            }
            Ok(relations) => {
                let mut schemas: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for rel in &relations {
                    schemas
                        .entry(rel.schema.clone())
                        .or_default()
                        .push(rel.name.clone());
                }
                Ok(json!({
                    "total_tables": relations.len(),
                    "schemas": schemas,
                    "hint": "Pass `filter` or `tables` (e.g. [\"public.orders\"]) to inspect columns and FKs."
                }))
            }
            Err(error) => Err(error),
        }
    };

    match response {
        Ok(value) => {
            guard.finish_transaction().await;
            Ok(value)
        }
        Err(CoreError::Cancelled) => {
            guard.discard().await;
            Err(CoreError::Cancelled)
        }
        Err(error) => {
            guard.finish_transaction().await;
            Err(error)
        }
    }
}

/// Formata detalhes de tabela no formato compacto (`*` = PK, `!` = NOT NULL, `->` = FK).
pub fn format_table_details(details: &[TableDetail]) -> Value {
    let mut tables = Map::new();
    for detail in details {
        let key = format!("{}.{}", detail.schema, detail.name);
        let cols: Vec<Value> = detail
            .columns
            .iter()
            .map(|col| Value::String(col.compact()))
            .collect();
        let mut obj = Map::new();
        obj.insert("cols".to_string(), Value::Array(cols));
        if !detail.foreign_keys.is_empty() {
            let fks: Vec<Value> = detail
                .foreign_keys
                .iter()
                .map(|fk| Value::String(fk.compact()))
                .collect();
            obj.insert("fks".to_string(), Value::Array(fks));
        }
        tables.insert(key, Value::Object(obj));
    }
    json!({ "tables": tables })
}

/// Executa `query` em um único banco (inline rápido ou exportação JSONL sob demanda).
pub async fn run_query(
    server: &ServerConfigEntry,
    database: &str,
    sql: &str,
    limit: Option<usize>,
    save_to_file: bool,
    pool: &ServerPool,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    read_only_policy::validate(sql)?;
    ensure_database_allowed(server, database)?;

    if save_to_file {
        let dir = export_dir()?;
        return run_query_to_file(server, database, sql, pool, &dir, command_timeout, token).await;
    }

    let effective_limit = limit
        .unwrap_or(DEFAULT_QUERY_LIMIT)
        .clamp(1, MAX_QUERY_LIMIT);
    let result = stream_inline_db(
        server,
        database,
        sql,
        effective_limit,
        QUERY_MAX_INLINE_BYTES,
        pool,
        command_timeout,
        token,
    )
    .await?;

    let mut obj = Map::new();
    obj.insert("cols".to_string(), json!(result.cols));
    obj.insert("rows".to_string(), json!(result.rows));
    if result.truncated {
        obj.insert("truncated".to_string(), Value::Bool(true));
        obj.insert(
            "hint".to_string(),
            Value::String(
                "Result truncated. Refine with WHERE/GROUP BY/LIMIT or pass save_to_file=true."
                    .to_string(),
            ),
        );
    }
    Ok(Value::Object(obj))
}

/// Executa `query` gravando o resultado completo (até os caps D12) em JSONL privado.
async fn run_query_to_file(
    server: &ServerConfigEntry,
    database: &str,
    sql: &str,
    pool: &ServerPool,
    dir: &Path,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    let guard = tokio::select! {
        result = pool.acquire(server, database, command_timeout) => result?,
        () = token.cancelled() => return Err(CoreError::Cancelled),
    };
    let client = match guard.client() {
        Ok(client) => client,
        Err(error) => {
            guard.discard().await;
            return Err(error);
        }
    };

    let mut stream = match tokio::select! {
        res = JsonQueryStream::open_read_only(client, sql, command_timeout) => res,
        () = token.cancelled() => {
            guard.discard().await;
            return Err(CoreError::Cancelled);
        }
    } {
        Ok(stream) => stream,
        Err(error) => {
            guard.finish_transaction().await;
            return Err(error);
        }
    };

    let cols = stream.columns().to_vec();
    let keys = unique_column_keys(&cols);
    let mut exporter = match JsonlExporter::create(dir, MAX_EXPORT_ROWS, MAX_EXPORT_BYTES) {
        Ok(exp) => exp,
        Err(error) => {
            guard.finish_transaction().await;
            return Err(error);
        }
    };
    let mut sample: Vec<Vec<Value>> = Vec::new();

    loop {
        let next = tokio::select! {
            res = stream.next_row() => res,
            () = token.cancelled() => {
                drop(stream);
                guard.discard().await;
                return Err(CoreError::Cancelled);
            }
        };
        let row = match next {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(error) => {
                drop(stream);
                guard.finish_transaction().await;
                return Err(error);
            }
        };

        let record = build_jsonl_record(None, &keys, &row);
        match exporter.write_row(&record) {
            Ok(true) => {
                if sample.len() < SAMPLE_ROWS {
                    sample.push(row);
                }
            }
            Ok(false) => break,
            Err(error) => {
                drop(stream);
                guard.finish_transaction().await;
                return Err(error);
            }
        }
    }

    drop(stream);
    guard.finish_transaction().await;

    let summary = exporter.finish()?;
    let mut obj = Map::new();
    obj.insert(
        "file".to_string(),
        Value::String(summary.file.to_string_lossy().into_owned()),
    );
    obj.insert("format".to_string(), Value::String("jsonl".to_string()));
    obj.insert("cols".to_string(), json!(cols));
    obj.insert("total_rows".to_string(), json!(summary.total_rows));
    obj.insert("sample".to_string(), json!(sample));
    if summary.truncated {
        obj.insert("truncated".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(obj))
}

/// Executa `query_many` agrupando alvos por servidor (paralelo entre servidores, serial por
/// servidor via `ServerPool`).
pub async fn run_query_many(
    servers: &[ServerConfigEntry],
    targets: &[TargetSpec],
    sql: &str,
    limit_per_db: Option<usize>,
    save_to_file: bool,
    pool: Arc<ServerPool>,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    read_only_policy::validate(sql)?;
    if targets.is_empty() {
        return Err(CoreError::InvalidArgument(
            "targets cannot be empty.".to_string(),
        ));
    }

    let resolved = resolve_many_targets(servers, targets, &pool, command_timeout, token).await?;
    if save_to_file {
        let dir = export_dir()?;
        return run_query_many_to_file(&resolved, sql, &pool, &dir, command_timeout, token).await;
    }

    let effective_limit = limit_per_db
        .unwrap_or(DEFAULT_MANY_LIMIT_PER_DB)
        .clamp(1, MAX_QUERY_LIMIT);

    let semaphore = Arc::new(Semaphore::new(MAX_PARALLEL_SERVERS));
    let mut running = FuturesUnordered::new();

    for (server, databases) in resolved {
        let sem = Arc::clone(&semaphore);
        let pool = Arc::clone(&pool);
        let sql = sql.to_string();
        let token = token.clone();

        running.push(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return Vec::new();
            };

            let mut outcomes = Vec::with_capacity(databases.len());
            for database in databases {
                if token.is_cancelled() {
                    break;
                }
                match stream_inline_db(
                    &server,
                    &database,
                    &sql,
                    effective_limit,
                    MANY_MAX_INLINE_BYTES,
                    &pool,
                    command_timeout,
                    &token,
                )
                .await
                {
                    Ok(res) => outcomes.push(ManyDbOutcome::Rows(res)),
                    Err(CoreError::Cancelled) => break,
                    Err(error) => outcomes.push(ManyDbOutcome::Error(DbError {
                        server: server.name.clone(),
                        database,
                        error: error.to_string(),
                    })),
                }
            }
            outcomes
        });
    }

    let mut all_outcomes = Vec::new();
    while let Some(batch) = running.next().await {
        all_outcomes.extend(batch);
    }

    if token.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    Ok(format_many_inline(&all_outcomes, MANY_MAX_INLINE_BYTES))
}

/// Resolve e valida os alvos de `query_many`, agrupando por servidor e aplicando caps D12/D13.
async fn resolve_many_targets(
    servers: &[ServerConfigEntry],
    targets: &[TargetSpec],
    pool: &ServerPool,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Vec<(ServerConfigEntry, Vec<String>)>, CoreError> {
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, (ServerConfigEntry, Vec<String>)> = HashMap::new();
    let mut total_dbs = 0usize;

    for target in targets {
        let server = find_mcp_server(servers, &target.server)?;
        let key = server.name.to_ascii_lowercase();

        let databases = if target.all || target.databases.is_none() {
            resolve_databases(server, pool, command_timeout, token).await?
        } else {
            let list = target.databases.as_deref().unwrap_or(&[]);
            for db in list {
                ensure_database_allowed(server, db)?;
            }
            list.iter().map(|db| db.trim().to_string()).collect()
        };

        if !grouped.contains_key(&key) {
            if order.len() >= MAX_SERVERS {
                return Err(CoreError::InvalidArgument(format!(
                    "query_many exceeds maximum of {MAX_SERVERS} servers."
                )));
            }
            order.push(key.clone());
            grouped.insert(key.clone(), (server.clone(), Vec::new()));
        }

        if let Some((_, existing)) = grouped.get_mut(&key) {
            for db in databases {
                if !existing.contains(&db) {
                    total_dbs += 1;
                    if total_dbs > MAX_DATABASES {
                        return Err(CoreError::InvalidArgument(format!(
                            "query_many exceeds maximum of {MAX_DATABASES} databases."
                        )));
                    }
                    existing.push(db);
                }
            }
        }
    }

    let mut result = Vec::with_capacity(order.len());
    for key in order {
        if let Some(entry) = grouped.remove(&key) {
            result.push(entry);
        }
    }
    Ok(result)
}

/// Executa `query_many` gravando um único JSONL privado com `_server` e `_db` em cada linha.
async fn run_query_many_to_file(
    resolved: &[(ServerConfigEntry, Vec<String>)],
    sql: &str,
    pool: &Arc<ServerPool>,
    dir: &Path,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<Value, CoreError> {
    struct SharedExport {
        exporter: JsonlExporter,
        cols: Option<Vec<String>>,
        sample: Vec<Vec<Value>>,
        empty_count: usize,
        errors: Vec<DbError>,
    }

    let shared = Arc::new(Mutex::new(SharedExport {
        exporter: JsonlExporter::create(dir, MAX_EXPORT_ROWS, MAX_EXPORT_BYTES)?,
        cols: None,
        sample: Vec::new(),
        empty_count: 0,
        errors: Vec::new(),
    }));

    let semaphore = Arc::new(Semaphore::new(MAX_PARALLEL_SERVERS));
    let mut running = FuturesUnordered::new();

    for (server, databases) in resolved {
        let server = server.clone();
        let databases = databases.clone();
        let sem = Arc::clone(&semaphore);
        let pool = Arc::clone(pool);
        let shared = Arc::clone(&shared);
        let sql = sql.to_string();
        let token = token.clone();

        running.push(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return;
            };

            for database in databases {
                if token.is_cancelled() {
                    break;
                }

                let guard = match tokio::select! {
                    res = pool.acquire(&server, &database, command_timeout) => res,
                    () = token.cancelled() => break,
                } {
                    Ok(guard) => guard,
                    Err(error) => {
                        shared.lock().await.errors.push(DbError {
                            server: server.name.clone(),
                            database,
                            error: error.to_string(),
                        });
                        continue;
                    }
                };

                let client = match guard.client() {
                    Ok(client) => client,
                    Err(error) => {
                        guard.discard().await;
                        shared.lock().await.errors.push(DbError {
                            server: server.name.clone(),
                            database,
                            error: error.to_string(),
                        });
                        continue;
                    }
                };

                let mut stream = match tokio::select! {
                    res = JsonQueryStream::open_read_only(client, &sql, command_timeout) => res,
                    () = token.cancelled() => {
                        guard.discard().await;
                        break;
                    }
                } {
                    Ok(stream) => stream,
                    Err(error) => {
                        guard.finish_transaction().await;
                        shared.lock().await.errors.push(DbError {
                            server: server.name.clone(),
                            database,
                            error: error.to_string(),
                        });
                        continue;
                    }
                };

                let cols = stream.columns().to_vec();
                let keys = unique_column_keys(&cols);
                let mut rows_here = 0u64;
                let mut stop_all = false;
                let mut db_error: Option<CoreError> = None;

                loop {
                    let next = tokio::select! {
                        res = stream.next_row() => res,
                        () = token.cancelled() => {
                            drop(stream);
                            guard.discard().await;
                            return;
                        }
                    };
                    let row = match next {
                        Ok(Some(row)) => row,
                        Ok(None) => break,
                        Err(error) => {
                            db_error = Some(error);
                            break;
                        }
                    };

                    let record = build_jsonl_record(Some((&server.name, &database)), &keys, &row);
                    let mut state = shared.lock().await;
                    if state.cols.is_none() {
                        state.cols = Some(cols.clone());
                    }
                    match state.exporter.write_row(&record) {
                        Ok(true) => {
                            rows_here += 1;
                            if state.sample.len() < SAMPLE_ROWS {
                                state.sample.push(row);
                            }
                        }
                        Ok(false) => {
                            stop_all = true;
                            break;
                        }
                        Err(error) => {
                            db_error = Some(error);
                            break;
                        }
                    }
                }

                drop(stream);
                guard.finish_transaction().await;

                let mut state = shared.lock().await;
                if let Some(error) = db_error {
                    state.errors.push(DbError {
                        server: server.name.clone(),
                        database,
                        error: error.to_string(),
                    });
                } else if rows_here == 0 {
                    state.empty_count += 1;
                }
                if stop_all {
                    break;
                }
            }
        });
    }

    while running.next().await.is_some() {}
    if token.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let state = Arc::try_unwrap(shared)
        .map_err(|_| CoreError::Other("export state still referenced".to_string()))?
        .into_inner();
    let summary = state.exporter.finish()?;

    let mut obj = Map::new();
    obj.insert(
        "file".to_string(),
        Value::String(summary.file.to_string_lossy().into_owned()),
    );
    obj.insert("format".to_string(), Value::String("jsonl".to_string()));
    if let Some(cols) = state.cols {
        obj.insert("cols".to_string(), json!(cols));
    }
    obj.insert("total_rows".to_string(), json!(summary.total_rows));
    obj.insert("sample".to_string(), json!(state.sample));
    if state.empty_count > 0 {
        obj.insert("empty_count".to_string(), json!(state.empty_count));
    }
    if !state.errors.is_empty() {
        obj.insert("errors".to_string(), format_errors(&state.errors));
    }
    if summary.truncated {
        obj.insert("truncated".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(obj))
}

/// Lê até `limit` linhas (ou `max_bytes`) fazendo peek de `limit + 1` para `truncated` exato.
#[allow(
    clippy::too_many_arguments,
    reason = "executor único sem struct intermediária descartável"
)]
async fn stream_inline_db(
    server: &ServerConfigEntry,
    database: &str,
    sql: &str,
    limit: usize,
    max_bytes: usize,
    pool: &ServerPool,
    command_timeout: Duration,
    token: &CancellationToken,
) -> Result<SingleDbResult, CoreError> {
    let guard = tokio::select! {
        result = pool.acquire(server, database, command_timeout) => result?,
        () = token.cancelled() => return Err(CoreError::Cancelled),
    };

    let client = match guard.client() {
        Ok(client) => client,
        Err(error) => {
            guard.discard().await;
            return Err(error);
        }
    };

    let mut stream = match tokio::select! {
        res = JsonQueryStream::open_read_only(client, sql, command_timeout) => res,
        () = token.cancelled() => {
            guard.discard().await;
            return Err(CoreError::Cancelled);
        }
    } {
        Ok(stream) => stream,
        Err(error) => {
            guard.finish_transaction().await;
            return Err(error);
        }
    };

    let cols = stream.columns().to_vec();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut bytes = serde_json::to_vec(&cols).map(|v| v.len()).unwrap_or(0) + 64;
    let mut truncated = false;

    loop {
        let next = tokio::select! {
            res = stream.next_row() => res,
            () = token.cancelled() => {
                drop(stream);
                guard.discard().await;
                return Err(CoreError::Cancelled);
            }
        };

        let row = match next {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(error) => {
                drop(stream);
                guard.finish_transaction().await;
                return Err(error);
            }
        };

        if rows.len() >= limit {
            truncated = true;
            break;
        }

        let row_bytes = serde_json::to_vec(&row).map(|v| v.len()).unwrap_or(0) + 1;
        if !rows.is_empty() && bytes.saturating_add(row_bytes) > max_bytes {
            truncated = true;
            break;
        }

        bytes = bytes.saturating_add(row_bytes);
        rows.push(row);
    }

    drop(stream);
    guard.finish_transaction().await;

    Ok(SingleDbResult {
        server: server.name.clone(),
        database: database.to_string(),
        cols,
        rows,
        truncated,
    })
}

/// Formata resultados de `query_many` no formato JSON tabular agrupado (mínimo de tokens).
pub fn format_many_inline(outcomes: &[ManyDbOutcome], max_inline_bytes: usize) -> Value {
    let mut top_cols: Option<Vec<String>> = None;
    let mut results: Vec<Value> = Vec::new();
    let mut empty_count = 0usize;
    let mut errors: Vec<DbError> = Vec::new();
    let mut used_bytes = 64usize;
    let mut truncated_any = false;

    for outcome in outcomes {
        match outcome {
            ManyDbOutcome::Error(err) => errors.push(err.clone()),
            ManyDbOutcome::Rows(res) => {
                if res.rows.is_empty() && !res.truncated {
                    empty_count += 1;
                    continue;
                }

                if top_cols.is_none() {
                    top_cols = Some(res.cols.clone());
                }

                let mut item = Map::new();
                item.insert("server".to_string(), Value::String(res.server.clone()));
                item.insert("db".to_string(), Value::String(res.database.clone()));
                if top_cols.as_deref() != Some(res.cols.as_slice()) {
                    item.insert("cols".to_string(), json!(res.cols));
                }
                item.insert("rows".to_string(), json!(res.rows));
                if res.truncated {
                    item.insert("truncated".to_string(), Value::Bool(true));
                    truncated_any = true;
                }

                let value = Value::Object(item);
                let item_bytes = serde_json::to_vec(&value).map(|v| v.len()).unwrap_or(0) + 1;
                if !results.is_empty() && used_bytes.saturating_add(item_bytes) > max_inline_bytes {
                    truncated_any = true;
                    break;
                }
                used_bytes = used_bytes.saturating_add(item_bytes);
                results.push(value);
            }
        }
    }

    let mut out = Map::new();
    if let Some(cols) = top_cols {
        out.insert("cols".to_string(), json!(cols));
    }
    out.insert("results".to_string(), Value::Array(results));
    if empty_count > 0 {
        out.insert("empty_count".to_string(), json!(empty_count));
    }
    if !errors.is_empty() {
        out.insert("errors".to_string(), format_errors(&errors));
    }
    if truncated_any {
        out.insert("truncated".to_string(), Value::Bool(true));
    }
    Value::Object(out)
}

/// Formata a lista de erros por banco.
fn format_errors(errors: &[DbError]) -> Value {
    Value::Array(
        errors
            .iter()
            .map(|err| {
                json!({
                    "server": err.server,
                    "db": err.database,
                    "error": err.error,
                })
            })
            .collect(),
    )
}

/// Garante chaves únicas num objeto JSONL caso o `SELECT` repita nomes de coluna.
fn unique_column_keys(cols: &[String]) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(cols.len());
    for col in cols {
        let entry = counts.entry(col.clone()).or_insert(0);
        *entry += 1;
        if *entry == 1 {
            out.push(col.clone());
        } else {
            out.push(format!("{col}_{}", *entry));
        }
    }
    out
}

/// Monta um objeto JSONL a partir das chaves e valores da linha.
fn build_jsonl_record(
    origin: Option<(&str, &str)>,
    keys: &[String],
    values: &[Value],
) -> Map<String, Value> {
    let mut map = Map::with_capacity(keys.len() + 2);
    if let Some((server, db)) = origin {
        map.insert("_server".to_string(), Value::String(server.to_string()));
        map.insert("_db".to_string(), Value::String(db.to_string()));
    }
    for (key, value) in keys.iter().zip(values.iter()) {
        map.insert(key.clone(), value.clone());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, mcp: Option<&str>, fetch_all: bool, dbs: &[&str]) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            host: "127.0.0.1".to_string(),
            username: "admin".to_string(),
            mcp_username: mcp.map(str::to_string),
            fetch_all_databases: fetch_all,
            databases: dbs.iter().map(|d| (*d).to_string()).collect(),
            exclude_patterns: vec!["template*".to_string(), "postgres".to_string()],
            ..ServerConfigEntry::default()
        }
    }

    #[test]
    fn mcp_filter_exposes_only_servers_with_mcp_username() {
        let servers = vec![
            server("common", None, false, &["a"]),
            server("blank", Some("   "), false, &["a"]),
            server("ro", Some("mustel_ro"), true, &[]),
        ];

        let enabled = mcp_enabled_servers(&servers);
        assert_eq!(enabled.len(), 1);
        assert_eq!(enabled[0].name, "ro");

        assert!(find_mcp_server(&servers, "RO").is_ok());
        assert!(find_mcp_server(&servers, "common").is_err());
        assert!(find_mcp_server(&servers, "missing").is_err());
    }

    #[test]
    fn database_scope_respects_fixed_list_and_exclude_patterns() {
        let fixed = server("fixed", Some("mustel_ro"), false, &["app", "postgres"]);
        assert_eq!(filtered_configured_databases(&fixed), vec!["app"]);
        assert!(ensure_database_allowed(&fixed, "app").is_ok());
        assert!(ensure_database_allowed(&fixed, "other").is_err());
        assert!(ensure_database_allowed(&fixed, "postgres").is_err());

        let discover = server("disc", Some("mustel_ro"), true, &[]);
        assert!(ensure_database_allowed(&discover, "tenant_1").is_ok());
        assert!(ensure_database_allowed(&discover, "template0").is_err());
        assert!(ensure_database_allowed(&discover, "postgres").is_err());
    }

    #[test]
    fn format_many_inline_groups_cols_counts_empties_and_keeps_divergent_headers() {
        let outcomes = vec![
            ManyDbOutcome::Rows(SingleDbResult {
                server: "prod".to_string(),
                database: "tenant_a".to_string(),
                cols: vec!["id".to_string(), "status".to_string()],
                rows: vec![vec![json!(1), json!("open")]],
                truncated: false,
            }),
            ManyDbOutcome::Rows(SingleDbResult {
                server: "prod".to_string(),
                database: "tenant_b".to_string(),
                cols: vec!["id".to_string(), "state".to_string()],
                rows: vec![vec![json!(2), json!("err")]],
                truncated: true,
            }),
            ManyDbOutcome::Rows(SingleDbResult {
                server: "prod".to_string(),
                database: "tenant_empty".to_string(),
                cols: vec!["id".to_string(), "status".to_string()],
                rows: Vec::new(),
                truncated: false,
            }),
            ManyDbOutcome::Error(DbError {
                server: "prod".to_string(),
                database: "tenant_bad".to_string(),
                error: "3D000: database does not exist".to_string(),
            }),
        ];

        let value = format_many_inline(&outcomes, MANY_MAX_INLINE_BYTES);
        assert_eq!(value["cols"], json!(["id", "status"]));
        assert_eq!(value["empty_count"], json!(1));
        assert!(value["truncated"].as_bool().unwrap_or(false));
        assert_eq!(value["results"].as_array().expect("array").len(), 2);
        assert!(value["results"][0].get("cols").is_none());
        assert_eq!(value["results"][1]["cols"], json!(["id", "state"]));
        assert_eq!(value["errors"][0]["db"], json!("tenant_bad"));
    }

    #[test]
    fn unique_column_keys_disambiguate_duplicates() {
        let keys = unique_column_keys(&[
            "id".to_string(),
            "id".to_string(),
            "name".to_string(),
            "id".to_string(),
        ]);
        assert_eq!(keys, vec!["id", "id_2", "name", "id_3"]);
    }
}

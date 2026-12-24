//! Teste de integração do protocolo MCP (`rmcp`) sobre `tokio::io::duplex`.
//!
//! Prova o ciclo completo sem depender de Postgres nem do cofre do SO: `initialize`,
//! `notifications/initialized`, `ping`, `tools/list` (as 5 tools com `read_only_hint = true`),
//! `list_servers` sem vazamento de credenciais/hosts, `list_databases` com lista fixa sem conectar,
//! recusa de banco fora do cadastro (D13), recusa de servidor sem `mcpUsername` e recusa de SQL de
//! escrita/`COPY`/`EXPLAIN ANALYZE` pela Camada 1 — garantindo que toda linha emitida é JSON-RPC
//! válido.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use mustel_core::config::ServerConfigEntry;
use mustel_core::signal::CancellationToken;
use mustel_mcp::pool::{DEFAULT_IDLE_TTL, InMemoryPasswordProvider, ServerPool};
use mustel_mcp::server::MustelMcpServer;

/// Envia uma linha JSON-RPC e lê a resposta correspondente, garantindo que cada linha é JSON válido.
async fn send_and_recv(
    writer: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
    reader: &mut BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
    payload: &Value,
) -> Value {
    let mut bytes = serde_json::to_vec(payload).expect("serializa request");
    bytes.push(b'\n');
    writer.write_all(&bytes).await.expect("envia");
    writer.flush().await.expect("flush");

    let mut line = String::new();
    reader.read_line(&mut line).await.expect("lê linha");
    assert!(!line.trim().is_empty(), "esperava resposta JSON-RPC");
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("stdout não é JSON: {error}: {line}"))
}

#[tokio::test]
/// CONTRACT: IF-273
/// CONTRACT: IF-274
/// CONTRACT: IF-278
async fn protocol_exposes_five_read_only_tools_and_enforces_scope_and_policy() {
    let servers = vec![
        ServerConfigEntry {
            name: "hidden".to_string(),
            host: "secret-host.internal".to_string(),
            port: 5432,
            username: "super_admin".to_string(),
            mcp_username: None,
            databases: vec!["privado".to_string()],
            ..ServerConfigEntry::default()
        },
        ServerConfigEntry {
            name: "fixed".to_string(),
            host: "fixed-host.internal".to_string(),
            port: 5433,
            username: "admin".to_string(),
            mcp_username: Some("mustel_ro".to_string()),
            fetch_all_databases: false,
            databases: vec!["app".to_string(), "postgres".to_string()],
            exclude_patterns: vec!["template*".to_string(), "postgres".to_string()],
            ..ServerConfigEntry::default()
        },
    ];

    let pool = Arc::new(ServerPool::with_provider(
        Arc::new(InMemoryPasswordProvider::new()),
        DEFAULT_IDLE_TTL,
    ));
    let server = MustelMcpServer::with_servers(servers, pool);
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let token = CancellationToken::new();
    let task = tokio::spawn(mustel_mcp::serve_on_transport(
        server,
        server_io,
        token.clone(),
    ));

    let (read_half, mut write_half) = tokio::io::split(client_io);
    let mut reader = BufReader::new(read_half);

    // 1. initialize
    let init = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2026-07-28",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "0.1.0" }
            }
        }),
    )
    .await;
    assert!(init.get("result").is_some(), "initialize falhou: {init}");

    // 2. notifications/initialized
    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let mut buf = serde_json::to_vec(&notif).expect("notif");
    buf.push(b'\n');
    write_half.write_all(&buf).await.expect("envia notif");
    write_half.flush().await.expect("flush notif");

    // 3. ping
    let ping = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    )
    .await;
    assert!(ping.get("result").is_some(), "ping falhou: {ping}");

    // 4. tools/list: exatamente as 5 tools, todas read_only_hint = true.
    let tools_resp = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )
    .await;
    let tools = tools_resp["result"]["tools"]
        .as_array()
        .expect("lista de tools");
    let mut names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("nome"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "get_schema",
            "list_databases",
            "list_servers",
            "query",
            "query_many"
        ]
    );
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            json!(true),
            "tool sem readOnlyHint: {tool}"
        );
    }

    // 5. list_servers: esconde `hidden` e não vaza host/port/username/password.
    let list_servers = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "list_servers", "arguments": {} }
        }),
    )
    .await;
    let text = list_servers["result"]["content"][0]["text"]
        .as_str()
        .expect("texto");
    assert!(!text.contains("hidden"), "{text}");
    assert!(!text.contains("fixed-host.internal"), "{text}");
    assert!(!text.contains("mustel_ro"), "{text}");
    assert!(!text.contains("super_admin"), "{text}");
    let parsed: Value = serde_json::from_str(text).expect("json estruturado");
    assert_eq!(parsed["servers"][0]["name"], "fixed");
    assert_eq!(parsed["servers"][0]["databases"], json!(["app"]));

    // 6. list_databases em servidor com lista fixa não precisa conectar.
    let list_dbs = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "list_databases", "arguments": { "server": "fixed" } }
        }),
    )
    .await;
    assert_eq!(list_dbs["result"]["isError"], json!(false), "{list_dbs}");
    let db_payload: Value = serde_json::from_str(
        list_dbs["result"]["content"][0]["text"]
            .as_str()
            .expect("txt"),
    )
    .expect("json");
    assert_eq!(db_payload["databases"], json!(["app"]));

    // 7. Recusa servidor sem `mcpUsername` e banco fora da lista fixa (D13).
    let hidden_call = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "list_databases", "arguments": { "server": "hidden" } }
        }),
    )
    .await;
    assert_eq!(hidden_call["result"]["isError"], json!(true));

    let out_of_scope = send_and_recv(
        &mut write_half,
        &mut reader,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "query",
                "arguments": { "server": "fixed", "database": "other_db", "sql": "SELECT 1" }
            }
        }),
    )
    .await;
    assert_eq!(out_of_scope["result"]["isError"], json!(true));
    assert!(
        out_of_scope["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("outside the configured database list"),
        "{out_of_scope}"
    );

    // 8. Recusa INSERT, COPY TO STDOUT e EXPLAIN ANALYZE pela Camada 1 (sem abrir conexão).
    for (id, sql) in [
        (8, "INSERT INTO users VALUES (1)"),
        (9, "COPY users TO STDOUT"),
        (10, "EXPLAIN ANALYZE SELECT 1"),
    ] {
        let resp = send_and_recv(
            &mut write_half,
            &mut reader,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "query",
                    "arguments": { "server": "fixed", "database": "app", "sql": sql }
                }
            }),
        )
        .await;
        assert_eq!(resp["result"]["isError"], json!(true), "{sql}: {resp}");
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("Read-only policy"),
            "{sql}: {resp}"
        );
    }

    drop(write_half);
    drop(reader);
    token.cancel();
    let _ = task.await.expect("task termina");
}

//! Testes de integração do `mustel-mcp` contra um PostgreSQL real (gated em `MUSTEL_PG_TEST_URL`).
//!
//! Valida de ponta a ponta as três camadas somente leitura, `get_schema` em dois níveis,
//! truncamento inline `limit + 1`, exportação JSONL privada (`save_to_file: true`) e o limite de
//! no máximo uma conexão ativa por servidor em `query_many`.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use mustel_core::config::ServerConfigEntry;
use mustel_core::postgres::client::connect;
use mustel_core::postgres::settings::ConnectionSettings;
use mustel_core::signal::CancellationToken;
use mustel_mcp::executor::{
    DEFAULT_COMMAND_TIMEOUT, TargetSpec, run_get_schema, run_query, run_query_many,
};
use mustel_mcp::pool::{DEFAULT_IDLE_TTL, InMemoryPasswordProvider, ServerPool};

fn admin_settings() -> Option<ConnectionSettings> {
    let url = std::env::var("MUSTEL_PG_TEST_URL").ok()?;
    let config = tokio_postgres::Config::from_str(&url).ok()?;

    let host = config
        .get_hosts()
        .first()
        .map(|host| match host {
            tokio_postgres::config::Host::Tcp(name) => name.clone(),
            #[cfg(unix)]
            tokio_postgres::config::Host::Unix(path) => path.display().to_string(),
        })
        .unwrap_or_else(|| "localhost".to_string());

    Some(ConnectionSettings {
        host,
        port: config.get_ports().first().copied().unwrap_or(5432),
        user: config.get_user().unwrap_or("postgres").to_string(),
        password: config
            .get_password()
            .map(|bytes| String::from_utf8_lossy(bytes).to_string()),
        database: config.get_dbname().map(str::to_string),
        ..ConnectionSettings::default()
    })
}

#[tokio::test]
async fn end_to_end_read_only_layers_schema_export_and_single_connection_pool() {
    let Some(admin_cfg) = admin_settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL to run MCP Postgres integration tests");
        return;
    };

    let admin_db = admin_cfg
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let admin = connect(&admin_cfg).await.expect("conecta admin");
    let suffix = std::process::id();
    let ro_role = format!("mustel_mcp_ro_{suffix}");
    let ro_pass = "mustel_mcp_ro_pass";
    let db2 = format!("mustel_mcp_db2_{suffix}");
    let parent = format!("mcp_parent_{suffix}");
    let child = format!("mcp_child_{suffix}");
    let writer_fn = format!("mcp_write_fn_{suffix}");

    // Limpa e prepara banco secundário, role read-only e objetos de teste.
    let maintenance = ConnectionSettings {
        database: Some("postgres".to_string()),
        ..admin_cfg.clone()
    };
    let maint = connect(&maintenance).await.expect("conecta postgres");
    let _ = maint
        .batch_execute(&format!("DROP DATABASE IF EXISTS \"{db2}\""))
        .await;
    maint
        .batch_execute(&format!("CREATE DATABASE \"{db2}\""))
        .await
        .expect("cria db2");

    admin
        .batch_execute(&format!(
            "DROP FUNCTION IF EXISTS {writer_fn}();
             DROP TABLE IF EXISTS {child} CASCADE;
             DROP TABLE IF EXISTS {parent} CASCADE;
             DROP ROLE IF EXISTS {ro_role};
             CREATE ROLE {ro_role} LOGIN PASSWORD '{ro_pass}';
             GRANT pg_read_all_data TO {ro_role};
             CREATE TABLE {parent} (id bigint PRIMARY KEY, name text NOT NULL);
             CREATE TABLE {child} (
                 id bigint PRIMARY KEY,
                 parent_id bigint NOT NULL REFERENCES {parent}(id),
                 note text
             );
             CREATE FUNCTION {writer_fn}() RETURNS integer LANGUAGE plpgsql AS $$
             BEGIN
                 INSERT INTO {parent} (id, name) VALUES (999, 'blocked');
                 RETURN 1;
             END;
             $$;"
        ))
        .await
        .expect("prepara cenário");

    let admin_server = ServerConfigEntry {
        name: "admin_srv".to_string(),
        host: admin_cfg.host.clone(),
        port: admin_cfg.port,
        username: admin_cfg.user.clone(),
        mcp_username: Some(admin_cfg.user.clone()),
        databases: vec![admin_db.clone()],
        ssl_mode: "Disable".to_string(),
        ..ServerConfigEntry::default()
    };
    let ro_server = ServerConfigEntry {
        name: "ro_srv".to_string(),
        host: admin_cfg.host.clone(),
        port: admin_cfg.port,
        username: admin_cfg.user.clone(),
        mcp_username: Some(ro_role.clone()),
        databases: vec![admin_db.clone(), db2.clone()],
        ssl_mode: "Disable".to_string(),
        ..ServerConfigEntry::default()
    };

    let passwords = Arc::new(InMemoryPasswordProvider::new());
    if let Some(pw) = &admin_cfg.password {
        passwords.insert("admin_srv", pw);
    }
    passwords.insert("ro_srv", ro_pass);

    let pool = Arc::new(ServerPool::with_provider(passwords, DEFAULT_IDLE_TTL));
    let token = CancellationToken::new();

    // 1. Superuser recusado no preflight.
    let err = pool
        .acquire(&admin_server, &admin_db, DEFAULT_COMMAND_TIMEOUT)
        .await
        .err()
        .expect("admin deve ser recusado");
    assert!(err.to_string().contains("not eligible"), "{err}");

    // 2. Role read-only aceito; função de escrita bloqueada com 25006.
    let write_err = run_query(
        &ro_server,
        &admin_db,
        &format!("SELECT {writer_fn}()"),
        Some(10),
        false,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect_err("função de escrita deve falhar em READ ONLY");
    assert!(write_err.to_string().contains("25006"), "{write_err}");

    // 3. COPY TO STDOUT recusado pela allowlist.
    let copy_err = run_query(
        &ro_server,
        &admin_db,
        &format!("COPY {parent} TO STDOUT"),
        Some(10),
        false,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect_err("COPY TO STDOUT recusado");
    assert!(
        copy_err.to_string().contains("Read-only policy"),
        "{copy_err}"
    );

    // 4. Inline corta em limit + 1 com truncated = true.
    let inline = run_query(
        &ro_server,
        &admin_db,
        "SELECT g FROM generate_series(1, 10) AS g",
        Some(3),
        false,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("query inline");
    assert_eq!(inline["rows"].as_array().expect("rows").len(), 3);
    assert_eq!(inline["truncated"], json!(true));

    // 4b. Reuso da mesma conexão ociosa no mesmo (server, db).
    let pid_first = run_query(
        &ro_server,
        &admin_db,
        "SELECT pg_backend_pid()",
        Some(5),
        false,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("pid 1");
    let pid_second = run_query(
        &ro_server,
        &admin_db,
        "SELECT pg_backend_pid()",
        Some(5),
        false,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("pid 2");
    let pid1 = pid_first["rows"][0][0].as_i64().expect("pid1 inteiro");
    let pid2 = pid_second["rows"][0][0].as_i64().expect("pid2 inteiro");
    assert_eq!(pid1, pid2, "esperava reuso da mesma conexão no slot");

    // 4c. Duas chamadas concorrentes no mesmo servidor são serializadas (<= 1 conexão ativa).
    let concurrent_sql = format!(
        "SELECT pg_sleep(0.15), \
         (SELECT count(*)::int FROM pg_stat_activity WHERE usename = '{ro_role}') AS active_conns"
    );
    let (res_a, res_b) = tokio::join!(
        run_query(
            &ro_server,
            &admin_db,
            &concurrent_sql,
            Some(5),
            false,
            &pool,
            DEFAULT_COMMAND_TIMEOUT,
            &token,
        ),
        run_query(
            &ro_server,
            &admin_db,
            &concurrent_sql,
            Some(5),
            false,
            &pool,
            DEFAULT_COMMAND_TIMEOUT,
            &token,
        ),
    );
    let res_a = res_a.expect("concurrent query a");
    let res_b = res_b.expect("concurrent query b");
    assert!(
        res_a["rows"][0][1].as_i64() <= Some(1),
        "esperava <= 1 conexão ativa em a: {res_a}"
    );
    assert!(
        res_b["rows"][0][1].as_i64() <= Some(1),
        "esperava <= 1 conexão ativa em b: {res_b}"
    );

    // 5. save_to_file: true gera JSONL válido com modo 0600 no Unix.
    let exported = run_query(
        &ro_server,
        &admin_db,
        "SELECT g AS n FROM generate_series(1, 25) AS g",
        None,
        true,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("export jsonl");
    assert_eq!(exported["format"], json!("jsonl"));
    assert_eq!(exported["total_rows"], json!(25));
    assert_eq!(exported["sample"].as_array().expect("sample").len(), 20);
    let file_path = exported["file"].as_str().expect("file");
    let content = std::fs::read_to_string(file_path).expect("lê jsonl");
    let lines: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str(line).expect("linha válida"))
        .collect();
    assert_eq!(lines.len(), 25);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(file_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_file(file_path);

    // 6. query_many em 2 bancos do mesmo servidor nunca abre > 1 conexão do role.
    let many = run_query_many(
        std::slice::from_ref(&ro_server),
        &[TargetSpec {
            server: "ro_srv".to_string(),
            databases: Some(vec![admin_db.clone(), db2.clone()]),
            all: false,
        }],
        &format!(
            "SELECT count(*)::int AS active_conns FROM pg_stat_activity WHERE usename = '{ro_role}'"
        ),
        Some(5),
        false,
        Arc::clone(&pool),
        Duration::from_secs(30),
        &token,
    )
    .await
    .expect("query_many");
    let results = many["results"].as_array().expect("results");
    assert_eq!(results.len(), 2);
    for item in results {
        let count = item["rows"][0][0].as_i64().expect("contagem");
        assert!(count <= 1, "esperava <= 1 conexão ativa: {many}");
    }

    // 7. get_schema em dois níveis: visão geral (<= 20 relações inline) e detalhe explícito.
    let key = format!("public.{child}");
    let overview = run_get_schema(
        &ro_server,
        &admin_db,
        None,
        Some(&child),
        None,
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("get_schema overview");
    assert_eq!(
        overview["tables"][&key]["cols"],
        json!(["id:bigint*", "parent_id:bigint!", "note:text"])
    );

    let schema = run_get_schema(
        &ro_server,
        &admin_db,
        None,
        None,
        Some(std::slice::from_ref(&key)),
        &pool,
        DEFAULT_COMMAND_TIMEOUT,
        &token,
    )
    .await
    .expect("get_schema");
    assert_eq!(
        schema["tables"][&key]["cols"],
        json!(["id:bigint*", "parent_id:bigint!", "note:text"])
    );
    assert_eq!(
        schema["tables"][&key]["fks"],
        json!([format!("parent_id->public.{parent}.id")])
    );

    pool.close_all().await;

    // Limpeza final.
    admin
        .batch_execute(&format!(
            "DROP FUNCTION IF EXISTS {writer_fn}();
             DROP TABLE IF EXISTS {child} CASCADE;
             DROP TABLE IF EXISTS {parent} CASCADE;
             DROP ROLE IF EXISTS {ro_role};"
        ))
        .await
        .expect("limpa objetos");
    let _ = maint
        .batch_execute(&format!("DROP DATABASE IF EXISTS \"{db2}\""))
        .await;
}

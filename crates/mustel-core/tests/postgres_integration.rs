//! Testes de integração contra um Postgres de verdade (T19).
//!
//! **Gate**: só rodam quando `MUSTEL_PG_TEST_URL` está definida, porque dependem de um servidor no ar.
//! Nesta máquina o Docker Desktop estava parado, então **não** foram executados durante a migração —
//! o que valida a camada até aqui são os testes unitários de `postgres/*`.
//!
//! Como rodar:
//! ```text
//! docker run -d --name mustel-t19-pg -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=mustel_test -p 55432:5432 postgres:16
//! MUSTEL_PG_TEST_URL=postgres://postgres:dev@localhost:55432/mustel_test cargo test -p mustel-core --test postgres_integration
//! ```

use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mustel_core::postgres::client::{connect, create_database_if_missing};
use mustel_core::postgres::settings::ConnectionSettings;
use mustel_core::postgres::value::{TextValue, format_cell};
use mustel_core::query::executor::{self, DatabaseTarget, ExecutionRequest, ServerPlan};
use mustel_core::signal::cancellation_token;

/// Configuração derivada de `MUSTEL_PG_TEST_URL`, ou `None` quando o gate não foi aberto.
///
/// Usa o próprio parser do driver: assim o teste não depende de mais uma biblioteca e exercita o
/// mesmo caminho de configuração que a aplicação usa.
fn settings() -> Option<ConnectionSettings> {
    let url = std::env::var("MUSTEL_PG_TEST_URL").ok()?;
    let config = tokio_postgres::Config::from_str(&url).ok()?;

    let host = config
        .get_hosts()
        .first()
        .map(|host| match host {
            tokio_postgres::config::Host::Tcp(name) => name.clone(),
            // O variante só existe em Unix; no Windows o enum tem apenas `Tcp`.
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
async fn connects_and_reads_a_scalar() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL to run the integration tests");
        return;
    };

    let client = connect(&settings).await.expect("connect");
    let row = client
        .query_one("SELECT 1 AS one", &[])
        .await
        .expect("query");
    let value: i32 = row.get("one");
    assert_eq!(value, 1);
}

#[tokio::test]
async fn a_wrong_password_is_classified_for_the_exit_codes() {
    let Some(mut settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    settings.password = Some("senha-errada".to_string());
    let error = connect(&settings).await.expect_err("must fail");

    // Autenticação recusada **tem** SQLSTATE (`28P01`), então o oráculo devolve 10 (a mesma regra:
    // `NpgsqlException { SqlState: not null }` → 10). O 11 fica para falhas sem SQLSTATE.
    let mustel_core::error::CoreError::Postgres { sqlstate, .. } = &error else {
        panic!("falha de autenticação precisa ser erro de Postgres: {error:?}");
    };
    assert_eq!(
        sqlstate.as_deref(),
        Some("28P01"),
        "SQLSTATE de senha inválida"
    );
    assert_eq!(
        error.exit_code(),
        mustel_core::error::exit_code::POSTGRES_WITH_SQLSTATE,
        "com SQLSTATE o código é 10"
    );
}

#[tokio::test]
async fn an_unreachable_server_fails_instead_of_hanging() {
    let Some(mut settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    // Porta fechada na própria máquina: recusa rápida, sem depender de timeout longo.
    settings.port = 1;
    settings.connect_timeout = std::time::Duration::from_secs(2);

    let started = std::time::Instant::now();
    let error = connect(&settings).await.expect_err("must fail");
    assert!(
        matches!(error, mustel_core::error::CoreError::Postgres { .. }),
        "recusa de conexão precisa ser erro de Postgres: {error:?}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "não pode ficar pendurado no timeout"
    );
}

#[tokio::test]
/// CONTRACT: IF-071
/// CONTRACT: IF-072
/// CONTRACT: IF-165
async fn create_database_if_missing_creates_it_once() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    // Nome fixo para o teste conseguir limpar o que cria, mesmo se falhar no meio.
    let name = "mustel_it_banco_criado";
    drop_database(&settings, name).await;

    let created = create_database_if_missing(&settings, name)
        .await
        .expect("cria o banco");
    assert!(created, "a primeira chamada cria");

    let created_again = create_database_if_missing(&settings, name)
        .await
        .expect("confere o banco");
    assert!(!created_again, "a segunda chamada só confirma que existe");

    // E é um banco de verdade: aceita conexão.
    {
        let target = ConnectionSettings {
            database: Some(name.to_string()),
            ..settings.clone()
        };
        let client = connect(&target).await.expect("conecta no banco criado");
        let one: i32 = client
            .query_one("SELECT 1", &[])
            .await
            .expect("roda consulta")
            .get(0);
        assert_eq!(one, 1);
    }

    drop_database(&settings, name).await;
}

/// Derruba o banco de teste que este arquivo cria (o nome é fixo, então o teste é o dono dele).
async fn drop_database(settings: &ConnectionSettings, name: &str) {
    let maintenance = ConnectionSettings {
        database: Some("postgres".to_string()),
        ..settings.clone()
    };

    if let Ok(client) = connect(&maintenance).await {
        let _ = client
            .batch_execute(&format!("DROP DATABASE IF EXISTS \"{name}\""))
            .await;
    }
}

#[tokio::test]
async fn reads_the_types_the_csv_export_cares_about() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let client = connect(&settings).await.expect("connect");
    let row = client
        .query_one(
            "SELECT true AS b, 9223372036854775807::int8 AS big, 1.5::float8 AS f, \
             'texto'::text AS t, '{\"a\":1}'::jsonb AS j, NULL::int AS n",
            &[],
        )
        .await
        .expect("query");

    // O que se verifica aqui é que cada tipo tem caminho de conversão definido; o texto que vai ao
    // CSV é conferido contra o oráculo no T32 (ver postgres/value.rs).
    assert!(row.get::<_, bool>("b"));
    assert_eq!(row.get::<_, i64>("big"), i64::MAX);
    assert!((row.get::<_, f64>("f") - 1.5).abs() < f64::EPSILON);
    assert_eq!(row.get::<_, &str>("t"), "texto");
    assert_eq!(row.get::<_, Option<i32>>("n"), None);
    assert_eq!(format_cell(&TextValue::Null), "");

    let json: serde_json::Value = row.get("j");
    assert_eq!(json["a"], 1);
}

#[tokio::test]
/// CONTRACT: IF-039
async fn the_query_stream_hands_the_rows_one_by_one() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let mut stream = mustel_core::postgres::client::QueryStream::open(
        &settings,
        "SELECT n AS id, 'texto ' || n AS texto FROM generate_series(1, 500) AS n",
        Duration::from_secs(30),
        false,
    )
    .await
    .expect("abre a consulta");

    assert_eq!(stream.columns(), ["id".to_string(), "texto".to_string()]);

    let mut rows = Vec::new();
    while let Some(row) = stream.next_row().await.expect("linha") {
        rows.push(row);
    }

    assert_eq!(rows.len(), 500, "o fluxo entrega todas as linhas");
    assert_eq!(rows[0], ["1".to_string(), "texto 1".to_string()]);
    assert_eq!(rows[499], ["500".to_string(), "texto 500".to_string()]);
}

#[tokio::test]
async fn the_command_timeout_fires_on_a_slow_read() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    // `pg_sleep` devolve `void` (uma linha) depois de dormir; com o timeout de 1s a execução estoura,
    // como o `CommandTimeout` do Npgsql. O estouro pode acontecer na abertura (o servidor só manda a
    // descrição das colunas quando começa a produzir o resultado) ou na leitura da linha.
    let error = match mustel_core::postgres::client::QueryStream::open(
        &settings,
        "SELECT pg_sleep(3)",
        Duration::from_secs(1),
        false,
    )
    .await
    {
        Err(error) => error,
        Ok(mut stream) => stream.next_row().await.expect_err("estoura no timeout"),
    };

    assert!(
        matches!(error, mustel_core::error::CoreError::Timeout(_)),
        "erro de timeout, não de Postgres: {error:?}"
    );
}

#[tokio::test]
/// CONTRACT: IF-271
async fn a_read_only_stream_rejects_a_write_with_sqlstate_25006() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    // Nome único para o teste nunca colidir com uma tabela real; a escrita é recusada antes de
    // criar qualquer coisa.
    let table = format!("mustel_read_only_blocked_{}", std::process::id());
    let sql = format!("CREATE TABLE {table} (id int)");

    let error = match mustel_core::postgres::client::QueryStream::open(
        &settings,
        &sql,
        Duration::from_secs(30),
        true,
    )
    .await
    {
        Err(error) => error,
        Ok(mut stream) => stream
            .next_row()
            .await
            .expect_err("a escrita precisa ser recusada"),
    };

    let mustel_core::error::CoreError::Postgres { sqlstate, message } = error else {
        panic!("a recusa precisa ser erro de Postgres: {error:?}");
    };
    assert_eq!(sqlstate.as_deref(), Some("25006"), "{message}");
}

#[tokio::test]
async fn a_read_only_stream_still_reads() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let mut stream = mustel_core::postgres::client::QueryStream::open(
        &settings,
        "SELECT 1 AS one",
        Duration::from_secs(30),
        true,
    )
    .await
    .expect("abre a consulta read-only");

    assert_eq!(
        stream.next_row().await.expect("lê a linha"),
        Some(vec!["1".to_string()])
    );
    assert!(
        stream.next_row().await.expect("fim").is_none(),
        "a transação read-only não muda o resultado"
    );
}

/// Roda o executor com dois servidores, um banco cada, e devolve o tempo.
async fn run_two_servers(settings: &ConnectionSettings, max_parallelism: usize) -> f64 {
    let directory = tempfile::tempdir().expect("tempdir");
    let request = ExecutionRequest {
        servers: ["um", "dois"]
            .iter()
            .map(|name| ServerPlan {
                name: (*name).to_string(),
                max_parallelism: 1,
                databases: vec![DatabaseTarget {
                    database: settings.database.clone().unwrap_or_default(),
                    settings: settings.clone(),
                }],
            })
            .collect(),
        sql: Arc::from("SELECT pg_sleep(2)"),
        read_only: false,
        directory: directory.path().to_path_buf(),
        timestamp: "ts".to_string(),
        max_parallelism,
        command_timeout: Duration::from_secs(60),
        escape_formulas: false,
    };

    let started = Instant::now();
    let outcome = executor::execute(
        &request,
        &mustel_core::events::NoopSink,
        &cancellation_token(),
    )
    .await
    .expect("executa");
    let elapsed = started.elapsed().as_secs_f64();

    assert_eq!(outcome.successes, 2, "os dois servidores responderam");
    assert_eq!(outcome.failures, 0);
    assert!(
        outcome.consolidated.is_some(),
        "com linhas dos dois, sai consolidado"
    );

    elapsed
}

#[tokio::test]
async fn servers_run_in_parallel_up_to_the_configured_degree() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    // Cada servidor dorme 2s. Com grau 2 os dois dormem juntos (~2s); com grau 1, um depois do outro
    // (~4s). É o `defaults.MaxParallelism` do `Parallel.ForEachAsync` externo do legado.
    let parallel = run_two_servers(&settings, 2).await;
    let serial = run_two_servers(&settings, 1).await;

    assert!(
        serial > parallel * 1.5,
        "grau 1 tinha de ser bem mais lento: paralelo {parallel:.1}s, serial {serial:.1}s"
    );
}

/// O esquema lido do catálogo traz tabela, view, colunas com tipo e função com assinatura.
///
/// Cria objetos temporários com nome único (o banco é compartilhado entre execuções), lê o esquema e
/// confere o que o autocomplete vai usar. Também prova o agrupamento de sobrecargas: a mesma função
/// declarada duas vezes vira **um** item, com as duas assinaturas.
#[tokio::test]
async fn the_catalog_loads_tables_columns_and_functions() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let client = connect(&settings).await.expect("conecta");
    let suffix = std::process::id();
    let table = format!("t_esquema_{suffix}");
    let view = format!("v_esquema_{suffix}");
    let function = format!("f_esquema_{suffix}");

    client
        .batch_execute(&format!(
            "CREATE TABLE {table} (id integer PRIMARY KEY, nome text NOT NULL, valor numeric(10,2));
             CREATE VIEW {view} AS SELECT id, nome FROM {table};
             CREATE FUNCTION {function}(a integer, b text) RETURNS integer
                LANGUAGE sql AS 'SELECT a';
             CREATE FUNCTION {function}(a bigint) RETURNS bigint
                LANGUAGE sql AS 'SELECT a';"
        ))
        .await
        .expect("cria os objetos do teste");

    let schema = mustel_core::usecases::schema::load(&client)
        .await
        .expect("lê o esquema");

    // Tabela: colunas na ordem, com o tipo formatado.
    let table_entry = schema
        .tables
        .iter()
        .find(|entry| entry.name == table)
        .expect("a tabela criada aparece");
    assert_eq!(
        table_entry.kind,
        mustel_core::usecases::schema::RelationKind::Table
    );
    let columns: Vec<(&str, &str)> = table_entry
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column.type_name.as_str()))
        .collect();
    assert_eq!(
        columns,
        vec![
            ("id", "integer"),
            ("nome", "text"),
            ("valor", "numeric(10,2)")
        ]
    );

    // View aparece como view, com as colunas dela.
    let view_entry = schema
        .tables
        .iter()
        .find(|entry| entry.name == view)
        .expect("a view criada aparece");
    assert_eq!(
        view_entry.kind,
        mustel_core::usecases::schema::RelationKind::View
    );
    assert_eq!(view_entry.columns.len(), 2);

    // Função: uma entrada só, com as duas assinaturas agrupadas.
    let function_entry = schema
        .functions
        .iter()
        .find(|entry| entry.name == function)
        .expect("a função criada aparece");
    let arguments = function_entry.arguments.as_deref().unwrap_or("");
    assert!(
        arguments.contains("integer") && arguments.contains("text"),
        "assinatura da primeira sobrecarga: {arguments}"
    );
    assert!(
        arguments.contains("bigint"),
        "assinatura da segunda sobrecarga: {arguments}"
    );

    // Limpeza: o banco é compartilhado.
    client
        .batch_execute(&format!(
            "DROP VIEW IF EXISTS {view};
             DROP TABLE IF EXISTS {table} CASCADE;
             DROP FUNCTION IF EXISTS {function}(integer, text);
             DROP FUNCTION IF EXISTS {function}(bigint);"
        ))
        .await
        .expect("remove os objetos do teste");
}

/// A query de seleção lê os três formatos que o dono pode escrever (T2): connection string
/// Npgsql, colunas soltas e `server` explícito — e a porta aceita texto **e** inteiro.
#[tokio::test]
/// CONTRACT: IF-223
async fn a_selection_query_reads_strings_and_loose_columns() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let client = connect(&settings).await.expect("connect");
    let table = "mustel_t2_selection";

    client
        .batch_execute(&format!(
            "DROP TABLE IF EXISTS {table} CASCADE;
             CREATE TABLE {table} (
                 tenant text,
                 connection_string text,
                 host text,
                 database text,
                 server text
             );
             INSERT INTO {table} VALUES
                 ('string', 'Host=10.0.0.5;Port=5432;Database=producao;Username=ana;Password=segredo',
                  NULL, NULL, NULL),
                 ('colunas', NULL, '10.0.0.6', 'homolog', NULL),
                 ('servidor', NULL, '127.0.0.1', 'dev', 'Local 2'),
                 ('sem-banco', NULL, '10.0.0.5', NULL, NULL),
                 ('sem-host', NULL, NULL, 'orfa', NULL),
                 ('string-com-server',
                  'Host=127.0.0.1;Port=5432;Database=dev;Username=postgres',
                  NULL, 'dev', 'Local 2');"
        ))
        .await
        .expect("cria o cenário");

    let loaded = mustel_core::usecases::custom_databases::load(
        &client,
        &format!(
            "SELECT * FROM {table} ORDER BY
                 CASE tenant WHEN 'string' THEN 1 WHEN 'colunas' THEN 2 WHEN 'servidor' THEN 3 END"
        ),
    )
    .await
    .expect("roda a seleção");

    assert_eq!(
        loaded.ignored_rows, 2,
        "as duas linhas sem host/banco são contadas"
    );

    let string = &loaded.rows[0];
    assert_eq!(string.host.as_deref(), Some("10.0.0.5"));
    assert_eq!(string.port, Some(5432));
    assert_eq!(string.database.as_deref(), Some("producao"));
    assert_eq!(string.user.as_deref(), Some("ana"));
    assert_eq!(string.password.as_deref(), Some("segredo"));

    let columns = &loaded.rows[1];
    assert_eq!(columns.host.as_deref(), Some("10.0.0.6"));
    assert_eq!(columns.database.as_deref(), Some("homolog"));
    assert_eq!(
        columns.port, None,
        "sem coluna de porta, a do cadastro decide"
    );

    let named = &loaded.rows[2];
    assert_eq!(
        named.server.as_deref(),
        Some("Local 2"),
        "coluna `server` explícita"
    );
    assert_eq!(named.host.as_deref(), Some("127.0.0.1"));

    // A coluna `server` vale **ao lado** da connection string: com dois servidores no mesmo host e
    // porta, é ela que desempata (D9) — a string não sabe o nome do cadastro.
    let with_string = &loaded.rows[3];
    assert_eq!(with_string.host.as_deref(), Some("127.0.0.1"));
    assert_eq!(with_string.database.as_deref(), Some("dev"));
    assert_eq!(
        with_string.server.as_deref(),
        Some("Local 2"),
        "a coluna `server` sobrevive à leitura por connection string"
    );

    // A coluna `port` vale como **texto** e como **inteiro**: uma query de cada jeito.
    for (expression, expected) in [("'5433'::text", 5433u16), ("5433::int", 5433u16)] {
        let text = mustel_core::usecases::custom_databases::load(
            &client,
            &format!(
                "SELECT '10.0.0.6'::text AS host, {expression} AS port, 'homolog'::text AS database"
            ),
        )
        .await
        .expect("roda a seleção com porta");

        assert_eq!(text.rows[0].port, Some(expected), "porta como {expression}");
    }

    for row in &loaded.rows {
        if let Some(password) = &row.password {
            assert!(
                !format!("{row:?}").contains(password),
                "a senha não aparece em Debug"
            );
        }
    }

    client
        .batch_execute(&format!("DROP TABLE IF EXISTS {table} CASCADE"))
        .await
        .expect("limpa o cenário");
}

#[tokio::test]
async fn read_only_check_rejects_privileged_roles_and_accepts_pg_read_all_data() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let admin = connect(&settings).await.expect("conecta como admin");
    // O usuário de teste geralmente é superuser: precisa ser recusado.
    let admin_error = mustel_core::postgres::read_only_check::verify(&admin)
        .await
        .expect_err("admin não pode passar no preflight");
    assert!(
        admin_error.to_string().contains("not eligible"),
        "{admin_error}"
    );

    let suffix = std::process::id();
    let ro_role = format!("mustel_ro_test_{suffix}");
    let schema_role = format!("mustel_schema_test_{suffix}");
    let schema_name = format!("mustel_ro_schema_{suffix}");
    let password = "mustel_ro_test_password";

    admin
        .batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {schema_name} CASCADE;
             DROP ROLE IF EXISTS {ro_role};
             DROP ROLE IF EXISTS {schema_role};
             CREATE ROLE {schema_role} LOGIN PASSWORD '{password}';
             CREATE SCHEMA {schema_name};
             GRANT CREATE ON SCHEMA {schema_name} TO {schema_role};
             CREATE ROLE {ro_role} LOGIN PASSWORD '{password}';
             GRANT pg_read_all_data TO {ro_role};"
        ))
        .await
        .expect("prepara roles de teste");

    let ro_settings = ConnectionSettings {
        user: ro_role.clone(),
        password: Some(password.to_string()),
        ..settings.clone()
    };
    let ro_client = connect(&ro_settings).await.expect("conecta como ro");
    let verified = mustel_core::postgres::read_only_check::verify(&ro_client)
        .await
        .expect("role com pg_read_all_data precisa passar");
    assert_eq!(verified, ro_role);
    drop(ro_client);

    let schema_settings = ConnectionSettings {
        user: schema_role.clone(),
        password: Some(password.to_string()),
        ..settings.clone()
    };
    let schema_client = connect(&schema_settings)
        .await
        .expect("conecta como role com CREATE");
    let schema_error = mustel_core::postgres::read_only_check::verify(&schema_client)
        .await
        .expect_err("role com CREATE em schema deve ser recusado");
    assert!(
        schema_error.to_string().contains("CREATE privilege"),
        "{schema_error}"
    );
    drop(schema_client);

    admin
        .batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {schema_name} CASCADE;
             DROP ROLE IF EXISTS {ro_role};
             DROP ROLE IF EXISTS {schema_role};"
        ))
        .await
        .expect("limpa roles de teste");
}

#[tokio::test]
async fn json_query_stream_decodes_native_types_and_rolls_back() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let (client, handle) = mustel_core::postgres::client::connect_with_handle(&settings)
        .await
        .expect("conecta");

    let mut stream = mustel_core::postgres::client::JsonQueryStream::open_read_only(
        &client,
        "SELECT \
            NULL::int AS nil, \
            true AS flag, \
            123.45::numeric(10,2) AS amount, \
            ARRAY[1, NULL, 3]::int[] AS nums, \
            '{\"k\":\"v\"}'::jsonb AS payload, \
            '\\xdeadbeef'::bytea AS raw, \
            '10.0.0.0/24'::cidr AS net, \
            interval '2 days 03:00:00' AS span, \
            '2026-01-02T03:04:05Z'::timestamptz AS ts",
        Duration::from_secs(30),
    )
    .await
    .expect("abre stream json");

    let row = stream
        .next_row()
        .await
        .expect("lê linha")
        .expect("tem linha");
    assert_eq!(row[0], serde_json::Value::Null);
    assert_eq!(row[1], serde_json::json!(true));
    assert_eq!(row[2], serde_json::json!("123.45"));
    assert_eq!(row[3], serde_json::json!([1, null, 3]));
    assert_eq!(row[4], serde_json::json!({"k": "v"}));
    assert_eq!(row[5], serde_json::json!("\\xdeadbeef"));
    assert_eq!(row[6], serde_json::json!("10.0.0.0/24"));
    assert_eq!(row[7], serde_json::json!("2 days 03:00:00"));
    assert_eq!(row[8], serde_json::json!("2026-01-02T03:04:05Z"));
    assert!(stream.next_row().await.expect("fim").is_none());
    drop(stream);

    client.batch_execute("ROLLBACK").await.expect("rollback");
    drop(client);
    handle.await.expect("task encerra");
}

#[tokio::test]
async fn schema_filter_and_table_details_return_compact_pk_and_fks() {
    let Some(settings) = settings() else {
        eprintln!("skipped: set MUSTEL_PG_TEST_URL");
        return;
    };

    let client = connect(&settings).await.expect("conecta");
    let suffix = std::process::id();
    let parent = format!("mustel_parent_{suffix}");
    let child = format!("mustel_child_{suffix}");

    client
        .batch_execute(&format!(
            "DROP TABLE IF EXISTS {child} CASCADE;
             DROP TABLE IF EXISTS {parent} CASCADE;
             CREATE TABLE {parent} (id bigint PRIMARY KEY, name text NOT NULL);
             CREATE TABLE {child} (
                 id bigint PRIMARY KEY,
                 parent_id bigint NOT NULL REFERENCES {parent}(id),
                 note text
             );"
        ))
        .await
        .expect("cria tabelas");

    let filtered = mustel_core::usecases::schema::list_relations(&client, None, Some(&child))
        .await
        .expect("filtra");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].name, child);

    let targets = vec![mustel_core::usecases::schema::parse_table_ref(&format!(
        "public.{child}"
    ))];
    let details = mustel_core::usecases::schema::load_table_details(&client, &targets)
        .await
        .expect("detalhes");
    assert_eq!(details.len(), 1);
    let cols: Vec<String> = details[0].columns.iter().map(|c| c.compact()).collect();
    assert_eq!(cols, vec!["id:bigint*", "parent_id:bigint!", "note:text"]);
    let fks: Vec<String> = details[0]
        .foreign_keys
        .iter()
        .map(|fk| fk.compact())
        .collect();
    assert_eq!(fks, vec![format!("parent_id->public.{parent}.id")]);

    client
        .batch_execute(&format!(
            "DROP TABLE IF EXISTS {child} CASCADE;
             DROP TABLE IF EXISTS {parent} CASCADE;"
        ))
        .await
        .expect("limpa tabelas");
}

//! Testes de integração sem janela dos fluxos cruzados do backend GPUI.
//!
//! Exercitam sidebar, política de segurança read-only/destrutiva, recarga CSV, painel de IA,
//! encadeamento de cadastro de servidores, restauração de padrões em Settings e relatório
//! sanitizado de Activity.

#![cfg(feature = "gpui")]

use mustel_core::activity::{Area, Entry, Status};
use mustel_core::config::ServerConfigEntry;
use mustel_core::config::model::{GuiPrefs, GuiTheme};
use mustel_core::usecases::custom_databases::{DatabaseChoice, ServerSelection};
use mustel_core::usecases::ddl::Ddl;
use mustel_gui::request::{JobResult, Request};
use mustel_gui::selection::{ApplyScope, catalog};
use mustel_gui::state::ai_chat::AiChat;
use mustel_gui::ui_gpui::bridge::next_server_chain_request;
use mustel_gui::ui_gpui::screens::activity::{
    ActivityFilter, build_sanitized_report, filtered_indices,
};
use mustel_gui::ui_gpui::screens::query::{MAX_DISPLAY_ROWS, QueryModel, SavedQueriesState};
use mustel_gui::ui_gpui::screens::query_sidebar::QuerySidebarModel;
use mustel_gui::ui_gpui::screens::servers::ServerForm;
use mustel_gui::ui_gpui::screens::settings::SettingsModel;
use mustel_gui::ui_gpui::widgets::confirm_dialog::ConfirmationKind;

fn sample_server(name: &str) -> ServerConfigEntry {
    ServerConfigEntry {
        name: name.to_string(),
        host: "db.internal.example".to_string(),
        port: 5432,
        username: "admin".to_string(),
        mcp_username: Some("mcp_ro".to_string()),
        databases: vec!["app".to_string(), "analytics".to_string()],
        exclude_patterns: vec!["template*".to_string(), "postgres".to_string()],
        ..ServerConfigEntry::default()
    }
}

/// Fluxo ponta a ponta da tela Query: descoberta -> seleção -> trava read-only -> leitura CSV.
/// CONTRACT: IF-271
#[test]
fn query_model_sidebar_and_csv_roundtrip() {
    let server = sample_server("prod");
    let servers = vec![server];

    let mut sidebar = QuerySidebarModel::default();
    sidebar.sync_servers(&servers);
    let lost = sidebar.apply_job_result(&JobResult::Databases {
        server: "prod".to_string(),
        databases: Ok(catalog(["app", "analytics"])),
        has_password: true,
    });
    assert!(lost.is_none());

    let _ = sidebar.apply_job_result(&JobResult::Selection {
        query: "Primary".to_string(),
        scope: ApplyScope::All,
        selection: vec![ServerSelection {
            server: "prod".to_string(),
            databases: vec![DatabaseChoice {
                name: "app".to_string(),
                blocked_by: None,
                warning: None,
            }],
        }],
        ignored_rows: 0,
    });
    let targets = sidebar.targets(&servers);
    assert_eq!(targets, vec![("prod".to_string(), vec!["app".to_string()])]);

    let mut model = QueryModel {
        sql: "DELETE FROM sessions".to_string(),
        ..QueryModel::default()
    };
    let blocked = model
        .prepare_run(targets.clone(), true)
        .expect_err("read-only bloqueia DELETE");
    assert_eq!(blocked.kind, ConfirmationKind::ReadOnly);
    assert!(blocked.request.is_none());

    let confirm = model
        .prepare_run(targets, false)
        .expect_err("modo gravável exige confirmação");
    assert_eq!(confirm.kind, ConfirmationKind::Destructive);
    assert!(confirm.request.is_some());

    let dir = tempfile::tempdir().expect("tempdir");
    let csv_path = dir.path().join("consolidated.csv");
    let mut csv = String::from("\u{feff}Server,Database,answer\r\n");
    for row in 0..(MAX_DISPLAY_ROWS + 3) {
        csv.push_str(&format!("prod,app,{row}\r\n"));
    }
    std::fs::write(&csv_path, &csv).expect("grava csv");

    let reloaded = model.apply_result(&JobResult::QueryDone {
        consolidated: Some(csv_path),
        log: dir.path().join("log.csv"),
        servers: 1,
        successes: 1,
        failures: 0,
        total_rows: (MAX_DISPLAY_ROWS + 3) as u64,
    });
    assert!(reloaded);
    assert_eq!(model.results.header, vec!["Server", "Database", "answer"]);
    assert_eq!(model.results.total_rows, MAX_DISPLAY_ROWS + 3);
    assert_eq!(model.results.rows.len(), MAX_DISPLAY_ROWS);
}

/// Painel de IA nunca executa SQL automaticamente e queries salvas detectam edição/exclusão.
/// CONTRACT: IF-247
#[test]
fn ai_chat_and_saved_queries_preserve_safety_invariants() {
    let mut chat = AiChat {
        open: true,
        selected_server: "prod".to_string(),
        selected_database: "app".to_string(),
        selected_profile: "default".to_string(),
        ..AiChat::default()
    };
    chat.apply_ddl(Ddl {
        text: "CREATE TABLE orders (id bigint);".to_string(),
        dumped_at: "2026-12-24T10:00:00Z".to_string(),
    });
    chat.input = "count orders".to_string();
    let req = chat.ask().expect("gera pedido");
    assert!(matches!(req, Request::GenerateSql { .. }));
    assert!(!matches!(req, Request::RunQuery { .. }));

    chat.apply_reply("SELECT count(*) FROM orders;".to_string());
    chat.selected_database = "analytics".to_string();
    assert!(chat.shows_context_alert());

    let mut saved = SavedQueriesState::default();
    let _ = saved
        .upsert("Orders", "SELECT count(*) FROM orders;")
        .expect("salva");
    assert!(!saved.is_dirty("SELECT count(*) FROM orders;"));
    assert!(saved.is_dirty("SELECT 1;"));
    let _ = saved.remove("Orders");
    assert!(saved.source.is_none());
    assert!(saved.queries.is_empty());
}

/// Cópia de servidor omite nome/senhas, cadeia de jobs grava senhas em ordem,
/// `restore_defaults` preserva `read_only` e o relatório sanitizado mascara host.
/// CONTRACT: IF-215
/// CONTRACT: IF-266
/// CONTRACT: IF-267
#[test]
fn connections_and_settings_preserve_security_and_defaults() {
    let source = sample_server("prod");
    let mut form = ServerForm::new();
    form.password = "old-secret".to_string();
    form.mcp_password = "old-mcp-secret".to_string();
    form.copy_from(&source);
    assert!(form.draft.name.is_empty());
    assert!(form.password.is_empty());
    assert!(form.mcp_password.is_empty());
    assert_eq!(form.mcp_username, "mcp_ro");

    let mut pending_password = Some("pw".to_string());
    let mut pending_mcp = Some("mcp-pw".to_string());
    let step1 = next_server_chain_request(
        &JobResult::Saved("prod-copy".to_string()),
        &mut pending_password,
        &mut pending_mcp,
    );
    assert!(matches!(step1, Some(Request::SetPassword { .. })));

    let step2 = next_server_chain_request(
        &JobResult::PasswordSaved("prod-copy".to_string()),
        &mut pending_password,
        &mut pending_mcp,
    );
    assert!(matches!(step2, Some(Request::SetMcpPassword { .. })));

    let step3 = next_server_chain_request(
        &JobResult::McpPasswordSaved("prod-copy".to_string()),
        &mut pending_password,
        &mut pending_mcp,
    );
    assert!(matches!(step3, Some(Request::ReloadServers)));

    let prefs = GuiPrefs {
        theme: GuiTheme::Dark,
        read_only_queries: true,
        ..GuiPrefs::default()
    };
    let mut settings = SettingsModel::from_prefs(&prefs);
    settings.restore_defaults();
    assert_eq!(settings.theme, GuiTheme::System);
    assert!(settings.read_only);

    let entries = vec![
        Entry::new(Area::Query, "query.run", Status::Ok).with_target("prod"),
        Entry::new(Area::Connections, "db.test", Status::Error)
            .with_target("prod")
            .with_error("connection refused at db.internal.example"),
    ];
    let filter = ActivityFilter {
        errors_only: true,
        area: Some(Area::Connections),
        search: "refused".to_string(),
    };
    assert_eq!(filtered_indices(&entries, &filter), vec![1]);

    let report = build_sanitized_report(&entries, &[source], &[], 1_766_600_000_000);
    assert!(!report.text.contains("db.internal.example"));
    assert!(!report.text.contains("old-secret"));
}

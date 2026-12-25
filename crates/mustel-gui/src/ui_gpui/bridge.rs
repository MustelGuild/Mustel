//! Ponte reativa entre o worker `tokio` (`mustel-core`) e o modelo `Entity<AppModel>` do GPUI.
//!
//! Nenhum polling de 60 Hz ocorre aqui: o [`AsyncChannelSink`] envia eventos para um canal
//! `async_channel`, e a janela acorda sob demanda por meio de `cx.spawn` + `rx.recv().await`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context};
use mustel_core::config::model::{GuiPrefs, SelectionQuery};
use mustel_core::config::{ConfigStore, ServerConfigEntry};
use mustel_core::error::CoreError;
use mustel_core::events::{CoreEvent, EventSink, Status};
use mustel_core::signal::CancellationToken;
use mustel_core::update::Release;
use mustel_core::usecases::{db_servers, gui_prefs, query_run};

use crate::actions;
use crate::activity_log;
use crate::desktop;
use crate::events::GuiEvent;
use crate::query;
use crate::reference::{Known, Reference};
use crate::request::{JobResult, Request};
use crate::runtime::Runtime;
use crate::schema_cache::SchemaCache;
use crate::state::about_docs;
use crate::state::fonts_choice::Chosen;
use crate::state::navigation::{ConnectionsTab, SettingsCategory, TopTab, compose_gui_prefs};
use crate::state::toast_state::{Kind as ToastKind, ToastEvent, Toasts};
use crate::ui_gpui::{fonts, theme};
use crate::update;

/// Mensagem transportada do worker `tokio` para a thread principal do GPUI.
#[derive(Debug, Clone)]
pub enum BridgeMessage {
    /// Evento incremental de execução do núcleo.
    Event(GuiEvent),
    /// Resultado final de um job disparado pela interface.
    Result(JobResult),
}

/// Adaptador não bloqueante de [`EventSink`] sobre `async_channel`.
pub struct AsyncChannelSink {
    sender: async_channel::Sender<BridgeMessage>,
}

impl AsyncChannelSink {
    /// Cria um sink ligado ao canal da janela.
    pub fn new(sender: async_channel::Sender<BridgeMessage>) -> Self {
        Self { sender }
    }
}

impl EventSink for AsyncChannelSink {
    fn emit(&self, event: CoreEvent<'_>) {
        // Canal fechado significa que a janela encerrou; o evento é descartado sem pânico.
        let _ = self
            .sender
            .try_send(BridgeMessage::Event(GuiEvent::from_core(event)));
    }
}

/// Uma linha do progresso de execução (um banco concluído).
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressRow {
    /// Nome do servidor.
    pub server: String,
    /// Nome do banco.
    pub database: String,
    /// Quantidade de linhas (zero em caso de erro).
    pub rows: u64,
    /// Duração em segundos.
    pub seconds: f64,
    /// Mensagem de erro (vazia no sucesso).
    pub error: String,
}

/// Job em execução na fila principal da janela.
pub struct RunningJob {
    /// Rótulo exibido na barra superior.
    pub label: String,
    /// Token de cancelamento compartilhado com o worker `tokio`.
    pub token: CancellationToken,
    /// Instante de início (usado para gravar duração no log de atividade).
    pub started: Instant,
}

/// Estado global da janela GPUI, observado reativamente pelas views.
pub struct AppModel {
    runtime: Runtime,
    tx: async_channel::Sender<BridgeMessage>,
    sink: Arc<AsyncChannelSink>,
    /// Aba principal ativa.
    pub active_tab: TopTab,
    /// Sub-aba ativa dentro de **Connections**.
    pub connections_tab: ConnectionsTab,
    /// Categoria ativa dentro de **Settings**.
    pub settings_category: SettingsCategory,
    /// Texto ambiente exibido na barra superior.
    pub status: String,
    /// Erro de configuração encontrado na abertura, se houver.
    pub config_error: Option<String>,
    /// Job atualmente em execução na fila única.
    pub running: Option<RunningJob>,
    /// Servidores carregados do `mustel.jsonc`.
    pub servers: Vec<ServerConfigEntry>,
    /// Preferências da seção `gui` do `mustel.jsonc`.
    pub prefs: GuiPrefs,
    /// Preferências de fonte já resolvidas a partir de `prefs`.
    pub chosen_fonts: Chosen,
    /// Aviso da última aplicação de fontes (ex.: família ausente).
    pub font_warning: Option<String>,
    /// Diretório padrão absoluto para saída de consultas.
    pub default_output_directory: String,
    /// Cache de esquemas carregados para o autocomplete.
    pub schemas: SchemaCache,
    /// Descoberta de bancos e status de senha por servidor.
    pub reference: Reference,
    /// Log local de atividade (30 dias).
    pub activity: activity_log::Log,
    /// Pasta privada para exportação de relatórios.
    pub reports_dir: Option<PathBuf>,
    /// Fila de toasts da janela.
    pub toasts: Toasts,
    /// Estado do updater automático/manual.
    pub update: update::State,
    /// Sidebar da aba Query aberta?
    pub sidebar_open: bool,
    /// Painel de IA da aba Query aberto?
    pub ai_open: bool,
    /// Senha principal aguardando gravação após `JobResult::Saved`.
    pub pending_password: Option<String>,
    /// Senha MCP aguardando gravação após `Saved`/`PasswordSaved`.
    pub pending_mcp_password: Option<String>,
    /// Texto SQL aguardando inserção explícita no editor pela tela Query.
    pub pending_editor_insert: Option<String>,
    /// Linhas de progresso da consulta atual/última.
    pub query_progress: Vec<ProgressRow>,
    /// Último resultado entregue por um job (usado pelas telas para reagir).
    pub last_result: Option<JobResult>,
    /// Contador incremental para distinguir entregas sucessivas de resultados.
    pub result_revision: u64,
    /// Indica que o updater concluiu e a janela deve fechar para aplicar a troca.
    pub should_close_window: bool,
}

impl AppModel {
    /// Carrega configuração, defaults, log de atividade e devolve o par `(modelo, receptor)`.
    pub fn new(runtime: Runtime) -> (Self, async_channel::Receiver<BridgeMessage>) {
        let (tx, rx) = async_channel::unbounded();
        let sink = Arc::new(AsyncChannelSink::new(tx.clone()));

        let mut config_error = None;
        let (servers, output_directory, loaded_prefs) = match ConfigStore::with_default_path() {
            Ok(store) => {
                let defaults = query_run::defaults(&store);
                let servers = db_servers::list(&store);
                let prefs = gui_prefs::load(&store).ok().flatten();
                match (servers, defaults) {
                    (Ok(servers), Ok(defaults)) => (servers, defaults.output_directory, prefs),
                    (Err(error), _) | (_, Err(error)) => {
                        config_error = Some(error.to_string());
                        (Vec::new(), String::new(), prefs)
                    }
                }
            }
            Err(error) => {
                config_error = Some(error.to_string());
                (Vec::new(), String::new(), None)
            }
        };

        let prefs = loaded_prefs.unwrap_or_default();
        let chosen_fonts = Chosen::from_prefs(Some(&prefs));

        let mut activity = activity_log::Log::open();
        if let Some(error) = &config_error {
            activity.record(
                mustel_core::activity::Entry::new(
                    mustel_core::activity::Area::App,
                    "app.config",
                    mustel_core::activity::Status::Error,
                )
                .with_error(error),
            );
        }

        let reports_dir = activity_log::reports_dir_or_fallback();
        if let Some(dir) = &reports_dir {
            let _ = mustel_core::activity::prune_reports(
                dir,
                mustel_core::activity::RETENTION_DAYS,
                mustel_core::datetime::now_ms(),
            );
        }

        let mut toasts = Toasts::default();
        for (kind, message) in startup_toasts(
            std::env::var("MUSTEL_UPDATED_FROM").ok(),
            std::env::var("MUSTEL_UPDATE_FAILED").ok(),
        ) {
            toasts.notify(kind, message);
        }

        let model = Self {
            runtime,
            tx,
            sink,
            active_tab: TopTab::Query,
            connections_tab: ConnectionsTab::Servers,
            settings_category: SettingsCategory::Appearance,
            status: "Ready.".to_string(),
            config_error,
            running: None,
            servers,
            prefs,
            chosen_fonts,
            font_warning: None,
            default_output_directory: query::absolute(&output_directory).display().to_string(),
            schemas: SchemaCache::default(),
            reference: Reference::default(),
            activity,
            reports_dir,
            toasts,
            update: update::State::default(),
            sidebar_open: true,
            ai_open: false,
            pending_password: None,
            pending_mcp_password: None,
            pending_editor_insert: None,
            query_progress: Vec::new(),
            last_result: None,
            result_revision: 0,
            should_close_window: false,
        };

        (model, rx)
    }

    /// Snapshot do cadastro atual de servidores.
    pub fn servers_snapshot(&self) -> Vec<ServerConfigEntry> {
        self.servers.clone()
    }

    /// Busca uma query de seleção salva pelo nome (sem diferenciar maiúsculas).
    pub fn selection_query(&self, name: &str) -> Option<SelectionQuery> {
        self.prefs
            .selections
            .iter()
            .find(|query| query.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Compõe a seção `gui` preservando seletores e queries salvas.
    pub fn composed_prefs(&self, appearance: GuiPrefs) -> GuiPrefs {
        compose_gui_prefs(
            appearance,
            &self.prefs.selections,
            &self.prefs.saved_queries,
        )
    }

    /// Executa um [`Request`] vindo de qualquer tela ou widget.
    pub fn dispatch(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::ApplyGuiPrefs(chosen) => {
                let problems = fonts::apply(&chosen, cx);
                self.chosen_fonts = chosen;
                self.font_warning = problems.first().cloned();
                cx.notify();
            }
            Request::SaveSavedQueries(queries) => {
                self.prefs.saved_queries = queries;
                let prefs = self.prefs.clone();
                match ConfigStore::with_default_path() {
                    Ok(store) => match gui_prefs::save(&store, Some(prefs)) {
                        Ok(()) => {
                            self.toasts.success("Saved queries saved.");
                            self.status = "Ready.".to_string();
                        }
                        Err(error) => self.status = error.to_string(),
                    },
                    Err(error) => self.status = error.to_string(),
                }
                cx.notify();
            }
            Request::SaveSelections => {
                let prefs = self.prefs.clone();
                match ConfigStore::with_default_path() {
                    Ok(store) => match gui_prefs::save(&store, Some(prefs)) {
                        Ok(()) => {
                            self.toasts.success("Selectors saved.");
                            self.status = "Ready.".to_string();
                        }
                        Err(error) => self.status = error.to_string(),
                    },
                    Err(error) => self.status = error.to_string(),
                }
                cx.notify();
            }
            Request::SaveGuiPrefs(appearance) => {
                let composed = self.composed_prefs(appearance);
                let chosen = Chosen::from_prefs(Some(&composed));
                let problems = fonts::apply(&chosen, cx);
                theme::apply(composed.theme, None, cx);
                self.chosen_fonts = chosen;
                self.font_warning = problems.first().cloned();
                self.prefs = composed.clone();

                match ConfigStore::with_default_path() {
                    Ok(store) => match gui_prefs::save(&store, Some(composed)) {
                        Ok(()) => {
                            self.toasts.success("Appearance saved.");
                            self.status = "Ready.".to_string();
                        }
                        Err(error) => self.status = error.to_string(),
                    },
                    Err(error) => self.status = error.to_string(),
                }
                cx.notify();
            }
            Request::TestSelection(query_entry) => {
                let servers = self.servers_snapshot();
                let name = query_entry.name.clone();
                self.status = format!("Testing selection query '{name}'...");
                let tx = self.tx.clone();
                let _ = self.runtime.spawn(move |_token| async move {
                    let outcome = match query::selection(&query_entry, &servers).await {
                        Ok((loaded, selection)) => Ok(query::summarise(&loaded, &selection)),
                        Err(error) => Err(error.to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::SelectionTested {
                        name,
                        outcome,
                    }));
                });
                cx.notify();
            }
            Request::CancelJob => {
                self.cancel();
                cx.notify();
            }
            Request::CheckForUpdates { manual } => {
                self.check_for_updates(manual);
                cx.notify();
            }
            Request::ComposeSupportEmail => {
                if !desktop::has_email_handler() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        about_docs::SUPPORT_EMAIL.to_string(),
                    ));
                    self.toasts.notify(
                        ToastKind::Warning,
                        format!(
                            "No e-mail app is configured. {} was copied.",
                            about_docs::SUPPORT_EMAIL
                        ),
                    );
                    cx.notify();
                    return;
                }
                let subject = format!("Mustel {} support", about_docs::VERSION);
                let body = format!(
                    "Mustel {}\nSystem: {} ({})",
                    about_docs::VERSION,
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
                match desktop::compose_email(about_docs::SUPPORT_EMAIL, &subject, &body, None) {
                    Ok(()) => self.status = "Opening the e-mail app...".to_string(),
                    Err(error) => self.toasts.error(format!(
                        "Could not open the e-mail app: {error}. The address is {}.",
                        about_docs::SUPPORT_EMAIL
                    )),
                }
                cx.notify();
            }
            Request::SaveAiProfiles {
                profiles,
                active,
                key,
            } => {
                self.prefs.ai.profiles = profiles;
                self.prefs.ai.active_profile = active;
                let prefs = self.prefs.clone();
                let tx = self.tx.clone();
                self.spawn("save ai profiles", move |_token| async move {
                    let stored = match &key {
                        Some((profile, secret)) => mustel_core::usecases::ai::set_ai_key(
                            &mustel_core::credentials::SystemKeyring::with_service(
                                mustel_core::usecases::ai::AI_SERVICE_NAME,
                            ),
                            profile,
                            secret,
                        ),
                        None => Ok(()),
                    };
                    let result = match stored {
                        Ok(()) => match ConfigStore::with_default_path() {
                            Ok(store) => match gui_prefs::save(&store, Some(prefs)) {
                                Ok(()) => JobResult::AiProfilesSaved,
                                Err(error) => JobResult::Failed(error.to_string()),
                            },
                            Err(error) => JobResult::Failed(error.to_string()),
                        },
                        Err(error) => JobResult::Failed(error.to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::RemoveAiKey { profile } => {
                let tx = self.tx.clone();
                self.spawn("remove ai key", move |_token| async move {
                    let result = mustel_core::usecases::ai::remove_ai_key(
                        &mustel_core::credentials::SystemKeyring::with_service(
                            mustel_core::usecases::ai::AI_SERVICE_NAME,
                        ),
                        &profile,
                    )
                    .map(|_| JobResult::AiProfilesSaved)
                    .unwrap_or_else(|error| JobResult::Failed(error.to_string()));
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::TestAiProfile { profile } => {
                let tx = self.tx.clone();
                if let Some(running) = &self.running {
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::AiTested {
                        profile,
                        result: Err(format!("Already running: {}.", running.label)),
                    }));
                    cx.notify();
                    return;
                }
                let entry = self
                    .prefs
                    .ai
                    .profiles
                    .iter()
                    .find(|candidate| candidate.id == profile)
                    .cloned();
                self.spawn("test ai profile", move |_token| async move {
                    let result = match entry {
                        Some(entry) => {
                            match mustel_core::usecases::ai::ai_key(
                                &mustel_core::credentials::SystemKeyring::with_service(
                                    mustel_core::usecases::ai::AI_SERVICE_NAME,
                                ),
                                &entry.id,
                            ) {
                                Ok(Some(key)) => {
                                    match mustel_core::ai_transport::ReqwestTransport::new() {
                                        Ok(transport) => {
                                            let messages =
                                                vec![mustel_core::usecases::ai::ChatMessage::user(
                                                    "Reply with SELECT 1;",
                                                )];
                                            mustel_core::usecases::ai::generate(
                                                &transport,
                                                &entry,
                                                &key,
                                                "CREATE TABLE ping (id integer);",
                                                &messages,
                                            )
                                            .await
                                            .map(|sql| format!("OK: {sql}"))
                                            .map_err(|error| error.to_string())
                                        }
                                        Err(error) => Err(error.to_string()),
                                    }
                                }
                                Ok(None) => Err("No key stored for this profile.".to_string()),
                                Err(error) => Err(error.to_string()),
                            }
                        }
                        None => Err("That profile no longer exists.".to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::AiTested {
                        profile,
                        result,
                    }));
                });
                cx.notify();
            }
            Request::OpenSettings => {
                self.active_tab = TopTab::Settings;
                cx.notify();
            }
            Request::InsertEditorText(text) => {
                self.pending_editor_insert = Some(text);
                cx.notify();
            }
            Request::ToggleAiPanel => {
                self.ai_open = !self.ai_open;
                cx.notify();
            }
            Request::LoadDdl {
                server,
                database,
                refresh,
            } => {
                let Some(entry) = self
                    .servers_snapshot()
                    .into_iter()
                    .find(|candidate| candidate.name == server)
                else {
                    self.status = format!("Server '{server}' not found.");
                    cx.notify();
                    return;
                };
                let password = match query::stored_password(&entry.name) {
                    Ok(password) => password,
                    Err(error) => {
                        let _ = self.tx.try_send(BridgeMessage::Result(JobResult::Ddl {
                            result: Err(error.to_string()),
                        }));
                        cx.notify();
                        return;
                    }
                };
                let tx = self.tx.clone();
                self.spawn("load schema", move |token| async move {
                    let result = query::ddl(&entry, &password, &database, refresh, &token)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::Ddl { result }));
                });
                cx.notify();
            }
            Request::GenerateSql {
                profile,
                ddl,
                messages,
            } => {
                let tx = self.tx.clone();
                let profile = self
                    .prefs
                    .ai
                    .profiles
                    .iter()
                    .find(|candidate| candidate.id == profile)
                    .cloned();
                self.spawn("generate sql", move |_token| async move {
                    let result = match profile {
                        Some(profile) => match mustel_core::usecases::ai::ai_key(
                            &mustel_core::credentials::SystemKeyring::with_service(
                                mustel_core::usecases::ai::AI_SERVICE_NAME,
                            ),
                            &profile.id,
                        ) {
                            Ok(Some(key)) => {
                                match mustel_core::ai_transport::ReqwestTransport::new() {
                                    Ok(transport) => mustel_core::usecases::ai::generate(
                                        &transport, &profile, &key, &ddl, &messages,
                                    )
                                    .await
                                    .map_err(|error| error.to_string()),
                                    Err(error) => Err(error.to_string()),
                                }
                            }
                            Ok(None) => Err(format!(
                                "No key stored for '{}': set it in Settings › AI",
                                profile.name
                            )),
                            Err(error) => Err(error.to_string()),
                        },
                        None => Err("That AI profile no longer exists.".to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::SqlGenerated { result }));
                });
                cx.notify();
            }
            Request::ReloadServers => {
                let tx = self.tx.clone();
                self.spawn("reload servers", move |_token| async move {
                    let _ = tx.try_send(BridgeMessage::Result(with_store(actions::load_servers)));
                });
                cx.notify();
            }
            Request::SaveServer { original, server } => {
                let tx = self.tx.clone();
                self.spawn("save server", move |_token| async move {
                    let result = with_store(|store| {
                        actions::save_server(store, original.as_deref(), &server)
                    });
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::RemoveServer(name) => {
                let tx = self.tx.clone();
                self.spawn("remove server", move |_token| async move {
                    let result = with_store(|store| actions::remove_server(store, &name));
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::SetPassword { name, password } => {
                let tx = self.tx.clone();
                self.spawn("set password", move |_token| async move {
                    let result =
                        with_store(|store| actions::save_password(store, &name, &password));
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::SetMcpPassword { name, password } => {
                let tx = self.tx.clone();
                self.spawn("set mcp password", move |_token| async move {
                    let result =
                        with_store(|store| actions::save_mcp_password(store, &name, &password));
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::TestConnection(server) => {
                let name = server.name.clone();
                let tx = self.tx.clone();
                if let Some(running) = &self.running {
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::Tested {
                        server: name,
                        outcome: Err(format!("Already running: {}.", running.label)),
                    }));
                    cx.notify();
                    return;
                }
                let password = match query::stored_password(&name) {
                    Ok(password) => password,
                    Err(error) => {
                        let _ = tx.try_send(BridgeMessage::Result(JobResult::Tested {
                            server: name,
                            outcome: Err(error.to_string()),
                        }));
                        cx.notify();
                        return;
                    }
                };
                self.status = format!("Testing connection to {name}...");
                self.spawn("test connection", move |_token| async move {
                    let outcome = match db_servers::test_connection(&server, &password).await {
                        Ok(report) => Ok(report.databases),
                        Err(error) => Err(error.to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::Tested {
                        server: name,
                        outcome,
                    }));
                });
                cx.notify();
            }
            Request::TestMcpConnection(server) => {
                let name = server.name.clone();
                let tx = self.tx.clone();
                if let Some(running) = &self.running {
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::McpTested {
                        server: name,
                        outcome: Err(format!("Already running: {}.", running.label)),
                    }));
                    cx.notify();
                    return;
                }
                let password = match mustel_core::usecases::connection::stored_mcp_password(&name) {
                    Ok(Some(password)) => password,
                    Ok(None) => {
                        let _ = tx.try_send(BridgeMessage::Result(JobResult::McpTested {
                            server: name.clone(),
                            outcome: Err(format!(
                                "No MCP password stored for '{name}'. Use `mustel settings db-servers set-password {name} --mcp`."
                            )),
                        }));
                        cx.notify();
                        return;
                    }
                    Err(error) => {
                        let _ = tx.try_send(BridgeMessage::Result(JobResult::McpTested {
                            server: name,
                            outcome: Err(error.to_string()),
                        }));
                        cx.notify();
                        return;
                    }
                };
                self.status = format!("Testing MCP read-only role for {name}...");
                self.spawn("test mcp connection", move |_token| async move {
                    let database = if server.fetch_all_databases {
                        Some("postgres")
                    } else {
                        server
                            .databases
                            .first()
                            .map(String::as_str)
                            .or(Some("postgres"))
                    };
                    let outcome = async {
                        let settings = mustel_core::usecases::connection::for_mcp(
                            &server,
                            &password,
                            database,
                            Duration::from_secs(30),
                        )?;
                        let client = mustel_core::postgres::client::connect(&settings).await?;
                        mustel_core::postgres::read_only_check::verify(&client).await
                    }
                    .await
                    .map_err(|error| error.to_string());
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::McpTested {
                        server: name,
                        outcome,
                    }));
                });
                cx.notify();
            }
            Request::DiscoverDatabases { servers } => {
                let registry = self.servers_snapshot();
                let targets: Vec<ServerConfigEntry> = match &servers {
                    Some(names) => registry
                        .into_iter()
                        .filter(|candidate| {
                            names
                                .iter()
                                .any(|name| name.eq_ignore_ascii_case(&candidate.name))
                        })
                        .collect(),
                    None => registry,
                };
                if targets.is_empty() {
                    self.status = match &servers {
                        Some(names) if names.is_empty() => "No server selected.".to_string(),
                        Some(names) => format!(
                            "Server '{}' not found.",
                            names.first().map(String::as_str).unwrap_or_default()
                        ),
                        None => "No server registered.".to_string(),
                    };
                    cx.notify();
                    return;
                }

                for entry in &targets {
                    self.reference.mark_pending(&entry.name);
                }
                self.status = match &servers {
                    Some(names) if names.len() == 1 => {
                        format!("Discovering databases on '{}'...", names[0])
                    }
                    _ => format!("Discovering databases on {} server(s)...", targets.len()),
                };

                for entry in targets {
                    let tx = self.tx.clone();
                    let _ = self.runtime.spawn(move |_token| async move {
                        let (databases, has_password) = match query::stored_password(&entry.name) {
                            Ok(password) => (
                                query::databases(&entry, &password)
                                    .await
                                    .map_err(|error| error.to_string()),
                                true,
                            ),
                            Err(error) => (Err(error.to_string()), false),
                        };
                        let _ = tx.try_send(BridgeMessage::Result(JobResult::Databases {
                            server: entry.name,
                            databases,
                            has_password,
                        }));
                    });
                }
                cx.notify();
            }
            Request::ApplySelection { query: name, scope } => {
                let registry = self.servers_snapshot();
                let Some(saved) = self.selection_query(&name) else {
                    self.status = format!("Selection query '{name}' not found.");
                    cx.notify();
                    return;
                };
                self.status = format!("Applying selection query '{name}'...");
                let tx = self.tx.clone();
                let _ = self.runtime.spawn(move |_token| async move {
                    let result = match query::selection(&saved, &registry).await {
                        Ok((loaded, selection)) => JobResult::Selection {
                            query: saved.name,
                            scope,
                            selection,
                            ignored_rows: loaded.ignored_rows,
                        },
                        Err(error) => JobResult::SelectionFailed {
                            query: saved.name,
                            error: error.to_string(),
                        },
                    };
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
            Request::LoadSchema { server, database } => {
                let Some(entry) = self
                    .servers_snapshot()
                    .into_iter()
                    .find(|candidate| candidate.name == server)
                else {
                    self.status = format!("Server '{server}' not found.");
                    cx.notify();
                    return;
                };
                let password = match query::stored_password(&entry.name) {
                    Ok(password) => password,
                    Err(error) => {
                        self.status = error.to_string();
                        cx.notify();
                        return;
                    }
                };
                let tx = self.tx.clone();
                let target = server.clone();
                let database_for_job = database.clone();
                self.status = format!("Loading schema of '{database}' on '{server}'...");
                self.spawn("load schema", move |_token| async move {
                    let schema = query::schema(&entry, &password, &database_for_job)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = tx.try_send(BridgeMessage::Result(JobResult::Schema {
                        server: target,
                        database: database_for_job,
                        schema,
                    }));
                });
                cx.notify();
            }
            Request::RunQuery {
                targets,
                sql,
                output_directory,
                read_only,
            } => {
                let registry = self.servers_snapshot();
                let mut runs = Vec::with_capacity(targets.len());
                for (name, databases) in &targets {
                    let Some(server) = registry.iter().find(|server| &server.name == name) else {
                        self.status = format!("Server '{name}' not found.");
                        cx.notify();
                        return;
                    };
                    let password = match query::stored_password(&server.name) {
                        Ok(password) => password,
                        Err(error) => {
                            self.status = error.to_string();
                            cx.notify();
                            return;
                        }
                    };
                    match query::server_run_marked(server, &password, databases) {
                        Ok(run) => runs.push(run),
                        Err(error) => {
                            self.status = error.to_string();
                            cx.notify();
                            return;
                        }
                    }
                }

                let request = match query::request_for_runs(runs, &sql, output_directory, read_only)
                {
                    Ok(request) => request,
                    Err(error) => {
                        self.status = error.to_string();
                        cx.notify();
                        return;
                    }
                };

                self.query_progress.clear();
                self.status = "Running query...".to_string();
                let sink = Arc::clone(&self.sink);
                let tx = self.tx.clone();
                self.spawn("query", move |token| async move {
                    let result = match query::run(&request, sink.as_ref(), &token).await {
                        Ok(query_run::QueryRunOutcome::NoAccessibleDatabases) => {
                            JobResult::QueryWithoutDatabases
                        }
                        Ok(query_run::QueryRunOutcome::Executed(outcome)) => JobResult::QueryDone {
                            consolidated: outcome.consolidated,
                            log: outcome.log,
                            servers: request.servers.len(),
                            successes: outcome.successes,
                            failures: outcome.failures,
                            total_rows: outcome.total_rows,
                        },
                        Err(error) => JobResult::Failed(error.to_string()),
                    };
                    let _ = tx.try_send(BridgeMessage::Result(result));
                });
                cx.notify();
            }
        }
    }

    /// Aplica uma mensagem chegada pelo canal reativo e notifica as views.
    pub fn apply_bridge_message(&mut self, message: BridgeMessage, cx: &mut Context<Self>) {
        match message {
            BridgeMessage::Event(event) => self.apply_event(event),
            BridgeMessage::Result(result) => self.apply_result(result, cx),
        }
        cx.notify();
    }

    fn apply_event(&mut self, event: GuiEvent) {
        match event {
            GuiEvent::DatabaseFinished {
                server,
                database,
                status,
                rows,
                duration,
                error,
            } => {
                self.query_progress.push(ProgressRow {
                    server,
                    database,
                    rows: if status == Status::Success { rows } else { 0 },
                    seconds: duration.as_secs_f64(),
                    error,
                });
            }
            GuiEvent::DiscoveringDatabases { server } => {
                self.status = format!("Discovering databases on {server}...");
            }
            GuiEvent::Summary {
                servers,
                successes,
                failures,
                total_rows,
            } => {
                self.status = format!(
                    "Servers: {servers} | Success: {successes} | Failed: {failures} | Total rows: {total_rows}"
                );
            }
            GuiEvent::DiscoveryFailed { server, error } => {
                self.status = format!("Auto-discovery failed for '{server}': {error}");
            }
            GuiEvent::FallingBackToConfiguredDatabases { server } => {
                self.status = format!("Falling back to the configured databases of '{server}'.");
            }
            GuiEvent::NoAccessibleDatabases => {
                self.status = "No accessible databases found.".to_string();
            }
            GuiEvent::FilesWritten { .. }
            | GuiEvent::ServerWithoutDatabases { .. }
            | GuiEvent::NoDatabasesFound
            | GuiEvent::NoDumpFilesFound
            | GuiEvent::SkippingDatabase { .. }
            | GuiEvent::DatabaseStepFailed { .. } => {}
        }
    }

    fn apply_result(&mut self, result: JobResult, cx: &mut Context<Self>) {
        let background = is_background(&result);
        let duration_ms = if background {
            None
        } else {
            self.running
                .as_ref()
                .map(|running| running.started.elapsed().as_millis() as u64)
        };
        if !background {
            self.running = None;
        }

        self.status = match &result {
            JobResult::Servers(servers) => {
                self.servers = servers.clone();
                format!("{} server(s) loaded.", servers.len())
            }
            JobResult::Saved(name) => format!("Server '{name}' saved."),
            JobResult::Removed(name) => format!("Server '{name}' removed."),
            JobResult::PasswordSaved(name) => format!("Password saved for '{name}'."),
            JobResult::McpPasswordSaved(name) => format!("MCP password saved for '{name}'."),
            JobResult::Tested { .. } | JobResult::McpTested { .. } | JobResult::AiTested { .. } => {
                "Ready.".to_string()
            }
            JobResult::QueryDone { total_rows, .. } => {
                format!("Query finished: {total_rows} row(s).")
            }
            JobResult::QueryWithoutDatabases => {
                "No accessible databases found across selected servers.".to_string()
            }
            JobResult::AiProfilesSaved => "AI profiles saved.".to_string(),
            JobResult::Ddl { .. }
            | JobResult::SqlGenerated { .. }
            | JobResult::UpdateChecked { .. }
            | JobResult::UpdateProgress { .. }
            | JobResult::UpdateDownloaded { .. }
            | JobResult::UpdateManual { .. }
            | JobResult::UpdateCancelled => self.status.clone(),
            JobResult::UpdateFailed(error) => format!("Update failed: {error}"),
            JobResult::Schema {
                server,
                database,
                schema,
            } => match schema {
                Ok(schema) => {
                    self.schemas.insert(server, database, schema.clone());
                    format!(
                        "Schema of '{database}' loaded: {} relation(s), {} function(s).",
                        schema.tables.len(),
                        schema.functions.len()
                    )
                }
                Err(error) => format!("Could not load the schema: {error}"),
            },
            JobResult::Databases {
                server,
                databases,
                has_password,
            } => {
                self.reference.finish(
                    server,
                    Known {
                        databases: databases
                            .as_ref()
                            .map(|catalog| query::usable_names(catalog))
                            .map_err(Clone::clone),
                        has_password: *has_password,
                    },
                );
                match databases {
                    Ok(catalog) => format!("'{server}' has {} database(s).", catalog.len()),
                    Err(error) => {
                        format!("Could not list the databases of '{server}': {error}")
                    }
                }
            }
            JobResult::SelectionTested { name, outcome } => match outcome {
                Ok(outcome) => format!("Selection query '{name}': {}", outcome.summary()),
                Err(error) => format!("Selection query '{name}' failed: {error}"),
            },
            JobResult::Selection {
                query: name,
                selection,
                ignored_rows,
                ..
            } => {
                let outcome = query::summarise(
                    &mustel_core::usecases::custom_databases::LoadedSelection {
                        rows: Vec::new(),
                        ignored_rows: *ignored_rows,
                    },
                    selection,
                );
                format!("'{name}' applied: {}", outcome.summary())
            }
            JobResult::SelectionFailed { query: name, error } => {
                format!("Could not apply selection query '{name}': {error}")
            }
            JobResult::Failed(error) => error.clone(),
        };

        if let Some((kind, message)) = toast_for(&result) {
            self.toasts.notify(kind, message);
            if kind == ToastKind::Success {
                self.status = "Ready.".to_string();
            }
        }

        if let Some(entry) = activity_log::entry_for(&result, &self.prefs.ai.profiles, duration_ms)
        {
            self.activity.record(entry);
        }

        match &result {
            JobResult::UpdateChecked { manual, result } => {
                self.handle_update_checked(*manual, result.clone());
            }
            JobResult::UpdateProgress { done, total } => {
                self.handle_update_progress(*done, *total);
            }
            JobResult::UpdateDownloaded { version } => {
                self.handle_update_downloaded(version.clone());
            }
            JobResult::UpdateManual { dir } => {
                self.handle_update_manual(dir.clone());
            }
            JobResult::UpdateCancelled => self.handle_update_cancelled(),
            JobResult::UpdateFailed(error) => self.handle_update_failed(error.clone()),
            _ => {}
        }

        match &result {
            JobResult::PasswordSaved(name) | JobResult::Removed(name) => {
                self.reference.forget(name);
            }
            _ => {}
        }
        if let JobResult::Removed(name) = &result {
            self.schemas.forget_server(name);
        }

        if let Some(next_request) = next_server_chain_request(
            &result,
            &mut self.pending_password,
            &mut self.pending_mcp_password,
        ) {
            self.dispatch(next_request, cx);
        }

        self.result_revision = self.result_revision.wrapping_add(1);
        self.last_result = Some(result);
    }

    /// Trata clique no botão de ação ou no botão fechar de um toast.
    pub fn handle_toast_event(&mut self, event: ToastEvent, cx: &mut Context<Self>) {
        let id = match event {
            ToastEvent::Action(id) | ToastEvent::Closed(id) => id,
        };
        if matches!(event, ToastEvent::Closed(_)) {
            self.toasts.dismiss(id);
        }
        if Some(id) != self.update.toast {
            cx.notify();
            return;
        }

        match event {
            ToastEvent::Action(_) => self.start_update(),
            ToastEvent::Closed(_) => {
                let was_downloading = self.update.downloading;
                if let Some(token) = self.update.cancel.take() {
                    token.cancel();
                }
                self.update.downloading = false;
                self.update.toast = None;

                if !was_downloading
                    && let Some(release) = &self.update.release
                    && let Some(path) = mustel_core::update::state::default_path()
                {
                    let mut state = mustel_core::update::UpdateState::load(&path);
                    state.dismiss(
                        &release.version.to_string(),
                        mustel_core::datetime::now_ms(),
                    );
                    let _ = state.save(&path);
                }
            }
        }
        cx.notify();
    }

    /// Dispara o download/aplicação da release conhecida.
    pub fn start_update(&mut self) {
        if self.update.downloading {
            return;
        }

        let Some(release) = self.update.release.clone() else {
            self.check_for_updates(true);
            return;
        };
        let Ok(current) = std::env::current_exe() else {
            self.toasts
                .error("Update failed: could not find this executable.");
            return;
        };
        let targets = match update::targets(&release, &current) {
            Ok(targets) => targets,
            Err(error) => {
                self.toasts.error(format!("Update failed: {error}"));
                return;
            }
        };
        let fallback = match current.parent() {
            Some(dir) if !update::writable(dir) => {
                match update::fallback_dir(&release.version.to_string()) {
                    Ok(path) => Some(path),
                    Err(error) => {
                        self.toasts.error(format!("Update failed: {error}"));
                        return;
                    }
                }
            }
            _ => None,
        };

        let version = release.version.to_string();
        let message = format!("Downloading Mustel {version}...");
        let id = match self.update.toast {
            Some(id) => {
                self.toasts.replace(id, ToastKind::Info, message, None);
                id
            }
            None => self.toasts.sticky(ToastKind::Info, message, None),
        };
        self.toasts.set_progress(id, 0.0);
        self.update.toast = Some(id);
        self.update.downloading = true;
        self.status = format!("Downloading Mustel {version}...");
        self.log_update(
            "app.update.download",
            mustel_core::activity::Status::Info,
            format!("downloading Mustel {version}"),
            None,
        );

        let tx = self.tx.clone();
        let progress_tx = tx.clone();
        let token = self.spawn_background(move |token| async move {
            let result =
                update::install(
                    &release,
                    &targets,
                    &current,
                    fallback.as_deref(),
                    &token,
                    move |done, total| {
                        let _ = progress_tx.try_send(BridgeMessage::Result(
                            JobResult::UpdateProgress { done, total },
                        ));
                    },
                )
                .await;

            let job = match result {
                Ok(update::Installed::Started) => JobResult::UpdateDownloaded { version },
                Ok(update::Installed::Manual(dir)) => JobResult::UpdateManual { dir },
                Err(CoreError::Cancelled) => JobResult::UpdateCancelled,
                Err(error) => JobResult::UpdateFailed(error.to_string()),
            };
            let _ = tx.try_send(BridgeMessage::Result(job));
        });
        self.update.cancel = Some(token);
    }

    fn spawn<F, Fut>(&mut self, label: &str, job: F)
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(running) = &self.running {
            self.status = format!("Already running: {}.", running.label);
            return;
        }
        let (token, _handle) = self.runtime.spawn(job);
        self.running = Some(RunningJob {
            label: label.to_string(),
            token,
            started: Instant::now(),
        });
    }

    fn spawn_background<F, Fut>(&mut self, job: F) -> CancellationToken
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (token, handle) = self.runtime.spawn(job);
        let tx = self.tx.clone();
        let _ = self.runtime.spawn(move |_token| async move {
            if let Err(error) = handle.await {
                let _ = tx.try_send(BridgeMessage::Result(JobResult::UpdateFailed(format!(
                    "The update task failed: {error}"
                ))));
            }
        });
        token
    }

    fn cancel(&mut self) {
        if let Some(running) = self.running.take() {
            running.token.cancel();
            self.status = "Cancel requested.".to_string();
        }
    }

    fn check_for_updates(&mut self, manual: bool) {
        if self.update.checking || self.update.downloading {
            return;
        }
        let now = mustel_core::datetime::now_ms();
        let today = mustel_core::datetime::day_key(now);
        let path = mustel_core::update::state::default_path();

        if !manual {
            let state = path
                .as_deref()
                .map(mustel_core::update::UpdateState::load)
                .unwrap_or_default();
            if !state.should_check(&today, now) {
                return;
            }
        }

        let url = match update::check_url() {
            Ok(url) => url,
            Err(error) => {
                if manual {
                    self.toasts.error(error);
                }
                return;
            }
        };

        self.update.checking = true;
        if manual {
            self.status = "Checking for updates...".to_string();
        }

        let tx = self.tx.clone();
        self.spawn_background(move |_token| async move {
            let result = match mustel_core::update::ReqwestTransport::new() {
                Ok(transport) => mustel_core::update::check_current(&transport, &url)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Some(path) = path.as_deref() {
                let mut state = mustel_core::update::UpdateState::load(path);
                match &result {
                    Ok(_) => state.record_success(&today, now),
                    Err(_) => state.record_failure(now),
                }
                let _ = state.save(path);
            }
            let _ = tx.try_send(BridgeMessage::Result(JobResult::UpdateChecked {
                manual,
                result,
            }));
        });
    }

    fn handle_update_checked(&mut self, manual: bool, result: Result<Option<Release>, String>) {
        self.update.checking = false;
        if manual {
            self.status = "Ready.".to_string();
        }

        match result {
            Ok(Some(release)) => {
                let version = release.version.to_string();
                let now = mustel_core::datetime::now_ms();
                let dismissed = !manual
                    && mustel_core::update::state::default_path()
                        .map(|path| mustel_core::update::UpdateState::load(&path))
                        .unwrap_or_default()
                        .dismissed_recently(&version, now);

                self.log_update(
                    "app.update.check",
                    mustel_core::activity::Status::Ok,
                    format!("Mustel {version} is available"),
                    None,
                );
                self.update.release = Some(release);
                if dismissed {
                    return;
                }

                let message = format!("Mustel {version} is available.");
                match self.update.toast {
                    Some(id) => {
                        self.toasts
                            .replace(id, ToastKind::Info, message, Some("Update"));
                    }
                    None => {
                        let id = self.toasts.sticky(ToastKind::Info, message, Some("Update"));
                        self.update.toast = Some(id);
                    }
                }
            }
            Ok(None) => {
                self.update.release = None;
                if let Some(id) = self.update.toast.take() {
                    self.toasts.dismiss(id);
                }
                self.log_update(
                    "app.update.check",
                    mustel_core::activity::Status::Info,
                    format!("up to date ({})", about_docs::VERSION),
                    None,
                );
                if manual {
                    self.toasts.success(format!(
                        "You are on the latest version ({}).",
                        about_docs::VERSION
                    ));
                }
            }
            Err(error) => {
                self.log_update(
                    "app.update.check",
                    mustel_core::activity::Status::Error,
                    "check failed",
                    Some(error.clone()),
                );
                if manual {
                    self.toasts
                        .error(format!("Could not check for updates: {error}"));
                }
            }
        }
    }

    fn handle_update_progress(&mut self, done: u64, total: Option<u64>) {
        let Some(id) = self.update.toast else {
            return;
        };
        let fraction = match total.filter(|total| *total > 0) {
            Some(total) => (done as f32 / total as f32).clamp(0.0, 1.0),
            None => 0.0,
        };
        self.toasts.set_progress(id, fraction);
    }

    fn handle_update_downloaded(&mut self, version: String) {
        self.update.downloading = false;
        self.update.cancel = None;
        if let Some(id) = self.update.toast {
            self.toasts.replace(
                id,
                ToastKind::Info,
                format!("Updating to Mustel {version}. The app will restart."),
                None,
            );
            self.toasts.set_progress(id, 1.0);
        }
        self.status = "Restarting...".to_string();
        self.log_update(
            "app.update.apply",
            mustel_core::activity::Status::Ok,
            format!("installing Mustel {version}"),
            None,
        );
        self.should_close_window = true;
    }

    fn handle_update_manual(&mut self, dir: PathBuf) {
        self.update.downloading = false;
        self.update.cancel = None;
        self.update.release = None;
        if let Some(id) = self.update.toast.take() {
            self.toasts.dismiss(id);
        }
        self.status = "Ready.".to_string();
        self.toasts.notify(
            ToastKind::Warning,
            format!(
                "The app folder is read-only. The update was saved to {}; install it manually.",
                dir.display()
            ),
        );
        self.log_update(
            "app.update.apply",
            mustel_core::activity::Status::Info,
            format!("saved to {}", dir.display()),
            None,
        );
    }

    fn handle_update_cancelled(&mut self) {
        self.update.downloading = false;
        self.update.cancel = None;
        self.update.release = None;
        if let Some(id) = self.update.toast.take() {
            self.toasts.dismiss(id);
        }
        self.status = "Update cancelled.".to_string();
        self.log_update(
            "app.update.download",
            mustel_core::activity::Status::Cancelled,
            "cancelled by the user",
            None,
        );
    }

    fn handle_update_failed(&mut self, error: String) {
        self.update.checking = false;
        self.update.downloading = false;
        self.update.cancel = None;
        self.status = format!("Update failed: {error}");
        self.log_update(
            "app.update.apply",
            mustel_core::activity::Status::Error,
            "update failed",
            Some(error.clone()),
        );
        let message = format!("Update failed: {error}");
        match self.update.toast {
            Some(id) => self
                .toasts
                .replace(id, ToastKind::Error, message, Some("Retry")),
            None => self.toasts.error(message),
        }
    }

    fn log_update(
        &mut self,
        op: &str,
        status: mustel_core::activity::Status,
        detail: impl Into<String>,
        error: Option<String>,
    ) {
        let mut entry =
            mustel_core::activity::Entry::new(mustel_core::activity::Area::App, op, status)
                .with_detail(detail);
        if let Some(error) = error {
            entry = entry.with_error(error);
        }
        self.activity.record(entry);
    }
}

/// Indica se um resultado veio de job fora da fila única da janela.
pub fn is_background(result: &JobResult) -> bool {
    matches!(
        result,
        JobResult::Databases { .. }
            | JobResult::UpdateChecked { .. }
            | JobResult::UpdateProgress { .. }
            | JobResult::UpdateDownloaded { .. }
            | JobResult::UpdateManual { .. }
            | JobResult::UpdateCancelled
            | JobResult::UpdateFailed(_)
    )
}

/// Define o toast merecido por um resultado de job (evita duplicar o que a tela já exibe).
pub fn toast_for(result: &JobResult) -> Option<(ToastKind, String)> {
    match result {
        JobResult::AiProfilesSaved => Some((ToastKind::Success, "AI profiles saved.".to_string())),
        JobResult::QueryDone { total_rows, .. } => Some((
            ToastKind::Success,
            format!("Query finished: {total_rows} row(s)."),
        )),
        JobResult::QueryWithoutDatabases => Some((
            ToastKind::Warning,
            "No accessible databases found across selected servers.".to_string(),
        )),
        JobResult::Tested {
            server,
            outcome: Err(error),
        } => Some((ToastKind::Error, format!("{server}: {error}"))),
        JobResult::McpTested {
            server,
            outcome: Ok(role),
        } => Some((
            ToastKind::Success,
            format!("{server}: MCP read-only role '{role}' verified."),
        )),
        JobResult::McpTested {
            server,
            outcome: Err(error),
        } => Some((ToastKind::Error, format!("{server} (MCP): {error}"))),
        JobResult::AiTested {
            profile,
            result: Err(error),
        } => Some((ToastKind::Error, format!("{profile}: {error}"))),
        JobResult::Failed(error) => Some((ToastKind::Error, error.clone())),
        _ => None,
    }
}

/// Constrói os toasts de abertura vindos das variáveis de ambiente do updater.
pub fn startup_toasts(
    updated_from: Option<String>,
    update_failed: Option<String>,
) -> Vec<(ToastKind, String)> {
    let mut toasts = Vec::new();
    if let Some(previous) = updated_from {
        toasts.push((
            ToastKind::Success,
            format!("Updated to {} (from {previous}).", about_docs::VERSION),
        ));
    }
    if let Some(error) = update_failed {
        toasts.push((
            ToastKind::Error,
            format!("The update could not be applied: {error}"),
        ));
    }
    toasts
}

/// Calcula o próximo pedido sequencial após salvar/remover servidor ou gravar senhas no cofre.
pub fn next_server_chain_request(
    result: &JobResult,
    pending_password: &mut Option<String>,
    pending_mcp_password: &mut Option<String>,
) -> Option<Request> {
    match result {
        JobResult::Saved(name) => {
            if let Some(password) = pending_password.take() {
                return Some(Request::SetPassword {
                    name: name.clone(),
                    password,
                });
            }
            if let Some(password) = pending_mcp_password.take() {
                return Some(Request::SetMcpPassword {
                    name: name.clone(),
                    password,
                });
            }
            Some(Request::ReloadServers)
        }
        JobResult::PasswordSaved(name) => {
            if let Some(password) = pending_mcp_password.take() {
                return Some(Request::SetMcpPassword {
                    name: name.clone(),
                    password,
                });
            }
            Some(Request::ReloadServers)
        }
        JobResult::Removed(_) | JobResult::McpPasswordSaved(_) => Some(Request::ReloadServers),
        _ => None,
    }
}

fn with_store(action: impl FnOnce(&ConfigStore) -> JobResult) -> JobResult {
    match ConfigStore::with_default_path() {
        Ok(store) => action(&store),
        Err(error) => JobResult::Failed(CoreError::from(error).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O `AsyncChannelSink` entrega eventos emitidos por uma thread `tokio` sem perda.
    #[test]
    fn async_channel_sink_delivers_events_from_tokio_worker() {
        let (tx, rx) = async_channel::unbounded();
        let sink = Arc::new(AsyncChannelSink::new(tx));
        let runtime = Runtime::new().expect("cria runtime");

        let (_token, handle) = runtime.spawn(move |_token| async move {
            sink.emit(CoreEvent::DiscoveringDatabases { server: "prod" });
            sink.emit(CoreEvent::Summary {
                servers: 1,
                successes: 1,
                failures: 0,
                total_rows: 7,
            });
        });
        runtime.block_on(handle).expect("job termina");

        let first = rx.try_recv().expect("primeiro evento");
        let second = rx.try_recv().expect("segundo evento");
        assert!(matches!(
            first,
            BridgeMessage::Event(GuiEvent::DiscoveringDatabases { server }) if server == "prod"
        ));
        assert!(matches!(
            second,
            BridgeMessage::Event(GuiEvent::Summary { total_rows: 7, .. })
        ));
    }

    /// As regras de toast seguem a mesma paridade do backend principal.
    /// CONTRACT: IF-263
    #[test]
    fn toast_for_matches_parity_rules() {
        assert_eq!(
            toast_for(&JobResult::QueryDone {
                consolidated: None,
                log: PathBuf::from("run.log"),
                servers: 1,
                successes: 1,
                failures: 0,
                total_rows: 42,
            }),
            Some((ToastKind::Success, "Query finished: 42 row(s).".to_string()))
        );
        assert_eq!(
            toast_for(&JobResult::McpTested {
                server: "Local".to_string(),
                outcome: Ok("ro_user".to_string()),
            }),
            Some((
                ToastKind::Success,
                "Local: MCP read-only role 'ro_user' verified.".to_string()
            ))
        );
        assert!(toast_for(&JobResult::Saved("dev".to_string())).is_none());
        assert!(toast_for(&JobResult::Removed("dev".to_string())).is_none());
        assert!(toast_for(&JobResult::PasswordSaved("dev".to_string())).is_none());
    }

    /// Os recados de abertura formatam sucesso e erro do helper de update.
    /// CONTRACT: IF-270
    #[test]
    fn startup_toasts_formats_updater_results() {
        let updated = startup_toasts(Some("1.0.0".to_string()), None);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].0, ToastKind::Success);
        assert!(updated[0].1.contains("from 1.0.0"));

        let failed = startup_toasts(None, Some("boom".to_string()));
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, ToastKind::Error);
        assert!(failed[0].1.contains("boom"));
        assert!(startup_toasts(None, None).is_empty());
    }

    /// Salvar servidor encadeia senha principal -> senha MCP -> recarregar cadastro.
    #[test]
    fn server_save_chains_password_then_mcp_password_then_reload() {
        let mut pw = Some("main-pw".to_string());
        let mut mcp_pw = Some("mcp-pw".to_string());

        assert_eq!(
            next_server_chain_request(&JobResult::Saved("Local".to_string()), &mut pw, &mut mcp_pw),
            Some(Request::SetPassword {
                name: "Local".to_string(),
                password: "main-pw".to_string(),
            })
        );
        assert_eq!(
            next_server_chain_request(
                &JobResult::PasswordSaved("Local".to_string()),
                &mut pw,
                &mut mcp_pw
            ),
            Some(Request::SetMcpPassword {
                name: "Local".to_string(),
                password: "mcp-pw".to_string(),
            })
        );
        assert_eq!(
            next_server_chain_request(
                &JobResult::McpPasswordSaved("Local".to_string()),
                &mut pw,
                &mut mcp_pw
            ),
            Some(Request::ReloadServers)
        );
        assert!(pw.is_none());
        assert!(mcp_pw.is_none());
    }
}

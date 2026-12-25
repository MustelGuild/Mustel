//! Tela principal **Query** do backend GPUI: sidebar de seleção, editor SQL com autocomplete,
//! painel de IA, execução com confirmação destrutiva/read-only, progresso e tabela CSV virtualizada.

use std::path::Path;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::spinner::Spinner;
use gpui_component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use mustel_core::config::ServerConfigEntry;
use mustel_core::config::model::SavedQuery;
use mustel_core::query::csv_writer::parse_records;

use crate::desktop;
use crate::request::{JobResult, Request};
use crate::ui_gpui::ai_panel::AiPanelView;
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::screens::query_sidebar::QuerySidebarView;
use crate::ui_gpui::sql_editor::SqlEditorView;
use crate::ui_gpui::theme;
use crate::ui_gpui::widgets::confirm_dialog::{
    ConfirmationKind, ConfirmationSpec, open_confirmation_dialog,
};
use crate::ui_gpui::widgets::picker::open_folder_picker;
use crate::ui_gpui::widgets::search_combo::{
    ComboAction, ComboItem, SearchComboModel, SearchComboView,
};

/// Teto de linhas carregadas na tabela de resultados (o arquivo CSV em disco permanece completo).
pub const MAX_DISPLAY_ROWS: usize = 20_000;

/// Estado atual da execução na tela Query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryPhase {
    /// Nenhuma execução em andamento.
    Idle,
    /// Consulta rodando no runtime em background.
    Running,
    /// Execução concluída (com sucesso ou erro).
    Done,
}

/// Estado puro das queries salvas carregadas na aba Query.
#[derive(Debug, Default, Clone)]
pub struct SavedQueriesState {
    /// Lista atual vinda da configuração.
    pub queries: Vec<SavedQuery>,
    /// Nome da query salva carregada no editor (`None` = editor livre).
    pub source: Option<String>,
    /// Texto no momento em que a query foi carregada/salva (detecta edição pendente).
    pub loaded_sql: String,
    /// Aviso contextual opcional.
    pub notice: Option<String>,
}

impl SavedQueriesState {
    /// Solta o vínculo com a query salva sem alterar o texto do editor.
    pub fn clear_source(&mut self) {
        self.source = None;
        self.loaded_sql.clear();
    }

    /// Carrega uma query salva no editor e guarda o SQL base.
    pub fn load(&mut self, name: &str, sql: &str) -> String {
        self.source = Some(name.to_string());
        self.loaded_sql = sql.to_string();
        self.notice = None;
        sql.to_string()
    }

    /// Indica se o texto atual diverge do que foi carregado da query vinculada.
    pub fn is_dirty(&self, sql: &str) -> bool {
        self.source.is_some() && sql != self.loaded_sql
    }

    /// Atualiza o vínculo após gravação bem-sucedida.
    pub fn mark_saved(&mut self, name: &str, sql: &str) {
        self.source = Some(name.to_string());
        self.loaded_sql = sql.to_string();
        self.notice = None;
    }

    /// Sincroniza a lista vinda de `mustel.jsonc`; solta o vínculo se a query sumiu.
    pub fn sync(&mut self, queries: Vec<SavedQuery>) {
        self.queries = queries;
        if let Some(source) = self.source.clone()
            && !self
                .queries
                .iter()
                .any(|query| query.name.eq_ignore_ascii_case(&source))
        {
            self.clear_source();
        }
    }

    /// Cria ou substitui uma query salva pelo nome e devolve o pedido de persistência.
    pub fn upsert(&mut self, name: &str, sql: &str) -> Result<Request, String> {
        let mut list = self.queries.clone();
        mustel_core::usecases::gui_prefs::upsert_saved_query(&mut list, name, sql)
            .map_err(|_| "The query name cannot be empty.".to_string())?;
        self.queries = list.clone();
        self.mark_saved(name.trim(), sql);
        Ok(Request::SaveSavedQueries(list))
    }

    /// Remove uma query salva pelo nome e devolve o pedido de persistência.
    pub fn remove(&mut self, name: &str) -> Request {
        let mut list = self.queries.clone();
        mustel_core::usecases::gui_prefs::remove_saved_query(&mut list, name);
        if self
            .source
            .as_deref()
            .is_some_and(|source| source.eq_ignore_ascii_case(name))
        {
            self.clear_source();
        }
        self.queries = list.clone();
        Request::SaveSavedQueries(list)
    }
}

/// Dados carregados do arquivo CSV consolidado.
#[derive(Debug, Default, Clone)]
pub struct ResultsData {
    /// Cabeçalho (primeira linha do CSV).
    pub header: Vec<String>,
    /// Linhas exibidas (limitadas a [`MAX_DISPLAY_ROWS`]).
    pub rows: Vec<Vec<String>>,
    /// Total real de linhas no arquivo lido.
    pub total_rows: usize,
}

impl ResultsData {
    /// Lê o CSV consolidado com [`parse_records`], truncando a memória em [`MAX_DISPLAY_ROWS`].
    pub fn load_csv(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        let mut records = parse_records(&text).into_iter();
        self.header = records.next().unwrap_or_default();
        let mut rows: Vec<Vec<String>> = records.collect();
        self.total_rows = rows.len();
        rows.truncate(MAX_DISPLAY_ROWS);
        self.rows = rows;
        Ok(())
    }

    /// Limpa os resultados anteriores.
    pub fn clear(&mut self) {
        self.header.clear();
        self.rows.clear();
        self.total_rows = 0;
    }
}

/// Estado puro da aba Query (independente de janela e testável sem GUI).
#[derive(Debug)]
pub struct QueryModel {
    /// SQL atual do editor.
    pub sql: String,
    /// Diretório base de saída dos CSVs.
    pub output_directory: String,
    /// Servidor escolhido para carregar o esquema de autocomplete.
    pub reference_server: String,
    /// Banco escolhido para carregar o esquema de autocomplete.
    pub reference_database: String,
    /// Último par `(servidor, banco)` carregado com sucesso.
    pub reference_loaded: Option<(String, String)>,
    /// Fase atual de execução.
    pub phase: QueryPhase,
    /// Arquivos gerados na última execução (`("Consolidated" | "Log", caminho)`).
    pub files: Vec<(String, String)>,
    /// Resumo textual da última execução.
    pub summary: Option<String>,
    /// Erro exibido abaixo da barra de execução.
    pub error: Option<String>,
    /// Controle de queries salvas.
    pub saved: SavedQueriesState,
    /// Dados carregados na tabela de resultados.
    pub results: ResultsData,
}

impl Default for QueryModel {
    fn default() -> Self {
        Self {
            sql: "SELECT 1 AS value".to_string(),
            output_directory: String::new(),
            reference_server: String::new(),
            reference_database: String::new(),
            reference_loaded: None,
            phase: QueryPhase::Idle,
            files: Vec::new(),
            summary: None,
            error: None,
            saved: SavedQueriesState::default(),
            results: ResultsData::default(),
        }
    }
}

impl QueryModel {
    /// Inicializa o modelo usando o diretório padrão vindo do cadastro.
    pub fn with_output_directory(output_directory: String) -> Self {
        Self {
            output_directory,
            ..Self::default()
        }
    }

    /// Sincroniza a lista de servidores; limpa referência removida e cai no primeiro disponível.
    /// CONTRACT: IF-216
    /// CONTRACT: IF-217
    pub fn sync_servers(&mut self, servers: &[ServerConfigEntry]) {
        let still_exists = servers
            .iter()
            .any(|server| server.name == self.reference_server);
        if !still_exists {
            self.reference_server.clear();
            self.reference_database.clear();
            self.reference_loaded = None;
        }
        if self.reference_server.is_empty()
            && let Some(first) = servers.first()
        {
            self.reference_server.clone_from(&first.name);
        }
    }

    /// Troca o servidor de referência, invalidando o banco anterior quando o servidor muda.
    pub fn choose_reference_server(&mut self, chosen: String) {
        if chosen != self.reference_server {
            self.reference_server = chosen;
            self.reference_database.clear();
        }
    }

    /// Marca início de uma nova execução limpando resultados anteriores.
    pub fn mark_started(&mut self) {
        self.phase = QueryPhase::Running;
        self.results.clear();
        self.files.clear();
        self.summary = None;
        self.error = None;
    }

    /// Decide se a consulta roda direto ou exige alerta destrutivo/read-only.
    /// CONTRACT: IF-271
    pub fn prepare_run(
        &self,
        targets: Vec<(String, Vec<String>)>,
        read_only: bool,
    ) -> Result<Request, Box<ConfirmationSpec>> {
        let server_count = targets.len();
        let db_count: usize = targets.iter().map(|(_, dbs)| dbs.len()).sum();
        let request = Request::RunQuery {
            targets,
            sql: self.sql.clone(),
            output_directory: self.output_directory.clone(),
            read_only,
        };
        match ConfirmationSpec::for_query(
            &self.sql,
            server_count,
            db_count,
            read_only,
            request.clone(),
        ) {
            Some(spec) => Err(Box::new(spec)),
            None => Ok(request),
        }
    }

    /// Aplica resultados vindos do worker e devolve `true` quando a tabela CSV foi recarregada.
    pub fn apply_result(&mut self, result: &JobResult) -> bool {
        match result {
            JobResult::Schema {
                server,
                database,
                schema: Ok(_),
            } => {
                self.reference_loaded = Some((server.clone(), database.clone()));
                false
            }
            JobResult::QueryDone {
                consolidated,
                log,
                servers,
                successes,
                failures,
                total_rows,
            } => {
                self.phase = QueryPhase::Done;
                self.summary = Some(format!(
                    "Servers: {servers} | Success: {successes} | Failed: {failures} | Total rows: {total_rows}"
                ));
                self.files.clear();
                let mut loaded = false;
                if let Some(path) = consolidated {
                    self.files
                        .push(("Consolidated".to_string(), path.display().to_string()));
                    match self.results.load_csv(path) {
                        Ok(()) => loaded = true,
                        Err(error) => self.error = Some(error),
                    }
                }
                self.files
                    .push(("Log".to_string(), log.display().to_string()));
                loaded
            }
            JobResult::QueryWithoutDatabases => {
                self.phase = QueryPhase::Done;
                self.summary = None;
                self.error =
                    Some("No accessible databases found across selected servers.".to_string());
                false
            }
            JobResult::Failed(error) => {
                self.phase = QueryPhase::Done;
                self.error = Some(error.clone());
                false
            }
            _ => false,
        }
    }
}

/// Delegate da tabela virtualizada `DataTable` para exibir as linhas do CSV consolidado.
pub struct ResultsTableDelegate {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl ResultsTableDelegate {
    /// Cria um delegate vazio.
    pub fn new() -> Self {
        Self {
            header: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Substitui cabeçalho e linhas carregadas do CSV.
    pub fn set_data(&mut self, header: Vec<String>, rows: Vec<Vec<String>>) {
        self.header = header;
        self.rows = rows;
    }
}

impl Default for ResultsTableDelegate {
    fn default() -> Self {
        Self::new()
    }
}

impl TableDelegate for ResultsTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.header.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        let name = self
            .header
            .get(col_ix)
            .cloned()
            .unwrap_or_else(|| format!("col_{col_ix}"));
        Column::new(format!("col-{col_ix}"), name)
            .width(px(150.))
            .min_width(px(72.))
            .resizable(true)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let value = self
            .rows
            .get(row_ix)
            .and_then(|row| row.get(col_ix))
            .cloned()
            .unwrap_or_default();
        let mono_font = cx.theme().mono_font_family.clone();
        div()
            .w_full()
            .font_family(mono_font)
            .text_xs()
            .truncate()
            .child(value)
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _cx: &App) -> Option<SharedString> {
        self.rows
            .get(row_ix)
            .and_then(|row| row.get(col_ix))
            .map(|value| SharedString::from(value.clone()))
    }
}

/// Callback executado ao confirmar um nome no modal **Save as...**.
type SaveQueryCallback = Rc<dyn Fn(String, &mut Window, &mut App) -> Result<(), String> + 'static>;

/// Modal simples de nomeação para **Save as...** com validação inline.
struct SaveQueryDialogView {
    name_input: Entity<InputState>,
    error: Option<String>,
    on_save: SaveQueryCallback,
}

impl SaveQueryDialogView {
    fn new(
        on_save: impl Fn(String, &mut Window, &mut App) -> Result<(), String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Monthly revenue"));
        name_input.focus_handle(cx).focus(window, cx);
        Self {
            name_input,
            error: None,
            on_save: Rc::new(on_save),
        }
    }
}

impl Render for SaveQueryDialogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = theme::danger_color(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().child("Name:"))
            .child(Input::new(&self.name_input).small())
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("save-query-cancel")
                            .outline()
                            .compact()
                            .label("Cancel")
                            .on_click(|_event, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("save-query-confirm")
                            .primary()
                            .compact()
                            .label("Save")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                let name = this.name_input.read(cx).value().to_string();
                                let on_save = Rc::clone(&this.on_save);
                                match on_save(name, window, cx) {
                                    Ok(()) => window.close_dialog(cx),
                                    Err(error) => {
                                        this.error = Some(error);
                                        cx.notify();
                                    }
                                }
                            })),
                    ),
            )
    }
}

/// View principal da aba **Query** (mantida viva na troca de abas para preservar estado).
pub struct QueryView {
    model: Entity<AppModel>,
    /// Estado puro da execução, referência, queries salvas e resultados.
    pub state: QueryModel,
    sidebar: Entity<QuerySidebarView>,
    editor: Entity<SqlEditorView>,
    ai_panel: Entity<AiPanelView>,
    ref_server_combo: Entity<SearchComboView>,
    ref_db_combo: Entity<SearchComboView>,
    saved_combo: Entity<SearchComboView>,
    output_input: Entity<InputState>,
    results_table: Entity<TableState<ResultsTableDelegate>>,
    last_result_revision: u64,
    _subscriptions: Vec<Subscription>,
}

impl QueryView {
    /// Cria a tela Query e liga os observadores reativos ao [`AppModel`].
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (output_dir, last_result_revision) = {
            let m = model.read(cx);
            (m.default_output_directory.clone(), m.result_revision)
        };
        let state = QueryModel::with_output_directory(output_dir.clone());
        let initial_sql = state.sql.clone();

        let sidebar = cx.new(|cx| QuerySidebarView::new(model.clone(), window, cx));
        let ai_panel = cx.new(|cx| AiPanelView::new(model.clone(), window, cx));

        let weak_for_editor = cx.weak_entity();
        let editor = cx.new(|cx| {
            SqlEditorView::new(
                initial_sql,
                move |next_sql, _window, cx| {
                    let _ = weak_for_editor.update(cx, |this, cx| {
                        this.state.sql = next_sql;
                        let has_text = !this.state.sql.trim().is_empty();
                        this.ai_panel.update(cx, |panel, _cx| {
                            panel.set_editor_has_text(has_text);
                        });
                        cx.notify();
                    });
                },
                window,
                cx,
            )
        });

        let weak_for_ref_server = cx.weak_entity();
        let ref_server_combo = cx.new(|cx| {
            SearchComboView::new(
                "query-ref-server",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = weak_for_ref_server.update(cx, |this, cx| {
                            if let Some(server) = this.model.read(cx).servers.get(index) {
                                this.state.choose_reference_server(server.name.clone());
                                this.sync_reference_schema(cx);
                                this.sync_combos(cx);
                                this.maybe_discover_reference(cx);
                                cx.notify();
                            }
                        });
                    }
                },
                window,
                cx,
            )
        });

        let weak_for_ref_db = cx.weak_entity();
        let ref_db_combo = cx.new(|cx| {
            SearchComboView::new(
                "query-ref-db",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = weak_for_ref_db.update(cx, |this, cx| {
                            let dbs = this.reference_databases(cx);
                            if let Some(db) = dbs.get(index) {
                                this.state.reference_database.clone_from(db);
                                this.sync_reference_schema(cx);
                                this.sync_combos(cx);
                                cx.notify();
                            }
                        });
                    }
                },
                window,
                cx,
            )
        });

        let weak_for_saved = cx.weak_entity();
        let saved_combo = cx.new(|cx| {
            SearchComboView::new(
                "query-saved-picker",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, window, cx| {
                    let _ = weak_for_saved.update(cx, |this, cx| match action {
                        ComboAction::Selected(0) => {
                            this.state.saved.clear_source();
                            this.sync_combos(cx);
                            cx.notify();
                        }
                        ComboAction::Selected(index) => {
                            if let Some(query) = this.state.saved.queries.get(index - 1) {
                                let (name, sql) = (query.name.clone(), query.sql.clone());
                                let loaded = this.state.saved.load(&name, &sql);
                                this.state.sql.clone_from(&loaded);
                                this.editor.update(cx, |editor, cx| {
                                    editor.set_sql(loaded, window, cx);
                                });
                                this.sync_combos(cx);
                                cx.notify();
                            }
                        }
                        ComboAction::RowAction(index) => {
                            if index > 0
                                && let Some(query) = this.state.saved.queries.get(index - 1)
                            {
                                let name = query.name.clone();
                                this.open_delete_saved_dialog(name, window, cx);
                            }
                        }
                    });
                },
                window,
                cx,
            )
        });

        let output_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Output directory");
            input.set_value(output_dir, window, cx);
            input
        });
        let output_sub = cx.subscribe(&output_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.state.output_directory = input.read(cx).value().to_string();
            }
        });

        let results_table = cx
            .new(|cx| TableState::new(ResultsTableDelegate::new(), window, cx).col_resizable(true));

        let model_observer = cx.observe_in(&model, window, |this, _model, window, cx| {
            this.sync_from_model(window, cx);
            cx.notify();
        });
        let sidebar_observer = cx.observe(&sidebar, |_this, _sidebar, cx| {
            cx.notify();
        });

        let mut view = Self {
            model,
            state,
            sidebar,
            editor,
            ai_panel,
            ref_server_combo,
            ref_db_combo,
            saved_combo,
            output_input,
            results_table,
            last_result_revision,
            _subscriptions: vec![output_sub, model_observer, sidebar_observer],
        };
        view.sync_from_model(window, cx);
        view
    }

    fn reference_databases(&self, cx: &Context<Self>) -> Vec<String> {
        let m = self.model.read(cx);
        let configured: &[String] = m
            .servers
            .iter()
            .find(|server| server.name == self.state.reference_server)
            .map(|server| server.databases.as_slice())
            .unwrap_or(&[]);
        m.reference
            .choices(&self.state.reference_server, configured)
    }

    fn sync_reference_schema(&mut self, cx: &mut Context<Self>) {
        let schema = self
            .model
            .read(cx)
            .schemas
            .get(&self.state.reference_server, &self.state.reference_database)
            .cloned()
            .map(std::sync::Arc::new);
        self.editor.read(cx).set_schema(schema);
    }

    fn maybe_discover_reference(&mut self, cx: &mut Context<Self>) {
        let server = self.state.reference_server.clone();
        if server.is_empty() {
            return;
        }
        let should_discover = self.model.read(cx).reference.unknown(&server);
        if should_discover {
            self.model.update(cx, |model, cx| {
                model.dispatch(
                    Request::DiscoverDatabases {
                        servers: Some(vec![server]),
                    },
                    cx,
                );
            });
        }
    }

    fn sync_from_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (servers, saved_queries, pending_insert, rev, last) =
            self.model.update(cx, |m, _cx| {
                let pending = m.pending_editor_insert.take();
                (
                    m.servers.clone(),
                    m.prefs.saved_queries.clone(),
                    pending,
                    m.result_revision,
                    m.last_result.clone(),
                )
            });

        self.state.sync_servers(&servers);
        self.state.saved.sync(saved_queries);
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.sync_from_model(cx);
        });

        if let Some(inserted_sql) = pending_insert {
            self.state.sql.clone_from(&inserted_sql);
            self.state.saved.clear_source();
            self.editor.update(cx, |editor, cx| {
                editor.set_sql(inserted_sql, window, cx);
            });
        }

        if rev != self.last_result_revision {
            self.last_result_revision = rev;
            if let Some(result) = last {
                let loaded_csv = self.state.apply_result(&result);
                if loaded_csv {
                    let header = self.state.results.header.clone();
                    let rows = self.state.results.rows.clone();
                    self.results_table.update(cx, |table, cx| {
                        table.delegate_mut().set_data(header, rows);
                        table.refresh(cx);
                    });
                }
                let lost_warning = self
                    .sidebar
                    .update(cx, |sidebar, cx| sidebar.apply_job_result(&result, cx));
                if let Some(warning) = lost_warning {
                    self.state.error = Some(warning);
                }
            }
        }

        // Descoberta automática única ao abrir a aba ou quando o cadastro mudar.
        let need_auto_discover =
            !servers.is_empty() && !self.sidebar.read(cx).state.auto_discovered;
        if need_auto_discover {
            self.sidebar.update(cx, |sidebar, _cx| {
                sidebar.state.auto_discovered = true;
            });
            self.model.update(cx, |model, cx| {
                model.dispatch(Request::DiscoverDatabases { servers: None }, cx);
            });
        }

        self.ai_panel.update(cx, |panel, cx| {
            panel.set_editor_has_text(!self.state.sql.trim().is_empty());
            panel.sync_from_model(window, cx);
        });

        self.sync_reference_schema(cx);
        self.sync_combos(cx);
    }

    fn sync_combos(&mut self, cx: &mut Context<Self>) {
        let (servers, running, empty_hint) = {
            let m = self.model.read(cx);
            let hint = if m.reference.is_pending(&self.state.reference_server) {
                "discovering databases..."
            } else if m.reference.error(&self.state.reference_server).is_some() {
                "could not list; none configured"
            } else {
                "no database configured"
            };
            (m.servers.clone(), m.running.is_some(), hint.to_string())
        };

        let server_items: Vec<ComboItem> = servers
            .iter()
            .map(|server| {
                ComboItem::new(
                    server.name.clone(),
                    server.name == self.state.reference_server,
                )
            })
            .collect();
        self.ref_server_combo.update(cx, |combo, cx| {
            combo.sync(self.state.reference_server.clone(), server_items);
            combo.set_enabled(!servers.is_empty());
            cx.notify();
        });

        let databases = self.reference_databases(cx);
        if !databases.contains(&self.state.reference_database) {
            self.state.reference_database = databases.first().cloned().unwrap_or_default();
        }
        let db_items: Vec<ComboItem> = databases
            .iter()
            .map(|db| ComboItem::new(db.clone(), *db == self.state.reference_database))
            .collect();
        self.ref_db_combo.update(cx, |combo, cx| {
            combo.sync(self.state.reference_database.clone(), db_items);
            combo.set_empty_hint(Some(empty_hint));
            cx.notify();
        });

        let selected_saved = self.state.saved.source.clone().unwrap_or_default();
        let mut saved_items = Vec::with_capacity(self.state.saved.queries.len() + 1);
        saved_items.push(ComboItem::new("(none)", selected_saved.is_empty()));
        for query in &self.state.saved.queries {
            saved_items.push(
                ComboItem::new(query.name.clone(), query.name == selected_saved)
                    .with_action(AppIcon::Delete),
            );
        }
        let saved_label = if selected_saved.is_empty() {
            "(none)".to_string()
        } else {
            selected_saved
        };
        self.saved_combo.update(cx, |combo, cx| {
            combo.sync(saved_label, saved_items);
            combo.set_enabled(!running);
            cx.notify();
        });
    }

    fn open_delete_saved_dialog(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view_weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _window, _cx| {
            let name_for_ok = name.clone();
            let weak = view_weak.clone();
            dialog
                .icon(icon(AppIcon::Delete))
                .title("Delete saved query")
                .description(format!("Delete '{name}'? This cannot be undone."))
                .show_cancel(true)
                .cancel_text("Cancel")
                .ok_text("Delete")
                .on_ok(move |_event, _window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        let req = this.state.saved.remove(&name_for_ok);
                        this.model.update(cx, |model, cx| {
                            model.dispatch(req, cx);
                        });
                        this.sync_combos(cx);
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn open_replace_saved_dialog(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view_weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _window, _cx| {
            let name_for_ok = name.clone();
            let weak = view_weak.clone();
            dialog
                .icon(icon(AppIcon::Warning))
                .title("Replace saved query")
                .description(format!(
                    "Replace '{name}' with the text currently in the editor?"
                ))
                .show_cancel(true)
                .cancel_text("Cancel")
                .ok_text("Replace")
                .on_ok(move |_event, _window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        let sql = this.state.sql.clone();
                        if let Ok(req) = this.state.saved.upsert(&name_for_ok, &sql) {
                            this.model.update(cx, |model, cx| {
                                model.dispatch(req, cx);
                            });
                            this.sync_combos(cx);
                        }
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn open_save_as_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view_weak = cx.weak_entity();
        let dialog_view = cx.new(|cx| {
            SaveQueryDialogView::new(
                move |name, _window, cx| {
                    view_weak
                        .update(cx, |this, cx| {
                            let sql = this.state.sql.clone();
                            let req = this.state.saved.upsert(&name, &sql)?;
                            this.model.update(cx, |model, cx| {
                                model.dispatch(req, cx);
                            });
                            this.sync_combos(cx);
                            cx.notify();
                            Ok(())
                        })
                        .unwrap_or_else(|_| Err("Window is no longer active.".to_string()))
                },
                window,
                cx,
            )
        });
        window.open_dialog(cx, move |dialog, _window, _cx| {
            dialog
                .title("Save query")
                .w(px(400.))
                .child(dialog_view.clone())
        });
    }

    fn trigger_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (servers, read_only) = {
            let m = self.model.read(cx);
            (m.servers.clone(), m.prefs.read_only_queries)
        };
        let targets = self.sidebar.read(cx).state.targets(&servers);
        if targets.is_empty() {
            return;
        }
        match self.state.prepare_run(targets, read_only) {
            Ok(request) => {
                self.state.mark_started();
                self.model.update(cx, |model, cx| {
                    model.dispatch(request, cx);
                });
                cx.notify();
            }
            Err(spec) => {
                let spec = *spec;
                let kind = spec.kind;
                let view_weak = cx.weak_entity();
                open_confirmation_dialog(
                    spec,
                    move |request, _window, cx| {
                        let _ = view_weak.update(cx, |this, cx| {
                            this.state.mark_started();
                            this.model.update(cx, |model, cx| {
                                model.dispatch(request, cx);
                            });
                            cx.notify();
                        });
                    },
                    window,
                    cx,
                );
                if kind == ConfirmationKind::ReadOnly {
                    self.state.error = Some("Read-only mode: the query was not run.".to_string());
                    cx.notify();
                }
            }
        }
    }

    fn render_workspace_handles(
        &self,
        sidebar_open: bool,
        ai_open: bool,
        marked_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().when(!sidebar_open, |this| {
                this.child(
                    Button::new("query-open-sidebar")
                        .outline()
                        .compact()
                        .icon(icon(AppIcon::ChevronRight))
                        .label(format!("{marked_count} selected"))
                        .tooltip("Show database sidebar (Ctrl+B)")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.model.update(cx, |model, cx| {
                                model.sidebar_open = true;
                                cx.notify();
                            });
                        })),
                )
            }))
            .child(div().when(!ai_open, |this| {
                this.child(
                    Button::new("query-open-ai")
                        .outline()
                        .compact()
                        .icon(icon(AppIcon::Sparkles))
                        .label("AI Generate SQL")
                        .tooltip("Show AI panel (Ctrl+I)")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.model.update(cx, |model, cx| {
                                model.dispatch(Request::ToggleAiPanel, cx);
                            });
                        })),
                )
            }))
    }
}

impl Render for QueryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (sidebar_open, ai_open, read_only, running, progress_rows, can_load_schema) = {
            let m = self.model.read(cx);
            (
                m.sidebar_open,
                m.ai_open,
                m.prefs.read_only_queries,
                m.running.is_some(),
                m.query_progress.clone(),
                m.reference
                    .can_load(&self.state.reference_server, &self.state.reference_database),
            )
        };
        let servers = self.model.read(cx).servers.clone();
        let target_count = self.sidebar.read(cx).state.targets(&servers).len();
        let marked_count = self.sidebar.read(cx).state.marked_count();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let card_bg = cx.theme().muted;
        let danger = theme::danger_color(cx);
        let success = theme::success_color(cx.theme().is_dark());
        let mono_font = cx.theme().mono_font_family.clone();

        let ref_status = match &self.state.reference_loaded {
            Some((server, database))
                if server == &self.state.reference_server
                    && database == &self.state.reference_database =>
            {
                format!("loaded ({database})")
            }
            Some(_) => "another database loaded".to_string(),
            None => "not loaded".to_string(),
        };

        let base = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let resolved_output = desktop::resolve_directory(&self.state.output_directory, &base);
        let can_open_output = desktop::can_open(&resolved_output);
        let has_results = !self.state.results.rows.is_empty();
        let editor_height = if has_results { px(220.) } else { px(280.) };
        let sql_non_empty = !self.state.sql.trim().is_empty();
        let summary = self.state.summary.clone();
        let error_text = self.state.error.clone();
        let files = self.state.files.clone();
        let total_rows = self.state.results.total_rows;
        let displayed_rows = self.state.results.rows.len();

        let mut center = div()
            .id("query-center-scroll")
            .flex_1()
            .min_w_0()
            .h_full()
            .p_3()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2p5();

        if !sidebar_open || !ai_open {
            center = center.child(self.render_workspace_handles(
                sidebar_open,
                ai_open,
                marked_count,
                cx,
            ));
        }

        center = center
            // Linha 1: esquema de referência para autocomplete.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Load autocomplete:"),
                    )
                    .child(div().w(px(170.)).child(self.ref_server_combo.clone()))
                    .child(div().w(px(170.)).child(self.ref_db_combo.clone()))
                    .child(
                        Button::new("query-load-schema")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::Refresh))
                            .disabled(!can_load_schema || running)
                            .tooltip("Load this database's schema for autocomplete")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let server = this.state.reference_server.clone();
                                let database = this.state.reference_database.clone();
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(Request::LoadSchema { server, database }, cx);
                                });
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(ref_status)),
            )
            // Linha 2: queries salvas.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child("Saved query:"))
                    .child(div().w(px(220.)).child(self.saved_combo.clone()))
                    .child(
                        Button::new("query-saved-save")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::Save))
                            .label("Save")
                            .disabled(!sql_non_empty)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                match this.state.saved.source.clone() {
                                    Some(name) if this.state.saved.is_dirty(&this.state.sql) => {
                                        this.open_replace_saved_dialog(name, window, cx);
                                    }
                                    Some(name) => {
                                        let sql = this.state.sql.clone();
                                        if let Ok(req) = this.state.saved.upsert(&name, &sql) {
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(req, cx);
                                            });
                                        }
                                    }
                                    None => this.open_save_as_dialog(window, cx),
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("query-saved-save-as")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::SaveAs))
                            .label("Save as...")
                            .disabled(!sql_non_empty)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.open_save_as_dialog(window, cx);
                            })),
                    ),
            )
            // Editor SQL com altura explícita para nunca cortar linhas no gpui-component.
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("SQL"))
                    .child(div().w_full().h(editor_height).child(self.editor.clone())),
            )
            // Pasta de saída.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child("Output directory:"))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .child(Input::new(&self.output_input).small()),
                    )
                    .child(
                        Button::new("query-browse-output")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::FolderOpen))
                            .label("Browse")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                let base = std::env::current_dir()
                                    .unwrap_or_else(|_| std::path::PathBuf::from("."));
                                let start =
                                    desktop::resolve_directory(&this.state.output_directory, &base);
                                let view_weak = cx.weak_entity();
                                open_folder_picker(
                                    &start,
                                    move |chosen, window, cx| {
                                        let _ = view_weak.update(cx, |this, cx| {
                                            let path = chosen.display().to_string();
                                            this.state.output_directory.clone_from(&path);
                                            this.output_input.update(cx, |input, cx| {
                                                input.set_value(path, window, cx);
                                            });
                                            cx.notify();
                                        });
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("query-open-output")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::OpenExternal))
                            .label("Open")
                            .disabled(!can_open_output)
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                if let Err(error) = desktop::open_directory(&resolved_output) {
                                    this.state.error =
                                        Some(format!("Could not open folder: {error}"));
                                    cx.notify();
                                }
                            })),
                    ),
            )
            // Toolbar de execução.
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("query-run")
                            .primary()
                            .label("Run query")
                            .disabled(running || target_count == 0)
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.trigger_run(window, cx);
                            })),
                    )
                    .when(running, |this| {
                        this.child(Spinner::new().small()).child(
                            Button::new("query-cancel")
                                .outline()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _event, _window, cx| {
                                    this.state.phase = QueryPhase::Idle;
                                    this.model.update(cx, |model, cx| {
                                        model.dispatch(Request::CancelJob, cx);
                                    });
                                    cx.notify();
                                })),
                        )
                    })
                    .when(read_only, |this| {
                        this.child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .bg(card_bg)
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(muted)
                                .child(icon(AppIcon::LockClosed))
                                .child("Read-only"),
                        )
                    })
                    .when_some(summary, |this, text| {
                        this.child(div().text_xs().text_color(muted).child(text))
                    }),
            )
            .when_some(error_text, |this, message| {
                this.child(div().text_xs().text_color(danger).child(message))
            });

        if !progress_rows.is_empty() {
            let mut progress_box = div()
                .id("query-progress-list")
                .max_h(px(120.))
                .overflow_y_scroll()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(card_bg)
                .flex()
                .flex_col()
                .gap_1();

            for row in &progress_rows {
                let is_ok = row.error.is_empty();
                let line = if is_ok {
                    format!(
                        "{}/{} — {} rows — {:.1}s",
                        row.server, row.database, row.rows, row.seconds
                    )
                } else {
                    format!("{}/{} — {}", row.server, row.database, row.error)
                };
                progress_box = progress_box.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .font_family(mono_font.clone())
                        .child(
                            icon(if is_ok {
                                AppIcon::Check
                            } else {
                                AppIcon::Cross
                            })
                            .text_color(if is_ok {
                                success
                            } else {
                                danger
                            }),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(line)),
                );
            }

            center = center
                .child(div().text_xs().text_color(muted).child("Progress"))
                .child(progress_box);
        }

        if !files.is_empty() {
            let mut files_box = div().flex().flex_col().gap_1();
            for (index, (label, path)) in files.into_iter().enumerate() {
                let path_for_copy = path.clone();
                let path_for_open = path.clone();
                files_box = files_box.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono_font.clone())
                                .truncate()
                                .child(format!("{label}: {path}")),
                        )
                        .child(
                            Button::new(("query-copy-file", index))
                                .outline()
                                .compact()
                                .icon(icon(AppIcon::Copy))
                                .label("Copy path")
                                .on_click(move |_event, _window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path_for_copy.clone(),
                                    ));
                                }),
                        )
                        .child(
                            Button::new(("query-open-file", index))
                                .ghost()
                                .compact()
                                .icon(icon(AppIcon::OpenExternal))
                                .tooltip("Open containing folder")
                                .on_click(move |_event, _window, _cx| {
                                    if let Some(parent) = Path::new(&path_for_open).parent() {
                                        let _ = desktop::open_directory(parent);
                                    }
                                }),
                        ),
                );
            }
            center = center.child(files_box);
        }

        if has_results {
            let notice = if total_rows > displayed_rows {
                format!("Results ({total_rows} row(s), showing the first {displayed_rows})")
            } else {
                format!("Results ({total_rows} row(s))")
            };
            center = center
                .child(div().text_xs().text_color(muted).child(notice))
                .child(
                    div().w_full().h(px(320.)).flex_shrink_0().child(
                        DataTable::new(&self.results_table)
                            .stripe(true)
                            .bordered(true),
                    ),
                );
        }

        div()
            .size_full()
            .flex()
            .overflow_hidden()
            .when(sidebar_open, |this| this.child(self.sidebar.clone()))
            .child(center)
            .when(ai_open, |this| this.child(self.ai_panel.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            ..ServerConfigEntry::default()
        }
    }

    /// Remover o servidor de referência limpa o banco/estado carregado e cai no restante.
    /// CONTRACT: IF-216
    #[test]
    fn removing_reference_server_clears_reference_and_falls_back() {
        let mut model = QueryModel::default();
        model.sync_servers(&[server("local"), server("prod")]);
        model.reference_server = "local".to_string();
        model.reference_database = "app".to_string();
        model.reference_loaded = Some(("local".to_string(), "app".to_string()));

        model.sync_servers(&[server("prod")]);
        assert_eq!(model.reference_server, "prod");
        assert!(model.reference_database.is_empty());
        assert!(model.reference_loaded.is_none());

        model.sync_servers(&[]);
        assert!(model.reference_server.is_empty());
    }

    /// Queries salvas detectam edição pendente, recusam nome vazio e soltam vínculo ao excluir.
    #[test]
    fn saved_query_load_dirty_and_upsert() {
        let mut saved = SavedQueriesState::default();
        assert!(saved.upsert("   ", "SELECT 1").is_err());

        let _ = saved.upsert("Users", "SELECT * FROM users").expect("salva");
        assert_eq!(saved.source.as_deref(), Some("Users"));
        assert!(!saved.is_dirty("SELECT * FROM users"));
        assert!(saved.is_dirty("SELECT id FROM users"));

        let loaded = saved.load("Users", "SELECT * FROM users");
        assert_eq!(loaded, "SELECT * FROM users");

        let _ = saved.remove("Users");
        assert!(saved.source.is_none());
        assert!(saved.queries.is_empty());
    }

    /// CSV consolidado remove BOM, respeita aspas e trunca na memória em `MAX_DISPLAY_ROWS`.
    #[test]
    fn consolidated_csv_loads_and_caps_at_max_display_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("consolidated.csv");
        let mut content = String::from("\u{feff}Server,Database,value\r\n");
        for i in 0..(MAX_DISPLAY_ROWS + 5) {
            content.push_str(&format!("dev,app,{i}\r\n"));
        }
        std::fs::write(&path, &content).expect("escreve csv");

        let mut results = ResultsData::default();
        results.load_csv(&path).expect("lê csv");
        assert_eq!(results.header, vec!["Server", "Database", "value"]);
        assert_eq!(results.total_rows, MAX_DISPLAY_ROWS + 5);
        assert_eq!(results.rows.len(), MAX_DISPLAY_ROWS);
    }

    /// `prepare_run` respeita a política de read-only e confirmação destrutiva.
    /// CONTRACT: IF-271
    #[test]
    fn prepare_run_respects_read_only_and_destructive_policies() {
        let targets = vec![("local".to_string(), vec!["app".to_string()])];
        let mut model = QueryModel {
            sql: "SELECT 1".to_string(),
            ..QueryModel::default()
        };
        assert!(model.prepare_run(targets.clone(), true).is_ok());

        model.sql = "DELETE FROM orders".to_string();
        let confirm = model
            .prepare_run(targets.clone(), false)
            .expect_err("deve pedir confirmação");
        assert_eq!(confirm.kind, ConfirmationKind::Destructive);

        let blocked = model
            .prepare_run(targets, true)
            .expect_err("deve bloquear em read-only");
        assert_eq!(blocked.kind, ConfirmationKind::ReadOnly);
        assert!(blocked.request.is_none());
    }
}

//! Sidebar da aba **Query** no backend GPUI: escopo de servidores, descoberta, seletores e
//! lista virtualizada de bases alvo.

use std::ops::Range;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};
use mustel_core::config::ServerConfigEntry;
use mustel_core::config::model::SelectionQuery;

use crate::request::{JobResult, Request};
use crate::selection::{ApplyScope, SelectionState, missing_source};
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::theme;
use crate::ui_gpui::widgets::search_combo::{
    ComboAction, ComboItem, SearchComboModel, SearchComboView,
};

/// Quantidade máxima de caracteres do nome do seletor na nota da linha de servidor.
const SELECTOR_NOTE_CHARS: usize = 20;
/// Rótulo do botão que restaura a seleção aplicada pelo seletor ativo no escopo.
const RESET_LABEL: &str = "Reset";

/// Corta um texto em `max` caracteres com reticências.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Texto de detalhe exibido nas linhas do combo de servidor: `Producao · 104` ou `· 0`.
pub fn note_line(selector: &str, databases: usize) -> String {
    if selector.is_empty() {
        format!("· {databases}")
    } else {
        format!("{} · {databases}", truncate(selector, SELECTOR_NOTE_CHARS))
    }
}

/// Texto do botão do combo de servidor refletindo o recorte e a contagem conhecida.
pub fn server_scope_label(selection: &SelectionState, servers: &[ServerConfigEntry]) -> String {
    match selection.server_filter() {
        None => format!("All servers ({})", selection.known_count(servers)),
        Some(filter) if filter.is_empty() => "No servers (0)".to_string(),
        Some(filter) => match filter.len() {
            1 => filter.iter().next().map_or_else(
                || "No servers (0)".to_string(),
                |name| format!("{name} ({})", selection.known_in_scope(servers)),
            ),
            count => format!("{count} servers ({})", selection.known_in_scope(servers)),
        },
    }
}

/// Descrição legível do escopo atual para tooltips.
pub fn scope_description(selection: &SelectionState) -> String {
    match selection.server_filter() {
        None => "all servers".to_string(),
        Some(filter) if filter.is_empty() => "no server".to_string(),
        Some(filter) if filter.len() > 3 => format!("{} servers", filter.len()),
        Some(filter) => filter.iter().cloned().collect::<Vec<_>>().join(", "),
    }
}

/// Decide o efeito de escolher uma linha no combo de Query Selector.
///
/// `chosen = None` representa `(none)`: esquece o rótulo do escopo sem desmarcar bases.
pub fn choose_selector_action(
    selection: &mut SelectionState,
    chosen: Option<&str>,
    missing: Option<&str>,
    scope: &ApplyScope,
    servers: &[ServerConfigEntry],
    selection_message: &mut Option<String>,
    apply_alert: &mut Option<String>,
) -> Option<Request> {
    let Some(query_name) = chosen else {
        selection.forget_scope_selector(servers);
        *selection_message = Some("selector forgotten · selection unchanged".to_string());
        return None;
    };

    if let Some(missing_server) = missing {
        *apply_alert = Some(format!(
            "Could not apply '{query_name}'.\nIt reads from '{missing_server}', which is not registered.\nAdd it back or edit the selector.\nSelection unchanged."
        ));
        return None;
    }

    Some(Request::ApplySelection {
        query: query_name.to_string(),
        scope: scope.clone(),
    })
}

/// Estado puro da sidebar de seleção de bases da aba Query.
#[derive(Default)]
pub struct QuerySidebarModel {
    /// Seleção de bases e escopo de servidores compartilhado com o núcleo da GUI.
    pub selection: SelectionState,
    registry: Vec<ServerConfigEntry>,
    /// Recado transiente da última ação na sidebar.
    pub selection_message: Option<String>,
    /// Nome do seletor em aplicação no momento.
    pub applying: Option<String>,
    /// Erro da última tentativa de aplicar seletor.
    pub apply_alert: Option<String>,
    /// Tamanho de página quando a paginação está ativa em Settings.
    pub page_size: Option<usize>,
    /// Controla descoberta automática única ao abrir a aba ou mudar o cadastro.
    pub auto_discovered: bool,
}

impl QuerySidebarModel {
    /// Sincroniza a lista de servidores preservando seleções válidas.
    pub fn sync_servers(&mut self, servers: &[ServerConfigEntry]) {
        if self.registry.len() != servers.len()
            || self
                .registry
                .iter()
                .zip(servers)
                .any(|(old, new)| old.name != new.name)
        {
            self.auto_discovered = false;
        }
        self.registry = servers.to_vec();
        self.selection.retain_servers(servers);
        self.selection.sync_registry(servers);
    }

    /// Esquece seletores removidos nas configurações.
    pub fn retain_selection_queries(&mut self, selections: &[SelectionQuery]) {
        let known: Vec<String> = selections.iter().map(|query| query.name.clone()).collect();
        self.selection.retain_selectors(&known);
    }

    /// Define o tamanho de página configurado.
    pub fn set_page_size(&mut self, page_size: Option<usize>) {
        self.page_size = page_size;
    }

    /// Quantas bases estão marcadas ao todo.
    pub fn marked_count(&self) -> usize {
        self.selection.marked_count()
    }

    /// Pares `(servidor, [bases])` prontos para envio em `Request::RunQuery`.
    pub fn targets(&self, servers: &[ServerConfigEntry]) -> Vec<(String, Vec<String>)> {
        self.selection.targets(servers)
    }

    /// Aplica resultados de descoberta e aplicação de seletor.
    ///
    /// Devolve mensagem de aviso quando alguma base marcada deixou de existir no servidor.
    pub fn apply_job_result(&mut self, result: &JobResult) -> Option<String> {
        match result {
            JobResult::Selection {
                query,
                scope,
                selection,
                ..
            } => {
                let summary = self.selection.apply(selection, scope, query);
                self.applying = None;
                self.apply_alert = None;
                self.selection_message = summary.describe_skips();
                None
            }
            JobResult::SelectionFailed { query, error } => {
                self.applying = None;
                self.apply_alert = Some(format!(
                    "Could not apply '{query}'.\n{error}\nSelection unchanged."
                ));
                None
            }
            JobResult::Databases {
                server,
                databases: Ok(databases),
                ..
            } => {
                let entry = self
                    .registry
                    .iter()
                    .find(|candidate| &candidate.name == server)?
                    .clone();
                let lost = self.selection.discover(&entry, databases);
                if lost.is_empty() {
                    None
                } else {
                    Some(format!(
                        "{} marked database(s) are gone from '{server}': {}",
                        lost.len(),
                        lost.iter()
                            .map(|(_, database)| database.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }
            }
            _ => None,
        }
    }
}

/// View GPUI da sidebar de seleção de servidores e bases da aba Query.
pub struct QuerySidebarView {
    model: Entity<AppModel>,
    /// Estado puro da seleção e filtros.
    pub state: QuerySidebarModel,
    server_combo: Entity<SearchComboView>,
    selector_combo: Entity<SearchComboView>,
    search_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl QuerySidebarView {
    /// Cria a sidebar ligada ao [`AppModel`].
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view_weak_for_server = cx.weak_entity();
        let server_combo = cx.new(|cx| {
            SearchComboView::new(
                "query-server-filter",
                "All servers (0)",
                SearchComboModel::new(Vec::new(), true),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = view_weak_for_server.update(cx, |this, cx| {
                            let servers = this.model.read(cx).servers.clone();
                            if index == 0 {
                                this.state.selection.toggle_all_servers();
                            } else if let Some(server) = servers.get(index - 1) {
                                this.state.selection.toggle_server(&server.name, &servers);
                            }
                            this.sync_combos(cx);
                            cx.notify();
                        });
                    }
                },
                window,
                cx,
            )
        });

        let view_weak_for_selector = cx.weak_entity();
        let selector_combo = cx.new(|cx| {
            SearchComboView::new(
                "query-selector-picker",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = view_weak_for_selector.update(cx, |this, cx| {
                            let (servers, selections) = {
                                let m = this.model.read(cx);
                                (m.servers.clone(), m.prefs.selections.clone())
                            };
                            let scope = match this.state.selection.server_filter() {
                                Some(filter) => ApplyScope::Servers(filter.clone()),
                                None => ApplyScope::All,
                            };
                            let chosen = (index > 0)
                                .then(|| selections.get(index - 1).map(|q| q.name.as_str()))
                                .flatten();
                            let missing = chosen
                                .and_then(|name| {
                                    selections
                                        .iter()
                                        .find(|query| query.name.eq_ignore_ascii_case(name))
                                })
                                .and_then(|query| missing_source(query, &servers));
                            let request = choose_selector_action(
                                &mut this.state.selection,
                                chosen,
                                missing.as_deref(),
                                &scope,
                                &servers,
                                &mut this.state.selection_message,
                                &mut this.state.apply_alert,
                            );
                            if let Some(Request::ApplySelection { query, scope }) = request {
                                this.state.applying = Some(query.clone());
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(Request::ApplySelection { query, scope }, cx);
                                });
                            }
                            this.sync_combos(cx);
                            cx.notify();
                        });
                    }
                },
                window,
                cx,
            )
        });

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search database..."));
        let search_sub = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.state.selection.set_search(value);
                cx.notify();
            }
        });

        let mut view = Self {
            model,
            state: QuerySidebarModel::default(),
            server_combo,
            selector_combo,
            search_input,
            _subscriptions: vec![search_sub],
        };
        view.sync_from_model(cx);
        view
    }

    /// Atualiza servidores, seletores, paginação e rótulos dos combos a partir do [`AppModel`].
    pub fn sync_from_model(&mut self, cx: &mut Context<Self>) {
        let (servers, selections, prefs) = {
            let m = self.model.read(cx);
            (
                m.servers.clone(),
                m.prefs.selections.clone(),
                m.prefs.clone(),
            )
        };
        self.state.sync_servers(&servers);
        self.state.retain_selection_queries(&selections);
        let page_size = prefs
            .selection_list
            .paginate
            .then(|| prefs.selection_list.clamped_page_size());
        self.state.set_page_size(page_size);
        self.sync_combos(cx);
    }

    /// Aplica um [`JobResult`] vindo do worker e devolve eventual aviso de bases removidas.
    pub fn apply_job_result(
        &mut self,
        result: &JobResult,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let warning = self.state.apply_job_result(result);
        self.sync_combos(cx);
        cx.notify();
        warning
    }

    /// Sincroniza os itens exibidos nos combos de servidor e seletor.
    fn sync_combos(&mut self, cx: &mut Context<Self>) {
        let (servers, selections, running) = {
            let m = self.model.read(cx);
            (
                m.servers.clone(),
                m.prefs.selections.clone(),
                m.running.is_some(),
            )
        };

        let server_label = server_scope_label(&self.state.selection, &servers);
        let mut server_items = Vec::with_capacity(servers.len() + 1);
        server_items.push(
            ComboItem::new(
                "All servers",
                self.state.selection.server_filter().is_none(),
            )
            .with_note(note_line(
                &self
                    .state
                    .selection
                    .selector_for_all(&servers)
                    .unwrap_or_default(),
                self.state.selection.known_count(&servers),
            )),
        );
        for server in &servers {
            let selector = self
                .state
                .selection
                .selector_for(&server.name)
                .unwrap_or_default();
            server_items.push(
                ComboItem::new(
                    server.name.clone(),
                    self.state.selection.in_scope(&server.name),
                )
                .with_note(note_line(
                    selector,
                    self.state.selection.known_on(&server.name),
                )),
            );
        }
        self.server_combo.update(cx, |combo, cx| {
            combo.sync(server_label, server_items);
            cx.notify();
        });

        let chosen_selector = self
            .state
            .selection
            .selector_for_scope(&servers)
            .unwrap_or_default();
        let no_server = self
            .state
            .selection
            .server_filter()
            .is_some_and(std::collections::BTreeSet::is_empty);

        let mut selector_items = Vec::with_capacity(selections.len() + 1);
        selector_items.push(ComboItem::new("(none)", chosen_selector.is_empty()));
        for query in &selections {
            let mut item = ComboItem::new(
                query.name.clone(),
                query.name.eq_ignore_ascii_case(&chosen_selector),
            );
            if let Some(missing) = missing_source(query, &servers) {
                item = item.with_warning(format!("reads from '{missing}' (missing)"));
            }
            selector_items.push(item);
        }
        let selector_label = if chosen_selector.is_empty() {
            "(none)".to_string()
        } else {
            chosen_selector
        };
        let selector_enabled = self.state.applying.is_none() && !running && !no_server;
        self.selector_combo.update(cx, |combo, cx| {
            combo.sync(selector_label, selector_items);
            combo.set_enabled(selector_enabled);
            cx.notify();
        });
    }
}

impl Render for QuerySidebarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (servers, running) = {
            let m = self.model.read(cx);
            (m.servers.clone(), m.running.is_some())
        };
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let panel_bg = cx.theme().muted;
        let card_bg = cx.theme().background;
        let alert = theme::alert_color(cx.theme().is_dark());
        let warning = theme::warning_color(cx);

        let no_server = self
            .state
            .selection
            .server_filter()
            .is_some_and(std::collections::BTreeSet::is_empty);
        let scope_name = scope_description(&self.state.selection);
        let marked_total = self.state.selection.marked_count();
        let selectable = self.state.selection.selectable_count(&servers);
        let all_marked = self.state.selection.all_visible_marked(&servers);
        let has_selector = self.state.selection.has_selector_in_scope(&servers);
        let can_clear = has_selector || marked_total > 0;
        let scope_marked = self.state.selection.marked_in_scope(&servers);
        let mut status = format!("{scope_marked} marked");
        if let Some(origin) = self.state.selection.scope_origin(&servers) {
            status.push_str(&format!(" · from '{origin}'"));
        }
        let search_non_empty = !self.state.selection.search().is_empty();
        let only_marked = self.state.selection.show_only_marked();

        let page_size = self.state.page_size;
        let rows = self.state.selection.visible_rows(&servers, page_size);
        let hidden = self.state.selection.hidden(&servers, page_size);
        let list_total = rows.len() + hidden;
        let list_marked = self.state.selection.marked_in_filter(&servers);

        let rows_for_list = rows.clone();
        let view_handle = cx.entity();
        let selector_count = self.state.selection.selectors_count();
        let applying_name = self.state.applying.clone();
        let apply_alert = self.state.apply_alert.clone();
        let selection_message = self.state.selection_message.clone();

        let list_section = if rows.is_empty() {
            div()
                .flex_1()
                .p_3()
                .text_xs()
                .text_color(muted)
                .child("No database here - press Refresh.")
                .into_any_element()
        } else {
            uniform_list(
                "query-sidebar-dbs",
                rows_for_list.len(),
                move |range: Range<usize>, _window, cx| {
                    let row_border = cx.theme().border;
                    let row_muted = cx.theme().muted_foreground;
                    let row_hover = cx.theme().list_hover;
                    range
                        .map(|index| {
                            let row = &rows_for_list[index];
                            let blocked_reason = row.info.reason().map(str::to_string);
                            let warning_text = row.info.warning.clone();
                            let is_blocked = blocked_reason.is_some();
                            let server_name = row.server.clone();
                            let db_name = row.database.clone();
                            let checked = row.marked;
                            let handle = view_handle.clone();
                            let label_server = server_name.clone();
                            let label_db = db_name.clone();
                            let label_handle = handle.clone();

                            div()
                                .id(("qsb-row", index))
                                .h(px(28.))
                                .w_full()
                                .px_2()
                                .border_b_1()
                                .border_color(row_border)
                                .hover(move |style| style.bg(row_hover))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            Checkbox::new(("qsb-check", index))
                                                .checked(checked)
                                                .disabled(is_blocked)
                                                .on_change(move |next: &bool, _window, cx| {
                                                    let next = *next;
                                                    let server_name = server_name.clone();
                                                    let db_name = db_name.clone();
                                                    handle.update(cx, |this, cx| {
                                                        this.state.selection.set_marked(
                                                            &server_name,
                                                            &db_name,
                                                            next,
                                                        );
                                                        this.sync_combos(cx);
                                                        cx.notify();
                                                    });
                                                }),
                                        )
                                        .child(
                                            div()
                                                .id(("qsb-db-label", index))
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .truncate()
                                                .when(is_blocked, |this| this.text_color(row_muted))
                                                .when(!is_blocked, |this| {
                                                    this.cursor_pointer().on_click(
                                                        move |_event, _window, cx| {
                                                            let server_name = label_server.clone();
                                                            let db_name = label_db.clone();
                                                            label_handle.update(cx, |this, cx| {
                                                                this.state.selection.set_marked(
                                                                    &server_name,
                                                                    &db_name,
                                                                    !checked,
                                                                );
                                                                this.sync_combos(cx);
                                                                cx.notify();
                                                            });
                                                        },
                                                    )
                                                })
                                                .when(
                                                    warning_text.is_some() && !is_blocked,
                                                    |this| this.text_color(warning),
                                                )
                                                .child(row.database.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(row_muted)
                                        .child(row.server.clone()),
                                )
                        })
                        .collect()
                },
            )
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element()
        };

        div()
            .w(px(340.))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(border)
            .bg(panel_bg)
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_sm().child("Databases"))
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(card_bg)
                                    .border_1()
                                    .border_color(border)
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("{marked_total} selected")),
                            ),
                    )
                    .child(
                        Button::new("qsb-collapse")
                            .ghost()
                            .compact()
                            .icon(icon(AppIcon::ChevronLeft))
                            .tooltip("Hide database sidebar (Ctrl+B)")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.model.update(cx, |model, cx| {
                                    model.sidebar_open = false;
                                    cx.notify();
                                });
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("Server"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_1().min_w_0().child(self.server_combo.clone()))
                            .child(
                                Button::new("qsb-discover")
                                    .outline()
                                    .compact()
                                    .icon(icon(AppIcon::Refresh))
                                    .disabled(running || no_server)
                                    .tooltip(if no_server {
                                        "No server selected".to_string()
                                    } else {
                                        format!("List the databases of {scope_name}")
                                    })
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        let filter = this
                                            .state
                                            .selection
                                            .server_filter()
                                            .map(|set| set.iter().cloned().collect());
                                        this.model.update(cx, |model, cx| {
                                            model.dispatch(
                                                Request::DiscoverDatabases { servers: filter },
                                                cx,
                                            );
                                        });
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("Query Selector"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_1().min_w_0().child(self.selector_combo.clone()))
                            .child(
                                div()
                                    .w(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(if applying_name.is_some() || running {
                                        Spinner::new().small().into_any_element()
                                    } else {
                                        Button::new("qsb-forget-selector")
                                            .ghost()
                                            .compact()
                                            .icon(icon(AppIcon::Forget))
                                            .disabled(selector_count == 0)
                                            .tooltip(
                                                "Forget the selector on every server (the selection stays)",
                                            )
                                            .on_click(cx.listener(|this, _event, _window, cx| {
                                                this.state.selection.forget_all_selectors();
                                                this.state.selection_message = Some(
                                                    "selector forgotten on every server · selection unchanged"
                                                        .to_string(),
                                                );
                                                this.sync_combos(cx);
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .when_some(apply_alert, |this, message| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(alert)
                        .bg(card_bg)
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(icon(AppIcon::Warning).text_color(alert))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(alert)
                                .child(message),
                        )
                        .child(
                            Button::new("qsb-dismiss-alert")
                                .ghost()
                                .compact()
                                .icon(icon(AppIcon::Close))
                                .tooltip("Dismiss")
                                .on_click(cx.listener(|this, _event, _window, cx| {
                                    this.state.apply_alert = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.search_input).small()))
                    .when(search_non_empty, |this| {
                        this.child(
                            Button::new("qsb-clear-search")
                                .ghost()
                                .compact()
                                .icon(icon(AppIcon::Close))
                                .tooltip("Clear search")
                                .on_click(cx.listener(|this, _event, window, cx| {
                                    this.state.selection.set_search(String::new());
                                    this.search_input.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                    });
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("qsb-select-all")
                            .outline()
                            .compact()
                            .disabled(selectable == 0)
                            .label(if all_marked {
                                "All marked".to_string()
                            } else {
                                format!("Select all {selectable}")
                            })
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let servers = this.model.read(cx).servers.clone();
                                let summary = this.state.selection.select_all_visible(&servers);
                                this.state.selection_message = summary.describe_skips();
                                this.sync_combos(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("qsb-clear-or-reset")
                            .outline()
                            .compact()
                            .disabled(!can_clear)
                            .label(if has_selector { RESET_LABEL } else { "Clear" })
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let servers = this.model.read(cx).servers.clone();
                                let has_sel = this.state.selection.has_selector_in_scope(&servers);
                                let (cleared, restored) =
                                    this.state.selection.reset_visible(&servers);
                                this.state.selection_message =
                                    Some(match this.state.selection.scope_origin(&servers) {
                                        Some(origin) => {
                                            format!("reset to '{origin}' · {restored} marked")
                                        }
                                        None if has_sel => format!("reset · {restored} marked"),
                                        None => format!("{cleared} cleared"),
                                    });
                                this.sync_combos(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .child(div().truncate().child(status))
                    .child(
                        Checkbox::new("qsb-only-marked")
                            .checked(only_marked)
                            .label("Only marked")
                            .on_change(cx.listener(|this, checked: &bool, _window, cx| {
                                this.state.selection.set_show_only_marked(*checked);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(selection_message, |this, message| {
                this.child(div().text_xs().text_color(muted).child(message))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{list_marked} of {list_total}")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(card_bg)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(list_section),
            )
            .when(hidden > 0 && page_size.is_some(), |this| {
                let size = page_size.unwrap_or(50);
                this.child(
                    Button::new("qsb-load-more")
                        .outline()
                        .compact()
                        .label(format!("Load {} more ({hidden} left)", size.min(hidden)))
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            let servers = this.model.read(cx).servers.clone();
                            this.state.selection.reveal_more(size, &servers);
                            cx.notify();
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::catalog;
    use mustel_core::usecases::custom_databases::ServerSelection;

    fn server(name: &str) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            ..ServerConfigEntry::default()
        }
    }

    /// Nenhum servidor/base vem marcado por padrão.
    /// CONTRACT: IF-217
    #[test]
    fn nothing_selected_by_default() {
        let mut model = QuerySidebarModel::default();
        model.sync_servers(&[server("dev"), server("prod")]);
        assert_eq!(model.marked_count(), 0);
        assert!(model.targets(&[server("dev"), server("prod")]).is_empty());
    }

    /// Rótulos do escopo e nota da linha refletem o filtro e a contagem conhecida.
    #[test]
    fn server_scope_label_and_note_line() {
        assert_eq!(note_line("", 10), "· 10");
        assert_eq!(note_line("Tenants", 104), "Tenants · 104");

        let mut model = QuerySidebarModel::default();
        let servers = vec![server("dev"), server("prod")];
        model.sync_servers(&servers);
        model.selection.discover(&servers[0], catalog(["a", "b"]));
        assert_eq!(
            server_scope_label(&model.selection, &servers),
            "All servers (2)"
        );
        model.selection.toggle_server("prod", &servers);
        assert_eq!(server_scope_label(&model.selection, &servers), "dev (2)");
    }

    /// `(none)` esquece o rótulo sem desmarcar; fonte ausente alerta sem disparar job.
    #[test]
    fn choose_selector_forgets_or_alerts_missing_source() {
        let servers = vec![server("dev")];
        let mut selection = SelectionState::default();
        let mut message = None;
        let mut alert = None;

        let req = choose_selector_action(
            &mut selection,
            Some("Broken"),
            Some("ghost"),
            &ApplyScope::All,
            &servers,
            &mut message,
            &mut alert,
        );
        assert!(req.is_none());
        assert!(alert.as_deref().is_some_and(|text| text.contains("ghost")));

        let req = choose_selector_action(
            &mut selection,
            None,
            None,
            &ApplyScope::All,
            &servers,
            &mut message,
            &mut alert,
        );
        assert!(req.is_none());
        assert!(
            message
                .as_deref()
                .is_some_and(|text| text.contains("unchanged"))
        );
    }

    /// Descoberta e aplicação de seletor atualizam os alvos de execução.
    #[test]
    fn apply_selection_and_discover_syncs_marked_targets() {
        let servers = vec![server("dev")];
        let mut model = QuerySidebarModel::default();
        model.sync_servers(&servers);
        let warning = model.apply_job_result(&JobResult::Databases {
            server: "dev".to_string(),
            databases: Ok(catalog(["alpha", "beta"])),
            has_password: true,
        });
        assert!(warning.is_none());

        let _ = model.apply_job_result(&JobResult::Selection {
            query: "Active".to_string(),
            scope: ApplyScope::All,
            selection: vec![ServerSelection {
                server: "dev".to_string(),
                databases: vec![mustel_core::usecases::custom_databases::DatabaseChoice {
                    name: "alpha".to_string(),
                    blocked_by: None,
                    warning: None,
                }],
            }],
            ignored_rows: 0,
        });

        assert_eq!(model.marked_count(), 1);
        assert_eq!(
            model.targets(&servers),
            vec![("dev".to_string(), vec!["alpha".to_string()])]
        );
    }
}

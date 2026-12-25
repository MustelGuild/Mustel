//! Aba **Connections** (`Servers` e `Query Selector`) no backend GPUI.

use std::collections::BTreeMap;
use std::time::Instant;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Sizable as _};
use mustel_core::config::ServerConfigEntry;

use crate::request::{JobResult, Request};
use crate::state::navigation::ConnectionsTab;
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::screens::selectors::SelectorsView;
use crate::ui_gpui::widgets::test_button::{TestPhase, test_button};

/// Formulário puro de cadastro/edição de servidor Postgres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerForm {
    /// Nome original do servidor quando em edição (`None` = cadastro novo).
    pub original: Option<String>,
    /// Campos estruturados em edição.
    pub draft: ServerConfigEntry,
    /// Lista de bancos em texto separado por vírgulas.
    pub databases: String,
    /// Padrões de exclusão em texto separado por vírgulas.
    pub exclude_patterns: String,
    /// Senha principal (vai apenas para o cofre).
    pub password: String,
    /// Usuário PostgreSQL somente leitura do MCP (opcional).
    pub mcp_username: String,
    /// Senha do usuário MCP (vai apenas para o cofre `mustel.mcp`).
    pub mcp_password: String,
    /// Servidor usado como modelo na cópia (informativo).
    pub template: Option<String>,
}

impl Default for ServerForm {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerForm {
    /// Inicia um formulário vazio para cadastro novo.
    pub fn new() -> Self {
        Self {
            original: None,
            draft: ServerConfigEntry::default(),
            databases: String::new(),
            exclude_patterns: "template*,postgres".to_string(),
            password: String::new(),
            mcp_username: String::new(),
            mcp_password: String::new(),
            template: None,
        }
    }

    /// Inicia o formulário preenchido a partir de um servidor existente.
    pub fn edit(server: &ServerConfigEntry) -> Self {
        Self {
            original: Some(server.name.clone()),
            draft: server.clone(),
            databases: server.databases.join(", "),
            exclude_patterns: server.exclude_patterns.join(","),
            password: String::new(),
            mcp_username: server.mcp_username.clone().unwrap_or_default(),
            mcp_password: String::new(),
            template: None,
        }
    }

    /// Copia configuração de um modelo existente omitindo **nome** e **ambas as senhas** (`IF-215`).
    pub fn copy_from(&mut self, server: &ServerConfigEntry) {
        self.draft.host = server.host.clone();
        self.draft.port = server.port;
        self.draft.username = server.username.clone();
        self.draft.mcp_username = server.mcp_username.clone();
        self.draft.databases = server.databases.clone();
        self.draft.fetch_all_databases = server.fetch_all_databases;
        self.draft.exclude_patterns = server.exclude_patterns.clone();
        self.draft.ssl_mode = server.ssl_mode.clone();
        self.draft.timeout = server.timeout;
        self.draft.max_parallelism = server.max_parallelism;

        self.databases = server.databases.join(", ");
        self.exclude_patterns = server.exclude_patterns.join(",");
        self.mcp_username = server.mcp_username.clone().unwrap_or_default();
        self.password.clear();
        self.mcp_password.clear();
        self.template = Some(server.name.clone());
    }

    /// Converte o formulário no [`ServerConfigEntry`] gravado pelo núcleo.
    pub fn to_entry(&self) -> ServerConfigEntry {
        let trimmed_mcp = self.mcp_username.trim();
        let mcp_username = (!trimmed_mcp.is_empty()).then(|| trimmed_mcp.to_string());
        ServerConfigEntry {
            mcp_username,
            databases: split_csv(&self.databases),
            exclude_patterns: split_csv(&self.exclude_patterns),
            ..self.draft.clone()
        }
    }
}

fn split_csv(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn segment_label(name: &str, count: usize, draft: bool) -> String {
    if draft {
        format!("{name} ({count}) •")
    } else {
        format!("{name} ({count})")
    }
}

/// View GPUI para a aba **Connections** (`Servers` e `Query Selector`).
pub struct ConnectionsView {
    model: Entity<AppModel>,
    selectors_view: Entity<SelectorsView>,
    form_meta: Option<(Option<String>, Option<String>)>,
    name_input: Entity<InputState>,
    host_input: Entity<InputState>,
    port_input: Entity<InputState>,
    username_input: Entity<InputState>,
    databases_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    password_input: Entity<InputState>,
    mcp_user_input: Entity<InputState>,
    mcp_password_input: Entity<InputState>,
    fetch_all_databases: bool,
    ssl_mode: String,
    confirming_remove: Option<String>,
    test_phases: BTreeMap<String, TestPhase>,
    mcp_test_phases: BTreeMap<String, TestPhase>,
    message: Option<String>,
    error: Option<String>,
    last_seen_revision: u64,
    _observer: gpui::Subscription,
}

impl ConnectionsView {
    /// Cria a view ligada ao [`AppModel`].
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let selectors_view = cx.new(|cx| SelectorsView::new(model.clone(), window, cx));
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Local"));
        let host_input = cx.new(|cx| InputState::new(window, cx).placeholder("localhost"));
        let port_input = cx.new(|cx| InputState::new(window, cx).placeholder("5432"));
        let username_input = cx.new(|cx| InputState::new(window, cx).placeholder("postgres"));
        let databases_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("db1, db2 (optional)"));
        let exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("template*,postgres"));
        let password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("optional")
        });
        let mcp_user_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("optional (enables MCP)"));
        let mcp_password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("optional")
        });
        let last_seen_revision = model.read(cx).result_revision;

        let observer = cx.observe(&model, |this, model, cx| {
            let (rev, last) = {
                let m = model.read(cx);
                (m.result_revision, m.last_result.clone())
            };
            if rev != this.last_seen_revision {
                this.last_seen_revision = rev;
                if let Some(result) = last {
                    this.apply_result(&result);
                }
                cx.notify();
            }
        });

        Self {
            model,
            selectors_view,
            form_meta: None,
            name_input,
            host_input,
            port_input,
            username_input,
            databases_input,
            exclude_input,
            password_input,
            mcp_user_input,
            mcp_password_input,
            fetch_all_databases: false,
            ssl_mode: "Prefer".to_string(),
            confirming_remove: None,
            test_phases: BTreeMap::new(),
            mcp_test_phases: BTreeMap::new(),
            message: None,
            error: None,
            last_seen_revision,
            _observer: observer,
        }
    }

    fn apply_result(&mut self, result: &JobResult) {
        match result {
            JobResult::Saved(name) => {
                self.form_meta = None;
                self.message = Some(format!("Server '{name}' saved."));
                self.error = None;
            }
            JobResult::Removed(name) => {
                self.confirming_remove = None;
                self.message = Some(format!("Server '{name}' removed."));
                self.error = None;
            }
            JobResult::PasswordSaved(name) => {
                self.form_meta = None;
                self.message = Some(format!("Password saved for '{name}'."));
                self.error = None;
            }
            JobResult::McpPasswordSaved(name) => {
                self.form_meta = None;
                self.message = Some(format!("MCP password saved for '{name}'."));
                self.error = None;
            }
            JobResult::Tested { server, outcome } => {
                self.test_phases.insert(
                    server.clone(),
                    TestPhase::Done {
                        ok: outcome.is_ok(),
                        finished_at: Instant::now(),
                    },
                );
                self.error = None;
            }
            JobResult::McpTested { server, outcome } => {
                self.mcp_test_phases.insert(
                    server.clone(),
                    TestPhase::Done {
                        ok: outcome.is_ok(),
                        finished_at: Instant::now(),
                    },
                );
                self.error = None;
            }
            JobResult::Failed(error) => {
                self.error = Some(error.clone());
            }
            _ => {}
        }
    }

    fn load_form(&mut self, form: ServerForm, window: &mut Window, cx: &mut Context<Self>) {
        self.form_meta = Some((form.original, form.template));
        self.fetch_all_databases = form.draft.fetch_all_databases;
        self.ssl_mode = if form.draft.ssl_mode.is_empty() {
            "Prefer".to_string()
        } else {
            form.draft.ssl_mode
        };
        let port = if form.draft.port == 0 {
            5432
        } else {
            form.draft.port
        };

        self.name_input
            .update(cx, |i, cx| i.set_value(form.draft.name, window, cx));
        self.host_input
            .update(cx, |i, cx| i.set_value(form.draft.host, window, cx));
        self.port_input
            .update(cx, |i, cx| i.set_value(port.to_string(), window, cx));
        self.username_input
            .update(cx, |i, cx| i.set_value(form.draft.username, window, cx));
        self.databases_input
            .update(cx, |i, cx| i.set_value(form.databases, window, cx));
        self.exclude_input
            .update(cx, |i, cx| i.set_value(form.exclude_patterns, window, cx));
        self.password_input
            .update(cx, |i, cx| i.set_value(form.password, window, cx));
        self.mcp_user_input
            .update(cx, |i, cx| i.set_value(form.mcp_username, window, cx));
        self.mcp_password_input
            .update(cx, |i, cx| i.set_value(form.mcp_password, window, cx));
    }

    fn build_form_from_inputs(&self, cx: &Context<Self>) -> ServerForm {
        let (original, template) = self.form_meta.clone().unwrap_or((None, None));
        let port = self
            .port_input
            .read(cx)
            .value()
            .trim()
            .parse::<u16>()
            .unwrap_or(5432);
        ServerForm {
            original,
            draft: ServerConfigEntry {
                name: self.name_input.read(cx).value().trim().to_string(),
                host: self.host_input.read(cx).value().trim().to_string(),
                port,
                username: self.username_input.read(cx).value().trim().to_string(),
                fetch_all_databases: self.fetch_all_databases,
                ssl_mode: self.ssl_mode.clone(),
                ..ServerConfigEntry::default()
            },
            databases: self.databases_input.read(cx).value().to_string(),
            exclude_patterns: self.exclude_input.read(cx).value().to_string(),
            password: self.password_input.read(cx).value().to_string(),
            mcp_username: self.mcp_user_input.read(cx).value().to_string(),
            mcp_password: self.mcp_password_input.read(cx).value().to_string(),
            template,
        }
    }

    fn render_servers_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.model.read(cx).servers_snapshot();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let card_bg = cx.theme().background;

        let mut list = div()
            .id("gpui-servers-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();

        for (index, server) in servers.iter().enumerate() {
            let removing = self.confirming_remove.as_deref() == Some(server.name.as_str());
            let phase = self
                .test_phases
                .get(&server.name)
                .copied()
                .unwrap_or(TestPhase::Idle);
            let mcp_phase = self
                .mcp_test_phases
                .get(&server.name)
                .copied()
                .unwrap_or(TestPhase::Idle);
            let has_mcp = server
                .mcp_username
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty());

            let srv_edit = server.clone();
            let srv_test = server.clone();
            let srv_mcp = server.clone();
            let name_remove = server.name.clone();
            let name_test = server.name.clone();
            let name_mcp = server.name.clone();

            list = list.child(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(card_bg)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .child(SharedString::from(server.name.clone())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{}:{}", server.host, server.port)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(("srv-edit", index))
                                    .outline()
                                    .compact()
                                    .label("Edit")
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.confirming_remove = None;
                                        this.load_form(ServerForm::edit(&srv_edit), window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(test_button(
                                ("srv-test", index),
                                "Test",
                                &phase,
                                cx.listener(move |this, _event, _window, cx| {
                                    this.test_phases
                                        .insert(name_test.clone(), TestPhase::Running);
                                    this.model.update(cx, |model, cx| {
                                        model.dispatch(
                                            Request::TestConnection(srv_test.clone()),
                                            cx,
                                        );
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new(("srv-remove", index))
                                    .outline()
                                    .compact()
                                    .when(removing, |b| b.danger())
                                    .label(if removing { "Confirm remove" } else { "Remove" })
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        if this.confirming_remove.as_deref()
                                            == Some(name_remove.as_str())
                                        {
                                            this.confirming_remove = None;
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(
                                                    Request::RemoveServer(name_remove.clone()),
                                                    cx,
                                                );
                                            });
                                        } else {
                                            this.confirming_remove = Some(name_remove.clone());
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(has_mcp, |this| {
                        this.child(test_button(
                            ("srv-test-mcp", index),
                            "Test MCP",
                            &mcp_phase,
                            cx.listener(move |this, _event, _window, cx| {
                                this.mcp_test_phases
                                    .insert(name_mcp.clone(), TestPhase::Running);
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(Request::TestMcpConnection(srv_mcp.clone()), cx);
                                });
                                cx.notify();
                            }),
                        ))
                    }),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("srv-reload")
                            .outline()
                            .compact()
                            .label("Reload")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(Request::ReloadServers, cx);
                                });
                            })),
                    )
                    .child(
                        Button::new("srv-add")
                            .primary()
                            .compact()
                            .label("Add server")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.confirming_remove = None;
                                this.load_form(ServerForm::new(), window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .child(list)
    }

    fn render_servers_main(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.model.read(cx).servers_snapshot();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;

        let Some((original, template)) = self.form_meta.clone() else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_2()
                .when_some(self.message.clone(), |this, msg| {
                    this.child(div().text_sm().child(msg))
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Pick a server in the list, or add a new one."),
                )
                .into_any_element();
        };
        let editing = original.is_some();

        let mut template_row = div().flex().flex_wrap().items_center().gap_1();
        if !editing && !servers.is_empty() {
            template_row = template_row.child(div().text_xs().text_color(muted).child("Template:"));
            for (index, server) in servers.iter().enumerate() {
                let active = template.as_deref() == Some(server.name.as_str());
                let source = server.clone();
                let btn = Button::new(("srv-tpl", index))
                    .compact()
                    .label(server.name.clone())
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        let mut form = this.build_form_from_inputs(cx);
                        form.copy_from(&source);
                        this.load_form(form, window, cx);
                        cx.notify();
                    }));
                template_row =
                    template_row.child(if active { btn.primary() } else { btn.outline() });
            }
        }

        let mut ssl_row = div().flex().items_center().gap_1();
        for mode in ["Disable", "Prefer", "Require"] {
            let active = self.ssl_mode == mode;
            let value = mode.to_string();
            let btn = Button::new(SharedString::from(format!("srv-ssl-{mode}")))
                .compact()
                .label(mode)
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.ssl_mode = value.clone();
                    cx.notify();
                }));
            ssl_row = ssl_row.child(if active { btn.primary() } else { btn.outline() });
        }

        div()
            .id("gpui-server-form-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .child(if editing { "Edit server" } else { "New server" }),
            )
            .when_some(self.message.clone(), |this, msg| {
                this.child(div().text_xs().text_color(muted).child(msg))
            })
            .when(!editing && !servers.is_empty(), |this| {
                this.child(template_row)
            })
            .child(field_row("Name", Input::new(&self.name_input).small()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(field_row("Host", Input::new(&self.host_input).small())),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .child(field_row("Port", Input::new(&self.port_input).small())),
                    ),
            )
            .child(field_row(
                "Username",
                Input::new(&self.username_input).small(),
            ))
            .child(field_row(
                "Databases",
                Input::new(&self.databases_input).small(),
            ))
            .child(
                Checkbox::new("srv-fetch-all")
                    .checked(self.fetch_all_databases)
                    .label("Auto-discover (fetch all databases)")
                    .on_change(cx.listener(|this, checked: &bool, _window, cx| {
                        this.fetch_all_databases = *checked;
                        cx.notify();
                    })),
            )
            .child(field_row(
                "Exclude patterns",
                Input::new(&self.exclude_input).small(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("SSL mode"))
                    .child(ssl_row),
            )
            .child(field_row(
                if editing {
                    "Password (keyring — leave empty to keep)"
                } else {
                    "Password (keyring)"
                },
                Input::new(&self.password_input).small(),
            ))
            .child(field_row(
                "MCP read-only user",
                Input::new(&self.mcp_user_input).small(),
            ))
            .child(field_row(
                if editing {
                    "MCP password (keyring — leave empty to keep)"
                } else {
                    "MCP password (keyring)"
                },
                Input::new(&self.mcp_password_input).small(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("srv-save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let form = this.build_form_from_inputs(cx);
                                let entry = form.to_entry();
                                this.model.update(cx, |model, cx| {
                                    model.pending_password =
                                        (!form.password.is_empty()).then_some(form.password);
                                    model.pending_mcp_password = (!form.mcp_password.is_empty())
                                        .then_some(form.mcp_password);
                                    model.dispatch(
                                        Request::SaveServer {
                                            original: form.original,
                                            server: entry,
                                        },
                                        cx,
                                    );
                                });
                            })),
                    )
                    .child(
                        Button::new("srv-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.form_meta = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn field_row(label: &'static str, field: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().child(label))
        .child(field)
}

impl Render for ConnectionsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tab, server_count, selector_count) = {
            let model = self.model.read(cx);
            (
                model.connections_tab,
                model.servers.len(),
                model.prefs.selections.len(),
            )
        };
        let border = cx.theme().border;
        let panel_bg = cx.theme().muted;
        let has_server_draft = self.form_meta.is_some();
        let has_selector_draft = self.selectors_view.read(cx).has_form();
        let model_for_seg = self.model.clone();

        let sidebar_body = match tab {
            ConnectionsTab::Servers => self.render_servers_sidebar(cx).into_any_element(),
            ConnectionsTab::QuerySelector => self
                .selectors_view
                .update(cx, |view, cx| view.render_sidebar(cx).into_any_element()),
        };
        let main_body = match tab {
            ConnectionsTab::Servers => self.render_servers_main(cx).into_any_element(),
            ConnectionsTab::QuerySelector => self
                .selectors_view
                .update(cx, |view, cx| view.render_main(cx).into_any_element()),
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .w(px(340.))
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .bg(panel_bg)
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        TabBar::new("connections-subtabs")
                            .segmented()
                            .selected_index(tab.index())
                            .child(Tab::new().label(segment_label(
                                "Servers",
                                server_count,
                                has_server_draft,
                            )))
                            .child(Tab::new().label(segment_label(
                                "Query Selector",
                                selector_count,
                                has_selector_draft,
                            )))
                            .on_click(move |index, _window, cx| {
                                if let Some(next) = ConnectionsTab::from_index(*index) {
                                    model_for_seg.update(cx, |model, cx| {
                                        model.connections_tab = next;
                                        cx.notify();
                                    });
                                }
                            }),
                    )
                    .child(sidebar_body),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_lg().child(tab.label()))
                    .child(main_body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copiar um modelo copia os parâmetros, mas omite nome e ambas as senhas (`IF-215`).
    /// CONTRACT: IF-215
    #[test]
    fn server_form_copy_from_omits_name_and_passwords() {
        let source = ServerConfigEntry {
            name: "origem".to_string(),
            host: "db.local".to_string(),
            port: 5544,
            username: "reader".to_string(),
            mcp_username: Some("mustel_ro".to_string()),
            databases: vec!["a".to_string(), "b".to_string()],
            fetch_all_databases: true,
            exclude_patterns: vec!["template*".to_string()],
            ssl_mode: "Require".to_string(),
            timeout: 45,
            max_parallelism: 6,
        };
        let mut form = ServerForm::new();
        form.draft.name = "novo".to_string();
        form.password = "segredo-1".to_string();
        form.mcp_password = "segredo-2".to_string();
        form.copy_from(&source);

        assert_eq!(form.draft.name, "novo");
        assert!(form.password.is_empty());
        assert!(form.mcp_password.is_empty());
        assert_eq!(form.template.as_deref(), Some("origem"));
        assert_eq!(form.draft.host, "db.local");
        assert_eq!(form.draft.port, 5544);
        assert_eq!(form.mcp_username, "mustel_ro");
    }

    /// Listas separadas por vírgula e `mcp_username` aparado batem com o contrato do CLI.
    #[test]
    fn server_form_splits_lists_and_trims_mcp_user() {
        let mut form = ServerForm::new();
        form.databases = " alpha , beta , ".to_string();
        form.exclude_patterns = "template*, postgres".to_string();
        form.mcp_username = "  mustel_ro  ".to_string();

        let entry = form.to_entry();
        assert_eq!(entry.databases, vec!["alpha", "beta"]);
        assert_eq!(entry.exclude_patterns, vec!["template*", "postgres"]);
        assert_eq!(entry.mcp_username.as_deref(), Some("mustel_ro"));

        form.mcp_username = "   ".to_string();
        assert_eq!(form.to_entry().mcp_username, None);
    }
}

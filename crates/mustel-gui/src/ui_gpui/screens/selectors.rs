//! Sub-aba **Query Selector** dentro de **Connections** no backend GPUI.

use std::collections::BTreeMap;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, EditorState, Input, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};
use mustel_core::config::ServerConfigEntry;
use mustel_core::config::model::SelectionQuery;

use crate::query;
use crate::request::{JobResult, Request};
use crate::selection;
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::theme;

/// Estado da descoberta de bancos do servidor de origem de um seletor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    /// Descoberta em andamento.
    Loading,
    /// Lista de bancos conectáveis prontos para escolha.
    Ready(Vec<String>),
    /// Falha ao listar os bancos.
    Failed(String),
}

/// Rascunho puro de formulário de query de seleção.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectorForm {
    /// Nome original quando em edição (`None` = nova query).
    pub original: Option<String>,
    /// Nome exibido no combo da aba Query.
    pub name: String,
    /// Servidor de origem (`Reads from`).
    pub server: String,
    /// Banco onde o seletor executa.
    pub database: String,
    /// Consulta SQL que retorna as bases alvo.
    pub sql: String,
    /// Último erro de validação do formulário.
    pub error: Option<String>,
}

impl SelectorForm {
    /// Inicia um formulário vazio apontando para o primeiro servidor do cadastro.
    pub fn new(servers: &[ServerConfigEntry]) -> Self {
        Self {
            server: servers
                .first()
                .map(|server| server.name.clone())
                .unwrap_or_default(),
            ..Self::default()
        }
    }

    /// Inicia o formulário preenchido com um seletor existente.
    pub fn edit(query: &SelectionQuery) -> Self {
        Self {
            original: Some(query.name.clone()),
            name: query.name.clone(),
            server: query.server.clone(),
            database: query.database.clone(),
            sql: query.sql.clone(),
            error: None,
        }
    }

    /// Troca o servidor de origem e limpa o banco escolhido caso tenha mudado.
    pub fn choose_server(&mut self, chosen: &str) -> bool {
        if chosen == self.server {
            return false;
        }
        self.server = chosen.to_string();
        self.database.clear();
        true
    }

    /// Valida e converte o rascunho em [`SelectionQuery`].
    pub fn to_query(&self) -> Result<SelectionQuery, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("The query needs a name.".to_string());
        }
        if self.server.trim().is_empty() {
            return Err("Pick the server where the query runs.".to_string());
        }
        if self.database.trim().is_empty() {
            return Err("The query needs a database where it runs.".to_string());
        }
        if self.sql.trim().is_empty() {
            return Err("The query needs SQL.".to_string());
        }
        Ok(SelectionQuery {
            name: name.to_string(),
            server: self.server.trim().to_string(),
            database: self.database.trim().to_string(),
            sql: self.sql.clone(),
        })
    }
}

/// Estado puro da lista/ações de seletores (independente de janela).
#[derive(Debug, Default)]
pub struct SelectorsState {
    /// Bancos descobertos por servidor.
    pub discovered: BTreeMap<String, Discovery>,
    /// Nome marcado para confirmação de remoção em dois cliques.
    pub confirming_remove: Option<String>,
    /// Resultado textual do último `Test`.
    pub test_result: Option<String>,
    /// Último recado da seção.
    pub message: Option<String>,
}

impl SelectorsState {
    /// Valida e aplica um formulário na lista `selections` (recusando nome duplicado).
    pub fn save_form(
        &mut self,
        selections: &mut Vec<SelectionQuery>,
        form: &SelectorForm,
    ) -> Result<SelectionQuery, String> {
        let entry = form.to_query()?;
        let original = form.original.as_deref();
        let duplicate = selections.iter().any(|existing| {
            let same_as_original =
                original.is_some_and(|orig| existing.name.eq_ignore_ascii_case(orig));
            !same_as_original && existing.name.eq_ignore_ascii_case(&entry.name)
        });
        if duplicate {
            return Err(format!("A selector named '{}' already exists.", entry.name));
        }

        if let Some(orig) = original {
            if let Some(slot) = selections
                .iter_mut()
                .find(|existing| existing.name.eq_ignore_ascii_case(orig))
            {
                *slot = entry.clone();
            } else {
                selections.push(entry.clone());
            }
        } else {
            selections.push(entry.clone());
        }
        self.message = Some(format!("Selector '{}' saved.", entry.name));
        Ok(entry)
    }

    /// Remove em dois cliques: primeiro arma a confirmação; segundo efetiva e devolve `true`.
    pub fn tap_remove(&mut self, selections: &mut Vec<SelectionQuery>, name: &str) -> bool {
        if self.confirming_remove.as_deref() == Some(name) {
            selections.retain(|entry| !entry.name.eq_ignore_ascii_case(name));
            self.confirming_remove = None;
            self.message = Some(format!("Selector '{name}' removed."));
            return true;
        }
        self.confirming_remove = Some(name.to_string());
        false
    }

    /// Aplica resultados de descoberta e teste vindos do worker.
    pub fn apply(&mut self, result: &JobResult) {
        match result {
            JobResult::Databases {
                server, databases, ..
            } => {
                let state = match databases {
                    Ok(catalog) => Discovery::Ready(query::usable_names(catalog)),
                    Err(error) => Discovery::Failed(error.clone()),
                };
                self.discovered.insert(server.clone(), state);
            }
            JobResult::SelectionTested { name, outcome } => {
                self.test_result = Some(match outcome {
                    Ok(outcome) => format!("'{name}' — {}", outcome.summary()),
                    Err(error) => format!("'{name}' failed: {error}"),
                });
            }
            _ => {}
        }
    }
}

/// View GPUI para o cadastro de queries de seleção.
pub struct SelectorsView {
    model: Entity<AppModel>,
    state: SelectorsState,
    form: Option<SelectorForm>,
    name_input: Entity<InputState>,
    database_input: Entity<InputState>,
    sql_editor: Entity<EditorState>,
    last_seen_revision: u64,
    _observer: gpui::Subscription,
}

impl SelectorsView {
    /// Cria a view ligada ao [`AppModel`].
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Selector name"));
        let database_input = cx.new(|cx| InputState::new(window, cx).placeholder("Database"));
        let sql_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .default_value("")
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
                    this.state.apply(&result);
                }
                cx.notify();
            }
        });

        Self {
            model,
            state: SelectorsState::default(),
            form: None,
            name_input,
            database_input,
            sql_editor,
            last_seen_revision,
            _observer: observer,
        }
    }

    /// Indica se há rascunho de formulário aberto.
    pub fn has_form(&self) -> bool {
        self.form.is_some()
    }

    fn load_form_into_inputs(
        &mut self,
        form: SelectorForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.name_input.update(cx, |input, cx| {
            input.set_value(form.name.clone(), window, cx);
        });
        self.database_input.update(cx, |input, cx| {
            input.set_value(form.database.clone(), window, cx);
        });
        self.sql_editor.update(cx, |editor, cx| {
            editor.set_value(form.sql.clone(), window, cx);
        });
        self.form = Some(form);
    }

    fn sync_form_from_inputs(&mut self, cx: &Context<Self>) {
        if let Some(form) = self.form.as_mut() {
            form.name = self.name_input.read(cx).value().to_string();
            form.database = self.database_input.read(cx).value().to_string();
            form.sql = self.sql_editor.read(cx).value().to_string();
        }
    }

    /// Desenha a coluna lateral com a lista de seletores.
    pub fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (selections, servers) = {
            let model = self.model.read(cx);
            (model.prefs.selections.clone(), model.servers.clone())
        };
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let warning = theme::warning_color(cx);
        let card_bg = cx.theme().background;

        let mut list = div()
            .id("gpui-selectors-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();

        for (index, entry) in selections.iter().enumerate() {
            let missing = selection::missing_source(entry, &servers);
            let removing = self.state.confirming_remove.as_deref() == Some(entry.name.as_str());
            let entry_for_edit = entry.clone();
            let entry_for_test = entry.clone();
            let name_for_remove = entry.name.clone();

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
                            .child(SharedString::from(entry.name.clone())),
                    )
                    .child(match missing {
                        Some(name) => div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(warning)
                            .child(icon(AppIcon::Warning))
                            .child(format!("source server '{name}' is gone"))
                            .into_any_element(),
                        None => div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} · {}", entry.server, entry.database))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(("sel-edit", index))
                                    .outline()
                                    .compact()
                                    .label("Edit")
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.state.confirming_remove = None;
                                        this.state.test_result = None;
                                        this.load_form_into_inputs(
                                            SelectorForm::edit(&entry_for_edit),
                                            window,
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("sel-test", index))
                                    .outline()
                                    .compact()
                                    .label("Test")
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.model.update(cx, |model, cx| {
                                            model.dispatch(
                                                Request::TestSelection(entry_for_test.clone()),
                                                cx,
                                            );
                                        });
                                    })),
                            )
                            .child(
                                Button::new(("sel-remove", index))
                                    .outline()
                                    .compact()
                                    .when(removing, |b| b.danger())
                                    .label(if removing { "Confirm remove" } else { "Remove" })
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        let removed = this.model.update(cx, |model, cx| {
                                            let did_remove = this.state.tap_remove(
                                                &mut model.prefs.selections,
                                                &name_for_remove,
                                            );
                                            if did_remove {
                                                model.dispatch(Request::SaveSelections, cx);
                                            }
                                            did_remove
                                        });
                                        let _ = removed;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Button::new("sel-add")
                    .primary()
                    .compact()
                    .label("Add query")
                    .on_click(cx.listener(|this, _event, window, cx| {
                        let servers = this.model.read(cx).servers_snapshot();
                        this.state.confirming_remove = None;
                        this.state.test_result = None;
                        this.load_form_into_inputs(SelectorForm::new(&servers), window, cx);
                        cx.notify();
                    })),
            )
            .when_some(self.state.message.clone(), |this, message| {
                this.child(div().text_xs().text_color(muted).child(message))
            })
            .child(list)
    }

    /// Desenha o painel principal com o formulário de edição e resultado do último teste.
    pub fn render_main(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.model.read(cx).servers_snapshot();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let warning = theme::warning_color(cx);

        let Some(form) = self.form.clone() else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Pick a selector in the list, or add a new one."),
                )
                .when_some(self.state.test_result.clone(), |this, result| {
                    this.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .text_xs()
                            .child(result),
                    )
                })
                .into_any_element();
        };

        let discovery = self.state.discovered.get(&form.server).cloned();
        let loading = matches!(discovery, Some(Discovery::Loading));
        let ready_dbs = match &discovery {
            Some(Discovery::Ready(dbs)) => dbs.clone(),
            _ => Vec::new(),
        };

        let mut server_buttons = div().flex().flex_wrap().gap_1();
        for (index, server) in servers.iter().enumerate() {
            let active = server.name == form.server;
            let name = server.name.clone();
            let button = Button::new(("sel-srv", index))
                .compact()
                .label(server.name.clone())
                .on_click(cx.listener(move |this, _event, window, cx| {
                    this.sync_form_from_inputs(cx);
                    let changed = this
                        .form
                        .as_mut()
                        .is_some_and(|draft| draft.choose_server(&name));
                    if changed {
                        this.database_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        if !this.state.discovered.contains_key(&name) {
                            this.state
                                .discovered
                                .insert(name.clone(), Discovery::Loading);
                            this.model.update(cx, |model, cx| {
                                model.dispatch(
                                    Request::DiscoverDatabases {
                                        servers: Some(vec![name.clone()]),
                                    },
                                    cx,
                                );
                            });
                        }
                    }
                    cx.notify();
                }));
            server_buttons = server_buttons.child(if active {
                button.primary()
            } else {
                button.outline()
            });
        }

        let mut db_chips = div().flex().flex_wrap().gap_1();
        for (index, db) in ready_dbs.iter().take(24).enumerate() {
            let db_name = db.clone();
            db_chips = db_chips.child(
                Button::new(("sel-db-chip", index))
                    .outline()
                    .compact()
                    .label(db.clone())
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.database_input.update(cx, |input, cx| {
                            input.set_value(db_name.clone(), window, cx);
                        });
                        if let Some(draft) = this.form.as_mut() {
                            draft.database = db_name.clone();
                        }
                        cx.notify();
                    })),
            );
        }

        let server_for_refresh = form.server.clone();
        div()
            .id("gpui-selector-form-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(div().text_base().child(if form.original.is_some() {
                "Edit query"
            } else {
                "New query"
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("Name"))
                    .child(Input::new(&self.name_input).small()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("Reads from"))
                    .child(server_buttons)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.database_input).small()),
                            )
                            .child(
                                Button::new("sel-discover-dbs")
                                    .outline()
                                    .compact()
                                    .disabled(server_for_refresh.is_empty() || loading)
                                    .icon(icon(AppIcon::Refresh))
                                    .tooltip("List the databases of this server")
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.state
                                            .discovered
                                            .insert(server_for_refresh.clone(), Discovery::Loading);
                                        this.model.update(cx, |model, cx| {
                                            model.dispatch(
                                                Request::DiscoverDatabases {
                                                    servers: Some(vec![server_for_refresh.clone()]),
                                                },
                                                cx,
                                            );
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(!ready_dbs.is_empty(), |this| this.child(db_chips))
                    .when_some(discovery, |this, state| match state {
                        Discovery::Failed(error) => this.child(
                            div()
                                .text_xs()
                                .text_color(warning)
                                .child(format!("Could not list the databases: {error}")),
                        ),
                        Discovery::Ready(dbs) if !dbs.is_empty() => this.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{} database(s) available.", dbs.len())),
                        ),
                        _ => this,
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("SQL"))
                    .child(Editor::new(&self.sql_editor).h(px(220.))),
            )
            .when_some(form.error, |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .when_some(self.state.test_result.clone(), |this, result| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .child(result),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("sel-save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.sync_form_from_inputs(cx);
                                let Some(mut form) = this.form.take() else {
                                    return;
                                };
                                let saved = this.model.update(cx, |model, cx| {
                                    let res =
                                        this.state.save_form(&mut model.prefs.selections, &form);
                                    if res.is_ok() {
                                        model.dispatch(Request::SaveSelections, cx);
                                    }
                                    res
                                });
                                if let Err(error) = saved {
                                    form.error = Some(error);
                                    this.form = Some(form);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("sel-form-test")
                            .outline()
                            .label("Test")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.sync_form_from_inputs(cx);
                                if let Some(form) = this.form.as_mut() {
                                    match form.to_query() {
                                        Ok(query) => {
                                            form.error = None;
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(Request::TestSelection(query), cx);
                                            });
                                        }
                                        Err(error) => form.error = Some(error),
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("sel-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.form = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SelectorsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_main(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            host: "127.0.0.1".to_string(),
            port: 5432,
            ..ServerConfigEntry::default()
        }
    }

    /// Trocar o servidor descarta o banco antigo e a validação exige todos os campos.
    #[test]
    fn selector_form_validates_and_clears_database_on_server_change() {
        let servers = vec![server("A"), server("B")];
        let mut form = SelectorForm::new(&servers);
        form.name = "Prod".to_string();
        form.database = "config".to_string();
        form.sql = "SELECT host, database FROM tenants".to_string();

        assert!(form.choose_server("B"));
        assert!(form.database.is_empty());
        assert!(form.to_query().is_err());

        form.database = "cfg_b".to_string();
        let entry = form.to_query().expect("válido");
        assert_eq!(entry.server, "B");
        assert_eq!(entry.database, "cfg_b");
    }

    /// Salvar recusa nomes duplicados e remoção exige dois cliques.
    #[test]
    fn selector_save_rejects_duplicate_and_two_tap_removes() {
        let mut state = SelectorsState::default();
        let mut list = vec![SelectionQuery {
            name: "Prod".to_string(),
            server: "A".to_string(),
            database: "cfg".to_string(),
            sql: "SELECT 1".to_string(),
        }];
        let dup = SelectorForm {
            original: None,
            name: "prod".to_string(),
            server: "A".to_string(),
            database: "cfg".to_string(),
            sql: "SELECT 2".to_string(),
            error: None,
        };
        assert!(state.save_form(&mut list, &dup).is_err());

        assert!(!state.tap_remove(&mut list, "Prod"));
        assert_eq!(list.len(), 1);
        assert!(state.tap_remove(&mut list, "Prod"));
        assert!(list.is_empty());
    }
}

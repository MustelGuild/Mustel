//! Painel lateral **AI Generate SQL** no backend GPUI.
//!
//! Reutiliza [`AiChat`] e nunca executa automaticamente o SQL gerado (`IF-247`): o usuário revisa
//! o texto no transcript e clica em **Insert in editor** / **Replace editor text**.

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};
use mustel_core::config::paths::ai_session_path;
use mustel_core::usecases::ai::Role;
use mustel_core::usecases::ai_session;

use crate::request::{JobResult, Request};
use crate::state::ai_chat::{AiChat, Turn};
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::theme;
use crate::ui_gpui::widgets::search_combo::{
    ComboAction, ComboItem, SearchComboModel, SearchComboView,
};

/// View GPUI do painel de geração de SQL por IA.
pub struct AiPanelView {
    model: Entity<AppModel>,
    /// Estado puro da conversa e do contexto pinado.
    pub chat: AiChat,
    server_combo: Entity<SearchComboView>,
    database_combo: Entity<SearchComboView>,
    profile_combo: Entity<SearchComboView>,
    prompt_input: Entity<TextareaState>,
    editor_has_text: bool,
    last_result_revision: u64,
    _subscriptions: Vec<Subscription>,
}

impl AiPanelView {
    /// Cria o painel carregando a sessão persistida em disco, se existir.
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (servers, profiles, last_result_revision) = {
            let m = model.read(cx);
            (
                m.servers.clone(),
                m.prefs.ai.profiles.clone(),
                m.result_revision,
            )
        };
        let session = ai_session_path()
            .map(|path| ai_session::load(&path))
            .unwrap_or_default();
        let mut chat = AiChat::from_session(session, &profiles);
        if chat.selected_server.is_empty()
            && let Some(first) = servers.first()
        {
            chat.selected_server.clone_from(&first.name);
        }
        let open_from_session = chat.open;
        if open_from_session {
            model.update(cx, |m, _cx| {
                m.ai_open = true;
            });
        }

        let weak_server = cx.weak_entity();
        let server_combo = cx.new(|cx| {
            SearchComboView::new(
                "ai-panel-server",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = weak_server.update(cx, |this, cx| {
                            if let Some(server) = this.model.read(cx).servers.get(index) {
                                this.chat.selected_server.clone_from(&server.name);
                                this.chat.selected_database.clear();
                                this.chat.alert_dismissed = false;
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

        let weak_db = cx.weak_entity();
        let database_combo = cx.new(|cx| {
            SearchComboView::new(
                "ai-panel-database",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = weak_db.update(cx, |this, cx| {
                            let dbs = this.available_databases(cx);
                            if let Some(db) = dbs.get(index) {
                                this.chat.selected_database.clone_from(db);
                                this.chat.alert_dismissed = false;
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

        let weak_profile = cx.weak_entity();
        let profile_combo = cx.new(|cx| {
            SearchComboView::new(
                "ai-panel-profile",
                "(none)",
                SearchComboModel::new(Vec::new(), false),
                move |action, _window, cx| {
                    if let ComboAction::Selected(index) = action {
                        let _ = weak_profile.update(cx, |this, cx| {
                            if let Some(profile) = this.model.read(cx).prefs.ai.profiles.get(index)
                            {
                                this.chat.selected_profile.clone_from(&profile.id);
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

        let prompt_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What do you need?")
                .auto_grow(2, 6)
        });
        let prompt_sub = cx.subscribe(&prompt_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.chat.input = input.read(cx).value().to_string();
            }
        });

        let mut view = Self {
            model,
            chat,
            server_combo,
            database_combo,
            profile_combo,
            prompt_input,
            editor_has_text: false,
            last_result_revision,
            _subscriptions: vec![prompt_sub],
        };
        view.sync_combos(cx);
        view
    }

    /// Informa se o editor principal possui texto (ajusta o rótulo `Replace editor text`).
    pub fn set_editor_has_text(&mut self, has_text: bool) {
        self.editor_has_text = has_text;
    }

    /// Sincroniza estado, perfil ativo e resultados de IA vindos do [`AppModel`].
    pub fn sync_from_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ai_open, rev, last, servers, profiles) = {
            let m = self.model.read(cx);
            (
                m.ai_open,
                m.result_revision,
                m.last_result.clone(),
                m.servers.clone(),
                m.prefs.ai.profiles.clone(),
            )
        };

        if self.chat.open != ai_open {
            self.chat.open = ai_open;
            self.persist_session();
        }

        if self.chat.selected_server.is_empty()
            && let Some(first) = servers.first()
        {
            self.chat.selected_server.clone_from(&first.name);
        }

        if !profiles
            .iter()
            .any(|profile| profile.id == self.chat.selected_profile)
        {
            self.chat.selected_profile = profiles
                .first()
                .map(|profile| profile.id.clone())
                .unwrap_or_default();
        }

        if rev != self.last_result_revision {
            self.last_result_revision = rev;
            if let Some(result) = last {
                match result {
                    JobResult::Ddl { result: Ok(ddl) } => {
                        self.chat.apply_ddl(ddl);
                        self.persist_session();
                    }
                    JobResult::SqlGenerated { result: Ok(sql) } => {
                        self.chat.apply_reply(sql);
                        self.prompt_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                        });
                        self.persist_session();
                    }
                    JobResult::Ddl { result: Err(error) }
                    | JobResult::SqlGenerated { result: Err(error) } => {
                        self.chat.apply_error(error);
                    }
                    _ => {}
                }
            }
        }

        self.sync_combos(cx);
    }

    fn available_databases(&self, cx: &Context<Self>) -> Vec<String> {
        let m = self.model.read(cx);
        let configured: &[String] = m
            .servers
            .iter()
            .find(|server| server.name == self.chat.selected_server)
            .map(|server| server.databases.as_slice())
            .unwrap_or(&[]);
        m.reference.choices(&self.chat.selected_server, configured)
    }

    fn sync_combos(&mut self, cx: &mut Context<Self>) {
        let (servers, profiles) = {
            let m = self.model.read(cx);
            (m.servers.clone(), m.prefs.ai.profiles.clone())
        };
        let databases = self.available_databases(cx);
        if !databases.contains(&self.chat.selected_database) {
            self.chat.selected_database = databases.first().cloned().unwrap_or_default();
        }

        let server_items: Vec<ComboItem> = servers
            .iter()
            .map(|server| {
                ComboItem::new(
                    server.name.clone(),
                    server.name == self.chat.selected_server,
                )
            })
            .collect();
        self.server_combo.update(cx, |combo, cx| {
            combo.sync(self.chat.selected_server.clone(), server_items);
            cx.notify();
        });

        let db_items: Vec<ComboItem> = databases
            .iter()
            .map(|db| ComboItem::new(db.clone(), *db == self.chat.selected_database))
            .collect();
        self.database_combo.update(cx, |combo, cx| {
            combo.sync(self.chat.selected_database.clone(), db_items);
            cx.notify();
        });

        let profile_label = profiles
            .iter()
            .find(|profile| profile.id == self.chat.selected_profile)
            .map(|profile| profile.name.clone())
            .unwrap_or_default();
        let profile_items: Vec<ComboItem> = profiles
            .iter()
            .map(|profile| {
                ComboItem::new(
                    profile.name.clone(),
                    profile.id == self.chat.selected_profile,
                )
            })
            .collect();
        self.profile_combo.update(cx, |combo, cx| {
            combo.sync(profile_label, profile_items);
            cx.notify();
        });
    }

    fn persist_session(&mut self) {
        self.chat.session.panel_open = self.chat.open;
        if let Some(path) = ai_session_path() {
            let _ = ai_session::save(&path, &self.chat.session);
        }
    }
}

impl Render for AiPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (profiles_empty, running_label) = {
            let m = self.model.read(cx);
            (
                m.prefs.ai.profiles.is_empty(),
                m.running.as_ref().map(|job| job.label.clone()),
            )
        };
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let panel_bg = cx.theme().muted;
        let card_bg = cx.theme().background;
        let warning = theme::warning_color(cx);
        let danger = theme::danger_color(cx);
        let mono_font = cx.theme().mono_font_family.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb_2()
            .border_b_1()
            .border_color(border)
            .child(div().text_sm().child("AI Generate SQL"))
            .child(
                Button::new("ai-panel-hide")
                    .ghost()
                    .compact()
                    .icon(icon(AppIcon::Sparkles))
                    .tooltip("Hide the AI panel (Ctrl+I)")
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.model.update(cx, |model, cx| {
                            model.dispatch(Request::ToggleAiPanel, cx);
                        });
                    })),
            );

        if profiles_empty {
            return div()
                .w(px(360.))
                .h_full()
                .flex_shrink_0()
                .border_l_1()
                .border_color(border)
                .bg(panel_bg)
                .p_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(header)
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("No AI profile configured yet."),
                )
                .child(
                    Button::new("ai-panel-open-settings")
                        .outline()
                        .label("Open Settings")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.model.update(cx, |model, cx| {
                                model.dispatch(Request::OpenSettings, cx);
                            });
                        })),
                )
                .into_any_element();
        }

        let ddl_status = match &self.chat.ddl {
            Some(ddl) => {
                let size_kb = ddl.text.len() / 1024;
                let date = ddl.dumped_at.get(..10).unwrap_or(&ddl.dumped_at);
                format!("DDL {size_kb} KB · {date}")
            }
            None => "No schema loaded".to_string(),
        };
        let ddl_large_msg = self
            .chat
            .ddl
            .as_ref()
            .filter(|_| self.chat.ddl_is_large)
            .map(|ddl| {
                let size_kb = ddl.text.len() / 1024;
                format!(
                    "Large schema ({size_kb} KB): the whole schema is sent with every message, so the provider may refuse it for context size."
                )
            });
        let needs_load_btn = self.chat.ddl.is_none() && !self.chat.selected_database.is_empty();
        let shows_alert = self.chat.shows_context_alert();
        let alert_text = format!(
            "This conversation uses {} / {}. You selected {} / {}.",
            self.chat.session.server,
            self.chat.session.database,
            self.chat.selected_server,
            self.chat.selected_database
        );
        let sending = self.chat.turn == Turn::Sending;
        let other_job = (!sending).then_some(running_label).flatten();
        let error_msg = self.chat.error.clone();
        let insert_label = if self.editor_has_text {
            "Replace editor text"
        } else {
            "Insert in editor"
        };

        let mut transcript = div()
            .id("ai-transcript")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .pr_1();

        for (index, message) in self.chat.session.messages.iter().enumerate() {
            match message.role {
                Role::User => {
                    transcript = transcript.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(card_bg)
                            .border_1()
                            .border_color(border)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("You"))
                            .child(div().text_xs().child(message.content.clone())),
                    );
                }
                Role::Assistant => {
                    let sql_for_insert = message.content.clone();
                    let sql_for_copy = message.content.clone();
                    transcript = transcript.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(card_bg)
                            .border_1()
                            .border_color(border)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_xs()
                                    .child(message.content.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new(("ai-insert", index))
                                            .outline()
                                            .compact()
                                            .icon(icon(AppIcon::Check))
                                            .label(insert_label)
                                            .on_click(cx.listener(
                                                move |this, _event, _window, cx| {
                                                    this.model.update(cx, |model, cx| {
                                                        model.dispatch(
                                                            Request::InsertEditorText(
                                                                sql_for_insert.clone(),
                                                            ),
                                                            cx,
                                                        );
                                                    });
                                                },
                                            )),
                                    )
                                    .child(
                                        Button::new(("ai-copy", index))
                                            .ghost()
                                            .compact()
                                            .icon(icon(AppIcon::Copy))
                                            .tooltip("Copy this SQL")
                                            .on_click(move |_event, _window, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    sql_for_copy.clone(),
                                                ));
                                            }),
                                    ),
                            ),
                    );
                }
                Role::System => {}
            }
        }

        div()
            .w(px(360.))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(border)
            .bg(panel_bg)
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(context_row("Server", self.server_combo.clone(), muted))
                    .child(context_row("Database", self.database_combo.clone(), muted))
                    .child(context_row("Profile", self.profile_combo.clone(), muted)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_xs().text_color(muted).child(ddl_status))
                    .child(
                        Button::new("ai-refresh-ddl")
                            .ghost()
                            .compact()
                            .icon(icon(AppIcon::Refresh))
                            .disabled(self.chat.selected_database.is_empty())
                            .tooltip("Download the schema again")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let server = this.chat.selected_server.clone();
                                let database = this.chat.selected_database.clone();
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(
                                        Request::LoadDdl {
                                            server,
                                            database,
                                            refresh: true,
                                        },
                                        cx,
                                    );
                                });
                            })),
                    ),
            )
            .when_some(ddl_large_msg, |this, message| {
                this.child(div().text_xs().text_color(warning).child(message))
            })
            .when(needs_load_btn, |this| {
                this.child(
                    Button::new("ai-load-ddl")
                        .outline()
                        .compact()
                        .label("Load schema")
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            let server = this.chat.selected_server.clone();
                            let database = this.chat.selected_database.clone();
                            this.model.update(cx, |model, cx| {
                                model.dispatch(
                                    Request::LoadDdl {
                                        server,
                                        database,
                                        refresh: false,
                                    },
                                    cx,
                                );
                            });
                        })),
                )
            })
            .when(shows_alert, |this| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(warning)
                        .bg(card_bg)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(div().text_xs().text_color(warning).child(alert_text))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("ai-new-session")
                                        .outline()
                                        .compact()
                                        .label("Start new session")
                                        .on_click(cx.listener(|this, _event, window, cx| {
                                            this.chat.start_new_session();
                                            this.prompt_input.update(cx, |input, cx| {
                                                input.set_value("", window, cx);
                                            });
                                            this.persist_session();
                                            let server = this.chat.selected_server.clone();
                                            let database = this.chat.selected_database.clone();
                                            if !database.is_empty() {
                                                this.model.update(cx, |model, cx| {
                                                    model.dispatch(
                                                        Request::LoadDdl {
                                                            server,
                                                            database,
                                                            refresh: false,
                                                        },
                                                        cx,
                                                    );
                                                });
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("ai-keep-talking")
                                        .ghost()
                                        .compact()
                                        .label("Keep talking")
                                        .on_click(cx.listener(|this, _event, _window, cx| {
                                            this.chat.keep_talking();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Textarea::new(&self.prompt_input).small().disabled(sending))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("ai-send")
                                    .primary()
                                    .compact()
                                    .disabled(sending || other_job.is_some())
                                    .label("Send")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.chat.input =
                                            this.prompt_input.read(cx).value().to_string();
                                        if let Some(request) = this.chat.ask() {
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(request, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(sending, |this| {
                                this.child(Spinner::new().small()).child(
                                    Button::new("ai-cancel")
                                        .outline()
                                        .compact()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _event, _window, cx| {
                                            this.chat.turn = Turn::Idle;
                                            this.model.update(cx, |model, cx| {
                                                model.dispatch(Request::CancelJob, cx);
                                            });
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when_some(error_msg, |this, message| {
                this.child(div().text_xs().text_color(danger).child(message))
            })
            .when_some(other_job, |this, label| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("Another job is running: {label}")),
                )
            })
            .child(transcript)
            .into_any_element()
    }
}

fn context_row(
    label: &'static str,
    field: impl IntoElement,
    muted: gpui::Hsla,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(64.)).text_xs().text_color(muted).child(label))
        .child(div().flex_1().min_w_0().child(field))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mustel_core::usecases::ddl::Ddl;

    fn sample_chat() -> AiChat {
        let mut chat = AiChat {
            open: true,
            selected_server: "local".to_string(),
            selected_database: "app".to_string(),
            selected_profile: "default".to_string(),
            ..AiChat::default()
        };
        chat.apply_ddl(Ddl {
            text: "CREATE TABLE orders (id int);".to_string(),
            dumped_at: "2026-12-24T12:00:00Z".to_string(),
        });
        chat
    }

    /// Gerar SQL pela IA emite apenas `Request::GenerateSql`, nunca `Request::RunQuery`,
    /// e mantém o contexto pinado ao trocar o combo.
    /// CONTRACT: IF-247
    #[test]
    fn ai_panel_generate_never_executes_sql_and_pins_context() {
        let mut chat = sample_chat();
        chat.input = "list recent orders".to_string();
        let request = chat.ask().expect("deve emitir GenerateSql");
        assert!(matches!(request, Request::GenerateSql { .. }));
        assert!(!matches!(request, Request::RunQuery { .. }));

        chat.apply_reply("SELECT * FROM orders;".to_string());
        chat.selected_database = "analytics".to_string();
        assert!(chat.shows_context_alert());
        assert_eq!(chat.session.database, "app");
    }

    /// Falha da IA retorna para `Idle` mantendo o histórico intacto.
    #[test]
    fn ai_panel_error_preserves_transcript() {
        let mut chat = sample_chat();
        chat.input = "count users".to_string();
        let _ = chat.ask();
        chat.apply_error("timeout".to_string());

        assert_eq!(chat.turn, Turn::Idle);
        assert_eq!(chat.error.as_deref(), Some("timeout"));
        assert_eq!(chat.session.messages.len(), 1);
    }
}

//! Editor SQL nativo baseado no `Editor` (`tree-sitter-sql`) do `gpui-component` com
//! autocompletar ligado a [`crate::state::completion_core`].

use std::rc::Rc;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{CompletionProvider, Editor, EditorState, InputEvent, Rope};
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, CompletionTriggerKind};
use mustel_core::usecases::schema::Schema;

use crate::state::completion_core::{self, CompletionInput};

/// Referência compartilhada ao esquema de autocomplete carregado para o editor.
pub type SharedSchema = Arc<RwLock<Option<Arc<Schema>>>>;

/// Provedor de sugestões SQL que adapta [`completion_core`] para o `Editor` do `gpui-component`.
pub struct SqlCompletionProvider {
    schema: SharedSchema,
}

impl SqlCompletionProvider {
    /// Cria o provedor apontando para o cache compartilhado do esquema.
    pub fn new(schema: SharedSchema) -> Self {
        Self { schema }
    }

    /// Converte as sugestões do motor puro em itens LSP para o cursor em bytes.
    /// CONTRACT: IF-210
    pub fn build_items(
        sql: &str,
        offset_bytes: usize,
        force: bool,
        schema: Option<&Schema>,
    ) -> Vec<CompletionItem> {
        let Some(schema) = schema else {
            return Vec::new();
        };
        let input = CompletionInput::from_byte_offset(sql, offset_bytes);
        if !completion_core::wants_suggestions(&input, force) {
            return Vec::new();
        }
        completion_core::suggestions(&input, schema)
            .into_iter()
            .map(|item| CompletionItem {
                label: item.insert.clone(),
                insert_text: Some(item.insert.clone()),
                filter_text: Some(item.insert),
                detail: item.detail,
                ..Default::default()
            })
            .collect()
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let force = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        let schema = self.schema.read().ok().and_then(|guard| guard.clone());
        let sql = text.to_string();
        let items = Self::build_items(&sql, offset, force, schema.as_deref());
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, _cx: &mut App) -> bool {
        if new_text.is_empty() {
            return false;
        }
        let has_schema = self.schema.read().ok().is_some_and(|guard| guard.is_some());
        if !has_schema {
            return false;
        }
        new_text == "."
            || (new_text == " " && offset > 0)
            || new_text
                .chars()
                .all(|character| !completion_core::word_boundary(character))
    }
}

/// View reutilizável do editor SQL com realce de sintaxe e popup de autocomplete.
pub struct SqlEditorView {
    editor_state: Entity<EditorState>,
    schema: SharedSchema,
    sql: String,
    on_change: Rc<dyn Fn(String, &mut Window, &mut App) + 'static>,
    _subscription: Subscription,
}

impl SqlEditorView {
    /// Cria o editor SQL já conectado ao [`SqlCompletionProvider`].
    pub fn new(
        initial_sql: impl Into<String>,
        on_change: impl Fn(String, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sql = initial_sql.into();
        let schema: SharedSchema = Arc::new(RwLock::new(None));
        let provider_schema = Arc::clone(&schema);

        let editor_state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .default_value(initial_sql.clone());
            state.lsp_mut().completion_provider =
                Some(Rc::new(SqlCompletionProvider::new(provider_schema)));
            state.lsp_mut().completion_menu.max_width = px(420.);
            state
        });

        let subscription = cx.subscribe_in(
            &editor_state,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let next = state.read(cx).value().to_string();
                    if next != this.sql {
                        this.sql.clone_from(&next);
                        let callback = Rc::clone(&this.on_change);
                        window.defer(cx, move |window, cx| callback(next, window, cx));
                    }
                }
            },
        );

        Self {
            editor_state,
            schema,
            sql: initial_sql,
            on_change: Rc::new(on_change),
            _subscription: subscription,
        }
    }

    /// Substitui todo o conteúdo do editor (ex.: query salva ou inserção vinda da IA).
    pub fn set_sql(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.sql == sql {
            return;
        }
        self.sql.clone_from(&sql);
        self.editor_state.update(cx, |state, cx| {
            state.set_value(sql, window, cx);
        });
        cx.notify();
    }

    /// Atualiza o esquema usado pelo provedor de autocomplete.
    pub fn set_schema(&self, schema: Option<Arc<Schema>>) {
        if let Ok(mut guard) = self.schema.write() {
            *guard = schema;
        }
    }

    /// Texto SQL atual do editor.
    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// Acesso à entidade interna [`EditorState`] (para foco/testes).
    pub fn editor_state(&self) -> &Entity<EditorState> {
        &self.editor_state
    }
}

impl Render for SqlEditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let bg = cx.theme().background;

        div()
            .size_full()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .overflow_hidden()
            .child(Editor::new(&self.editor_state).h_full().w_full())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mustel_core::usecases::schema::{Column, Function, RelationKind, Table};

    fn sample_schema() -> Schema {
        Schema {
            tables: vec![Table {
                schema: "public".to_string(),
                name: "customers".to_string(),
                kind: RelationKind::Table,
                columns: vec![
                    Column {
                        name: "id".to_string(),
                        type_name: "integer".to_string(),
                    },
                    Column {
                        name: "email".to_string(),
                        type_name: "text".to_string(),
                    },
                ],
            }],
            functions: vec![Function {
                schema: "public".to_string(),
                name: "count_active".to_string(),
                arguments: Some("text".to_string()),
            }],
        }
    }

    /// O provedor devolve tabelas/colunas conforme o cursor, respeita `force` e ignora strings.
    /// CONTRACT: IF-210
    #[test]
    fn provider_suggests_tables_and_columns_from_schema() {
        let schema = sample_schema();

        // Sem esquema carregado não sugere nada.
        assert!(SqlCompletionProvider::build_items("SELECT * FROM ", 14, true, None).is_empty());

        // Editor vazio só abre quando invocado explicitamente (Ctrl+Space).
        assert!(SqlCompletionProvider::build_items("", 0, false, Some(&schema)).is_empty());
        assert!(!SqlCompletionProvider::build_items("", 0, true, Some(&schema)).is_empty());

        // Após `FROM ` e ao digitar prefixo de tabela, devolve `customers`.
        let after_from =
            SqlCompletionProvider::build_items("SELECT * FROM ", 14, false, Some(&schema));
        assert!(
            after_from
                .iter()
                .any(|item| item.label.contains("customers")),
            "esperava tabela customers após FROM: {after_from:?}"
        );

        let prefix =
            SqlCompletionProvider::build_items("SELECT * FROM cus", 17, false, Some(&schema));
        assert!(
            prefix.iter().any(|item| item.label.contains("customers")),
            "esperava tabela customers para prefixo cus: {prefix:?}"
        );

        // Coluna após `SELECT c.` com alias `customers c`.
        let cols = SqlCompletionProvider::build_items(
            "SELECT c. FROM customers c",
            9,
            false,
            Some(&schema),
        );
        assert!(
            cols.iter().any(|item| item.label == "email"),
            "esperava coluna email: {cols:?}"
        );

        // Dentro de literal string não deve sugerir nada automaticamente.
        let in_string = SqlCompletionProvider::build_items("SELECT 'cus", 11, false, Some(&schema));
        assert!(
            in_string.is_empty(),
            "não deve sugerir dentro de literal string: {in_string:?}"
        );
    }
}

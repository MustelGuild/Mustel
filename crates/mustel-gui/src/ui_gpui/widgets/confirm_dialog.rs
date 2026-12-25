//! Diálogo de confirmação de query destrutiva e alerta bloqueante do modo somente leitura.

use gpui::{App, ParentElement as _, Styled as _, Window, div};
use gpui_component::button::ButtonVariant;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use mustel_core::query::analyzer::{self, QueryType};

use crate::request::Request;
use crate::ui_gpui::icons::{AppIcon, icon};

/// Tamanho máximo do trecho SQL exibido no diálogo.
const PREVIEW_LIMIT: usize = 320;

/// Tipo de alerta exibido antes da execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationKind {
    /// Modo somente leitura desligado: permite confirmar ou cancelar.
    Destructive,
    /// Modo somente leitura ligado: bloqueia a execução sem botão de confirmar.
    ReadOnly,
}

/// Dados necessários para abrir o diálogo de confirmação/bloqueio.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmationSpec {
    /// Modo do diálogo.
    pub kind: ConfirmationKind,
    /// Operação detectada (`DELETE`, `UPDATE`, `DROP`, ...).
    pub description: String,
    /// Quantidade de servidores atingidos.
    pub servers: usize,
    /// Quantidade de bancos atingidos.
    pub databases: usize,
    /// Trecho resumido da consulta.
    pub preview: String,
    /// Pedido a disparar caso o usuário confirme (`None` no modo somente leitura).
    pub request: Option<Request>,
}

impl ConfirmationSpec {
    /// Analisa o SQL e devolve `Some` quando a consulta é destrutiva (confirmar ou bloquear).
    /// CONTRACT: IF-271
    pub fn for_query(
        sql: &str,
        servers: usize,
        databases: usize,
        read_only: bool,
        request: Request,
    ) -> Option<Self> {
        if analyzer::analyze(sql) != QueryType::Destructive {
            return None;
        }

        let description = analyzer::description(sql);
        let preview = preview_sql(sql);
        let (kind, pending) = if read_only {
            (ConfirmationKind::ReadOnly, None)
        } else {
            (ConfirmationKind::Destructive, Some(request))
        };

        Some(Self {
            kind,
            description,
            servers,
            databases,
            preview,
            request: pending,
        })
    }
}

fn preview_sql(sql: &str) -> String {
    let trimmed = sql.trim();
    let count = trimmed.chars().count();
    if count <= PREVIEW_LIMIT {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(PREVIEW_LIMIT).collect();
    format!("{prefix}...")
}

/// Abre o diálogo correspondente em cima da janela ativa.
pub fn open_confirmation_dialog(
    spec: ConfirmationSpec,
    on_confirm: impl Fn(Request, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_confirm = std::rc::Rc::new(on_confirm);
    window.open_alert_dialog(cx, move |dialog, _window, cx| {
        let preview_bg = cx.theme().muted;
        let border = cx.theme().border;
        let mono_font = cx.theme().mono_font_family.clone();
        let preview_text = spec.preview.clone();

        match spec.kind {
            ConfirmationKind::ReadOnly => dialog
                .icon(icon(AppIcon::LockClosed))
                .title("Blocked by read-only mode")
                .description(format!(
                    "Read-only mode is enabled — this {} query cannot run. Disable 'Only run read-only queries' in Settings > Query if you really intend to modify data.",
                    spec.description
                ))
                .content(move |content, _window, _cx| {
                    content.child(
                        div()
                            .mt_2()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .bg(preview_bg)
                            .font_family(mono_font.clone())
                            .text_xs()
                            .child(preview_text.clone()),
                    )
                })
                .show_cancel(false)
                .ok_text("Close"),
            ConfirmationKind::Destructive => {
                let request = spec.request.clone();
                let on_confirm = std::rc::Rc::clone(&on_confirm);
                dialog
                    .icon(icon(AppIcon::Warning))
                    .title(format!("Confirm {} query", spec.description))
                    .description(format!(
                        "This query may modify data or schema on {} server(s) and {} database(s).",
                        spec.servers, spec.databases
                    ))
                    .content(move |content, _window, _cx| {
                        content.child(
                            div()
                                .mt_2()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .bg(preview_bg)
                                .font_family(mono_font.clone())
                                .text_xs()
                                .child(preview_text.clone()),
                        )
                    })
                    .show_cancel(true)
                    .cancel_text("Cancel")
                    .ok_text("Run anyway")
                    .ok_variant(ButtonVariant::Danger)
                    .on_ok(move |_event, window, cx| {
                        if let Some(request) = request.clone() {
                            on_confirm(request, window, cx);
                        }
                        true
                    })
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> Request {
        Request::RunQuery {
            targets: vec![("local".to_string(), vec!["app".to_string()])],
            sql: "DELETE FROM orders".to_string(),
            output_directory: "/tmp".to_string(),
            read_only: false,
        }
    }

    /// Consultas de leitura não abrem diálogo.
    #[test]
    fn select_query_needs_no_confirmation() {
        let spec = ConfirmationSpec::for_query("SELECT 1", 1, 1, false, sample_request());
        assert!(spec.is_none());
    }

    /// Query destrutiva com read-only desligado pede confirmação explícita.
    /// CONTRACT: IF-271
    #[test]
    fn destructive_query_asks_for_confirmation_when_writable() {
        let spec = ConfirmationSpec::for_query("DELETE FROM orders", 2, 5, false, sample_request())
            .expect("deve abrir confirmação");
        assert_eq!(spec.kind, ConfirmationKind::Destructive);
        assert_eq!(spec.description, "DELETE");
        assert_eq!(spec.servers, 2);
        assert_eq!(spec.databases, 5);
        assert!(spec.request.is_some());
    }

    /// Query destrutiva com read-only ligado abre alerta bloqueante sem pedido de execução.
    /// CONTRACT: IF-271
    #[test]
    fn destructive_query_is_blocked_when_read_only() {
        let spec = ConfirmationSpec::for_query("DELETE FROM orders", 1, 3, true, sample_request())
            .expect("deve bloquear");
        assert_eq!(spec.kind, ConfirmationKind::ReadOnly);
        assert_eq!(spec.description, "DELETE");
        assert!(spec.request.is_none());
    }
}

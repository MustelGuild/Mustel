//! Categoria **Activity** (Settings): histórico local virtualizado, filtros e relatório anonimizado.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use mustel_core::activity::{
    AppInfo, Area, Entry, RedactContext, Redactor, Replacement, Report, Status, op_label, render,
};
use mustel_core::config::ServerConfigEntry;
use mustel_core::config::model::AiProfile;
use mustel_core::datetime::{format_utc, format_utc_compact, now_ms};

use crate::desktop;
use crate::state::about_docs;
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::theme;

/// Critérios combináveis de filtragem da lista de atividade.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityFilter {
    /// Quando `true`, mostra somente entradas com status `Error`.
    pub errors_only: bool,
    /// Filtra por área específica (`None` = todas as áreas).
    pub area: Option<Area>,
    /// Busca textual case-insensitive em operação, alvo, detalhe e erro.
    pub search: String,
}

/// Devolve os índices em ordem cronológica inversa que satisfazem `filter`.
pub fn filtered_indices(entries: &[Entry], filter: &ActivityFilter) -> Vec<usize> {
    let needle = filter.search.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, entry)| {
            if filter.errors_only && entry.status != Status::Error {
                return false;
            }
            if let Some(area) = filter.area
                && entry.area != area
            {
                return false;
            }
            if needle.is_empty() {
                return true;
            }
            entry.op.to_lowercase().contains(&needle)
                || op_label(&entry.op).to_lowercase().contains(&needle)
                || entry
                    .target
                    .as_deref()
                    .is_some_and(|text| text.to_lowercase().contains(&needle))
                || entry
                    .detail
                    .as_deref()
                    .is_some_and(|text| text.to_lowercase().contains(&needle))
                || entry
                    .error
                    .as_deref()
                    .is_some_and(|text| text.to_lowercase().contains(&needle))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Formata `detalhe · duração`, quando disponíveis.
pub fn detail_text(entry: &Entry) -> String {
    let mut detail = entry.detail.clone().unwrap_or_default();
    if let Some(duration_ms) = entry.duration_ms {
        if !detail.is_empty() {
            detail.push_str(" · ");
        }
        detail.push_str(&format!("{duration_ms} ms"));
    }
    detail
}

/// Monta o resumo textual copiado pelo botão `Copy` do painel de detalhe.
pub fn entry_summary(entry: &Entry) -> String {
    let mut summary = format!(
        "{} UTC  {}  {}  {}",
        format_utc(entry.at_ms),
        entry.area.label(),
        op_label(&entry.op),
        entry.status.label()
    );
    if let Some(target) = &entry.target {
        summary.push_str(&format!("  target: {target}"));
    }
    if let Some(error) = &entry.error {
        summary.push('\n');
        summary.push_str(error);
    }
    summary
}

/// Monta o relatório anonimizado completo a partir das entradas carregadas.
pub fn build_sanitized_report(
    entries: &[Entry],
    servers: &[ServerConfigEntry],
    profiles: &[AiProfile],
    at_ms: u64,
) -> Report {
    let home = mustel_core::activity::home_dir();
    let config = mustel_core::config::paths::config_dir();
    let redactor = Redactor::new(
        &RedactContext {
            servers,
            profiles,
            home: home.as_deref(),
            config: config.as_deref(),
        },
        entries,
    );
    render(entries, &redactor, &AppInfo::current(), at_ms)
}

/// Grava um arquivo `.log` único e privado (`0700`/`0600`) sem sobrescrever nem seguir symlink.
pub fn save_unique_report(reports_dir: &Path, text: &str, at_ms: u64) -> std::io::Result<PathBuf> {
    mustel_core::private_fs::create_dir(reports_dir)?;
    let compact = format_utc_compact(at_ms);
    for attempt in 0..100 {
        let name = if attempt == 0 {
            format!("mustel-report-{compact}.log")
        } else {
            format!("mustel-report-{compact}-{attempt}.log")
        };
        let path = reports_dir.join(name);
        match mustel_core::private_fs::write_new(&path, text.as_bytes()) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create a unique report file",
    ))
}

fn default_report_body() -> String {
    format!(
        "Mustel {} report\n\nPlease describe what you were doing and what you expected to happen:\n",
        about_docs::VERSION
    )
}

/// Áreas exibidas na barra de filtro rápido.
const AREA_FILTERS: [(Option<Area>, &str); 6] = [
    (None, "All"),
    (Some(Area::App), "App"),
    (Some(Area::Query), "Query"),
    (Some(Area::Connections), "Connections"),
    (Some(Area::Selector), "Selector"),
    (Some(Area::Ai), "AI"),
];

/// View GPUI da categoria **Activity**.
pub struct ActivityView {
    model: Entity<AppModel>,
    filter: ActivityFilter,
    search_input: Entity<InputState>,
    selected_entry: Option<usize>,
    hint: Option<String>,
    _search_sub: Subscription,
}

impl ActivityView {
    /// Cria a view ligada ao [`AppModel`].
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search activity..."));
        let search_sub = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter.search = input.read(cx).value().to_string();
                this.selected_entry = None;
                cx.notify();
            }
        });
        Self {
            model,
            filter: ActivityFilter::default(),
            search_input,
            selected_entry: None,
            hint: None,
            _search_sub: search_sub,
        }
    }

    fn open_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (entries, servers, profiles, reports_dir) = self.model.update(cx, |model, _cx| {
            model.activity.reload();
            (
                model.activity.entries().to_vec(),
                model.servers.clone(),
                model.prefs.ai.profiles.clone(),
                model.reports_dir.clone(),
            )
        });
        let report = build_sanitized_report(&entries, &servers, &profiles, now_ms());
        open_report_dialog(report, reports_dir, window, cx);
    }
}

impl Render for ActivityView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (entries, log_error) = {
            let model = self.model.read(cx);
            (
                model.activity.entries().to_vec(),
                model.activity.error().map(str::to_string),
            )
        };
        let indices = filtered_indices(&entries, &self.filter);
        let total = entries.len();
        let shown = indices.len();

        let dark = cx.theme().is_dark();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let panel_bg = cx.theme().muted;
        let selected_bg = cx.theme().list_active;
        let hover_bg = cx.theme().list_hover;
        let ok_color = theme::success_color(dark);
        let warn_color = theme::alert_color(dark);

        let mut area_bar = div().flex().flex_wrap().items_center().gap_1();
        for (area_opt, label) in AREA_FILTERS {
            let active = self.filter.area == area_opt;
            let btn = Button::new(SharedString::from(format!("act-area-{label}")))
                .compact()
                .label(label)
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.filter.area = area_opt;
                    this.selected_entry = None;
                    cx.notify();
                }));
            area_bar = area_bar.child(if active { btn.primary() } else { btn.outline() });
        }

        let toolbar = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("act-filter-all")
                                    .compact()
                                    .when(!self.filter.errors_only, |b| b.primary())
                                    .when(self.filter.errors_only, |b| b.outline())
                                    .label("All")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.filter.errors_only = false;
                                        this.selected_entry = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("act-filter-errors")
                                    .compact()
                                    .when(self.filter.errors_only, |b| b.primary())
                                    .when(!self.filter.errors_only, |b| b.outline())
                                    .label("Errors")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.filter.errors_only = true;
                                        this.selected_entry = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("act-refresh")
                                    .outline()
                                    .compact()
                                    .icon(icon(AppIcon::Refresh))
                                    .label("Refresh")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.model.update(cx, |model, cx| {
                                            model.activity.reload();
                                            cx.notify();
                                        });
                                        this.selected_entry = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("act-open-folder")
                                    .outline()
                                    .compact()
                                    .icon(icon(AppIcon::FolderOpen))
                                    .label("Open folder")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        match mustel_core::activity::log_dir() {
                                            Some(dir) => {
                                                if let Err(error) = desktop::open_directory(&dir) {
                                                    this.hint = Some(format!(
                                                        "Could not open the log folder: {error}"
                                                    ));
                                                }
                                            }
                                            None => {
                                                this.hint = Some(
                                                    "The activity log is not available on this system."
                                                        .to_string(),
                                                );
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Button::new("act-report")
                            .primary()
                            .compact()
                            .label("Report...")
                            .on_click(cx.listener(|this, _event, window, cx| {
                                this.open_report(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(area_bar)
                    .child(div().flex_1().min_w(px(180.)).child(Input::new(&self.search_input).small())),
            );

        let view_handle = cx.entity();
        let selected_entry = self.selected_entry;
        let entries_for_list = entries.clone();
        let indices_for_list = indices.clone();

        let table_header = div()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .bg(panel_bg)
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .child(div().w(px(148.)).child("TIME (UTC)"))
            .child(div().w(px(86.)).child("AREA"))
            .child(div().w(px(150.)).child("OPERATION"))
            .child(div().w(px(76.)).child("RESULT"))
            .child(div().w(px(130.)).child("TARGET"))
            .child(div().flex_1().min_w_0().child("DETAIL"));

        let list_body = if entries.is_empty() {
            div()
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child("Nothing ran yet. Queries, tests and errors will show up here.")
                .into_any_element()
        } else if indices.is_empty() {
            div()
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child("No entries match the current filters.")
                .into_any_element()
        } else {
            uniform_list(
                "gpui-activity-rows",
                indices_for_list.len(),
                move |range: Range<usize>, _window, cx| {
                    let row_border = cx.theme().border;
                    range
                        .map(|row_pos| {
                            let entry_idx = indices_for_list[row_pos];
                            let entry = &entries_for_list[entry_idx];
                            let is_selected = selected_entry == Some(entry_idx);
                            let status_color = match entry.status {
                                Status::Ok => ok_color,
                                Status::Error => danger,
                                Status::Cancelled => warn_color,
                                Status::Info => muted,
                            };
                            let handle = view_handle.clone();
                            div()
                                .id(("act-row", entry_idx))
                                .px_2()
                                .py_1()
                                .border_b_1()
                                .border_color(row_border)
                                .when(is_selected, |this| this.bg(selected_bg))
                                .hover(move |style| style.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .cursor_pointer()
                                .on_click(move |_event, _window, cx| {
                                    handle.update(cx, |view, cx| {
                                        view.selected_entry = Some(entry_idx);
                                        cx.notify();
                                    });
                                })
                                .child(div().w(px(148.)).truncate().child(format_utc(entry.at_ms)))
                                .child(div().w(px(86.)).truncate().child(entry.area.label()))
                                .child(
                                    div()
                                        .w(px(150.))
                                        .truncate()
                                        .child(SharedString::from(op_label(&entry.op).to_string())),
                                )
                                .child(
                                    div()
                                        .w(px(76.))
                                        .text_color(status_color)
                                        .child(entry.status.label()),
                                )
                                .child(div().w(px(130.)).truncate().child(SharedString::from(
                                    entry.target.clone().unwrap_or_else(|| "-".to_string()),
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(SharedString::from(detail_text(entry))),
                                )
                        })
                        .collect()
                },
            )
            .flex_1()
            .w_full()
            .min_h(px(140.))
            .into_any_element()
        };

        let detail_pane = match self
            .selected_entry
            .filter(|idx| indices.contains(idx))
            .and_then(|idx| entries.get(idx))
        {
            None => div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(panel_bg)
                .text_xs()
                .text_color(muted)
                .child("Select a row to see the details.")
                .into_any_element(),
            Some(entry) => {
                let copy_text = entry_summary(entry);
                let detail = detail_text(entry);
                let mono = cx.theme().mono_font_family.clone();
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(panel_bg)
                    .flex()
                    .flex_col()
                    .gap_1()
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
                                    .child(div().text_sm().child(op_label(&entry.op).to_string()))
                                    .child(div().text_xs().text_color(muted).child(format!(
                                        "{} · {} · {} UTC",
                                        entry.area.label(),
                                        entry.status.label(),
                                        format_utc(entry.at_ms)
                                    ))),
                            )
                            .child(
                                Button::new("act-detail-copy")
                                    .outline()
                                    .compact()
                                    .icon(icon(AppIcon::Copy))
                                    .label("Copy")
                                    .on_click(move |_event, _window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_text.clone(),
                                        ));
                                    }),
                            ),
                    )
                    .when_some(entry.target.clone(), |this, target| {
                        this.child(div().text_xs().child(format!("Target: {target}")))
                    })
                    .when(!detail.is_empty(), |this| {
                        this.child(div().text_xs().child(detail))
                    })
                    .when_some(entry.error.clone(), |this, error| {
                        this.child(div().text_xs().text_color(danger).child(error))
                    })
                    .when_some(entry.sql.clone(), |this, sql| {
                        this.child(div().text_xs().text_color(muted).child("SQL (local only)"))
                            .child(
                                div()
                                    .p_2()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(border)
                                    .font_family(mono)
                                    .text_xs()
                                    .child(sql),
                            )
                    })
                    .into_any_element()
            }
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(toolbar)
            .when_some(log_error, |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .when_some(self.hint.clone(), |this, hint| {
                this.child(div().text_xs().text_color(muted).child(hint))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{shown} of {total} entries")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(180.))
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(table_header)
                    .child(list_body),
            )
            .child(detail_pane)
    }
}

struct ReportModalView {
    body_input: Entity<TextareaState>,
    log_input: Entity<TextareaState>,
    legend: Vec<Replacement>,
    reports_dir: Option<PathBuf>,
    editing: bool,
    saved: Option<PathBuf>,
    hint: Option<String>,
}

impl ReportModalView {
    fn new(
        report: Report,
        reports_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let body_input =
            cx.new(|cx| TextareaState::new(window, cx).default_value(default_report_body()));
        let log_input = cx.new(|cx| TextareaState::new(window, cx).default_value(report.text));
        Self {
            body_input,
            log_input,
            legend: report.legend,
            reports_dir,
            editing: false,
            saved: None,
            hint: None,
        }
    }

    fn save_report(&mut self, cx: &Context<Self>) -> Option<PathBuf> {
        let Some(reports_dir) = self.reports_dir.as_deref() else {
            self.hint = Some("No private folder is available for reports.".to_string());
            return None;
        };
        let log_text = self.log_input.read(cx).value().to_string();
        let now = now_ms();
        let path = match save_unique_report(reports_dir, &log_text, now) {
            Ok(path) => path,
            Err(error) => {
                self.hint = Some(format!("Could not save the report: {error}"));
                return None;
            }
        };
        let _ = mustel_core::activity::prune_reports(
            reports_dir,
            mustel_core::activity::RETENTION_DAYS,
            now,
        );
        self.saved = Some(path.clone());
        Some(path)
    }
}

impl Render for ReportModalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let panel_bg = cx.theme().muted;
        let mono = cx.theme().mono_font_family.clone();
        let log_preview = self.log_input.read(cx).value().to_string();

        let mut legend_list = div().flex().flex_col().gap_0p5();
        if self.legend.is_empty() {
            legend_list = legend_list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Nothing needed replacing."),
            );
        } else {
            for replacement in &self.legend {
                legend_list = legend_list.child(div().text_xs().child(format!(
                    "{}: {} -> {}",
                    replacement.what, replacement.from, replacement.to
                )));
            }
        }

        div()
            .id("gpui-report-modal-scroll")
            .max_h(px(540.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(format!(
                "Review everything below. The message and the attached .log go to {}.",
                about_docs::SUPPORT_EMAIL
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().child("Message"))
                    .child(Textarea::new(&self.body_input).h(px(90.))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_xs().child("Attachment — the .log"))
                            .child(
                                Button::new("rep-toggle-edit")
                                    .outline()
                                    .compact()
                                    .label(if self.editing { "Done editing" } else { "Edit" })
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.editing = !this.editing;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(self.editing, |this| {
                        this.child(Textarea::new(&self.log_input).h(px(200.)))
                    })
                    .when(!self.editing, |this| {
                        this.child(
                            div()
                                .id("rep-log-preview")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_md()
                                .border_1()
                                .border_color(border)
                                .bg(panel_bg)
                                .font_family(mono)
                                .text_xs()
                                .child(log_preview),
                        )
                    }),
            )
            .child(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(panel_bg)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().child("What was anonymized (not sent)"))
                    .child(legend_list),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("rep-save")
                            .primary()
                            .compact()
                            .label("Save report")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let _ = this.save_report(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rep-copy")
                            .outline()
                            .compact()
                            .label("Copy report")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let text = format!(
                                    "{}\n\n{}",
                                    this.body_input.read(cx).value(),
                                    this.log_input.read(cx).value()
                                );
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })),
                    )
                    .child(
                        Button::new("rep-copy-email")
                            .outline()
                            .compact()
                            .label("Copy e-mail")
                            .on_click(|_event, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    about_docs::SUPPORT_EMAIL.to_string(),
                                ));
                            }),
                    )
                    .child(
                        Button::new("rep-send")
                            .outline()
                            .compact()
                            .label("Open e-mail app")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                let Some(path) = this.save_report(cx) else {
                                    cx.notify();
                                    return;
                                };
                                let subject = format!("Mustel {} report", about_docs::VERSION);
                                let body = this.body_input.read(cx).value().to_string();
                                if !desktop::has_email_handler() {
                                    this.hint = Some(format!(
                                        "Report saved to {}. No e-mail app is configured; attach the .log to an e-mail to {}.",
                                        path.display(),
                                        about_docs::SUPPORT_EMAIL
                                    ));
                                } else {
                                    this.hint = Some(
                                        match desktop::compose_email(
                                            about_docs::SUPPORT_EMAIL,
                                            &subject,
                                            &body,
                                            Some(&path),
                                        ) {
                                            Ok(()) => format!(
                                                "Report saved to {}. If your mail app did not open, attach the .log to an e-mail to {}.",
                                                path.display(),
                                                about_docs::SUPPORT_EMAIL
                                            ),
                                            Err(error) => format!(
                                                "Report saved to {}. The e-mail app could not be opened ({error}); attach the .log to an e-mail to {}.",
                                                path.display(),
                                                about_docs::SUPPORT_EMAIL
                                            ),
                                        },
                                    );
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rep-back")
                            .outline()
                            .compact()
                            .label("Back")
                            .on_click(|_event, window, cx| {
                                window.close_dialog(cx);
                            }),
                    ),
            )
            .when_some(self.saved.clone(), |this, path| {
                let dir = path.parent().map(Path::to_path_buf);
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("Saved to {}", path.display())),
                        )
                        .when_some(dir, |this, folder| {
                            this.child(
                                Button::new("rep-open-dir")
                                    .outline()
                                    .compact()
                                    .label("Open folder")
                                    .on_click(move |_event, _window, _cx| {
                                        let _ = desktop::open_directory(&folder);
                                    }),
                            )
                        }),
                )
            })
            .when_some(self.hint.clone(), |this, hint| {
                this.child(div().text_xs().text_color(muted).child(hint))
            })
    }
}

fn open_report_dialog(
    report: Report,
    reports_dir: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| ReportModalView::new(report, reports_dir, window, cx));
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog.title("Report").w(px(760.)).child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Filtragem combinada de área, status e texto roda rapidamente sobre 5.000 entradas.
    #[test]
    fn filtering_handles_thousands_of_entries_by_status_area_and_text() {
        let entries: Vec<Entry> = (0..5_000)
            .map(|i| {
                let area = if i % 2 == 0 {
                    Area::Query
                } else {
                    Area::Connections
                };
                let status = if i % 10 == 0 {
                    Status::Error
                } else {
                    Status::Ok
                };
                let mut entry =
                    Entry::new(area, "query.run", status).with_target(format!("srv-{i}"));
                if status == Status::Error {
                    entry = entry.with_error("connection refused");
                }
                entry
            })
            .collect();

        let filter = ActivityFilter {
            errors_only: true,
            area: Some(Area::Query),
            search: "srv-4200".to_string(),
        };
        let matched = filtered_indices(&entries, &filter);
        assert_eq!(matched, vec![4200]);

        let all_errors = filtered_indices(
            &entries,
            &ActivityFilter {
                errors_only: true,
                area: None,
                search: String::new(),
            },
        );
        assert_eq!(all_errors.len(), 500);
        assert!(all_errors[0] > all_errors[1], "mais recente primeiro");
    }

    /// Relatórios gravados em disco são arquivos distintos e privados no mesmo instante.
    /// CONTRACT: IF-266
    #[test]
    fn save_unique_report_creates_distinct_private_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first =
            save_unique_report(dir.path(), "report one", 1_700_000_000_000).expect("salva 1");
        let second =
            save_unique_report(dir.path(), "report two", 1_700_000_000_000).expect("salva 2");
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).expect("lê 1"), "report one");
        assert_eq!(
            std::fs::read_to_string(&second).expect("lê 2"),
            "report two"
        );
    }

    /// Relatório sanitizado substitui hosts reais e omite o texto SQL.
    /// CONTRACT: IF-267
    #[test]
    fn sanitized_report_redacts_host_and_omits_sql() {
        let server = ServerConfigEntry {
            name: "Prod".to_string(),
            host: "10.20.30.40".to_string(),
            ..ServerConfigEntry::default()
        };
        let entry = Entry::new(Area::Query, "query.run", Status::Error)
            .with_target("Prod")
            .with_sql("SELECT secret_column FROM payroll")
            .with_error("failed connecting to 10.20.30.40");
        let report = build_sanitized_report(&[entry], &[server], &[], 1_700_000_000_000);
        assert!(!report.text.contains("secret_column"));
        assert!(!report.text.contains("10.20.30.40"));
        assert!(!report.legend.is_empty());
    }
}

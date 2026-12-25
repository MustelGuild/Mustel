//! Seção **About** (embutida em Settings e também abrível como modal): versão, links e licenças.

use std::ops::Range;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, WindowExt as _};

use crate::request::Request;
use crate::state::about_docs::{self, DOCUMENTS, REPOSITORY, VERSION};
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::icons::{AppIcon, icon};

/// View da seção About com leitor virtualizado de licenças.
pub struct AboutView {
    model: Entity<AppModel>,
    selected_doc: usize,
}

impl AboutView {
    /// Cria a view ligada ao [`AppModel`] global.
    pub fn new(model: Entity<AppModel>) -> Self {
        Self {
            model,
            selected_doc: 0,
        }
    }
}

impl Render for AboutView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let panel_bg = cx.theme().muted;
        let mono_font = cx.theme().mono_font_family.clone();

        let chosen = self.selected_doc.min(DOCUMENTS.len() - 1);
        let document = &DOCUMENTS[chosen];
        let lines = about_docs::lines_of(chosen);
        let doc_body = document.body;

        let mut doc_tabs = div().flex().flex_wrap().gap_1();
        for (index, item) in DOCUMENTS.iter().enumerate() {
            let active = index == chosen;
            let button = Button::new(("about-doc", index))
                .compact()
                .label(item.title)
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.selected_doc = index;
                    cx.notify();
                }));
            let button = if active {
                button.primary()
            } else {
                button.outline()
            };
            doc_tabs = doc_tabs.child(button);
        }

        let license_list = uniform_list(
            ("about-license-lines", chosen),
            lines.len(),
            move |range: Range<usize>, _window, cx| {
                let text_color = cx.theme().foreground;
                let mono = cx.theme().mono_font_family.clone();
                range
                    .map(|row| {
                        div()
                            .w_full()
                            .px_2()
                            .font_family(mono.clone())
                            .text_xs()
                            .text_color(text_color)
                            .child(SharedString::from(lines[row]))
                    })
                    .collect()
            },
        )
        .flex_1()
        .w_full()
        .min_h(px(180.));

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .text_color(fg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().child(format!("Mustel {VERSION}")))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Automation CLI for PostgreSQL queries, database backups and server settings."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(panel_bg)
                    .child(meta_row("License", div().text_sm().child("AGPL-3.0-only")))
                    .child(meta_row("Author", div().text_sm().child(about_docs::AUTHORS)))
                    .child(meta_row(
                        "Source",
                        Button::new("about-source")
                            .link()
                            .compact()
                            .label(REPOSITORY)
                            .icon(icon(AppIcon::OpenExternal))
                            .on_click(|_event, _window, cx| {
                                cx.open_url(REPOSITORY);
                            }),
                    ))
                    .child(meta_row(
                        "Support",
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("about-email")
                                    .link()
                                    .compact()
                                    .label(about_docs::SUPPORT_EMAIL)
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.model.update(cx, |model, cx| {
                                            model.dispatch(Request::ComposeSupportEmail, cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new("about-email-copy")
                                    .outline()
                                    .compact()
                                    .icon(icon(AppIcon::Copy))
                                    .label("Copy")
                                    .on_click(|_event, _window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            about_docs::SUPPORT_EMAIL.to_string(),
                                        ));
                                    }),
                            ),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("about-check-updates")
                            .primary()
                            .label("Check for updates")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.model.update(cx, |model, cx| {
                                    model.dispatch(Request::CheckForUpdates { manual: true }, cx);
                                });
                            })),
                    )
                    .child(
                        Button::new("about-release-notes")
                            .outline()
                            .icon(icon(AppIcon::OpenExternal))
                            .label("Release notes")
                            .on_click(|_event, _window, cx| {
                                cx.open_url(&format!("{REPOSITORY}/releases/latest"));
                            }),
                    ),
            )
            .child(
                div().text_xs().text_color(muted).child(
                    "This binary embeds Fira Code (SIL OFL 1.1) and Lucide icons (ISC). The complete texts are below.",
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(doc_tabs)
                    .child(
                        Button::new("about-doc-copy")
                            .outline()
                            .compact()
                            .icon(icon(AppIcon::Copy))
                            .label("Copy")
                            .on_click(move |_event, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(doc_body.to_string()));
                            }),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(document.summary))
            .child(
                div()
                    .flex_1()
                    .min_h(px(200.))
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .bg(panel_bg)
                    .font_family(mono_font)
                    .overflow_hidden()
                    .child(license_list),
            )
    }
}

fn meta_row(label: &'static str, value: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().w(px(72.)).text_xs().child(label))
        .child(value)
}

/// Abre a seção About em um diálogo modal reutilizando [`AboutView`].
pub fn open_about_dialog(model: Entity<AppModel>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_cx| AboutView::new(model));
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog
            .title("About Mustel")
            .w(px(740.))
            .child(div().h(px(520.)).child(view.clone()))
    });
}

//! Shell principal do backend GPUI: barra de navegação, atalhos globais, toasts e modal About.

use std::time::Duration;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::spinner::Spinner;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Sizable as _};

use crate::request::Request;
use crate::state::navigation::{ConnectionsTab, TopTab};
use crate::state::toast_state::{Kind as ToastKind, ToastEvent, ToastId};
use crate::ui_gpui::about::{AboutView, open_about_dialog};
use crate::ui_gpui::bridge::{AppModel, BridgeMessage};
use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::screens::query::QueryView;
use crate::ui_gpui::screens::servers::ConnectionsView;
use crate::ui_gpui::screens::settings::SettingsView;
use crate::ui_gpui::theme;

#[allow(
    missing_docs,
    reason = "macro gpui::actions! expande structs públicas sem doc comments"
)]
mod shell_actions {
    gpui::actions!(
        mustel_shell,
        [
            SwitchToQuery,
            SwitchToConnections,
            SwitchToSettings,
            CancelActiveJob,
            ToggleSidebar,
            ToggleAiPanel,
            OpenAbout,
            QuitApp
        ]
    );
}
use shell_actions::{
    CancelActiveJob, OpenAbout, QuitApp, SwitchToConnections, SwitchToQuery, SwitchToSettings,
    ToggleAiPanel, ToggleSidebar,
};

/// Registra os atalhos globais da janela.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", SwitchToQuery, None),
        KeyBinding::new("ctrl-2", SwitchToConnections, None),
        KeyBinding::new("ctrl-3", SwitchToSettings, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-i", ToggleAiPanel, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("escape", CancelActiveJob, None),
        KeyBinding::new(
            "ctrl-space",
            gpui_component::input::ShowCompletions,
            Some("Input && mode == editor"),
        ),
    ]);
}

/// View raiz do aplicativo dentro de `Root`.
pub struct ShellView {
    model: Entity<AppModel>,
    focus_handle: FocusHandle,
    query_view: Entity<QueryView>,
    connections_view: Entity<ConnectionsView>,
    settings_view: Entity<SettingsView>,
    hovered_toast: Option<ToastId>,
    toast_ticker_active: bool,
    _model_observer: gpui::Subscription,
}

impl ShellView {
    /// Cria o shell e conecta o receptor reativo ao [`AppModel`].
    pub fn new(
        model: Entity<AppModel>,
        rx: async_channel::Receiver<BridgeMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let about_view = cx.new(|_cx| AboutView::new(model.clone()));
        let query_view = cx.new(|cx| QueryView::new(model.clone(), window, cx));
        let connections_view = cx.new(|cx| ConnectionsView::new(model.clone(), window, cx));
        let settings_view = cx.new(|cx| SettingsView::new(model.clone(), about_view, window, cx));
        let observer = cx.observe(&model, |this, model, cx| {
            let has_timed_toast = model
                .read(cx)
                .toasts
                .items()
                .iter()
                .any(|toast| !toast.is_sticky());
            if has_timed_toast {
                this.ensure_toast_ticker(cx);
            }
            cx.notify();
        });

        let mut view = Self {
            model: model.clone(),
            focus_handle,
            query_view,
            connections_view,
            settings_view,
            hovered_toast: None,
            toast_ticker_active: false,
            _model_observer: observer,
        };

        // Ponte reativa Tokio -> GPUI: dorme em `rx.recv().await` até chegar evento/resultado.
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let should_close = this.update(cx, |view, cx| {
                    view.model.update(cx, |model, cx| {
                        model.apply_bridge_message(msg, cx);
                        model.should_close_window
                    })
                });
                match should_close {
                    Ok(true) => {
                        cx.update(|cx| cx.quit());
                        break;
                    }
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        })
        .detach();

        if !model.read(cx).toasts.is_empty() {
            view.ensure_toast_ticker(cx);
        }

        // Check automático de atualização apenas fora de debug.
        if !cfg!(debug_assertions) {
            model.update(cx, |model, cx| {
                if !model.update.checked_once {
                    model.update.checked_once = true;
                    model.dispatch(Request::CheckForUpdates { manual: false }, cx);
                }
            });
        }

        view
    }

    fn ensure_toast_ticker(&mut self, cx: &mut Context<Self>) {
        if self.toast_ticker_active {
            return;
        }
        self.toast_ticker_active = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_going = this.update(cx, |view, cx| {
                    let hovered = view.hovered_toast;
                    let keep = view.model.update(cx, |model, cx| {
                        let mut any_timed = false;
                        for toast in model.toasts.items_mut() {
                            if !toast.is_sticky() {
                                any_timed = true;
                                let is_hovered = Some(toast.id()) == hovered;
                                toast.tick(0.1, is_hovered);
                            }
                        }
                        model.toasts.remove_closed();
                        if any_timed {
                            cx.notify();
                        }
                        model.toasts.items().iter().any(|toast| !toast.is_sticky())
                    });
                    if !keep {
                        view.toast_ticker_active = false;
                    }
                    keep
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let active_idx = match model.active_tab {
            TopTab::Query => 0,
            TopTab::Connections => 1,
            TopTab::Settings => 2,
        };
        let status = SharedString::from(model.status.clone());
        let running_label = model.running.as_ref().map(|job| job.label.clone());
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let model_for_tabs = self.model.clone();

        div()
            .w_full()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_base().child("Mustel"))
            .child(
                TabBar::new("top-nav-tabs")
                    .underline()
                    .selected_index(active_idx)
                    .child(
                        Tab::new()
                            .prefix(icon(AppIcon::Magnifier))
                            .label(TopTab::Query.label()),
                    )
                    .child(
                        Tab::new()
                            .prefix(icon(AppIcon::Server))
                            .label(TopTab::Connections.label()),
                    )
                    .child(
                        Tab::new()
                            .prefix(icon(AppIcon::Settings))
                            .label(TopTab::Settings.label()),
                    )
                    .on_click(move |index, _window, cx| {
                        let tab = match *index {
                            0 => TopTab::Query,
                            1 => TopTab::Connections,
                            _ => TopTab::Settings,
                        };
                        model_for_tabs.update(cx, |model, cx| {
                            if tab == TopTab::Connections {
                                model.connections_tab = ConnectionsTab::Servers;
                            }
                            model.active_tab = tab;
                            cx.notify();
                        });
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(status),
            )
            .when_some(running_label, |this, label| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Spinner::new().small())
                        .child(div().text_xs().child(format!("[{label}]")))
                        .child(
                            Button::new("shell-cancel-job")
                                .outline()
                                .compact()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _event, _window, cx| {
                                    this.model.update(cx, |model, cx| {
                                        model.dispatch(Request::CancelJob, cx);
                                    });
                                })),
                        ),
                )
            })
    }

    fn render_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.model.read(cx).active_tab;

        match active_tab {
            TopTab::Query => self.query_view.clone().into_any_element(),
            TopTab::Connections => self.connections_view.clone().into_any_element(),
            TopTab::Settings => self.settings_view.clone().into_any_element(),
        }
    }

    fn render_toasts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let dark = cx.theme().is_dark();
        let bg = cx.theme().popover;
        let fg = cx.theme().popover_foreground;
        let border = cx.theme().border;
        let items: Vec<_> = model.toasts.items().to_vec();

        let mut stack = div()
            .absolute()
            .bottom_4()
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_2();

        for toast in items {
            let id = toast.id();
            let kind = toast.kind();
            let message = toast.message().to_string();
            let action = toast.action().map(str::to_string);
            let show_bar = toast.shows_bar();
            let fraction = toast.progress_fraction();

            let (toast_icon, accent) = match kind {
                ToastKind::Info => (AppIcon::Info, fg),
                ToastKind::Success => (AppIcon::Check, theme::success_color(dark)),
                ToastKind::Warning => (AppIcon::Warning, theme::alert_color(dark)),
                ToastKind::Error => (AppIcon::Cross, theme::danger_color(cx)),
            };

            let copy_message = message.clone();
            let card = div()
                .id(("toast-card", id.raw()))
                .w_full()
                .max_w(px(460.))
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(bg)
                .text_color(fg)
                .shadow_md()
                .overflow_hidden()
                .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                    if *hovered {
                        this.hovered_toast = Some(id);
                    } else if this.hovered_toast == Some(id) {
                        this.hovered_toast = None;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(toast_icon).text_color(accent))
                        .child(div().flex_1().min_w_0().text_sm().child(message))
                        .when(kind == ToastKind::Error, |this| {
                            this.child(
                                Button::new(("toast-copy", id.raw()))
                                    .ghost()
                                    .compact()
                                    .icon(icon(AppIcon::Copy))
                                    .tooltip("Copy")
                                    .on_click(move |_event, _window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_message.clone(),
                                        ));
                                    }),
                            )
                        })
                        .when_some(action, |this, label| {
                            this.child(
                                Button::new(("toast-action", id.raw()))
                                    .outline()
                                    .compact()
                                    .label(label)
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.model.update(cx, |model, cx| {
                                            model.handle_toast_event(ToastEvent::Action(id), cx);
                                        });
                                    })),
                            )
                        })
                        .child(
                            Button::new(("toast-close", id.raw()))
                                .ghost()
                                .compact()
                                .icon(icon(AppIcon::Close))
                                .tooltip("Dismiss")
                                .on_click(cx.listener(move |this, _event, _window, cx| {
                                    this.model.update(cx, |model, cx| {
                                        model.handle_toast_event(ToastEvent::Closed(id), cx);
                                    });
                                })),
                        ),
                )
                .when(show_bar && fraction > 0.0, |this| {
                    this.child(
                        div()
                            .w_full()
                            .h(px(2.))
                            .child(div().h_full().w(gpui::relative(fraction)).bg(accent)),
                    )
                });

            stack = stack.child(card);
        }

        stack
    }
}

impl Render for ShellView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;
        let danger = cx.theme().danger;
        let config_error = self.model.read(cx).config_error.clone();
        let has_toasts = !self.model.read(cx).toasts.is_empty();

        div()
            .id("mustel-shell-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SwitchToQuery, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.active_tab = TopTab::Query;
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &SwitchToConnections, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.connections_tab = ConnectionsTab::Servers;
                    model.active_tab = TopTab::Connections;
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &SwitchToSettings, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.active_tab = TopTab::Settings;
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &CancelActiveJob, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.dispatch(Request::CancelJob, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.sidebar_open = !model.sidebar_open;
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleAiPanel, _window, cx| {
                this.model.update(cx, |model, cx| {
                    model.dispatch(Request::ToggleAiPanel, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &OpenAbout, window, cx| {
                open_about_dialog(this.model.clone(), window, cx);
            }))
            .on_action(|_: &QuitApp, _window, cx| {
                cx.quit();
            })
            .child(self.render_top_bar(cx))
            .when_some(config_error, |this, error| {
                this.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(danger)
                        .child(error),
                )
            })
            .child(self.render_content(cx))
            .when(has_toasts, |this| this.child(self.render_toasts(cx)))
    }
}

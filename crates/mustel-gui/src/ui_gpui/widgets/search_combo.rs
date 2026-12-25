//! Combo com campo de busca, seleção simples ou múltipla e navegação por teclado.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Sizable as _};

use crate::ui_gpui::icons::{AppIcon, icon};
use crate::ui_gpui::theme;

/// Uma linha exibida no [`SearchComboModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComboItem {
    /// Texto principal (alvo único da busca).
    pub text: String,
    /// Detalhe secundário à direita (fora da busca).
    pub note: Option<String>,
    /// Estado de seleção atual.
    pub selected: bool,
    /// Aviso em âmbar à direita (fora da busca).
    pub warning: Option<String>,
    /// Ícone opcional de ação destrutiva por linha.
    pub action_icon: Option<AppIcon>,
}

impl ComboItem {
    /// Cria um item simples sem nota nem aviso.
    pub fn new(text: impl Into<String>, selected: bool) -> Self {
        Self {
            text: text.into(),
            note: None,
            selected,
            warning: None,
            action_icon: None,
        }
    }

    /// Define uma nota secundária à direita.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Define um aviso âmbar à direita.
    pub fn with_warning(mut self, warning: impl Into<String>) -> Self {
        self.warning = Some(warning.into());
        self
    }

    /// Define um botão de ação por linha.
    pub fn with_action(mut self, action_icon: AppIcon) -> Self {
        self.action_icon = Some(action_icon);
        self
    }
}

/// Evento devolvido pelo combo após interação do usuário.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComboAction {
    /// Usuário selecionou/alternou o item de índice original `index`.
    Selected(usize),
    /// Usuário clicou na ação por linha do item `index`.
    RowAction(usize),
}

/// Estado puro do combo pesquisável, testável sem janela.
#[derive(Debug, Clone, Default)]
pub struct SearchComboModel {
    /// Popup aberto?
    pub open: bool,
    /// Texto atual do filtro.
    pub filter: String,
    /// Índice destacado dentro dos itens **filtrados**.
    pub highlighted: usize,
    /// Permite marcar vários itens sem fechar o popup.
    pub multi_select: bool,
    /// Itens completos na ordem original.
    pub items: Vec<ComboItem>,
    /// Mensagem exibida quando não há itens cadastrados.
    pub empty_hint: Option<String>,
}

impl SearchComboModel {
    /// Cria o modelo inicial.
    pub fn new(items: Vec<ComboItem>, multi_select: bool) -> Self {
        Self {
            open: false,
            filter: String::new(),
            highlighted: 0,
            multi_select,
            items,
            empty_hint: None,
        }
    }

    /// Abre o popup limpando o filtro anterior.
    pub fn open(&mut self) {
        self.open = true;
        self.filter.clear();
        self.highlighted = 0;
    }

    /// Fecha o popup sem alterar seleções.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Alterna aberto/fechado.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Atualiza o texto de busca (casa apenas contra `item.text`).
    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.filter = filter.into();
        self.highlighted = 0;
    }

    /// Limpa o texto de busca restaurando todos os itens.
    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.highlighted = 0;
    }

    /// Índices originais que casam com o filtro atual (sem diferenciar maiúsculas).
    pub fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.filter.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| needle.is_empty() || item.text.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    /// Move o destaque para cima com wrap-around.
    pub fn move_up(&mut self) {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.highlighted = 0;
            return;
        }
        self.highlighted = if self.highlighted == 0 {
            len - 1
        } else {
            self.highlighted - 1
        };
    }

    /// Move o destaque para baixo com wrap-around.
    pub fn move_down(&mut self) {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.highlighted = 0;
            return;
        }
        self.highlighted = (self.highlighted + 1) % len;
    }

    /// Confirma o item destacado na lista filtrada.
    pub fn accept_highlighted(&mut self) -> Option<ComboAction> {
        let indices = self.filtered_indices();
        let original = *indices.get(self.highlighted)?;
        self.select_index(original)
    }

    /// Seleciona/alterna o item pelo índice original.
    pub fn select_index(&mut self, index: usize) -> Option<ComboAction> {
        if index >= self.items.len() {
            return None;
        }
        if self.multi_select {
            self.items[index].selected = !self.items[index].selected;
        } else {
            for (pos, item) in self.items.iter_mut().enumerate() {
                item.selected = pos == index;
            }
            self.open = false;
        }
        Some(ComboAction::Selected(index))
    }

    /// Aciona o botão secundário da linha `index` sem alterar seleção.
    pub fn trigger_action(&self, index: usize) -> Option<ComboAction> {
        self.items
            .get(index)
            .and_then(|item| item.action_icon)
            .map(|_| ComboAction::RowAction(index))
    }
}

/// View GPUI para o combo pesquisável.
pub struct SearchComboView {
    id: SharedString,
    button_label: SharedString,
    /// Permite abrir e interagir com o combo.
    pub enabled: bool,
    /// Estado puro testável da lista e filtro.
    pub model: SearchComboModel,
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    _subscription: Subscription,
    on_action: Rc<dyn Fn(ComboAction, &mut Window, &mut App) + 'static>,
}

impl SearchComboView {
    /// Cria uma nova instância de [`SearchComboView`].
    pub fn new(
        id: impl Into<SharedString>,
        button_label: impl Into<SharedString>,
        model: SearchComboModel,
        on_action: impl Fn(ComboAction, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter..."));
        let subscription = cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.model.set_filter(value);
                cx.notify();
            }
        });
        Self {
            id: id.into(),
            button_label: button_label.into(),
            enabled: true,
            model,
            search_input,
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
            on_action: Rc::new(on_action),
        }
    }

    /// Atualiza os itens e o rótulo do botão mantendo o filtro quando aberto.
    pub fn sync(&mut self, button_label: impl Into<SharedString>, items: Vec<ComboItem>) {
        self.button_label = button_label.into();
        self.model.items = items;
    }

    /// Habilita ou desabilita a abertura do combo.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.model.close();
        }
    }

    /// Define o texto exibido quando a lista não possui itens.
    pub fn set_empty_hint(&mut self, hint: Option<String>) {
        self.model.empty_hint = hint;
    }

    /// Dispara o callback ao fim do ciclo de efeitos, depois de devolver `SearchComboView` ao `App`.
    ///
    /// Os pais costumam chamar `sync_combos` / `combo.update(cx, ...)` dentro de `on_action`;
    /// executar o callback sincronamente dentro de `cx.listener` gera pânico reentrante no GPUI.
    fn emit_action(&self, action: ComboAction, window: &mut Window, cx: &mut Context<Self>) {
        let callback = Rc::clone(&self.on_action);
        window.defer(cx, move |window, cx| callback(action, window, cx));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.model.open {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => {
                self.model.move_up();
                cx.notify();
            }
            "down" => {
                self.model.move_down();
                cx.notify();
            }
            "enter" => {
                if let Some(action) = self.model.accept_highlighted() {
                    self.emit_action(action, window, cx);
                    cx.notify();
                }
            }
            "escape" => {
                self.model.close();
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for SearchComboView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().popover;
        let fg = cx.theme().popover_foreground;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let hover_bg = cx.theme().list_hover;
        let active_bg = cx.theme().list_active;
        let warning_fg = theme::alert_color(cx.theme().is_dark());
        let id = self.id.clone();

        let filtered = self.model.filtered_indices();
        let mut popup = div()
            .id(SharedString::from(format!("combo-popup-{id}")))
            .absolute()
            .top_full()
            .left_0()
            .mt_1()
            .min_w(px(260.))
            .max_w(px(380.))
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .shadow_md()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
                if this.model.open {
                    this.model.close();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.search_input).small()))
                    .when(!self.model.filter.is_empty(), |this| {
                        this.child(
                            Button::new(SharedString::from(format!("combo-clear-{id}")))
                                .ghost()
                                .compact()
                                .icon(icon(AppIcon::Close))
                                .tooltip("Clear filter")
                                .on_click(cx.listener(|this, _event, window, cx| {
                                    this.model.clear_filter();
                                    this.search_input.update(cx, |state, cx| {
                                        state.set_value("", window, cx);
                                    });
                                    cx.notify();
                                })),
                        )
                    }),
            );

        let mut list = div()
            .id(SharedString::from(format!("combo-list-{id}")))
            .max_h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_0p5();

        if self.model.items.is_empty() {
            let hint = self
                .model
                .empty_hint
                .clone()
                .unwrap_or_else(|| "No items available.".to_string());
            list = list.child(div().p_2().text_xs().text_color(muted).child(hint));
        } else if filtered.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(muted)
                    .child("No matches for filter."),
            );
        } else {
            for (visible_pos, original_idx) in filtered.iter().copied().enumerate() {
                let item = &self.model.items[original_idx];
                let highlighted = visible_pos == self.model.highlighted;
                let row_bg = if highlighted { active_bg } else { bg };
                let text = SharedString::from(item.text.clone());
                let note = item.note.clone();
                let warning = item.warning.clone();
                let selected = item.selected;
                let multi = self.model.multi_select;
                let action_icon = item.action_icon;
                let row_id = id.clone();

                let mut row = div()
                    .id(("combo-row", original_idx))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(row_bg)
                    .hover(move |style| style.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        if let Some(action) = this.model.select_index(original_idx) {
                            this.emit_action(action, window, cx);
                            cx.notify();
                        }
                    }));

                let mut left = div().flex().items_center().gap_2().flex_1().min_w_0();
                if multi {
                    left =
                        left.child(Checkbox::new(("combo-check", original_idx)).checked(selected));
                } else if selected {
                    left = left.child(icon(AppIcon::Check));
                }
                left = left.child(div().text_sm().truncate().child(text));
                row = row.child(left);

                let mut right = div().flex().items_center().gap_1().flex_shrink_0();
                if let Some(note) = note {
                    right = right.child(div().text_xs().text_color(muted).child(note));
                }
                if let Some(warning) = warning {
                    right = right.child(div().text_xs().text_color(warning_fg).child(warning));
                }
                if let Some(act_icon) = action_icon {
                    right = right.child(
                        Button::new(SharedString::from(format!(
                            "combo-act-{row_id}-{original_idx}"
                        )))
                        .ghost()
                        .compact()
                        .icon(icon(act_icon))
                        .on_click(cx.listener(
                            move |this, _event, window, cx| {
                                cx.stop_propagation();
                                if let Some(action) = this.model.trigger_action(original_idx) {
                                    this.emit_action(action, window, cx);
                                }
                            },
                        )),
                    );
                }

                list = list.child(row.child(right));
            }
        }

        popup = popup.child(list);

        let trigger_bg = if self.enabled {
            cx.theme().background
        } else {
            cx.theme().muted
        };
        let trigger_text = if self.enabled && !self.button_label.is_empty() {
            cx.theme().foreground
        } else {
            muted
        };
        let trigger_label = if self.button_label.is_empty() {
            SharedString::from("(none)")
        } else {
            self.button_label.clone()
        };

        let trigger = div()
            .id(SharedString::from(format!("combo-trigger-{id}")))
            .w_full()
            .min_w(px(140.))
            .px_2p5()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(trigger_bg)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(trigger_text)
                    .truncate()
                    .child(trigger_label),
            )
            .child(icon(AppIcon::ChevronDown).text_color(muted))
            .when(self.enabled, |this| {
                this.cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(|this, _event, window, cx| {
                        this.model.toggle();
                        if this.model.open {
                            this.search_input.update(cx, |state, cx| {
                                state.set_value("", window, cx);
                            });
                            this.search_input.focus_handle(cx).focus(window, cx);
                        }
                        cx.notify();
                    }))
            });

        div()
            .relative()
            .w_full()
            .min_w_0()
            .track_focus(&self.focus_handle)
            .child(trigger)
            .when(self.enabled && self.model.open, |this| {
                this.child(deferred(popup))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<ComboItem> {
        vec![
            ComboItem::new("Alpha", false).with_note("104"),
            ComboItem::new("Beta", false).with_warning("missing"),
            ComboItem::new("Gamma", false).with_action(AppIcon::Delete),
        ]
    }

    /// O filtro busca somente no texto principal, ignorando nota e aviso.
    #[test]
    fn filter_ignores_note_and_warning() {
        let mut model = SearchComboModel::new(sample_items(), false);
        model.set_filter("104");
        assert!(model.filtered_indices().is_empty());
        model.set_filter("missing");
        assert!(model.filtered_indices().is_empty());
        model.set_filter("bet");
        assert_eq!(model.filtered_indices(), vec![1]);
    }

    /// Navegação ↑/↓ faz wrap-around e Enter confirma o item destacado.
    #[test]
    fn keyboard_navigation_wraps_and_accepts() {
        let mut model = SearchComboModel::new(sample_items(), false);
        model.open();
        model.move_up();
        assert_eq!(model.highlighted, 2);
        model.move_down();
        assert_eq!(model.highlighted, 0);
        model.move_down();
        assert_eq!(model.accept_highlighted(), Some(ComboAction::Selected(1)));
        assert!(!model.open, "seleção simples fecha o popup");
        assert!(model.items[1].selected);
    }

    /// `close` preserva seleção anterior e limpar filtro restaura toda a lista.
    #[test]
    fn close_and_clear_filter_preserve_state() {
        let mut model = SearchComboModel::new(sample_items(), false);
        model.items[0].selected = true;
        model.open();
        model.set_filter("gam");
        assert_eq!(model.filtered_indices(), vec![2]);
        model.clear_filter();
        assert_eq!(model.filtered_indices(), vec![0, 1, 2]);
        model.close();
        assert!(model.items[0].selected);
        assert!(!model.items[2].selected);
    }

    /// Modo multi-seleção alterna o item e mantém o popup aberto.
    #[test]
    fn multi_select_toggles_and_stays_open() {
        let mut model = SearchComboModel::new(sample_items(), true);
        model.open();
        assert_eq!(model.select_index(0), Some(ComboAction::Selected(0)));
        assert!(model.open);
        assert!(model.items[0].selected);
        assert_eq!(model.select_index(0), Some(ComboAction::Selected(0)));
        assert!(!model.items[0].selected);
    }
}

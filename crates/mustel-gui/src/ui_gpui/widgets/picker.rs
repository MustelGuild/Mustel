//! Seletor de pastas modal do backend GPUI, reutilizando [`crate::state::picker_fs`].

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};

use crate::state::picker_fs::{existing_ancestor, parent_of, roots, short_path, subdirectories};
use crate::ui_gpui::icons::{AppIcon, icon};

/// Estado puro da navegação do seletor de pastas.
#[derive(Debug, Clone)]
pub struct FolderPickerModel {
    /// Pasta atualmente aberta.
    pub current: PathBuf,
    /// Subpastas ordenadas de `current`.
    pub entries: Vec<PathBuf>,
    /// Mensagem de erro de leitura, se houver.
    pub error: Option<String>,
}

impl FolderPickerModel {
    /// Abre o seletor em `start` (ou no primeiro ancestral existente).
    pub fn open(start: &Path) -> Self {
        let current = existing_ancestor(start);
        let mut model = Self {
            current,
            entries: Vec::new(),
            error: None,
        };
        model.refresh();
        model
    }

    /// Atualiza a lista de subpastas de `current`.
    pub fn refresh(&mut self) {
        match subdirectories(&self.current) {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(error) => {
                self.entries.clear();
                self.error = Some(format!("Could not read folder: {error}"));
            }
        }
    }

    /// Navega para `directory` e recarrega suas subpastas.
    pub fn navigate_to(&mut self, directory: PathBuf) {
        self.current = directory;
        self.refresh();
    }

    /// Sobe um nível, se houver pasta pai.
    pub fn go_up(&mut self) {
        if let Some(parent) = parent_of(&self.current) {
            self.navigate_to(parent);
        }
    }

    /// Rótulo curto da pasta atual.
    pub fn header_path(&self) -> String {
        short_path(&self.current)
    }
}

/// View GPUI do seletor de pastas.
pub struct FolderPickerView {
    /// Estado de navegação da pasta atual.
    model: FolderPickerModel,
    on_select: Rc<dyn Fn(PathBuf, &mut Window, &mut App) + 'static>,
}

impl FolderPickerView {
    /// Cria a view inicializada em `start`.
    pub fn new(
        start: &Path,
        on_select: Rc<dyn Fn(PathBuf, &mut Window, &mut App) + 'static>,
    ) -> Self {
        Self {
            model: FolderPickerModel::open(start),
            on_select,
        }
    }
}

impl Render for FolderPickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let hover_bg = cx.theme().list_hover;
        let can_go_up = parent_of(&self.model.current).is_some();

        let mut list = div()
            .id("gpui-picker-entries")
            .h(px(260.))
            .w_full()
            .overflow_y_scroll()
            .rounded_md()
            .border_1()
            .border_color(border)
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5();

        if self.model.entries.is_empty() && self.model.error.is_none() {
            list = list.child(
                div()
                    .p_2()
                    .text_sm()
                    .text_color(muted)
                    .child("No subfolders here."),
            );
        } else {
            for (index, entry) in self.model.entries.iter().enumerate() {
                let name = entry
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| entry.display().to_string());
                let target = entry.clone();
                list = list.child(
                    div()
                        .id(("picker-entry", index))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover_bg))
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.model.navigate_to(target.clone());
                            cx.notify();
                        }))
                        .child(icon(AppIcon::Folder))
                        .child(div().text_sm().child(SharedString::from(name))),
                );
            }
        }

        let current_for_select = self.model.current.clone();
        let on_select = Rc::clone(&self.on_select);

        let mut root_bar = div().flex().flex_wrap().gap_1();
        if !can_go_up {
            for (index, root) in roots().into_iter().enumerate() {
                let label = root.display().to_string();
                let target = root;
                root_bar = root_bar.child(
                    Button::new(("picker-root", index))
                        .outline()
                        .compact()
                        .label(label)
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.model.navigate_to(target.clone());
                            cx.notify();
                        })),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("picker-up")
                            .outline()
                            .compact()
                            .disabled(!can_go_up)
                            .icon(icon(AppIcon::ArrowUp))
                            .tooltip("Go up one level")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.model.go_up();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .truncate()
                            .child(SharedString::from(self.model.header_path())),
                    ),
            )
            .when(!can_go_up, |this| this.child(root_bar))
            .child(list)
            .when_some(self.model.error.clone(), |this, error| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(danger)
                        .child(SharedString::from(error)),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("picker-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_event, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("picker-confirm")
                            .primary()
                            .label("Select this folder")
                            .on_click(move |_event, window, cx| {
                                on_select(current_for_select.clone(), window, cx);
                                window.close_dialog(cx);
                            }),
                    ),
            )
    }
}

/// Abre o seletor de pastas como diálogo modal.
pub fn open_folder_picker(
    start: &Path,
    on_select: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|_cx| FolderPickerView::new(start, Rc::new(on_select)));
    window.open_dialog(cx, move |dialog, _window, _cx| {
        dialog
            .title("Choose folder")
            .w(px(540.))
            .child(view.clone())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Abrir numa pasta inexistente recua para o ancestral existente.
    #[test]
    fn opening_missing_directory_uses_existing_ancestor() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("nao-existe").join("filho");
        let model = FolderPickerModel::open(&missing);
        assert_eq!(model.current, dir.path());
        assert!(model.error.is_none());
    }

    /// Lista apenas subpastas ordenadas sem diferenciar maiúsculas.
    #[test]
    fn lists_only_sorted_subdirectories() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("zeta")).expect("cria zeta");
        std::fs::create_dir(dir.path().join("Alfa")).expect("cria Alfa");
        std::fs::write(dir.path().join("arquivo.txt"), "x").expect("cria arquivo");

        let model = FolderPickerModel::open(dir.path());
        let names: Vec<String> = model
            .entries
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["Alfa", "zeta"]);
    }

    /// Subir a partir da raiz permanece na raiz.
    #[test]
    fn go_up_stops_at_root() {
        let root = if cfg!(windows) {
            PathBuf::from("C:\\")
        } else {
            PathBuf::from("/")
        };
        let mut model = FolderPickerModel::open(&root);
        model.go_up();
        assert_eq!(model.current, root);
    }
}

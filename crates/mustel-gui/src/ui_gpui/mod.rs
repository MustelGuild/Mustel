//! Backend gráfico nativo baseado no GPUI (Zed) e `gpui-component`.
//!
//! Coexiste de forma aditiva com o backend clássico atrás da feature `gui-gpui` (`D9`). Quando os
//! dois backends estão compilados, `MUSTEL_GUI_BACKEND=gpui` seleciona esta implementação.

pub mod about;
pub mod ai_panel;
pub mod bridge;
pub mod fonts;
pub mod icons;
pub mod screens;
pub mod shell;
pub mod sql_editor;
pub mod theme;
pub mod widgets;

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Application, Bounds, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use gpui_component::Root;

use crate::GuiError;
use crate::activity_log;
use crate::runtime::Runtime;
use crate::state::fonts_choice::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use crate::ui_gpui::bridge::AppModel;
use crate::ui_gpui::shell::ShellView;

/// Decodifica o ícone PNG embutido para a janela (usado no X11; Windows usa o recurso do exe).
pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    image::load_from_memory(crate::WINDOW_ICON)
        .ok()
        .map(|img| Arc::new(img.into_rgba8()))
}

/// Monta as opções iniciais da janela principal: maximizada, título `"Mustel"`, `app_id` e ícone.
pub fn window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(900.), px(620.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Maximized(bounds)),
        window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from("Mustel")),
            ..Default::default()
        }),
        app_id: Some(crate::APP_ID.to_string()),
        icon: window_icon(),
        ..Default::default()
    }
}

/// Cria a implementação de plataforma específica para o SO alvo (`D2`, `D7`).
#[cfg(target_os = "linux")]
fn build_platform() -> Result<std::rc::Rc<dyn gpui::Platform>, GuiError> {
    Ok(gpui_platform_linux::current_platform(false))
}

#[cfg(windows)]
fn build_platform() -> Result<std::rc::Rc<dyn gpui::Platform>, GuiError> {
    gpui_platform_windows::WindowsPlatform::new(false)
        .map(|platform| std::rc::Rc::new(platform) as std::rc::Rc<dyn gpui::Platform>)
        .map_err(|error| GuiError::Window(error.to_string()))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn build_platform() -> Result<std::rc::Rc<dyn gpui::Platform>, GuiError> {
    Err(GuiError::Window(
        "GPUI backend supports only Linux and Windows targets in Mustel".to_string(),
    ))
}

/// Abre a janela GPUI, registra `app.start`/`app.stop` no log e roda até ela ser fechada.
pub fn run() -> Result<(), GuiError> {
    let runtime = Runtime::new()?;
    let log = crate::activity_store();

    if let Some(store) = &log {
        mustel_core::activity::crash::install(store.clone());
        let now = mustel_core::datetime::now_ms();
        let _ = store.prune(activity_log::DAYS, now);
        let _ = store.append(
            &mustel_core::activity::Entry::new(
                mustel_core::activity::Area::App,
                "app.start",
                mustel_core::activity::Status::Info,
            )
            .with_detail(format!("Mustel {} (gpui)", env!("CARGO_PKG_VERSION"))),
        );
    }

    let platform = build_platform()?;
    let app = Application::with_platform(platform).with_assets(icons::MustelAssets);
    let (raw_model, rx) = AppModel::new(runtime);

    app.run(move |cx: &mut App| {
        fonts::install_embedded(cx);
        gpui_component::init(cx);
        shell::bind_keys(cx);

        let initial_theme = raw_model.prefs.theme;
        let initial_fonts = raw_model.chosen_fonts.clone();
        let model = cx.new(|_cx| raw_model);
        let _ = fonts::apply(&initial_fonts, cx);

        let options = window_options(cx);
        let open = cx.open_window(options, move |window, cx| {
            theme::apply(initial_theme, Some(window), cx);
            let view = cx.new(|cx| ShellView::new(model, rx, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        });
        cx.spawn(async move |_cx| {
            if let Err(error) = open.await {
                eprintln!("gpui open_window failed: {error:#}");
            }
        })
        .detach();

        cx.activate(true);
    });

    if let Some(store) = &log {
        let _ = store.append(&mustel_core::activity::Entry::new(
            mustel_core::activity::Area::App,
            "app.stop",
            mustel_core::activity::Status::Info,
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O ícone PNG embutido decodifica em RGBA válido para a janela GPUI.
    /// CONTRACT: IF-213
    #[test]
    fn gpui_window_icon_decodes_valid_rgba() {
        let icon = window_icon().expect("o ícone do Mustel precisa decodificar");
        assert!(icon.width() >= 64 && icon.height() >= 64);
        assert_eq!(
            icon.as_raw().len(),
            (icon.width() as usize) * (icon.height() as usize) * 4
        );
    }

    /// O `app_id` da janela GPUI casa com `assets/mustel.desktop` (ícone no Wayland).
    /// CONTRACT: IF-257
    #[test]
    fn gpui_app_id_matches_desktop_entry() {
        assert_eq!(crate::APP_ID, "mustel");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(format!("{}.desktop", crate::APP_ID));
        assert!(path.exists(), "mustel.desktop deve existir");
        let desktop = include_str!("../../assets/mustel.desktop");
        assert!(desktop.contains("Icon=mustel"));
        assert!(desktop.contains("Exec=mustel gui"));
    }
}

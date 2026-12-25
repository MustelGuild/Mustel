//! Tema claro/escuro/sistema e cores semânticas do backend GPUI.

use gpui::{App, Hsla, Window, rgb};
use gpui_component::{ActiveTheme as _, Theme as ComponentTheme, ThemeMode};
use mustel_core::config::model::GuiTheme;

/// Âmbar de alerta sobre fundo claro (WCAG AA ≥ 4.5:1 sobre `0xfafafa`).
const ALERT_LIGHT: u32 = 0x92690a;
/// Âmbar de alerta sobre fundo escuro (WCAG AA ≥ 4.5:1 sobre `0x18181b`).
const ALERT_DARK: u32 = 0xebbe64;

/// Verde de sucesso sobre fundo claro (WCAG AA ≥ 4.5:1 sobre `0xfafafa`).
const SUCCESS_LIGHT: u32 = 0x157347;
/// Verde de sucesso sobre fundo escuro (WCAG AA ≥ 4.5:1 sobre `0x18181b`).
const SUCCESS_DARK: u32 = 0x7ed9a0;

/// Resolve o modo do `gpui-component` a partir da preferência do produto e do modo do SO.
pub fn resolved_mode(theme: GuiTheme, system_is_dark: bool) -> ThemeMode {
    match theme {
        GuiTheme::Dark => ThemeMode::Dark,
        GuiTheme::System if system_is_dark => ThemeMode::Dark,
        GuiTheme::Light | GuiTheme::System => ThemeMode::Light,
    }
}

/// Aplica o tema escolhido na janela/aplicação.
///
/// `System` acompanha a aparência atual do sistema operacional via `sync_system_appearance`.
pub fn apply(theme: GuiTheme, window: Option<&mut Window>, cx: &mut App) {
    match theme {
        GuiTheme::Light => ComponentTheme::change(ThemeMode::Light, window, cx),
        GuiTheme::Dark => ComponentTheme::change(ThemeMode::Dark, window, cx),
        GuiTheme::System => ComponentTheme::sync_system_appearance(window, cx),
    }
}

/// Cor de alerta (ex.: base barrada por `excludePatterns`), respeitando o contraste do tema.
pub fn alert_color(dark: bool) -> Hsla {
    rgb(if dark { ALERT_DARK } else { ALERT_LIGHT }).into()
}

/// Cor de sucesso (ação concluída, toast positivo), respeitando o contraste do tema.
pub fn success_color(dark: bool) -> Hsla {
    rgb(if dark { SUCCESS_DARK } else { SUCCESS_LIGHT }).into()
}

/// Cor de erro do tema ativo.
pub fn danger_color(cx: &App) -> Hsla {
    cx.theme().danger
}

/// Cor de aviso do tema ativo.
pub fn warning_color(cx: &App) -> Hsla {
    cx.theme().warning
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(hex: u32) -> f32 {
        let channel = |shift: u32| {
            let value = ((hex >> shift) & 0xff) as f32 / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast_ratio(fg: u32, bg: u32) -> f32 {
        let a = relative_luminance(fg);
        let b = relative_luminance(bg);
        let (lighter, darker) = if a > b { (a, b) } else { (b, a) };
        (lighter + 0.05) / (darker + 0.05)
    }

    /// Cada preferência do produto resolve corretamente no `ThemeMode`.
    /// CONTRACT: IF-243
    #[test]
    fn resolved_mode_maps_every_gui_theme() {
        assert_eq!(resolved_mode(GuiTheme::Light, true), ThemeMode::Light);
        assert_eq!(resolved_mode(GuiTheme::Dark, false), ThemeMode::Dark);
        assert_eq!(resolved_mode(GuiTheme::System, false), ThemeMode::Light);
        assert_eq!(resolved_mode(GuiTheme::System, true), ThemeMode::Dark);
    }

    /// Cores semânticas de alerta e sucesso mantêm contraste WCAG AA ≥ 4.5:1 nos dois fundos.
    /// CONTRACT: IF-243
    #[test]
    fn semantic_colors_meet_wcag_aa_contrast() {
        const LIGHT_BG: u32 = 0xfafafa;
        const DARK_BG: u32 = 0x18181b;

        assert!(contrast_ratio(ALERT_LIGHT, LIGHT_BG) >= 4.5);
        assert!(contrast_ratio(ALERT_DARK, DARK_BG) >= 4.5);
        assert!(contrast_ratio(SUCCESS_LIGHT, LIGHT_BG) >= 4.5);
        assert!(contrast_ratio(SUCCESS_DARK, DARK_BG) >= 4.5);
    }
}

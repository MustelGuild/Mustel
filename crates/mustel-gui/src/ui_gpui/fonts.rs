//! Fontes embutidas, enumeração do sistema e escala tipográfica do backend GPUI.

use std::borrow::Cow;

use gpui::{App, SharedString, px};
use gpui_component::Theme as ComponentTheme;

use crate::state::fonts_choice::{Chosen, EMBEDDED_MONO, FIRA_CODE, clamp_scale, embedded_bytes};

/// Tamanho base da fonte de interface, em pixels.
pub const DEFAULT_UI_FONT_SIZE: f32 = 14.0;

/// Tamanho base da fonte monoespaçada do editor, em pixels.
pub const DEFAULT_MONO_FONT_SIZE: f32 = 13.5;

/// Nome de família da fonte monoespaçada embutida.
pub const FIRA_CODE_FAMILY: &str = "Fira Code";

/// Famílias e tamanhos já validados e escalados.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFonts {
    /// Família da interface (`None` mantém o padrão do `gpui-component`).
    pub ui_family: Option<String>,
    /// Família monoespaçada aplicada ao editor e visualizadores.
    pub mono_family: String,
    /// Tamanho final da interface em pixels.
    pub ui_size: f32,
    /// Tamanho final da fonte monoespaçada em pixels.
    pub mono_size: f32,
}

/// Registra a fonte `Fira Code` embutida no sistema de texto do GPUI.
pub fn install_embedded(cx: &App) {
    let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(FIRA_CODE)]);
}

/// Lista as famílias de fonte instaladas no sistema, ordenadas e sem duplicatas.
pub fn system_families(cx: &App) -> Vec<String> {
    let mut names: Vec<String> = cx
        .text_system()
        .all_font_names()
        .into_iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// Valida as escolhas do usuário contra as fontes disponíveis e calcula os tamanhos escalados.
pub fn resolve(chosen: &Chosen, available: &[String]) -> (ResolvedFonts, Vec<String>) {
    let scale = clamp_scale(chosen.scale);
    let mut warnings = Vec::new();

    let exists = |name: &str| {
        embedded_bytes(name).is_some()
            || available
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(name))
    };

    let ui_family = match chosen.interface.as_deref() {
        Some(name) if exists(name) => {
            if name == EMBEDDED_MONO || name.eq_ignore_ascii_case(FIRA_CODE_FAMILY) {
                Some(FIRA_CODE_FAMILY.to_string())
            } else {
                Some(name.to_string())
            }
        }
        Some(name) => {
            warnings.push(format!("Font '{name}' was not found; using the default."));
            None
        }
        None => None,
    };

    let mono_family = match chosen.editor.as_deref() {
        None => FIRA_CODE_FAMILY.to_string(),
        Some(name) if name == EMBEDDED_MONO || name.eq_ignore_ascii_case(FIRA_CODE_FAMILY) => {
            FIRA_CODE_FAMILY.to_string()
        }
        Some(name) if exists(name) => name.to_string(),
        Some(name) => {
            warnings.push(format!("Font '{name}' was not found; using the default."));
            FIRA_CODE_FAMILY.to_string()
        }
    };

    (
        ResolvedFonts {
            ui_family,
            mono_family,
            ui_size: DEFAULT_UI_FONT_SIZE * scale,
            mono_size: DEFAULT_MONO_FONT_SIZE * scale,
        },
        warnings,
    )
}

/// Aplica fontes e escala no tema global do `gpui-component`, devolvendo eventuais avisos.
pub fn apply(chosen: &Chosen, cx: &mut App) -> Vec<String> {
    let available = system_families(cx);
    let (resolved, warnings) = resolve(chosen, &available);

    ComponentTheme::update(cx, |theme| {
        if let Some(ui_family) = resolved.ui_family {
            theme.font_family = SharedString::from(ui_family);
        }
        theme.mono_font_family = SharedString::from(resolved.mono_family);
        theme.font_size = px(resolved.ui_size);
        theme.mono_font_size = px(resolved.mono_size);
    });

    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sem escolha explícita, o editor usa `Fira Code` embutida.
    #[test]
    fn resolve_uses_fira_code_by_default() {
        let (resolved, warnings) = resolve(&Chosen::default(), &[]);
        assert!(warnings.is_empty());
        assert_eq!(resolved.ui_family, None);
        assert_eq!(resolved.mono_family, FIRA_CODE_FAMILY);
        assert!((resolved.ui_size - DEFAULT_UI_FONT_SIZE).abs() < 0.01);
        assert!((resolved.mono_size - DEFAULT_MONO_FONT_SIZE).abs() < 0.01);
    }

    /// Fonte ausente gera aviso e cai de volta no padrão sem falhar.
    #[test]
    fn resolve_warns_and_falls_back_for_missing_font() {
        let chosen = Chosen {
            interface: Some("NoSuchUiFont".to_string()),
            editor: Some("NoSuchMonoFont".to_string()),
            scale: 1.0,
        };
        let (resolved, warnings) = resolve(&chosen, &["Inter".to_string()]);
        assert_eq!(warnings.len(), 2);
        assert_eq!(resolved.ui_family, None);
        assert_eq!(resolved.mono_family, FIRA_CODE_FAMILY);
    }

    /// A escala respeita os limites mínimo e máximo.
    #[test]
    fn resolve_scales_font_sizes_within_bounds() {
        let (high, _) = resolve(
            &Chosen {
                scale: 9.0,
                ..Chosen::default()
            },
            &[],
        );
        let (low, _) = resolve(
            &Chosen {
                scale: 0.1,
                ..Chosen::default()
            },
            &[],
        );
        assert!(high.ui_size > DEFAULT_UI_FONT_SIZE);
        assert!(low.ui_size < DEFAULT_UI_FONT_SIZE);
        assert!(high.ui_size <= DEFAULT_UI_FONT_SIZE * 2.0);
        assert!(low.ui_size >= DEFAULT_UI_FONT_SIZE * 0.5);
    }
}

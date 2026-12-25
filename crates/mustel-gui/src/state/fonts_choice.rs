//! Preferências puras de fonte e piso mínimo da janela.
//!
//! Este módulo não conhece nenhum backend gráfico: guarda os nomes de família escolhidos, os bytes
//! da fonte mono embutida (`Fira Code`), a faixa de escala aceita e as dimensões mínimas fixas da
//! janela principal.

use mustel_core::config::model::{DEFAULT_FONT_SCALE, GuiPrefs, MAX_FONT_SCALE, MIN_FONT_SCALE};

/// Fonte mono embutida (editor de SQL).
pub const FIRA_CODE: &[u8] = include_bytes!("../../assets/fonts/FiraCode-Regular.ttf");

/// Nome apresentado no combo para a fonte embutida do editor.
pub const EMBEDDED_MONO: &str = "Fira Code (embutida)";

/// Nome apresentado no combo para a fonte embutida da interface.
pub const EMBEDDED_PROPORTIONAL: &str = "Ubuntu-Light (embutida)";

/// Largura mínima da janela, em pontos, independente da escala da fonte.
pub const MIN_WINDOW_WIDTH: f32 = 880.0;

/// Altura mínima da janela, em pontos, independente da escala da fonte.
pub const MIN_WINDOW_HEIGHT: f32 = 560.0;

/// O que aplicar na janela, já resolvido a partir das preferências.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    /// Família da interface (`None` = embutida).
    pub interface: Option<String>,
    /// Família do editor (`None` = embutida).
    pub editor: Option<String>,
    /// Escala já dentro da faixa aceita.
    pub scale: f32,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            interface: None,
            editor: None,
            scale: DEFAULT_FONT_SCALE,
        }
    }
}

impl Chosen {
    /// Lê as preferências gravadas, tratando vazio como "embutida".
    pub fn from_prefs(prefs: Option<&GuiPrefs>) -> Self {
        let Some(prefs) = prefs else {
            return Self::default();
        };
        Self {
            interface: normalise(&prefs.interface_font),
            editor: normalise(&prefs.editor_font),
            scale: prefs.clamped_scale(),
        }
    }

    /// As preferências para gravar (vazio volta a ser `None`).
    ///
    /// Escreve **só** a aparência dentro da seção já existente: a lista de queries de seleção viaja
    /// no mesmo objeto e não pode sumir quando alguém troca a fonte.
    pub fn apply_to(&self, prefs: &mut GuiPrefs) {
        prefs.interface_font = normalise(&self.interface);
        prefs.editor_font = normalise(&self.editor);
        prefs.font_scale = self.scale;
    }
}

fn normalise(name: &Option<String>) -> Option<String> {
    name.as_ref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Escala presa na faixa aceita (a tela usa antes de gravar).
pub fn clamp_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(MIN_FONT_SCALE, MAX_FONT_SCALE)
    } else {
        DEFAULT_FONT_SCALE
    }
}

/// Bytes da família pedida, quando ela é uma das embutidas.
pub fn embedded_bytes(family: &str) -> Option<&'static [u8]> {
    if family == EMBEDDED_MONO || family.eq_ignore_ascii_case("fira code") {
        return Some(FIRA_CODE);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ida e volta das preferências: o que a tela escolhe é o que vai para o arquivo.
    ///
    /// CONTRACT: IF-219
    #[test]
    fn prefs_round_trip_through_the_chosen_value() {
        let chosen = Chosen {
            interface: Some("  Segoe UI  ".to_string()),
            editor: Some(String::new()),
            scale: 1.1,
        };
        let mut prefs = GuiPrefs::default();
        chosen.apply_to(&mut prefs);

        assert_eq!(prefs.interface_font.as_deref(), Some("Segoe UI"), "apara");
        assert_eq!(prefs.editor_font, None, "vazio vira ausência");
        assert_eq!(
            Chosen::from_prefs(Some(&prefs)),
            Chosen {
                interface: Some("Segoe UI".to_string()),
                editor: None,
                scale: 1.1,
            }
        );
    }

    /// Escala absurda ou não finita é presa na faixa aceita.
    ///
    /// CONTRACT: IF-220
    #[test]
    fn clamp_scale_bounds_invalid_values() {
        assert_eq!(clamp_scale(10.0), MAX_FONT_SCALE);
        assert_eq!(clamp_scale(0.01), MIN_FONT_SCALE);
        assert_eq!(clamp_scale(f32::NAN), DEFAULT_FONT_SCALE);
        assert_eq!(clamp_scale(f32::INFINITY), DEFAULT_FONT_SCALE);
        assert_eq!(clamp_scale(1.1), 1.1);
    }

    /// A fonte mono embutida resolve tanto pelo rótulo do combo quanto pelo nome da família.
    #[test]
    fn embedded_bytes_resolves_fira_code() {
        assert_eq!(embedded_bytes(EMBEDDED_MONO), Some(FIRA_CODE));
        assert_eq!(embedded_bytes("Fira Code"), Some(FIRA_CODE));
        assert_eq!(embedded_bytes("fira code"), Some(FIRA_CODE));
        assert_eq!(embedded_bytes("Fonte Inexistente"), None);
    }
}

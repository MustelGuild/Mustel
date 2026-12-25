//! Botão `Test` com estados ocioso, executando (loading) e resultado temporário (check/X).

use std::time::{Duration, Instant};

use gpui::{App, ClickEvent, Styled as _, Window, px};
use gpui_component::button::{Button, ButtonVariants as _};

use crate::ui_gpui::icons::{AppIcon, icon};

/// Duração do feedback visual (check ou X) antes de voltar ao rótulo inicial.
pub const FEEDBACK: Duration = Duration::from_secs(2);

/// Fase armazenada do botão `Test`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TestPhase {
    /// Pronto para disparar novo teste.
    #[default]
    Idle,
    /// Teste em andamento.
    Running,
    /// Teste concluído em `finished_at`.
    Done {
        /// `true` para sucesso, `false` para erro.
        ok: bool,
        /// Instante de término para expirar de volta a `Idle`.
        finished_at: Instant,
    },
}

/// Fase efetiva após avaliar a expiração de [`FEEDBACK`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectivePhase {
    /// Exibe o rótulo normal.
    Idle,
    /// Exibe spinner e fica desabilitado.
    Running,
    /// Exibe check ou X.
    Done {
        /// `true` para sucesso, `false` para erro.
        ok: bool,
    },
}

impl TestPhase {
    /// Resolve o estado exibido em `now` (expira `Done` após [`FEEDBACK`]).
    pub fn effective(&self, now: Instant) -> EffectivePhase {
        match *self {
            Self::Idle => EffectivePhase::Idle,
            Self::Running => EffectivePhase::Running,
            Self::Done { ok, finished_at } => {
                if now.saturating_duration_since(finished_at) >= FEEDBACK {
                    EffectivePhase::Idle
                } else {
                    EffectivePhase::Done { ok }
                }
            }
        }
    }
}

/// Renderiza o botão `Test` com largura mínima fixa para não deslocar botões vizinhos.
pub fn test_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    phase: &TestPhase,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let effective = phase.effective(Instant::now());
    let base = Button::new(id).min_w(px(76.)).outline().on_click(on_click);

    match effective {
        EffectivePhase::Idle => base.label(label),
        EffectivePhase::Running => base.loading(true).label(label),
        EffectivePhase::Done { ok: true } => base.icon(icon(AppIcon::Check)).tooltip("Succeeded"),
        EffectivePhase::Done { ok: false } => {
            base.danger().icon(icon(AppIcon::Cross)).tooltip("Failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O resultado temporário volta a `Idle` depois de [`FEEDBACK`].
    #[test]
    fn done_phase_expires_back_to_idle() {
        let start = Instant::now();
        let phase = TestPhase::Done {
            ok: true,
            finished_at: start,
        };
        assert_eq!(phase.effective(start), EffectivePhase::Done { ok: true });
        assert_eq!(
            phase.effective(start + Duration::from_secs(1)),
            EffectivePhase::Done { ok: true }
        );
        assert_eq!(phase.effective(start + FEEDBACK), EffectivePhase::Idle);
    }
}

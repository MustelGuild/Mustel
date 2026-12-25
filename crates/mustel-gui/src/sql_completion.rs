//! Ligação entre o editor de SQL e o motor de sugestão do núcleo.
//!
//! O `CompletionPopup` do egui faz três perguntas ao aplicativo, e as três ficam aqui — fora da tela
//! e testáveis sem janela:
//!
//! - **onde começa a palavra** ([`word_boundary`]): o popup pergunta se um caractere *separa* palavras,
//!   o inverso do que o motor pergunta. A regra vem do núcleo ([`completion::is_word_boundary`]), para
//!   que o trecho substituído seja exatamente o que o motor leu;
//! - **quando abrir** ([`wants_suggestions`] e [`Trigger`]): começo de um token (`FROM |`), qualquer
//!   letra digitada ou `Ctrl+Space`;
//! - **como pedir sob demanda** ([`force_requested`]): lê os modificadores do próprio evento de tecla.
//!
//! [`Trigger`] existe porque a pergunta é feita **a cada quadro**: o atalho só acontece no quadro da
//! tecla e o aceite só no quadro do `Tab`. Sem memória entre quadros, o `Ctrl+Space` abria e fechava
//! no quadro seguinte, e o texto aceito reabria a lista com ele mesmo na frente.

use egui::{CompletionQuery, Event, InputState, Key, Suggestion};
use mustel_core::usecases::schema::Schema;

pub use crate::state::completion_core::word_boundary;
use crate::state::completion_core::{self, CompletionInput};

/// Id do editor de SQL.
///
/// O `TextEdit` e o popup compartilham este id: é nele que o egui guarda o cursor, o foco e o estado
/// do popup. Precisa ser **estável entre quadros** — [`egui::Id::unique`] é, porque usa sementes
/// fixas; um id novo a cada quadro perderia o foco e o cursor.
pub fn id() -> egui::Id {
    egui::Id::unique("sql_completion")
}

/// Converte a consulta do `egui` para a representação pura do núcleo de completion.
fn to_input<'a>(query: &'a CompletionQuery<'a>) -> CompletionInput<'a> {
    CompletionInput {
        text: query.text,
        word: query.word,
        word_start: query.word_range.start.0,
        word_end: query.word_range.end.0,
    }
}

/// `Ctrl+Space` foi pedido neste quadro?
///
/// Lê os modificadores **do próprio evento** de tecla, não de [`InputState::modifiers`]: o evento
/// carrega o estado do instante da digitação, que é o que o backend (winit) preenche — `command` no
/// Mac, `command` = `ctrl` nas outras plataformas. O estado do quadro só fica correto se um
/// `ModifiersChanged` tiver chegado antes, e é isso que fazia o atalho morrer em silêncio.
pub fn force_requested(input: &InputState) -> bool {
    input.events.iter().any(|event| {
        matches!(
            event,
            Event::Key {
                key: Key::Space,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command || modifiers.ctrl
        )
    })
}

/// O popup deve consultar o motor neste quadro?
/// CONTRACT: IF-210
pub fn wants_suggestions(query: &CompletionQuery<'_>, force: bool) -> bool {
    completion_core::wants_suggestions(&to_input(query), force)
}

/// Candidatos do motor, prontos para o popup.
pub fn suggestions(query: &CompletionQuery<'_>, schema: &Schema) -> Vec<Suggestion> {
    completion_core::suggestions(&to_input(query), schema)
        .into_iter()
        .map(|candidate| match candidate.detail {
            Some(detail) => Suggestion::new(candidate.insert).description(detail),
            None => Suggestion::new(candidate.insert),
        })
        .collect()
}

/// O que o popup mostra: os candidatos do motor, ou nada quando não é hora de sugerir.
pub fn candidates(
    trigger: &mut Trigger,
    query: &CompletionQuery<'_>,
    schema: Option<&Schema>,
    force: bool,
) -> Vec<Suggestion> {
    let wanted = trigger.wants(query, force);
    let Some(schema) = schema else {
        return Vec::new();
    };

    if wanted {
        suggestions(query, schema)
    } else {
        Vec::new()
    }
}

/// Adaptador do gatilho puro de autocompletar para `CompletionQuery` do `egui`.
#[derive(Default)]
pub struct Trigger(completion_core::Trigger);

impl Trigger {
    /// O popup deve consultar o motor neste quadro? (atualiza a memória do atalho e do aceite)
    pub fn wants(&mut self, query: &CompletionQuery<'_>, force: bool) -> bool {
        self.0.wants(&to_input(query), force)
    }

    /// Registra o que o popup devolveu: um texto aceito fecha a lista até o próximo movimento.
    pub fn record_accepted(&mut self, accepted: bool) {
        self.0.record_accepted(accepted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::text::CharIndex;

    fn query<'a>(text: &'a str, start: usize, end: usize) -> CompletionQuery<'a> {
        CompletionQuery {
            text,
            word: &text[start..end],
            word_range: CharIndex(start)..CharIndex(end),
        }
    }

    #[test]
    fn adapter_delegates_to_completion_core() {
        let mut trigger = Trigger::default();
        let sql = "SELECT * FROM ";
        assert!(wants_suggestions(&query(sql, 14, 14), false));
        assert!(trigger.wants(&query(sql, 14, 14), false));
        trigger.record_accepted(true);
        assert!(!trigger.wants(&query("SELECT * FROM t", 14, 15), false));
    }

    #[test]
    fn force_requested_reads_event_modifiers() {
        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        });
        assert!(force_requested(&input));
    }
}

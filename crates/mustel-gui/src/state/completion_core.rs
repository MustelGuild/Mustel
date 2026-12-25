//! Núcleo puro de autocompletar SQL, independente de biblioteca gráfica.
//!
//! Concentra a regra de fronteira de palavra, a decisão de abertura do popup, o gatilho com memória
//! entre quadros e a conversão das sugestões do `mustel-core`.

use mustel_core::completion;
use mustel_core::usecases::schema::Schema;

/// Contexto da palavra sob o cursor no editor de SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompletionInput<'a> {
    /// Texto completo do editor.
    pub text: &'a str,
    /// Fatia correspondente à palavra atual.
    pub word: &'a str,
    /// Início da palavra em caracteres (inclusive).
    pub word_start: usize,
    /// Fim da palavra em caracteres (exclusivo).
    pub word_end: usize,
}

impl<'a> CompletionInput<'a> {
    /// `true` quando a palavra começa no primeiro caractere do texto.
    pub fn is_at_start(&self) -> bool {
        self.word_start == 0
    }

    /// Constrói a consulta a partir do cursor medido em **caracteres**.
    pub fn from_cursor(text: &'a str, cursor_char: usize) -> Self {
        let mut char_positions: Vec<(usize, char)> = text.char_indices().collect();
        let total_chars = char_positions.len();
        let end_char = cursor_char.min(total_chars);

        let mut start_char = end_char;
        while start_char > 0 {
            let previous = char_positions[start_char - 1].1;
            if word_boundary(previous) {
                break;
            }
            start_char -= 1;
        }

        let start_byte = if start_char < total_chars {
            char_positions[start_char].0
        } else {
            text.len()
        };
        let end_byte = if end_char < total_chars {
            char_positions[end_char].0
        } else {
            text.len()
        };
        char_positions.clear();

        Self {
            text,
            word: &text[start_byte..end_byte],
            word_start: start_char,
            word_end: end_char,
        }
    }

    /// Constrói a consulta a partir de um deslocamento em **bytes** (ajustando para fronteira UTF-8).
    pub fn from_byte_offset(text: &'a str, cursor_byte: usize) -> Self {
        let mut clamped = cursor_byte.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let cursor_char = text[..clamped].chars().count();
        Self::from_cursor(text, cursor_char)
    }
}

/// Sugestão devolvida pelo motor de autocompletar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionItem {
    /// Texto a inserir no editor.
    pub insert: String,
    /// Detalhe opcional (ex.: tipo da coluna ou assinatura da função).
    pub detail: Option<String>,
}

/// Fronteira de palavra do autocomplete (a regra é a do núcleo, ver [`completion::is_word_boundary`]).
pub fn word_boundary(character: char) -> bool {
    completion::is_word_boundary(character)
}

/// O popup deve consultar o motor neste instante?
///
/// Abre no **começo de um token** (palavra vazia depois de um separador, como em `FROM |`) e a partir
/// da **primeira letra** digitada. A exceção é o começo do texto com o editor vazio — nesse caso só
/// `Ctrl+Space` (`force = true`) abre.
/// CONTRACT: IF-210
pub fn wants_suggestions(input: &CompletionInput<'_>, force: bool) -> bool {
    force || !(input.word.is_empty() && input.is_at_start())
}

/// Candidatos do motor para a entrada informada.
///
/// O cursor que o motor recebe é o **fim da palavra** identificada: assim o trecho substituído é o
/// mesmo que o motor usou para filtrar.
pub fn suggestions(input: &CompletionInput<'_>, schema: &Schema) -> Vec<SuggestionItem> {
    completion::suggest(input.text, input.word_end, schema)
        .into_iter()
        .map(|candidate| SuggestionItem {
            insert: candidate.insert,
            detail: candidate.detail,
        })
        .collect()
}

/// O que o popup mostra: os candidatos do motor, ou nada quando não é hora de sugerir.
///
/// Sem esquema carregado não há o que sugerir, mas o [`Trigger`] é atualizado do mesmo jeito.
pub fn candidates(
    trigger: &mut Trigger,
    input: &CompletionInput<'_>,
    schema: Option<&Schema>,
    force: bool,
) -> Vec<SuggestionItem> {
    let wanted = trigger.wants(input, force);
    let Some(schema) = schema else {
        return Vec::new();
    };

    if wanted {
        suggestions(input, schema)
    } else {
        Vec::new()
    }
}

/// Memória entre quadros para evitar que o popup abra e feche em seguida.
///
/// - `Ctrl+Space` vale enquanto o cursor não sair de onde foi pressionado;
/// - depois de aceitar, a lista não reabre com a palavra recém-inserida.
#[derive(Default)]
pub struct Trigger {
    anchor: Option<(WordRange, Mode)>,
    just_accepted: bool,
}

type WordRange = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Forced,
    Accepted,
}

impl Trigger {
    /// O popup deve consultar o motor neste instante? (atualiza a memória do atalho e do aceite)
    pub fn wants(&mut self, input: &CompletionInput<'_>, force: bool) -> bool {
        let at = (input.word_start, input.word_end);

        if std::mem::take(&mut self.just_accepted) {
            self.anchor = Some((at, Mode::Accepted));
            return false;
        }

        if force {
            self.anchor = Some((at, Mode::Forced));
            return true;
        }

        match self.anchor {
            Some((anchor, Mode::Forced)) if anchor == at => return true,
            Some((anchor, Mode::Accepted)) if anchor == at => return false,
            _ => self.anchor = None,
        }

        wants_suggestions(input, false)
    }

    /// Registra que uma sugestão foi aceita para não reabrir a lista na mesma posição.
    pub fn record_accepted(&mut self, accepted: bool) {
        if accepted {
            self.just_accepted = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str, start: usize, end: usize) -> CompletionInput<'_> {
        CompletionInput {
            text,
            word: &text[start..end],
            word_start: start,
            word_end: end,
        }
    }

    /// O popup abre no começo do token e a partir da primeira letra.
    ///
    /// CONTRACT: IF-210
    #[test]
    fn it_opens_at_the_start_of_a_token_and_on_the_first_letter() {
        let sql = "SELECT * FROM ";
        assert!(wants_suggestions(&query(sql, 14, 14), false), "FROM |");

        let sql = "SELECT * FROM t";
        assert!(wants_suggestions(&query(sql, 14, 15), false), "FROM t");

        let sql = "SELECT * FROM test";
        assert!(wants_suggestions(&query(sql, 14, 18), false), "FROM test");
    }

    /// No começo do texto vazio, só `Ctrl+Space` abre.
    ///
    /// CONTRACT: IF-210
    #[test]
    fn it_only_opens_at_the_start_of_the_text_on_demand() {
        assert!(!wants_suggestions(&query("", 0, 0), false), "editor vazio");
        assert!(wants_suggestions(&query("", 0, 0), true), "Ctrl+Space");
    }

    /// `Ctrl+Space` mantém a lista aberta nos quadros seguintes.
    ///
    /// CONTRACT: IF-210
    #[test]
    fn ctrl_space_keeps_the_list_open_while_the_cursor_does_not_move() {
        let mut trigger = Trigger::default();
        let sql = "";

        assert!(
            trigger.wants(&query(sql, 0, 0), true),
            "o quadro da tecla abre"
        );
        for _ in 0..3 {
            assert!(
                trigger.wants(&query(sql, 0, 0), false),
                "e os seguintes continuam abertos"
            );
        }

        assert!(trigger.wants(&query("s", 0, 1), false), "uma letra abre");
    }

    /// O `Ctrl+Space` vale só onde foi pressionado: mover o cursor expira o pedido.
    ///
    /// CONTRACT: IF-210
    #[test]
    fn the_forced_request_expires_when_the_cursor_moves() {
        let mut trigger = Trigger::default();
        assert!(trigger.wants(&query("SELECT 1", 8, 8), true));
        assert!(trigger.wants(&query("SELECT 1", 8, 8), false));
        assert!(
            !trigger.wants(&query("SELECT 1", 0, 0), false),
            "no começo do texto o pedido antigo não vale mais"
        );
    }

    /// Depois de aceitar, a lista não reabre com a palavra recém-inserida.
    #[test]
    fn an_accepted_suggestion_does_not_reopen_the_list() {
        let mut trigger = Trigger::default();

        assert!(trigger.wants(&query("SELECT * FROM ", 14, 14), false));
        trigger.record_accepted(true);

        let sql = "SELECT * FROM bench_bkp";
        assert!(!trigger.wants(&query(sql, 14, 23), false), "não reabre");
        assert!(!trigger.wants(&query(sql, 14, 23), false), "nem depois");

        let sql = "SELECT * FROM bench_bkp ";
        assert!(
            trigger.wants(&query(sql, 24, 24), false),
            "espaço depois da tabela"
        );
    }

    /// `Ctrl+Space` depois de um aceite reabre na mesma posição.
    #[test]
    fn a_new_ctrl_space_reopens_after_an_accept() {
        let mut trigger = Trigger::default();
        let sql = "SELECT * FROM bench_bkp";
        trigger.wants(&query(sql, 14, 14), false);
        trigger.record_accepted(true);
        assert!(!trigger.wants(&query(sql, 14, 23), false));
        assert!(
            trigger.wants(&query(sql, 14, 23), true),
            "o atalho vence a pausa do aceite"
        );
    }

    /// Sem esquema carregado não há sugestão — e o gatilho não fica com estado pendurado.
    #[test]
    fn without_a_schema_the_trigger_is_still_updated() {
        let mut trigger = Trigger::default();
        let sql = "SELECT * FROM ";

        assert!(
            candidates(&mut trigger, &query(sql, 14, 14), None, false).is_empty(),
            "sem esquema, nada a sugerir"
        );

        assert!(candidates(&mut trigger, &query(sql, 14, 14), None, true).is_empty());
        let schema = Schema::default();
        let _ = candidates(&mut trigger, &query(sql, 14, 14), Some(&schema), false);
        assert!(
            trigger.wants(&query(sql, 14, 14), false),
            "o pedido do atalho sobrevive à falta do esquema"
        );
    }

    /// `from_cursor` e `from_byte_offset` respeitam fronteiras UTF-8 em caracteres multibyte.
    #[test]
    fn cursor_helpers_handle_multibyte_utf8() {
        let sql = "SELECT 'ação' FROM clientes";
        let end_byte = sql.len();
        let input = CompletionInput::from_byte_offset(sql, end_byte);
        assert_eq!(input.word, "clientes");
        assert_eq!(input.word_end, sql.chars().count());
        assert_eq!(input.word_start, sql.chars().count() - "clientes".len());

        // Um byte no meio de `ç` recua para a fronteira anterior sem entrar em pânico.
        let mid_byte = sql.find('ç').expect("caractere presente") + 1;
        let safe = CompletionInput::from_byte_offset(sql, mid_byte);
        assert!(safe.word_end <= sql.chars().count());
    }
}

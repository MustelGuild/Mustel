//! Estado puro da fila de toasts e das regras de temporização.
//!
//! Mantém o ciclo de vida completo (inserção, deduplicação, pausa no hover, teto de visíveis,
//! persistentes com barra de progresso, substituição e remoção) sem depender de biblioteca gráfica.

/// Tempo que o toast comum fica na tela, sem contar o hover (segundos).
pub const DURATION: f32 = 4.0;

/// Erro merece mais tempo de leitura que um "salvo" (segundos).
pub const ERROR_DURATION: f32 = 6.0;

/// Teto para o intervalo entre quadros no relógio do toast (segundos).
///
/// Uma janela sem foco pode dormir e o quadro que a acorda não pode consumir o prazo inteiro.
pub const MAX_STEP: f32 = 0.1;

/// Quantos balões ficam na tela; passando disso, o mais antigo não-sticky começa a sair.
pub const MAX_VISIBLE: usize = 4;

/// O tom do recado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Informação neutra (update disponível, progresso).
    Info,
    /// Ação concluída.
    Success,
    /// Algo impede ou degrada a ação.
    Warning,
    /// A ação falhou.
    Error,
}

impl Kind {
    /// Quanto tempo este tom fica na tela.
    pub fn duration(self) -> f32 {
        match self {
            Kind::Error => ERROR_DURATION,
            Kind::Info | Kind::Success | Kind::Warning => DURATION,
        }
    }
}

/// Identificador estável de um toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToastId(u64);

impl ToastId {
    /// Valor numérico interno do identificador.
    pub fn raw(self) -> u64 {
        self.0
    }
}

/// O que o usuário fez com um toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastEvent {
    /// Clicou no botão de ação (ex.: `Update`).
    Action(ToastId),
    /// Clicou no botão de fechar.
    Closed(ToastId),
}

/// Um recado na fila.
#[derive(Debug, Clone)]
pub struct Toast {
    id: u64,
    message: String,
    kind: Kind,
    remaining: f32,
    total: f32,
    last_time: Option<f64>,
    closing: bool,
    sticky: bool,
    action: Option<String>,
    progress: Option<f32>,
}

impl Toast {
    /// Cria um toast comum com a duração padrão do seu tom.
    pub fn new(id: u64, kind: Kind, message: impl Into<String>) -> Self {
        let duration = kind.duration();
        Self {
            id,
            message: message.into(),
            kind,
            remaining: duration,
            total: duration,
            last_time: None,
            closing: false,
            sticky: false,
            action: None,
            progress: None,
        }
    }

    /// Identificador estável do toast.
    pub fn id(&self) -> ToastId {
        ToastId(self.id)
    }

    /// Mensagem exibida.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Tom do recado.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Segundos que ainda faltam.
    pub fn remaining(&self) -> f32 {
        self.remaining
    }

    /// Segundos totais, para a barra de tempo.
    pub fn total(&self) -> f32 {
        self.total
    }

    /// `true` quando o toast já está saindo.
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// `true` quando o toast não expira sozinho.
    pub fn is_sticky(&self) -> bool {
        self.sticky
    }

    /// Rótulo do botão de ação opcional (ex.: `Update`).
    pub fn action(&self) -> Option<&str> {
        self.action.as_deref()
    }

    /// Progresso explícito (0..1), quando houver.
    pub fn progress(&self) -> Option<f32> {
        self.progress
    }

    /// Marca o toast para saída.
    pub fn mark_closing(&mut self) {
        self.closing = true;
    }

    /// Ajusta manualmente o tempo restante.
    pub fn set_remaining(&mut self, remaining: f32) {
        self.remaining = remaining;
    }

    /// Fração (0..1) exibida na barra inferior.
    pub fn progress_fraction(&self) -> f32 {
        self.progress.unwrap_or_else(|| {
            if self.total > 0.0 {
                (self.remaining / self.total).clamp(0.0, 1.0)
            } else {
                1.0
            }
        })
    }

    /// Indica se a barra inferior deve aparecer.
    pub fn shows_bar(&self) -> bool {
        if self.sticky {
            self.progress.is_some()
        } else {
            true
        }
    }

    /// Avança o relógio. `hovered` pausa a contagem; sticky não conta.
    pub fn tick(&mut self, dt: f32, hovered: bool) {
        if self.closing || hovered || self.sticky {
            return;
        }
        self.remaining -= dt;
        if self.remaining <= 0.0 {
            self.remaining = 0.0;
            self.closing = true;
        }
    }

    /// Avança o relógio usando o instante atual (em segundos), limitado por [`MAX_STEP`].
    pub fn tick_with_time(&mut self, now: f64, hovered: bool) {
        let dt = self
            .last_time
            .map_or(0.0, |last| (now - last).max(0.0) as f32)
            .min(MAX_STEP);
        self.last_time = Some(now);
        self.tick(dt, hovered);
    }
}

/// A fila de toasts da janela.
#[derive(Debug, Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next_id: u64,
}

impl Toasts {
    /// Ação concluída.
    pub fn success(&mut self, message: impl Into<String>) {
        self.notify(Kind::Success, message);
    }

    /// A ação falhou.
    pub fn error(&mut self, message: impl Into<String>) {
        self.notify(Kind::Error, message);
    }

    /// Põe um recado na tela, com o tom de quem chama.
    pub fn notify(&mut self, kind: Kind, message: impl Into<String>) {
        let message = message.into();

        // A mesma mensagem não empilha: reinicia o relógio da que já está na tela.
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|toast| !toast.closing && toast.message == message)
        {
            existing.kind = kind;
            existing.remaining = kind.duration();
            existing.total = kind.duration();
            return;
        }

        self.next_id += 1;
        // O mais novo entra na frente da lista e é desenhado no rodapé; os antigos sobem.
        self.items
            .insert(0, Toast::new(self.next_id, kind, message));
        self.cap();
    }

    /// Um recado persistente, opcionalmente com um botão de ação.
    pub fn sticky(
        &mut self,
        kind: Kind,
        message: impl Into<String>,
        action: Option<&str>,
    ) -> ToastId {
        self.next_id += 1;
        let id = ToastId(self.next_id);
        let mut toast = Toast::new(id.0, kind, message);
        toast.remaining = DURATION;
        toast.total = DURATION;
        toast.sticky = true;
        toast.action = action.map(str::to_string);
        self.items.insert(0, toast);
        self.cap();
        id
    }

    /// Atualiza a barra de progresso de um toast (0..1).
    pub fn set_progress(&mut self, id: ToastId, fraction: f32) {
        if let Some(toast) = self
            .items
            .iter_mut()
            .find(|toast| toast.id == id.0 && !toast.closing)
        {
            toast.progress = Some(fraction.clamp(0.0, 1.0));
        }
    }

    /// Troca o texto, o tom e a ação de um toast que já está na tela.
    pub fn replace(
        &mut self,
        id: ToastId,
        kind: Kind,
        message: impl Into<String>,
        action: Option<&str>,
    ) {
        if let Some(toast) = self
            .items
            .iter_mut()
            .find(|toast| toast.id == id.0 && !toast.closing)
        {
            toast.kind = kind;
            toast.message = message.into();
            toast.action = action.map(str::to_string);
            toast.progress = None;
        }
    }

    /// Remove o toast na hora (sem fade).
    pub fn dismiss(&mut self, id: ToastId) {
        self.items.retain(|toast| toast.id != id.0);
    }

    /// `true` quando não há nada na tela (nem saindo).
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Acesso imutável aos toasts atuais.
    pub fn items(&self) -> &[Toast] {
        &self.items
    }

    /// Acesso mutável à lista interna para renderizadores e testes.
    pub fn items_mut(&mut self) -> &mut Vec<Toast> {
        &mut self.items
    }

    /// Retira os itens atuais para pintura e avanço de relógio.
    pub fn take_items(&mut self) -> Vec<Toast> {
        std::mem::take(&mut self.items)
    }

    /// Reinstala os itens mantidos após a pintura.
    pub fn set_items(&mut self, items: Vec<Toast>) {
        self.items = items;
    }

    /// Remove imediatamente os itens já marcados para saída.
    pub fn remove_closed(&mut self) {
        self.items.retain(|toast| !toast.closing);
    }

    /// Teto de balões: o mais antigo não-sticky começa a sair (com fade), não some de repente.
    fn cap(&mut self) {
        if self.items.len() > MAX_VISIBLE
            && let Some(oldest) = self
                .items
                .iter_mut()
                .rev()
                .find(|toast| !toast.sticky && !toast.closing)
        {
            oldest.closing = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast() -> Toast {
        Toast::new(1, Kind::Success, "Salvo")
    }

    /// Erro fica **6 s** na tela: dá tempo de ler o motivo; um "salvo" continua com 4 s.
    /// CONTRACT: IF-263
    #[test]
    fn an_error_toast_stays_six_seconds() {
        let mut toasts = Toasts::default();
        toasts.notify(Kind::Error, "Local: Connection failed");

        assert!((toasts.items()[0].total() - 6.0).abs() < 0.01);
        toasts.items_mut()[0].tick(4.0, false);
        assert!(
            !toasts.items()[0].is_closing(),
            "quatro segundos não bastam"
        );
        toasts.items_mut()[0].tick(2.0, false);
        assert!(toasts.items()[0].is_closing(), "seis segundos fecham");
    }

    /// O relógio corre e o toast se fecha sozinho ao esgotar.
    /// CONTRACT: IF-263
    #[test]
    fn a_toast_closes_itself_after_its_duration() {
        let mut toast = toast();

        toast.tick(1.0, false);
        assert!((toast.remaining() - 3.0).abs() < 0.01, "andou um segundo");
        assert!(!toast.is_closing(), "ainda tem tempo");

        toast.tick(3.0, false);
        assert_eq!(toast.remaining(), 0.0);
        assert!(toast.is_closing(), "o tempo esgotou");
    }

    /// Com o ponteiro em cima, o tempo **não** anda.
    /// CONTRACT: IF-263
    #[test]
    fn hovering_pauses_the_countdown() {
        let mut toast = toast();

        toast.tick(10.0, true);

        assert!(
            (toast.remaining() - DURATION).abs() < 0.01,
            "pausado no hover"
        );
        assert!(!toast.is_closing());
    }

    /// A mesma mensagem repetida reinicia o relógio em vez de empilhar outro balão.
    /// CONTRACT: IF-263
    #[test]
    fn repeating_a_message_restarts_instead_of_stacking() {
        let mut toasts = Toasts::default();
        toasts.success("Perfil salvo");
        toasts.items_mut()[0].set_remaining(1.0);

        toasts.success("Perfil salvo");

        assert_eq!(toasts.items().len(), 1, "não virou dois");
        assert!(
            (toasts.items()[0].remaining() - DURATION).abs() < 0.01,
            "o relógio voltou ao começo"
        );
    }

    /// Passando do teto, o mais antigo começa a sair — não some de repente.
    /// CONTRACT: IF-263
    #[test]
    fn the_oldest_starts_leaving_when_the_screen_is_full() {
        let mut toasts = Toasts::default();
        for index in 0..=MAX_VISIBLE {
            toasts.notify(Kind::Warning, format!("recado {index}"));
        }

        assert_eq!(toasts.items().len(), MAX_VISIBLE + 1);
        assert!(
            toasts.items()[MAX_VISIBLE].is_closing(),
            "o mais antigo está saindo"
        );
    }

    /// O progresso é guardado (0..1) e não mexe no relógio do sticky.
    /// CONTRACT: IF-269
    #[test]
    fn the_progress_is_stored_on_the_toast() {
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "Downloading...", None);

        toasts.set_progress(id, 0.42);
        assert_eq!(toasts.items()[0].progress(), Some(0.42));

        toasts.set_progress(id, 2.0);
        assert_eq!(toasts.items()[0].progress(), Some(1.0), "clampa em 1");
    }

    /// `replace` troca o texto/tom/ação e zera o progresso.
    /// CONTRACT: IF-269
    #[test]
    fn replace_changes_the_toast() {
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "available", Some("Update"));
        toasts.set_progress(id, 0.5);

        toasts.replace(id, Kind::Error, "failed", Some("Retry"));

        assert_eq!(toasts.items()[0].message(), "failed");
        assert_eq!(toasts.items()[0].kind(), Kind::Error);
        assert_eq!(toasts.items()[0].action(), Some("Retry"));
        assert_eq!(toasts.items()[0].progress(), None);
    }

    /// `dismiss` remove na hora.
    #[test]
    fn dismiss_removes_the_toast() {
        let mut toasts = Toasts::default();
        let id = toasts.sticky(Kind::Info, "available", Some("Update"));

        toasts.dismiss(id);

        assert!(toasts.is_empty());
    }
}

//! Estado puro do painel de conversa com a IA, compartilhado entre backends gráficos.
//!
//! O que este módulo garante:
//! - o contexto da sessão é **pinado** ao começar; trocar os combos só **alerta** (D20);
//! - o system prompt é remontado a cada envio a partir do DDL da sessão (nunca guardado);
//! - uma falha mantém o transcript, para tentar de novo sem perder a conversa.

use mustel_core::config::model::AiProfile;
use mustel_core::usecases::ai::{self, ChatMessage};
use mustel_core::usecases::ai_session::AiSession;
use mustel_core::usecases::ddl::Ddl;

use crate::request::Request;

/// Em que pé está o turno.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Turn {
    /// Nada em andamento: esperando o dono escrever.
    #[default]
    Idle,
    /// Pedido enviado; o painel mostra que está pensando.
    Sending,
}

/// O estado do painel.
#[derive(Debug, Clone, Default)]
pub struct AiChat {
    /// Painel visível?
    pub open: bool,
    /// A conversa (mensagens + contexto pinado).
    pub session: AiSession,
    /// O que está **selecionado** nos combos (pode divergir do contexto da sessão).
    pub selected_server: String,
    /// Banco selecionado nos combos.
    pub selected_database: String,
    /// Perfil selecionado nos combos.
    pub selected_profile: String,
    /// DDL da sessão (vem do cache em disco ou do catálogo).
    pub ddl: Option<Ddl>,
    /// O DDL carregado passou do limite de aviso (`ai::LARGE_DDL_CHARS`)?
    ///
    /// Calculado **uma vez** em [`AiChat::apply_ddl`]: contar caracteres a cada quadro num schema
    /// grande seria desperdício, e o painel se desenha continuamente.
    pub ddl_is_large: bool,
    /// Turno em andamento.
    pub turn: Turn,
    /// Último erro, mostrado acima do campo de envio.
    pub error: Option<String>,
    /// Texto do campo de envio / de "peça um ajuste".
    pub input: String,
    /// O aviso de contexto divergente está dispensado (o dono escolheu `Keep talking`)?
    pub alert_dismissed: bool,
}

impl AiChat {
    /// Carrega o estado a partir da sessão gravada.
    pub fn from_session(session: AiSession, profiles: &[AiProfile]) -> Self {
        let selected_profile = session.profile_id.clone();
        let selected_profile = if profiles
            .iter()
            .any(|profile| profile.id == selected_profile)
        {
            selected_profile
        } else {
            profiles
                .first()
                .map(|profile| profile.id.clone())
                .unwrap_or_default()
        };
        Self {
            open: session.panel_open,
            selected_server: session.server.clone(),
            selected_database: session.database.clone(),
            selected_profile,
            session,
            ..Self::default()
        }
    }

    /// A sessão tem conversa ou contexto?
    pub fn has_session(&self) -> bool {
        !self.session.is_empty()
    }

    /// A seleção dos combos diverge do contexto pinado da sessão?
    pub fn context_diverged(&self) -> bool {
        self.has_session()
            && (self.selected_server != self.session.server
                || self.selected_database != self.session.database)
    }

    /// O aviso de contexto divergente deve aparecer?
    pub fn shows_context_alert(&self) -> bool {
        self.context_diverged() && !self.alert_dismissed
    }

    /// Dispensa o aviso **sem** trocar o contexto (`Keep talking`).
    pub fn keep_talking(&mut self) {
        self.alert_dismissed = true;
    }

    /// Começa uma sessão nova: adota a seleção atual e apaga a conversa.
    pub fn start_new_session(&mut self) {
        self.session = AiSession {
            server: self.selected_server.clone(),
            database: self.selected_database.clone(),
            profile_id: self.selected_profile.clone(),
            panel_open: self.open,
            messages: Vec::new(),
        };
        self.ddl = None;
        self.ddl_is_large = false;
        self.error = None;
        self.alert_dismissed = false;
        self.input.clear();
        self.turn = Turn::Idle;
    }

    /// Guarda o DDL carregado (e o contexto a que ele pertence).
    ///
    /// Se ainda não há sessão, o DDL que chega **define** o contexto: é o caso de abrir o painel e
    /// escolher banco antes de conversar.
    pub fn apply_ddl(&mut self, ddl: Ddl) {
        if self.session.server.is_empty() {
            self.session.server = self.selected_server.clone();
            self.session.database = self.selected_database.clone();
            self.session.profile_id = self.selected_profile.clone();
        }
        self.ddl_is_large = ai::is_large_schema(&ddl.text);
        self.ddl = Some(ddl);
        self.error = None;
    }

    /// Registra um erro de turno, **mantendo** a conversa (dá para tentar de novo).
    pub fn apply_error(&mut self, error: String) {
        self.turn = Turn::Idle;
        self.error = Some(error);
    }

    /// Registra a resposta da IA como mais uma mensagem.
    pub fn apply_reply(&mut self, sql: String) {
        self.session.messages.push(ChatMessage::assistant(sql));
        self.turn = Turn::Idle;
        self.error = None;
        self.input.clear();
    }

    /// Prepara o envio: vê o que pedir e passa para `Sending`.
    ///
    /// Devolve o `Request` quando há o que enviar; caso contrário devolve o motivo em `error`.
    pub fn ask(&mut self) -> Option<Request> {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            self.error = Some("Type what you need first.".to_string());
            return None;
        }
        if self.session.server.is_empty() || self.session.database.is_empty() {
            self.error = Some("Pick a database first.".to_string());
            return None;
        }
        if self.session.profile_id.is_empty() {
            self.error = Some("Pick an AI profile first (Settings › AI).".to_string());
            return None;
        }
        let ddl = match &self.ddl {
            Some(ddl) => ddl,
            None => {
                self.error = Some("Load the schema first.".to_string());
                return None;
            }
        };

        self.session.messages.push(ChatMessage::user(text));
        self.error = None;
        self.turn = Turn::Sending;

        Some(Request::GenerateSql {
            profile: self.session.profile_id.clone(),
            ddl: ddl.text.clone(),
            messages: self.session.messages.clone(),
        })
    }
}

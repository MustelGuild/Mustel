//! Enums de navegação e composição pura da seção `gui` do `mustel.jsonc`.

use mustel_core::config::model::{GuiPrefs, SavedQuery, SelectionQuery};

/// Abas principais da janela.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TopTab {
    /// Execução de consultas SQL.
    #[default]
    Query,
    /// Servidores e seletores de bases.
    Connections,
    /// Preferências, atividade e informações do produto.
    Settings,
}

impl TopTab {
    /// Todas as abas principais, na ordem exibida na barra superior.
    pub const ALL: [Self; 3] = [Self::Query, Self::Connections, Self::Settings];

    /// Rótulo em inglês exibido na interface.
    pub fn label(self) -> &'static str {
        match self {
            Self::Query => "Query",
            Self::Connections => "Connections",
            Self::Settings => "Settings",
        }
    }
}

/// Sub-abas da tela **Connections**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionsTab {
    /// Cadastro de servidores Postgres.
    #[default]
    Servers,
    /// Cadastro de queries de seleção.
    QuerySelector,
}

impl ConnectionsTab {
    /// Todas as sub-abas, na ordem do controle segmentado.
    pub const ALL: [Self; 2] = [Self::Servers, Self::QuerySelector];

    /// Rótulo em inglês exibido na interface.
    pub fn label(self) -> &'static str {
        match self {
            Self::Servers => "Servers",
            Self::QuerySelector => "Query Selector",
        }
    }

    /// Índice no controle segmentado.
    pub fn index(self) -> usize {
        match self {
            Self::Servers => 0,
            Self::QuerySelector => 1,
        }
    }

    /// Converte o índice do controle segmentado na sub-aba correspondente.
    pub fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Servers),
            1 => Some(Self::QuerySelector),
            _ => None,
        }
    }
}

/// Categorias laterais da tela **Settings**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    /// Tema, fontes e escala.
    #[default]
    Appearance,
    /// Paginação e listagem de bases.
    DatabaseList,
    /// Modo somente leitura e comportamento de consulta.
    Query,
    /// Perfis de provedores de IA.
    AiProfiles,
    /// Histórico de atividade local.
    Activity,
    /// Versão, licenças e atualizações.
    About,
}

impl SettingsCategory {
    /// Todas as categorias, na ordem exibida na lista lateral.
    pub const ALL: [Self; 6] = [
        Self::Appearance,
        Self::DatabaseList,
        Self::Query,
        Self::AiProfiles,
        Self::Activity,
        Self::About,
    ];

    /// Rótulo em inglês exibido na interface.
    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::DatabaseList => "Database list",
            Self::Query => "Query",
            Self::AiProfiles => "AI profiles",
            Self::Activity => "Activity",
            Self::About => "About",
        }
    }

    /// Descrição curta exibida abaixo do título da categoria.
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, fonts and scale for this window.",
            Self::DatabaseList => "How many databases fit before splitting into pages.",
            Self::Query => "Safety defaults when running SQL across databases.",
            Self::AiProfiles => "Providers, models and API keys used to generate SQL.",
            Self::Activity => "What ran and what failed, kept on this computer for 30 days.",
            Self::About => "Version, updates, support and third-party licenses.",
        }
    }
}

/// A seção `gui` inteira, composta das telas donas de cada pedaço.
///
/// Nenhuma tela conhece a seção toda: Settings tem aparência e paginação, Connections tem os
/// seletores e Query tem as queries salvas. Gravar só uma metade apagaria as outras.
pub fn compose_gui_prefs(
    appearance: GuiPrefs,
    selections: &[SelectionQuery],
    saved_queries: &[SavedQuery],
) -> GuiPrefs {
    let mut prefs = appearance;
    prefs.selections = selections.to_vec();
    prefs.saved_queries = saved_queries.to_vec();
    prefs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gravar a aparência **preserva** os seletores e as salvas, e vice-versa.
    /// CONTRACT: IF-229/IF-244
    #[test]
    fn composing_the_section_keeps_every_half() {
        let selection = SelectionQuery {
            name: "Produção".to_string(),
            server: "configurador".to_string(),
            database: "configurador".to_string(),
            sql: "select host, port, database from tenants".to_string(),
        };
        let saved_query = SavedQuery {
            name: "Faturamento".to_string(),
            sql: "select 1".to_string(),
        };
        let appearance = GuiPrefs {
            interface_font: Some("Segoe UI".to_string()),
            ..GuiPrefs::default()
        };

        let composed = compose_gui_prefs(
            appearance.clone(),
            std::slice::from_ref(&selection),
            std::slice::from_ref(&saved_query),
        );
        assert_eq!(composed.interface_font.as_deref(), Some("Segoe UI"));
        assert_eq!(composed.selections, vec![selection], "os seletores ficam");
        assert_eq!(
            composed.saved_queries,
            vec![saved_query],
            "as queries salvas ficam"
        );

        let composed = compose_gui_prefs(appearance, &[], &[]);
        assert_eq!(composed.interface_font.as_deref(), Some("Segoe UI"));
        assert!(
            composed.selections.is_empty(),
            "removidos continuam removidos"
        );
        assert!(
            composed.saved_queries.is_empty(),
            "removidas continuam removidas"
        );
    }

    /// Índices de sub-abas e ordem das categorias de Settings permanecem estáveis.
    #[test]
    fn navigation_enums_round_trip() {
        assert_eq!(TopTab::ALL.len(), 3);
        assert_eq!(ConnectionsTab::from_index(0), Some(ConnectionsTab::Servers));
        assert_eq!(
            ConnectionsTab::from_index(1),
            Some(ConnectionsTab::QuerySelector)
        );
        assert_eq!(ConnectionsTab::from_index(2), None);
        assert_eq!(SettingsCategory::ALL.len(), 6);
        assert_eq!(SettingsCategory::ALL[4], SettingsCategory::Activity);
    }
}

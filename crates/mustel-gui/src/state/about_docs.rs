//! Metadados e textos legais embutidos do produto, compartilhados entre os backends gráficos.
//!
//! Os arquivos ficam dentro de `crates/mustel-gui/assets/` para entrarem no pacote publicado e
//! permitir a leitura offline mesmo com apenas o executável avulso.

use std::sync::OnceLock;

/// Versão do produto, herdada do workspace pelo `mustel-gui`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Repositório do projeto — o `Cargo.toml` é a fonte.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Autor(es) declarados no `Cargo.toml`.
pub const AUTHORS: &str = env!("CARGO_PKG_AUTHORS");

/// Endereço de suporte do produto (relatório de atividade e About).
pub const SUPPORT_EMAIL: &str = "support@mustelguild.dev";

/// Texto da licença do próprio Mustel.
pub const LICENSE: &str = include_str!("../../assets/licenses/LICENSE");

/// Textos completos das licenças dos componentes compilados (união das plataformas).
pub const THIRD_PARTY_LICENSES: &str =
    include_str!("../../assets/licenses/THIRD-PARTY-LICENSES.md");

/// Avisos curtos: o componente MPL-2.0 e as fontes embutidas.
pub const THIRD_PARTY_NOTICES: &str = include_str!("../../assets/licenses/THIRD-PARTY-NOTICES.md");

/// Licença da fonte embutida no editor de SQL.
pub const FIRA_CODE_OFL: &str = include_str!("../../assets/fonts/FiraCode-OFL.txt");

/// Um documento legal da seção About.
pub struct Document {
    /// Título do bloco exibido no seletor.
    pub title: &'static str,
    /// Resumo curto do que o documento cobre.
    pub summary: &'static str,
    /// Texto integral embutido.
    pub body: &'static str,
}

/// Os documentos legais, na ordem em que aparecem na tela.
pub const DOCUMENTS: [Document; 4] = [
    Document {
        title: "Mustel — GNU AGPL-3.0-only",
        summary: "The license of this program.",
        body: LICENSE,
    },
    Document {
        title: "Third-party licenses",
        summary: "Full license texts of every crate compiled into this binary, for every platform.",
        body: THIRD_PARTY_LICENSES,
    },
    Document {
        title: "Third-party notices",
        summary: "The short notices: the MPL-2.0 component and the embedded fonts.",
        body: THIRD_PARTY_NOTICES,
    },
    Document {
        title: "Fira Code — SIL Open Font License 1.1",
        summary: "The font embedded in the SQL editor.",
        body: FIRA_CODE_OFL,
    },
];

/// Linhas do documento `index`, quebradas uma única vez em cache estático.
///
/// Índices fora da faixa são limitados ao último documento válido.
pub fn lines_of(index: usize) -> &'static [&'static str] {
    static CACHE: OnceLock<Vec<Vec<&'static str>>> = OnceLock::new();

    let cache = CACHE.get_or_init(|| {
        DOCUMENTS
            .iter()
            .map(|document| document.body.lines().collect())
            .collect()
    });
    let clamped = index.min(DOCUMENTS.len() - 1);
    &cache[clamped]
}

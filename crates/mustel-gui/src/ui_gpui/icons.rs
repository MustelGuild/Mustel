//! Ícones vetoriais (Lucide via `gpui-kit-assets`) e fonte de assets do backend GPUI.
//!
//! Todos os ícones vêm de SVGs embutidos no binário: o desenho e o alinhamento são idênticos em
//! Linux e Windows, e a cor acompanha o tema ativo sem depender de fontes de emoji do sistema.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use gpui_component::IconNamed;

gpui_kit_assets::icon_assets!(
    ExtraAssets,
    [
        Database, List, Lock, Monitor, Pencil, Save, Server, Sparkles
    ]
);

/// Fonte de assets do Mustel: soma os 8 SVGs extras aos ícones padrão do `gpui-component`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MustelAssets;

impl AssetSource for MustelAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraAssets.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = ExtraAssets.list(path)?;
        items.extend(gpui_kit_assets::Assets.list(path)?);
        Ok(items)
    }
}

/// Conjunto completo de ícones da interface do Mustel (27 variantes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppIcon {
    /// Recarregar / descobrir.
    Refresh,
    /// Fechar / dispensar.
    Close,
    /// Aviso.
    Warning,
    /// Bloqueio / modo somente leitura.
    LockClosed,
    /// Informação.
    Info,
    /// Excluir (lixeira).
    Delete,
    /// Salvar.
    Save,
    /// Salvar como / editar.
    SaveAs,
    /// Pasta fechada.
    Folder,
    /// Pasta aberta.
    FolderOpen,
    /// Abrir fora do app.
    OpenExternal,
    /// IA: gerar SQL / painel da conversa.
    Sparkles,
    /// Copiar para a área de transferência.
    Copy,
    /// Sucesso / confirmação.
    Check,
    /// Erro / falha.
    Cross,
    /// Esquecer o seletor aplicado.
    Forget,
    /// Seta para baixo.
    ChevronDown,
    /// Seta para a esquerda.
    ChevronLeft,
    /// Seta para a direita.
    ChevronRight,
    /// Seta para cima.
    ArrowUp,
    /// Consulta / lupa.
    Magnifier,
    /// Lista de itens.
    List,
    /// Servidor Postgres.
    Server,
    /// Configurações.
    Settings,
    /// Tema seguindo o sistema.
    ThemeSystem,
    /// Tema claro.
    ThemeLight,
    /// Tema escuro.
    ThemeDark,
}

impl AppIcon {
    /// Todas as 27 variantes suportadas.
    pub const ALL: [Self; 27] = [
        Self::Refresh,
        Self::Close,
        Self::Warning,
        Self::LockClosed,
        Self::Info,
        Self::Delete,
        Self::Save,
        Self::SaveAs,
        Self::Folder,
        Self::FolderOpen,
        Self::OpenExternal,
        Self::Sparkles,
        Self::Copy,
        Self::Check,
        Self::Cross,
        Self::Forget,
        Self::ChevronDown,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ArrowUp,
        Self::Magnifier,
        Self::List,
        Self::Server,
        Self::Settings,
        Self::ThemeSystem,
        Self::ThemeLight,
        Self::ThemeDark,
    ];
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            Self::Refresh => "icons/refresh-cw.svg",
            Self::Close | Self::Cross => "icons/close.svg",
            Self::Warning => "icons/triangle-alert.svg",
            Self::LockClosed => "icons/lock.svg",
            Self::Info => "icons/info.svg",
            Self::Delete => "icons/delete.svg",
            Self::Save => "icons/save.svg",
            Self::SaveAs => "icons/pencil.svg",
            Self::Folder => "icons/folder.svg",
            Self::FolderOpen => "icons/folder-open.svg",
            Self::OpenExternal => "icons/external-link.svg",
            Self::Sparkles => "icons/sparkles.svg",
            Self::Copy => "icons/copy.svg",
            Self::Check => "icons/check.svg",
            Self::Forget => "icons/undo-2.svg",
            Self::ChevronDown => "icons/chevron-down.svg",
            Self::ChevronLeft => "icons/chevron-left.svg",
            Self::ChevronRight => "icons/chevron-right.svg",
            Self::ArrowUp => "icons/arrow-up.svg",
            Self::Magnifier => "icons/search.svg",
            Self::List => "icons/list.svg",
            Self::Server => "icons/server.svg",
            Self::Settings => "icons/settings.svg",
            Self::ThemeSystem => "icons/monitor.svg",
            Self::ThemeLight => "icons/sun.svg",
            Self::ThemeDark => "icons/moon.svg",
        }
        .into()
    }
}

/// Constrói um elemento [`gpui_component::Icon`] a partir de [`AppIcon`].
pub fn icon(app_icon: AppIcon) -> gpui_component::Icon {
    gpui_component::Icon::new(app_icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Todo ícone do Mustel resolve em [`MustelAssets`] e devolve um SVG UTF-8 válido.
    #[test]
    fn every_app_icon_resolves_in_mustel_assets() {
        for variant in AppIcon::ALL {
            let path = variant.path();
            let bytes = MustelAssets
                .load(path.as_ref())
                .unwrap_or_else(|error| panic!("{variant:?} ({path}) falhou: {error}"))
                .unwrap_or_else(|| panic!("{variant:?} ({path}) não encontrado"));
            assert!(!bytes.is_empty(), "{variant:?} vazio");
            let text = std::str::from_utf8(&bytes)
                .unwrap_or_else(|_| panic!("{variant:?} ({path}) não é UTF-8 válido"));
            assert!(
                text.contains("<svg"),
                "{variant:?} ({path}) não contém <svg"
            );
        }
    }
}

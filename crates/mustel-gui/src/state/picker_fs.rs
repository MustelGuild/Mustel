//! Navegação pura no sistema de arquivos para o seletor de pastas.
//!
//! Não depende de nenhum backend gráfico; concentra a listagem ordenada de subdiretórios,
//! detecção de raízes/drives, busca do ancestral existente e encurtamento de caminhos.

use std::path::{Path, PathBuf};

/// Quantos níveis de caminho o cabeçalho mostra antes de cortar.
const PATH_TAIL_SEGMENTS: usize = 3;

/// Subpastas de `directory`, ordenadas por nome sem diferenciar maiúsculas.
///
/// Só diretórios: escolher pasta não deve oferecer arquivo. Entradas ilegíveis são ignoradas em vez
/// de derrubar a lista inteira.
pub fn subdirectories(directory: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();

    for entry in std::fs::read_dir(directory)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if path.is_dir() {
            entries.push(path);
        }
    }

    entries.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });

    Ok(entries)
}

/// Pai de `directory`, se houver.
pub fn parent_of(directory: &Path) -> Option<PathBuf> {
    directory.parent().map(Path::to_path_buf)
}

/// Raízes navegáveis (drives no Windows; `/` em Unix).
pub fn roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        let mut drives = Vec::new();
        for letter in b'A'..=b'Z' {
            let candidate = PathBuf::from(format!("{}:\\", letter as char));
            if candidate.is_dir() {
                drives.push(candidate);
            }
        }
        drives
    } else {
        vec![PathBuf::from("/")]
    }
}

/// Primeiro ancestral de `path` que existe, incluindo o próprio.
pub fn existing_ancestor(path: &Path) -> PathBuf {
    let mut candidate = path.to_path_buf();
    loop {
        if candidate.is_dir() {
            return candidate;
        }
        match candidate.parent() {
            Some(parent) => candidate = parent.to_path_buf(),
            None => return std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        }
    }
}

/// Caminho encurtado para o cabeçalho: as últimas `PATH_TAIL_SEGMENTS` pastas, com reticências.
pub fn short_path(path: &Path) -> String {
    let segments: Vec<String> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect();

    if segments.len() <= PATH_TAIL_SEGMENTS {
        return path.display().to_string();
    }

    format!(
        "…{}",
        segments[segments.len() - PATH_TAIL_SEGMENTS..].join("/")
    )
}

//! Exportação privada de resultados em JSONL quando o agente pede `save_to_file: true`.
//!
//! Os arquivos nascem em `<state_dir>/Mustel/mcp-exports/` (com fallback privado `~/.mustel/
//! mcp-exports/` ou diretório temporário exclusivo `0700`) usando `O_CREAT | O_EXCL` e modo `0600`
//! no Unix, impedindo sobrescrita ou ataque por symlink.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

use mustel_core::activity::paths::{home_dir, state_root};
use mustel_core::error::CoreError;
use mustel_core::private_fs;
use mustel_core::query::csv_writer;

/// Teto de linhas gravadas em uma exportação JSONL (D12).
pub const MAX_EXPORT_ROWS: u64 = 50_000;

/// Teto de bytes gravados em uma exportação JSONL (50 MB, D12).
pub const MAX_EXPORT_BYTES: u64 = 50 * 1024 * 1024;

/// Máximo de arquivos JSONL mantidos no diretório de exportação (D12).
pub const MAX_RETAINED_FILES: usize = 20;

/// Tempo máximo de retenção de arquivos JSONL (24 h).
pub const RETENTION_AGE: Duration = Duration::from_secs(24 * 3600);

/// Subpasta sob a raiz de estado do Mustel.
const EXPORT_SUBDIR: &str = "mcp-exports";

/// Sequência local para evitar colisão de nomes dentro do mesmo segundo.
static FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Resumo retornado ao concluir uma exportação JSONL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    /// Caminho completo do arquivo gravado.
    pub file: PathBuf,
    /// Total de linhas escritas no arquivo.
    pub total_rows: u64,
    /// Total de bytes gravados no arquivo.
    pub total_bytes: u64,
    /// `true` quando a escrita atingiu o teto de linhas ou bytes.
    pub truncated: bool,
}

/// Resolve o diretório privado de exportação JSONL (nunca devolve `/tmp` diretamente).
pub fn export_dir() -> Result<PathBuf, CoreError> {
    if let Some(root) = state_root() {
        return Ok(root.join(EXPORT_SUBDIR));
    }
    if let Some(home) = home_dir() {
        return Ok(home.join(".mustel").join(EXPORT_SUBDIR));
    }
    private_temp_export_dir()
        .ok_or_else(|| CoreError::Other("could not create a private export directory".to_string()))
}

/// Cria um diretório temporário exclusivo `0700` como último fallback.
fn private_temp_export_dir() -> Option<PathBuf> {
    let base = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();

    for attempt in 0..16 {
        let path = base.join(format!(
            "mustel-mcp-exports-{}-{nanos}-{attempt}",
            std::process::id()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => {
                if private_fs::restrict_dir(&path).is_ok() {
                    return Some(path);
                }
                return None;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Escritor streaming de um arquivo JSONL privado.
pub struct JsonlExporter {
    path: PathBuf,
    writer: BufWriter<File>,
    rows: u64,
    bytes: u64,
    max_rows: u64,
    max_bytes: u64,
    truncated: bool,
}

impl JsonlExporter {
    /// Cria um novo arquivo JSONL exclusivo em `dir`, podando antes arquivos antigos.
    pub fn create(dir: &Path, max_rows: u64, max_bytes: u64) -> Result<Self, CoreError> {
        private_fs::create_dir(dir).map_err(CoreError::Io)?;
        let _ = prune(dir, MAX_RETAINED_FILES.saturating_sub(1), RETENTION_AGE);

        let timestamp = csv_writer::timestamp_for(SystemTime::now());
        let pid = std::process::id();
        let (path, file) = open_unique_jsonl(dir, &timestamp, pid)?;

        Ok(Self {
            path,
            writer: BufWriter::new(file),
            rows: 0,
            bytes: 0,
            max_rows,
            max_bytes,
            truncated: false,
        })
    }

    /// Grava um objeto JSON como uma linha JSONL.
    ///
    /// Devolve `Ok(true)` quando gravou e `Ok(false)` quando o teto de linhas ou bytes foi
    /// atingido (marcando `truncated`).
    pub fn write_row(&mut self, record: &Map<String, Value>) -> Result<bool, CoreError> {
        if self.rows >= self.max_rows {
            self.truncated = true;
            return Ok(false);
        }

        let line = serde_json::to_vec(record)
            .map_err(|error| CoreError::Other(format!("failed to serialize JSONL row: {error}")))?;
        let line_len = line.len() as u64 + 1;
        if self.bytes.saturating_add(line_len) > self.max_bytes {
            self.truncated = true;
            return Ok(false);
        }

        self.writer.write_all(&line).map_err(CoreError::Io)?;
        self.writer.write_all(b"\n").map_err(CoreError::Io)?;
        self.rows += 1;
        self.bytes += line_len;
        Ok(true)
    }

    /// Marca externamente que a coleta foi interrompida por limite antes de terminar o fluxo.
    pub fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    /// Descarrega o buffer e devolve o resumo do arquivo gravado.
    pub fn finish(mut self) -> Result<ExportSummary, CoreError> {
        self.writer.flush().map_err(CoreError::Io)?;
        Ok(ExportSummary {
            file: self.path,
            total_rows: self.rows,
            total_bytes: self.bytes,
            truncated: self.truncated,
        })
    }
}

/// Abre um arquivo `.jsonl` com `create_new` e modo `0600` no Unix (recusa symlink/colisão).
fn open_unique_jsonl(dir: &Path, timestamp: &str, pid: u32) -> Result<(PathBuf, File), CoreError> {
    for _ in 0..32 {
        let seq = FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{timestamp}_{pid}_{seq}.jsonl"));
        match create_private_file(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(CoreError::Io(error)),
        }
    }
    Err(CoreError::Other(
        "could not allocate a unique JSONL export file name".to_string(),
    ))
}

/// Abre um arquivo novo exclusivamente (`O_CREAT | O_EXCL`, `0600` no Unix).
fn create_private_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Remove `.jsonl` mais antigos que `max_age` ou excedentes a `max_files`.
pub fn prune(dir: &Path, max_files: usize, max_age: Duration) -> std::io::Result<usize> {
    let now = SystemTime::now();
    let mut entries: Vec<(PathBuf, SystemTime)> = Vec::new();
    let mut removed = 0usize;

    for item in std::fs::read_dir(dir)? {
        let entry = item?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(meta) if meta.is_file() => meta,
            _ => continue,
        };
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let expired = now.duration_since(modified).is_ok_and(|age| age > max_age);
        if expired {
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        } else {
            entries.push((path, modified));
        }
    }

    // Ordena do mais recente para o mais antigo e remove o excedente.
    entries.sort_by_key(|(_, modified)| std::cmp::Reverse(*modified));
    for (path, _) in entries.into_iter().skip(max_files) {
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: i64, name: &str) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("id".to_string(), json!(id));
        map.insert("name".to_string(), json!(name));
        map
    }

    #[test]
    /// CONTRACT: IF-277
    fn exports_valid_jsonl_with_private_permissions_and_enforces_caps() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("exports");

        let mut exporter = JsonlExporter::create(&dir, 2, 1024).expect("cria exporter");
        assert!(exporter.write_row(&record(1, "alice")).expect("linha 1"));
        assert!(exporter.write_row(&record(2, "bob")).expect("linha 2"));
        assert!(!exporter.write_row(&record(3, "carol")).expect("corte row"));

        let summary = exporter.finish().expect("finaliza");
        assert_eq!(summary.total_rows, 2);
        assert!(summary.truncated);

        let content = std::fs::read_to_string(&summary.file).expect("lê jsonl");
        let lines: Vec<Value> = content
            .lines()
            .map(|line| serde_json::from_str(line).expect("json válido"))
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["name"], "alice");
        assert_eq!(lines[1]["name"], "bob");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&dir).expect("dir").permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&summary.file)
                    .expect("file")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        // Cap de bytes.
        let mut byte_capped = JsonlExporter::create(&dir, 100, 30).expect("byte cap");
        assert!(byte_capped.write_row(&record(1, "a")).expect("cabe"));
        assert!(
            !byte_capped
                .write_row(&record(2, "valor-grande-que-passa-do-limite"))
                .expect("corta bytes")
        );
        assert!(byte_capped.finish().expect("finaliza").truncated);
    }

    #[cfg(unix)]
    #[test]
    fn create_private_file_refuses_symlinks_and_existing_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("target");
        std::fs::write(&target, b"keep").expect("target");
        let link = temp.path().join("export.jsonl");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        let error = create_private_file(&link).expect_err("recusa symlink");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&target).expect("lê"), b"keep");
    }

    #[test]
    fn prune_keeps_only_the_newest_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        for idx in 0..5 {
            let path = temp.path().join(format!("old_{idx}.jsonl"));
            std::fs::write(&path, b"{}\n").expect("cria");
            std::thread::sleep(Duration::from_millis(5));
        }

        let removed = prune(temp.path(), 2, Duration::from_secs(3600)).expect("prune");
        assert_eq!(removed, 3);
        let remaining = std::fs::read_dir(temp.path()).expect("read_dir").count();
        assert_eq!(remaining, 2);
    }
}

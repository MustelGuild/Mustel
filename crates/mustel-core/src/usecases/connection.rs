//! Resolução de cadastro de servidor em conexão PostgreSQL, compartilhada por CLI, GUI e MCP.
//!
//! Centraliza a tradução de [`ServerConfigEntry`] + senha do cofre em [`ConnectionSettings`] e
//! [`ServerRun`], evitando cópias divergentes entre os frontends. Inclui o caminho dedicado do
//! servidor MCP ([`for_mcp`]), que exige `mcpUsername` explícito e lê a senha do serviço
//! `mustel.mcp`.

use std::time::Duration;

use crate::config::ServerConfigEntry;
use crate::credentials::{CredentialStore, SystemKeyring};
use crate::error::CoreError;
use crate::postgres::settings::ConnectionSettings;
use crate::postgres::tls::SslMode;
use crate::query::plan::ServerRun;

/// Timeout de comando padrão (o mesmo `--command-timeout` do legado: 300 s).
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(300);

/// Converte o `sslMode` do cadastro; valor inválido é erro de estado, nunca fallback para `Prefer`.
pub fn parse_ssl_mode(raw: &str) -> Result<SslMode, CoreError> {
    raw.parse::<SslMode>()
        .map_err(|error| CoreError::InvalidState(error.to_string()))
}

/// Monta [`ConnectionSettings`] a partir do cadastro e da senha resolvida, sem banco definido.
///
/// O banco é trocado depois por quem executa (cada alvo em `query run`, ou o banco de manutenção
/// na descoberta).
pub fn from_server(
    server: &ServerConfigEntry,
    password: &str,
    command_timeout: Duration,
) -> Result<ConnectionSettings, CoreError> {
    let ssl_mode = parse_ssl_mode(&server.ssl_mode)?;

    Ok(ConnectionSettings {
        host: server.host.clone(),
        port: server.port,
        user: server.username.clone(),
        password: Some(password.to_string()),
        database: None,
        ssl_mode,
        connect_timeout: Duration::from_secs(u64::from(server.timeout).max(1)),
        command_timeout,
        ..ConnectionSettings::default()
    })
}

/// Monta um [`ServerRun`] para o caso de uso `query run` a partir do cadastro e da senha.
pub fn server_run(
    server: &ServerConfigEntry,
    password: &str,
    command_timeout: Duration,
) -> Result<ServerRun, CoreError> {
    Ok(ServerRun {
        name: server.name.clone(),
        max_parallelism: server.max_parallelism.max(1) as usize,
        databases: server.databases.clone(),
        exclude_patterns: server.exclude_patterns.clone(),
        fetch_all_databases: server.fetch_all_databases,
        settings: from_server(server, password, command_timeout)?,
    })
}

/// Monta um [`ServerRun`] executando **exatamente** as bases informadas (sem descoberta).
pub fn server_run_marked(
    server: &ServerConfigEntry,
    password: &str,
    databases: &[String],
    command_timeout: Duration,
) -> Result<ServerRun, CoreError> {
    Ok(ServerRun {
        databases: databases.to_vec(),
        fetch_all_databases: false,
        ..server_run(server, password, command_timeout)?
    })
}

/// Recupera a senha do servidor no cofre padrão (`mustel`).
pub fn stored_password(server: &str) -> Result<Option<String>, CoreError> {
    SystemKeyring::new()
        .get(server)
        .map_err(|error| CoreError::InvalidState(error.to_string()))
}

/// Recupera a senha somente leitura do servidor no cofre do MCP (`mustel.mcp`).
pub fn stored_mcp_password(server: &str) -> Result<Option<String>, CoreError> {
    SystemKeyring::mcp()
        .get(server)
        .map_err(|error| CoreError::InvalidState(error.to_string()))
}

/// Monta [`ConnectionSettings`] usando exclusivamente a credencial MCP somente leitura.
///
/// Recusa servidores sem `mcpUsername` configurado — é a porta de opt-in que mantém servidores
/// comuns fora do alcance do MCP.
pub fn for_mcp(
    server: &ServerConfigEntry,
    password: &str,
    database: Option<&str>,
    command_timeout: Duration,
) -> Result<ConnectionSettings, CoreError> {
    let mcp_user = server
        .mcp_username
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CoreError::InvalidState(format!(
                "Server '{}' has no MCP read-only username configured.",
                server.name
            ))
        })?;

    let ssl_mode = parse_ssl_mode(&server.ssl_mode)?;

    Ok(ConnectionSettings {
        host: server.host.clone(),
        port: server.port,
        user: mcp_user.to_string(),
        password: Some(password.to_string()),
        database: database.map(str::to_string),
        ssl_mode,
        connect_timeout: Duration::from_secs(u64::from(server.timeout).max(1)),
        command_timeout,
        ..ConnectionSettings::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> ServerConfigEntry {
        ServerConfigEntry {
            name: "prod".to_string(),
            host: "db.interno".to_string(),
            port: 5433,
            username: "admin".to_string(),
            mcp_username: Some("mustel_ro".to_string()),
            databases: vec!["app".to_string()],
            fetch_all_databases: true,
            exclude_patterns: vec!["template*".to_string()],
            ssl_mode: "Require".to_string(),
            timeout: 15,
            max_parallelism: 2,
        }
    }

    #[test]
    fn from_server_maps_connection_fields_without_database() {
        let settings = from_server(&server(), "segredo", Duration::from_secs(60)).expect("monta");

        assert_eq!(settings.host, "db.interno");
        assert_eq!(settings.port, 5433);
        assert_eq!(settings.user, "admin");
        assert_eq!(settings.password.as_deref(), Some("segredo"));
        assert_eq!(settings.database, None);
        assert_eq!(settings.ssl_mode, SslMode::Require);
        assert_eq!(settings.connect_timeout, Duration::from_secs(15));
        assert_eq!(settings.command_timeout, Duration::from_secs(60));
    }

    #[test]
    fn server_run_and_marked_preserve_discovery_semantics() {
        let run = server_run(&server(), "segredo", DEFAULT_COMMAND_TIMEOUT).expect("monta");
        assert!(run.fetch_all_databases);
        assert_eq!(run.max_parallelism, 2);
        assert_eq!(run.databases, vec!["app".to_string()]);

        let marked = server_run_marked(
            &server(),
            "segredo",
            &["only_this".to_string()],
            DEFAULT_COMMAND_TIMEOUT,
        )
        .expect("monta");
        assert!(!marked.fetch_all_databases);
        assert_eq!(marked.databases, vec!["only_this".to_string()]);
        assert_eq!(marked.exclude_patterns, vec!["template*".to_string()]);
    }

    #[test]
    /// CONTRACT: IF-278
    fn for_mcp_requires_mcp_username_and_uses_it() {
        let settings = for_mcp(&server(), "ro-secret", Some("app"), Duration::from_secs(30))
            .expect("monta mcp");
        assert_eq!(settings.user, "mustel_ro");
        assert_eq!(settings.password.as_deref(), Some("ro-secret"));
        assert_eq!(settings.database.as_deref(), Some("app"));
        assert_eq!(settings.command_timeout, Duration::from_secs(30));

        let without_mcp = ServerConfigEntry {
            mcp_username: None,
            ..server()
        };
        let error = for_mcp(&without_mcp, "x", Some("app"), Duration::from_secs(30))
            .expect_err("recusa sem mcp_username");
        assert_eq!(
            error.to_string(),
            "Server 'prod' has no MCP read-only username configured."
        );
    }

    #[test]
    fn invalid_ssl_mode_is_rejected() {
        let invalid = ServerConfigEntry {
            ssl_mode: "VerifyFull".to_string(),
            ..server()
        };
        let error = from_server(&invalid, "x", DEFAULT_COMMAND_TIMEOUT).expect_err("recusa");
        assert!(matches!(error, CoreError::InvalidState(_)), "{error:?}");
        assert!(error.to_string().contains("no longer supported"), "{error}");

        let error = for_mcp(&invalid, "x", None, DEFAULT_COMMAND_TIMEOUT).expect_err("recusa");
        assert!(matches!(error, CoreError::InvalidState(_)), "{error:?}");
    }
}

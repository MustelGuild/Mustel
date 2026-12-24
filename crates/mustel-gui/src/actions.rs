//! Execução dos pedidos da tela, **sem** tokio, canal ou janela (T42/T43).
//!
//! É a costura testável: cada função aqui recebe o [`ConfigStore`] (e o pedido já resolvido) e
//! devolve o [`JobResult`] que a tela espera. O [`App`](crate::app::App) só a chama dentro do runtime
//! de background e manda o resultado pelo canal; assim o fluxo (cadastrar, editar, remover, senha)
//! pode ser exercitado num teste, com o cadastro num diretório temporário — sem mexer em variável de
//! ambiente do processo, que é global e quebraria os testes que rodam em paralelo.

use mustel_core::config::{ConfigStore, ServerConfigEntry};
use mustel_core::usecases::db_servers;

use crate::request::JobResult;

/// Lê o cadastro do disco.
pub fn load_servers(store: &ConfigStore) -> JobResult {
    match db_servers::list(store) {
        Ok(servers) => JobResult::Servers(servers),
        Err(error) => JobResult::Failed(error.to_string()),
    }
}

/// Grava um servidor: cadastro novo, atualização no lugar ou **renomeação**.
///
/// `original` é o nome de quando o formulário abriu. Sem ele, renomear cairia no `add` (o nome novo
/// não existe no cadastro) e criaria um registro a mais, deixando o antigo para trás.
pub fn save_server(
    store: &ConfigStore,
    original: Option<&str>,
    server: &ServerConfigEntry,
) -> JobResult {
    match db_servers::save(store, original, server) {
        Ok(()) => JobResult::Saved(server.name.clone()),
        Err(error) => JobResult::Failed(error.to_string()),
    }
}

/// Remove um servidor do cadastro (e do cofre).
pub fn remove_server(store: &ConfigStore, name: &str) -> JobResult {
    match db_servers::remove(store, name) {
        Ok(()) => JobResult::Removed(name.to_string()),
        Err(error) => JobResult::Failed(error.to_string()),
    }
}

/// Guarda a senha de um servidor no cofre.
pub fn save_password(store: &ConfigStore, name: &str, password: &str) -> JobResult {
    match db_servers::set_password(store, name, password) {
        Ok(()) => JobResult::PasswordSaved(name.to_string()),
        Err(error) => JobResult::Failed(error.to_string()),
    }
}

/// Guarda a senha somente leitura do MCP para um servidor no serviço `mustel.mcp`.
pub fn save_mcp_password(store: &ConfigStore, name: &str, password: &str) -> JobResult {
    match db_servers::set_mcp_password(store, name, password) {
        Ok(()) => JobResult::McpPasswordSaved(name.to_string()),
        Err(error) => JobResult::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, ConfigStore) {
        let directory = tempfile::tempdir().expect("tempdir");
        let store = ConfigStore::new(directory.path().join("mustel.jsonc"));

        (directory, store)
    }

    fn server(name: &str) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            host: "localhost".to_string(),
            port: 5432,
            username: "postgres".to_string(),
            databases: vec!["mydb".to_string()],
            ..ServerConfigEntry::default()
        }
    }

    #[test]
    fn saving_a_new_server_adds_it_and_saving_it_again_updates_it() {
        let (_directory, store) = store();

        assert_eq!(
            save_server(&store, None, &server("novo")),
            JobResult::Saved("novo".to_string())
        );

        // Segundo `Save` com o mesmo nome: é edição, não erro de duplicata.
        let edited = ServerConfigEntry {
            port: 6543,
            ..server("novo")
        };
        assert_eq!(
            save_server(&store, Some("novo"), &edited),
            JobResult::Saved("novo".to_string()),
            "editar não pode cair no `add`, que recusaria o nome repetido"
        );

        let JobResult::Servers(servers) = load_servers(&store) else {
            panic!("esperava a lista");
        };
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].port, 6543, "a edição foi gravada");

        assert_eq!(
            remove_server(&store, "novo"),
            JobResult::Removed("novo".to_string())
        );
        assert_eq!(
            remove_server(&store, "fantasma"),
            JobResult::Failed("Server 'fantasma' not found.".to_string())
        );
    }

    #[test]
    fn renaming_from_the_form_replaces_the_server_instead_of_adding_one() {
        let (_directory, store) = store();
        assert_eq!(
            save_server(&store, None, &server("antes")),
            JobResult::Saved("antes".to_string())
        );

        // Exatamente o que o formulário manda ao trocar o campo Name e clicar `Save`.
        let renamed = ServerConfigEntry {
            name: "depois".to_string(),
            ..server("antes")
        };
        assert_eq!(
            save_server(&store, Some("antes"), &renamed),
            JobResult::Saved("depois".to_string())
        );

        let JobResult::Servers(servers) = load_servers(&store) else {
            panic!("esperava a lista");
        };
        assert_eq!(
            servers.len(),
            1,
            "não pode sobrar o registro antigo: {servers:?}"
        );
        assert_eq!(servers[0].name, "depois");
    }

    #[test]
    fn a_save_with_an_invalid_host_reports_the_core_message() {
        let (_directory, store) = store();
        let invalid = ServerConfigEntry {
            host: String::new(),
            ..server("x")
        };

        assert_eq!(
            save_server(&store, None, &invalid),
            JobResult::Failed("Invalid host: ''.".to_string())
        );
    }
}

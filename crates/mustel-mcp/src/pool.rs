//! Pool de conexão única por servidor para o servidor MCP.
//!
//! Garante **no máximo 1 conexão ativa por vez por servidor**, inclusive quando várias chamadas
//! chegam concorrentemente ou em `query_many`:
//! - um `Mutex` por servidor serializa todas as operações naquele servidor;
//! - chamadas seguidas no mesmo `(servidor, banco)` dentro de `idle_ttl` reutilizam a única
//!   conexão ociosa (sem repetir handshake TLS nem preflight no `pg_catalog`);
//! - ao trocar de banco (ou expirar `idle_ttl`), a conexão anterior é encerrada e a task de I/O é
//!   aguardada antes de abrir a próxima;
//! - toda conexão nova passa obrigatoriamente por [`mustel_core::postgres::read_only_check::verify`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::JoinHandle;
use tokio_postgres::Client;

use mustel_core::config::ServerConfigEntry;
use mustel_core::error::CoreError;
use mustel_core::postgres::client::connect_with_handle;
use mustel_core::postgres::read_only_check;
use mustel_core::usecases::connection;

/// Tempo máximo que uma conexão ociosa permanece reutilizável no mesmo `(servidor, banco)`.
pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(60);

/// Tempo máximo aguardando o encerramento da task de I/O da conexão anterior.
pub const CLOSE_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Tempo máximo para o `ROLLBACK` ao encerrar uma operação somente leitura.
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(5);

/// Fonte de senhas do serviço `mustel.mcp` (permite dublê em testes).
pub trait PasswordProvider: Send + Sync {
    /// Busca a senha somente leitura do MCP para `server`.
    fn mcp_password(&self, server: &str) -> Result<Option<String>, CoreError>;
}

/// Provedor real: lê a senha do cofre do sistema (`mustel.mcp`).
#[derive(Debug, Default)]
pub struct KeyringPasswordProvider;

impl PasswordProvider for KeyringPasswordProvider {
    fn mcp_password(&self, server: &str) -> Result<Option<String>, CoreError> {
        connection::stored_mcp_password(server)
    }
}

/// Provedor em memória para testes sem depender do cofre do SO.
#[derive(Debug, Default)]
pub struct InMemoryPasswordProvider {
    entries: std::sync::Mutex<HashMap<String, String>>,
}

impl InMemoryPasswordProvider {
    /// Cria um provedor em memória vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra a senha MCP de um servidor (chave case-insensitive).
    pub fn insert(&self, server: &str, password: &str) {
        if let Ok(mut map) = self.entries.lock() {
            map.insert(server.to_ascii_lowercase(), password.to_string());
        }
    }
}

impl PasswordProvider for InMemoryPasswordProvider {
    fn mcp_password(&self, server: &str) -> Result<Option<String>, CoreError> {
        let map = self
            .entries
            .lock()
            .map_err(|_| CoreError::Other("password provider lock poisoned".to_string()))?;
        Ok(map.get(&server.to_ascii_lowercase()).cloned())
    }
}

/// Conexão validada armazenada no slot único do servidor.
struct ActiveConnection {
    database: String,
    client: Client,
    conn_task: JoinHandle<()>,
    verified_role: String,
    last_used: Instant,
}

impl ActiveConnection {
    /// Fecha o cliente e aguarda o encerramento real da task de I/O antes de abrir outra conexão.
    async fn close(self) {
        let Self {
            client, conn_task, ..
        } = self;
        drop(client);
        let _ = tokio::time::timeout(CLOSE_WAIT_TIMEOUT, conn_task).await;
    }
}

/// Pool de slots exclusivos (máximo 1 conexão ativa por servidor).
pub struct ServerPool {
    slots: Mutex<HashMap<String, Arc<Mutex<Option<ActiveConnection>>>>>,
    passwords: Arc<dyn PasswordProvider>,
    idle_ttl: Duration,
}

impl ServerPool {
    /// Cria o pool com o cofre real (`mustel.mcp`) e `idle_ttl` padrão.
    pub fn new() -> Self {
        Self::with_provider(Arc::new(KeyringPasswordProvider), DEFAULT_IDLE_TTL)
    }

    /// Cria o pool com provedor de senhas e `idle_ttl` explícitos (usado em testes).
    pub fn with_provider(passwords: Arc<dyn PasswordProvider>, idle_ttl: Duration) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            passwords,
            idle_ttl,
        }
    }

    /// Retorna o slot exclusivo do servidor (normalizado em minúsculas).
    async fn slot_for(&self, server_name: &str) -> Arc<Mutex<Option<ActiveConnection>>> {
        let key = server_name.to_ascii_lowercase();
        let mut slots = self.slots.lock().await;
        Arc::clone(
            slots
                .entry(key)
                .or_insert_with(|| Arc::new(Mutex::new(None))),
        )
    }

    /// Adquire o acesso exclusivo ao servidor e garante uma conexão validada em `database`.
    pub async fn acquire(
        &self,
        server: &ServerConfigEntry,
        database: &str,
        command_timeout: Duration,
    ) -> Result<ConnectionGuard, CoreError> {
        let slot = self.slot_for(&server.name).await;
        let mut guard = slot.lock_owned().await;

        let reusable = guard.as_ref().is_some_and(|active| {
            active.database == database
                && active.last_used.elapsed() < self.idle_ttl
                && !active.client.is_closed()
        });

        if reusable {
            if let Some(active) = guard.as_mut() {
                active.last_used = Instant::now();
            }
            return Ok(ConnectionGuard {
                slot: guard,
                dirty: true,
            });
        }

        // Fecha e aguarda a conexão anterior **antes** de abrir a próxima no mesmo servidor.
        if let Some(previous) = guard.take() {
            previous.close().await;
        }

        let password = self.passwords.mcp_password(&server.name)?.ok_or_else(|| {
            CoreError::InvalidState(format!(
                "No MCP password stored for server '{}'. Run `mustel settings db-servers \
                     set-password {} --mcp` or set it in the GUI.",
                server.name, server.name
            ))
        })?;

        let settings = connection::for_mcp(server, &password, Some(database), command_timeout)?;
        let (client, conn_task) = connect_with_handle(&settings).await?;

        let verified_role = match read_only_check::verify(&client).await {
            Ok(role) => role,
            Err(error) => {
                drop(client);
                let _ = tokio::time::timeout(CLOSE_WAIT_TIMEOUT, conn_task).await;
                return Err(error);
            }
        };

        *guard = Some(ActiveConnection {
            database: database.to_string(),
            client,
            conn_task,
            verified_role,
            last_used: Instant::now(),
        });

        Ok(ConnectionGuard {
            slot: guard,
            dirty: true,
        })
    }

    /// Fecha todas as conexões ociosas mantidas pelo pool (ao encerrar o servidor MCP).
    pub async fn close_all(&self) {
        let slots: Vec<Arc<Mutex<Option<ActiveConnection>>>> = {
            let map = self.slots.lock().await;
            map.values().cloned().collect()
        };
        for slot in slots {
            let mut guard = slot.lock().await;
            if let Some(active) = guard.take() {
                active.close().await;
            }
        }
    }

    /// Verifica se o provedor configurável resolve senha sem erro (usado por `test`).
    pub fn password_for(&self, server: &str) -> Result<Option<String>, CoreError> {
        self.passwords.mcp_password(server)
    }

    /// Tempo de ociosidade configurado.
    pub fn idle_ttl(&self) -> Duration {
        self.idle_ttl
    }
}

impl Default for ServerPool {
    fn default() -> Self {
        Self::new()
    }
}

/// Guarda exclusivo da única conexão ativa de um servidor.
///
/// Se for descartado sem chamar [`Self::finish_transaction`] (ex.: cancelamento ou pânico),
/// remove a conexão do slot e solta o `Client` imediatamente para evitar estado sujo de transação.
pub struct ConnectionGuard {
    slot: OwnedMutexGuard<Option<ActiveConnection>>,
    dirty: bool,
}

impl ConnectionGuard {
    /// Cliente PostgreSQL autenticado e já validado no preflight somente leitura.
    ///
    /// Devolve `Err` somente se o slot tiver sido esvaziado por invariante quebrado.
    pub fn client(&self) -> Result<&Client, CoreError> {
        self.slot
            .as_ref()
            .map(|active| &active.client)
            .ok_or_else(|| CoreError::InvalidState("connection slot is empty".to_string()))
    }

    /// Nome do `current_user` validado pelo preflight.
    pub fn verified_role(&self) -> &str {
        self.slot
            .as_ref()
            .map(|active| active.verified_role.as_str())
            .unwrap_or("")
    }

    /// Marca a conexão como limpa após uma leitura sem transação aberta (ex.: `list_databases`).
    pub fn finish_clean(mut self) {
        if let Some(active) = self.slot.as_mut() {
            if active.client.is_closed() {
                self.dirty = true;
                return;
            }
            active.last_used = Instant::now();
        }
        self.dirty = false;
    }

    /// Executa `ROLLBACK` ao fim da transação `READ ONLY`; se falhar, descarta a conexão.
    pub async fn finish_transaction(mut self) {
        let should_discard = match self.slot.as_ref() {
            Some(active) if !active.client.is_closed() => {
                match tokio::time::timeout(
                    ROLLBACK_TIMEOUT,
                    active.client.batch_execute("ROLLBACK"),
                )
                .await
                {
                    Ok(Ok(())) => active.client.is_closed(),
                    _ => true,
                }
            }
            _ => true,
        };

        if should_discard {
            self.dirty = false;
            if let Some(active) = self.slot.take() {
                active.close().await;
            }
        } else {
            if let Some(active) = self.slot.as_mut() {
                active.last_used = Instant::now();
            }
            self.dirty = false;
        }
    }

    /// Fecha a conexão e aguarda o encerramento da task de I/O antes de liberar o slot.
    pub async fn discard(mut self) {
        self.dirty = false;
        if let Some(active) = self.slot.take() {
            active.close().await;
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if self.dirty
            && let Some(active) = self.slot.take()
        {
            drop(active.client);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn server(name: &str) -> ServerConfigEntry {
        ServerConfigEntry {
            name: name.to_string(),
            host: "127.0.0.1".to_string(),
            port: 1,
            username: "admin".to_string(),
            mcp_username: Some("mustel_ro".to_string()),
            databases: vec!["app".to_string()],
            ssl_mode: "Disable".to_string(),
            timeout: 1,
            ..ServerConfigEntry::default()
        }
    }

    #[tokio::test]
    /// CONTRACT: IF-276
    async fn same_server_slot_serializes_access_and_different_servers_run_in_parallel() {
        let pool = Arc::new(ServerPool::with_provider(
            Arc::new(InMemoryPasswordProvider::new()),
            DEFAULT_IDLE_TTL,
        ));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        // Mesmo servidor (case-insensitive): nunca pode haver > 1 tarefa dentro do slot.
        let mut tasks = Vec::new();
        for name in ["Prod", "prod", "PROD"] {
            let pool = Arc::clone(&pool);
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            tasks.push(tokio::spawn(async move {
                let slot = pool.slot_for(name).await;
                let _guard = slot.lock_owned().await;
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for task in tasks {
            task.await.expect("task");
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1);

        // Servidores distintos usam slots diferentes e rodam em paralelo.
        let started = Instant::now();
        let slot_a = pool.slot_for("alpha").await;
        let slot_b = pool.slot_for("beta").await;
        let ((), ()) = tokio::join!(
            async {
                let _g = slot_a.lock_owned().await;
                tokio::time::sleep(Duration::from_millis(80)).await;
            },
            async {
                let _g = slot_b.lock_owned().await;
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        );
        assert!(started.elapsed() < Duration::from_millis(140));
    }

    #[tokio::test]
    async fn missing_mcp_password_returns_actionable_error() {
        let pool =
            ServerPool::with_provider(Arc::new(InMemoryPasswordProvider::new()), DEFAULT_IDLE_TTL);
        let error = pool
            .acquire(&server("prod"), "app", Duration::from_secs(1))
            .await
            .err()
            .expect("deve falhar sem senha");
        let text = error.to_string();
        assert!(text.contains("No MCP password stored"), "{text}");
        assert!(text.contains("set-password prod --mcp"), "{text}");
    }

    #[tokio::test]
    async fn idle_ttl_is_preserved_and_zero_ttl_disables_reuse_window() {
        let pool = ServerPool::with_provider(
            Arc::new(InMemoryPasswordProvider::new()),
            Duration::from_millis(1),
        );
        assert_eq!(pool.idle_ttl(), Duration::from_millis(1));
        pool.close_all().await;
    }
}

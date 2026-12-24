# Plano — Servidor MCP somente leitura (rápido e enxuto para agentes)

> **Status:** em-andamento
> **Criado em:** 2026-12-23
> **Atualizado em:** 2026-12-24
> **Complexidade:** alta
> **Depende de (outros planos):** nenhum

---

## 1. Visão Geral

Expor o Mustel como um servidor MCP local (`mustel mcp serve`, transporte `stdio`) projetado para
agentes de código como **Claude Code**, **Codex** e **Claude Desktop** consultarem bancos
PostgreSQL com **agilidade** e **mínimo consumo de contexto (tokens)**.

O servidor oferece consultas em **1 banco** e em **vários bancos** em paralelo (entre servidores),
além de descoberta mínima de servidores, bancos e schema enxuto — **sempre em modo somente
leitura**, em ciclo fechado de três camadas: allowlist sintática (*fail-closed*), credencial
dedicada somente leitura validada no `pg_catalog` e `BEGIN TRANSACTION READ ONLY` incondicional.
Para proteger bancos de produção e manter baixa latência, o servidor limita a **no máximo 1 conexão
ativa por vez por servidor** (reusando a conexão ociosa no mesmo banco e fechando-a antes de trocar
de banco) e responde **inline em JSON tabular compacto** em 1 único turno, salvando em arquivo
**JSONL** apenas sob demanda (`save_to_file: true`) quando o agente precisar processar grandes
volumes via shell.

---

## 2. Escopo

**Inclui:**
- Novo crate adaptador `crates/mustel-mcp/` (`lib`, sem UI/clap/inquire/egui) e feature default-on
  `mcp` no binário `mustel`.
- Novo comando de topo `mustel mcp` com `mustel mcp serve` (`stdio`) e `mustel mcp test [server]`
  (valida conexão e preflight read-only e orienta como criar o role no Postgres).
- Cadastro opcional de **usuário MCP somente leitura** por servidor (`mcpUsername` no
  `ServerConfigEntry` em `mustel.jsonc` + senha no keyring em serviço dedicado `mustel.mcp`),
  servindo também como opt-in explícito de quais servidores ficam visíveis ao MCP:
  - CLI: flags aditivas em `settings db-servers add` (`--mcp-username`, `--mcp-password`,
    `--mcp-password-stdin`) e `--mcp` em `settings db-servers set-password`;
  - GUI: campos opcionais de usuário/senha MCP e teste de preflight na aba `Servers`.
- Ciclo fechado somente leitura em **3 camadas obrigatórias** (sem opção para desligar):
  1. allowlist `sqlparser` (*fail-closed*, exatamente 1 statement);
  2. preflight no `pg_catalog` recusando superuser, roles privilegiados e qualquer permissão de
     escrita/`CREATE`;
  3. `BEGIN TRANSACTION READ ONLY` hardcoded (com `ROLLBACK` limpo ao fim da leitura).
- Controle de conexões garantindo **no máximo 1 conexão ativa por vez por servidor** (inclusive
  entre chamadas MCP concorrentes e durante troca de banco), com reuso da única conexão ociosa no
  mesmo `(server, database)` e paralelismo apenas entre servidores distintos.
- Superfície enxuta de **5 tools MCP**:
  1. `list_servers`
  2. `list_databases(server)`
  3. `get_schema(server, database, schema?, filter?, tables?)`
  4. `query(server, database, sql, limit?, save_to_file?)`
  5. `query_many(targets, sql, limit_per_db?, save_to_file?)`
- Modelo de resposta **Híbrido-A**:
  - padrão: **JSON tabular compacto** inline em 1 chamada, com valores nativos (`null`, números,
    booleanos, arrays, enums) e corte antecipado no `QueryStream` em `limit + 1` / `max_inline_bytes`;
  - sob demanda (`save_to_file: true`): escrita em arquivo **JSONL** privado (`0700`/`0600`) com
    cap de segurança, limpeza/retenção e retorno do caminho + prévia compacta.
- Extração da resolução servidor → conexão para `mustel-core` (eliminando duplicação entre CLI, GUI
  e MCP).
- Contrato (`docs/contrato-de-interface.md` + snapshots), testes unitários, testes stdio, testes
  gated Postgres e documentação Diátaxis.

**Exclui explicitamente:**
- **Qualquer escrita (DML/DDL)**, aprovação de escrita em duas fases ou modo para desabilitar
  read-only no MCP.
- **Query Selectors (`gui.selections` / `custom_databases`)** — removidos da v1 para manter o
  modelo de segurança e a superfície simples.
- **Recursos MCP (`mustel://...`), prompts MCP e paginação de CSV em disco** (`start_bulk_query` /
  `get_bulk_query` / `read_bulk_csv`) — substituídos pelo modelo Híbrido-A.
- Reuso do formato CSV legado (BOM, CRLF, `RawValue` `.NET` que converte arrays em
  `System.String[]`) ou do retry com backoff de 7 s de `executor.rs` no caminho MCP.
- Alteração no formato do CSV ou comportamento existente do CLI (`query run`, `database`,
  `settings`).
- Transporte HTTP/SSE (v1 é somente `stdio`).
- Backup/restore ou `generate_sql` via MCP.
- Compartilhamento de conexões entre processos distintos (cada processo `mustel mcp serve` gerencia
  seus próprios slots de servidor).

> Se durante a execução surgir algo na lista "Exclui", **NÃO implementar**.
> Registrar na seção 8 (Questões em Aberto) e perguntar ao usuário.

---

## 3. Decisões

Decisões travadas durante a exploração. O agente **não reabre** estas escolhas sem justificativa
explícita e aprovação do usuário.

| # | Decisão | Escolha | Razão |
|---|---|---|---|
| D1 | Superfície e transporte | `mustel mcp serve` embutido no binário `mustel` (feature `mcp` default-on), transporte `stdio` | Pronto para Claude Code, Codex e Claude Desktop sem binário extra; mesmo padrão da feature `gui` |
| D2 | Fronteira de crates | Novo crate `crates/mustel-mcp/` (adaptador); `mustel-core` não conhece MCP nem UI | Regra do `AGENTS.md`: core limpo, comandos finos |
| D3 | Garantia de somente leitura | Ciclo fechado em **3 camadas obrigatórias**: allowlist `sqlparser` + usuário Postgres somente leitura validado no `pg_catalog` + `BEGIN TRANSACTION READ ONLY` | Fecha inclusive brechas de superuser/funções administrativas que `BEGIN READ ONLY` sozinho não barra |
| D4 | Cadastro de credencial MCP | Usuário MCP opcional no servidor (`ServerConfigEntry.mcp_username`) + senha no keyring separado `mustel.mcp` | Preserva o usuário normal de CLI/GUI e serve como opt-in explícito: servidor sem `mcpUsername` não existe para o MCP |
| D5 | Concorrência por servidor | **Máximo 1 conexão ativa por vez por servidor** (`Mutex` por servidor), com reuso no mesmo banco e fechamento antes de trocar de banco | Protege produção de saturação e acelera queries sequenciais no mesmo banco sem abrir segunda conexão |
| D6 | Modelo de resposta | **Híbrido-A**: inline rápido por padrão (corta `QueryStream` em `limit + 1`) + `save_to_file: true` sob demanda gravando **JSONL** | Resolve 95% em 1 turno sem lixo em disco, evita despejar tabelas gigantes por esquecimento de `LIMIT`, e dá arquivo pronto para `jq`/`python`/`duckdb` quando necessário |
| D7 | Formato inline | **JSON tabular agrupado** (`cols` + `rows`, `empty_count`, `errors`) com valores nativos (`null`, arrays, enums) | Minimiza tokens (zero repetição de chaves e de `server`/`db`), evita linhas tortas de schema heterogêneo e não perde tipos/arrays como o formato `.NET` |
| D8 | Ferramentas da v1 | 5 tools: `list_servers`, `list_databases`, `get_schema`, `query`, `query_many` | Mínimo de informação útil para o agente descobrir alvos/schema e consultar 1 ou vários bancos com baixo custo de prompt |
| D9 | Query Selectors | **Fora da v1** | Evita complexidade de credenciais em connection strings retornadas por queries e mantém a análise focada |
| D10 | Sem retry de erro SQL | Caminho MCP não usa o `executor.rs` nem seu backoff de 3 retries (1s+2s+4s) para erros SQL | Erro de sintaxe/coluna/permissão deve falhar imediatamente para o agente corrigir rápido |
| D11 | Protocolo MCP (`stdio`) | SDK oficial **`rmcp`** com features mínimas (`server` + `transport-io`, sem HTTP) | Compatibilidade garantida entre agentes (Claude Code, Codex, Claude Desktop), JSON Schema automático (`schemars`) e cancelamento nativo (`CancellationToken`) |
| D12 | Limites padrão e timeouts | `query`: 200 linhas (teto 1000) / 32 KB; `query_many`: 100 linhas por banco / 64 KB / 20 servidores / 200 bancos / 4 em paralelo; JSONL: 50.000 linhas / 50 MB / 20 arquivos; `command_timeout = 30 s` + `SET LOCAL statement_timeout`; `idle_ttl = 60 s` | Protege contexto e bancos de produção mantendo respostas rápidas por padrão |
| D13 | Escopo de bancos por servidor | Seguir o cadastro do Mustel: se `fetchAllDatabases: false`, operar **apenas** nas bases listadas em `databases` (sem consultar `pg_database`); se `fetchAllDatabases: true`, descobrir todas via `pg_database` (filtrando `excludePatterns`) | Coerente com CLI/GUI, zero round-trip extra em lista fixa e respeita o recorte de segurança configurado no `mustel.jsonc` |

---

## 4. Arquitetura / Design

### Visão de alto nível

```text
+------------------------------------------+
| Agente (Claude Code / Codex / Desktop)   |
+--------------------+---------------------+
                     | JSON-RPC 2.0 (stdio; stdout = só JSON, stderr = logs)
                     v
+------------------------------------------+
| mustel mcp serve  (crates/mustel-mcp)    |
|  - Protocolo MCP (initialize/ping/tools) |
|  - 5 tools: list_servers, list_databases |
|             get_schema, query, query_many|
|  - Formatação JSON tabular + JSONL export|
|  - ServerPool: Mutex por servidor (<= 1) |
+--------------------+---------------------+
                     |
                     v
+------------------------------------------+
| mustel-core (sem dependência de MCP/UI)  |
|  - query::read_only_policy (allowlist)   |
|  - postgres::read_only_check (pg_catalog)|
|  - postgres::json_value (Row -> Value)   |
|  - usecases::connection (server -> conn) |
|  - usecases::schema / ddl (catálogo)     |
|  - credentials (service "mustel.mcp")    |
|  - private_fs (exports 0700 / 0600)      |
+--------------------+---------------------+
                     | tokio-postgres (BEGIN TRANSACTION READ ONLY)
                     v
              [( PostgreSQL )]
```

### Ciclo de vida do slot único por servidor (`<= 1` conexão ativa)

```text
ServerPool { slots: HashMap<server_lower, Arc<Mutex<Option<ActiveConnection>>>> }

acquire(server, database):
  1. lock(slot[server]).await   <-- serializa TODAS as operações naquele servidor
  2. if slot has ActiveConnection:
       if same database && age < IDLE_TTL && !client.is_closed():
           return guard (reuso ~5 ms, preflight já validado!)
       else:
           drop(client)
           conn_task.await (com timeout curto)   <-- fecha antes de abrir a nova
  3. connect(mcp_settings) + spawn conn_task
  4. verify_read_only_role(&client).await        <-- preflight pg_catalog
       se falhar: drop(client) + conn_task.await + Err(mensagem acionável)
  5. guarda ActiveConnection no slot e executa sob BEGIN TRANSACTION READ ONLY + SET LOCAL statement_timeout
  6. ao terminar (ou cortar no limit+1 / erro):
       tenta ROLLBACK; se falhar ou closed, descarta conexão antes de soltar o lock
```

- **Entre servidores diferentes** (`query_many`): `Semaphore(max_parallel_servers)` (default `4`)
  permite paralelismo entre servidores distintos, enquanto os bancos de **um mesmo servidor**
  correm sequencialmente dentro do mesmo slot.

### Contratos de resposta (mínimo de tokens)

1. **`list_servers`**
   ```json
   {"servers": [{"name": "prod", "mode": "discover"}, {"name": "analytics", "databases": ["dw"]}]}
   ```
   *(Lista apenas servidores com `mcpUsername` configurado; nunca devolve host, porta, usuário ou senha.)*

2. **`list_databases(server)`**
   ```json
   {"server": "prod", "databases": ["tenant_a", "tenant_b"]}
   ```
   *(Segue o cadastro — D13: se `fetchAllDatabases: false`, devolve apenas `databases` filtradas por `excludePatterns`, sem conectar; se `fetchAllDatabases: true`, consulta `pg_database` usando o slot único do servidor. `get_schema`, `query` e `query_many` também respeitam esse mesmo escopo e recusam bancos fora da lista quando `fetchAllDatabases: false`.)*

3. **`get_schema(server, database, schema?, filter?, tables?)`**
   - **Visão geral (sem `tables`):** devolve tabelas/views agrupadas por schema (filtradas por
     `schema`/`filter`). Se o total filtrado for `<= 20` relações, inclui colunas compactas inline;
     se for maior, devolve apenas os nomes e `total_tables` para o agente filtrar ou pedir `tables`.
   - **Detalhe (`tables: [...]`):**
     ```json
     {
       "tables": {
         "public.orders": {
           "cols": ["id:bigint*", "customer_id:bigint!", "status:text!", "note:text"],
           "fks": ["customer_id->public.customers.id"]
         }
       }
     }
     ```
     *(Convenção compacta documentada na descrição da tool: `*` = PK, `!` = NOT NULL.)*

4. **`query(server, database, sql, limit?, save_to_file?)`**
   - Padrão inline (`limit` default `200`, teto `1000`, `max_inline_bytes = 32_768`):
     ```json
     {"cols": ["id", "status"], "rows": [[1, "open"], [2, "stuck"]]}
     ```
     Quando corta no teto, inclui `"truncated": true` e `"hint": "refine with WHERE/LIMIT or pass save_to_file=true"`.
   - Com `save_to_file: true` (cap `50_000` linhas / `50 MB`):
     ```json
     {
       "file": "/.../mcp-exports/20261223_230000_a1b2.jsonl",
       "format": "jsonl",
       "cols": ["id", "status"],
       "total_rows": 14320,
       "sample": [[1, "open"], [2, "stuck"]]
     }
     ```

5. **`query_many(targets, sql, limit_per_db?, save_to_file?)`**
   - `targets`: lista de `{"server": "prod", "databases": ["a", "b"]}` (ou `"all": true` para usar
     os bancos descobertos/configurados do servidor, respeitando `excludePatterns`).
   - Padrão inline (`limit_per_db` default `100`, `max_inline_bytes = 64_000`, caps: `20` servidores,
     `200` bancos, `command_timeout = 30 s`):
     ```json
     {
       "cols": ["id", "status"],
       "results": [
         {"server": "prod", "db": "tenant_a", "rows": [[1, "stuck"]]},
         {"server": "prod", "db": "tenant_b", "cols": ["id", "state"], "rows": [[7, "err"]], "truncated": true}
       ],
       "empty_count": 48,
       "errors": [{"server": "prod", "db": "tenant_z", "error": "3D000: database does not exist"}]
     }
     ```
     *(Se todos os bancos tiverem as mesmas colunas, `cols` aparece só no topo; `cols` por item só
     aparece se divergir; `empty_count` evita listar dezenas de bancos vazios; `errors` só aparece
     se houver falhas.)*
   - Com `save_to_file: true`: grava JSONL único com objetos `{"_server":"...","_db":"...", ...}` e
     devolve `file`, `format`, `total_rows`, `empty_count`, `errors` (se houver) e `sample` (até 20
     linhas).

### Tipos / arquivos novos

- `crates/mustel-core/src/usecases/connection.rs` — resolução `ServerConfigEntry` + senha →
  `ConnectionSettings` / `ServerRun` (incluindo variante MCP via serviço `mustel.mcp`),
  compartilhada por CLI, GUI e MCP.
- `crates/mustel-core/src/query/read_only_policy.rs` — allowlist `sqlparser` (*fail-closed*, 1
  statement, sem DML/DDL/`COPY`/`SET`/`CALL`/`DO`/`EXPLAIN ANALYZE`/`SELECT INTO`/locking).
- `crates/mustel-core/src/postgres/read_only_check.rs` — preflight no `pg_catalog` (atributos do
  role, papéis perigosos predefinidos, `CREATE` em schemas não-sistema e escrita em relações) +
  mensagem acionável com SQL para criar o usuário read-only.
- `crates/mustel-core/src/postgres/json_value.rs` — decodificação de `tokio_postgres::Row` para
  `Vec<serde_json::Value>` (preservando `null`, números, booleanos, `numeric` exato, ISO-8601,
  arrays, enums, `bytea` hex e fallback seguro para tipos desconhecidos).
- `crates/mustel-mcp/Cargo.toml` — crate adaptador (sem UI/clap).
- `crates/mustel-mcp/src/lib.rs` — ponto de entrada `serve(token)` e `test_servers(...)`.
- `crates/mustel-mcp/src/server.rs` — handler MCP sobre `rmcp` (`server` + `transport-io`), registro das 5 tools com schemas gerados por `schemars` e cancelamento via `CancellationToken` (D11).
- `crates/mustel-mcp/src/pool.rs` — `ServerPool` com `Mutex` por servidor (`<= 1` conexão ativa),
  idle TTL, fechamento garantido antes de trocar de banco e `ROLLBACK` limpo.
- `crates/mustel-mcp/src/executor.rs` — execução read-only single/multi-DB em memória com corte
  antecipado (`limit + 1` / `max_inline_bytes`) e exportação JSONL privada (`save_to_file`).
- `crates/mustel-mcp/src/export.rs` — escrita de JSONL em `<state_dir>/Mustel/mcp-exports/` via
  `private_fs` (`0700`/`0600`, `create_new`) + retenção/prune.
- `crates/mustel-mcp/src/tools/` — `mod.rs`, `discovery.rs` (`list_servers`, `list_databases`),
  `schema.rs` (`get_schema`), `query.rs` (`query`, `query_many`).
- `crates/mustel/src/commands/mcp.rs` — camada fina do subcomando `mustel mcp` (`serve`, `test`).

### Mudanças em tipos existentes

- `crates/mustel-core/src/credentials.rs` — constante `MCP_SERVICE_NAME = "mustel.mcp"` e helper
  `SystemKeyring::mcp()`.
- `crates/mustel-core/src/config/model.rs` — campo opcional `mcp_username: Option<String>`
  (`#[serde(skip_serializing_if = "Option::is_none")]`) em `ServerConfigEntry`.
- `crates/mustel-core/src/usecases/db_servers.rs` — preservar/migrar/remover credencial MCP no
  `save`/`remove`; helper `set_mcp_password` / `delete_mcp_password`.
- `crates/mustel-core/src/usecases/schema.rs` (ou helper dedicado) — expor consulta enxuta de
  tabelas/colunas/PK/FK filtrável por schema/nome para o `get_schema` sem puxar o banco inteiro.
- `crates/mustel-core/src/postgres/client.rs` — variante de conexão que devolve `(Client,
  JoinHandle<()>)` para o `ServerPool` conseguir aguardar o fechamento real da conexão antes de
  abrir outra no mesmo servidor, e suporte a streaming tipado em `Value` sob `BEGIN TRANSACTION READ ONLY`.
- `crates/mustel/Cargo.toml` — feature `mcp` (em `default = ["gui", "mcp"]`), dep opcional
  `mustel-mcp`.
- `crates/mustel/src/cli.rs`, `crates/mustel/src/commands/mod.rs`, `crates/mustel/src/main.rs` —
  subcomando `TopCommand::Mcp(McpArgs)` (`serve`, `test`), flags MCP em `settings db-servers add` e
  `set-password`, e erro de parse em `stderr` quando o primeiro argumento for `mcp` (preservando o
  quirk de `stdout` para os demais comandos).
- `crates/mustel/src/commands/query/settings.rs` e `crates/mustel-gui/src/query.rs` — reusar
  `mustel_core::usecases::connection`.
- `crates/mustel-gui/src/screens/servers.rs` (e `request.rs`/`app.rs`) — campos opcionais de
  usuário/senha MCP no formulário de servidor e botão de teste MCP (preflight read-only), sem
  copiar senha MCP no `copy_from`.

---

## 5. Tarefas

Cada tarefa tem **ID único (T1, T2, ...)** para referência cruzada. O agente marca `- [ ]` → `- [x]`
ao concluir e atualiza a seção 9 (Log).

### Fase 0 — Alinhamento técnico e fundação no `mustel-core`

- [x] **T1** — Fechar as questões técnicas abertas (Q1–Q3 na seção 8) com o dono e registrar na
  seção 3.
  - Depende de: —
  - Paralelizável com: —
  - Concluído quando: Q1–Q3 decididas e registradas na seção 3.
  - Arquivos: `MustelPlans/mcp-server.md`

- [x] **T2** — Adicionar suporte a credencial MCP no modelo e no cofre (`mcp_username` em
  `ServerConfigEntry`, `MCP_SERVICE_NAME = "mustel.mcp"`, `db_servers` preservando/migrando/
  removendo a senha MCP).
  - Depende de: —
  - Paralelizável com: T3, T4, T5
  - Concluído quando: `ServerConfigEntry` omite `mcpUsername` quando `None` (configs antigas e
    snapshots inalterados); `db_servers::{save, remove}` migram/removem a entrada em `mustel.mcp`;
    testes unitários de round-trip e limpeza verdes.
  - Arquivos: `crates/mustel-core/src/config/model.rs`,
    `crates/mustel-core/src/credentials.rs`,
    `crates/mustel-core/src/usecases/db_servers.rs`

- [x] **T3** — Extrair a resolução servidor → conexão para `mustel-core` (`usecases/connection.rs`),
  incluindo resolução de credencial MCP (`mustel.mcp`), e migrar CLI e GUI para reusá-la sem mudar
  comportamento.
  - Depende de: T2
  - Paralelizável com: T4, T5, T6
  - Concluído quando: `query run` e GUI usam a função compartilhada; nenhuma terceira cópia existe;
    `cargo test --workspace` verde (no Linux, com os skips de plataforma conhecidos).
  - Arquivos: `crates/mustel-core/src/usecases/connection.rs`,
    `crates/mustel-core/src/usecases/mod.rs`,
    `crates/mustel/src/commands/query/settings.rs`,
    `crates/mustel-gui/src/query.rs`

- [x] **T4** — Implementar `query::read_only_policy` (allowlist `sqlparser`, *fail-closed*).
  - Depende de: —
  - Paralelizável com: T2, T5, T6
  - Concluído quando: aceita apenas 1 statement de `SELECT` (sem `INTO`, sem `FOR UPDATE`/`SHARE`,
    sem CTE de escrita), `VALUES`, `SHOW` e `EXPLAIN` (sem `ANALYZE`, com statement interno
    read-only); rejeita `COPY` (inclusive `TO STDOUT`), `CALL`, `DO`, `SET`, `RESET`, `LOCK`,
    `VACUUM`, `PREPARE`/`EXECUTE`, DML/DDL, múltiplos statements, SQL vazio e erro de parse;
    `cargo test -p mustel-core` verde com matriz completa de casos positivos e negativos.
  - Arquivos: `crates/mustel-core/src/query/read_only_policy.rs`,
    `crates/mustel-core/src/query/mod.rs`

- [x] **T5** — Implementar `postgres::read_only_check` (preflight no `pg_catalog`) + teste de
  integração gated Postgres.
  - Depende de: —
  - Paralelizável com: T2, T4, T6
  - Concluído quando: consulta única no `pg_catalog` rejeita `rolsuper`, `rolbypassrls`,
    `rolcreatedb`, `rolcreaterole`, `rolreplication`, membership em papéis de escrita/execução do
    servidor, `CREATE` em schemas não-sistema e `INSERT`/`UPDATE`/`DELETE`/`TRUNCATE` em qualquer
    relação; mensagem de erro lista a causa exata e o SQL de correção; testes gated com role
    superuser (recusado), role com `CREATE` em `public` (recusado) e role com `pg_read_all_data`
    (aceito) passam com `MUSTEL_PG_TEST_URL`.
  - Arquivos: `crates/mustel-core/src/postgres/read_only_check.rs`,
    `crates/mustel-core/src/postgres/mod.rs`,
    `crates/mustel-core/tests/postgres_integration.rs`

- [x] **T6** — Implementar `postgres::json_value` (`Row` → `Vec<serde_json::Value>`) e conexão com
  `JoinHandle` rastreável em `postgres/client.rs`, sem alterar o `RawValue` do CLI.
  - Depende de: —
  - Paralelizável com: T2, T4, T5
  - Concluído quando: `NULL`, `bool`, inteiros, floats (`NaN`/`Inf` seguros), `numeric` (string
    exata), `json`/`jsonb`, datas/timestamps (ISO-8601), `uuid`, `bytea` (hex com teto), arrays,
    enums e fallback de tipos desconhecidos têm testes unitários + gated; `RawValue` e testes de
    contrato CSV permanecem intactos.
  - Arquivos: `crates/mustel-core/src/postgres/json_value.rs`,
    `crates/mustel-core/src/postgres/client.rs`,
    `crates/mustel-core/src/postgres/mod.rs`,
    `crates/mustel-core/tests/postgres_integration.rs`

- [x] **T7** — Adicionar consulta enxuta de schema filtrável em `usecases/schema.rs` (tabelas/views
  filtradas por schema/nome e detalhe sob demanda com colunas, PK, `NOT NULL` e FKs).
  - Depende de: —
  - Paralelizável com: T2, T4, T5, T6
  - Concluído quando: busca por filtro não traz o banco inteiro; modo detalhe devolve apenas as
    tabelas pedidas com PK (`*`), `NOT NULL` (`!`) e FKs; testes unitários + gated verdes.
  - Arquivos: `crates/mustel-core/src/usecases/schema.rs`,
    `crates/mustel-core/tests/postgres_integration.rs`

### Fase 1 — Cadastro do usuário MCP no CLI e na GUI

- [x] **T8** — Adicionar flags MCP no CLI (`settings db-servers add --mcp-username/--mcp-password/
  --mcp-password-stdin` e `settings db-servers set-password --mcp`), mantendo 100% da paridade dos
  comandos existentes quando as flags não são usadas.
  - Depende de: T2
  - Paralelizável com: T9, T10
  - Concluído quando: gravar, atualizar e trocar senha MCP funciona pelo CLI; nenhuma captura do
    baseline (`contract_replay`) nem snapshot pré-existente quebra sem atualização deliberada;
    `-W`/`--mcp-password` avisa em TTY como `-W`.
  - Arquivos: `crates/mustel/src/cli.rs`,
    `crates/mustel/src/commands/settings/db_servers/add.rs`,
    `crates/mustel/src/commands/settings/db_servers/set_password.rs`,
    `crates/mustel/src/main.rs`

- [x] **T9** — Adicionar campos opcionais de usuário/senha MCP (e botão de teste read-only) na aba
  `Servers` da GUI.
  - Depende de: T2, T3, T5
  - Paralelizável com: T8, T10
  - Concluído quando: criar/editar servidor permite definir/remover `mcpUsername` e gravar senha no
    keyring `mustel.mcp`; `update` preserva a senha MCP existente; `copy_from` **não** copia a
    senha MCP; botão de teste MCP valida o preflight read-only e exibe o resultado; testes em
    `cargo test -p mustel-gui` verdes.
  - Arquivos: `crates/mustel-gui/src/screens/servers.rs`,
    `crates/mustel-gui/src/request.rs`,
    `crates/mustel-gui/src/app.rs`

### Fase 2 — Crate `mustel-mcp`: protocolo, pool de 1 conexão e executor híbrido

- [x] **T10** — Criar crate `crates/mustel-mcp/` sobre `rmcp` (`server` + `transport-io`, `schemars`)
  com servidor MCP `stdio` (`initialize`, `ping`, `tools/list`, `tools/call`, cancelamento) e ligar
  `mustel mcp serve` + `mustel mcp test` no binário (feature `mcp` default-on).
  - Depende de: T1, T2, T3, T5
  - Paralelizável com: T8, T9
  - Concluído quando: `mustel mcp serve` responde a `initialize`, `ping` e `tools/list` com stdout
    **100% JSON-RPC** (zero `println!`, logs só em stderr); erro de parse em `mustel mcp ...` vai
    para stderr; término de stdin encerra o processo limpo; `mustel mcp test` testa conectividade +
    preflight read-only e imprime erro acionável quando o role tem privilégio excessivo;
    `cargo deny check` passa com o `rmcp`.
  - Arquivos: `Cargo.toml`, `crates/mustel/Cargo.toml`, `crates/mustel/src/cli.rs`,
    `crates/mustel/src/main.rs`, `crates/mustel/src/commands/mod.rs`,
    `crates/mustel/src/commands/mcp.rs`, `crates/mustel-mcp/Cargo.toml`,
    `crates/mustel-mcp/src/lib.rs`, `crates/mustel-mcp/src/server.rs`

- [x] **T11** — Implementar `ServerPool` em `crates/mustel-mcp/src/pool.rs` garantindo **máximo 1
  conexão ativa por servidor**, reuso no mesmo banco com idle TTL, fechamento garantido antes de
  trocar de banco, preflight read-only cacheado na conexão e `ROLLBACK` limpo.
  - Depende de: T3, T5, T6, T10
  - Paralelizável com: T12
  - Concluído quando: testes concorrentes provam que 2 chamadas simultâneas no mesmo servidor nunca
    abrem 2 conexões (segunda espera na fila); 2 chamadas seguidas no mesmo `(server, db)` reusaram
    a conexão sem novo handshake; troca de banco fecha a anterior antes de abrir a nova; erro no
    `ROLLBACK` descarta a conexão.
  - Arquivos: `crates/mustel-mcp/src/pool.rs`

- [x] **T12** — Implementar exportação JSONL privada (`crates/mustel-mcp/src/export.rs`) com
  `private_fs` (`0700`/`0600`, `create_new`), cap de linhas/bytes e retenção/prune automático.
  - Depende de: T10
  - Paralelizável com: T11
  - Concluído quando: arquivo nasce em `<state_dir>/Mustel/mcp-exports/` com permissões privadas no
    Unix, recusa symlink/sobrescrita, respeita cap de linhas e bytes e poda arquivos antigos além
    do limite de retenção; testes unitários verdes.
  - Arquivos: `crates/mustel-mcp/src/export.rs`

- [x] **T13** — Implementar o executor híbrido (`crates/mustel-mcp/src/executor.rs`) e as **5 tools**
  (`list_servers`, `list_databases`, `get_schema`, `query`, `query_many`).
  - Depende de: T4, T6, T7, T11, T12
  - Paralelizável com: —
  - Concluído quando:
    - `list_servers` expõe apenas servidores com `mcpUsername` e nenhum dado sensível;
    - `list_databases` segue D13 (lista fixa do cadastro quando `fetchAllDatabases: false`,
      catálogo via slot único quando `true`, sempre filtrando `excludePatterns`);
    - `get_schema`, `query` e `query_many` recusam bancos fora da lista cadastrada quando
      `fetchAllDatabases: false`;
    - `get_schema` entrega visão geral (com colunas se `<= 20` tabelas) e detalhe filtrado com
      PK/FK;
    - `query` e `query_many` passam pelas 3 camadas read-only + `SET LOCAL statement_timeout`,
      aplicam os limites de D12, cortam o `QueryStream` em `limit + 1` / `max_inline_bytes`,
      retornam JSON tabular agrupado (`empty_count`, `errors` separados), não retentam erro SQL,
      e gravam JSONL + prévia de 20 linhas apenas quando `save_to_file: true`;
    - servidores sem `mcpUsername` são recusados em todas as tools.
  - Arquivos: `crates/mustel-mcp/src/executor.rs`,
    `crates/mustel-mcp/src/tools/mod.rs`,
    `crates/mustel-mcp/src/tools/discovery.rs`,
    `crates/mustel-mcp/src/tools/schema.rs`,
    `crates/mustel-mcp/src/tools/query.rs`

### Fase 3 — Testes, contrato e documentação

- [x] **T14** — Testes de integração stdio (`crates/mustel-mcp/tests/stdio.rs`) e testes gated
  Postgres (`crates/mustel-mcp/tests/postgres_integration.rs`).
  - Depende de: T13
  - Paralelizável com: T15, T16
  - Concluído quando:
    - teste stdio cobre `initialize`, `ping`, `tools/list`, erro de validação, recusa de escrita,
      recusa de banco fora da lista fixa (D13) e prova que toda linha do stdout é JSON-RPC válido;
    - teste gated Postgres prova: role superuser recusado, role read-only aceito, `SELECT` com
      função de escrita bloqueado (`25006`), `COPY TO STDOUT` recusado pela allowlist, corte em
      `limit + 1` (`truncated: true`), `save_to_file: true` gerando JSONL válido, `query_many` em 2
      bancos do mesmo servidor respeitando 1 conexão por vez (conferível via `pg_stat_activity`),
      e `get_schema` em 2 níveis.
  - Arquivos: `crates/mustel-mcp/tests/stdio.rs`,
    `crates/mustel-mcp/tests/postgres_integration.rs`

- [x] **T15** — Atualizar o contrato (`docs/contrato-de-interface.md`), cobertura de superfície e
  snapshots de `--help` (a partir de `IF-273`), e atualizar `deny.toml`/`sbom.cdx.json` para o
  `rmcp` e suas dependências.
  - Depende de: T8, T10, T13
  - Paralelizável com: T14, T16
  - Concluído quando: `contract_manifest`, `contract_surface`, `cli_tree` e `contract_text` verdes
    (com atualização deliberada apenas nos snapshots afetados pelo novo subcomando `mcp` e pelas
    flags aditivas de `db-servers`); novas linhas `IF-273+` com testes reais; `cargo deny check`
    verde e `sbom.cdx.json` sincronizado com `Cargo.lock`.
  - Arquivos: `docs/contrato-de-interface.md`, `crates/mustel/tests/**`, `deny.toml`,
    `sbom.cdx.json`

- [x] **T16** — Documentação Diátaxis e exemplo de configuração:
  - `docs/how-to/usar-mcp-com-agentes.md` (criar role somente leitura no Postgres, configurar
    `mcpUsername` + senha, conectar no Claude Code, Codex e Claude Desktop);
  - `docs/reference/mcp.md` (subcomandos, 5 tools, parâmetros, formatos JSON tabular e JSONL,
    limites e erros);
  - `docs/explanation/mcp.md` (por que 3 camadas read-only, por que 1 conexão por servidor, por que
    Híbrido-A em vez de CSV em disco);
  - atualizar `docs/README.md`, `docs/explanation/decisoes.md` (nova decisão `D32`),
    `mustel.example.jsonc` e `AGENTS.md`.
  - Depende de: T13, T15
  - Paralelizável com: T14
  - Concluído quando: `documentation_links_resolve` verde; exemplos de config e de schema das tools
    batem com a implementação; nenhuma referência a `MustelPlans/` na documentação de produto.
  - Arquivos: `docs/how-to/usar-mcp-com-agentes.md`, `docs/reference/mcp.md`,
    `docs/explanation/mcp.md`, `docs/README.md`, `docs/explanation/decisoes.md`,
    `mustel.example.jsonc`, `AGENTS.md`

### Fase 4 — Verificação final

- [ ] **T17** — Rodar todas as verificações da seção 6 (build, fmt, clippy, gate completo, testes
  gated Postgres, grep de resíduos, verificação de `cargo tree -p mustel-core` e smoke com cliente
  MCP real). *(Automação + Postgres 18.6 concluídos; pendentes apenas as 2 verificações externas
  do dono: QA Gate em `windows-latest` e smoke manual com Claude Code/Codex.)*
  - Depende de: T14, T15, T16
  - Paralelizável com: —
  - Concluído quando: todas as checagens da seção 6 passam e os resultados ficam registrados na
    seção 9.
  - Arquivos: nenhum (apenas ajustes pontuais se algo falhar).

---

## 6. Estratégia de Verificação

- **Formatação:** `cargo fmt --all -- --check` — zero diff.
- **Lint:** `cargo clippy --workspace --all-targets --all-features -- -D warnings` — zero warnings.
- **Isolamento do core:** `cargo tree -p mustel-core` — não contém `clap`, `inquire`, `indicatif`,
  `egui` nem `mustel-mcp`.
- **Build com e sem feature:**
  - `cargo build --workspace`
  - `cargo build -p mustel --no-default-features`
- **Gate:** `cargo test --workspace` (no Windows sem skips; no Linux, pular apenas os casos
  pré-existentes de plataforma Windows: `-- --skip root_help_snapshot --skip query_run_help_snapshot --skip replay_database_pgpass`, registrando o QA Gate em `windows-latest` antes de fechar o plano).
- **Integração Postgres (gated):**
  ```bash
  MUSTEL_PG_TEST_URL=postgres://postgres:dev@localhost:55432/mustel_test \
    cargo test -p mustel-core -p mustel-mcp --test postgres_integration
  ```
- **Keyring (gated, quando houver cofre):** `MUSTEL_KEYRING_TESTS=1 cargo test -p mustel-core`.
- **Dependências e licenças:** `cargo deny check` (ou `cargo about` se `cargo-deny` não estiver instalado) — verde com `rmcp` e `schemars`.
- **Stdio puro:** `cargo test -p mustel-mcp --test stdio` — garante que 100% do stdout é JSON-RPC.
- **Grep de resíduos:**
  - `grep -rn "println!" crates/mustel-mcp/src` → zero;
  - `grep -rn "unwrap()\|expect(" crates/mustel-mcp/src` → zero fora de `#[cfg(test)]`;
  - `grep -rn "MustelPlans/" docs/` → zero (regra Diátaxis do `AGENTS.md`).
- **Segredos:** nenhum output de tool, arquivo JSONL ou log contém senha, `host`/`port` ou
  connection string.
- **Links:** `cargo test -p mustel-core --test contract_decisions` (`documentation_links_resolve`)
  verde.
- **Smoke manual:** conectar Claude Code ou Codex em `mustel mcp serve`, listar servidores/bancos,
  inspecionar schema, rodar `query` inline, rodar `query` com `save_to_file: true` e confirmar
  rejeição de `INSERT`/`COPY`/role com privilégio de escrita.

> O agente só marca o plano como `concluído` após **todas** as verificações passarem. Se algo
> falhar, registrar na seção 9 e tentar correção antes de devolver ao usuário.

---

## 7. Riscos e Mitigação

| Risco | Prob | Impacto | Mitigação |
|---|---|---|---|
| Preflight no `pg_catalog` dar falso positivo em Postgres < 15 por causa de `CREATE` no schema `public` concedido a `PUBLIC` | alta | médio | Detectar esse caso específico e devolver mensagem acionável com o comando `REVOKE CREATE ON SCHEMA public FROM PUBLIC;` |
| Conexão antiga no mesmo servidor ainda aberta no backend do Postgres ao trocar de banco | média | médio | Guardar o `JoinHandle` da task da conexão no `ServerPool`, fazer `drop(client)` e aguardar o término da task antes de abrir a próxima conexão |
| Conexão reutilizada ficar em estado `idle in transaction` ou `aborted` após erro/corte antecipado | média | alto | Sempre executar `ROLLBACK` ao fim de cada operação; se falhar ou `client.is_closed()`, descartar a conexão antes de liberar o `Mutex` |
| `println!`, aviso de `-W` ou erro de parse do `clap` vazarem no `stdout` e quebrarem o protocolo `stdio` | média | alto | Proibir `println!` em `mustel-mcp`, redirecionar erro de parse de `mustel mcp ...` para `stderr` e provar pureza do stdout em teste de processo |
| `get_schema` em banco com centenas de tabelas estourar o contexto do agente | média | médio | Dois níveis na mesma tool: visão geral só com nomes quando `> 20` tabelas + filtro por schema/substring + detalhe explícito com `tables: [...]` |
| Tipo PostgreSQL exótico (enum, interval, PostGIS) falhar na decodificação binária | média | médio | Decodificador próprio `json_value` cobrindo escalares, arrays, enums e domínios, com fallback informativo em vez de abortar a query inteira |
| Query pesada sem `LIMIT` rodar lenta no banco mesmo com corte em `limit + 1` | média | médio | Aplicar `command_timeout` (30 s) na abertura e por leitura + `SET LOCAL statement_timeout` dentro da transação `READ ONLY` (D12) |
| `rmcp` (0.x) introduzir dependência com licença fora do `deny.toml` ou churn de API | baixa | médio | Habilitar apenas features mínimas (`server`, `transport-io`), validar com `cargo deny check` logo em T10 e fixar no `Cargo.lock` |
| Acúmulo de arquivos JSONL no diretório de exports | baixa | baixo | Retenção automática (últimos 20 arquivos / 24 h) podada em cada `save_to_file: true` e diretório `0700` / arquivo `0600` |
| Quebra acidental nos snapshots/replays do CLI existente ao adicionar `mcp` e flags de `db-servers` | média | médio | Manter flags de `db-servers` estritamente aditivas, `mcpUsername` omitido quando `None`, e atualizar deliberadamente apenas os snapshots afetados |

---

## 8. Questões em Aberto

Nenhuma questão bloqueante em aberto — todas fechadas pelo dono em 2026-12-23:

- [x] **Q1 — Protocolo MCP (`stdio`):** usar o SDK oficial **`rmcp`** com features mínimas
  (`server` + `transport-io`), validando `deny.toml` e atualizando `sbom.cdx.json` (D11).
- [x] **Q2 — Limites padrão iniciais:** defaults aprovados, incluindo `SET LOCAL statement_timeout`
  alinhado ao `command_timeout` de `30 s` (D12).
- [x] **Q3 — Escopo de bancos por servidor:** seguir o mesmo comportamento do Mustel — lista fixa
  do cadastro quando `fetchAllDatabases: false` (sem consultar `pg_database`), descoberta completa
  quando `fetchAllDatabases: true`, sempre aplicando `excludePatterns` (D13).

---

## 9. Log de Execução

Append-only. O agente registra cada avanço relevante (início, conclusão, bloqueio, paralelização,
falhas). Mantém o "Atualizado em" sincronizado.

- `[2026-12-23 23:00]` Plano criado do zero como `rascunho`, substituindo o antigo
  `MustelPlans/mcp-bulk-analysis.md` (removido a pedido do dono). Aguardando confirmação de Q1–Q3
  para iniciar a execução.
- `[2026-12-23 23:13]` T1 concluída — Q1 (`rmcp`), Q2 (limites padrão + `SET LOCAL statement_timeout`)
  e Q3 (escopo de bancos seguindo o cadastro: lista fixa vs `fetchAllDatabases: true`) fechadas
  pelo dono e registradas em D11–D13. Plano pronto para execução.
- `[2026-12-23 23:16]` Execução iniciada pelo mustel-apply (`/goal`).
- `[2026-12-23 23:20]` T2 concluída — `MCP_SERVICE_NAME = "mustel.mcp"`, `SystemKeyring::mcp()`, `mcp_username` opcional em `ServerConfigEntry` e migração/remoção/validação em `db_servers`; 43/43 testes direcionados verdes.
- `[2026-12-23 23:22]` T3 concluída — `usecases/connection.rs` criado e CLI/GUI migrados para reusá-lo (incluindo `for_mcp` e `stored_mcp_password`).
- `[2026-12-23 23:25]` T4 concluída — `query/read_only_policy.rs` (allowlist fail-closed com `sqlparser 0.63.0`, incluindo bloqueio de `EXPLAIN (ANALYZE)` via `UtilityOption` e nota de que `TABLE` não é aceito pelo dialeto Postgres do `sqlparser 0.63.0`).
- `[2026-12-23 23:25]` T5 concluída — `postgres/read_only_check.rs` (preflight no `pg_catalog` + `RECOMMENDED_ROLE_SQL` + dica `public`) e teste gated em `postgres_integration.rs`.
- `[2026-12-23 23:25]` T6 concluída — `postgres/json_value.rs` (escalares, floats especiais, `numeric` de precisão arbitrária, datas/timestamps ISO-8601, `uuid`, `inet`/`cidr`, `interval`, `bytea` truncado, arrays com `null`, enums, domínios e fallback), `connect_with_handle` e `JsonQueryStream::open_read_only` em `client.rs` + teste gated.
- `[2026-12-23 23:25]` T7 concluída — `list_relations`, `load_table_details`, `parse_table_ref`, `CompactColumn` e `ForeignKeyRef` em `usecases/schema.rs` + teste gated.
- `[2026-12-23 23:25]` T8 concluída — flags `--mcp-username`/`--mcp-password`/`--mcp-password-stdin` em `db-servers add` e `--mcp` em `set-password`, aviso de senha na linha de comando, testes em `cli_tree.rs` e registro em `UNIT_COVERED` (`contract_surface.rs`).
- `[2026-12-23 23:26]` T9 concluída — campos MCP, encadeamento sequencial `Saved -> SetPassword -> SetMcpPassword -> ReloadServers` (evitando descarte pelo `spawn` único), `Test MCP` com `read_only_check::verify` e cobertura em `actions.rs`/`activity_log.rs`/`app.rs`/`screens/servers.rs`. Marco Etapa 1 verde: `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` (0 avisos) e `MUSTEL_CONFIG_DIR=/tmp/mustel-test-cfg cargo test --workspace -- --skip root_help_snapshot --skip query_run_help_snapshot --skip replay_database_pgpass` (901 passed, 0 failed, 11 filtered out).
- `[2026-12-24 00:07]` T10 concluída — crate `crates/mustel-mcp/` criado sobre `rmcp = "3"` (`default-features = false`, features `["macros", "server", "transport-io"]`, sem `chrono`/`RUSTSEC-2026-0543`) e `schemars = "1"`; `mustel mcp serve` (`stdio_pipes`) e `mustel mcp test [server]` ligados no binário `mustel` sob feature default-on `mcp`, com erros de parse de `mustel mcp ...` em `stderr`.
- `[2026-12-24 00:07]` T11 concluída — `ServerPool` em `crates/mustel-mcp/src/pool.rs` garantindo `<= 1` conexão ativa por servidor (`Mutex` por servidor case-insensitive), reuso no mesmo `(server, db)` com `idle_ttl` (60 s), fechamento + `await` da task antes de trocar de banco, preflight `read_only_check::verify` cacheado e `ROLLBACK` limpo (descartando a conexão se falhar). Validado com testes unitários e contra PostgreSQL 18.6 real (PID reutilizado e chamadas concorrentes serializadas com `active_conns <= 1`).
- `[2026-12-24 00:07]` T12 concluída — `JsonlExporter` em `crates/mustel-mcp/src/export.rs` com `private_fs` (`0700`/`0600`, `create_new` recusando symlink/sobrescrita), caps de linhas/bytes (D12) e retenção/prune (20 arquivos / 24 h); testes unitários e de permissão `0600` em Postgres 18.6 verdes.
- `[2026-12-24 00:07]` T13 concluída — `crates/mustel-mcp/src/executor.rs` e 5 tools (`list_servers`, `list_databases`, `get_schema`, `query`, `query_many`) em `crates/mustel-mcp/src/tools/` respeitando D4, D10, D12 e D13 (escopo fixo vs `fetchAllDatabases`, corte `limit + 1`, JSON tabular agrupado com `empty_count`/`errors`, `save_to_file: true` com JSONL + amostra de 20 linhas).
- `[2026-12-24 00:07]` T14 concluída — `crates/mustel-mcp/tests/stdio.rs`, `crates/mustel/tests/mcp_stdio.rs` e `crates/mustel-mcp/tests/postgres_integration.rs` (enriquecido com reuso de `pg_backend_pid()`, serialização concorrente `pg_sleep` + `pg_stat_activity` e `get_schema` nível 1 e nível 2; ajuste clippy `std::slice::from_ref(&key)` na linha 347 após a execução verde).
- `[2026-12-24 00:07]` T15 concluída — `docs/contrato-de-interface.md` atualizado (`IF-273`–`IF-278`), `cli_tree.rs` e snapshots `root_help_snapshot`/`root_without_a_tty` atualizados apenas com a linha `mcp`. `sbom.cdx.json` da raiz regenerado via `cargo cyclonedx -f json --spec-version 1.5 --override-filename sbom-root.cdx --target all` (contendo `version: 1.3.0`, `mustel-mcp` e `rmcp`) e sobras `crates/*/sbom*.cdx.json` removidas. `deny.toml` e `Cargo.lock` conferidos: todas as 17 crates novas têm licenças permitidas (`MIT`/`Apache-2.0`/`Unlicense`) e origem `crates.io-index` (`cargo-deny` não está instalado nesta máquina; `cargo about` passou sem avisos).
- `[2026-12-24 00:07]` T16 concluída — criados `docs/how-to/usar-mcp-com-agentes.md`, `docs/reference/mcp.md` e `docs/explanation/mcp.md`; atualizados `docs/README.md`, `docs/explanation/decisoes.md` (`D32`), `mustel.example.jsonc` e `AGENTS.md`. `documentation_links_resolve` verde e zero ocorrências de `MustelPlans/` em `docs/`.
- `[2026-12-24 00:07]` T17 parcial (toda automação verde; 2 checagens externas pendentes) —
  - PostgreSQL 18.6 real (Podman efêmero `docker.io/library/postgres:18.6-alpine` em `127.0.0.1:55432`, parado/removido após o teste): `cargo test -p mustel-core -p mustel-mcp --test postgres_integration -- --nocapture` → **16 passed, 0 failed** (2 suítes, 7.08s), cobrindo `read_only_check`, `json_value`, `schema` compacto, superuser recusado, `25006` em função de escrita, `COPY TO STDOUT` recusado, corte `limit + 1`, JSONL `0600`, reuso `pg_backend_pid()`, serialização concorrente `<= 1` conexão, `query_many` em 2 bancos e `get_schema` em 2 níveis. (Obs.: ajuste cosmético `std::slice::from_ref(&key)` na linha 347 de `crates/mustel-mcp/tests/postgres_integration.rs` aplicado em seguida e recompilado por `clippy`/`cargo test --workspace`.)
  - `cargo fmt --all -- --check` → OK (zero diff).
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings` → 0 avisos.
  - `cargo build --workspace` e `cargo build -p mustel --no-default-features` → OK.
  - `MUSTEL_CONFIG_DIR=/tmp/mustel-test-cfg cargo test --workspace -- --skip root_help_snapshot --skip query_run_help_snapshot --skip replay_database_pgpass` → **914 passed, 0 failed, 11 filtered out** (34 suítes, 16.17s).
  - `cargo audit --no-fetch` → 0 vulnerabilidades (apenas avisos pré-existentes de `HEAD`: 4 unmaintained — `pin-utils`, `zbus_names`, `zvariant`, `zvariant_derive` — e 4 yanked — `pin-project-lite 0.2.17`, `serde`/`serde_core`/`serde_derive 1.0.229`).
  - `cargo tree -i chrono` → ausente; `cargo tree -p mustel-core --edges normal` → limpo (sem `clap`/`inquire`/`indicatif`/`egui`/`mustel-mcp`/`rmcp`).
  - Higiene: zero `println!` em `crates/mustel-mcp/src`; zero `MustelPlans/` em `docs/`; todo `expect(`/`unwrap(` em `crates/mustel-mcp/src` está estritamente dentro de `#[cfg(test)]` (`pool.rs:319`, `export.rs:236`, `executor.rs:1079`).
  - Temporários limpos (`/tmp/mustel-test-cfg`, `/tmp/mustel-pg-it-state`, `/tmp/mustel-licenses-check.md`, `crates/*/sbom*.cdx.json`).
  - Status mantido como `em-andamento` (não `concluído`) conforme `mustel-apply` até o dono rodar: (1) QA Gate em `windows-latest` e (2) smoke manual conectando Claude Code / Codex em `mustel mcp serve`.

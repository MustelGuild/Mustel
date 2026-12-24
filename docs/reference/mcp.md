# Referência — Servidor MCP

O servidor MCP do Mustel roda em transporte **`stdio`** sobre o SDK oficial `rmcp` (features
`server` e `transport-io`). Toda linha emitida em `stdout` durante `serve` é JSON-RPC 2.0; erros de
inicialização e de parse do subcomando `mustel mcp` vão para `stderr`.

## Subcomandos

| Comando | O que faz | Exit code |
|---|---|---|
| `mustel mcp serve` | Inicia o servidor MCP somente leitura sobre `stdio` até o cliente encerrar a entrada | `0` no encerramento limpo; código do `CoreError` em erro de startup |
| `mustel mcp test [server]` | Conecta com a credencial `mustel.mcp` e valida os privilégios no `pg_catalog` para um servidor ou todos os habilitados | `0` se todos passarem; `40` se algum falhar ou nenhum tiver `mcpUsername` |

Quando o binário é compilado com `--no-default-features` (sem a feature `mcp`), o subcomando
continua listado na árvore e retorna erro explicando como recompilar.

## Configuração e cofre

- Campo opcional em `ServerConfigEntry` (`mustel.jsonc`): `"mcpUsername": "<role>"`. Omitido do
  JSON quando ausente.
- Serviço do cofre (`keyring`): **`mustel.mcp`**, chave = nome do servidor.
- Servidores sem `mcpUsername` ficam invisíveis em `list_servers` e são recusados pelas demais
  ferramentas.

## Escopo de bancos por servidor

| `fetchAllDatabases` | Comportamento |
|---|---|
| `false` | `list_databases` devolve **apenas** `databases` do cadastro filtradas por `excludePatterns`, sem conectar. `get_schema`, `query` e `query_many` recusam qualquer banco fora dessa lista. |
| `true` | `list_databases` consulta `pg_database` (`datistemplate = false AND datallowconn = true`) pelo slot único do servidor e aplica `excludePatterns`. |

## Ferramentas expostas

Todas as ferramentas anunciam `readOnlyHint: true`, `destructiveHint: false` e
`openWorldHint: false`.

### 1. `list_servers`

Sem parâmetros. Retorna apenas o nome e o modo/bancos permitidos — nunca host, porta, usuário ou
senha.

```json
{
  "servers": [
    { "name": "prod", "mode": "discover" },
    { "name": "analytics", "databases": ["dw"] }
  ]
}
```

### 2. `list_databases`

| Parâmetro | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `server` | `string` | sim | Nome de um servidor habilitado para MCP |

Resposta: `{ "server": "prod", "databases": ["tenant_a", "tenant_b"] }`.

### 3. `get_schema`

| Parâmetro | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `server` | `string` | sim | Nome do servidor |
| `database` | `string` | sim | Banco dentro do escopo do servidor |
| `schema` | `string` | não | Filtra schema exato (case-insensitive) |
| `filter` | `string` | não | Filtra substring no nome da tabela/view (case-insensitive) |
| `tables` | `string[]` | não | Lista específica (`"orders"` ou `"public.orders"`) para detalhes |

- Sem `tables` e com até `20` relações filtradas: retorna colunas inline no formato compacto.
- Sem `tables` e com mais de `20` relações: retorna `total_tables`, `schemas` (somente nomes) e
  `hint`.
- Com `tables`: retorna colunas (`*` = PK, `!` = `NOT NULL`) e FKs (`col->schema.table.col`):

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

### 4. `query`

| Parâmetro | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `server` | `string` | sim | Nome do servidor |
| `database` | `string` | sim | Banco dentro do escopo do servidor |
| `sql` | `string` | sim | Exatamente 1 statement de leitura (`SELECT`, `VALUES`, `SHOW`, `EXPLAIN` sem `ANALYZE`) |
| `limit` | `integer` | não | Padrão `200`, teto `1000` (ignorado quando `save_to_file: true`) |
| `save_to_file` | `boolean` | não | Padrão `false`. Se `true`, grava JSONL privado e retorna caminho + amostra |

Inline:

```json
{ "cols": ["id", "status"], "rows": [[1, "open"], [2, "stuck"]] }
```

Quando corta no limite de linhas ou bytes, inclui `"truncated": true` e `"hint"`.

Com `save_to_file: true`:

```json
{
  "file": "/.../mcp-exports/20261223_230000_1234_0.jsonl",
  "format": "jsonl",
  "cols": ["id", "status"],
  "total_rows": 14320,
  "sample": [[1, "open"], [2, "stuck"]]
}
```

### 5. `query_many`

| Parâmetro | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `targets` | `TargetSpec[]` | sim | Cada item: `{ "server": "...", "databases"?: [...], "all"?: bool }` |
| `sql` | `string` | sim | Exatamente 1 statement de leitura |
| `limit_per_db` | `integer` | não | Padrão `100`, teto `1000` |
| `save_to_file` | `boolean` | não | Padrão `false`. Se `true`, grava JSONL único com `_server` e `_db` |

Inline:

```json
{
  "cols": ["id", "status"],
  "results": [
    { "server": "prod", "db": "tenant_a", "rows": [[1, "stuck"]] },
    { "server": "prod", "db": "tenant_b", "cols": ["id", "state"], "rows": [[7, "err"]], "truncated": true }
  ],
  "empty_count": 48,
  "errors": [{ "server": "prod", "db": "tenant_z", "error": "3D000: database does not exist" }]
}
```

`cols` por item aparece apenas quando diverge do topo; `empty_count` e `errors` são omitidos quando
vazios.

## Limites padrão e timeouts

| Limite | Valor |
|---|---|
| `query` inline | `200` linhas (teto `1000`), `32 KB` |
| `query_many` inline | `100` linhas/banco (teto `1000`), `64 KB` |
| `query_many` escopo | `20` servidores, `200` bancos, `4` servidores em paralelo |
| Conexões ativas por servidor | **`1`** (fila exclusiva; idle TTL `60 s`) |
| Exportação JSONL (`save_to_file`) | `50.000` linhas, `50 MB`, retenção de `20` arquivos / `24 h` |
| Amostra inline de exportação | `20` linhas |
| Timeout por comando | `30 s` (+ `SET LOCAL statement_timeout`) |
| Prefixo `bytea` em JSON | `4096` bytes em hex (truncado com aviso acima disso) |

## Três camadas somente leitura

1. **Allowlist sintática (`sqlparser`, *fail-closed*):** exige 1 único statement de `SELECT` (sem
   `INTO`, sem locks `FOR UPDATE`/`SHARE`, sem CTE de escrita), `VALUES`, `SHOW` ou `EXPLAIN` (sem
   `ANALYZE`, inclusive em opções `EXPLAIN (ANALYZE)`). Recusa DML, DDL, `COPY` (mesmo `TO STDOUT`),
   `CALL`, `DO`, `SET`, `RESET`, `LOCK`, `VACUUM`, `PREPARE`/`EXECUTE` e erros de parse.
2. **Preflight no `pg_catalog`:** recusa `rolsuper`, `rolbypassrls`, `rolcreatedb`, `rolcreaterole`,
   `rolreplication`, membership em `pg_execute_server_program`/`pg_write_server_files`/
   `pg_signal_backend`, `CREATE` em schemas não-sistema e `INSERT`/`UPDATE`/`DELETE`/`TRUNCATE` em
   relações.
3. **Transação `READ ONLY`:** toda consulta roda em `BEGIN TRANSACTION READ ONLY; SET LOCAL
   statement_timeout = '...'`, encerrada com `ROLLBACK` (nunca `COMMIT`).

## Diretório de exportação JSONL

Ordem de resolução: `<state_dir>/Mustel/mcp-exports/` → `~/.mustel/mcp-exports/` → diretório
temporário exclusivo criado com modo `0700`. Arquivos são criados com `O_CREAT | O_EXCL` e modo
`0600` no Unix (recusam symlink e sobrescrita).

## Tipos JSON nativos

| Tipo PostgreSQL | Saída JSON |
|---|---|
| `NULL` / `void` | `null` |
| `bool` | `true` / `false` |
| `int2`, `int4`, `int8`, `oid` | número |
| `float4`, `float8` | número (`"NaN"`, `"Infinity"`, `"-Infinity"` como string) |
| `numeric` | string exata (preserva escala e precisão arbitrária) |
| `json`, `jsonb` | valor JSON nativo |
| `date`, `time`, `timestamp`, `timestamptz` | string ISO-8601 (`Z` em `timestamptz`) |
| `uuid`, `inet`, `cidr`, `interval`, `enum` | string legível |
| `bytea` | `\x...` hex (truncado acima de 4096 bytes) |
| Arrays (`T[]`) | array JSON recursivo preservando `null` |
| Outros | `"<tipo: N bytes>"` |

Veja o passo a passo em [Usar o servidor MCP com agentes](../how-to/usar-mcp-com-agentes.md) e as
justificativas em [Por que o MCP é assim](../explanation/mcp.md).

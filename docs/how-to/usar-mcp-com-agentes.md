# Usar o servidor MCP com agentes de IA

Você quer conectar um agente local (**Claude Code**, **Codex** ou **Claude Desktop**) aos seus
bancos PostgreSQL para investigar dados, inspecionar schemas e comparar vários bancos com rapidez —
sem risco de escrita acidental e sem expor senhas na configuração do agente.

## 1. Crie um usuário somente leitura no PostgreSQL

O servidor MCP recusa usuários privilegiados (superuser, `BYPASSRLS`, `CREATEDB`, `CREATEROLE`,
`REPLICATION`, papéis de escrita/execução do servidor, `CREATE` em schemas não-sistema ou escrita
em tabelas/views). Crie um role dedicado:

```sql
CREATE ROLE mustel_ro LOGIN PASSWORD '<senha-forte>';
GRANT pg_read_all_data TO mustel_ro;

-- No PostgreSQL < 15, o schema public concede CREATE a PUBLIC por padrão:
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
```

Repita o ajuste de `REVOKE CREATE` em qualquer outro schema ou banco onde o usuário ainda tenha
privilégio de escrita.

## 2. Cadastre o usuário MCP no servidor

Somente servidores com `mcpUsername` ficam visíveis ao agente; a senha fica isolada no serviço
`mustel.mcp` do cofre do sistema.

### Pelo terminal

Ao criar um servidor novo:

```bash
mustel settings db-servers add \
  --name prod \
  --host db.empresa.com \
  --port 5432 \
  --username admin \
  --mcp-username mustel_ro \
  --mcp-password-stdin \
  --fetch-all \
  --ssl-mode Require
```

Para adicionar ou trocar a senha MCP de um servidor já existente:

```bash
mustel settings db-servers set-password prod --mcp
```

### Pela interface gráfica

Na aba **Connections › Servers**, clique em **Edit** (ou **Add server**), preencha **MCP read-only
user** e **MCP password (keyring)** e clique em **Save**. O cartão do servidor passa a exibir o
botão **Test MCP** para validar o preflight no `pg_catalog`.

## 3. Valide o acesso somente leitura

Antes de plugar o agente, rode o teste:

```bash
mustel mcp test
# ou apenas um servidor:
mustel mcp test prod
```

Se algum privilégio extra sobrar, o comando falha com exit code `40`, lista o motivo exato e mostra
o SQL de correção.

## 4. Conecte seu agente

O servidor usa transporte **`stdio`** (`mustel mcp serve`). Nenhuma senha, host ou connection
string entra no arquivo do cliente.

### Claude Code

```bash
claude mcp add mustel -- mustel mcp serve
```

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.mustel]
command = "mustel"
args = ["mcp", "serve"]
```

### Claude Desktop (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "mustel": {
      "command": "mustel",
      "args": ["mcp", "serve"]
    }
  }
}
```

> Em ambientes Linux sem Secret Service (D-Bus), o cofre não responde; consulte
> [Credenciais](../explanation/credenciais.md).

## 5. Consulte resultados grandes sem estourar o contexto

Por padrão, `query` e `query_many` devolvem JSON tabular compacto inline e cortam no limite de
linhas/bytes com `"truncated": true`. Quando precisar analisar dezenas de milhares de linhas no
shell (`jq`, `python`, `duckdb`), peça `save_to_file: true`: o Mustel grava um arquivo **JSONL**
privado (`0600` no Unix) e devolve o caminho junto com uma amostra de 20 linhas.

A lista completa de ferramentas, parâmetros e limites está em
[Referência do servidor MCP](../reference/mcp.md).

# Por que o servidor MCP é assim

Um agente de código (como Claude Code ou Codex) tem dois gargalos diferentes dos de um usuário no
terminal: **número de turnos** e **tokens no contexto**. O desenho do servidor MCP do Mustel parte
disso — sem abrir mão da proteção aos bancos de produção.

## Por que Híbrido-A em vez de CSV em disco

O formato CSV do `query run` é um contrato para pessoas e planilhas (BOM, CRLF, `Server,Database`
em toda linha e semântica `.NET` que transforma arrays em `"System.String[]"` e `NULL` em `""`).
Para um agente, salvar sempre em CSV obrigaria vários turnos (disparar → acompanhar → paginar) e
desperdiçaria tokens repetindo cabeçalhos e nomes de servidor/banco.

O modelo **Híbrido-A** resolve os dois extremos:

- **No caso comum (inline):** uma única chamada devolve **JSON tabular agrupado** (`cols` uma vez,
  `rows` como listas, `empty_count` resumindo bancos vazios e `errors` separados). O fluxo para de
  ler assim que atinge `limit + 1` ou o teto de bytes, devolvendo `"truncated": true` em
  milissegundos se o agente esqueceu um `LIMIT`.
- **Em volume grande (`save_to_file: true`):** o agente pede explicitamente a gravação de um
  **JSONL** privado (`0700`/`0600`) com até 50.000 linhas / 50 MB e recebe o caminho + 20 linhas de
  amostra para processar diretamente com `jq`, `python` ou `duckdb` no shell — sem paginar linha a
  linha pelo modelo.

## Por que três camadas obrigatórias de somente leitura

Nenhuma camada sozinha fecha o ciclo:

1. A **allowlist sintática** (*fail-closed*) barra `COPY TO STDOUT`, `EXPLAIN ANALYZE`, `SET`,
   locks (`FOR UPDATE`), múltiplos statements e SQL inválido antes mesmo de abrir a conexão. Ela
   não enxerga, porém, o que uma função SQL faz por dentro.
2. O **preflight no `pg_catalog`** garante que o usuário configurado não é superuser nem tem
   privilégios de escrita/`CREATE` ou papéis administrativos perigosos — o que impede que até um
   `SELECT` chame funções perigosas como `pg_terminate_backend()` ou leia/grave arquivos no servidor.
3. O **`BEGIN TRANSACTION READ ONLY`** (com `SET LOCAL statement_timeout` e `ROLLBACK` no final)
   é a autoridade do próprio PostgreSQL: se um `SELECT` tentar chamar uma função que escreve ou
   avançar uma sequence, o servidor aborta com `25006`.

Exigir uma credencial dedicada (`mcpUsername` + serviço `mustel.mcp` no cofre) também cria um
*opt-in* natural: servidores comuns de escrita, backup e restore não ficam expostos ao agente.

## Por que no máximo 1 conexão ativa por servidor

Em agentes que disparam chamadas em paralelo ou consultam dezenas de tenants, abrir uma conexão por
consulta rapidamente satura o `max_connections` de produção. O `ServerPool` usa um `Mutex` por
servidor:

- **entre servidores diferentes**, `query_many` trabalha em paralelo (até 4);
- **dentro do mesmo servidor**, apenas **1 conexão** existe por vez — reutilizada enquanto ociosa
  no mesmo banco (evitando repetir TCP/TLS e preflight) e explicitamente fechada (com espera pelo
  encerramento da task de I/O) antes de abrir conexão em outro banco.

## Por que não usar o retry de `query run`

No `query run`, erros de Postgres podem ser tentados novamente até 3 vezes com espera exponencial
(7 s ao todo). Para um agente interativo que erra o nome de uma coluna (`42703`) ou esbarra em
`25006`, esperar 7 s em retentativas inúteis só atrasa a correção. No MCP, erros SQL falham
imediatamente.

## Por que Query Selectors ficaram de fora

Uma query de seleção pode devolver connection strings com usuários e senhas distintos por linha.
Misturar credenciais dinâmicas com a garantia de role somente leitura validado no `pg_catalog`
ampliaria demais a superfície de risco e a complexidade inicial. Os alvos do MCP são sempre os
servidores explicitamente habilitados com `mcpUsername` e o escopo configurado no `mustel.jsonc`.

Veja como configurar em [Usar o servidor MCP com agentes](../how-to/usar-mcp-com-agentes.md), os
contratos em [Referência do servidor MCP](../reference/mcp.md) e as medições de latência e consumo
de contexto em [Benchmark: MCP vs psql](benchmark-mcp.md).

# Benchmark: Mustel MCP vs `psql` com `pgpass`

Comparativo reproduzível entre o servidor MCP somente leitura do Mustel (`mustel mcp serve`,
transporte `stdio` persistente) e chamadas diretas ao `psql` 18.6 autenticando via `pgpass`.

**Resumo executivo:**

- **No mesmo banco (fluxo mais comum), o MCP vence com folga:** mediana de **`0,73 ms`** vs
  **`6,67 ms`** (`9,1×` mais rápido) em agregação, **`0,86 ms`** vs **`6,18 ms`** (`7,2×`) em 100
  linhas e **`5,33 ms`** vs **`20,88 ms`** (`3,9×`) na inspeção de schema.
- **Em tokens no contexto, o formato compacto economiza bastante:** **`5,6×` menos tokens** no
  `get_schema` (`414 B` vs `2.322 B`), **`50,6%` menos** que `json_agg` em 100 linhas (`5.302 B`
  vs `10.733 B`), **`23,7%` menos** que tabela ASCII (`6.950 B`) e apenas `13,5%` acima de CSV puro
  (`4.673 B`), preservando tipos nativos. Com `save_to_file: true` em 5.000 linhas, o contexto cai
  de ~78k–106k tokens para **`~369` tokens**.
- **Trade-off real na troca de banco no mesmo servidor (`C4`):** em 3 bancos sequenciais, o `psql`
  nativo foi mais rápido (**`20,18 ms`** vs **`56,10 ms`** do `query_many`) porque o `ServerPool`
  fecha a conexão anterior, relê o cofre D-Bus (`mustel.mcp`) e reexecuta o preflight no
  `pg_catalog` a cada troca. Ainda assim, o `query_many` é **`2,4×` mais rápido** que
  `podman exec psql` (`134,52 ms`) e resolve tudo em **1 único turno** do agente.

---

## Ambiente de teste

| Item | Especificação |
|---|---|
| Data da medição | `2026-12-24` |
| CPU | `AMD Ryzen 7 7800X3D` (8 cores / 16 threads, `x86_64`) |
| Memória | `61 GiB` RAM |
| Sistema operacional | `Bazzite` (base Fedora 45, `Linux 7.3.9-ogc1.1.fc45.x86_64`) |
| Toolchain Rust | `rustc 1.98.1`, `cargo 1.98.1` |
| Binário MCP | `target/release/mustel` (`mustel 1.3.0`, feature `mcp` ligada) |
| Banco / container | `Podman 6.2.1` · `docker.io/library/postgres:18.6-alpine` (`psql 18.6`) em `127.0.0.1:5432` |
| Massa de dados | 4 bases criadas por [`smoke/mcp-seed.sql`](../../smoke/mcp-seed.sql) |

### Bases de teste utilizadas

| Base | Estrutura e volume relevante | Papel no benchmark |
|---|---|---|
| `mcp_tenant_alpha` | 25 relações (3 schemas: `public`, `billing`, `catalog`); `orders` com 5.000 linhas (~178 `stuck`), `order_items` com 12.000 linhas | `C0`, `C1`, `C2`, `C3`, `C4`, `C5` |
| `mcp_tenant_beta` | 6 tabelas (`orders` com 2.000 linhas, ~60 `stuck`) | `C3` (troca `beta → alpha`) e `C4` |
| `mcp_tenant_gamma` | 5 tabelas (`orders` com 500 linhas, **0 `stuck`**) | `C4` (exercita `empty_count: 1`) |
| `mcp_analytics` | 3 tabelas (sem `orders`; `events_raw` com 10.000 linhas) | Disponível para testes manuais adicionais |

---

## Metodologia

- **Servidor MCP (`target/release/mustel mcp serve`):** executado sobre `stdio` (JSON-RPC 2.0 linha
  a linha), mantendo o processo e o `ServerPool` vivos entre chamadas nos cenários *warm* — o mesmo
  padrão usado por Claude Code, Codex e Antigravity. O *cold start* (`C0`) foi medido à parte
  incluindo `spawn`, `initialize`, `notifications/initialized`, leitura do cofre, preflight
  `pg_catalog` e execução da primeira query.
- **Baselines de `psql` com `pgpass`:** ambos usaram um role temporário somente leitura
  (`pg_read_all_data` + `default_transaction_read_only = on`) e `PGPASSFILE` com modo `0600` sobre
  TCP `127.0.0.1:5432` — **sem** ler `~/.pgpass` nem `~/.config/postgresql/pgpass.conf`. O role e
  os arquivos temporários foram removidos ao fim da execução.
  - **`psql` nativo (in-container):** cronometrado do host via `time.perf_counter()` sobre um shell
    persistente dentro do contêiner, eliminando o overhead de inicialização do `podman exec`.
    Representa o melhor caso de um `psql` instalado nativamente na mesma máquina.
  - **`podman exec psql` (host):** invocação real a partir do host Bazzite (onde não há `psql`
    instalado nativamente).
- **Execução e estatísticas:** 1 chamada de *warm-up* descartada antes dos cenários *warm*;
  `n = 20` repetições em `C1`/`C2`, `n = 10` em `C3`, `C4` e `C1` (`podman exec`), e `n = 5` em
  `C0`, `C4` (`podman exec`) e `C5`. Reportamos `min`, `mediana`, `média` e `p95` em milissegundos.
- **Estimativa de tokens:** `bytes / 4` (aproximação padrão para JSON e texto). No MCP, o payload
  de contexto corresponde a `content[0].text` (JSON compacto sem identação).

### Cenários avaliados

| ID | Descrição | SQL / chamada |
|---|---|---|
| `C0` | Cold start completo do servidor MCP | `spawn` → `initialize` → `query` (`C1`) |
| `C1` | Agregação retornando 1 linha (`mcp_tenant_alpha`) | `SELECT count(*), sum(total) FROM public.orders WHERE status = 'stuck'` |
| `C2` | Consulta tabular com 100 linhas (`mcp_tenant_alpha`) | `SELECT id, customer_id, status, total, ordered_at FROM public.orders ORDER BY id LIMIT 100` |
| `C3` | Inspeção de schema de 2 tabelas (`public.orders`, `billing.invoices`) | `get_schema` (mesmo banco *warm* e após troca `beta → alpha`) vs `psql \d` |
| `C4` | Consulta multi-banco em 3 tenants (`alpha`, `beta`, `gamma`) | `query_many` (1 turno) vs 3× `psql --csv` sequenciais |
| `C5` | Exportação de 5.000 linhas (`public.orders` em `mcp_tenant_alpha`) | `query(..., save_to_file: true)` vs `psql --csv > arquivo` + `head -n 21` |

### Como recriar as bases de teste

```bash
podman exec -i mustel-postgres18-manual psql -U postgres -v ON_ERROR_STOP=1 < smoke/mcp-seed.sql
```

---

## Latência

![Latência mediana — Mustel MCP vs psql + pgpass](assets/benchmark-mcp-latencia.svg)

| Cenário | Execução | n | Min (ms) | Mediana (ms) | Média (ms) | p95 (ms) |
|---|---|---:|---:|---:|---:|---:|
| **C0** — Cold start MCP | Handshake (`initialize`) | 5 | `2,38` | `2,74` | `2,72` | `2,93` |
| **C0** — Cold start MCP | Total (até concluir a 1ª query) | 5 | `23,64` | `24,30` | `24,59` | `25,93` |
| **C1** — Agregação (1 linha) | **Mustel MCP (warm)** | 20 | `0,61` | **`0,73`** | `0,73` | `0,89` |
| **C1** — Agregação (1 linha) | `psql` nativo (TCP + `pgpass`) | 20 | `6,09` | `6,67` | `6,69` | `7,26` |
| **C1** — Agregação (1 linha) | `podman exec psql` (host) | 10 | `43,03` | `44,43` | `46,53` | `56,79` |
| **C2** — 100 linhas (`orders`) | **Mustel MCP (warm)** | 20 | `0,75` | **`0,86`** | `0,99` | `1,10` |
| **C2** — 100 linhas (`orders`) | `psql --csv` nativo | 20 | `5,80` | `6,18` | `6,21` | `6,86` |
| **C2** — 100 linhas (`orders`) | `psql` ASCII nativo | 20 | `5,74` | `6,41` | `6,41` | `6,82` |
| **C2** — 100 linhas (`orders`) | `psql json_agg` nativo | 20 | `6,17` | `6,45` | `6,51` | `7,12` |
| **C3** — Schema (2 tabelas) | **Mustel MCP (mesmo banco, warm)** | 10 | `5,05` | **`5,33`** | `5,57` | `7,81` |
| **C3** — Schema (2 tabelas) | Mustel MCP (trocando `beta → alpha`) | 10 | `22,75` | `23,57` | `23,63` | `25,09` |
| **C3** — Schema (2 tabelas) | `psql \d` nativo | 10 | `20,20` | `20,88` | `20,81` | `21,72` |
| **C4** — 3 bancos (`alpha`, `beta`, `gamma`) | Mustel MCP `query_many` (1 turno) | 10 | `42,18` | `56,10` | `55,19` | `58,97` |
| **C4** — 3 bancos (`alpha`, `beta`, `gamma`) | `psql --csv` 3× seq. nativo | 10 | `19,19` | **`20,18`** | `20,09` | `20,99` |
| **C4** — 3 bancos (`alpha`, `beta`, `gamma`) | `podman exec psql` 3× seq. (host) | 5 | `132,23` | `134,52` | `136,80` | `147,88` |
| **C5** — Export 5.000 linhas | **Mustel MCP (`save_to_file: true`)** | 5 | `8,17` | **`8,55`** | `12,51` | `28,81` |
| **C5** — Export 5.000 linhas | `psql --csv > arquivo` nativo | 5 | `11,86` | `12,32` | `12,39` | `12,91` |

---

## Consumo de contexto (bytes e ~tokens)

![Consumo de contexto — Mustel MCP vs psql](assets/benchmark-mcp-payload.svg)

![Proteção de contexto em volume grande — C5](assets/benchmark-mcp-hibrido.svg)

| Cenário | Formato | Contexto (bytes) | ~Tokens | Em disco |
|---|---|---:|---:|---:|
| **C1** (1 linha) | **Mustel MCP (JSON tabular)** | **53 B** | **13** | — |
| **C1** (1 linha) | `psql` ASCII | 74 B | 18 | — |
| **C2** (100 linhas) | `psql --csv` | 4.673 B | 1.168 | — |
| **C2** (100 linhas) | **Mustel MCP (JSON tabular)** | **5.302 B** | **1.326** | — |
| **C2** (100 linhas) | `psql` ASCII | 6.950 B | 1.738 | — |
| **C2** (100 linhas) | `psql json_agg` (objetos) | 10.733 B | 2.683 | — |
| **C3** (schema 2 tabelas) | **Mustel MCP (`get_schema`)** | **414 B** | **104** | — |
| **C3** (schema 2 tabelas) | `psql \d` | 2.322 B | 580 | — |
| **C4** (3 bancos, 1 vazio) | `psql --csv` (3 saídas) | 242 B | 60 | — |
| **C4** (3 bancos, 1 vazio) | **Mustel MCP (`query_many`, `empty_count: 1`)** | **417 B** | **104** | — |
| **C5** (5.000 linhas) | `psql --csv > arquivo` + `head -n 21` | 1.150 B | 288 | 311 KB (CSV) |
| **C5** (5.000 linhas) | **Mustel MCP (`save_to_file: true`)** | **1.475 B** | **369** | 638 KB (JSONL) |
| **C5** (referência inline) | `psql --csv` despejado inteiro | 310.940 B | **77.735** | — |
| **C5** (referência inline) | `psql` ASCII despejado inteiro | 422.559 B | **105.640** | — |

> **Nota sobre o envelope JSON-RPC do `rmcp`:** os bytes acima refletem `content[0].text`, que é o
> conteúdo textual consumido pela maioria dos agentes. Como `CallToolResult::structured()` preenche
> simultaneamente `content[0].text` e `structuredContent`, o fio JSON-RPC transporta o payload duas
> vezes (no `C1`, `228 B` no fio contra `53 B` de texto; no `C2`, `11.330 B` no fio contra `5.302 B`
> de texto).

---

## Leitura dos resultados e oportunidades

- **Por que o MCP é tão rápido no mesmo banco:** o `ServerPool` mantém a conexão aberta, autenticada
  e com o preflight `pg_catalog` já validado (`idle_ttl` de 60 s). Cada consulta evita `fork/exec`,
  handshake TCP/SCRAM e revalidação de privilégios.
- **Por que o `psql` nativo venceu no `C4`:** no mesmo servidor, o Mustel fecha a conexão do banco
  anterior e aguarda o término da task de I/O antes de abrir a próxima (garantindo no máximo 1
  conexão ativa por servidor). Somado a isso, cada conexão nova hoje consulta o cofre D-Bus
  (`mustel.mcp`) e executa o preflight `pg_catalog` novamente (~18,7 ms/banco no MCP contra
  ~6,7 ms/banco no `psql` nativo).
- **Onde o `query_many` compensa mesmo trocando de base:** entrega todos os bancos em **1 único
  turno** do agente (em vez de 3 chamadas de shell), agrupa bancos sem resultado em `empty_count`,
  isola falhas por banco em `errors` e é **`2,4×` mais rápido** que `podman exec psql` no host.
- **Duas otimizações de baixo risco para o futuro:**
  1. Cachear em memória a senha MCP por servidor (invalidando em erro de autenticação) e o resultado
     do preflight por `(servidor, role)` com TTL curto aproximaria o `C4` do tempo do `psql` nativo
     sem abrir mais de 1 conexão.
  2. Avaliar no `rmcp` retornar apenas `content[0].text` (sem duplicar em `structuredContent`) caso
     os clientes alvo não exijam saída estruturada duplicada.

## Veja também

- [Por que o servidor MCP é assim](mcp.md)
- [Referência do servidor MCP](../reference/mcp.md)
- [Usar o servidor MCP com agentes](../how-to/usar-mcp-com-agentes.md)

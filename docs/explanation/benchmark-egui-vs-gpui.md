# Benchmark: `egui` vs GPUI

Comparativo reproduzível entre os dois backends gráficos do Mustel compilados de forma isolada em
modo `release`: o backend clássico **`egui`** (`--no-default-features --features gui,mcp`) e o
backend nativo alternativo **`gpui`** (`--no-default-features --features gui-gpui,mcp`, com
`gpui-component` e `tree-sitter-sql`).

**Resumo executivo:**

- **Onde o `egui` vence com folga:** build limpo release (**`59,65 s`** vs **`105,54 s`**,
  `1,8×` mais rápido), tamanho do binário em disco (**`49,40 MiB`** vs **`106,36 MiB`** no `mustel`
  padrão; **`36,73 MiB`** vs **`81,87 MiB`** após `strip`, **`2,2×` menor**) e consumo de RAM em
  software rendering (**`127,4 MiB`** vs **`186,5 MiB`** em idle; **`129,5 MiB`** vs **`212,5 MiB`**
  com 5.001 linhas em `Activity`).
- **Onde o GPUI vence:** *cold start* até a janela mapear (**`33,43 ms`** vs **`45,57 ms`**,
  **`1,4×` mais rápido**), relink incremental após editar `mustel-gui/src/lib.rs` (**`11,48 s`** vs
  **`13,64 s`**, mais estável entre amostras: `11,28–11,53 s` contra `10,29–16,71 s`) e rolagem
  da tabela virtualizada de 5.001 linhas (**`20,87 ms`** vs **`24,72 ms`**, **`1,2×` mais rápido**).
- **Vantagens arquiteturais além dos números:** o GPUI entrega estética nativa estilo Zed, editor
  SQL com destaque `tree-sitter-sql` e provedor LSP de autocomplete integrado, além de ponte de
  eventos reativa via `async_channel` sem polling contínuo de 60 Hz. Por outro lado, o backend
  `egui` permanece como padrão leve por exigir menos disco, tempo de build limpo e RAM em máquinas
  sem GPU dedicada.

---

## Ambiente de teste

| Item | Especificação |
|---|---|
| Data da medição | `2026-12-25` (`01:46:38Z`) |
| CPU | `AMD Ryzen 7 7800X3D 8-Core Processor` (8 cores / 16 threads, `x86_64`) |
| Memória | `61,9 GiB` RAM |
| Sistema operacional / kernel | `Bazzite` (base Fedora 45, `Linux 7.3.9-ogc1.1.fc45.x86_64`) |
| Toolchain Rust | `rustc 1.101.0 (4fe83d837 2026-12-22)`, `cargo 1.101.0 (6b5fa4792 2026-12-16)` |
| Container de execução | Debian (`mustel-smoke-runner:local`) · `Xvfb :99 1280×800×24` |
| Renderizadores em software | `egui`: OpenGL (`LIBGL_ALWAYS_SOFTWARE=1` / `llvmpipe`) · `GPUI`: Vulkan/`wgpu` (`lavapipe`) |
| Versão do produto | `mustel 1.3.0` |

> **Observação importante sobre software rendering:** sob `Xvfb`, o `GPUI` utiliza Vulkan por CPU
> (`lavapipe`), enquanto o `egui` utiliza OpenGL por CPU (`llvmpipe`). Parte do consumo extra de
> RAM no `GPUI` (`+59 MiB` em idle) e o pico de **`101,24 ms`** apenas na **primeira** troca de
> abas refletem compilação de shaders/pipeline e buffers do driver software `lavapipe` — valores
> que tendem a cair com GPU física (Vulkan/D3D11).

---

## Metodologia

- **Isolamento total de build:** o fonte foi copiado para `/tmp/bench-src` (sem `target/`,
  `smoke/out/` nem `.git`), e cada perfil usou seu próprio `CARGO_TARGET_DIR` vazio
  (`/tmp/target-egui` e `/tmp/target-gpui`), compilado com `--release --offline --locked`:
  - `egui`: `cargo build --release --offline --locked -p mustel --bin mustel --bin mustel-gui --no-default-features --features gui,mcp`
  - `GPUI`: `cargo build --release --offline --locked -p mustel --bin mustel --bin mustel-gui --no-default-features --features gui-gpui,mcp`
- **Relink incremental (`n = 3`):** um comentário é anexado ao final de
  `crates/mustel-gui/src/lib.rs` entre cada execução de
  `cargo build --release --offline --locked -p mustel --bin mustel --no-default-features --features <perfil>`.
- **Tamanho em disco:** medido via `stat -c %s` nos binários padrão (`target/release/mustel` e
  `mustel-gui`) e em cópias após `strip --strip-all`.
- **Cold start e memória em idle (`n = 5`):** `MUSTEL_CONFIG_DIR` e `MUSTEL_LOG_DIR` vazios a cada
  iteração; cronometrado do `exec mustel gui` até `xdotool search --name '^Mustel$'` devolver o ID
  da janela (resolução `date +%s%N`, polling de `10 ms`). Após `1,5 s` de assentamento em
  `1280×800`, lê-se `VmRSS` e `VmHWM` em `/proc/<pid>/status`.
- **Troca de abas (`n = 15`):** 5 ciclos completos `Connections → Settings → Query` via clique na
  barra superior (`Query`/`Connections`/`Settings`), medindo o tempo até o hash SHA-256 dos pixels
  do framebuffer Xvfb mudar (amostragem a cada `20 ms`, portanto `~20 ms` representa o piso de
  medição do script).
- **Tabela virtualizada de 5.000 linhas:** um arquivo `activity-YYYY-MM-DD.jsonl` com 5.000
  eventos sintéticos é gravado antes da abertura (totalizando **`5.001`** entradas com o evento
  `app.start`). Mede-se o `VmRSS` na aba `Query` com o log carregado, o tempo para abrir
  `Settings › Activity`, a latência de 5 rolagens (`5` cliques de roda cada) e o `VmRSS`/`VmHWM`
  final.

---

## Build e tamanho do binário

![Build e tamanho do binário — egui vs GPUI](assets/benchmark-egui-vs-gpui-build-binario.svg)

| Métrica | `egui` (`gui,mcp`) | `GPUI` (`gui-gpui,mcp`) | Razão |
|---|---:|---:|---:|
| Build limpo release (`mustel` + `mustel-gui`) | **`59,65 s`** | `105,54 s` | `egui` `1,8×` mais rápido |
| Relink incremental — mediana (`n = 3`) | `13,64 s` | **`11,48 s`** | `GPUI` `1,2×` mais rápido |
| Relink incremental — min / máx | `10,29 s` / `16,71 s` | `11,28 s` / `11,53 s` | `GPUI` mais estável |
| `mustel` (padrão) | **`49,40 MiB`** (`51.796.576 B`) | `106,36 MiB` (`111.529.880 B`) | `egui` `2,2×` menor |
| `mustel` (`strip --strip-all`) | **`36,73 MiB`** (`38.510.424 B`) | `81,87 MiB` (`85.842.808 B`) | `egui` `2,2×` menor |
| `mustel-gui` (padrão) | **`41,03 MiB`** (`43.025.576 B`) | `97,94 MiB` (`102.699.200 B`) | `egui` `2,4×` menor |
| `mustel-gui` (`strip --strip-all`) | **`30,76 MiB`** (`32.259.160 B`) | `75,83 MiB` (`79.517.896 B`) | `egui` `2,5×` menor |

---

## Inicialização e memória (RSS/HWM)

![Inicialização e memória (RSS/HWM) — egui vs GPUI](assets/benchmark-egui-vs-gpui-runtime.svg)

| Métrica | `egui` (`llvmpipe`) | `GPUI` (`lavapipe`) | Razão |
|---|---:|---:|---:|
| Cold start até janela mapeada — mediana (`n = 5`) | `45,57 ms` | **`33,43 ms`** | `GPUI` `1,4×` mais rápido |
| Cold start — min / média / p95 | `45,01` / `47,61` / `56,49 ms` | `32,91` / `33,33` / `33,79 ms` | — |
| Memória idle `VmRSS` — mediana (`n = 5`) | **`127,4 MiB`** (`130.476 KiB`) | `186,5 MiB` (`191.024 KiB`) | `egui` `1,5×` menor |
| Memória idle `VmRSS` — min / p95 | `126,9` / `137,9 MiB` | `185,8` / `209,3 MiB` | — |
| Aba `Query` com 5.001 eventos carregados (`VmRSS`) | **`127,9 MiB`** (`131.020 KiB`) | `206,8 MiB` (`211.784 KiB`) | `egui` `1,6×` menor |
| `Activity` 5.001 linhas aberta (`VmRSS` / `VmHWM`) | **`129,5 MiB`** (`132.572 KiB`) | `212,5 MiB` (`217.576 KiB`) | `egui` `1,6×` menor |

Em ambos os backends, abrir e rolar 5.001 linhas aumentou a RAM em apenas **`+2,1 MiB`** no
`egui` e **`+5,7 MiB`** no `GPUI` em relação à aba `Query` com o log já em memória — confirmando
que a virtualização (`ScrollArea::show_rows` / `uniform_list`) mantém o custo proporcional às linhas
visíveis.

---

## Troca de abas e tabela virtualizada (5.000 linhas)

![Troca de abas e tabela de 5.000 linhas — egui vs GPUI](assets/benchmark-egui-vs-gpui-navegacao.svg)

| Métrica | `egui` | `GPUI` | Observação |
|---|---:|---:|---|
| Troca de abas — mediana (`n = 15`) | **`19,97 ms`** | `21,13 ms` | Piso de amostragem do script: ~`20 ms` |
| Troca de abas — min / média / p95 | `19,66` / `20,22` / `20,95 ms` | `19,76` / `26,43` / `22,44 ms` | 1ª troca do `GPUI`: `101,24 ms` (warmup `wgpu`/`lavapipe`) |
| Abertura de `Activity` (5.001 linhas, `n = 1`) | `19,71 ms` | `20,93 ms` | Ambos respondem no primeiro ciclo de captura |
| Rolagem em `Activity` (5.001 linhas) — mediana (`n = 5`) | `24,72 ms` | **`20,87 ms`** | `GPUI` `1,2×` mais rápido |
| Rolagem em `Activity` — min / média / p95 | `22,71` / `24,39` / `25,15 ms` | `20,32` / `20,83` / `21,41 ms` | — |

---

## Leitura dos resultados e trade-offs

- **Distribuição e CI:** o perfil padrão `gui,mcp` (`egui`) continua sendo cerca de **`2,2×` menor**
  em disco (`36,73 MiB` stripped contra `81,87 MiB`) e **`1,8×` mais rápido** para compilar do
  zero. O peso adicional do `GPUI` vem principalmente de `wgpu`, `naga`, `gpui-component`, `ropey` e
  da gramática nativa `tree-sitter-sql`.
- **Uso diário na janela:** o `GPUI` abre a janela **`1,4×` mais rápido** (`33,43 ms` vs
  `45,57 ms`), faz relink incremental ligeiramente mais rápido e estável em desenvolvimento e
  sustenta a mesma fluidez na troca de abas e rolagem de 5.001 linhas (com vantagem marginal na
  rolagem sob `Xvfb`), mesmo penalizado por Vulkan em software (`lavapipe`).
- **Escolha prática:** ambos os backends compartilham a mesma camada pura (`state/`), o mesmo
  `mustel-core` e os mesmos contratos de interface. Para binário mínimo e ambientes sem aceleração
  gráfica, `gui,mcp` (`egui`) leva vantagem; para desktop moderno com editor `tree-sitter-sql`,
  completion LSP nativo e renderização reativa por eventos, `gui-gpui,mcp` (`GPUI`) já está
  disponível em runtime via `MUSTEL_GUI_BACKEND=gpui`.
- **Próximas medições recomendadas:** repetir a coleta de RAM, *warm-up* da primeira troca de abas
  e rolagem em GPU física (Wayland no Linux e D3D11 no Windows) para separar o custo do motor
  gráfico do overhead de `lavapipe`.

---

## Como reproduzir

```bash
# Build isolado egui
cargo build --release --offline --locked -p mustel --bin mustel --bin mustel-gui \
  --no-default-features --features gui,mcp

# Build isolado GPUI
cargo build --release --offline --locked -p mustel --bin mustel --bin mustel-gui \
  --no-default-features --features gui-gpui,mcp

# Smoke completo ponta a ponta em container para os dois backends
./smoke/container-smoke.sh
./smoke/container-smoke.sh --gpui
```

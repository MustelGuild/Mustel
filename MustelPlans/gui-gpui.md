# Plano — Migração da GUI de egui para GPUI (Zed)

> **Status:** em-andamento
> **Criado em:** 2026-12-24
> **Atualizado em:** 2026-12-25
> **Complexidade:** alta
> **Depende de (outros planos):** nenhum

---

## 1. Visão Geral

Migrar a interface gráfica do Mustel (`crates/mustel-gui/`, atualmente 32 arquivos `.rs` em `src/`
somando **23.572 linhas**, mais 3 arquivos em `tests/` com 511 linhas e **183 marcadores
`CONTRACT: IF-NNN`**) de `egui`/`eframe` (*immediate mode*, OpenGL `glow`) para o **`gpui 0.3.0`** +
**`gpui_platform 0.3.0`** — o framework nativo acelerado por GPU criado pelo Zed e publicado de
forma independente no crates.io sob licença `Apache-2.0` (release de 2026-12-09).

Os ganhos esperados são renderização de texto mais nítida (`cosmic-text` no Linux e DirectWrite no
Windows), backends gráficos nativos (**D3D11** no Windows e **Wayland/X11 + `wgpu`** no Linux),
redesenho puramente reativo (sem *polling* de 60 Hz), acessibilidade via `accesskit`, melhor suporte
a teclado/IME/atalhos e sensação de aplicativo nativo semelhante ao Zed — mantendo o `mustel-core`
100% agnóstico de UI, o CLI (`--no-default-features`) livre da GUI e paridade completa com os 183
contratos `IF-NNN` e com o `mustel.jsonc` existente.

---

## 2. Escopo

*(Nesta fase os dois backends — `egui` e `gpui` — convivem lado a lado atrás de features Cargo
aditivas para permitir um benchmark comparativo antes de qualquer decisão sobre remover o `egui`.)*

**Inclui:**
- **Spike Go/No-Go** validando `gpui 0.3.0`, `gpui_platform 0.3.0` e `gpui-component 1.1.0`
  (`gpui-pre` + `tree-sitter-sql`) com o Rust `1.98` pinado, `unsafe_code = "forbid"` no código do
  Mustel, licenças (`deny.toml` / `about.toml`), ausência de `chrono` e `libdbus-sys`, tempo de
  build, tamanho do binário, compatibilidade de `--all-features` e renderização software Vulkan
  (`lavapipe`) dentro do Xvfb em `smoke/`.
- Separação explícita da camada pura já existente em `crates/mustel-gui/src/` (**10 arquivos /
  4.522 linhas** sem nenhuma referência a `egui`/`eframe`, além da lógica pura embutida em módulos
  mistos como `sql_completion`, `request`, `events` e `toast`) para reuso sem duplicação.
- **Convivência aditiva dos dois backends** (`gui` = `egui`, `gui-gpui` = `gpui`, ambos compiláveis
  juntos em `--all-features` e isoladamente via `--no-default-features --features gui,mcp` vs
  `--no-default-features --features gui-gpui,mcp`), com seleção explícita em runtime quando ambos
  estão compilados (`MUSTEL_GUI_BACKEND=gpui` ou flag `--gpui` sem alterar o contrato de `mustel
  gui`).
- Migração completa de todas as telas e fluxos existentes com **estética nativa GPUI/Zed**:
  - shell principal, barra de abas (`Query`, `Connections`, `Activity`, `Settings`), atalhos
    globais, tema (`Light` / `Dark` / `System`), fontes (`FiraCode` embutida + fonte do sistema),
    ícone da janela, `app_id` Wayland (`mustel.desktop`) e binário sem console `mustel-gui.exe` no
    Windows;
  - **Query:** sidebar de servidores/bases/Query Selectors, `CodeEditor` (`gpui-component` +
    `tree-sitter-sql`) com autocomplete, painel **Generate SQL com IA**, selo/trava de modo somente
    leitura (`readOnlyQueries`), confirmação de query destrutiva, progresso ao vivo e tabela de
    resultados virtualizada;
  - **Connections:** abas `Servers` (cadastro, teste normal, campos MCP + botão `Test MCP`,
    `copy_from` sem copiar senha) e `Query Selectors`;
  - **Activity:** log filtrado e exportação de relatório;
  - **Settings:** as 6 categorias existentes, restauração de padrões, verificação/aplicação de
    atualizações in-app;
  - **Modal About**, **toasts** e ações de clipboard/abrir links/abrir diretório.
- Migração dos testes headless para `gpui::TestAppContext` / `VisualTestContext` (`test-support`),
  preservando os **183 marcadores `CONTRACT: IF-NNN`**.
- Adaptação do smoke headless em container (`smoke/runner.Dockerfile`, `smoke/run.sh`,
  `smoke/container-smoke.sh`) para rodar tanto o caminho `egui` quanto o `gpui` em Xvfb.
- Atualização de `sbom.cdx.json`, `THIRD-PARTY-NOTICES.md`, `docs/explanation/decisoes.md` e
  `AGENTS.md`, além de **benchmark comparativo `egui` vs `gpui`** (tempo de build limpo/incremental,
  tamanho do binário release isolado, memória residente, cold start da janela e renderização de
  tabela grande) registrado em `docs/explanation/`.

**Exclui explicitamente:**
- **Remoção do backend `egui`/`eframe` (cutover definitivo)** — adiada propositalmente para depois
  do benchmark comparativo entre as duas versões.
- Qualquer mudança de comportamento no CLI (`query`, `database`, `settings`), no servidor MCP
  (`mustel-mcp`) ou nas regras de negócio de `mustel-core`.
- Suporte a macOS (permanece fora dos alvos oficiais — `D7`: `win-x64` e `linux-x64`).
- Novas features de produto além da paridade atual da GUI (ex.: múltiplas abas de editor SQL,
  visualizador gráfico de `EXPLAIN`, exportação Excel/Parquet, edição inline de células).
- Alteração no schema de `mustel.jsonc` ou perda de preferências salvas (`gui.theme`,
  `gui.fontFamily`, `gui.fontSize`, `gui.readOnlyQueries`, `gui.selections`, `gui.savedQueries`).
- Reintrodução de `chrono` (`RUSTSEC-2026-0543`) ou `libdbus-sys` (`B1`).

> Se durante a execução surgir algo na lista "Exclui", **NÃO implementar**.
> Registrar na seção 8 (Questões em Aberto) e perguntar ao usuário.

---

## 3. Decisões

Decisões travadas pelo dono em **2026-12-24** (`T1`). O agente **não reabre** estas escolhas sem
justificativa explícita e aprovação do dono.

| # | Decisão | Escolha | Razão |
|---|---|---|---|
| D1 | Stack GPUI | `gpui 0.3.0` + `gpui_platform 0.3.0` oficiais do crates.io (`Apache-2.0`, 2026-12-09) | Mesmo motor do Zed, desacoplado e publicado no crates.io, com licença compatível com `deny.toml` (`Apache-2.0`) |
| D2 | Backends por plataforma | Windows: `gpui_platform_windows` (`d3d11`); Linux: `gpui_platform_linux` (`wayland`, `x11`, `gpui_renderer_wgpu`) | Alinhado aos alvos `win-x64` e `linux-x64` (`D7`); no Linux usa `oo7` (D-Bus em Rust puro, sem `libdbus-sys`) |
| D3 | Isolamento do núcleo | `mustel-core` permanece agnóstico de UI; `--no-default-features` continua gerando CLI puro | Regra inviolável do `AGENTS.md`; zero impacto no CLI e no MCP |
| D4 | Reuso da camada pura | Preservar e extrair os 10 módulos puros (4.522 linhas) + `Runtime` tokio + `ChannelSink` | Reduz risco, evita reescrever regras de seleção, cache de schema, updater, desktop e log de atividade |
| D5 | Ponte Tokio ↔ GPUI | Substituir `mpsc::Receiver` + `request_repaint()` a 60 Hz por `async_channel` + `cx.spawn` → `cx.notify()` | Elimina *polling* e separa claramente o executor interno `smol` do GPUI do worker `tokio` usado pelo `mustel-core` |
| D6 | Paridade de contrato | Preservar os **183 marcadores `CONTRACT: IF-NNN`** e o schema completo de `mustel.jsonc` | `contract_manifest` bloqueia perda acidental de cobertura durante o porte |
| D7 | Gate Go/No-Go obrigatório | Spike em T2 valida build, `unsafe_code = "forbid"`, licenças, tamanho/tempo, `--all-features` e Xvfb antes de migrar telas | Evita investir na reescrita de 19k linhas antes de provar viabilidade em `win-x64` e `linux-x64` (inclusive headless) |
| D8 | Kit de componentes | **`gpui-component 1.1`** (`gpui-pre` sobre `gpui 0.3.0`, `Apache-2.0`) | Entrega `Input`, `CodeEditor`, `Table`, `Select`, `Tabs`, `Dialog` e `Toast` prontos, reduzindo drasticamente o código de widget |
| D9 | Convivência para benchmark | **Manter `egui` (`gui`) e `gpui` (`gui-gpui`) convivendo de forma aditiva** | Compatível com `--all-features` do QA Gate; permite build isolado (`gui,mcp` vs `gui-gpui,mcp`) e seleção via `MUSTEL_GUI_BACKEND=gpui` para benchmark justo antes de decidir remover o `egui` |
| D10 | Direção visual | **Paridade funcional 100% com estética nativa GPUI/Zed** | Aproveita o design system nativo do `gpui-component` sem custo artificial de replicar pixels do `egui` |
| D11 | Editor SQL | **`CodeEditor` do `gpui-component` com `tree-sitter-sql`** | Entrega destaque de sintaxe SQL nativo integrado ao motor `state/completion_core` |
| D12 | Toolchain e plataforma (pós-Spike `T2`) | **Rust `1.101.0`**, licença **`CC0-1.0`** em `deny.toml`/`about.toml`, e crates **`gpui_platform_linux`** / **`gpui_platform_windows`** em vez do guarda-chuva `gpui_platform` | `gpui 0.3.0` exige `trim_prefix_suffix` (> 1.98); `gpui_platform` puxa `gpui_platform_web` que conflita em `unicode-properties` com `epaint 0.38`; `notify 9.0.1`/`tiny-keccak 2.0.2` usam `CC0-1.0` |

---

## 4. Arquitetura / Design

### Antes (`egui` immediate-mode) vs Depois (`GPUI` retained/hybrid)

```text
ANTES (egui / eframe)
+-----------------------------------+       mpsc::channel        +------------------------+
| Main thread (eframe / OpenGL glow)| <--- poll em App::update --| tokio Runtime (worker) |
| App::update() redesenha tudo 60Hz | <--- ctx.request_repaint() | mustel-core (I/O, PG)  |
+-----------------------------------+                            +------------------------+

DEPOIS (GPUI / Zed)
+-----------------------------------------+   async_channel    +------------------------+
| Main thread (gpui_platform)             | <---- .recv().await| tokio Runtime (worker) |
| Windows: D3D11 + DirectWrite            |   cx.spawn ->      | mustel-core (I/O, PG)  |
| Linux:   Wayland/X11 + wgpu/cosmic-text |   cx.notify()      | (inalterado!)          |
| Entity<AppState> + Views (Render)       |                    +------------------------+
+-----------------------------------------+
```

### Organização modular alvo em `crates/mustel-gui/`

```text
crates/mustel-gui/
├── src/
│   ├── state/          # Camada pura (sem egui nem gpui): compartilhada pelos dois backends
│   │   ├── mod.rs
│   │   ├── runtime.rs
│   │   ├── events.rs
│   │   ├── actions.rs
│   │   ├── activity_log.rs
│   │   ├── query.rs
│   │   ├── selection.rs
│   │   ├── schema_cache.rs
│   │   ├── reference.rs
│   │   ├── update.rs
│   │   ├── desktop.rs
│   │   ├── completion_core.rs  # Lógica pura extraída de sql_completion.rs
│   │   └── request.rs          # Tipos de job/resultado desacoplados de UI
│   ├── ui_egui/        # Backend egui ativo (feature `gui`; mantido para benchmark — D9)
│   └── ui_gpui/        # Novo backend GPUI aditivo (feature `gui-gpui`; dispatch por `MUSTEL_GUI_BACKEND=gpui`)
│       ├── mod.rs      # window, viewport, icon, app_id, run()
│       ├── bridge.rs   # async_channel + cx.spawn -> Entity<AppState>
│       ├── theme.rs    # Tokens Light/Dark/System + sincronização gpui-component
│       ├── fonts.rs    # FiraCode embutida + enumeração/aplicação de fontes
│       ├── icons.rs    # Ícones SVG/vector (assets ou gpui-kit-assets)
│       ├── shell.rs    # Barra de abas, atalhos, modais, toasts, About
│       ├── widgets/    # SearchCombo, Picker, TestButton, confirmações
│       ├── sql_editor.rs       # Editor SQL + autocomplete popup
│       ├── ai_panel.rs         # Painel Generate SQL com IA
│       └── screens/
│           ├── query.rs
│           ├── servers.rs
│           ├── selectors.rs
│           ├── activity.rs
│           └── settings.rs
└── tests/              # Testes puros + testes headless gpui::TestAppContext
```

### Inventário e estratégia por arquivo atual (`crates/mustel-gui/src/`)

| Categoria | Arquivos | Linhas | Estratégia |
|---|---|---:|---|
| **Puros (zero `egui`/`eframe`)** | `runtime.rs`, `schema_cache.rs`, `actions.rs`, `selection.rs`, `reference.rs`, `update.rs`, `query.rs`, `desktop.rs`, `activity_log.rs`, `screens/mod.rs` | `4.522` | Mover/reexportar para `state/` sem reescrever lógica |
| **Mistos (extrair núcleo puro)** | `events.rs`, `request.rs`, `sql_completion.rs`, `toast.rs`, `tabs.rs` | `2.104` | Extrair estado/regras puras para `state/`; reescrever só a camada visual em `ui_gpui/` |
| **Fundação de UI** | `lib.rs`, `app.rs`, `theme.rs`, `fonts.rs`, `icons.rs`, `smooth_scroll.rs` | `4.173` | Reescrever em `ui_gpui/` (`gpui::Application`, `Entity`, `Render`, `ScrollHandle`) |
| **Widgets reutilizáveis** | `search_combo.rs`, `picker.rs`, `test_button.rs`, `sql_editor.rs`, `ai_panel.rs`, `about.rs` | `3.423` | Reescrever em `ui_gpui/widgets/` aproveitando `gpui-component 1.1` (`D8`, `D11`) |
| **Telas** | `screens/query.rs` (3.784), `screens/settings.rs` (2.233), `screens/activity.rs` (1.056), `screens/servers.rs` (1.048), `screens/selectors.rs` (931) | `9.052` | Reescrever em `ui_gpui/screens/` preservando cada fluxo e contrato |

*(Total `src/`: 32 arquivos, 23.572 linhas. `crates/mustel-gui/tests/`: 3 arquivos, 511 linhas.)*

### Matriz de plataformas e renderização

| Alvo | Crate de plataforma | Renderer | Texto | Cofre (via `mustel-core`) |
|---|---|---|---|---|
| **Windows (`win-x64`)** | `gpui_platform_windows 0.3.0` | `d3d11` (`gpui_renderer_d3d11`) | DirectWrite | `keyring` 4 (Credential Manager) |
| **Linux (`linux-x64`)** | `gpui_platform_linux 0.3.0` | `wgpu` (`gpui_renderer_wgpu`) | `cosmic-text` + `swash` | `keyring` 4 (`zbus-secret-service`) |
| **Smoke Xvfb (container)** | `gpui_platform_linux 0.3.0` (`x11`) | `wgpu` sobre Vulkan software (`lavapipe`) | `cosmic-text` + `swash` | `gnome-keyring` (D-Bus efêmero) |

> Nota sobre dependências: o `gpui-component 1.1.0` declara **86 dependências normais** (incluindo
> `ropey =2.0.0-beta.1` e features opcionais `tree-sitter-sql` / `syntect`). No Linux, o
> `gpui_platform_linux` usa `oo7` (D-Bus em Rust puro) — **não** reintroduz `libdbus-sys`. O
> `Cargo.lock` atual tem `jiff`, `rmcp` e `schemars`; é preciso confirmar no Spike que nenhuma
> versão de `jiff`/`chrono` entra fora da política do `deny.toml`.

---

## 5. Tarefas

Cada tarefa tem **ID único (T1, T2, ...)** para referência cruzada. O agente marca `- [ ]` → `- [x]`
ao concluir e atualiza a seção 9 (Log).

### Fase 0 — Alinhamento, Spike Go/No-Go e extração do núcleo puro

- [x] **T1** — Fechar as questões abertas **Q1–Q4** (seção 8) com o dono e registrar as escolhas na
  seção 3.
  - Depende de: —
  - Paralelizável com: —
  - Concluído quando: Q1–Q4 decididas e registradas na seção 3.
  - Arquivos: `MustelPlans/gui-gpui.md`

- [x] **T2** — Executar **Spike Go/No-Go** isolado com `gpui 0.3.0` + `gpui_platform 0.3.0` +
  `gpui-component 1.1.0` (`gpui-pre` + `tree-sitter-sql`) abrindo janela mínima com texto
  `FiraCode`, botão, `CodeEditor` SQL e `Table`, validando:
  - compilação com Rust `1.98.1`, `unsafe_code = "forbid"` no código do Mustel e coexistência em
    `--all-features` junto com `egui` (`D9`);
  - `cargo audit` (0 vulnerabilidades, sem `chrono`/`RUSTSEC-2026-0543`) e licenças (`deny.toml` /
    `about.toml`);
  - ausência de `libdbus-sys` no grafo Linux e isolamento mútuo (`gui,mcp` sem `gpui`; `gui-gpui,mcp`
    sem `egui`);
  - renderização software (`mesa-vulkan-drivers` / `lavapipe`) dentro de Xvfb com captura PNG legível;
  - tempo de build (limpo e incremental) e tamanho do binário release isolado comparados ao `egui`.
  - Depende de: T1
  - Paralelizável com: —
  - Concluído quando: relatório do Spike registrado na seção 9 com decisão explícita **GO** ou
    **NO-GO** (e critérios acima medidos); nenhum resíduo temporário fora do escopo permanece se
    NO-GO.
  - Arquivos: `crates/mustel-gui/Cargo.toml` (feature `gui-gpui`), `crates/mustel/Cargo.toml`,
    `MustelPlans/gui-gpui.md`

- [x] **T3** — Organizar a camada pura (`crates/mustel-gui/src/state/`), extraindo tipos e regras
  sem dependência de `egui` de `events.rs`, `request.rs`, `sql_completion.rs`, `tabs.rs` e
  `toast.rs`, mantendo o backend `egui` 100% funcional.
  - Depende de: T2 (GO)
  - Paralelizável com: —
  - Concluído quando: `state/` não contém nenhum `use egui`/`eframe`/`egui_extras`; todos os testes
    puros e do `egui` seguem passando (`cargo test -p mustel-gui`).
  - Arquivos: `crates/mustel-gui/src/lib.rs`, `crates/mustel-gui/src/state/**`,
    `crates/mustel-gui/src/events.rs`, `crates/mustel-gui/src/request.rs`,
    `crates/mustel-gui/src/sql_completion.rs`, `crates/mustel-gui/src/tabs.rs`,
    `crates/mustel-gui/src/toast.rs`

### Fase 1 — Fundação GPUI (shell, ponte assíncrona, tema, fontes e widgets base)

- [x] **T4** — Criar esqueleto `ui_gpui/mod.rs` + `ui_gpui/bridge.rs` e dispatch aditivo (`D9`):
  abertura de janela nativa (título `"Mustel"`, tamanho mínimo, maximizada, ícone PNG decodificado,
  `app_id = "mustel"`), log `app.start`/`app.stop` + crash hook, `Runtime` tokio em background e
  ponte reativa `async_channel` + `cx.spawn` → `cx.notify()`, mais seleção de backend no binário
  `mustel-gui` (`windows_subsystem = "windows"`) e em `mustel gui` (`MUSTEL_GUI_BACKEND=gpui` quando
  `gui` e `gui-gpui` estão compilados; GPUI direto quando só `gui-gpui` está ativo), sem alterar
  snapshots/contratos existentes do CLI.
  - Depende de: T3
  - Paralelizável com: T5
  - Concluído quando: ambos os backends abrem e fecham gravando `app.start`/`app.stop`; evento emitido
    pelo worker tokio atualiza `Entity<AppState>` sem polling; `IF-213` e `IF-257` passam em
    `ui_gpui`; `contract_text` e `cli_tree` seguem intactos.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/mod.rs`,
    `crates/mustel-gui/src/ui_gpui/bridge.rs`,
    `crates/mustel/src/bin/mustel-gui.rs`,
    `crates/mustel/src/main.rs`

- [x] **T5** — Implementar `ui_gpui/theme.rs`, `ui_gpui/fonts.rs` e `ui_gpui/icons.rs`:
  tokens Light/Dark/System respeitando `gui.theme`, fonte `FiraCode-Regular.ttf` embutida,
  enumeração/aplicação da fonte do sistema (`gui.fontFamily`, `gui.fontSize`) e conjunto completo de
  ícones usado nas 4 abas e ações.
  - Depende de: T3
  - Paralelizável com: T4
  - Concluído quando: alternância Light/Dark/System reflete na UI e persiste em `mustel.jsonc`;
    `FiraCode` carrega sem depender de fonte instalada; todos os ícones referenciados resolvem.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/theme.rs`,
    `crates/mustel-gui/src/ui_gpui/fonts.rs`,
    `crates/mustel-gui/src/ui_gpui/icons.rs`

- [x] **T6** — Implementar `ui_gpui/shell.rs` e sistema de notificações: barra de abas (`Query`,
  `Connections`, `Activity`, `Settings`), atalhos globais, pilha de **toasts**, modal **About** e
  banners/diálogos de confirmação (incluindo atualização in-app).
  - Depende de: T4, T5
  - Paralelizável com: T7
  - Concluído quando: navegação entre as 4 abas funciona por clique e atalho; toasts expiram/fecham
    e empilham corretamente; modal About exibe versão, licença e links abríveis.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/shell.rs`,
    `crates/mustel-gui/src/ui_gpui/about.rs`

- [x] **T7** — Implementar widgets reutilizáveis em `ui_gpui/widgets/`: `SearchCombo` (busca +
  seleção múltipla + navegação por teclado), `Picker` (arquivos/diretórios), `TestButton` e diálogo
  de confirmação destrutiva / bloqueante read-only.
  - Depende de: T4, T5
  - Paralelizável com: T6
  - Concluído quando: testes headless cobrem filtro, teclado (↑/↓/Enter/Esc), foco, clique externo
    e limpeza do `SearchCombo`, além de ambos os modos do diálogo (confirmar vs bloqueante read-only).
  - Arquivos: `crates/mustel-gui/src/ui_gpui/widgets/**`

### Fase 2 — Telas secundárias (`Settings`, `Activity`, `Connections`)

- [x] **T8** — Migrar a aba **Settings** (todas as 6 categorias, incluindo `Query › Only run
  read-only queries`, tema, fonte/tamanho, `Restore defaults` e updater).
  - Depende de: T6, T7
  - Paralelizável com: T9, T10
  - Concluído quando: todas as 6 categorias renderizam com alinhamento consistente; cada ajuste
    persiste corretamente em `mustel.jsonc`; `Restore defaults` preserva `gui.readOnlyQueries`;
    contratos de Settings passam em `ui_gpui`.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/screens/settings.rs`

- [x] **T9** — Migrar a aba **Activity** (listagem virtualizada, filtros por área/status/texto,
  detalhe de entrada e exportação de relatório).
  - Depende de: T6, T7
  - Paralelizável com: T8, T10
  - Concluído quando: lista de eventos suporta milhares de linhas sem travar, filtros combinados
    atualizam imediatamente e exportação gera o mesmo relatório privado; contratos `IF-266`/`IF-267`
    passam em `ui_gpui`.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/screens/activity.rs`

- [x] **T10** — Migrar a aba **Connections** (`Servers` e `Query Selectors`), incluindo cadastro/
  edição/remoção, `copy_from` sem copiar senha, campos `mcpUsername`/senha MCP, encadeamento
  sequencial de jobs (`Saved -> SetPassword -> SetMcpPassword -> ReloadServers`), botão **Test** e
  botão **Test MCP** (`read_only_check::verify`).
  - Depende de: T6, T7
  - Paralelizável com: T8, T9
  - Concluído quando: CRUD completo de servidores e seletores funciona; senhas vão apenas para o
    keyring (`mustel` e `mustel.mcp`); `Test MCP` exibe resultado do preflight; contratos de
    Connections passam em `ui_gpui`.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/screens/servers.rs`,
    `crates/mustel-gui/src/ui_gpui/screens/selectors.rs`

### Fase 3 — Tela principal `Query`

- [x] **T11** — Implementar sidebar da aba **Query**: lista multi-seleção de servidores, descoberta
  de bases, checkboxes de bases, filtro de busca, seleção via **Query Selectors** e queries salvas.
  - Depende de: T6, T7, T10
  - Paralelizável com: T12
  - Concluído quando: marcar/desmarcar servidores e bases atualiza contadores e alvo da execução;
    seleção via Query Selector e queries salvas mantêm paridade com `state/selection.rs`.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/screens/query_sidebar.rs` (ou módulo sob `query/`)

- [x] **T12** — Implementar `ui_gpui/sql_editor.rs` usando o **`CodeEditor` do `gpui-component`
  com `tree-sitter-sql`** (`D11`), conectado a `state/completion_core.rs` e `state/schema_cache.rs`
  para popup de autocomplete.
  - Depende de: T5, T7
  - Paralelizável com: T11
  - Concluído quando: destaque de sintaxe SQL funciona; digitar SQL dispara sugestões de
    tabelas/colunas/funções no cursor; navegação por ↑/↓/Tab/Enter/Esc insere corretamente sem
    perder foco; Ctrl+C/V/Z/A funcionam e popup não vaza da janela.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/sql_editor.rs`

- [x] **T13** — Implementar painel **Generate SQL com IA** (`ui_gpui/ai_panel.rs`) reutilizando
  `mustel_core::ai` sem executar automaticamente o SQL gerado.
  - Depende de: T12
  - Paralelizável com: T14
  - Concluído quando: geração, cancelamento, erros e inserção explícita no editor funcionam;
    contrato `IF-247` passa em `ui_gpui`.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/ai_panel.rs`

- [x] **T14** — Integrar tela **Query** completa: toolbar (`Run query`, `Cancel`, selo `Read-only`),
  alerta de consulta destrutiva / bloqueante read-only, tabela virtualizada de progresso e
  resultados (colunas redimensionáveis, rolagem suave), abertura de CSV/pasta e preservação de
  estado ao alternar abas.
  - Depende de: T11, T12
  - Paralelizável com: T13
  - Concluído quando: executar query em 1 ou vários bancos atualiza progresso em tempo real, grava
    CSV idêntico, respeita `readOnlyQueries` (`25006`), cancelamento interrompe o job e alternar
    entre abas preserva o resultado.
  - Arquivos: `crates/mustel-gui/src/ui_gpui/screens/query.rs`

### Fase 4 — Testes headless, Smoke em container, Benchmark comparativo e Verificação final

- [x] **T15** — Portar todos os testes de UI e integração (`tests/plumbing.rs`,
  `tests/popup_probe.rs`, `tests/query_flow.rs` e testes em `src/`) para `gpui::TestAppContext` /
  `VisualTestContext`, garantindo que **todos os 183 marcadores `CONTRACT: IF-NNN`** continuem
  cobertos e passando nos dois backends (`egui` e `gpui`).
  - Depende de: T8, T9, T10, T13, T14
  - Paralelizável com: T16
  - Concluído quando: `cargo test -p mustel --test contract_manifest` e toda a suíte `mustel-gui`
    (com `gui` e com `gui-gpui`) passam sem nenhum marcador removido ou enfraquecido.
  - Arquivos: `crates/mustel-gui/tests/**`, `crates/mustel-gui/src/ui_gpui/**`

- [x] **T16** — Adaptar o smoke em container (`smoke/runner.Dockerfile`, `smoke/run.sh`,
  `smoke/container-smoke.sh`) para suportar execução tanto em **`egui`** (padrão atual) quanto em
  **`gpui`** (ex.: via `--gpui` ou `MUSTEL_GUI_BACKEND=gpui`), instalando `mesa-vulkan-drivers`
  (`lavapipe`) para o `wgpu` sob Xvfb e gerando capturas separadas para comparação visual.
  - Depende de: T14
  - Paralelizável com: T15
  - Concluído quando: `./smoke/container-smoke.sh` (egui) e `./smoke/container-smoke.sh --gpui`
    executam ponta a ponta com **0 falhas** e geram as 4 capturas nítidas de cada backend em
    `smoke/out/`.
  - Arquivos: `smoke/runner.Dockerfile`, `smoke/run.sh`, `smoke/container-smoke.sh`,
    `smoke/README.md`

- [x] **T17** — Sincronizar SBOM, licenças e documentação, e executar **benchmark comparativo
  `egui` vs `gpui`** (mantendo **ambos** os backends intactos conforme `D9`):
  - comparar builds release isolados (`--no-default-features --features gui,mcp` vs
    `--no-default-features --features gui-gpui,mcp`): tempo de build limpo/incremental, tamanho do
    binário em disco, memória residente (RSS), cold start até primeiro quadro útil, tempo de troca
    de abas e renderização/rolagem de tabela grande (ex.: 5.000 linhas);
  - registrar ambiente, metodologia, tabelas e gráficos em `docs/explanation/benchmark-egui-vs-gpui.md`
    (linkado em `docs/README.md`);
  - regenerar `sbom.cdx.json` e `THIRD-PARTY-NOTICES.md` e atualizar `docs/explanation/decisoes.md`
    e `AGENTS.md` refletindo a convivência `gui` (`egui`) + `gui-gpui` (`gpui`).
  - Depende de: T15, T16
  - Paralelizável com: —
  - Concluído quando: `sbom.cdx.json` sincronizado com `Cargo.lock`, benchmark documentado com
    números reais reproduzíveis, `documentation_links_resolve` verde e zero ocorrências de
    `MustelPlans/` em `docs/`.
  - Arquivos: `Cargo.lock`, `sbom.cdx.json`, `THIRD-PARTY-NOTICES.md`,
    `docs/explanation/benchmark-egui-vs-gpui.md`, `docs/explanation/assets/**`,
    `docs/README.md`, `docs/explanation/decisoes.md`, `AGENTS.md`

- [ ] **T18** — Executar todas as verificações da seção 6 (4 perfis de feature, fmt, clippy, gate
  completo, auditoria, licenças, isolamento de grafos, smokes em container para ambos os backends,
  QA Gate em `windows-latest` e smoke na janela real).
  - Depende de: T17
  - Paralelizável com: —
  - Concluído quando: todas as checagens da seção 6 passam e ficam registradas na seção 9.
  - Arquivos: nenhum (apenas ajustes pontuais se algo falhar).

---

## 6. Estratégia de Verificação

- **Formatação:** `cargo fmt --all -- --check` — zero diff.
- **Lint:** `cargo clippy --workspace --all-targets --all-features -- -D warnings` — zero avisos.
- **Builds nos 4 perfis de feature (`D9`):**
  - `cargo build -p mustel --no-default-features` (CLI puro, sem `egui`, `gpui` nem `mcp`)
  - `cargo build -p mustel --no-default-features --features gui,mcp` (somente `egui`)
  - `cargo build -p mustel --no-default-features --features gui-gpui,mcp` (somente `gpui`)
  - `cargo build --workspace --all-features` (ambos os backends convivendo)
  - `cargo build --release -p mustel --bin mustel-gui --no-default-features --features gui-gpui,mcp`
    (e equivalente `gui,mcp` para benchmark de binário)
- **Gate:** `cargo test --workspace --all-features` (no Windows sem skips; no Linux pulando apenas
  os 3 casos de plataforma Windows: `root_help_snapshot`, `query_run_help_snapshot`,
  `replay_database_pgpass`, com QA Gate obrigatório em `windows-latest`).
- **Cobertura de contrato:** `cargo test -p mustel --test contract_manifest` e
  `cargo test -p mustel-core --test contract_decisions` (`documentation_links_resolve`) verdes.
- **Segurança e licenças:** `cargo audit` (0 vulnerabilidades, 0 `yanked`), `cargo about` (0 avisos)
  e `sbom.cdx.json` regenerado (`cargo cyclonedx`).
- **Invariantes e isolamento de grafo:**
  - `cargo tree -p mustel-core --edges normal` — sem `gpui`, `egui`, `clap`, `inquire`, `indicatif`,
    `mustel-mcp` ou `libdbus-sys`;
  - `cargo tree -p mustel --no-default-features --features gui,mcp -i gpui` — ausente;
  - `cargo tree -p mustel --no-default-features --features gui-gpui,mcp -i egui` — ausente;
  - `cargo tree -i chrono` — ausente;
  - `cargo tree -i libdbus-sys` — ausente.
- **Grep de resíduos:**
  - `grep -rnE "\b(egui|eframe|egui_extras)\b" crates/mustel-gui/src/state/ crates/mustel-gui/src/ui_gpui/` → zero;
  - `grep -rnE "\b(gpui|gpui_platform|gpui_component)\b" crates/mustel-gui/src/state/ crates/mustel-gui/src/ui_egui/` → zero;
  - `grep -rn "MustelPlans/" docs/` → zero.
- **Smoke em container:** `./smoke/container-smoke.sh` (egui) e `./smoke/container-smoke.sh --gpui`
  (gpui) → `FAILED=0` e 4 capturas nítidas de cada backend em `smoke/out/`.
- **Smoke em janela real:**
  - Linux local (Wayland/X11): `MUSTEL_GUI_BACKEND=gpui cargo run -p mustel --bin mustel --all-features -- gui`
    (validar ícone Wayland, nitidez de fonte, `CodeEditor`, Ctrl+C/V, autocomplete, abas e `Test MCP`);
  - Windows (`mustel-gui-smoke-test`): validar `mustel-gui.exe` sem console nos dois backends, D3D11,
    foco/IME, autocomplete, modal destrutivo/read-only e atalhos.

> O agente só marca o plano como `concluído` após **todas** as verificações passarem. Se algo
> falhar, registrar na seção 9 e tentar correção antes de devolver ao usuário.

---

## 7. Riscos e Mitigação

| Risco | Prob | Impacto | Mitigação |
|---|---|---|---|
| `gpui_renderer_wgpu` falhar no Xvfb headless (OpenGL `llvmpipe` não basta para Vulkan/`wgpu`) | alta | alto | Validar logo no Spike (T2) com `mesa-vulkan-drivers` (`lavapipe` + `VK_ICD_FILENAMES`) antes de migrar telas; atualizar `smoke/runner.Dockerfile` em T16 |
| `gpui 0.3.0` / `gpui-component 1.1.0` serem recém-lançados/pré-1.0 (churn de API e `ropey =2.0.0-beta.1` + 86 deps) | média | alto | Pinagem no `Cargo.lock`, Spike Go/No-Go (T2) avaliando build/binário/licenças/audit e encapsulamento dos widgets em `ui_gpui/widgets/` |
| Conflito entre `smol` (executor do GPUI) e `tokio` (`mustel-core` / `tokio-postgres`) | média | alto | Manter `Runtime` tokio isolado em worker threads próprias e cruzar fronteira apenas por `async_channel` (zero `tokio::spawn` dentro da thread do GPUI) |
| Macro ou API do GPUI colidir com `unsafe_code = "forbid"` do workspace | baixa | alto | Verificar explicitamente no Spike (T2); nunca remover `unsafe_code = "forbid"` sem aprovação do dono |
| Perda de cobertura de algum dos 183 contratos `IF-NNN` ao reescrever testes | média | alto | Manter os marcadores `CONTRACT: IF-NNN` em todos os testes portados; `contract_manifest` reprova qualquer lacuna |
| Regressão de foco, teclado, IME, clipboard ou popups (`autocomplete`/`SearchCombo`) entre Wayland, X11 e Windows | alta | médio | Testar interações com `VisualTestContext`, smoke Xvfb e `mustel-gui-smoke-test` no Windows real |
| Windows sem GPU dedicada (VM/RDP/driver antigo) falhar ao abrir `d3d11` | média | médio | Validar fallback WARP no `gpui_platform_windows` durante o QA/smoke no Windows |
| Aumento expressivo no tempo de build e tamanho do binário `mustel` (especialmente se `tree-sitter-sql` entrar) | alta | médio | Medir no Spike (T2) com e sem `tree-sitter-sql`; decidir Q4 com números reais |
| Duplicação de esforço/bugs enquanto `ui_egui` e `ui_gpui` coexistirem | média | baixo | Extrair `state/` em T3 para compartilhamento único e manter `ui_egui` congelado (sem features novas) enquanto serve de baseline para o benchmark (`D9`) |

---

## 8. Questões em Aberto

Nenhuma questão bloqueante em aberto — todas fechadas pelo dono em **2026-12-24**:

- [x] **Q1 — Kit de componentes:** **`gpui-component 1.1`** (`gpui-pre` sobre `gpui 0.3.0`) → `D8`.
- [x] **Q2 — Estratégia de convivência:** **manter `egui` (`gui`) e `gpui` (`gui-gpui`) convivendo
  de forma aditiva** para benchmark comparativo (sem remover o `egui` nesta fase) → `D9`.
- [x] **Q3 — Direção visual:** **paridade funcional 100% com estética nativa GPUI/Zed** → `D10`.
- [x] **Q4 — Editor SQL:** **`CodeEditor` do `gpui-component` com `tree-sitter-sql`** → `D11`.

---

## 9. Log de Execução

Append-only. O agente registra cada avanço relevante (início, conclusão, bloqueio, paralelização,
falhas). Mantém o "Atualizado em" sincronizado.

- `[2026-12-24 15:35]` Plano criado como `rascunho` após auditoria de `crates/mustel-gui`
  (32 arquivos `.rs` em `src/` / 23.572 linhas, sendo 10 puros com 4.522 linhas e 22 acoplados a
  `egui`/`eframe` com 19.050 linhas; 3 arquivos em `tests/` / 511 linhas; 183 marcadores
  `CONTRACT: IF-NNN`) e inspeção dos metadados no crates.io (`gpui 0.3.0`, `gpui_platform 0.3.0`,
  `gpui_platform_linux 0.3.0`, `gpui_platform_windows 0.3.0`, `gpui_renderer_wgpu 0.3.0`,
  `gpui-component 1.1.0`). Aguardando decisões Q1–Q4 antes do Spike (T2).
- `[2026-12-24 15:54]` T1 concluída — Q1–Q4 fechadas pelo dono (`D8`: `gpui-component 1.1`;
  `D9`: convivência aditiva `egui` + `gpui` para benchmark; `D10`: estética nativa GPUI/Zed;
  `D11`: `CodeEditor` com `tree-sitter-sql`). Plano ajustado (`T17` convertido de cutover para
  benchmark comparativo, remoção do `egui` movida para fora do escopo desta fase) e pronto para
  iniciar o Spike (`T2`).
- `[2026-12-24 16:16]` Execução iniciada pelo mustel-apply (`/goal`). Iniciando T2 (Spike Go/No-Go).
- `[2026-12-24 16:36]` T2 concluída — **GO** aprovado pelo dono (`D12`):
  - **Resolução e isolamento:** `gpui_platform 0.3.0` conflita com `epaint 0.38` em `unicode-properties` (`=0.1.3` via `gpui_platform_web` vs `^0.1.5`); resolvido usando `gpui_platform_linux 0.3.0` + `gpui_platform_windows 0.3.0` diretamente (`cargo fetch` OK, +325 crates). `mustel-core` limpo; `chrono` ausente; `libdbus-sys` ausente; `gui,mcp` sem `gpui` e `gui-gpui,mcp` sem `egui`.
  - **Toolchain e licenças:** Rust atualizado para **`1.101.0`** (`rust-toolchain.toml`, `Cargo.toml`, `qa-gate.yml`, `publish.yml`, `smoke/runner.Dockerfile`, `AGENTS.md`); `CC0-1.0` adicionado em `deny.toml`/`about.toml`. `cargo audit --no-fetch`: **0 vulnerabilidades, 0 yanked** (6 avisos `unmaintained`: `paste`, `ttf-parser` novos + 4 pré-existentes). `cargo about --all-features`: **0 avisos** (937 crates).
  - **Build e `unsafe_code = "forbid"`:** `cargo check -p mustel --no-default-features`, `--features gui,mcp` e `--features gui-gpui,mcp` verdes (0 avisos em `ui_gpui/mod.rs` com `unsafe_code = "forbid"`). Na clippy `--all-features` sob Rust `1.101.0`, apareceram apenas 2 lints novos em arquivos existentes fora do GPUI (`crates/mustel-testkit/src/bin/oracle-compare.rs:74` `redundant_clone` e `crates/mustel-core/src/usecases/custom_databases.rs:219` `items_after_test_module`).
  - **Tamanho/tempo release (Debian `mustel-smoke-runner:local`, Rust `1.101.0`):** `gui,mcp` (`egui`): `51.315.008 B` (`49 MiB`), build limpo `51 s`; `gui-gpui,mcp` (`gpui` + `gpui-component` + `tree-sitter-sql`): `101.454.192 B` (`97 MiB`), build limpo `110 s`, relink incremental `0,33 s`.
  - **Xvfb + Vulkan software (`lavapipe`):** `mustel gui` abriu janela `0x200001 "Mustel": ("mustel" "mustel") 960x640`, zero erros em stderr, OCR e PNG confirmaram `Fira Code`, `Button`, `Editor` com highlight `tree-sitter-sql` e `DataTable` listrado.
  - **Notas de API para T3–T14:** em `gpui 0.3.0`, `cx.open_window(...)` retorna `Task<Result<WindowHandle<Root>>>` (precisa `.detach()` / `cx.spawn`); `gpui_component::input::Editor` deve receber `.h(...)` / `.h_full()` direto no componente (não só no `div` pai) para não cortar em ~2,5 linhas; no Linux, o host Bazzite não tem `fontconfig-devel`/`g++`/`libxkbcommon-x11-devel`, então builds/testes Linux de `gui-gpui` rodam via `mustel-smoke-runner:local` (ou `fedora44` com `libxkbcommon-x11-devel`).
- `[2026-12-24 16:52]` T3 concluída — camada pura extraída e lints do Rust `1.101.0` corrigidos:
  - **Clippy `1.101.0` e runner:** removidos `redundant_clone` em `crates/mustel-testkit/src/bin/oracle-compare.rs:74`, `items_after_test_module` em `crates/mustel-core/src/usecases/custom_databases.rs`, `needless_return` em `crates/mustel-gui/src/lib.rs:151` e `unused_imports` (`ToastId`) em `crates/mustel-gui/src/toast.rs:24`. `smoke/runner.Dockerfile` atualizado com `--component rustfmt --component clippy` e imagem `mustel-smoke-runner:local` reconstruída.
  - **Camada pura `crates/mustel-gui/src/state/`:** criados `mod.rs` (reexportando os 11 módulos puros raiz), `fonts_choice.rs`, `toast_state.rs`, `completion_core.rs` e `navigation.rs`; desacoplados `events.rs`, `request.rs`, `actions.rs`, `activity_log.rs`, `update.rs`, `lib.rs`, `fonts.rs`, `toast.rs`, `sql_completion.rs`, `screens/mod.rs`, `ui_gpui/mod.rs`, `tests/plumbing.rs` e `tests/popup_probe.rs`. Os 12 caminhos de testes movidos foram atualizados em `docs/contrato-de-interface.md`.
  - **Verificação:** `cargo fmt --all -- --check` OK; `cargo clippy` (`--workspace --all-targets --all-features`, `-p mustel-gui --features gpui` e `--features egui`) com `-D warnings` = 0 avisos; `mustel-gui` tests: `gpui` (`103 + 2 + 1`), `egui` (`311 + 3 + 4 + 1`) e `--all-features` (`311 + 3 + 4 + 1`) = 0 falhas (com `mustel.jsonc` pré-criado no `MUSTEL_CONFIG_DIR` temporário para evitar a corrida pré-existente em `query::tests` paralelos); `contract_manifest` = `2/2` ok; greps limpos (0 `egui`/`eframe`/`egui_extras` em `state/`, `ui_gpui/`, `events.rs`, `request.rs`; 0 `gpui`/`gpui_platform`/`gpui_component` em `state/`; `184` marcadores `CONTRACT: IF-`).
- `[2026-12-24 17:25]` T4–T7 concluídas — Fundação GPUI pronta:
  - **Helpers e deps já travadas:** adicionados `gpui-kit-assets` e `image` (PNG) como opcionais na feature `gpui` (com `cargo fetch --locked` para completar cache offline); extraídos `state/about_docs.rs` e `state/picker_fs.rs`; atualizado doc comment de `crates/mustel/src/bin/mustel-gui.rs`.
  - **Fundação (`T4`–`T7`):** criados `ui_gpui/icons.rs` (27 `AppIcon` + `MustelAssets`), `ui_gpui/theme.rs` (Light/Dark/System + contraste WCAG AA), `ui_gpui/fonts.rs` (`Fira Code` embutida + sistema + escala), `ui_gpui/bridge.rs` (`AsyncChannelSink` reativo, `AppModel` com paridade completa de `Request`/`JobResult` e encadeamento `Saved -> SetPassword -> SetMcpPassword -> ReloadServers`), `ui_gpui/mod.rs` (maximizada, ícone RGBA, `app_id = "mustel"`, `app.start`/`app.stop`), `ui_gpui/about.rs` (`AboutView` virtualizado com `uniform_list`), `ui_gpui/shell.rs` (barra `Tab::prefix` com ícone + rótulo, atalhos `Ctrl+1/2/3/B/I/Q`/`Esc`, ticker de toasts sob demanda) e `ui_gpui/widgets/{search_combo,picker,test_button,confirm_dialog}.rs`.
- `[2026-12-24 17:25]` T8–T10 concluídas — Telas secundárias GPUI prontas:
  - **Telas (`ui_gpui/screens/`):** `activity.rs` (lista virtualizada `uniform_list` com filtros combinados de status/área/texto, detalhe e modal de relatório sanitizado com arquivos privados únicos), `settings.rs` (6 categorias, `Appearance`, `Database list`, `Query` read-only, `AI profiles`, `Activity`, `About`, `Restore defaults` preservando `read_only`, atalho `mustel.jsonc`) e `servers.rs`/`selectors.rs` (CRUD de servidores com `copy_from` omitindo nome/senhas, `Test`/`Test MCP`, CRUD de Query Selectors com `Editor` SQL `.h(px(220.))`).
  - **Verificação:** `cargo fmt --all -- --check` OK; greps de isolamento limpos; `cargo check` nos 3 perfis (`--no-default-features`, `gui,mcp`, `gui-gpui,mcp`) OK; `cargo clippy` (`--workspace --all-targets --all-features`, `gpui`, `egui`) com `-D warnings` = 0 avisos; `cargo test`: `gpui` (`137 + 2 + 1 = 140`), `egui` (`311 + 3 + 4 + 1 = 319`), `--all-features` (`345 + 3 + 4 + 1 = 353`), `contract_manifest` (`2/2`), `contract_text` (`9/9`), `cli_tree` Linux (`11/11`, 2 Windows-only skipped).
  - **Smoke Xvfb multi-aba (`mustel-smoke-runner:local` + `lavapipe`):** janela `0x200001 "Mustel": ("mustel" "mustel") 900x620`, `Ctrl+2`/`Ctrl+3` trocaram para Connections/Settings, `Ctrl+Q` encerrou com `EXIT_OK=0`, stderr vazio e log gravou `app.start` + `app.stop`. Capturas `gpui-shell-fixed.png`, `gpui-connections.png` e `gpui-settings.png` inspecionadas (ícones + rótulos nítidos; ajuste menor pendente: alinhar à esquerda os rótulos do rail de `Settings` e do `SearchCombo` de fontes).
- `[2026-12-24 17:40]` T11–T15 concluídas — Tela principal `Query` no GPUI, alinhamento à esquerda e testes de integração:
  - **Camada pura e deps:** adicionadas `lsp-types 0.97` e `anyhow 1` (já presentes no `Cargo.lock`, `--locked` OK) como opcionais sob `gpui`; `Turn` e `AiChat` extraídos para `crates/mustel-gui/src/state/ai_chat.rs` (reexportados em `ai_panel.rs`).
  - **Polimento visual:** gatilho de `SearchComboView` (mais `enabled`/`set_enabled`/`set_empty_hint`) e itens do rail de `SettingsView` trocados por `div()` interativos alinhados à esquerda.
  - **Tela `Query` (`T11`–`T14`):** criados `ui_gpui/sql_editor.rs` (`SqlCompletionProvider` sobre `completion_core` + `Editor`/`EditorState` `tree-sitter-sql`, `Ctrl+Space` → `ShowCompletions`), `ui_gpui/screens/query_sidebar.rs` (escopo multi-seleção, `Query Selector`, alerta, busca, `Select all`/`Clear`/`Reset`, `Only marked`, `uniform_list`, paginação e nome da base clicável), `ui_gpui/ai_panel.rs` (`AiChat`, persistência `ai_session`, `Sparkles` único, `Textarea`, `Send`/`Cancel`, `Insert in editor`/`Replace editor text`, `IF-247`) e `ui_gpui/screens/query.rs` (`QueryModel`, `SavedQueriesState`, `ResultsData`, `ResultsTableDelegate`/`DataTable`, rótulo `SQL` acima do editor, modais de query salva, picker/open de saída, `Run query`/`Cancel`/selo `Read-only`, `IF-271`, progresso e arquivos), plugado em `ShellView`.
  - **Testes (`T15`):** adicionados `gpui_async_channel_sink_delivers_real_core_job_events` em `tests/plumbing.rs`, 5 testes GPUI em `tests/popup_probe.rs` (preservando os 4 testes `egui` intactos) e `tests/gpui_flow.rs` (3 fluxos ponta a ponta sem janela cobrindo `IF-271`, `IF-247`, `IF-215`, `IF-266`, `IF-267`).
  - **Verificação:** `cargo fmt --all -- --check` OK; greps de isolamento limpos; `cargo check --offline --locked` nos 3 perfis OK; `cargo clippy --offline --locked -- -D warnings` (workspace `--all-features`, `gpui` e `egui`) = 0 avisos; `cargo test`: `gpui` (`148+3+3+5+1`), `egui` (`311+0+3+4+1`), `--all-features` (`356+3+4+9+1`), `contract_manifest` (`2/2`), `contract_text` (`9/9`), `cli_tree` Linux (`11/11`, 2 Windows-only skipped).
  - **Smoke visual Xvfb (`mustel-smoke-runner:local` + `lavapipe`):** `WINDOW_ID=2097153`, `EXIT_OK=0`, stderr vazio. Capturas `gpui-query.png`, `gpui-query-ai.png` e `gpui-settings-polished.png` inspecionadas: destaque `tree-sitter-sql` nítido, sidebar/combos alinhados à esquerda, selo `Read-only`, painel de IA aberto por `Ctrl+I` e rail/combos de `Settings` alinhados à esquerda.
  - **Nota para `T16`/`T17`:** em `mustel-core/src/completion.rs`, `qualified()` resolve aliases (`SELECT c. FROM customers c`), não nome de tabela puro (`customers.`); verificar futuramente como `gpui-base` calcula `start_offset` ao aceitar `email` após `c.`.
- `[2026-12-24 18:05]` T16 concluída — Smoke em container end-to-end para **`egui`** e **`gpui`**:
  - **Bug real corrigido em `QueryView` (`crates/mustel-gui/src/ui_gpui/screens/query.rs`):** adicionado `cx.observe(&sidebar, |_this, _sidebar, cx| { cx.notify(); })` para que marcar/desmarcar bases na sidebar habilite/desabilite imediatamente o botão `Run query` e atualize o contador da sidebar recolhida.
  - **Scripts de smoke (`smoke/run.sh`, `smoke/container-smoke.sh`, `smoke/docker-compose.yml`, `smoke/README.md`):** suporte a `--gpui` (`MUSTEL_GUI_BACKEND=gpui`, build isolado `--no-default-features --features gui-gpui,mcp`, `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`, saída separada em `smoke/out/gui-gpui/` e `summary-gpui.txt`, shutdown com `ctrl+q`); alvos OCR endurecidos (`mustel.001` limitado a `x <= 340` com checagem estrita `1 marked`, `^SQL$` limitado a `600x400`, fallback `'Read-only' -95 0` para botão primário branco-sobre-preto `Run query`, `Connections` aceitando `Add server|Pick a server in the list`, aba superior `query$` limitada a `y <= 60`).
  - **Resultados:** `./smoke/container-smoke.sh --gpui` → **`PASSED=50 FAILED=0`** (`SMOKE (container, podman, gpui) OK`; capturas `smoke/out/gui-gpui/01-query.png`, `02-connections.png`, `03-settings.png`, `04-de-volta.png` inspecionadas — `mustel_001` marcado, `select 6*7 as answer from items limit 1` com destaque `tree-sitter-sql`, `Consolidated`/`Log` gravados, `DataTable` listrada mostrando `Smoke | mustel_001 | 42` após alternar entre abas); `./smoke/container-smoke.sh` (`egui`) → **`PASSED=50 FAILED=0`** (`SMOKE (container, podman, egui) OK`).
- `[2026-12-25 02:14]` T17 concluída e verificações automatizadas de T18 aprovadas (pendente apenas validação manual/externa):
  - **Benchmark comparativo `egui` vs `GPUI` (`docs/explanation/benchmark-egui-vs-gpui.md` + 3 SVGs em `docs/explanation/assets/`):** builds release isolados em `mustel-smoke-runner:local` (`Rust 1.101.0`, `Ryzen 7 7800X3D`, `61,9 GiB`, `Xvfb 1280×800×24`, `llvmpipe` vs `lavapipe`). `egui`: build limpo `59,65 s`, relink mediano `13,64 s`, `mustel` `49,40 MiB` (`36,73 MiB` stripped), `mustel-gui` `41,03 MiB` (`30,76 MiB` stripped), cold start `45,57 ms`, idle `VmRSS` `127,4 MiB`, `Activity` 5.001 linhas `129,5 MiB`, troca de abas `19,97 ms`, rolagem 5k `24,72 ms`. `GPUI`: build limpo `105,54 s`, relink mediano `11,48 s`, `mustel` `106,36 MiB` (`81,87 MiB` stripped), `mustel-gui` `97,94 MiB` (`75,83 MiB` stripped), cold start `33,43 ms`, idle `VmRSS` `186,5 MiB`, `Activity` 5.001 linhas `212,5 MiB`, troca de abas `21,13 ms` (1ª troca `101,24 ms` warmup), rolagem 5k `20,87 ms`. Capturas de 5.001 linhas inspecionadas (`bench-activity-5k-egui.png` e `bench-activity-5k-gpui.png`).
  - **Documentação, SBOM e licenças:** `docs/README.md`, `docs/explanation/decisoes.md` (`G1`–`G4`), `AGENTS.md`, ambas as cópias idênticas de `THIRD-PARTY-NOTICES.md`, `crates/mustel-gui/assets/licenses/THIRD-PARTY-LICENSES.md` (`cargo about -L warn --all-features`: 0 avisos) e `sbom.cdx.json` na raiz (atualizado a partir de `cargo cyclonedx -f json --spec-version 1.5 --all-features --override-filename sbom.cdx`).
  - **Gate Seção 6 (automatizado):** `cargo fmt --all -- --check` OK; `clippy --workspace --all-targets --all-features -- -D warnings` 0 avisos; 4 perfis de build OK (`--no-default-features`, `gui,mcp`, `gui-gpui,mcp`, `--workspace --all-features`); `cargo audit --no-fetch`: 0 vulnerabilidades, 0 yanked (6 `unmaintained` permitidos); isolamento de grafo OK (`mustel-core` limpo, `gui,mcp` sem `gpui`, `gui-gpui,mcp` sem `egui`, sem `chrono`, sem `libdbus-sys`); greps limpos (0 `MustelPlans/` em `docs/`, 0 `egui` em `state/`/`ui_gpui/`, 0 `gpui` em `state/`); suíte completa sequencial (`-j 2`, contornando contenção de 10 `rust-lld` paralelos em `--all-features`): **975 testes passando, 0 falhas** (`mustel-core`: 417 incl. `contract_decisions`/`documentation_links_resolve`, `mustel-mcp`: 12, `mustel-testkit`: 17, `mustel-gui`: 373 incl. `IF-245`, `mustel`: 156 incl. `contract_manifest`, `contract_replay`, `contract_surface`, `contract_text`; 3 skips Windows-only: `root_help_snapshot`, `query_run_help_snapshot`, `replay_database_pgpass`).
  - **Limpeza:** volume temporário `mustel-gpui-dev-target` removido; nenhum container residual de smoke.
  - **Pendente para fechar `T18` (`Status` mantido `em-andamento`):** (1) disparar QA Gate em `windows-latest` (`workflow_dispatch`); (2) smoke interativo em janela real (Wayland no host Linux + `mustel-gui-smoke-test` no Windows).

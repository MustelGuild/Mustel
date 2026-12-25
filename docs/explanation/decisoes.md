# Decisões de engenharia

> **Por que esta página existe.** As decisões de engenharia ficam aqui, separadas do código: o
> **porquê** de cada escolha, sem o registro de execução que a produziu.

Uma decisão não vira código: ela explica **por que** o código é assim. Quem for mudar um
comportamento começa por aqui — se a decisão que justifica aquele comportamento não existir mais,
então a mudança precisa de uma decisão nova, não de um "ajuste".

## Como ler um ID de decisão

O repositório conviveu com **três numerações independentes**, cada uma de uma família de decisões. O
mesmo número quer dizer coisas diferentes em cada uma: `D6` é "keyring" na migração e "formato da
linha" na seleção de bases. O número sozinho **não** resolve nada — use o texto ao lado dele e a
tabela de resolução abaixo.

Depois da consolidação entraram mais três famílias, com letra própria para não colidir com `D*`:
`A*` (aparência: tema e fontes), `S*` (queries salvas) e `B*` (build e dependências de sistema); o
porquê das `S` está em [Por que as queries salvas são assim](saved-queries.md).

### Onde cada número é citado

| ID | Numeração | Onde aparece |
|---|---|---|
| `D5` | Migração | diferença 6 em [diferenças deliberadas](diferencas-deliberadas.md) (GUI em egui, não Tauri) |
| `D6` | Migração | doc-comments de `crates/**`, manifesto, diferença 1 (keyring) |
| `D7` | Seleção de bases | manifesto `IF-226` (credencial da linha) |
| `D8` | Seleção de bases | manifesto `IF-226`, `custom_databases.rs` (aviso de credencial) |
| `D9` | Migração | `mustel-gui/**`, manifesto `IF-001`/`IF-180`/`IF-224` (binário único, núcleo em processo) |
| `D10` | Migração **ou** Seleção | nome/paths do produto (`IF-131`) × `excludePatterns` (`IF-225`, `gui/query.rs`, `gui/reference.rs`) |
| `D11` | Migração **ou** Seleção | crates principais × `gui.selections` (`IF-229`/`IF-234`, `config/model.rs`) |
| `D12` | Migração | `tokio-postgres`, em `crates/mustel-core/src/postgres/**` |
| `D15` | Migração **ou** Seleção | versão inicial `1.0.0` × bases explícitas (`IF-228`, `gui/query.rs`) |
| `D24` | Migração | `.github/workflows/qa-gate.yml` (QA Gate; sem release) |
| `D25` | Migração | manifesto `IF-071`/`IF-072` (`--create-if-not-exists`) |
| `D26` | Migração | `publish.ps1` / `publish.sh` (empacotamento) |
| `D29` | Release | `docs/how-to/publicar-release.md` (release manual — substituída por `D30`) |
| `D30` | Release | `.github/workflows/publish.yml` (manual sobre a tag `v*` → QA Gate → pacotes → release) |
| `D32` | MCP | `crates/mustel-mcp/`, `mustel mcp serve`/`test` (`IF-273`–`IF-278`, [Referência](../reference/mcp.md)) |
| `B1` | Build | `crates/mustel-core/Cargo.toml`, `README.md`/`README.pt-BR.md` (nenhuma libdbus: o store do `keyring` 4 fala D-Bus por `zbus`) |

Os casos com duas numerações (`D10`, `D11`, `D15`) são os que exigem atenção: o texto entre
parênteses ao lado do ID indica o tema, e o tema diz a tabela.

### `R9` e `R10`: citações sem tabela de origem

`crates/mustel-gui/src/selection.rs` e o manifesto (`IF-228`) citam `R9` e `R10`, mas **não existe
tabela `R*`** em nenhum lugar do repositório — nem antes desta consolidação. O comportamento que o
código implementa e que o número representa:

- **`R9`** — base barrada por `excludePatterns` do cadastro **nunca** pode ser marcada, e a exclusão
  nunca é silenciosa: a base entra na lista desabilitada, com o motivo visível.
- **`R10`** — o `Run query` leva **só** o servidor que tem base marcada.

## Migração para Rust (`D1`–`D27`) e release (`D29`–`D30`)

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `D1` | Motivação dominante | Aprender Rust **+** performance | Define metas de perf medidas e tolerância a retrabalho |
| `D2` | Branch da migração | `feat/rust-migration` a partir de `main` | Escolha do usuário |
| `D3` | Convivência .NET/Rust | Workspace Cargo na raiz; .NET em `legacy/` até o corte | Permite usar o .NET como oráculo em todos os comandos |
| `D4` | Branches pendentes (`api`, `gui`, `update`, `quality`) | Fora de escopo, não migradas | Evita alvo móvel |
| `D5` | Linguagem/UI da GUI | **egui** (immediate mode), sem Tauri/Angular | Foco em performance; Tauri traria webview + stack JS |
| `D6` | Credenciais | `keyring` nativo, **sem** migração de senhas DPAPI; config começa vazia | O usuário aceitou reentrada de senhas |
| `D7` | Alvos de distribuição | win-x64 e linux-x64 (gnu); **macOS fora desde 2026-10-21** | macOS exigiria runner Apple; manter Linux com GUI troca `musl` por `gnu` |
| `D8` | Escada de fidelidade | N1 superfície, N2 comportamento/artefatos, N3 interativo (obrigatórios); N4 formatação (não) | Paridade testável sem perseguir byte-match de `--help`/ANSI — detalhe em [Escada de fidelidade](escada-de-fidelidade.md) |
| `D9` | Integração CLI ↔ GUI | Núcleo compartilhado + eventos, ambos em processo; **binário único** `mustel` com `gui` (`eframe` atrás da feature `gui`) | Preferência do usuário; crates separados deixam dois binários como uma linha de `[[bin]]` |
| `D10` | Nome/paths do produto | Binário `mustel`; config `mustel.jsonc` no diretório do SO | Consistência com o rename |
| `D11` | Crates principais | `clap`, `tokio`, `inquire`, `indicatif`, `tabled`, `csv`, `chardetng`+`encoding_rs`, `globset`+`walkdir`, `serde`+`jsonc-parser`, `dirs`, `thiserror`/`anyhow`, `keyring`, `tokio-util`, `eframe`/`egui` | Equivalentes diretos das dependências anteriores; **sem `tracing`**: o log é o arquivo de atividade em [`activity-log.md`](../reference/activity-log.md) |
| `D12` | Driver Postgres | **`tokio-postgres`** (`sqlx` descartado) | `Row`/`Column`/`Type` para mapear tipos arbitrários em CSV; `sqlx` empurra para tipos conhecidos em compilação, e `query run` executa SQL livre — detalhe em [Por que `tokio-postgres`](por-que-tokio-postgres.md) |
| `D13` | Convenções do repositório | CLI em **inglês**; docs/conversa em **pt-BR**; commits em inglês | Regra vigente no `AGENTS.md` |
| `D14` | Mutações de Git | Exigem autorização explícita do dono | Guard rails do `AGENTS.md` |
| `D15` | Versão inicial | `1.0.0`; tags `v1.x.y` dirigem o release. O incremento é do **`cargo-release`** (`A6`), não manual | Mustel é software novo |
| `D16` | Oráculo | Binário .NET em `legacy/` é a fonte de verdade; baseline versionado em `fixtures/baseline/` | Onde docs e código divergem, vale o **código observado** |
| `D17` | Canais de distribuição | **GitHub Releases** (executável por plataforma, publicado manualmente) + **crates.io** (`cargo install --locked mustel`); **sem winget** | Usuário (2026-10-24): "não iremos publicar no winget, no futuro apenas no cargo e no executável na página de release". O `mustel-core`/`mustel-gui` continuam publicados porque são **dependências** do `mustel` — o comando que o usuário roda é só `cargo install --locked mustel` |
| `D18` | Repositório GitHub | Permanecer em `liphvf/FurLab` durante a migração, renomear depois | Renomear no meio misturaria duas mudanças; **consumado em 2026-10-24** (`MustelGuild/Mustel`) |
| `D19` | Escopo da migração | Grupos `query`, `database` e `settings` **completos**; demais no backlog | Decisão do usuário |
| `D20` | Licença | `AGPL-3.0-only` | O que está no `LICENSE`; README/docs/scripts alinhados em 2026-10-24 |
| `D21` | Backlog | Grupos fora do escopo voltam numa **segunda onda**, depois do 1.0 | Não é descarte |
| `D22` | Pacote winget antigo | `FurLab.CLI` permanece como está; o Mustel **não** publica no winget | Não mexer no antigo, e o canal saiu de escopo (`D17`) |
| `D23` | Notarização macOS | Fora do escopo; documentar `xattr -d com.apple.quarantine` | macOS está fora do release |
| `D24` | Automação de CI | O gate automático foi removido no commit `3c81ff1` e reintroduzido como `.github/workflows/ci.yml` no endurecimento de 2026-10-26 (`fmt`, `clippy`, `test`); desde 2026-10-28 ele dispara **só** por `workflow_dispatch` — push e PR não rodam nada. Desde 2026-11-04 é o **QA Gate** (`.github/workflows/qa-gate.yml`): além do disparo manual, é chamado pelo `publish.yml` por `workflow_call` (`D30`), e continua sem rodar em push/PR | O CI vermelho a cada push atrapalhava o desenvolvimento; o gate segue manual, e o release ganhou workflow próprio |
| `D25` | Criar banco no `restore` | **Falhar por padrão** (paridade) + `--create-if-not-exists`, criando pelo driver | O `CreateDatabaseIfNeeded` do legado, via `psql`, nunca criava nada — divergência 11 |
| `D26` | Release sem CI | Dois scripts locais (`publish.ps1`, `publish.sh`) geram o pacote + SHA256; **publicação manual** | O dono publica de `packaging/` onde quiser |
| `D27` | Workflow empacota **e publica a release** | **Substituído em 2026-10-28** por `D29` e **reintroduzido em 2026-11-04** por `D30`: o `publish.yml` empacota (Windows e Linux) e cria a release | O dono quer o release a partir da tag, sem empacotar à mão |
| `D29` | Release manual | **Substituída em 2026-11-04** por `D30`: a release nasce do workflow a partir da tag; o `cargo publish` continua manual porque é irreversível | Decisão do dono em 2026-10-28, revista em 2026-11-04 — o release saiu do "manual por falta de CI" para "CI a partir da tag" |
| `D30` | Release manual a partir da tag | `.github/workflows/publish.yml` dispara **só** por `workflow_dispatch`, com a tag informada no `input` (push de tag não aciona nada), chama o QA Gate (`qa-gate.yml`, `workflow_call`, no ref da tag) e confere tag × `[workspace.package] version`; empacota com os mesmos `publish.ps1`/`publish.sh` e cria ou atualiza a release com os `.zip`/`.tar.gz`, os `.sha256`, o `SHA256SUMS` e o `sbom.cdx.json` | Decisão do dono em 2026-11-04: o pipeline é automático, mas o **disparo é manual** — a tag não publica sozinha; a conferência que o `release-build.yml` antigo fazia volta a ser automática, sem duplicar o empacotamento |
| `D31` | Instalador Windows | **Inno Setup** no release, instalação **por usuário** em `%LOCALAPPDATA%\Programs\Mustel`, os dois `.exe`, atalho no Menu Iniciar para `mustel-gui.exe`, `PATH` opcional, desinstalador preserva os dados; o setup é um asset de distribuição, não do updater; teste local via Wine em `installer/wine-test` | Decisão do dono em 2026-11-07: instalar sem admin e manter o updater in-place; o Mustel é open source sem fins lucrativos e a JRSoftware não solicita licença do Inno Setup para uso não comercial; a licença também permite uso comercial (compra solicitada, não exigida); o release usa o 6.7.1 do runner |
| `D32` | Servidor MCP somente leitura | Crate `mustel-mcp` (feature `mcp` default-on no binário `mustel`, `mustel mcp serve`/`test`) sobre `rmcp` (`default-features = false`, `server` + `transport-io`, sem `chrono`); 5 tools (`list_servers`, `list_databases`, `get_schema`, `query`, `query_many`); 3 camadas read-only obrigatórias (allowlist `sqlparser` fail-closed + `mcpUsername`/cofre `mustel.mcp` validado no `pg_catalog` + `BEGIN TRANSACTION READ ONLY`); máximo **1 conexão ativa por servidor**; resposta Híbrido-A (JSON tabular inline com corte antecipado + JSONL privado sob demanda com `save_to_file: true`); escopo de bancos segue o cadastro (`fetchAllDatabases`); sem Query Selectors nem retry de erro SQL | Decisão do dono em 2026-12-23: respostas rápidas e enxutas para agentes (Claude Code, Codex, Claude Desktop) com ciclo fechado somente leitura e proteção de produção |

## Autocomplete do editor (`D1`–`D20`)

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `D1` | Fonte dos nomes | **Metadados** (catálogo), não DDL | Autocomplete precisa de nomes e tipos, não de `CREATE` |
| `D2` | DDL | **Fora** desta rodada | `pg_dump --schema-only` já faz bem |
| `D3` | Escopo do esquema | **Um banco de referência** | Quem roda em massa assume bancos iguais |
| `D4` | Descoberta | O `⟳` descobre os bancos **antes** de carregar, quando o servidor usa `fetchAllDatabases` | Sem isso o seletor não teria o que listar |
| `D5` | Disparo do popup | Automático com **2+ letras** e `Ctrl+Space` | Fluidez com previsibilidade |
| `D6` | O que completa | Tabelas, colunas, funções e **aliases da consulta** | É o que economiza digitação de verdade |
| `D7` | Onde vive a lógica | Núcleo (`usecases::schema`, `completion`), sem UI | Testável sem janela; `mustel-core` não depende de egui |
| `D8` | Peça de sugestão | Função pura `suggest(texto, cursor, &schema)` | Recebe texto e esquema, devolve candidatos |
| `D9` | Cache | Em memória por `(servidor, banco)`; `⟳` recarrega | Evita ida ao banco a cada tecla |
| `D10` | Sem senha no cofre | Botão **desabilitado**, com tooltip | A janela não pergunta senha |
| `D11` | String/comentário | **Não** sugere dentro de string ou comentário | Reusa `sql_editor::tokens`; sugerir ali é ruído |
| `D12` | Volume | Teto de **50** sugestões; prefixo antes de substring | Catálogo grande não pode travar a lista |
| `D13` | Popup | `CompletionPopup` do egui 0.37 | Resolve teclas, foco, `Esc` e inserção |
| `D14` | Tela de edição | **Adiada** | Deixou de ser necessária tecnicamente |
| `D15` | Tipo do candidato | `Candidate { insert, detail }` no núcleo; a GUI converte em `egui::Suggestion` | Mantém o egui fora do núcleo |
| `D16` | Nome com schema | Nome simples quando inequívoco; `schema.tabela` quando há homônimos | Ambíguo sem prefixo vira SQL inválido |
| `D17` | CTEs | Nomes das CTEs sugeridos em `FROM`/`JOIN`; colunas delas **não** | Colunas exigiriam análise sintática; o nome já evita digitar |
| `D18` | Assinatura de função | Carregada **junto** com o esquema (`pg_get_function_arguments`); um candidato por nome, assinaturas na descrição | O custo é no `⟳`, uma vez; a cada tecla só se lê memória |
| `D19` | Disparo do popup (corrige `D5`) | Abre no **começo de um token** e a partir da **primeira** letra; `Ctrl+Space` em qualquer posição | Com o mínimo de 2 letras a lista não abria onde é mais útil |
| `D20` | Posição da linha de referência | **Antes** do editor de SQL, no topo do formulário | O esquema alimenta as sugestões, então se escolhe o molde antes de escrever |

## Seleção de bases na janela (`D1`–`D15`)

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `D1` | Modelo da tela | **Sem modos**: lista de servidores do cadastro + combo de queries de seleção com `⟳` | Os servidores são os mesmos; o que muda é o que fica marcado |
| `D2` | Escopo do `⟳ Apply` | **Todos** (botão do combo) ou **um servidor** (botão da linha) | Aplicar a query só num servidor |
| `D3` | Semântica do `⟳ Apply` | **Substitui** a seleção pelo resultado da query | A query define uma seleção em massa; desmarcar depois é livre |
| `D4` | Universo da lista | **Todos** os servidores do cadastro, cada um com as bases que conhece | Entre execuções muda só o marcado |
| `D5` | Origem das bases | **Descoberta** (`pg_database`) **+** resultado da query, somando | A query pode não conhecer tudo; descobrir preenche o resto |
| `D6` | Formato da linha | **Connection string** quando presente; senão `host, port, database` (+ `username`, `password`, `server` opcionais) | "Assuma a string como verdade" |
| `D7` | Credenciais | O que vier da string/colunas vence; o que faltar vem do cadastro + **cofre** | Revisão final do dono |
| `D8` | Usuário da string ≠ usuário do cadastro **sem** senha na string | Linha vira **aviso** e **não** é marcada | A senha do cofre é de outro usuário e falharia sem explicar |
| `D9` | Validação de host | **Obrigatória**: casa por `host`+`porta`, ou pelo **nome** quando existe a coluna `server`; host fora do cadastro **aborta a carga** com erro agregado | Parar e pedir o cadastro do servidor |
| `D10` | `excludePatterns` | **Valem sempre**, inclusive para o que a query trouxe; a tela mostra o excluído e o padrão | O padrão tem de ser respeitado |
| `D11` | Persistência | `gui.selections: [{ name, server, database, sql }]` no `mustel.jsonc` | Mesma seção das demais preferências da janela |
| `D12` | Carga | **Sob demanda** (`⟳`), sem cache entre cliques | Sem estado velho escondido |
| `D13` | Lista grande (1.000+) | **Paginação** + busca por servidor/base; a seleção sobrevive a ambas | 1.000+ registros não cabem numa rolagem útil |
| `D14` | Falha/lixo na query | **Mantém a seleção anterior**; status com erro e linhas ignoradas | Menos destrutivo que limpar a tela |
| `D15` | Execução | `ServerRun` com `databases` explícitas, `fetch_all_databases: false`, `all: false`, `exclude_patterns` do cadastro; servidor sem base marcada **não entra** | Reaproveita o plano do núcleo; evita execução vazia |

## Aparência da janela (`A1`–`A7`)

Numeração própria desta feature (`A`, de aparência), aberta em 2026-10-24 com o tema da janela. Não
reutiliza numerações anteriores — é uma quarta família, nascida depois da consolidação.

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `A1` | Estados do tema | `System`, `Light` e `Dark`, com **`System` como default** | O `egui` já abria seguindo o SO; fixar claro teria mudado a janela de quem usa SO escuro sem ele pedir |
| `A2` | Persistência | `gui.theme`, **omitido do arquivo** enquanto `System` | Mesmo padrão de `selections`/`selectionList`: quem não mexe não vê o arquivo mudar, e config antiga cai no default sem migração |
| `A3` | Paleta escura | `Visuals` **nativo** do egui, sem paleta própria | Não existe paleta própria nem no claro; "identidade visual" é outra feature |
| `A4` | Cores de estado | `danger`/`warning` delegam a `visuals.error_fg_color`/`warn_fg_color`; `alert` tem par claro/escuro com contraste ≥ 4.5:1 | Erro e aviso eram `Color32::RED`/`YELLOW` fixos, escolhidos para fundo claro — no escuro perdiam contraste. **Efeito visível no tema claro:** o âmbar do alerta escureceu de `(214,158,46)` (~2,4:1) para `(146,105,10)` (~4,65:1), que é o mínimo de leitura; o tom antigo já falhava antes desta feature |
| `A5` | Escopo e atalho | Tema só da janela; **sem** atalho de teclado | CLI e tabelas ANSI são contrato de paridade; o controle da aba basta |
| `A6` | Incremento de versão | **`cargo-release`** (`shared-version`, tag `v<versao>`, sem publish/push automáticos) | A versão mora em um lugar só (`workspace.package.version`); a ferramenta evita bump esquecido e mantém a tag casada com o artefato que o workflow confere |
| `A7` | Ícone no Wayland | `app_id` `mustel` na janela, e o pacote entrega `mustel.desktop` + o ícone instalado como `mustel` | No Wayland o `xdg-shell` não tem ícone por janela: o `with_icon` (que resolve no X11 e no Windows) é ignorado, e o compositor descobre a arte pelo `.desktop` cujo nome casa com o `app_id`. Sem essa entrada a janela fica com o ícone genérico do Wayland — falha que só aparece na janela, não em teste de unidade |

A referência da aba está em [`reference/settings-aba.md`](../reference/settings-aba.md); a linha de
contrato é `IF-243`.

## Queries salvas (`S1`–`S5`)

Numeração própria desta feature, aberta em 2026-10-24. É a **segunda família de aparência/produto**
depois da `A` (tema), e não reutiliza numerações anteriores.

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `S1` | Modelo | `gui.savedQueries: [{ name, sql }]`, **separado** de `gui.selections` | Unificar exigiria `server`/`database` opcionais e misturaria duas intenções no mesmo combo |
| `S2` | Onde fica | Combo **acima do editor** da aba Query | É insumo do texto; a sidebar é escopo (quais bases rodam) |
| `S3` | Salvar | `Save` e `Save as…` **na linha do combo** (à direita dele); diálogo abre **vazio** | Gravar é o outro lado de escolher: fica onde a query é escolhida, não ao lado do `Run query` (ajuste do dono, 2026-10-24) |
| `S4` | Sobrescrever | Escolher **carrega sem perguntar**; o aviso aparece **no salvar**, quando o texto difere | Escolher é reversível; sobrescrever não volta |
| `S5` | Excluir | **Lixeira** (ícone da fonte embutida) em cada linha do combo, confirmação num **popup** (não numa linha do formulário), **definitivo** (sem desfazer); excluir a carregada mantém o texto e solta o vínculo | Resolve na tela de uso; o popup protege sem deslocar o layout |

A referência está em [`reference/saved-queries.md`](../reference/saved-queries.md), o porquê em
[Por que as queries salvas são assim](saved-queries.md); a linha de contrato é `IF-244`.

## Build e dependências de sistema (`B1`)

Numeração própria, aberta em 2026-10-27, para decisões que valem para **qualquer** feature porque
mudam o que o binário exige da máquina.

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `B1` | libdbus no Linux | **Nenhuma** dependência de `libdbus`: o store do `keyring` 4 (`v1`) no Linux é o `zbus-secret-service`, que implementa D-Bus em Rust puro | Sem isso o `libdbus-sys` exige o `dbus-1.pc` do sistema (`dbus-devel`/`libdbus-1-dev`) e o build falha em distro que não traz o `-devel` — inclusive nas imutáveis (Fedora atomic/Bazzite), onde instalar o pacote exige sobrescrever camada e reiniciar. Dispensa também carregar `libdbus-1.so.3` em runtime |

A redação anterior desta decisão (2026-10-27, ainda com o `keyring` 3) vendorizava o `dbus`
(`dbus = { version = "0.9", features = ["vendored"] }`), compilando a libdbus 1.14.4 das fontes
embutidas. Com o `keyring` 4 a dependência saiu do grafo e o problema deixou de existir na origem:
não reintroduza `dbus`/`libdbus-sys` "por garantia" — eles não são usados por ninguém.

O que a decisão **não** muda: o cofre do Linux continua falando com o **Secret Service** por D-Bus,
então uma sessão com GNOME Keyring/KWallet segue sendo necessária ([Credenciais](credenciais.md)).

## Backend GPUI aditivo (`G1`–`G4`)

Numeração própria, aberta em 2026-12-24, para registrar a convivência entre o backend clássico
(`egui`) e o backend nativo alternativo (`gpui`, o mesmo motor gráfico do Zed).

| ID | Tema | Decisão | Por quê |
|---|---|---|---|
| `G1` | Convivência aditiva | Feature `gui` (`egui`, padrão) e feature `gui-gpui` (`gpui`) coexistem de forma independente, compartilhando a camada pura `state/`. Com ambos compilados, `MUSTEL_GUI_BACKEND=gpui` seleciona o GPUI em runtime | Permite comparar tamanho, build, memória e fluidez lado a lado sem regredir o backend atual nem perder paridade funcional |
| `G2` | Stack GPUI | `gpui 0.3` + `gpui-component 1.1` (com `tree-sitter-sql`), usando `gpui_platform_linux` e `gpui_platform_windows` diretas em vez de `gpui_platform` | `gpui_platform` puxa `gpui_platform_web`, que fixa `unicode-properties = "=0.1.3"` e conflita com `epaint 0.38` (`^0.1.5`). O `Editor` nativo com `tree-sitter-sql` entrega destaque de sintaxe e provedor LSP de autocomplete sobre o motor do núcleo |
| `G3` | Arquitetura reativa | Ponte `async_channel` + `cx.spawn` → `cx.notify()` entre o `Runtime` `tokio` e a thread da janela, mantendo `mustel-core` livre de UI e `unsafe_code = "forbid"` no workspace | Elimina polling contínuo de 60 Hz, isola `smol` (executor do GPUI) de `tokio` (`tokio-postgres`) e preserva as garantias de segurança de memória |
| `G4` | Toolchain e licenças | Rust `1.101` pinado em `rust-toolchain.toml`; `CC0-1.0` incluído em `deny.toml` e `about.toml` (para `notify` e `tiny-keccak`) | `gpui-macros` exige APIs presentes no Rust `1.101`; `CC0-1.0` é domínio público compatível com `AGPL-3.0-only` |

Os resultados medidos entre os dois backends estão em [Benchmark: egui vs GPUI](benchmark-egui-vs-gpui.md).

## O que não veio para cá

- **Execução e discussão** que produziram as decisões: viraram código; o registro vive no histórico do
  Git.
- **`DIV1`–`DIV18`**: continuam em [Diferenças deliberadas](diferencas-deliberadas.md), junto com a
  lista branca de resíduos do nome antigo e as observações do binário anterior.
- **Contrato do CLI**: não é decisão, é superfície verificada — vive em
  [`contrato-de-interface.md`](../contrato-de-interface.md), uma linha por `IF-NNN` com o teste que
  a prova.

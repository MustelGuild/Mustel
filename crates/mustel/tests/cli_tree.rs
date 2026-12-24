//! Testes da árvore de comandos (superfície N1 do contrato de paridade).
//!
//! Usam `std::process::Command` com `CARGO_BIN_EXE_mustel` em vez de `assert_cmd` — menos uma
//! dependência e sem API depreciada.
//!
//! **Isolamento:** todo processo filho herda `MUSTEL_CONFIG_DIR` e `MUSTEL_PGPASS_FILE` apontando para
//! um diretório temporário. Sem isso, um comando de `pgpass` ou de `settings` da suíte escreveria no
//! `mustel.jsonc` e no `pgpass.conf` **reais** do usuário (o último guarda senhas de verdade).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// Diretório temporário compartilhado pelas invocações de um teste.
fn sandbox_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("mustel-cli-tree");
    std::fs::create_dir_all(&dir).expect("sandbox dir");
    dir
}

/// Caminho isolado do `pgpass.conf` usado pelos testes.
fn sandbox_pgpass_file() -> PathBuf {
    sandbox_dir().join("postgresql").join("pgpass.conf")
}

fn mustel(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mustel"))
        .args(args)
        .env("MUSTEL_CONFIG_DIR", sandbox_dir().join("config"))
        .env("MUSTEL_PGPASS_FILE", sandbox_pgpass_file())
        .env("MUSTEL_LOG_DIR", sandbox_dir().join("logs"))
        .output()
        .expect("binary must run")
}

fn mustel_with_stdin(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mustel"))
        .args(args)
        .env("MUSTEL_CONFIG_DIR", sandbox_dir().join("config"))
        .env("MUSTEL_PGPASS_FILE", sandbox_pgpass_file())
        .env("MUSTEL_LOG_DIR", sandbox_dir().join("logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("binary must start");

    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("stdin write");
    child.wait_with_output().expect("binary must run")
}

fn mustel_with_env(args: &[&str], key: &str, value: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mustel"))
        .args(args)
        .env("MUSTEL_CONFIG_DIR", sandbox_dir().join("config"))
        .env("MUSTEL_PGPASS_FILE", sandbox_pgpass_file())
        .env("MUSTEL_LOG_DIR", sandbox_dir().join("logs"))
        .env(key, value)
        .output()
        .expect("binary must run")
}

fn stdout_of(args: &[&str]) -> String {
    let output = mustel(args);
    assert!(
        output.status.success(),
        "`mustel {}` failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

/// Todos os comandos do escopo, na ordem em que o oráculo os expõe.
const SCOPE_COMMANDS: &[&[&str]] = &[
    &["query", "run"],
    &["database", "backup"],
    &["database", "restore"],
    &["database", "pgpass", "add"],
    &["database", "pgpass", "list"],
    &["database", "pgpass", "remove"],
    &["settings", "db-servers", "ls"],
    &["settings", "db-servers", "add"],
    &["settings", "db-servers", "rm"],
    &["settings", "db-servers", "test"],
    &["settings", "db-servers", "set-password"],
];

#[test]
/// CONTRACT: IF-002
/// CONTRACT: IF-273
fn root_help_lists_the_migrated_groups_and_the_gui() {
    let help = stdout_of(&["--help"]);
    for group in ["query", "database", "settings", "gui", "mcp"] {
        assert!(
            help.contains(group),
            "root help must list `{group}`:\n{help}"
        );
    }
}

#[test]
/// CONTRACT: IF-007
fn every_migrated_command_renders_its_own_help() {
    for path in SCOPE_COMMANDS {
        let mut args = path.to_vec();
        args.push("--help");
        let help = stdout_of(&args);
        assert!(
            help.contains("Usage") && help.contains("mustel"),
            "`mustel {}` must render usage:\n{help}",
            path.join(" ")
        );
    }
}

#[test]
/// CONTRACT: IF-010
/// CONTRACT: IF-050
/// CONTRACT: IF-070
/// CONTRACT: IF-110
fn flags_follow_the_legacy_contract() {
    let query_help = stdout_of(&["query", "run", "--help"]);
    for flag in [
        "-i, --input",
        "-c, --command",
        "-o, --output",
        "--npgsql-connection-string",
        "-H, --host",
        "-p, --port",
        "-d, --database",
        "-U, --username",
        "-W, --password",
        "--password-stdin",
        "--ssl-mode",
        "--command-timeout",
        "--pooling",
        "--max-pool-size",
        "-a, --all",
        "--exclude",
        "--no-confirm",
    ] {
        assert!(
            query_help.contains(flag),
            "missing `{flag}` in query run:\n{query_help}"
        );
    }

    let backup_help = stdout_of(&["database", "backup", "--help"]);
    for flag in ["--exclude-table-data", "-F, --format", "-v, --verbose"] {
        assert!(
            backup_help.contains(flag),
            "missing `{flag}` in database backup"
        );
    }

    let restore_help = stdout_of(&["database", "restore", "--help"]);
    for flag in [
        "--no-clean",
        "--no-owner",
        "--no-acl",
        "--single-transaction",
        "-j, --jobs",
        "-d, --directory",
        // Adição do Mustel (o legado não tem): cria o banco alvo quando ele não existe.
        "--create-if-not-exists",
    ] {
        assert!(
            restore_help.contains(flag),
            "missing `{flag}` in database restore"
        );
    }

    let pgpass_add_help = stdout_of(&["database", "pgpass", "add", "--help"]);
    for flag in [
        "--database",
        "--host",
        "--port",
        "--username",
        "--password",
        "[database]",
    ] {
        assert!(
            pgpass_add_help.contains(flag),
            "missing `{flag}` in pgpass add"
        );
    }

    let db_add_help = stdout_of(&["settings", "db-servers", "add", "--help"]);
    for flag in [
        "-n, --name",
        "-i, --interactive",
        "-H, --host",
        "-p, --port",
        "-U, --username",
        "-W, --password",
        "-d, --databases",
        "--max-parallelism",
        "--fetch-all",
        "--exclude-patterns",
    ] {
        assert!(
            db_add_help.contains(flag),
            "missing `{flag}` in db-servers add"
        );
    }
}

#[test]
/// CONTRACT: IF-252
fn password_stdin_is_accepted_and_conflicts_with_password() {
    let _ = std::fs::remove_file(sandbox_pgpass_file());

    let output = mustel_with_stdin(
        &["database", "pgpass", "add", "stdin_db", "--password-stdin"],
        "segredo\r\n",
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Entry added: localhost:5432:stdin_db:postgres"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let conflict = mustel(&[
        "query",
        "run",
        "--password-stdin",
        "--password",
        "x",
        "-c",
        "select 1",
    ]);
    assert_eq!(conflict.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&conflict.stdout).contains("cannot be used with"),
        "{}",
        String::from_utf8_lossy(&conflict.stdout)
    );
}

#[test]
/// CONTRACT: IF-253
fn mustel_password_is_used_by_pgpass_add_without_a_flag() {
    let _ = std::fs::remove_file(sandbox_pgpass_file());

    let output = mustel_with_env(
        &["database", "pgpass", "add", "env_db"],
        "MUSTEL_PASSWORD",
        "from-env",
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Entry added: localhost:5432:env_db:postgres"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
/// CONTRACT: IF-252
fn an_empty_password_stdin_is_an_argument_error() {
    let output = mustel_with_stdin(
        &[
            "database",
            "pgpass",
            "add",
            "empty_stdin_db",
            "--password-stdin",
        ],
        "\r\n",
    );
    assert_eq!(output.status.code(), Some(41), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("password read from stdin is empty"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
/// CONTRACT: IF-090
fn pgpass_add_accepts_the_database_as_a_positional_argument() {
    // Decisão do usuário: `pgpass add <banco>` (documentado) é a forma correta, e `--database` fica
    // por compatibilidade. As duas formas convivem; juntas são ambíguas e o parser recusa.
    //
    // O arquivo do usuário não é tocado: `mustel()` aponta `MUSTEL_PGPASS_FILE` para um temporário,
    // que é zerado aqui para o resultado não depender de execuções anteriores.
    let _ = std::fs::remove_file(sandbox_pgpass_file());

    let output = mustel(&["database", "pgpass", "add", "mydb", "--password", "senha"]);
    assert_eq!(output.status.code(), Some(0), "forma posicional");
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Entry added: localhost:5432:mydb:postgres"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let output = mustel(&[
        "database",
        "pgpass",
        "add",
        "--database",
        "outro",
        "--password",
        "senha",
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "forma herdada (`--database`)"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Entry added: localhost:5432:outro:postgres"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    // As duas formas juntas são ambíguas e devem ser recusadas pelo parser.
    // O oráculo devolve `1` para erro de uso (T9) — e a mensagem vai para stdout.
    let output = mustel(&["database", "pgpass", "add", "mydb", "--database", "other"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Error:"));
}

/// Invocações mínimas válidas de cada comando **ainda não migrado**.
///
/// Diferente de [`SCOPE_COMMANDS`], aqui os posicionais obrigatórios são preenchidos — sem isso o
/// clap falha antes de chegar ao stub (erro de uso, exit `1`, como o oráculo).
///
/// Ao migrar um comando, remova-o desta lista: ele deixa de ser stub e passa a ter comportamento
/// próprio (ver `settings db-servers ls`, migrado no T16).
/// Comandos do escopo, **todos migrados**: nenhum pode reportar "not implemented".
///
/// As invocações mínimas de cada um são válidas o bastante para chegar ao comando (quando o
/// posicional é obrigatório, ele vem preenchido) e terminam sem tocar servidor, cofre ou arquivo
/// real: validação, ajuda ou leitura isolada.
const IMPLEMENTED_COMMANDS: &[&[&str]] = &[
    &["settings", "db-servers", "ls"],
    &["settings", "db-servers", "add"],
    &["settings", "db-servers", "rm"],
    &["settings", "db-servers", "set-password"],
    &["settings", "db-servers", "test"],
    &["database", "pgpass", "add"],
    &["database", "pgpass", "list"],
    &["database", "pgpass", "remove", "mydb"],
    // Sem argumento nenhum, `backup` e `restore` param na validação (exit 2) antes de tocar qualquer
    // coisa (o `restore` também não acha o arquivo, mas a validação vem antes).
    &["database", "backup"],
    &["database", "restore"],
    // `query run` sem `-c`/`-i` para na validação (exit 1), como o oráculo.
    &["query", "run"],
];

#[test]
fn no_command_reports_not_implemented() {
    for path in IMPLEMENTED_COMMANDS {
        let output = mustel(path);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("not implemented yet"),
            "`mustel {}` já foi migrado e não pode ser stub: {stdout}",
            path.join(" ")
        );
    }
}

#[test]
/// CONTRACT: IF-006
fn missing_required_argument_follows_the_oracle() {
    // `database pgpass remove` exige <database>. O oráculo (T9) devolve `1` e escreve a mensagem em
    // stdout — o clap devolveria `2` em stderr, então o `main` remapeia (ver `handle_parse_error`).
    let output = mustel(&["database", "pgpass", "remove"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        output.stderr.is_empty(),
        "o oráculo não escreve erro em stderr"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("required arguments") || stdout.contains("Error:"),
        "mensagem de erro de uso em stdout: {stdout}"
    );
}

#[test]
/// CONTRACT: IF-003
fn version_uses_the_workspace_version() {
    let output = stdout_of(&["--version"]);
    let expected = format!("mustel {}", env!("CARGO_PKG_VERSION"));
    assert!(output.contains(&expected), "got {output}");
}

#[test]
fn root_help_snapshot() {
    insta::assert_snapshot!(stdout_of(&["--help"]));
}

#[test]
fn query_run_help_snapshot() {
    insta::assert_snapshot!(stdout_of(&["query", "run", "--help"]));
}

#[test]
fn db_servers_mcp_flags_are_exposed_and_validate_conflicts() {
    let add_help = stdout_of(&["settings", "db-servers", "add", "--help"]);
    for flag in ["--mcp-username", "--mcp-password", "--mcp-password-stdin"] {
        assert!(
            add_help.contains(flag),
            "missing `{flag}` in db-servers add:\n{add_help}"
        );
    }

    let set_pw_help = stdout_of(&["settings", "db-servers", "set-password", "--help"]);
    assert!(
        set_pw_help.contains("--mcp"),
        "missing `--mcp` in db-servers set-password:\n{set_pw_help}"
    );

    let conflict = mustel(&[
        "settings",
        "db-servers",
        "add",
        "-n",
        "dev",
        "-H",
        "localhost",
        "--mcp-password",
        "a",
        "--mcp-password-stdin",
    ]);
    assert_eq!(conflict.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&conflict.stdout).contains("cannot be used with"),
        "{}",
        String::from_utf8_lossy(&conflict.stdout)
    );
}

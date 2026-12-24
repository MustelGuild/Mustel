//! Teste de processo do binário `mustel mcp` (`serve` puro em stdout e erro de parse em stderr).

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
/// CONTRACT: IF-273
fn serve_speaks_pure_json_rpc_on_stdout_and_parse_errors_use_stderr() {
    let temp = tempfile::tempdir().expect("tempdir");

    // 1. Erro de parse em `mustel mcp` nunca pode sujar stdout.
    let parse_err = Command::new(env!("CARGO_BIN_EXE_mustel"))
        .args(["mcp", "--flag-inexistente"])
        .env("MUSTEL_CONFIG_DIR", temp.path().join("config"))
        .env("MUSTEL_LOG_DIR", temp.path().join("logs"))
        .output()
        .expect("executa mustel mcp");
    assert_eq!(parse_err.status.code(), Some(1));
    assert!(
        parse_err.stdout.is_empty(),
        "stdout deve ficar vazio em erro de parse do mcp: {}",
        String::from_utf8_lossy(&parse_err.stdout)
    );
    assert!(
        String::from_utf8_lossy(&parse_err.stderr).contains("Error:"),
        "erro deve sair em stderr: {}",
        String::from_utf8_lossy(&parse_err.stderr)
    );

    // 2. Processo `mustel mcp serve` fala 100% JSON-RPC em stdout e encerra limpo no EOF.
    let mut child = Command::new(env!("CARGO_BIN_EXE_mustel"))
        .args(["mcp", "serve"])
        .env("MUSTEL_CONFIG_DIR", temp.path().join("config"))
        .env("MUSTEL_LOG_DIR", temp.path().join("logs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("inicia mustel mcp serve");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);

    let send = |stdin: &mut std::process::ChildStdin, value: &Value| {
        let mut bytes = serde_json::to_vec(value).expect("json");
        bytes.push(b'\n');
        stdin.write_all(&bytes).expect("write");
        stdin.flush().expect("flush");
    };
    let recv = |reader: &mut BufReader<std::process::ChildStdout>| -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        assert!(!line.trim().is_empty(), "esperava resposta JSON-RPC");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("linha não é JSON válido: {error}: {line}"))
    };

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2026-07-28",
                "capabilities": {},
                "clientInfo": { "name": "cli-test", "version": "0.1.0" }
            }
        }),
    );
    let init = recv(&mut reader);
    assert!(init.get("result").is_some(), "{init}");

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    );
    assert!(recv(&mut reader).get("result").is_some());

    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    );
    let tools = recv(&mut reader);
    assert_eq!(tools["result"]["tools"].as_array().expect("tools").len(), 5);

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "list_servers", "arguments": {} }
        }),
    );
    let servers = recv(&mut reader);
    assert_eq!(servers["result"]["isError"], json!(false));

    drop(stdin);
    let status = child.wait().expect("aguarda saída");
    assert!(status.success(), "mcp serve saiu com {status:?}");
}

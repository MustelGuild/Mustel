//! Subcomando `mustel mcp` (`serve` e `test`).
//!
//! Camada fina: `serve` entrega o transporte stdio diretamente ao crate `mustel-mcp` (sem imprimir
//! nada em stdout) e `test` exibe o resultado do preflight somente leitura para cada servidor com
//! `mcpUsername` configurado.

use mustel_core::error::CoreError;
use mustel_core::signal::CancellationToken;

use crate::cli::McpArgs;

/// Executa o subcomando `mustel mcp`.
#[cfg(feature = "mcp")]
pub async fn run(args: McpArgs, token: &CancellationToken) -> Result<i32, CoreError> {
    use crate::cli::McpCommand;
    use mustel_core::error::exit_code;

    match args.command {
        McpCommand::Serve => {
            // Mesmo em erro de inicialização, nada pode ir para stdout no modo stdio.
            if let Err(error) = mustel_mcp::serve(token.clone()).await {
                eprintln!("Error: {error}");
                return Ok(error.exit_code());
            }
            Ok(exit_code::SUCCESS)
        }
        McpCommand::Test(test) => {
            let outcomes = mustel_mcp::test_servers(test.server.as_deref()).await?;
            if outcomes.is_empty() {
                println!(
                    "No MCP-enabled servers configured. Set `mcpUsername` with \
                     `mustel settings db-servers add --mcp-username <role>` or in the GUI."
                );
                return Ok(exit_code::INVALID_STATE);
            }

            let mut failed = false;
            for outcome in &outcomes {
                match &outcome.result {
                    Ok(role) => {
                        println!("OK   {}: read-only role '{role}' verified.", outcome.server);
                    }
                    Err(error) => {
                        failed = true;
                        println!("FAIL {}: {error}", outcome.server);
                    }
                }
            }

            if failed {
                Ok(exit_code::INVALID_STATE)
            } else {
                Ok(exit_code::SUCCESS)
            }
        }
    }
}

/// Sem a feature `mcp`, o subcomando continua na árvore e explica como recompilar.
#[cfg(not(feature = "mcp"))]
pub async fn run(_args: McpArgs, _token: &CancellationToken) -> Result<i32, CoreError> {
    Err(CoreError::InvalidState(
        "this build has no MCP support; rebuild without --no-default-features to get `mustel mcp`"
            .to_string(),
    ))
}

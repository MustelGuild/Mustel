//! Política *fail-closed* de somente leitura para o servidor MCP.
//!
//! Primeira camada obrigatória do ciclo fechado somente leitura: analisa a consulta com
//! `sqlparser` no dialeto PostgreSQL e aceita **exclusivamente** um único comando de leitura
//! (`SELECT` sem `INTO`/locks/CTEs de escrita, `VALUES`, `SHOW` ou `EXPLAIN` sem `ANALYZE`).
//! Qualquer erro de parse, múltiplos statements ou instrução fora da allowlist são recusados.

use sqlparser::ast::{Query, SetExpr, Statement, UtilityOption};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use crate::error::CoreError;

/// Valida que `sql` contém exatamente um statement de consulta somente leitura.
///
/// Em contraste com [`crate::query::analyzer::analyze`] (voltado a alertas de confirmação e que
/// aceita `COPY TO STDOUT` ou `SET search_path`), esta política é uma allowlist estrita:
/// o que não for reconhecido explicitamente como leitura é recusado.
pub fn validate(sql: &str) -> Result<(), CoreError> {
    if sql.trim().is_empty() {
        return Err(CoreError::InvalidArgument(
            "SQL query cannot be empty.".to_string(),
        ));
    }

    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).map_err(|error| {
        CoreError::InvalidArgument(format!(
            "Read-only policy rejected SQL that could not be parsed: {error}"
        ))
    })?;

    if statements.len() != 1 {
        return Err(CoreError::InvalidArgument(format!(
            "Read-only policy requires exactly 1 SQL statement, got {}.",
            statements.len()
        )));
    }

    validate_statement(&statements[0])
}

/// Verifica um statement da AST contra a allowlist de leitura.
fn validate_statement(statement: &Statement) -> Result<(), CoreError> {
    match statement {
        Statement::Query(query) => validate_query(query),
        Statement::Explain {
            analyze,
            statement: inner,
            options,
            ..
        } => {
            if *analyze || has_analyze_option(options.as_deref()) {
                return Err(CoreError::InvalidArgument(
                    "Read-only policy rejects EXPLAIN ANALYZE because it executes the statement."
                        .to_string(),
                ));
            }
            validate_statement(inner)
        }
        Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowCollation { .. } => Ok(()),
        other => Err(CoreError::InvalidArgument(format!(
            "Read-only policy rejected statement type '{}'. Only SELECT, VALUES, SHOW and EXPLAIN \
             (without ANALYZE) are allowed.",
            statement_label(other)
        ))),
    }
}

/// Verifica se as opções estilo PostgreSQL de `EXPLAIN (...)` incluem `ANALYZE`.
fn has_analyze_option(options: Option<&[UtilityOption]>) -> bool {
    options.is_some_and(|list| {
        list.iter()
            .any(|option| option.name.value.eq_ignore_ascii_case("analyze"))
    })
}

/// Valida uma `Query` inteira (CTEs, corpo e ausência de cláusulas de lock).
fn validate_query(query: &Query) -> Result<(), CoreError> {
    if !query.locks.is_empty() {
        return Err(CoreError::InvalidArgument(
            "Read-only policy rejects row-locking clauses (FOR UPDATE/FOR SHARE/FOR NO KEY \
             UPDATE/FOR KEY SHARE)."
                .to_string(),
        ));
    }

    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            validate_query(&cte.query)?;
        }
    }

    validate_set_expr(&query.body)
}

/// Valida o corpo de uma `Query`, recusando `SELECT ... INTO` e qualquer DML em CTE/corpo.
fn validate_set_expr(body: &SetExpr) -> Result<(), CoreError> {
    match body {
        SetExpr::Select(select) => {
            if select.into.is_some() {
                return Err(CoreError::InvalidArgument(
                    "Read-only policy rejects SELECT INTO because it creates a table.".to_string(),
                ));
            }
            Ok(())
        }
        SetExpr::Values(_) | SetExpr::Table(_) => Ok(()),
        SetExpr::Query(inner) => validate_query(inner),
        SetExpr::SetOperation { left, right, .. } => {
            validate_set_expr(left)?;
            validate_set_expr(right)
        }
        SetExpr::Insert(_) => Err(reject_write("INSERT")),
        SetExpr::Update(_) => Err(reject_write("UPDATE")),
        SetExpr::Delete(_) => Err(reject_write("DELETE")),
        SetExpr::Merge(_) => Err(reject_write("MERGE")),
    }
}

/// Erro padrão para escrita detectada dentro de `WITH` ou corpo de `Query`.
fn reject_write(kind: &str) -> CoreError {
    CoreError::InvalidArgument(format!(
        "Read-only policy rejected {kind} inside query or CTE."
    ))
}

/// Rótulo curto (primeira palavra) para mensagens de recusa.
fn statement_label(statement: &Statement) -> String {
    statement
        .to_string()
        .split_whitespace()
        .next()
        .unwrap_or("UNKNOWN")
        .to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_pure_read_only_statements() {
        let allowed = [
            "SELECT 1",
            "SELECT * FROM users WHERE id = 1;",
            "-- leading comment\nSELECT id, name FROM orders LIMIT 10",
            "WITH active AS (SELECT * FROM users WHERE active) SELECT count(*) FROM active",
            "SELECT id FROM a UNION ALL SELECT id FROM b",
            "VALUES (1, 'a'), (2, 'b')",
            "SHOW server_version",
            "SHOW search_path",
            "SHOW ALL",
            "EXPLAIN SELECT * FROM users",
            "EXPLAIN (FORMAT JSON, COSTS false) SELECT * FROM users",
            "SELECT \"delete\", 'drop table x' FROM users",
        ];

        for sql in allowed {
            assert!(validate(sql).is_ok(), "deveria permitir: {sql}");
        }
    }

    #[test]
    fn rejects_empty_multi_statement_and_unparseable_sql() {
        let rejected = [
            "",
            "   \n\t  ",
            "-- only a comment",
            "SELECT 1; SELECT 2",
            "SELECT 1; DROP TABLE users",
            "NOT VALID SQL AT ALL {{{",
            "SELEC 1",
        ];

        for sql in rejected {
            let error = validate(sql).expect_err(sql);
            assert!(matches!(error, CoreError::InvalidArgument(_)), "{error:?}");
        }
    }

    #[test]
    /// CONTRACT: IF-274
    fn rejects_writes_ddl_copy_procedures_locking_and_session_commands() {
        let rejected = [
            "INSERT INTO users (name) VALUES ('a')",
            "UPDATE users SET name = 'a'",
            "DELETE FROM users WHERE id = 1",
            "MERGE INTO target USING source ON target.id = source.id WHEN MATCHED THEN DELETE",
            "CREATE TABLE t (id int)",
            "ALTER TABLE users ADD COLUMN x text",
            "DROP TABLE users",
            "TRUNCATE TABLE users",
            "GRANT SELECT ON users TO nobody",
            "REVOKE SELECT ON users FROM nobody",
            "SELECT * INTO backup_users FROM users",
            "WITH d AS (DELETE FROM users RETURNING id) SELECT * FROM d",
            "WITH a AS (SELECT 1), b AS (INSERT INTO users VALUES (1)) SELECT * FROM a",
            "SELECT * FROM users FOR UPDATE",
            "SELECT * FROM users FOR SHARE",
            "SELECT * FROM users FOR NO KEY UPDATE",
            "SELECT * FROM users FOR KEY SHARE",
            "EXPLAIN ANALYZE SELECT 1",
            "EXPLAIN (ANALYZE) SELECT 1",
            "EXPLAIN (ANALYZE true) SELECT 1",
            "EXPLAIN (FORMAT JSON, analyze off) SELECT 1",
            "EXPLAIN DELETE FROM users",
            "COPY users TO STDOUT",
            "COPY users TO '/tmp/out.csv'",
            "COPY users FROM STDIN",
            "COPY users FROM PROGRAM 'id'",
            "CALL refresh_totals()",
            "DO $$ BEGIN PERFORM 1; END $$",
            "SET search_path TO public",
            "SET ROLE admin",
            "RESET ALL",
            "LOCK TABLE users IN ACCESS EXCLUSIVE MODE",
            "VACUUM users",
            "REINDEX TABLE users",
            "CLUSTER users",
            "PREPARE p AS SELECT 1",
            "EXECUTE p",
            "DEALLOCATE p",
            "DISCARD ALL",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
        ];

        for sql in rejected {
            let error = validate(sql).expect_err(&format!("deveria recusar: {sql}"));
            assert!(
                matches!(error, CoreError::InvalidArgument(_)),
                "{sql}: {error:?}"
            );
        }
    }
}

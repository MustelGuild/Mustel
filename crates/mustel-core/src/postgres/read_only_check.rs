//! Verificação de privilégios no `pg_catalog` para garantir usuário somente leitura no MCP.
//!
//! Segunda camada obrigatória do ciclo fechado somente leitura: mesmo que a allowlist sintática
//! deixe passar um `SELECT` com chamada a função administrativa ou de escrita, um role privilegiado
//! (superuser, `BYPASSRLS`, `CREATEDB`, `CREATE` em schema ou escrita em tabela/view) é recusado
//! antes de qualquer consulta do agente rodar.

use tokio_postgres::Client;

use crate::error::CoreError;
use crate::postgres::client::map_error;

/// SQL sugerido nas mensagens de erro para criar um usuário PostgreSQL somente leitura adequado.
pub const RECOMMENDED_ROLE_SQL: &str = "\
CREATE ROLE mustel_ro LOGIN PASSWORD '<strong-password>';
GRANT pg_read_all_data TO mustel_ro;
-- On PostgreSQL < 15, also run:
-- REVOKE CREATE ON SCHEMA public FROM PUBLIC;";

/// Papéis predefinidos do servidor que permitem escrita em disco, execução de comandos ou sinais.
const DANGEROUS_ROLES_QUERY: &str = "\
SELECT
    r.rolname::text,
    r.rolsuper,
    r.rolbypassrls,
    r.rolcreatedb,
    r.rolcreaterole,
    r.rolreplication,
    COALESCE((
        SELECT array_agg(pr.rolname::text ORDER BY pr.rolname)
        FROM pg_catalog.pg_roles pr
        WHERE pr.rolname IN (
            'pg_execute_server_program',
            'pg_write_server_files',
            'pg_signal_backend'
        )
          AND pg_catalog.pg_has_role(r.oid, pr.oid, 'MEMBER')
    ), ARRAY[]::text[]) AS dangerous_roles,
    COALESCE((
        SELECT array_agg(s.nspname ORDER BY s.nspname)
        FROM (
            SELECT n.nspname::text AS nspname
            FROM pg_catalog.pg_namespace n
            WHERE n.nspname NOT IN ('pg_catalog', 'information_schema')
              AND n.nspname NOT LIKE 'pg_toast%'
              AND n.nspname NOT LIKE 'pg_temp%'
              AND pg_catalog.has_schema_privilege(r.oid, n.oid, 'CREATE')
            ORDER BY n.nspname
            LIMIT 5
        ) s
    ), ARRAY[]::text[]) AS creatable_schemas,
    COALESCE((
        SELECT array_agg(w.rel ORDER BY w.rel)
        FROM (
            SELECT (n.nspname || '.' || c.relname)::text AS rel
            FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
              AND n.nspname NOT IN ('pg_catalog', 'information_schema')
              AND n.nspname NOT LIKE 'pg_toast%'
              AND n.nspname NOT LIKE 'pg_temp%'
              AND pg_catalog.has_table_privilege(
                  r.oid,
                  c.oid,
                  'INSERT, UPDATE, DELETE, TRUNCATE'
              )
            ORDER BY n.nspname, c.relname
            LIMIT 5
        ) w
    ), ARRAY[]::text[]) AS writable_relations
FROM pg_catalog.pg_roles r
WHERE r.rolname = current_user";

/// Retrato dos privilégios efetivos do `current_user` obtidos no `pg_catalog`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolePrivilegeSnapshot {
    /// Nome do usuário conectado (`current_user`).
    pub role: String,
    /// `rolsuper`: superuser pode ignorar qualquer restrição.
    pub is_superuser: bool,
    /// `rolbypassrls`: ignora Row-Level Security.
    pub bypass_rls: bool,
    /// `rolcreatedb`: pode criar bancos.
    pub can_create_db: bool,
    /// `rolcreaterole`: pode criar/alterar roles.
    pub can_create_role: bool,
    /// `rolreplication`: pode abrir replicação lógica/física.
    pub can_replicate: bool,
    /// Papéis perigosos predefinidos dos quais o usuário é membro.
    pub dangerous_roles: Vec<String>,
    /// Amostra (até 5) de schemas não-sistema onde o usuário tem `CREATE`.
    pub creatable_schemas: Vec<String>,
    /// Amostra (até 5) de relações onde o usuário tem `INSERT`/`UPDATE`/`DELETE`/`TRUNCATE`.
    pub writable_relations: Vec<String>,
}

/// Avalia se o retrato de privilégios atende à política estrita de somente leitura do MCP.
///
/// Reúne **todas** as violações numa única mensagem acionável, com dica específica para o
/// `CREATE` em `public` (comum em PostgreSQL < 15) e o SQL recomendado.
pub fn evaluate(snapshot: &RolePrivilegeSnapshot) -> Result<(), CoreError> {
    let mut violations: Vec<String> = Vec::new();

    if snapshot.is_superuser {
        violations.push("is SUPERUSER".to_string());
    }
    if snapshot.bypass_rls {
        violations.push("has BYPASSRLS".to_string());
    }
    if snapshot.can_create_db {
        violations.push("has CREATEDB".to_string());
    }
    if snapshot.can_create_role {
        violations.push("has CREATEROLE".to_string());
    }
    if snapshot.can_replicate {
        violations.push("has REPLICATION".to_string());
    }
    if !snapshot.dangerous_roles.is_empty() {
        violations.push(format!(
            "is a member of privileged role(s): {}",
            snapshot.dangerous_roles.join(", ")
        ));
    }
    if !snapshot.creatable_schemas.is_empty() {
        violations.push(format!(
            "has CREATE privilege on schema(s): {}",
            snapshot.creatable_schemas.join(", ")
        ));
    }
    if !snapshot.writable_relations.is_empty() {
        violations.push(format!(
            "has write privileges (INSERT/UPDATE/DELETE/TRUNCATE) on relation(s): {}",
            snapshot.writable_relations.join(", ")
        ));
    }

    if violations.is_empty() {
        return Ok(());
    }

    let mut message = format!(
        "MCP requires a strictly read-only PostgreSQL role, but role '{}' is not eligible:\n- {}",
        snapshot.role,
        violations.join("\n- ")
    );

    if snapshot
        .creatable_schemas
        .iter()
        .any(|schema| schema == "public")
    {
        message.push_str(
            "\n\nHint (PostgreSQL < 15 grants CREATE on 'public' to PUBLIC by default):\n\
             REVOKE CREATE ON SCHEMA public FROM PUBLIC;",
        );
    }

    message.push_str(&format!("\n\nRecommended setup:\n{RECOMMENDED_ROLE_SQL}"));

    Err(CoreError::InvalidState(message))
}

/// Consulta o `pg_catalog` em uma única ida ao servidor e valida que o usuário é somente leitura.
///
/// Em caso de sucesso, devolve o nome do `current_user` validado.
pub async fn verify(client: &Client) -> Result<String, CoreError> {
    let row = client
        .query_one(DANGEROUS_ROLES_QUERY, &[])
        .await
        .map_err(map_error)?;

    let snapshot = RolePrivilegeSnapshot {
        role: row.get(0),
        is_superuser: row.get(1),
        bypass_rls: row.get(2),
        can_create_db: row.get(3),
        can_create_role: row.get(4),
        can_replicate: row.get(5),
        dangerous_roles: row.get(6),
        creatable_schemas: row.get(7),
        writable_relations: row.get(8),
    };

    evaluate(&snapshot)?;
    Ok(snapshot.role)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean_role() -> RolePrivilegeSnapshot {
        RolePrivilegeSnapshot {
            role: "mustel_ro".to_string(),
            is_superuser: false,
            bypass_rls: false,
            can_create_db: false,
            can_create_role: false,
            can_replicate: false,
            dangerous_roles: Vec::new(),
            creatable_schemas: Vec::new(),
            writable_relations: Vec::new(),
        }
    }

    #[test]
    fn a_clean_read_only_role_passes() {
        assert!(evaluate(&clean_role()).is_ok());
    }

    #[test]
    /// CONTRACT: IF-275
    fn every_role_attribute_violation_is_rejected_with_guidance() {
        let cases: [(&str, fn(&mut RolePrivilegeSnapshot)); 5] = [
            ("SUPERUSER", |s| s.is_superuser = true),
            ("BYPASSRLS", |s| s.bypass_rls = true),
            ("CREATEDB", |s| s.can_create_db = true),
            ("CREATEROLE", |s| s.can_create_role = true),
            ("REPLICATION", |s| s.can_replicate = true),
        ];

        for (label, mutate) in cases {
            let mut snapshot = clean_role();
            mutate(&mut snapshot);
            let error = evaluate(&snapshot).expect_err(label);
            let text = error.to_string();
            assert!(matches!(error, CoreError::InvalidState(_)), "{error:?}");
            assert!(text.contains(label), "{text}");
            assert!(text.contains("GRANT pg_read_all_data"), "{text}");
        }
    }

    #[test]
    fn dangerous_role_membership_is_rejected() {
        let snapshot = RolePrivilegeSnapshot {
            dangerous_roles: vec![
                "pg_execute_server_program".to_string(),
                "pg_write_server_files".to_string(),
            ],
            ..clean_role()
        };
        let text = evaluate(&snapshot).expect_err("recusa").to_string();
        assert!(text.contains("pg_execute_server_program"), "{text}");
        assert!(text.contains("pg_write_server_files"), "{text}");
    }

    #[test]
    fn create_on_public_adds_specific_revoke_hint() {
        let snapshot = RolePrivilegeSnapshot {
            creatable_schemas: vec!["public".to_string()],
            ..clean_role()
        };
        let text = evaluate(&snapshot).expect_err("recusa").to_string();
        assert!(
            text.contains("CREATE privilege on schema(s): public"),
            "{text}"
        );
        assert!(
            text.contains("REVOKE CREATE ON SCHEMA public FROM PUBLIC;"),
            "{text}"
        );
    }

    #[test]
    fn create_on_other_schema_omits_public_hint() {
        let snapshot = RolePrivilegeSnapshot {
            creatable_schemas: vec!["analytics".to_string()],
            ..clean_role()
        };
        let text = evaluate(&snapshot).expect_err("recusa").to_string();
        assert!(text.contains("analytics"), "{text}");
        assert!(
            !text.contains("Hint (PostgreSQL < 15"),
            "não deve incluir dica específica do schema public: {text}"
        );
    }

    #[test]
    fn writable_relations_are_listed_and_rejected() {
        let snapshot = RolePrivilegeSnapshot {
            writable_relations: vec!["public.orders".to_string()],
            ..clean_role()
        };
        let text = evaluate(&snapshot).expect_err("recusa").to_string();
        assert!(text.contains("public.orders"), "{text}");
        assert!(text.contains("INSERT/UPDATE/DELETE/TRUNCATE"), "{text}");
    }
}

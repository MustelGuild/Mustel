//! Leitura do **esquema** de um banco, para o autocomplete da GUI.
//!
//! Uma passada no catálogo do Postgres devolve o que a janela precisa para sugerir nomes: tabelas,
//! views, colunas (com tipo) e funções (com assinatura). Nada de UI, nada de DDL — o `CREATE` é
//! problema do `pg_dump`, não deste módulo.
//!
//! Quem decide **qual** banco ler é o frontend: o caso de uso recebe um cliente já conectado, como os
//! outros casos de uso recebem a conexão resolvida.

use crate::error::CoreError;
use crate::postgres::client::map_error;

/// O que existe em um banco, para efeito de sugestão.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    /// Tabelas, views, materializadas e particionadas, na ordem do catálogo.
    pub tables: Vec<Table>,
    /// Funções e procedures, **uma entrada por nome** (sobrecargas agrupadas).
    pub functions: Vec<Function>,
}

/// Tipo de relação do catálogo (`pg_class.relkind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationKind {
    /// Tabela comum (`r`).
    Table,
    /// View (`v`).
    View,
    /// View materializada (`m`).
    MaterializedView,
    /// Tabela particionada (`p`).
    Partitioned,
}

impl RelationKind {
    /// Traduz o `relkind` de uma letra; `None` para o que não interessa ao autocomplete.
    fn from_relkind(kind: &str) -> Option<Self> {
        match kind {
            "r" => Some(Self::Table),
            "v" => Some(Self::View),
            "m" => Some(Self::MaterializedView),
            "p" => Some(Self::Partitioned),
            _ => None,
        }
    }
}

/// Uma relação (tabela ou view) com as colunas dela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Schema (`public`, `vendas`, ...).
    pub schema: String,
    /// Nome da relação.
    pub name: String,
    /// Tipo da relação.
    pub kind: RelationKind,
    /// Colunas, na ordem de `attnum`.
    pub columns: Vec<Column>,
}

/// Uma coluna com o tipo como o Postgres o escreve (`text`, `numeric(10,2)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Nome da coluna.
    pub name: String,
    /// Tipo formatado por `format_type`.
    pub type_name: String,
}

/// Uma função, com as assinaturas agrupadas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Schema da função.
    pub schema: String,
    /// Nome da função.
    pub name: String,
    /// Assinaturas distintas, na forma `text, integer`. `None` quando não há argumentos.
    ///
    /// Sobrecargas viram uma lista separada por ` | `; a partir de três, o resto é resumido em `…`
    /// para a descrição não virar um parágrafo.
    pub arguments: Option<String>,
}

/// Quantas assinaturas distintas cabem na descrição antes de resumir.
const MAX_SIGNATURES: usize = 3;

/// Lê o esquema do banco ao qual `client` está conectado.
///
/// Duas consultas: relações+colunas numa passada, e funções com assinatura. Nenhuma delas olha
/// `pg_catalog`/`information_schema` do próprio sistema — o que se pode ver já é filtrado pelas
/// permissões do usuário conectado.
pub async fn load(client: &tokio_postgres::Client) -> Result<Schema, CoreError> {
    let relation_rows = client
        .query(
            "SELECT n.nspname, c.relname, c.relkind::text, a.attname, \
                    format_type(a.atttypid, a.atttypmod) \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attribute a \
                    ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
             WHERE c.relkind IN ('r','v','m','p') \
               AND n.nspname NOT IN ('pg_catalog','information_schema') \
             ORDER BY n.nspname, c.relname, a.attnum",
            &[],
        )
        .await
        .map_err(map_error)?;

    let mut tables: Vec<Table> = Vec::new();
    for row in relation_rows {
        let schema_name: String = row.get(0);
        let table_name: String = row.get(1);
        let relkind: String = row.get(2);
        let Some(kind) = RelationKind::from_relkind(&relkind) else {
            continue;
        };

        // As linhas vêm ordenadas por schema/nome: a tabela corrente é a última da lista.
        if tables
            .last()
            .is_none_or(|last| last.schema != schema_name || last.name != table_name)
        {
            tables.push(Table {
                schema: schema_name,
                name: table_name,
                kind,
                columns: Vec::new(),
            });
        }

        // O `LEFT JOIN` produz uma linha sem coluna para relação sem atributos utilizáveis.
        let column_name: Option<String> = row.get(3);
        let type_name: Option<String> = row.get(4);
        if let (Some(name), Some(type_name)) = (column_name, type_name)
            && let Some(table) = tables.last_mut()
        {
            table.columns.push(Column { name, type_name });
        }
    }

    let function_rows = client
        .query(
            "SELECT n.nspname, p.proname, pg_get_function_arguments(p.oid) \
             FROM pg_catalog.pg_proc p \
             JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname NOT IN ('pg_catalog','information_schema') \
             ORDER BY 1, 2",
            &[],
        )
        .await
        .map_err(map_error)?;

    let mut functions: Vec<Function> = Vec::new();
    let mut signatures: Vec<Vec<String>> = Vec::new();
    for row in function_rows {
        let schema_name: String = row.get(0);
        let function_name: String = row.get(1);
        let arguments: String = row.get(2);

        if functions
            .last()
            .is_none_or(|last| last.schema != schema_name || last.name != function_name)
        {
            functions.push(Function {
                schema: schema_name,
                name: function_name,
                arguments: None,
            });
            signatures.push(Vec::new());
        }

        // Sobrecarga: a mesma função aparece uma vez por assinatura.
        if let Some(list) = signatures.last_mut()
            && !arguments.trim().is_empty()
            && !list.contains(&arguments)
        {
            list.push(arguments);
        }
    }

    for (function, list) in functions.iter_mut().zip(signatures) {
        function.arguments = summarize_signatures(&list);
    }

    Ok(Schema { tables, functions })
}

/// Resume as assinaturas para a descrição do item de autocomplete.
fn summarize_signatures(signatures: &[String]) -> Option<String> {
    if signatures.is_empty() {
        return None;
    }

    let mut text = signatures
        .iter()
        .take(MAX_SIGNATURES)
        .cloned()
        .collect::<Vec<_>>()
        .join(" | ");

    if signatures.len() > MAX_SIGNATURES {
        text.push_str(" | …");
    }

    Some(text)
}

/// Resumo leve de uma relação para a listagem inicial de schema do MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationSummary {
    /// Schema (`public`, `vendas`, ...).
    pub schema: String,
    /// Nome da relação.
    pub name: String,
    /// Tipo da relação (`r`, `v`, `m`, `p`).
    pub kind: RelationKind,
}

/// Coluna compacta com indicação de chave primária (`*`) e obrigatoriedade (`!`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactColumn {
    /// Nome da coluna.
    pub name: String,
    /// Tipo formatado por `format_type`.
    pub type_name: String,
    /// Faz parte da chave primária?
    pub is_pk: bool,
    /// Possui restrição `NOT NULL`?
    pub not_null: bool,
}

impl CompactColumn {
    /// Representação compacta para agentes: `"id:bigint*"`, `"status:text!"` ou `"note:text"`.
    pub fn compact(&self) -> String {
        let marker = if self.is_pk {
            "*"
        } else if self.not_null {
            "!"
        } else {
            ""
        };
        format!("{}:{}{marker}", self.name, self.type_name)
    }
}

/// Referência de chave estrangeira de uma coluna para outra relação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKeyRef {
    /// Coluna de origem.
    pub column: String,
    /// Schema de destino.
    pub target_schema: String,
    /// Tabela de destino.
    pub target_table: String,
    /// Coluna de destino.
    pub target_column: String,
}

impl ForeignKeyRef {
    /// Representação compacta para agentes: `"customer_id->public.customers.id"`.
    pub fn compact(&self) -> String {
        format!(
            "{}->{}.{}.{}",
            self.column, self.target_schema, self.target_table, self.target_column
        )
    }
}

/// Detalhe enxuto de uma relação específica (colunas compactas e chaves estrangeiras).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDetail {
    /// Schema da relação.
    pub schema: String,
    /// Nome da relação.
    pub name: String,
    /// Tipo da relação.
    pub kind: RelationKind,
    /// Colunas, na ordem de `attnum`.
    pub columns: Vec<CompactColumn>,
    /// Chaves estrangeiras de saída.
    pub foreign_keys: Vec<ForeignKeyRef>,
}

/// Separa uma referência de tabela (`"orders"` ou `"public.orders"`) em `(schema, nome)`.
pub fn parse_table_ref(raw: &str) -> (Option<String>, String) {
    let trimmed = raw.trim();
    match trimmed.split_once('.') {
        Some((schema, table)) => {
            let schema = schema.trim();
            let table = table.trim();
            if schema.is_empty() {
                (None, table.to_string())
            } else {
                (Some(schema.to_string()), table.to_string())
            }
        }
        None => (None, trimmed.to_string()),
    }
}

/// Lista relações do banco filtradas opcionalmente por schema exato (case-insensitive) e substring
/// no nome, sem carregar colunas nem funções.
pub async fn list_relations(
    client: &tokio_postgres::Client,
    schema_filter: Option<&str>,
    name_filter: Option<&str>,
) -> Result<Vec<RelationSummary>, CoreError> {
    let schema_filter = schema_filter
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let name_filter = name_filter.map(str::trim).filter(|value| !value.is_empty());

    let rows = client
        .query(
            "SELECT n.nspname::text, c.relname::text, c.relkind::text \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'v', 'm', 'p') \
               AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
               AND n.nspname NOT LIKE 'pg_toast%' \
               AND n.nspname NOT LIKE 'pg_temp%' \
               AND ($1::text IS NULL OR lower(n.nspname) = lower($1)) \
               AND ($2::text IS NULL OR strpos(lower(c.relname), lower($2)) > 0) \
             ORDER BY n.nspname, c.relname",
            &[&schema_filter, &name_filter],
        )
        .await
        .map_err(map_error)?;

    let mut relations = Vec::with_capacity(rows.len());
    for row in rows {
        let schema: String = row.get(0);
        let name: String = row.get(1);
        let relkind: String = row.get(2);
        if let Some(kind) = RelationKind::from_relkind(&relkind) {
            relations.push(RelationSummary { schema, name, kind });
        }
    }

    Ok(relations)
}

/// Carrega colunas (com PK e `NOT NULL`) e FKs **somente** para as relações informadas.
///
/// Cada item de `targets` vem de [`parse_table_ref`]: `(Some(schema), nome)` casa de forma
/// qualificada; `(None, nome)` casa pelo nome da relação em qualquer schema não-sistema.
pub async fn load_table_details(
    client: &tokio_postgres::Client,
    targets: &[(Option<String>, String)],
) -> Result<Vec<TableDetail>, CoreError> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }

    let mut qualified = Vec::new();
    let mut unqualified = Vec::new();
    for (schema, name) in targets {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        match schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(schema) => qualified.push(format!("{schema}.{trimmed}")),
            None => unqualified.push(trimmed.to_string()),
        }
    }

    if qualified.is_empty() && unqualified.is_empty() {
        return Ok(Vec::new());
    }

    let rows = client
        .query(
            "SELECT \
                 n.nspname::text, \
                 c.relname::text, \
                 c.relkind::text, \
                 a.attname::text, \
                 format_type(a.atttypid, a.atttypmod), \
                 a.attnotnull, \
                 EXISTS ( \
                     SELECT 1 \
                     FROM pg_catalog.pg_index i \
                     WHERE i.indrelid = c.oid \
                       AND i.indisprimary \
                       AND a.attnum = ANY(i.indkey) \
                 ) AS is_pk \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attribute a \
                    ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
             WHERE c.relkind IN ('r', 'v', 'm', 'p') \
               AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
               AND n.nspname NOT LIKE 'pg_toast%' \
               AND n.nspname NOT LIKE 'pg_temp%' \
               AND ( \
                   (n.nspname || '.' || c.relname) = ANY($1::text[]) \
                   OR c.relname = ANY($2::text[]) \
               ) \
             ORDER BY n.nspname, c.relname, a.attnum",
            &[&qualified, &unqualified],
        )
        .await
        .map_err(map_error)?;

    let mut details: Vec<TableDetail> = Vec::new();
    for row in rows {
        let schema_name: String = row.get(0);
        let table_name: String = row.get(1);
        let relkind: String = row.get(2);
        let Some(kind) = RelationKind::from_relkind(&relkind) else {
            continue;
        };

        if details
            .last()
            .is_none_or(|last| last.schema != schema_name || last.name != table_name)
        {
            details.push(TableDetail {
                schema: schema_name,
                name: table_name,
                kind,
                columns: Vec::new(),
                foreign_keys: Vec::new(),
            });
        }

        let col_name: Option<String> = row.get(3);
        let type_name: Option<String> = row.get(4);
        if let (Some(name), Some(type_name)) = (col_name, type_name)
            && let Some(detail) = details.last_mut()
        {
            detail.columns.push(CompactColumn {
                name,
                type_name,
                not_null: row.get(5),
                is_pk: row.get(6),
            });
        }
    }

    if details.is_empty() {
        return Ok(details);
    }

    let fk_rows = client
        .query(
            "SELECT \
                 n.nspname::text, \
                 c.relname::text, \
                 src.attname::text, \
                 fn.nspname::text, \
                 fc.relname::text, \
                 dst.attname::text \
             FROM pg_catalog.pg_constraint con \
             JOIN pg_catalog.pg_class c ON c.oid = con.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_class fc ON fc.oid = con.confrelid \
             JOIN pg_catalog.pg_namespace fn ON fn.oid = fc.relnamespace \
             JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY \
                  AS k(src_att, dst_att, ord) ON true \
             JOIN pg_catalog.pg_attribute src \
                  ON src.attrelid = con.conrelid AND src.attnum = k.src_att \
             JOIN pg_catalog.pg_attribute dst \
                  ON dst.attrelid = con.confrelid AND dst.attnum = k.dst_att \
             WHERE con.contype = 'f' \
               AND ( \
                   (n.nspname || '.' || c.relname) = ANY($1::text[]) \
                   OR c.relname = ANY($2::text[]) \
               ) \
             ORDER BY n.nspname, c.relname, con.conname, k.ord",
            &[&qualified, &unqualified],
        )
        .await
        .map_err(map_error)?;

    for row in fk_rows {
        let schema_name: String = row.get(0);
        let table_name: String = row.get(1);
        if let Some(detail) = details
            .iter_mut()
            .find(|item| item.schema == schema_name && item.name == table_name)
        {
            detail.foreign_keys.push(ForeignKeyRef {
                column: row.get(2),
                target_schema: row.get(3),
                target_table: row.get(4),
                target_column: row.get(5),
            });
        }
    }

    Ok(details)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relkind_translates_only_what_the_autocomplete_needs() {
        assert_eq!(RelationKind::from_relkind("r"), Some(RelationKind::Table));
        assert_eq!(RelationKind::from_relkind("v"), Some(RelationKind::View));
        assert_eq!(
            RelationKind::from_relkind("m"),
            Some(RelationKind::MaterializedView)
        );
        assert_eq!(
            RelationKind::from_relkind("p"),
            Some(RelationKind::Partitioned)
        );
        assert_eq!(
            RelationKind::from_relkind("i"),
            None,
            "índice não sugere nada"
        );
    }

    #[test]
    fn a_single_signature_shows_as_is() {
        let signatures = vec!["text, integer".to_string()];
        assert_eq!(
            summarize_signatures(&signatures),
            Some("text, integer".to_string())
        );
    }

    #[test]
    fn overloads_are_listed_up_to_the_cap() {
        let signatures: Vec<String> = (0..5).map(|index| format!("arg{index}")).collect();
        let summary = summarize_signatures(&signatures).expect("tem assinatura");
        assert_eq!(summary, "arg0 | arg1 | arg2 | …");
    }

    #[test]
    fn a_function_without_arguments_has_none() {
        assert_eq!(summarize_signatures(&[]), None);
    }

    #[test]
    fn compact_column_and_foreign_key_format_match_mcp_convention() {
        let pk = CompactColumn {
            name: "id".to_string(),
            type_name: "bigint".to_string(),
            is_pk: true,
            not_null: true,
        };
        let req = CompactColumn {
            name: "status".to_string(),
            type_name: "text".to_string(),
            is_pk: false,
            not_null: true,
        };
        let opt = CompactColumn {
            name: "note".to_string(),
            type_name: "text".to_string(),
            is_pk: false,
            not_null: false,
        };
        assert_eq!(pk.compact(), "id:bigint*");
        assert_eq!(req.compact(), "status:text!");
        assert_eq!(opt.compact(), "note:text");

        let fk = ForeignKeyRef {
            column: "customer_id".to_string(),
            target_schema: "public".to_string(),
            target_table: "customers".to_string(),
            target_column: "id".to_string(),
        };
        assert_eq!(fk.compact(), "customer_id->public.customers.id");
    }

    #[test]
    fn parse_table_ref_handles_qualified_and_plain_names() {
        assert_eq!(parse_table_ref("orders"), (None, "orders".to_string()));
        assert_eq!(
            parse_table_ref(" public . orders "),
            (Some("public".to_string()), "orders".to_string())
        );
        assert_eq!(parse_table_ref(".orders"), (None, "orders".to_string()));
    }
}

//! Exact legacy auth schema additions after the initial CREATE block.
//! Metadata only: no reads or writes of existing credential/token/user rows,
//! no owner bootstrap, grant construction, activation or database opening.
use super::{compatible_exists, require_isolated, AuthBaseSchemaError, Object, OBJECTS};
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AuthAdditiveSchemaOutcome {
    pub(crate) columns_added: usize,
    pub(crate) index_created: bool,
}

struct Column {
    table: &'static str,
    name: &'static str,
    kind: &'static str,
    not_null: i64,
    default: Option<&'static str>,
    ddl: &'static str,
}

const COLUMNS: &[Column] = &[
    Column {
        table: "users",
        name: "auth_kind",
        kind: "TEXT",
        not_null: 1,
        default: Some("'password'"),
        ddl: "ALTER TABLE main.users ADD COLUMN auth_kind TEXT NOT NULL DEFAULT 'password'",
    },
    Column {
        table: "api_tokens",
        name: "kind",
        kind: "TEXT",
        not_null: 1,
        default: Some("'personal'"),
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN kind TEXT NOT NULL DEFAULT 'personal'",
    },
    Column {
        table: "api_tokens",
        name: "token_type",
        kind: "TEXT",
        not_null: 1,
        default: Some("'access'"),
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN token_type TEXT NOT NULL DEFAULT 'access'",
    },
    Column {
        table: "api_tokens",
        name: "expires_at",
        kind: "REAL",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN expires_at REAL",
    },
    Column {
        table: "api_tokens",
        name: "oauth_client_id",
        kind: "TEXT",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN oauth_client_id TEXT",
    },
    Column {
        table: "api_tokens",
        name: "scope",
        kind: "TEXT",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN scope TEXT",
    },
    Column {
        table: "api_tokens",
        name: "account_refs",
        kind: "TEXT",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN account_refs TEXT",
    },
    Column {
        table: "api_tokens",
        name: "mandate_id",
        kind: "TEXT",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN mandate_id TEXT",
    },
    Column {
        table: "api_tokens",
        name: "hidden_chats",
        kind: "TEXT",
        not_null: 0,
        default: None,
        ddl: "ALTER TABLE main.api_tokens ADD COLUMN hidden_chats TEXT",
    },
];
const MANDATE_INDEX:Object=Object{
    name:"api_tokens_task_mandate_idx",kind:"index",table:"api_tokens",
    ddl:"CREATE UNIQUE INDEX IF NOT EXISTS main.api_tokens_task_mandate_idx ON api_tokens(mandate_id) WHERE kind='task_mandate' AND mandate_id IS NOT NULL",
};

fn require_base(db: &Connection) -> Result<(), AuthBaseSchemaError> {
    for object in OBJECTS {
        if !compatible_exists(db, object)? {
            return Err(AuthBaseSchemaError::IncompatibleObject(object.name));
        }
    }
    Ok(())
}

fn column_exists(db: &Connection, column: &Column) -> Result<bool, AuthBaseSchemaError> {
    let facts: Option<(String, String, i64, Option<String>, i64, i64)> = db
        .query_row(
            r#"SELECT name,type,"notnull",dflt_value,pk,hidden
          FROM pragma_table_xinfo(?1,'main') WHERE name=?2 COLLATE NOCASE"#,
            [column.table, column.name],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    match facts {
        None => Ok(false),
        Some((name, kind, nn, default, 0, 0))
            if name == column.name
                && kind.eq_ignore_ascii_case(column.kind)
                && nn == column.not_null
                && default.as_deref() == column.default =>
        {
            Ok(true)
        }
        _ => Err(AuthBaseSchemaError::IncompatibleObject(column.table)),
    }
}

pub(super) struct AdditivePlan {
    columns: Vec<bool>,
    index: bool,
}

pub(super) fn preflight(db: &Connection) -> Result<AdditivePlan, AuthBaseSchemaError> {
    require_base(db)?;
    let columns = COLUMNS
        .iter()
        .map(|column| column_exists(db, column))
        .collect::<Result<Vec<_>, _>>()?;
    let index = compatible_exists(db, &MANDATE_INDEX)?;
    Ok(AdditivePlan { columns, index })
}

pub(super) fn apply(
    db: &Connection,
    plan: AdditivePlan,
) -> Result<AuthAdditiveSchemaOutcome, AuthBaseSchemaError> {
    let AdditivePlan { columns, index } = plan;
    let mut result = AuthAdditiveSchemaOutcome {
        columns_added: 0,
        index_created: false,
    };
    for (column, exists) in COLUMNS.iter().zip(columns) {
        if !exists {
            db.execute_batch(column.ddl)?;
            result.columns_added += 1;
        }
        if !column_exists(db, column)? {
            return Err(AuthBaseSchemaError::IncompatibleObject(column.table));
        }
    }
    if !index {
        db.execute_batch(MANDATE_INDEX.ddl)?;
        result.index_created = true;
    }
    require_base(db)?;
    if !compatible_exists(db, &MANDATE_INDEX)? {
        return Err(AuthBaseSchemaError::IncompatibleObject(MANDATE_INDEX.name));
    }
    Ok(result)
}

/// Stage exactly the fixed legacy additions in order on the caller transaction.
/// Preflight requires the already-created compatible base, every present
/// column and any existing index definition. No data repair or other changes.
pub(crate) fn stage_auth_additive_schema(
    tx: &mut Transaction<'_>,
) -> Result<AuthAdditiveSchemaOutcome, AuthBaseSchemaError> {
    require_isolated(tx)?;
    let plan = preflight(tx)?;
    let phase = tx.savepoint()?;
    let result = apply(&phase, plan)?;
    phase.commit()?;
    Ok(result)
}

#[cfg(test)]
#[path = "auth_additive_schema_migration_tests.rs"]
mod tests;

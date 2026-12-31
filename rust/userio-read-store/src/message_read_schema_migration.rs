//! Private, post-base migration for ordinary message read schema only.
//! A future existing writable initializer must own the connection. No path,
//! production opening, data backfill, provider, send or authorization logic.
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum MessageReadSchemaError {
    IncompatibleTable,
    IncompatibleColumn(&'static str),
    IncompatibleIndex,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MessageReadSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct MessageReadSchemaOutcome {
    pub(crate) added_columns: usize,
    pub(crate) index_created: bool,
}

// Fixed existing legacy DDL. Keep the unrelated outbox/delivery columns out
// of this ordinary read schema phase. Only the main table may be touched.
type ReadColumnSpec = (
    &'static str,
    &'static str,
    i64,
    Option<&'static str>,
    &'static str,
);
const READ_COLUMNS: &[ReadColumnSpec] = &[
    (
        "direction",
        "TEXT",
        1,
        Some("'incoming'"),
        "ALTER TABLE main.messages ADD COLUMN direction TEXT NOT NULL DEFAULT 'incoming'",
    ),
    (
        "sender_is_bot",
        "INTEGER",
        1,
        Some("0"),
        "ALTER TABLE main.messages ADD COLUMN sender_is_bot INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "provider_read",
        "INTEGER",
        0,
        None,
        "ALTER TABLE main.messages ADD COLUMN provider_read INTEGER",
    ),
    (
        "deleted_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.messages ADD COLUMN deleted_at REAL",
    ),
];

const INDEX_NAME: &str = "messages_unread_conversation_idx";
const CREATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.messages_unread_conversation_idx ON messages(user_id,conversation_id,deleted_at,seen_at)";
const INDEX_COLUMNS: &[&str] = &["user_id", "conversation_id", "deleted_at", "seen_at"];

struct ColumnShape {
    ty: String,
    not_null: i64,
    default: Option<String>,
    pk: i64,
    hidden: i64,
}

fn column(db: &Connection, name: &str) -> rusqlite::Result<Option<ColumnShape>> {
    db.query_row(
        r#"SELECT type,"notnull",dflt_value,pk,hidden
            FROM pragma_table_xinfo('messages','main') WHERE name=?1 COLLATE BINARY"#,
        [name],
        |row| {
            Ok(ColumnShape {
                ty: row.get(0)?,
                not_null: row.get(1)?,
                default: row.get(2)?,
                pk: row.get(3)?,
                hidden: row.get(4)?,
            })
        },
    )
    .optional()
}

fn base_shape(db: &Connection) -> Result<(), MessageReadSchemaError> {
    use MessageReadSchemaError::*;
    let (main_table, temp_shadow): (bool, bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('messages')
              WHERE schema='main' AND type='table' AND wr=0 AND name='messages' COLLATE BINARY),
                EXISTS(SELECT 1 FROM pragma_table_list('messages') WHERE schema='temp')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (pk_members, rowid_shadow, explicit_collation): (i64,bool,bool) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo('messages','main') WHERE pk>0),
                EXISTS(SELECT 1 FROM pragma_table_xinfo('messages','main') WHERE name='rowid' COLLATE NOCASE),
                EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
                  AND name='messages' COLLATE BINARY
                  AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    )?;
    if !main_table || temp_shadow || pk_members != 3 || rowid_shadow || explicit_collation {
        return Err(IncompatibleTable);
    }
    // Existing legacy base identity/ordinary message fields, not part of this
    // ALTER phase. Unexpected or missing base structure needs prior repair.
    for (name, ty, nn, pk) in [
        ("user_id", "TEXT", 1, 1),
        ("source", "TEXT", 1, 2),
        ("message_id", "TEXT", 1, 3),
        ("conversation_id", "TEXT", 1, 0),
        ("sender", "TEXT", 1, 0),
        ("body", "TEXT", 1, 0),
        ("received_at", "REAL", 1, 0),
        ("seen_at", "REAL", 0, 0),
    ] {
        let facts = column(db, name)?.ok_or(IncompatibleColumn(name))?;
        if !facts.ty.trim().eq_ignore_ascii_case(ty)
            || (facts.not_null, facts.pk, facts.hidden) != (nn, pk, 0)
        {
            return Err(IncompatibleColumn(name));
        }
    }
    Ok(())
}

fn ensure_read_column(
    db: &Connection,
    spec: ReadColumnSpec,
) -> Result<bool, MessageReadSchemaError> {
    let (name, ty, nn, default, ddl) = spec;
    let added = column(db, name)?.is_none();
    if added {
        db.execute_batch(ddl)?;
    }
    let facts = column(db, name)?.ok_or(MessageReadSchemaError::IncompatibleColumn(name))?;
    if !facts.ty.trim().eq_ignore_ascii_case(ty)
        || (facts.not_null, facts.pk, facts.hidden) != (nn, 0, 0)
        || facts.default.as_deref() != default
    {
        return Err(MessageReadSchemaError::IncompatibleColumn(name));
    }
    Ok(added)
}

fn ensure_unread_index(db: &Connection) -> Result<bool, MessageReadSchemaError> {
    let already_present: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE AND type='index')",
        [INDEX_NAME], |r| r.get(0),
    )?;
    if !already_present {
        db.execute_batch(CREATE_INDEX)?;
    }
    let index: Option<(i64, String, i64)> = db
        .query_row(
            r#"SELECT "unique",origin,partial FROM pragma_index_list('messages','main')
            WHERE name=?1 COLLATE BINARY"#,
            [INDEX_NAME],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if index
        .as_ref()
        .map(|(unique, origin, partial)| (*unique, origin.as_str(), *partial))
        != Some((0, "c", 0))
    {
        return Err(MessageReadSchemaError::IncompatibleIndex);
    }
    let mut statement = db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let rows = statement
        .query_map([INDEX_NAME], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() != INDEX_COLUMNS.len()
        || rows
            .iter()
            .zip(INDEX_COLUMNS)
            .any(|((name, desc, coll), expected)| {
                name.as_deref() != Some(*expected)
                    || *desc != 0
                    || coll.as_deref() != Some("BINARY")
            })
    {
        return Err(MessageReadSchemaError::IncompatibleIndex);
    }
    Ok(!already_present)
}

/// One atomic isolated phase. Any incompatible existing field/index, failed
/// DDL or commit rolls back additions. Current exact schema changes nothing.
pub(crate) fn migrate_existing_message_read_schema(
    connection: &mut Connection,
) -> Result<MessageReadSchemaOutcome, MessageReadSchemaError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let added_columns = stage_message_read_columns(&transaction)?;
    let index_created = stage_message_unread_index(&transaction)?;
    transaction.commit()?;
    Ok(MessageReadSchemaOutcome {
        added_columns,
        index_created,
    })
}

/// Existing four fixed DDLs; the separate legacy outbox field belongs
/// between these columns and the unread index in the enclosing constructor.
pub(crate) fn stage_message_read_columns(
    transaction: &Transaction<'_>,
) -> Result<usize, MessageReadSchemaError> {
    base_shape(transaction)?;
    let mut added_columns = 0;
    for &spec in READ_COLUMNS {
        if ensure_read_column(transaction, spec)? {
            added_columns += 1;
        }
    }
    Ok(added_columns)
}

pub(crate) fn stage_message_unread_index(
    transaction: &Transaction<'_>,
) -> Result<bool, MessageReadSchemaError> {
    ensure_unread_index(transaction)
}

// Separate earlier _data_schema metadata phase; no later read-column/index migration.
#[path = "message_history_metadata_migration.rs"]
#[allow(dead_code)]
pub(crate) mod history_metadata;

#[cfg(test)]
#[path = "message_read_schema_migration_tests.rs"]
mod tests;

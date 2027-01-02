//! Fixed legacy post-base message receipt column only. No receipt operations,
//! values, delivery semantics, data writes, DB opening or admission.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum MessageReceiptSchemaError {
    NotIsolatedTransaction,
    IncompatibleMessages,
    IncompatibleColumn(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MessageReceiptSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const ADD_RECEIPT: &str =
    "ALTER TABLE main.messages ADD COLUMN outbox_receipt TEXT NOT NULL DEFAULT ''";

type ColumnShape = (String, i64, Option<String>, i64, i64);
type ExpectedShape = (&'static str, &'static str, i64, Option<&'static str>, i64);
const BASE: &[ExpectedShape] = &[
    ("user_id", "TEXT", 1, None, 1),
    ("source", "TEXT", 1, None, 2),
    ("message_id", "TEXT", 1, None, 3),
    ("conversation_id", "TEXT", 1, None, 0),
    ("sender", "TEXT", 1, None, 0),
    ("body", "TEXT", 1, None, 0),
    ("direction", "TEXT", 1, Some("'incoming'"), 0),
    ("received_at", "REAL", 1, None, 0),
    ("seen_at", "REAL", 0, None, 0),
    ("sender_is_bot", "INTEGER", 1, Some("0"), 0),
    ("edited_at", "REAL", 0, None, 0),
    ("provider_reply_to", "TEXT", 1, Some("''"), 0),
    ("provider_thread_id", "TEXT", 1, Some("''"), 0),
    ("provider_read", "INTEGER", 0, None, 0),
    ("deleted_at", "REAL", 0, None, 0),
];
const RECEIPT: ExpectedShape = ("outbox_receipt", "TEXT", 1, Some("''"), 0);

fn column(db: &Connection, name: &str) -> rusqlite::Result<Option<ColumnShape>> {
    db.query_row(
        r#"SELECT type,"notnull",dflt_value,pk,hidden
          FROM pragma_table_xinfo('messages','main') WHERE name=?1 COLLATE BINARY"#,
        [name],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()
}

fn validate(
    db: &Connection,
    (name, ty, nn, default, pk): ExpectedShape,
) -> Result<(), MessageReceiptSchemaError> {
    let facts = column(db, name)?.ok_or(MessageReceiptSchemaError::IncompatibleColumn(name))?;
    if !facts.0.trim().eq_ignore_ascii_case(ty)
        || (facts.1, facts.2.as_deref(), facts.3, facts.4) != (nn, default, pk, 0)
    {
        return Err(MessageReceiptSchemaError::IncompatibleColumn(name));
    }
    Ok(())
}

/// Exact ordinary post-base field; transaction remains owned by caller and
/// a failed stage must roll back the enclosing sequence. True means only that
/// the fixed DDL was staged, not committed or that any receipt is valid.
pub(crate) fn stage_message_outbox_receipt(
    tx: &Transaction<'_>,
) -> Result<bool, MessageReceiptSchemaError> {
    let isolated: bool = tx.query_row(
        "SELECT count(*)=1 AND sum(name='main' AND file='')=1 FROM pragma_database_list",
        [],
        |r| r.get(0),
    )?;
    if tx.is_autocommit() || (!isolated && !crate::migration_stage_effect_matches(tx)) {
        return Err(MessageReceiptSchemaError::NotIsolatedTransaction);
    }
    let valid_table: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('messages')
            WHERE schema='main' AND type='table' AND wr=0 AND strict=0 AND name='messages' COLLATE BINARY)
         AND NOT EXISTS(SELECT 1 FROM pragma_table_xinfo('messages','main') WHERE name='rowid' COLLATE NOCASE)
         AND (SELECT count(*) FROM pragma_table_xinfo('messages','main') WHERE pk>0)=3
         AND NOT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
            AND name='messages' COLLATE BINARY AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [], |r| r.get(0),
    )?;
    if !valid_table {
        return Err(MessageReceiptSchemaError::IncompatibleMessages);
    }
    for &spec in BASE {
        validate(tx, spec)?;
    }
    let added = column(tx, RECEIPT.0)?.is_none();
    if added {
        // Do not inspect or transform existing stored receipt values.
        tx.execute_batch(ADD_RECEIPT)?;
    }
    validate(tx, RECEIPT)?;
    Ok(added)
}

#[cfg(test)]
#[path = "message_outbox_receipt_schema_tests.rs"]
mod tests;

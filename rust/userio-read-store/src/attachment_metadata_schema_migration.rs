//! Private, caller-owned post-base schema migration. The existing additive
//! attachment metadata columns are nullable and never populated here. No
//! attachment bytes/text, download, transcription, provider or access effect.
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum AttachmentMetadataSchemaError {
    NotIsolatedTransaction,
    IncompatibleTable,
    IncompatibleColumn(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AttachmentMetadataSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const ADDITIVE_COLUMNS: &[(&str, &str)] = &[
    (
        "transcript",
        "ALTER TABLE main.message_attachments ADD COLUMN transcript TEXT",
    ),
    (
        "transcription_status",
        "ALTER TABLE main.message_attachments ADD COLUMN transcription_status TEXT",
    ),
    (
        "transcription_model",
        "ALTER TABLE main.message_attachments ADD COLUMN transcription_model TEXT",
    ),
    (
        "provider_media_id",
        "ALTER TABLE main.message_attachments ADD COLUMN provider_media_id TEXT",
    ),
];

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
            FROM pragma_table_xinfo('message_attachments','main') WHERE name=?1 COLLATE BINARY"#,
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

fn base_shape(db: &Connection) -> Result<(), AttachmentMetadataSchemaError> {
    use AttachmentMetadataSchemaError::*;
    let (main_table, temp_shadow): (bool,bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('message_attachments')
              WHERE schema='main' AND type='table' AND wr=0 AND name='message_attachments' COLLATE BINARY),
                EXISTS(SELECT 1 FROM pragma_table_list('message_attachments') WHERE schema='temp')",
        [], |r| Ok((r.get(0)?,r.get(1)?)),
    )?;
    let (pk_members, explicit_collation): (i64, bool) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo('message_attachments','main') WHERE pk>0),
                EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
                  AND name='message_attachments' COLLATE BINARY
                  AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !main_table || temp_shadow || pk_members != 4 || explicit_collation {
        return Err(IncompatibleTable);
    }
    // Existing legacy base declaration, including exact composite owner
    // identity. This phase never attempts to repair or rebuild that table.
    for (name, ty, nn, pk) in [
        ("user_id", "TEXT", 1, 1),
        ("source", "TEXT", 1, 2),
        ("message_id", "TEXT", 1, 3),
        ("idx", "INTEGER", 1, 4),
        ("kind", "TEXT", 1, 0),
        ("content_type", "TEXT", 1, 0),
        ("filename", "TEXT", 1, 0),
        ("size", "INTEGER", 0, 0),
        ("src", "TEXT", 0, 0),
        ("attachment_id", "TEXT", 0, 0),
        ("provider_ref", "TEXT", 0, 0),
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

fn ensure_nullable_column(
    db: &Connection,
    name: &'static str,
    ddl: &'static str,
) -> Result<bool, AttachmentMetadataSchemaError> {
    let added = column(db, name)?.is_none();
    if added {
        db.execute_batch(ddl)?;
    }
    let facts = column(db, name)?.ok_or(AttachmentMetadataSchemaError::IncompatibleColumn(name))?;
    if !facts.ty.trim().eq_ignore_ascii_case("TEXT")
        || (facts.not_null, facts.pk, facts.hidden) != (0, 0, 0)
        || facts.default.is_some()
    {
        return Err(AttachmentMetadataSchemaError::IncompatibleColumn(name));
    }
    Ok(added)
}

/// Exact four legacy additive nullable columns in one transaction on the
/// supplied existing writable connection. No path, external caller, read or
/// write of attachment rows, or activation. Errors roll back earlier DDL;
/// exact current schema succeeds with zero additions.
pub(crate) fn migrate_existing_attachment_metadata_schema(
    connection: &mut Connection,
) -> Result<usize, AttachmentMetadataSchemaError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let added = apply_attachment_metadata(&transaction)?;
    transaction.commit()?;
    Ok(added)
}

fn apply_attachment_metadata(db: &Connection) -> Result<usize, AttachmentMetadataSchemaError> {
    base_shape(db)?;
    let mut added = 0;
    for &(name, ddl) in ADDITIVE_COLUMNS {
        if ensure_nullable_column(db, name, ddl)? {
            added += 1;
        }
    }
    Ok(added)
}

/// Same four exact metadata additions on an existing isolated caller tx.
/// The private savepoint preserves caller ownership; no outer commit.
pub(crate) fn stage_attachment_metadata_schema(
    transaction: &mut Transaction<'_>,
) -> Result<usize, AttachmentMetadataSchemaError> {
    let owned: i64 = transaction.query_row(
        "SELECT count(*) FROM pragma_database_list WHERE name='main' AND file=''",
        [],
        |r| r.get(0),
    )?;
    let total: i64 =
        transaction.query_row("SELECT count(*) FROM pragma_database_list", [], |r| {
            r.get(0)
        })?;
    if transaction.is_autocommit()
        || ((owned != 1 || total != 1) && !crate::migration_stage_effect_matches(transaction))
    {
        return Err(AttachmentMetadataSchemaError::NotIsolatedTransaction);
    }
    let phase = transaction.savepoint()?;
    let added = apply_attachment_metadata(&phase)?;
    phase.commit()?;
    Ok(added)
}

#[cfg(test)]
#[path = "attachment_metadata_schema_migration_tests.rs"]
mod tests;

//! Fixed ordinary legacy base tables, not a writable initializer.
//! Caller-owned fictional in-memory transaction only. Existing compatible
//! tables stay untouched; later additive phases are explicitly separate.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum OrdinaryMessageBaseError {
    NotIsolatedTransaction,
    IncompatibleObject(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for OrdinaryMessageBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct OrdinaryMessageBaseOutcome {
    pub(crate) tables_created: usize,
    pub(crate) indexes_created: usize,
}

type Column = (
    &'static str,
    &'static str,
    i64,
    Option<&'static str>,
    i64,
    bool,
);
type Key = (&'static str, i64);
type ColumnFacts = (String, String, i64, Option<String>, i64, i64);

struct Table {
    name: &'static str,
    ddl: &'static str,
    columns: &'static [Column],
    pk: &'static [Key],
    unique: Option<&'static [Key]>,
}
struct Index {
    name: &'static str,
    ddl: &'static str,
    keys: &'static [Key],
}

const TABLES: &[Table] = &[
    Table {
        name: "conversations",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.conversations (
                user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
                route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
                identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1, false),
            ("id", "TEXT", 1, None, 2, false),
            ("conversation_key", "TEXT", 1, None, 0, false),
            ("route_id", "TEXT", 1, None, 0, false),
            ("source", "TEXT", 1, None, 0, false),
            ("sender", "TEXT", 1, None, 0, false),
            ("identity_id", "TEXT", 0, None, 0, false),
            ("response_mode", "TEXT", 1, Some("'approve'"), 0, false),
            ("updated_at", "REAL", 1, None, 0, false),
        ],
        pk: &[("user_id", 0), ("id", 0)],
        unique: Some(&[("user_id", 0), ("conversation_key", 0)]),
    },
    Table {
        name: "messages",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.messages (
                user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
                conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
                direction TEXT NOT NULL DEFAULT 'incoming',received_at REAL NOT NULL,seen_at REAL,
                sender_is_bot INTEGER NOT NULL DEFAULT 0,edited_at REAL,
                PRIMARY KEY(user_id,source,message_id)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1, false),
            ("source", "TEXT", 1, None, 2, false),
            ("message_id", "TEXT", 1, None, 3, false),
            ("conversation_id", "TEXT", 1, None, 0, false),
            ("sender", "TEXT", 1, None, 0, false),
            ("body", "TEXT", 1, None, 0, false),
            ("direction", "TEXT", 1, Some("'incoming'"), 0, true),
            ("received_at", "REAL", 1, None, 0, false),
            ("seen_at", "REAL", 0, None, 0, false),
            ("sender_is_bot", "INTEGER", 1, Some("0"), 0, true),
            ("edited_at", "REAL", 0, None, 0, true),
        ],
        pk: &[("user_id", 0), ("source", 0), ("message_id", 0)],
        unique: None,
    },
    Table {
        name: "message_attachments",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.message_attachments (
                user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
                idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
                filename TEXT NOT NULL,size INTEGER,src TEXT,
                attachment_id TEXT,provider_ref TEXT,transcript TEXT,
                transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
                PRIMARY KEY(user_id,source,message_id,idx)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1, false),
            ("source", "TEXT", 1, None, 2, false),
            ("message_id", "TEXT", 1, None, 3, false),
            ("idx", "INTEGER", 1, None, 4, false),
            ("kind", "TEXT", 1, None, 0, false),
            ("content_type", "TEXT", 1, None, 0, false),
            ("filename", "TEXT", 1, None, 0, false),
            ("size", "INTEGER", 0, None, 0, false),
            ("src", "TEXT", 0, None, 0, false),
            ("attachment_id", "TEXT", 0, None, 0, false),
            ("provider_ref", "TEXT", 0, None, 0, false),
            ("transcript", "TEXT", 0, None, 0, true),
            ("transcription_status", "TEXT", 0, None, 0, true),
            ("transcription_model", "TEXT", 0, None, 0, true),
            ("provider_media_id", "TEXT", 0, None, 0, true),
        ],
        pk: &[("user_id", 0), ("source", 0), ("message_id", 0), ("idx", 0)],
        unique: None,
    },
];
const INDEXES: &[Index] = &[
    Index {
        name: "messages_conversation_idx",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.messages_conversation_idx
                ON messages(user_id,conversation_id,received_at);"#,
        keys: &[("user_id", 0), ("conversation_id", 0), ("received_at", 0)],
    },
    Index {
        name: "messages_source_freshness_idx",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.messages_source_freshness_idx
                ON messages(user_id,source,received_at DESC,conversation_id);"#,
        keys: &[
            ("user_id", 0),
            ("source", 0),
            ("received_at", 1),
            ("conversation_id", 0),
        ],
    },
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), OrdinaryMessageBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM pragma_database_list WHERE name='main' AND file=''",
        [],
        |r| r.get(0),
    )?;
    let total: i64 = tx.query_row("SELECT count(*) FROM pragma_database_list", [], |r| {
        r.get(0)
    })?;
    if tx.is_autocommit() || count != 1 || total != 1 {
        return Err(OrdinaryMessageBaseError::NotIsolatedTransaction);
    }
    Ok(())
}

fn object(
    db: &Connection,
    name: &'static str,
) -> rusqlite::Result<Option<(String, String, String)>> {
    db.query_row(
        "SELECT name,type,tbl_name FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
        [name],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
}

fn keys_match(db: &Connection, name: &str, expected: &[Key]) -> rusqlite::Result<bool> {
    let mut statement = db.prepare(
        r#"SELECT name,desc,coll,cid FROM pragma_index_xinfo(?1,'main')
            WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let mut rows = statement.query([name])?;
    for (column, descending) in expected {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, Option<String>>(0)?.as_deref() != Some(*column)
            || row.get::<_, i64>(1)? != *descending
            || row.get::<_, String>(2)? != "BINARY"
            || row.get::<_, i64>(3)? < 0
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

/// Same established attachment table structural validation for a readonly
/// snapshot. No migration or existence inference; all legacy read columns
/// must exist before an empty attachment result can be asserted.
pub(crate) fn validate_message_attachments_read_snapshot(
    snapshot: &Transaction<'_>,
) -> Result<(), OrdinaryMessageBaseError> {
    let table = TABLES
        .iter()
        .find(|table| table.name == "message_attachments")
        .ok_or(OrdinaryMessageBaseError::IncompatibleObject(
            "message_attachments",
        ))?;
    if !table_exists(snapshot, table)? {
        return Err(OrdinaryMessageBaseError::IncompatibleObject(
            "message_attachments",
        ));
    }
    let _statement = snapshot.prepare(
        "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
         transcript,transcription_status,transcription_model,provider_media_id
         FROM main.message_attachments LIMIT 0",
    )?;
    Ok(())
}

fn table_exists(db: &Connection, table: &Table) -> Result<bool, OrdinaryMessageBaseError> {
    let reject = || OrdinaryMessageBaseError::IncompatibleObject(table.name);
    let Some((name, kind, tbl)) = object(db, table.name)? else {
        return Ok(false);
    };
    if name != table.name || kind != "table" || tbl != table.name {
        return Err(reject());
    }
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
           WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
        [table.name],
        |r| r.get(0),
    )?;
    let explicit_collation: bool = db.query_row(
        "SELECT instr(upper(sql),'COLLATE')>0 FROM main.sqlite_schema
           WHERE name=?1 COLLATE BINARY AND type='table'",
        [table.name],
        |r| r.get(0),
    )?;
    let (pk_count, hidden): (i64, i64) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo(?1,'main') WHERE pk>0),
                (SELECT count(*) FROM pragma_table_xinfo(?1,'main') WHERE hidden<>0
                      OR name COLLATE NOCASE IN ('rowid','_rowid_','oid'))",
        [table.name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !ordinary || explicit_collation || pk_count != table.pk.len() as i64 || hidden != 0 {
        return Err(reject());
    }
    for (column, ty, nn, default, pk, may_be_missing) in table.columns {
        let facts: Option<ColumnFacts> = db
            .query_row(
                r#"SELECT name,type,"notnull",dflt_value,pk,hidden
                FROM pragma_table_xinfo(?1,'main') WHERE name=?2 COLLATE NOCASE"#,
                [table.name, *column],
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
            None if *may_be_missing => (),
            Some((actual_name, actual_type, actual_nn, actual_default, actual_pk, 0))
                if actual_name == *column
                    && actual_type.trim().eq_ignore_ascii_case(ty)
                    && actual_nn == *nn
                    && actual_default.as_deref() == *default
                    && actual_pk == *pk =>
            {
                ()
            }
            _ => return Err(reject()),
        }
    }
    let mut statement = db.prepare(
        r#"SELECT name,origin,partial FROM pragma_index_list(?1,'main') WHERE "unique"=1"#,
    )?;
    let mut rows = statement.query([table.name])?;
    let (mut pk_found, mut unique_found) = (false, false);
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let origin: String = row.get(1)?;
        if row.get::<_, i64>(2)? != 0 {
            return Err(reject());
        }
        match origin.as_str() {
            "pk" if !pk_found && keys_match(db, &name, table.pk)? => pk_found = true,
            "u" if !unique_found => {
                let Some(keys) = table.unique else {
                    return Err(reject());
                };
                if !keys_match(db, &name, keys)? {
                    return Err(reject());
                }
                unique_found = true;
            }
            _ => return Err(reject()),
        }
    }
    if !pk_found || unique_found != table.unique.is_some() {
        return Err(reject());
    }
    Ok(true)
}

fn index_exists(db: &Connection, index: &Index) -> Result<bool, OrdinaryMessageBaseError> {
    let reject = || OrdinaryMessageBaseError::IncompatibleObject(index.name);
    let Some((name, kind, tbl)) = object(db, index.name)? else {
        return Ok(false);
    };
    if name != index.name || kind != "index" || tbl != "messages" {
        return Err(reject());
    }
    let exact: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list('messages','main')
          WHERE name=?1 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [index.name],
        |r| r.get(0),
    )?;
    if !exact || !keys_match(db, index.name, index.keys)? {
        return Err(reject());
    }
    Ok(true)
}

// Per-object stages retain the exact DDL and validators of the grouped
// helper. The caller owns rollback/commit and chooses the actual legacy
// order; these stages do not assert completion of any larger schema phase.
fn stage_one_table(
    tx: &Transaction<'_>,
    table: &Table,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    require_isolated(tx)?;
    let exists = table_exists(tx, table)?;
    if !exists {
        tx.execute_batch(table.ddl)?;
    }
    if !table_exists(tx, table)? {
        return Err(OrdinaryMessageBaseError::IncompatibleObject(table.name));
    }
    Ok(OrdinaryMessageBaseOutcome {
        tables_created: usize::from(!exists),
        indexes_created: 0,
    })
}

pub(crate) fn stage_conversations_base(
    tx: &Transaction<'_>,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    stage_one_table(tx, &TABLES[0])
}

pub(crate) fn stage_messages_base(
    tx: &Transaction<'_>,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    stage_one_table(tx, &TABLES[1])
}

/// The two adjacent legacy indexes follow the poll observation table,
/// rather than immediately following messages in the full legacy schema.
pub(crate) fn stage_message_base_indexes(
    tx: &Transaction<'_>,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    require_isolated(tx)?;
    if !table_exists(tx, &TABLES[1])? {
        return Err(OrdinaryMessageBaseError::IncompatibleObject(TABLES[1].name));
    }
    // Preserve the existing all-index preflight: neither index is created
    // if the other already conflicts. Caller owns the transaction.
    let indexes = INDEXES
        .iter()
        .map(|index| index_exists(tx, index))
        .collect::<Result<Vec<_>, _>>()?;
    let mut indexes_created = 0;
    for (index, exists) in INDEXES.iter().zip(indexes) {
        if !exists {
            tx.execute_batch(index.ddl)?;
            indexes_created += 1;
        }
    }
    for index in INDEXES {
        if !index_exists(tx, index)? {
            return Err(OrdinaryMessageBaseError::IncompatibleObject(index.name));
        }
    }
    Ok(OrdinaryMessageBaseOutcome {
        tables_created: 0,
        indexes_created,
    })
}

pub(crate) fn stage_message_attachments_base(
    tx: &Transaction<'_>,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    stage_one_table(tx, &TABLES[2])
}

// All existing shapes are checked before any creation. The caller owns
// rollback/commit. This stage never advances a schema marker or opens storage.
pub(crate) fn stage_ordinary_message_base(
    tx: &Transaction<'_>,
) -> Result<OrdinaryMessageBaseOutcome, OrdinaryMessageBaseError> {
    require_isolated(tx)?;
    let tables = TABLES
        .iter()
        .map(|t| table_exists(tx, t))
        .collect::<Result<Vec<_>, _>>()?;
    let indexes = INDEXES
        .iter()
        .map(|i| index_exists(tx, i))
        .collect::<Result<Vec<_>, _>>()?;
    let mut outcome = OrdinaryMessageBaseOutcome {
        tables_created: 0,
        indexes_created: 0,
    };
    for (table, exists) in TABLES.iter().zip(tables) {
        if !exists {
            tx.execute_batch(table.ddl)?;
            outcome.tables_created += 1;
        }
    }
    for (index, exists) in INDEXES.iter().zip(indexes) {
        if !exists {
            tx.execute_batch(index.ddl)?;
            outcome.indexes_created += 1;
        }
    }
    for table in TABLES {
        if !table_exists(tx, table)? {
            return Err(OrdinaryMessageBaseError::IncompatibleObject(table.name));
        }
    }
    for index in INDEXES {
        if !index_exists(tx, index)? {
            return Err(OrdinaryMessageBaseError::IncompatibleObject(index.name));
        }
    }
    Ok(outcome)
}

#[cfg(test)]
#[path = "ordinary_message_base_schema_tests.rs"]
mod tests;

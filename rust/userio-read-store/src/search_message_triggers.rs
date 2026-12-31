//! Exact legacy derived message triggers, no backfill or schema activation.
//! Caller-owned fictional in-memory transaction only. Existing document base
//! and scalar must already be present; this phase creates neither.
use crate::search_document_base_schema;
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SearchMessageTriggersError {
    NotIsolated,
    IncompatibleMessages,
    IncompatibleScalar,
    IncompatibleTriggers,
    DocumentBase(search_document_base_schema::SearchDocumentBaseError),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchMessageTriggersError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const TRIGGERS: &[(&str, &str)] = &[
    (
        "search_message_insert",
        r#"CREATE TRIGGER search_message_insert AFTER INSERT ON messages BEGIN
          DELETE FROM search_documents WHERE message_rowid=new.rowid; INSERT INTO search_documents(user_id,conversation_id,kind,message_rowid,text)
          SELECT new.user_id,new.conversation_id,'message',new.rowid,userio_search_text(new.body||' '||new.sender) WHERE new.deleted_at IS NULL; END;"#,
    ),
    (
        "search_message_update",
        r#"CREATE TRIGGER search_message_update AFTER UPDATE OF body,sender,deleted_at,conversation_id ON messages BEGIN
          DELETE FROM search_documents WHERE message_rowid=new.rowid; INSERT INTO search_documents(user_id,conversation_id,kind,message_rowid,text)
          SELECT new.user_id,new.conversation_id,'message',new.rowid,userio_search_text(new.body||' '||new.sender) WHERE new.deleted_at IS NULL; END;"#,
    ),
    (
        "search_message_delete",
        r#"CREATE TRIGGER search_message_delete AFTER DELETE ON messages BEGIN
          DELETE FROM search_documents WHERE message_rowid=old.rowid;  END;"#,
    ),
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SearchMessageTriggersError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    let owned: i64 = tx.query_row(
        "SELECT count(*) FROM pragma_database_list
       WHERE name='main' AND file=''",
        [],
        |r| r.get(0),
    )?;
    let total: i64 = tx.query_row("SELECT count(*) FROM pragma_database_list", [], |r| {
        r.get(0)
    })?;
    if tx.is_autocommit() || owned != 1 || total != 1 {
        return Err(SearchMessageTriggersError::NotIsolated);
    }
    Ok(())
}

pub(crate) fn validate_messages(db: &Connection) -> Result<(), SearchMessageTriggersError> {
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('messages')
        WHERE schema='main' AND name='messages' COLLATE BINARY AND type='table' AND wr=0)",
        [],
        |r| r.get(0),
    )?;
    let (keys, hidden, collate): (i64, i64, bool) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo('messages','main') WHERE pk>0),
          (SELECT count(*) FROM pragma_table_xinfo('messages','main') WHERE hidden<>0
             OR name COLLATE NOCASE IN ('rowid','_rowid_','oid')),
          EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='messages' COLLATE BINARY
             AND type='table' AND instr(upper(sql),'COLLATE')>0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if !ordinary || keys != 3 || hidden != 0 || collate {
        return Err(SearchMessageTriggersError::IncompatibleMessages);
    }
    for (name, ty, nn, pk) in [
        ("user_id", "TEXT", 1, 1),
        ("source", "TEXT", 1, 2),
        ("message_id", "TEXT", 1, 3),
        ("conversation_id", "TEXT", 1, 0),
        ("sender", "TEXT", 1, 0),
        ("body", "TEXT", 1, 0),
        ("deleted_at", "REAL", 0, 0),
    ] {
        let facts: Option<(String, i64, Option<String>, i64, i64)> = db
            .query_row(
                r#"SELECT type,"notnull",dflt_value,pk,hidden
                FROM pragma_table_xinfo('messages','main') WHERE name=?1 COLLATE BINARY"#,
                [name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if !matches!(facts,Some((kind, actual_nn,None,actual_pk,0))
              if kind.trim().eq_ignore_ascii_case(ty) && actual_nn==nn && actual_pk==pk)
        {
            return Err(SearchMessageTriggersError::IncompatibleMessages);
        }
    }
    let index: Option<String> = db
        .query_row(
            r#"SELECT name FROM pragma_index_list('messages','main')
          WHERE "unique"=1 AND origin='pk' AND partial=0"#,
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(index) = index else {
        return Err(SearchMessageTriggersError::IncompatibleMessages);
    };
    let mut statement = db.prepare(
        r#"SELECT name,desc,coll,cid FROM pragma_index_xinfo(?1,'main')
            WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let mut rows = statement.query([index])?;
    for column in ["user_id", "source", "message_id"] {
        let Some(row) = rows.next()? else {
            return Err(SearchMessageTriggersError::IncompatibleMessages);
        };
        if row.get::<_, Option<String>>(0)?.as_deref() != Some(column)
            || row.get::<_, i64>(1)? != 0
            || row.get::<_, String>(2)? != "BINARY"
            || row.get::<_, i64>(3)? < 0
        {
            return Err(SearchMessageTriggersError::IncompatibleMessages);
        }
    }
    if rows.next()?.is_some() {
        return Err(SearchMessageTriggersError::IncompatibleMessages);
    }
    Ok(())
}

fn validate_scalar(db: &Connection) -> Result<(), SearchMessageTriggersError> {
    let count: i64 = db.query_row(
        "SELECT count(*) FROM pragma_function_list
       WHERE name='userio_search_text' AND builtin=0 AND type='s' AND narg=1
         AND enc='utf8' AND (flags & 2048) != 0",
        [],
        |r| r.get(0),
    )?;
    if count != 1 {
        return Err(SearchMessageTriggersError::IncompatibleScalar);
    }
    // Only fixed fictional inputs, never an existing message or corpus.
    let actual: (String, String) = db
        .query_row(
            "SELECT userio_search_text(NULL),userio_search_text(?1)",
            ["Straße ＴＥＳＴ ЁЖ"],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| SearchMessageTriggersError::IncompatibleScalar)?;
    if actual != (String::new(), "strasse test еж".to_owned()) {
        return Err(SearchMessageTriggersError::IncompatibleScalar);
    }
    Ok(())
}

// SQLite stores the full trigger text without the final separator. Preserve
// all tokens and literal text: this accepts only the captured fixed legacy
// statements, not an arbitrary equivalent-looking trigger.
fn trigger_exists(
    db: &Connection,
    name: &str,
    ddl: &str,
) -> Result<bool, SearchMessageTriggersError> {
    let stored: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    match stored {
        None => Ok(false),
        Some((actual_name, kind, table, Some(sql)))
            if actual_name == name
                && kind == "trigger"
                && table == "messages"
                && sql.trim().trim_end_matches(';') == ddl.trim().trim_end_matches(';') =>
        {
            Ok(true)
        }
        _ => Err(SearchMessageTriggersError::IncompatibleTriggers),
    }
}

/// Verify only existing source-table and fixed message trigger metadata.
/// No scalar calls or registration; no data/index readiness proof.
pub(super) fn validate_existing_message_catalogue(
    db: &Connection,
) -> Result<(), SearchMessageTriggersError> {
    validate_messages(db)?;
    for &(name, ddl) in TRIGGERS {
        if !trigger_exists(db, name, ddl)? {
            return Err(SearchMessageTriggersError::IncompatibleTriggers);
        }
    }
    Ok(())
}

/// Empty fixed trigger block or exact complete existing block. Partial and
/// conflicting blocks are refused before writes. The private savepoint
/// rolls back any DDL error; the caller retains the outer transaction.
pub(crate) fn stage_search_message_triggers(
    tx: &mut Transaction<'_>,
) -> Result<bool, SearchMessageTriggersError> {
    require_isolated(tx)?;
    validate_messages(tx)?;
    search_document_base_schema::validate(tx).map_err(SearchMessageTriggersError::DocumentBase)?;
    validate_scalar(tx)?;
    let mut present = 0;
    for &(name, ddl) in TRIGGERS {
        if trigger_exists(tx, name, ddl)? {
            present += 1;
        }
    }
    if present == TRIGGERS.len() {
        return Ok(false);
    }
    if present != 0 {
        return Err(SearchMessageTriggersError::IncompatibleTriggers);
    }
    let phase = tx.savepoint()?;
    for &(_, ddl) in TRIGGERS {
        phase.execute_batch(ddl)?;
    }
    for &(name, ddl) in TRIGGERS {
        if !trigger_exists(&phase, name, ddl)? {
            return Err(SearchMessageTriggersError::IncompatibleTriggers);
        }
    }
    phase.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "search_message_triggers_tests.rs"]
mod tests;

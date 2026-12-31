//! Fixed existing semantic trigger definitions, isolated fictional schema only.
//! No backfill, model/vector operation, queue worker, marker or activation.
use crate::{search_message_triggers, semantic_v1_base_schema, semantic_v2_base_schema};
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SemanticTriggerStageError {
    NotIsolated,
    IncompatiblePrerequisite,
    IncompatibleTrigger,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SemanticTriggerStageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

// Exact legacy semantic_index.attach_triggers definitions captured once.
// No runtime SQL interpolation, no new owner/namespace creation.
const TRIGGERS: &[(&str, &str)] = &[
    (
        "search_vector_queue_insert",
        r#"CREATE TRIGGER search_vector_queue_insert AFTER INSERT ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(new.rowid,'upsert',CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO NOTHING; END"#,
    ),
    (
        "search_vector_queue_update",
        r#"CREATE TRIGGER search_vector_queue_update AFTER UPDATE OF body,deleted_at,conversation_id
            ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
              CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO UPDATE
            SET operation=excluded.operation,created_at=excluded.created_at; END"#,
    ),
    (
        "search_vector_queue_delete",
        r#"CREATE TRIGGER search_vector_queue_delete AFTER DELETE ON messages BEGIN
            INSERT INTO search_vector_queue(message_rowid,operation,created_at)
            VALUES(old.rowid,'delete',CAST(strftime('%s','now') AS REAL))
            ON CONFLICT(message_rowid) DO NOTHING; END"#,
    ),
    (
        "search_vector_queue_v2_insert",
        r#"CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_insert
            AFTER INSERT ON messages BEGIN
            INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
            SELECT user_id,fingerprint,new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
                   CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2
            WHERE user_id=new.user_id
            ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
            END"#,
    ),
    (
        "search_vector_queue_v2_update",
        r#"CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_update
            AFTER UPDATE OF body,deleted_at,conversation_id ON messages BEGIN
            INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
            SELECT user_id,fingerprint,new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
                   CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2
            WHERE user_id=new.user_id
            ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
            END"#,
    ),
    (
        "search_vector_queue_v2_delete",
        r#"CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_delete
            AFTER DELETE ON messages BEGIN
            INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
            SELECT user_id,fingerprint,old.rowid,'delete',
                   CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2
            WHERE user_id=old.user_id
            ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
            END"#,
    ),
    (
        "search_vector_queue_v2_owner",
        r#"CREATE TRIGGER IF NOT EXISTS search_vector_queue_v2_owner
        AFTER UPDATE OF user_id ON messages WHEN old.user_id != new.user_id BEGIN
        INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
        SELECT user_id,fingerprint,old.rowid,'delete',CAST(strftime('%s','now') AS REAL),1
        FROM search_vector_namespace_v2 WHERE user_id=old.user_id
        ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation='delete',created_at=excluded.created_at,revision=revision+1;
        INSERT INTO search_vector_queue_v2(user_id,fingerprint,message_rowid,operation,created_at,revision)
        SELECT user_id,fingerprint,new.rowid,CASE WHEN new.deleted_at IS NOT NULL THEN 'delete' ELSE 'upsert' END,
               CAST(strftime('%s','now') AS REAL),1 FROM search_vector_namespace_v2 WHERE user_id=new.user_id
        ON CONFLICT(user_id,fingerprint,message_rowid) DO UPDATE SET
            operation=excluded.operation,created_at=excluded.created_at,revision=revision+1;
        END"#,
    ),
];

fn normalize(sql: &str) -> String {
    let mut quoted = false;
    sql.chars()
        .filter_map(|c| {
            if c == '\'' {
                quoted = !quoted;
                Some(c)
            } else if quoted {
                Some(c)
            } else if c.is_ascii_whitespace() {
                None
            } else {
                Some(c)
            }
        })
        .collect()
}

fn exists_exact(db: &Connection, name: &str, ddl: &str) -> Result<bool, SemanticTriggerStageError> {
    let existing: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((actual_name, kind, table, sql)) = existing else {
        return Ok(false);
    };
    // SQLite stores trigger definitions without IF NOT EXISTS.
    let expected = ddl.replace("CREATE TRIGGER IF NOT EXISTS ", "CREATE TRIGGER ");
    if actual_name != name
        || kind != "trigger"
        || table != "messages"
        || !sql
            .as_deref()
            .is_some_and(|s| normalize(s) == normalize(&expected))
    {
        return Err(SemanticTriggerStageError::IncompatibleTrigger);
    }
    Ok(true)
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SemanticTriggerStageError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SemanticTriggerStageError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SemanticTriggerStageError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SemanticTriggerStageError::NotIsolated);
    }
    Ok(())
}

/// Install the seven fixed existing trigger definitions only on a caller
/// fictional transaction, after exact V1/V2 catalogue and messages metadata.
/// V1 legacy is a rowid-only queue and not an owner-separation guarantee;
/// V2 retains the exact per-owner known-namespace predicates. No initial
/// event or row is queued by registration, and no readiness is certified.
pub(crate) fn stage_semantic_triggers(
    tx: &mut Transaction<'_>,
) -> Result<(), SemanticTriggerStageError> {
    require_isolated(tx)?;
    semantic_v1_base_schema::validate_existing_semantic_v1_base(tx)
        .map_err(|_| SemanticTriggerStageError::IncompatiblePrerequisite)?;
    semantic_v2_base_schema::validate_existing_semantic_v2_base(tx)
        .map_err(|_| SemanticTriggerStageError::IncompatiblePrerequisite)?;
    search_message_triggers::validate_messages(tx)
        .map_err(|_| SemanticTriggerStageError::IncompatiblePrerequisite)?;
    let existing = TRIGGERS
        .iter()
        .map(|&(name, ddl)| exists_exact(tx, name, ddl))
        .collect::<Result<Vec<_>, _>>()?;
    // Legacy V1's single insert-trigger guard is an all-three group.
    // Refuse inconsistent partial V1 instead of declaring it valid.
    let v1 = existing[..3].iter().filter(|present| **present).count();
    if v1 != 0 && v1 != 3 {
        return Err(SemanticTriggerStageError::IncompatibleTrigger);
    }
    let phase = tx.savepoint()?;
    for (&(name, ddl), present) in TRIGGERS.iter().zip(existing) {
        if !present {
            phase.execute_batch(ddl)?;
        }
        if !exists_exact(&phase, name, ddl)? {
            return Err(SemanticTriggerStageError::IncompatibleTrigger);
        }
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "semantic_trigger_stage_tests.rs"]
mod tests;

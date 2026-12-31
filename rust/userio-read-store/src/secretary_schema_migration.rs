//! Fixed legacy secretary retry-schema migration. The caller must own the
//! writable startup connection and run the existing data-schema creation
//! first. This opens no database, starts no job and grants no authority.
use rusqlite::{Connection, Transaction, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum SecretaryMigrationError {
    NotIsolatedTransaction,
    UnsupportedSchema,
    RowCountChanged,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SecretaryMigrationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SecretaryMigrationOutcome {
    Unchanged,
    IndexesEnsured,
    Rebuilt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shape {
    PreRetry,
    PreRetryAfterAdditive,
    Intermediate,
    IntermediateAfterAdditive,
    CurrentWithOldEventUnique,
    Current,
}

const TABLE: &str = "conversation_secretary_jobs";
const BASE: &[&str] = &[
    "user_id",
    "job_id",
    "conversation_id",
    "event_seq",
    "triage_request_id",
    "actor",
    "status",
    "worker_id",
    "session_id",
    "session_url",
    "result_text",
    "last_error",
    "created_at",
    "updated_at",
];
const INTERMEDIATE: &[&str] = &["source", "account_ref", "peer_id", "attempt"];
const CURRENT: &[&str] = &["message_id", "parent_job_id"];
// _data_schema adds these four fixed columns before the secretary migration.
const ADDITIVE_METADATA: &[&str] = &["source", "account_ref", "peer_id", "message_id"];
const COPY_PRE_RETRY_ADDITIVE: &str = include_str!("secretary_migration_copy_pre_additive.sql");
const COPY_INTERMEDIATE_ADDITIVE: &str =
    include_str!("secretary_migration_copy_intermediate_additive.sql");
const CREATE_TABLE: &str = r#"
CREATE TABLE main.conversation_secretary_jobs (
    user_id TEXT NOT NULL,job_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
    triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
    source TEXT NOT NULL,account_ref TEXT NOT NULL,
    peer_id TEXT NOT NULL,message_id TEXT NOT NULL,
    parent_job_id TEXT,attempt INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'accepted',worker_id TEXT,
    session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,
    created_at REAL NOT NULL,updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,job_id),
    UNIQUE(user_id,parent_job_id),
    UNIQUE(user_id,conversation_id,event_seq,attempt)
)"#;
const CREATE_STATUS: &str = "CREATE INDEX main.conversation_secretary_jobs_status_idx
    ON conversation_secretary_jobs(user_id,status,created_at)";
const CREATE_ROOT: &str = "CREATE UNIQUE INDEX main.conversation_secretary_jobs_root_idx
    ON conversation_secretary_jobs(user_id,conversation_id,event_seq)
    WHERE parent_job_id IS NULL";

const COPY_PRE_RETRY: &str = r#"
INSERT INTO main.conversation_secretary_jobs
 (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
  source,account_ref,peer_id,message_id,parent_job_id,attempt,status,
  worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
SELECT l.user_id,l.job_id,l.conversation_id,l.event_seq,l.triage_request_id,l.actor,
 '',
 '',
 '',
 COALESCE((SELECT e.message_id FROM main.workspace_events e
   WHERE e.user_id=l.user_id AND e.seq=l.event_seq),''),
 NULL,1,l.status,l.worker_id,l.session_id,l.session_url,l.result_text,
 l.last_error,l.created_at,l.updated_at
FROM main.legacy_conversation_secretary_jobs l"#;

const COPY_INTERMEDIATE: &str = r#"
INSERT INTO main.conversation_secretary_jobs
 (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
  source,account_ref,peer_id,message_id,parent_job_id,attempt,status,
  worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
SELECT l.user_id,l.job_id,l.conversation_id,l.event_seq,l.triage_request_id,l.actor,
 l.source,l.account_ref,l.peer_id,
 COALESCE((SELECT e.message_id FROM main.workspace_events e
   WHERE e.user_id=l.user_id AND e.seq=l.event_seq),''),
 (SELECT p.job_id FROM main.legacy_conversation_secretary_jobs p
   WHERE p.user_id=l.user_id AND p.conversation_id=l.conversation_id
     AND p.event_seq=l.event_seq AND p.attempt=l.attempt-1),
 l.attempt,l.status,l.worker_id,l.session_id,l.session_url,l.result_text,
 l.last_error,l.created_at,l.updated_at
FROM main.legacy_conversation_secretary_jobs l"#;

const COPY_CURRENT_OLD_UNIQUE: &str = r#"
INSERT INTO main.conversation_secretary_jobs
 (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
  source,account_ref,peer_id,message_id,parent_job_id,attempt,status,
  worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
SELECT l.user_id,l.job_id,l.conversation_id,l.event_seq,l.triage_request_id,l.actor,
 l.source,l.account_ref,l.peer_id,
 COALESCE(NULLIF(l.message_id,''),(SELECT e.message_id FROM main.workspace_events e
   WHERE e.user_id=l.user_id AND e.seq=l.event_seq),''),
 l.parent_job_id,l.attempt,l.status,l.worker_id,l.session_id,l.session_url,
 l.result_text,l.last_error,l.created_at,l.updated_at
FROM main.legacy_conversation_secretary_jobs l"#;

struct Column {
    name: String,
    kind: String,
    required: bool,
    default: Option<String>,
    pk: i64,
    hidden: i64,
}

fn columns(connection: &Connection, table: &str) -> Result<Vec<Column>, SecretaryMigrationError> {
    let mut statement = connection.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
           FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let rows = statement.query_map([table], |row| {
        Ok(Column {
            name: row.get(0)?,
            kind: row.get(1)?,
            required: row.get(2)?,
            default: row.get(3)?,
            pk: row.get(4)?,
            hidden: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn expected_column(column: &Column) -> bool {
    let (kind, required, pk) = match column.name.as_str() {
        "user_id" => ("TEXT", true, 1),
        "job_id" => ("TEXT", true, 2),
        "event_seq" | "attempt" => ("INTEGER", true, 0),
        "created_at" | "updated_at" => ("REAL", true, 0),
        "parent_job_id" | "worker_id" | "session_id" | "session_url" | "result_text"
        | "last_error" => ("TEXT", false, 0),
        name if BASE.contains(&name) || INTERMEDIATE.contains(&name) || CURRENT.contains(&name) => {
            ("TEXT", true, 0)
        }
        _ => return false,
    };
    let default_ok = match column.name.as_str() {
        "attempt" => matches!(column.default.as_deref(), None | Some("1")),
        "status" => matches!(column.default.as_deref(), None | Some("'accepted'")),
        name if ADDITIVE_METADATA.contains(&name) => {
            matches!(column.default.as_deref(), None | Some("''"))
        }
        _ => column.default.is_none(),
    };
    column.kind.eq_ignore_ascii_case(kind)
        && column.required == required
        && column.pk == pk
        && column.hidden == 0
        && default_ok
}

#[derive(Default)]
struct Indexes {
    primary: bool,
    old_event: bool,
    attempts: bool,
    parent: bool,
    status: bool,
    root: bool,
}

fn set_once(value: &mut bool) -> Result<(), SecretaryMigrationError> {
    if *value {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    *value = true;
    Ok(())
}

fn index_columns(
    connection: &Connection,
    name: &str,
) -> Result<Vec<String>, SecretaryMigrationError> {
    let mut statement = connection.prepare(
        r#"SELECT name,coll,"desc",cid FROM pragma_index_xinfo(?1,'main')
           WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let rows = statement.query_map([name], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        let (column, collation, desc, cid) = row?;
        if collation != "BINARY" || desc != 0 || cid < 0 {
            return Err(SecretaryMigrationError::UnsupportedSchema);
        }
        result.push(column.ok_or(SecretaryMigrationError::UnsupportedSchema)?);
    }
    Ok(result)
}

fn exact_root_predicate(connection: &Connection) -> Result<bool, SecretaryMigrationError> {
    let sql: String = connection.query_row(
        "SELECT sql FROM main.sqlite_schema
         WHERE type='index' AND name='conversation_secretary_jobs_root_idx' AND tbl_name='conversation_secretary_jobs'",
        [],
        |row| row.get(0),
    )?;
    let normalized: String = sql
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    Ok(matches!(normalized.as_str(),
        "createuniqueindexconversation_secretary_jobs_root_idxonconversation_secretary_jobs(user_id,conversation_id,event_seq)whereparent_job_idisnull"
        | "createuniqueindexifnotexistsconversation_secretary_jobs_root_idxonconversation_secretary_jobs(user_id,conversation_id,event_seq)whereparent_job_idisnull"))
}

fn inspect_indexes(connection: &Connection) -> Result<Indexes, SecretaryMigrationError> {
    // PRAGMA table-valued functions bind the actual index name as a value.
    // No schema-provided identifier is interpolated into SQL.
    let mut statement = connection.prepare(
        r#"SELECT name,"unique",origin,partial FROM pragma_index_list('conversation_secretary_jobs','main')"#,
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, bool>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
        ))
    })?;
    let mut indexes = Indexes::default();
    for row in rows {
        let (name, unique, origin, partial) = row?;
        let columns = index_columns(connection, &name)?;
        let target = match (origin.as_str(), unique, partial) {
            ("pk", true, false) if columns == ["user_id", "job_id"] => &mut indexes.primary,
            // Known obsolete event uniqueness, including an independently
            // created fixed old-event index. It must not survive the rebuild.
            ("u" | "c", true, false) if columns == ["user_id", "conversation_id", "event_seq"] => {
                &mut indexes.old_event
            }
            ("u", true, false)
                if columns == ["user_id", "conversation_id", "event_seq", "attempt"] =>
            {
                &mut indexes.attempts
            }
            ("u", true, false) if columns == ["user_id", "parent_job_id"] => &mut indexes.parent,
            ("c", false, false)
                if name == "conversation_secretary_jobs_status_idx"
                    && columns == ["user_id", "status", "created_at"] =>
            {
                &mut indexes.status
            }
            ("c", true, true)
                if name == "conversation_secretary_jobs_root_idx"
                    && columns == ["user_id", "conversation_id", "event_seq"]
                    && exact_root_predicate(connection)? =>
            {
                &mut indexes.root
            }
            _ => return Err(SecretaryMigrationError::UnsupportedSchema),
        };
        set_once(target)?;
    }
    if !indexes.primary {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    Ok(indexes)
}

fn reserved_objects_valid(connection: &Connection) -> Result<bool, SecretaryMigrationError> {
    // Unknown triggers could change a copy or vanish with the old table.
    // A prior interrupted legacy table, or index name collision on another
    // table, is not a supported starting schema.
    Ok(!connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
         WHERE name='legacy_conversation_secretary_jobs' COLLATE NOCASE
           OR (type='trigger' AND tbl_name='conversation_secretary_jobs' COLLATE NOCASE)
           OR (name COLLATE NOCASE IN ('conversation_secretary_jobs_status_idx','conversation_secretary_jobs_root_idx')
               AND (type<>'index' OR tbl_name<>'conversation_secretary_jobs')))",
        [], |row| row.get::<_, bool>(0),
    )?)
}

fn inspect(connection: &Connection) -> Result<(Shape, Indexes), SecretaryMigrationError> {
    let invalid = SecretaryMigrationError::UnsupportedSchema;
    if !reserved_objects_valid(connection)? {
        return Err(invalid);
    }
    let table: Option<String> = connection.query_row(
        "SELECT (SELECT sql FROM main.sqlite_schema WHERE name='conversation_secretary_jobs' AND type='table')",
        [], |row| row.get(0),
    )?;
    let Some(table_sql) = table else {
        return Err(invalid);
    };
    // These are not part of any known historical job table. Rebuilding an
    // unfamiliar additional constraint or conflict policy would drop it.
    let flattened: String = table_sql
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if [
        "check(",
        "withoutrowid",
        "strict",
        "collate",
        "onconflict",
        "generated",
    ]
    .iter()
    .copied()
    .any(|marker| flattened.contains(marker))
    {
        return Err(invalid);
    }
    let has_fk: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_list('conversation_secretary_jobs','main'))",
        [], |row| row.get(0),
    )?;
    if has_fk {
        return Err(invalid);
    }
    let columns = columns(connection, TABLE)?;
    let contains = |name: &str| columns.iter().any(|column| column.name == name);
    let has_default = |name: &str, expected: Option<&str>| {
        columns
            .iter()
            .any(|column| column.name == name && column.default.as_deref() == expected)
    };
    let metadata_blank_defaults = ADDITIVE_METADATA
        .iter()
        .all(|name| has_default(name, Some("''")));
    let intermediate_original_defaults = ["source", "account_ref", "peer_id"]
        .iter()
        .all(|name| has_default(name, None));
    if !columns.iter().all(expected_column) || !BASE.iter().all(|name| contains(name)) {
        return Err(invalid);
    }
    let indexes = inspect_indexes(connection)?;
    let shape = if columns.len() == BASE.len()
        && indexes.old_event
        && !indexes.attempts
        && !indexes.parent
        && !indexes.root
    {
        Shape::PreRetry
    } else if columns.len() == BASE.len() + ADDITIVE_METADATA.len()
        && metadata_blank_defaults
        && indexes.old_event
        && !indexes.attempts
        && !indexes.parent
        && !indexes.root
    {
        // Actual pre-retry table after _data_schema adds all four metadata
        // columns with empty-string defaults, not historical provenance.
        Shape::PreRetryAfterAdditive
    } else if columns.len() == BASE.len() + INTERMEDIATE.len()
        && INTERMEDIATE.iter().all(|name| contains(name))
        && intermediate_original_defaults
        && indexes.attempts
        && !indexes.old_event
        && !indexes.parent
        && !indexes.root
    {
        Shape::Intermediate
    } else if columns.len() == BASE.len() + INTERMEDIATE.len() + 1
        && INTERMEDIATE.iter().all(|name| contains(name))
        && intermediate_original_defaults
        && has_default("message_id", Some("''"))
        && indexes.attempts
        && !indexes.old_event
        && !indexes.parent
        && !indexes.root
    {
        // Historical intermediate retry schema already has three metadata
        // columns; _data_schema adds the missing message_id only.
        Shape::IntermediateAfterAdditive
    } else if columns.len() == BASE.len() + INTERMEDIATE.len() + CURRENT.len()
        && INTERMEDIATE
            .iter()
            .chain(CURRENT)
            .all(|name| contains(name))
    {
        if indexes.old_event && ADDITIVE_METADATA.iter().all(|name| has_default(name, None)) {
            Shape::CurrentWithOldEventUnique
        } else if !indexes.old_event
            && indexes.attempts
            && indexes.parent
            && ADDITIVE_METADATA.iter().all(|name| has_default(name, None))
            && columns
                .iter()
                .any(|column| column.name == "attempt" && column.default.as_deref() == Some("1"))
            && columns.iter().any(|column| {
                column.name == "status" && column.default.as_deref() == Some("'accepted'")
            })
        {
            Shape::Current
        } else {
            return Err(invalid);
        }
    } else {
        return Err(invalid);
    };
    Ok((shape, indexes))
}

fn validate_event_fallback(connection: &Connection) -> Result<(), SecretaryMigrationError> {
    let columns = columns(connection, "workspace_events")?;
    let exact = |name: &str, kind: &str, required: bool, pk: i64| {
        columns.iter().any(|column| {
            column.name == name
                && column.kind.eq_ignore_ascii_case(kind)
                && column.required == required
                && column.pk == pk
                && column.hidden == 0
        })
    };
    // seq is the existing INTEGER PRIMARY KEY (SQLite reports notnull=0),
    // so the owner-bound fallback subquery cannot select an ambiguous row.
    if !exact("seq", "INTEGER", false, 1)
        || !exact("user_id", "TEXT", true, 0)
        || !exact("message_id", "TEXT", true, 0)
        || columns.iter().filter(|column| column.pk != 0).count() != 1
    {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    Ok(())
}

/// Execute only the known legacy migration on the supplied connection.
/// Detection, all DDL, copy and final constraints belong to one immediate
/// transaction. Any error drops it uncommitted; no runtime caller is active.
pub(crate) fn migrate_secretary_schema(
    connection: &mut Connection,
) -> Result<SecretaryMigrationOutcome, SecretaryMigrationError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = stage_secretary_schema(&tx)?;
    tx.commit()?;
    Ok(result)
}

fn require_isolated_transaction(tx: &Transaction<'_>) -> Result<(), SecretaryMigrationError> {
    if tx.is_autocommit() {
        return Err(SecretaryMigrationError::NotIsolatedTransaction);
    }
    let has_temp = {
        let mut statement = tx.prepare("PRAGMA database_list")?;
        let mut rows = statement.query([])?;
        let Some(row) = rows.next()? else {
            return Err(SecretaryMigrationError::NotIsolatedTransaction);
        };
        if row.get::<_, String>(1)? != "main" || !row.get::<_, String>(2)?.is_empty() {
            return Err(SecretaryMigrationError::NotIsolatedTransaction);
        }
        if let Some(row) = rows.next()? {
            if row.get::<_, String>(1)? != "temp"
                || !row.get::<_, String>(2)?.is_empty()
                || rows.next()?.is_some()
            {
                return Err(SecretaryMigrationError::NotIsolatedTransaction);
            }
            true
        } else {
            false
        }
    };
    // ALTER TABLE leaves internal TEMP even after rollback; refuse every TEMP object.
    if has_temp
        && tx.query_row("SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Err(SecretaryMigrationError::NotIsolatedTransaction);
    }
    Ok(())
}
/// Only the current metadata branch: old row-copy migrations are explicitly
/// outside the fixed-structure composition. No job rows are read or copied.
pub(crate) fn stage_current_secretary_metadata(
    tx: &Transaction<'_>,
) -> Result<SecretaryMigrationOutcome, SecretaryMigrationError> {
    require_isolated_transaction(tx)?;
    if inspect(tx)?.0 != Shape::Current {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    stage_secretary_schema(tx)
}

/// Stage only this exact ordinary migration in the caller's existing
/// isolated synthetic transaction. The caller must roll back on every
/// error and must not commit an incomplete startup prefix.
pub(crate) fn stage_secretary_schema(
    tx: &Transaction<'_>,
) -> Result<SecretaryMigrationOutcome, SecretaryMigrationError> {
    require_isolated_transaction(tx)?;
    let (shape, indexes) = inspect(tx)?;
    let outcome = if shape == Shape::Current {
        if !indexes.status {
            tx.execute(CREATE_STATUS, [])?;
        }
        if !indexes.root {
            tx.execute(CREATE_ROOT, [])?;
        }
        if indexes.status && indexes.root {
            SecretaryMigrationOutcome::Unchanged
        } else {
            SecretaryMigrationOutcome::IndexesEnsured
        }
    } else {
        validate_event_fallback(tx)?;
        // An unexpected referencing table could execute a cascade when the
        // old table is dropped. It is not part of this known schema lineage.
        let referenced: bool = tx.query_row(
            r#"SELECT EXISTS(SELECT 1 FROM main.sqlite_schema s,
             pragma_foreign_key_list(s.name,'main') f
             WHERE s.type='table' AND f."table"='conversation_secretary_jobs' COLLATE NOCASE)"#,
            [],
            |row| row.get(0),
        )?;
        if referenced {
            return Err(SecretaryMigrationError::UnsupportedSchema);
        }
        let before: i64 = tx.query_row(
            "SELECT COUNT(*) FROM main.conversation_secretary_jobs",
            [],
            |row| row.get(0),
        )?;
        tx.execute_batch(
            "DROP INDEX IF EXISTS main.conversation_secretary_jobs_status_idx;
             DROP INDEX IF EXISTS main.conversation_secretary_jobs_root_idx;
             ALTER TABLE main.conversation_secretary_jobs RENAME TO legacy_conversation_secretary_jobs;",
        )?;
        tx.execute(CREATE_TABLE, [])?;
        let copy = match shape {
            Shape::PreRetry => COPY_PRE_RETRY,
            Shape::PreRetryAfterAdditive => COPY_PRE_RETRY_ADDITIVE,
            Shape::Intermediate => COPY_INTERMEDIATE,
            Shape::IntermediateAfterAdditive => COPY_INTERMEDIATE_ADDITIVE,
            Shape::CurrentWithOldEventUnique => COPY_CURRENT_OLD_UNIQUE,
            Shape::Current => unreachable!("current shape does not rebuild"),
        };
        tx.execute(copy, [])?;
        let after: i64 = tx.query_row(
            "SELECT COUNT(*) FROM main.conversation_secretary_jobs",
            [],
            |row| row.get(0),
        )?;
        if before != after {
            return Err(SecretaryMigrationError::RowCountChanged);
        }
        tx.execute("DROP TABLE main.legacy_conversation_secretary_jobs", [])?;
        tx.execute(CREATE_STATUS, [])?;
        tx.execute(CREATE_ROOT, [])?;
        SecretaryMigrationOutcome::Rebuilt
    };
    let (final_shape, final_indexes) = inspect(tx)?;
    if final_shape != Shape::Current || !final_indexes.status || !final_indexes.root {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    Ok(outcome)
}

#[cfg(test)]
#[path = "secretary_schema_migration_tests.rs"]
mod tests;

#[path = "workspace_secretary_base_schema.rs"]
pub(crate) mod workspace_secretary_base_schema;

#[path = "secretary_metadata_additive.rs"]
pub(crate) mod secretary_metadata_additive;

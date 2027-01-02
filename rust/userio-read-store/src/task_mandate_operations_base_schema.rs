//! Exact empty task mandate and operations base schema block. This does not
//! create a mandate, operation, grant, credential, policy or access receipt.
//! Caller-owned isolated fictional transaction, no rows or actual DB.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum TaskMandateOperationsBaseError {
    NotIsolated,
    IncompatibleObject(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for TaskMandateOperationsBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct Object {
    name: &'static str,
    kind: &'static str,
    table: &'static str,
    ddl: &'static str,
}

const OBJECTS: &[Object] = &[
    Object {
        name: "task_mandates",
        kind: "table",
        table: "task_mandates",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_mandates (
                user_id TEXT NOT NULL,id TEXT NOT NULL,issuer_user_id TEXT NOT NULL,
                task_id TEXT NOT NULL,actor_id TEXT NOT NULL,account_ref TEXT NOT NULL,
                channel TEXT NOT NULL,recipient_ids_json TEXT NOT NULL,purpose TEXT NOT NULL,
                max_sends INTEGER NOT NULL,version INTEGER NOT NULL,
                policy_hash TEXT NOT NULL,created_at REAL NOT NULL,expires_at REAL NOT NULL,
                revoked_at REAL,PRIMARY KEY(user_id,id)
            );"#,
    },
    Object {
        name: "task_mandates_active_idx",
        kind: "index",
        table: "task_mandates",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.task_mandates_active_idx
                ON task_mandates(user_id,revoked_at,expires_at);"#,
    },
    Object {
        name: "task_mandate_operations",
        kind: "table",
        table: "task_mandate_operations",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.task_mandate_operations (
                user_id TEXT NOT NULL,mandate_id TEXT NOT NULL,operation_id TEXT NOT NULL,
                mandate_version INTEGER NOT NULL,operation_hash TEXT NOT NULL,
                operation_json TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
                PRIMARY KEY(user_id,mandate_id,operation_id),
                FOREIGN KEY(user_id,mandate_id) REFERENCES task_mandates(user_id,id)
            );"#,
    },
    Object {
        name: "task_mandate_operations_count_idx",
        kind: "index",
        table: "task_mandate_operations",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.task_mandate_operations_count_idx
                ON task_mandate_operations(user_id,mandate_id);"#,
    },
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), TaskMandateOperationsBaseError> {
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
        return Err(TaskMandateOperationsBaseError::NotIsolated);
    }
    Ok(())
}

// The fixed declarations contain no quoted literal values. Preserve token
// boundaries, case and constraint order, ignoring only intertoken whitespace.
fn tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut result = Vec::new();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        let mut token = String::from(ch);
        if ch.is_ascii_alphanumeric() || ch == '_' {
            while chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
            {
                token.push(chars.next().expect("peeked character"));
            }
        }
        result.push(token);
    }
    if result.last().is_some_and(|token| token == ";") {
        result.pop();
    }
    result
}

fn exact_operation_foreign_key(db: &Connection) -> rusqlite::Result<bool> {
    let mut statement = db.prepare(
        r#"SELECT id,seq,"table","from","to",on_update,on_delete,"match"
       FROM pragma_foreign_key_list('task_mandate_operations','main') ORDER BY id,seq"#,
    )?;
    let mut rows = statement.query([])?;
    for (seq, from, to) in [(0, "user_id", "user_id"), (1, "mandate_id", "id")] {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, i64>(0)? != 0
            || row.get::<_, i64>(1)? != seq
            || row.get::<_, String>(2)? != "task_mandates"
            || row.get::<_, String>(3)? != from
            || row.get::<_, String>(4)? != to
            || row.get::<_, String>(5)? != "NO ACTION"
            || row.get::<_, String>(6)? != "NO ACTION"
            || row.get::<_, String>(7)? != "NONE"
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn exact_index(db: &Connection, object: &Object) -> rusqlite::Result<bool> {
    let required: &[&str] = match object.name {
        "task_mandates_active_idx" => &["user_id", "revoked_at", "expires_at"],
        "task_mandate_operations_count_idx" => &["user_id", "mandate_id"],
        "task_contact_qualification_identity_idx" => {
            &["user_id", "account_ref", "provider", "peer_id"]
        }
        "task_mandate_draft_claim_operation_idx" => &["user_id", "mandate_id", "operation_id"],
        _ => return Ok(false),
    };
    let ordinary: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1,'main')
      WHERE name=?2 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [object.table, object.name],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Ok(false);
    }
    let mut statement = db.prepare(
        r#"SELECT name,desc,coll,cid FROM pragma_index_xinfo(?1,'main')
       WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let mut rows = statement.query([object.name])?;
    for column in required {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, Option<String>>(0)?.as_deref() != Some(*column)
            || row.get::<_, i64>(1)? != 0
            || row.get::<_, String>(2)? != "BINARY"
            || row.get::<_, i64>(3)? < 0
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn compatible_exists(
    db: &Connection,
    object: &Object,
) -> Result<bool, TaskMandateOperationsBaseError> {
    let refuse = || TaskMandateOperationsBaseError::IncompatibleObject(object.name);
    let stored: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [object.name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, kind, table, sql)) = stored else {
        return Ok(false);
    };
    let Some(sql) = sql else {
        return Err(refuse());
    };
    let canonical = object.ddl.replacen("IF NOT EXISTS main.", "", 1);
    if name != object.name
        || kind != object.kind
        || table != object.table
        || tokens(&sql) != tokens(&canonical)
    {
        return Err(refuse());
    }
    if object.kind == "table" {
        let ordinary: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
           WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
            [object.name],
            |r| r.get(0),
        )?;
        if !ordinary
            || (object.name == "task_mandate_operations" && !exact_operation_foreign_key(db)?)
        {
            return Err(refuse());
        }
    } else if !exact_index(db, object)? {
        return Err(refuse());
    }
    Ok(true)
}

/// Execute the four exact adjacent fixed definitions in legacy order.
/// Existing objects are all preflighted; a nested savepoint rolls back any
/// failure without committing the caller transaction.
pub(crate) fn stage_task_mandate_operations_base(
    tx: &mut Transaction<'_>,
) -> Result<usize, TaskMandateOperationsBaseError> {
    require_isolated(tx)?;
    let present = OBJECTS
        .iter()
        .map(|object| compatible_exists(tx, object))
        .collect::<Result<Vec<_>, _>>()?;
    let phase = tx.savepoint()?;
    let mut created = 0;
    for (object, exists) in OBJECTS.iter().zip(present) {
        if !exists {
            phase.execute_batch(object.ddl)?;
            created += 1;
        }
    }
    for object in OBJECTS {
        if !compatible_exists(&phase, object)? {
            return Err(TaskMandateOperationsBaseError::IncompatibleObject(
                object.name,
            ));
        }
    }
    phase.commit()?;
    Ok(created)
}

#[cfg(test)]
#[path = "task_mandate_operations_base_schema_tests.rs"]
mod tests;

// Separate adjacent empty qualification/claim metadata, no authorization operation.
#[path = "task_mandate_qualification_claims_base_schema.rs"]
pub(crate) mod qualification_claims;

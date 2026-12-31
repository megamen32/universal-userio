//! Fixed base DDL for ordinary contact and draft tables only.
//! Existing compatible historical shapes remain unchanged for later additive phases.
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum ContactDraftBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ContactDraftBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const CREATE_CONTACTS: &str = "CREATE TABLE IF NOT EXISTS main.contact_names (
    user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
    name TEXT NOT NULL,updated_at REAL NOT NULL,is_explicit INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(user_id,source,sender)
)";
const CREATE_DRAFTS: &str = "CREATE TABLE IF NOT EXISTS main.drafts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
    approved_at REAL,outbox_receipt TEXT,browser_notified_at REAL,
    sending_at REAL,delivery_state TEXT NOT NULL DEFAULT '',
    delivery_attempt_generation INTEGER NOT NULL DEFAULT 0,
    delivery_attempts INTEGER NOT NULL DEFAULT 0,
    delivery_next_check_at REAL,delivery_last_checked_at REAL,
    delivery_reason TEXT NOT NULL DEFAULT '',
    delivery_evidence_json TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY(user_id,id)
)";

type Spec = (&'static str, &'static str, i64, Option<&'static str>, i64);
const CONTACT_BASE: &[Spec] = &[
    ("user_id", "TEXT", 1, None, 1),
    ("source", "TEXT", 1, None, 2),
    ("sender", "TEXT", 1, None, 3),
    ("name", "TEXT", 1, None, 0),
    ("updated_at", "REAL", 1, None, 0),
];
const DRAFT_BASE: &[Spec] = &[
    ("user_id", "TEXT", 1, None, 1),
    ("id", "TEXT", 1, None, 2),
    ("conversation_id", "TEXT", 1, None, 0),
    ("body", "TEXT", 1, None, 0),
    ("status", "TEXT", 1, None, 0),
    ("created_at", "REAL", 1, None, 0),
    ("approved_at", "REAL", 0, None, 0),
    ("outbox_receipt", "TEXT", 0, None, 0),
];
// Recognize only the existing later additive definitions; do not add them here.
const DRAFT_OPTIONAL: &[Spec] = &[
    ("browser_notified_at", "REAL", 0, None, 0),
    ("sending_at", "REAL", 0, None, 0),
    ("delivery_state", "TEXT", 1, Some("''"), 0),
    ("delivery_attempt_generation", "INTEGER", 1, Some("0"), 0),
    ("delivery_attempts", "INTEGER", 1, Some("0"), 0),
    ("delivery_next_check_at", "REAL", 0, None, 0),
    ("delivery_last_checked_at", "REAL", 0, None, 0),
    ("delivery_reason", "TEXT", 1, Some("''"), 0),
    ("delivery_evidence_json", "TEXT", 1, Some("'{}'"), 0),
    ("schedule_date", "INTEGER", 0, None, 0),
    ("media_ids", "TEXT", 1, Some("'[]'"), 0),
];

struct Column {
    name: String,
    ty: String,
    nn: i64,
    default: Option<String>,
    pk: i64,
    hidden: i64,
}
impl Column {
    fn matches(&self, (name, ty, nn, default, pk): Spec) -> bool {
        self.name == name
            && self.ty.trim().eq_ignore_ascii_case(ty)
            && (self.nn, self.pk, self.hidden) == (nn, pk, 0)
            && self.default.as_deref() == default
    }
}

fn columns(db: &Connection, table: &str) -> rusqlite::Result<Vec<Column>> {
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
            FROM pragma_table_xinfo(?1,'main')"#,
    )?;
    let rows = statement.query_map([table], |r| {
        Ok(Column {
            name: r.get(0)?,
            ty: r.get(1)?,
            nn: r.get(2)?,
            default: r.get(3)?,
            pk: r.get(4)?,
            hidden: r.get(5)?,
        })
    })?;
    rows.collect()
}

fn check_table(db: &Connection, table: &'static str) -> Result<(), ContactDraftBaseError> {
    let good: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND type='table' AND wr=0 AND strict=0 AND name=?1 COLLATE BINARY)
        AND NOT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY
        AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [table],
        |r| r.get(0),
    )?;
    if !good {
        return Err(ContactDraftBaseError::Incompatible(table));
    }
    Ok(())
}

fn validate_contact(db: &Connection) -> Result<(), ContactDraftBaseError> {
    check_table(db, "contact_names")?;
    let fields = columns(db, "contact_names")?;
    // The existing additive helper accepts both historical uniform nullability shapes.
    let base_matches = [0, 1].iter().any(|nn| {
        CONTACT_BASE.iter().all(|&(name, ty, _, default, pk)| {
            fields
                .iter()
                .any(|c| c.matches((name, ty, *nn, default, pk)))
        })
    });
    let extra_ok = match fields.len() {
        5 => true,
        6 => fields.iter().any(|c| {
            c.matches(("is_explicit", "INTEGER", 1, Some("0"), 0))
                || c.matches(("is_explicit", "INTEGER", 1, Some("1"), 0))
        }),
        _ => false,
    };
    if !base_matches || !extra_ok {
        return Err(ContactDraftBaseError::Incompatible("contact_names"));
    }
    Ok(())
}

fn validate_drafts(db: &Connection) -> Result<(), ContactDraftBaseError> {
    check_table(db, "drafts")?;
    let fields = columns(db, "drafts")?;
    if !DRAFT_BASE
        .iter()
        .all(|s| fields.iter().any(|c| c.matches(*s)))
        || !fields.iter().all(|c| {
            DRAFT_BASE
                .iter()
                .chain(DRAFT_OPTIONAL)
                .any(|s| c.matches(*s))
        })
    {
        return Err(ContactDraftBaseError::Incompatible("drafts"));
    }
    Ok(())
}

/// Existing draft base shape only, with no temp shadow. The read caller
/// retains the same immutable owner snapshot; no draft content is selected.
pub(crate) fn validate_draft_read_snapshot(db: &Connection) -> Result<(), ContactDraftBaseError> {
    let shadow: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema WHERE name='drafts' COLLATE NOCASE)",
        [],
        |r| r.get(0),
    )?;
    if shadow {
        return Err(ContactDraftBaseError::Incompatible("drafts"));
    }
    validate_drafts(db)
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ContactDraftBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(ContactDraftBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(ContactDraftBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(ContactDraftBaseError::NotIsolated);
    }
    Ok(())
}

/// Only two CREATE IF NOT EXISTS statements on a caller-owned fictional transaction.
/// The nested phase rolls back both creations on failure, never commits the outer transaction.
pub(crate) fn create_contact_draft_base(
    tx: &mut Transaction<'_>,
) -> Result<(), ContactDraftBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_CONTACTS)?;
    validate_contact(&phase)?;
    phase.execute_batch(CREATE_DRAFTS)?;
    validate_drafts(&phase)?;
    phase.commit()?;
    Ok(())
}

const DRAFTS_INDEX: &str = "drafts_conversation_idx";
const CREATE_DRAFTS_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.drafts_conversation_idx
    ON drafts(user_id,conversation_id,created_at)";

fn validate_drafts_index(db: &Connection) -> Result<(), ContactDraftBaseError> {
    let shape: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
            WHERE type='index' AND name=?1 COLLATE BINARY AND tbl_name='drafts' COLLATE BINARY)
            AND EXISTS(SELECT 1 FROM pragma_index_list('drafts','main')
            WHERE name=?1 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [DRAFTS_INDEX],
        |r| r.get(0),
    )?;
    let mut statement = db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main')
            WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let keys = statement
        .query_map([DRAFTS_INDEX], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected = ["user_id", "conversation_id", "created_at"];
    if !shape
        || keys.len() != expected.len()
        || keys.iter().zip(expected).any(|((name, desc, coll), want)| {
            name.as_deref() != Some(want) || *desc != 0 || coll.as_deref() != Some("BINARY")
        })
    {
        return Err(ContactDraftBaseError::Incompatible(DRAFTS_INDEX));
    }
    Ok(())
}

/// Separate fixed legacy base index (store.py 864), after the intervening
/// draft reconciliation/mandate schema phases, not part of earlier CREATEs.
/// Existing compatible drafts table is validated without reading any row.
pub(crate) fn stage_drafts_conversation_index(
    tx: &mut Transaction<'_>,
) -> Result<(), ContactDraftBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    validate_drafts(&phase)?;
    phase.execute_batch(CREATE_DRAFTS_INDEX)?;
    validate_drafts_index(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "contact_draft_base_schema_tests.rs"]
mod tests;

//! Fixed attachment FTS external-content structure and its two index triggers.
//! No backfill/reindex/readiness or cleanup/revision triggers. Synthetic only.
use super::{require_isolated, validate, SearchRelationalBaseError, ATTACHMENT_TEXT, TEXT_COLUMNS};
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum AttachmentFtsBaseError {
    Prerequisite(SearchRelationalBaseError),
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AttachmentFtsBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const FTS: &str = r#"CREATE VIRTUAL TABLE IF NOT EXISTS main.attachment_search_fts USING fts5(
            text, content='attachment_search_text', content_rowid='rowid', tokenize='trigram');"#;
const INSERT_TRIGGER: &str = r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_insert AFTER INSERT ON attachment_search_text BEGIN
            INSERT INTO attachment_search_fts(rowid,text) VALUES(new.rowid,new.text); END;"#;
const DELETE_TRIGGER: &str = r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_delete AFTER DELETE ON attachment_search_text BEGIN
            INSERT INTO attachment_search_fts(attachment_search_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;"#;

const OBJECTS: &[(&str, &str, &str)] = &[
    ("attachment_search_fts", "table", FTS),
    ("attachment_text_insert", "trigger", INSERT_TRIGGER),
    ("attachment_text_delete", "trigger", DELETE_TRIGGER),
];
// These are the four exact generated external-content FTS5 shadow shapes.
// An internal-content shadow is incompatible. Their row contents are never read.
const SHADOWS:&[(&str,&str)]=&[
    ("attachment_search_fts_config","CREATE TABLE 'attachment_search_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID"),
    ("attachment_search_fts_data","CREATE TABLE 'attachment_search_fts_data'(id INTEGER PRIMARY KEY, block BLOB)"),
    ("attachment_search_fts_docsize","CREATE TABLE 'attachment_search_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB)"),
    ("attachment_search_fts_idx","CREATE TABLE 'attachment_search_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID"),
];
const UNEXPECTED_SHADOW: &str = "attachment_search_fts_content";

fn normalized(sql: &str) -> String {
    // All fixed strings are case-sensitive and unescaped. Ignore only
    // whitespace outside quotes; no weakening of the literal FTS parameters.
    let mut quoted = false;
    sql.chars()
        .filter(|c| {
            if *c == '\'' {
                quoted = !quoted;
            }
            quoted || *c == '\'' || !c.is_ascii_whitespace()
        })
        .collect()
}

fn exists(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE)",
        [name],
        |r| r.get(0),
    )
}

fn any_structure(db: &Connection) -> Result<bool, AttachmentFtsBaseError> {
    for name in OBJECTS
        .iter()
        .map(|(name, _, _)| *name)
        .chain(SHADOWS.iter().map(|(name, _)| *name))
        .chain([UNEXPECTED_SHADOW])
    {
        if exists(db, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn exact_sql(
    db: &Connection,
    name: &str,
    kind: &str,
    expected: &str,
) -> Result<(), AttachmentFtsBaseError> {
    let stored: Option<String> = db
        .query_row(
            "SELECT sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND type=?2",
            [name, kind],
            |row| row.get(0),
        )
        .optional()?;
    let expected = normalized(expected).replace("IFNOTEXISTSmain.", "");
    if stored.as_deref().map(normalized).as_deref() != Some(expected.trim_end_matches(';')) {
        return Err(AttachmentFtsBaseError::Incompatible);
    }
    Ok(())
}

pub(super) fn validate_fts(db: &Connection) -> Result<(), AttachmentFtsBaseError> {
    for &(name, kind, ddl) in OBJECTS {
        exact_sql(db, name, kind, ddl)?;
    }
    if exists(db, UNEXPECTED_SHADOW)? {
        return Err(AttachmentFtsBaseError::Incompatible);
    }
    let virtual_table:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('attachment_search_fts')
            WHERE schema='main' AND name='attachment_search_fts' COLLATE BINARY AND type='virtual')",
        [],|r|r.get(0))?;
    if !virtual_table {
        return Err(AttachmentFtsBaseError::Incompatible);
    }
    for &(name, ddl) in SHADOWS {
        exact_sql(db, name, "table", ddl)?;
        let shadow:bool=db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1) WHERE schema='main' AND name=?1 COLLATE BINARY AND type='shadow')",
            [name],|r|r.get(0))?;
        if !shadow {
            return Err(AttachmentFtsBaseError::Incompatible);
        }
    }
    Ok(())
}

/// Create a missing fixed structural block only. Existing complete structure
/// is preserved; partial/conflicting blocks are not repaired. The existing
/// exact relational attachment-text table is required. No index population
/// or row writes are performed; the caller retains its outer transaction.
pub(crate) fn stage_attachment_fts_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), AttachmentFtsBaseError> {
    require_isolated(transaction).map_err(AttachmentFtsBaseError::Prerequisite)?;
    let phase = transaction.savepoint()?;
    validate(
        &phase,
        "attachment_search_text",
        ATTACHMENT_TEXT,
        TEXT_COLUMNS,
    )
    .map_err(AttachmentFtsBaseError::Prerequisite)?;
    if !any_structure(&phase)? {
        for &(_, _, ddl) in OBJECTS {
            phase.execute_batch(ddl)?;
        }
    }
    validate_fts(&phase)?;
    phase.commit()?;
    Ok(())
}

/// Legacy existing-schema initializer may add missing exact attachment
/// triggers. Never fabricate a populated FTS index from existing text.
pub(super) fn repair_missing_attachment_fts_objects(
    transaction: &mut Transaction<'_>,
) -> Result<(), AttachmentFtsBaseError> {
    require_isolated(transaction).map_err(AttachmentFtsBaseError::Prerequisite)?;
    let phase = transaction.savepoint()?;
    validate(
        &phase,
        "attachment_search_text",
        ATTACHMENT_TEXT,
        TEXT_COLUMNS,
    )
    .map_err(AttachmentFtsBaseError::Prerequisite)?;
    if !exists(&phase, "attachment_search_fts")? {
        for &(name, _) in SHADOWS {
            if exists(&phase, name)? {
                return Err(AttachmentFtsBaseError::Incompatible);
            }
        }
        let has_text: bool = phase.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.attachment_search_text)",
            [],
            |r| r.get(0),
        )?;
        if has_text {
            return Err(AttachmentFtsBaseError::Incompatible);
        }
    }
    for &(_, _, ddl) in OBJECTS {
        phase.execute_batch(ddl)?;
    }
    validate_fts(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "attachment_fts_base_schema_tests.rs"]
mod tests;

#[path = "attachment_cleanup_revision_structure.rs"]
pub(crate) mod attachment_cleanup_revision_structure;

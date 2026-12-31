//! Fixed legacy search document/FTS structure, no indexing work or startup marker.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SearchDocumentBaseError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchDocumentBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const OBJECTS: &[(&str, &str, &str)] = &[
    ("search_documents", "table", "CREATE TABLE search_documents (
        id INTEGER PRIMARY KEY,user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        kind TEXT NOT NULL,message_rowid INTEGER UNIQUE,text TEXT NOT NULL)"),
    ("search_documents_chat", "index", "CREATE INDEX search_documents_chat ON search_documents(user_id,conversation_id,kind)"),
    ("search_documents_contact", "index", "CREATE UNIQUE INDEX search_documents_contact ON search_documents(user_id,conversation_id) WHERE kind='contact'"),
    ("search_fts", "table", "CREATE VIRTUAL TABLE search_fts USING fts5(text,content='search_documents',content_rowid='id',tokenize='trigram')"),
    ("search_doc_insert", "trigger", "CREATE TRIGGER search_doc_insert AFTER INSERT ON search_documents BEGIN
        INSERT INTO search_fts(rowid,text) VALUES(new.id,new.text); END"),
    ("search_doc_delete", "trigger", "CREATE TRIGGER search_doc_delete AFTER DELETE ON search_documents BEGIN
        INSERT INTO search_fts(search_fts,rowid,text) VALUES('delete',old.id,old.text); END"),
    ("search_doc_update", "trigger", "CREATE TRIGGER search_doc_update AFTER UPDATE OF text ON search_documents BEGIN
        INSERT INTO search_fts(search_fts,rowid,text) VALUES('delete',old.id,old.text);
        INSERT INTO search_fts(rowid,text) VALUES(new.id,new.text); END"),
];
const SHADOWS: &[&str] = &[
    "search_fts_data",
    "search_fts_idx",
    "search_fts_docsize",
    "search_fts_config",
];
const UNEXPECTED_SHADOW: &str = "search_fts_content";

fn normalized(sql: &str) -> String {
    // All fixed literals are unescaped and case-sensitive. Ignore only
    // whitespace outside quotes; preserve literal text and SQL token case.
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

fn any_structure(db: &Connection) -> Result<bool, SearchDocumentBaseError> {
    for name in OBJECTS
        .iter()
        .map(|(name, _, _)| *name)
        .chain(SHADOWS.iter().copied())
        .chain([UNEXPECTED_SHADOW])
    {
        if exists(db, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn validate(db: &Connection) -> Result<(), SearchDocumentBaseError> {
    for &(name, kind, ddl) in OBJECTS {
        let stored: Option<String> = db
            .query_row(
                "SELECT sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND type=?2",
                [name, kind],
                |r| r.get(0),
            )
            .optional()?;
        if !stored
            .as_deref()
            .is_some_and(|sql| normalized(sql) == normalized(ddl))
        {
            return Err(SearchDocumentBaseError::Incompatible);
        }
    }
    let virtual_table: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('search_fts') WHERE schema='main' AND type='virtual')",
        [],|r|r.get(0),
    )?;
    if !virtual_table || exists(db, UNEXPECTED_SHADOW)? {
        return Err(SearchDocumentBaseError::Incompatible);
    }
    for &name in SHADOWS {
        let shadow: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1) WHERE schema='main' AND name=?1 COLLATE BINARY AND type='shadow')",
            [name],|r|r.get(0),
        )?;
        if !shadow {
            return Err(SearchDocumentBaseError::Incompatible);
        }
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SearchDocumentBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SearchDocumentBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SearchDocumentBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SearchDocumentBaseError::NotIsolated);
    }
    Ok(())
}

/// Create a missing fixed structural block only; never repair or populate a
/// partial block. The caller retains the outer transaction; any error rolls
/// back the private savepoint. No complete marker or runtime is enabled.
pub(crate) fn create_search_document_base(
    tx: &mut Transaction<'_>,
) -> Result<(), SearchDocumentBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    if !any_structure(&phase)? {
        for &(_, _, ddl) in OBJECTS {
            phase.execute_batch(ddl)?;
        }
    }
    validate(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "search_document_base_schema_tests.rs"]
mod tests;

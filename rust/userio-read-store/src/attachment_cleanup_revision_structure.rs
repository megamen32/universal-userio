//! Fixed attachment-text cleanup and revision trigger structure only.
//! No row work, marker, backfill, reindex or runtime approval.
use super::super::{
    require_isolated, validate, SearchRelationalBaseError, ATTACHMENT_REVISION, ATTACHMENT_TEXT,
    REVISION_COLUMNS, TEXT_COLUMNS,
};
use super::{exact_sql, exists, validate_fts, AttachmentFtsBaseError};
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum AttachmentCleanupRevisionError {
    RelationalPrerequisite(SearchRelationalBaseError),
    FtsPrerequisite(AttachmentFtsBaseError),
    IncompatibleTarget(&'static str),
    IncompatibleTrigger(AttachmentFtsBaseError),
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for AttachmentCleanupRevisionError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const TRIGGERS: &[(&str, &str)] = &[
    (
        "attachment_text_replace",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_replace BEFORE INSERT ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=new.user_id AND source=new.source AND message_id=new.message_id AND idx=new.idx; END;"#,
    ),
    (
        "attachment_text_remove",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_remove AFTER DELETE ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;"#,
    ),
    (
        "attachment_text_change",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_change AFTER UPDATE ON message_attachments BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;"#,
    ),
    (
        "attachment_text_message_delete",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_message_delete AFTER DELETE ON messages BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;"#,
    ),
    (
        "attachment_text_message_update",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_text_message_update AFTER UPDATE OF deleted_at,source,message_id ON messages BEGIN
            DELETE FROM attachment_search_text WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;"#,
    ),
    (
        "attachment_revision_messages_insert",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_messages_insert
                  BEFORE INSERT ON messages BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=new.user_id AND source=new.source AND message_id=new.message_id; END;"#,
    ),
    (
        "attachment_revision_messages_update",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_messages_update
                  BEFORE UPDATE ON messages BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;"#,
    ),
    (
        "attachment_revision_messages_delete",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_messages_delete
                  BEFORE DELETE ON messages BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id; END;"#,
    ),
    (
        "attachment_revision_message_attachments_insert",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_message_attachments_insert
                  BEFORE INSERT ON message_attachments BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=new.user_id AND source=new.source AND message_id=new.message_id AND idx=new.idx; END;"#,
    ),
    (
        "attachment_revision_message_attachments_update",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_message_attachments_update
                  BEFORE UPDATE ON message_attachments BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;"#,
    ),
    (
        "attachment_revision_message_attachments_delete",
        r#"CREATE TRIGGER IF NOT EXISTS main.attachment_revision_message_attachments_delete
                  BEFORE DELETE ON message_attachments BEGIN
                  UPDATE attachment_search_revision SET revision=revision+1 WHERE user_id=old.user_id AND source=old.source AND message_id=old.message_id AND idx=old.idx; END;"#,
    ),
];

fn validate_target(
    db: &Connection,
    table: &'static str,
    expected: &[(&str, &str)],
) -> Result<(), AttachmentCleanupRevisionError> {
    let bad = || AttachmentCleanupRevisionError::IncompatibleTarget(table);
    let kind: Option<String> = db
        .query_row(
            "SELECT type FROM pragma_table_list(?1) WHERE schema='main' AND name=?1 COLLATE BINARY",
            [table],
            |r| r.get(0),
        )
        .optional()?;
    if kind.as_deref() != Some("table") {
        return Err(bad());
    }
    let mut statement=db.prepare(
        r#"SELECT name,type,"notnull",pk,dflt_value,hidden FROM pragma_table_xinfo(?1,'main') ORDER BY pk"#)?;
    let mapped = statement.query_map([table], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, i64>(5)?,
        ))
    })?;
    let columns = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    let key: Vec<_> = columns.iter().filter(|c| c.3 > 0).collect();
    if key.len() != expected.len()
        || !key
            .iter()
            .zip(expected)
            .enumerate()
            .all(|(i, (column, &(name, ty)))| {
                column.0 == name
                    && column.1.eq_ignore_ascii_case(ty)
                    && column.2 == 1
                    && column.3 == (i + 1) as i64
                    && column.4.is_none()
                    && column.5 == 0
            })
    {
        return Err(bad());
    }
    if table == "messages"
        && !columns.iter().any(|c| {
            c.0 == "deleted_at"
                && c.1.eq_ignore_ascii_case("REAL")
                && c.2 == 0
                && c.3 == 0
                && c.4.is_none()
                && c.5 == 0
        })
    {
        return Err(bad());
    }
    let key_index:Option<String>=db.query_row(
        r#"SELECT name FROM pragma_index_list(?1,'main') WHERE origin='pk' AND "unique"=1 AND partial=0"#,
        [table],|r|r.get(0)).optional()?;
    let Some(key_index) = key_index else {
        return Err(bad());
    };
    let mut statement=db.prepare(
        r#"SELECT name,coll,"desc" FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#)?;
    let mapped = statement.query_map([key_index], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let keys = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.len() != expected.len()
        || !keys
            .iter()
            .zip(expected)
            .all(|((name, coll, desc), &(expected, _))| {
                name.as_deref() == Some(expected) && coll.as_deref() == Some("BINARY") && *desc == 0
            })
    {
        return Err(bad());
    }
    Ok(())
}

/// Verify only existing source-table and fixed cleanup/revision trigger
/// metadata. This performs no DDL or row access.
pub(in crate::search_relational_base_schema) fn validate_existing_cleanup_catalogue(
    db: &Connection,
) -> Result<(), AttachmentCleanupRevisionError> {
    use AttachmentCleanupRevisionError::*;
    validate_target(
        db,
        "messages",
        &[
            ("user_id", "TEXT"),
            ("source", "TEXT"),
            ("message_id", "TEXT"),
        ],
    )?;
    validate_target(
        db,
        "message_attachments",
        &[
            ("user_id", "TEXT"),
            ("source", "TEXT"),
            ("message_id", "TEXT"),
            ("idx", "INTEGER"),
        ],
    )?;
    for &(name, ddl) in TRIGGERS {
        exact_sql(db, name, "trigger", ddl).map_err(IncompatibleTrigger)?;
    }
    Ok(())
}

/// Register only the entire absent fixed trigger block after validating the
/// exact prerequisite text/revision tables, FTS structure and source keys.
/// Existing full definitions are preserved. Partial or conflicting trigger
/// sets are not repaired. The caller retains the outer synthetic transaction.
pub(crate) fn stage_attachment_cleanup_revision_structure(
    transaction: &mut Transaction<'_>,
) -> Result<(), AttachmentCleanupRevisionError> {
    stage_cleanup_revision(transaction, false)
}

/// Existing legacy initialization adds missing exact cleanup/revision triggers;
/// conflicting definitions are never replaced.
pub(in crate::search_relational_base_schema) fn repair_missing_attachment_cleanup_objects(
    transaction: &mut Transaction<'_>,
) -> Result<(), AttachmentCleanupRevisionError> {
    stage_cleanup_revision(transaction, true)
}

fn stage_cleanup_revision(
    transaction: &mut Transaction<'_>,
    repair_missing: bool,
) -> Result<(), AttachmentCleanupRevisionError> {
    use AttachmentCleanupRevisionError::*;
    require_isolated(transaction).map_err(RelationalPrerequisite)?;
    let phase = transaction.savepoint()?;
    validate(
        &phase,
        "attachment_search_text",
        ATTACHMENT_TEXT,
        TEXT_COLUMNS,
    )
    .map_err(RelationalPrerequisite)?;
    validate(
        &phase,
        "attachment_search_revision",
        ATTACHMENT_REVISION,
        REVISION_COLUMNS,
    )
    .map_err(RelationalPrerequisite)?;
    validate_fts(&phase).map_err(FtsPrerequisite)?;
    validate_target(
        &phase,
        "messages",
        &[
            ("user_id", "TEXT"),
            ("source", "TEXT"),
            ("message_id", "TEXT"),
        ],
    )?;
    validate_target(
        &phase,
        "message_attachments",
        &[
            ("user_id", "TEXT"),
            ("source", "TEXT"),
            ("message_id", "TEXT"),
            ("idx", "INTEGER"),
        ],
    )?;
    let mut any = false;
    for &(name, _) in TRIGGERS {
        any |= exists(&phase, name)?;
    }
    if !any || repair_missing {
        for &(_, ddl) in TRIGGERS {
            phase.execute_batch(ddl)?;
        }
    }
    for &(name, ddl) in TRIGGERS {
        exact_sql(&phase, name, "trigger", ddl).map_err(IncompatibleTrigger)?;
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "attachment_cleanup_revision_structure_tests.rs"]
mod tests;

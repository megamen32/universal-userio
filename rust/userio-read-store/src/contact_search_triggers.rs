//! Fixed legacy contact-derived search triggers for isolated fictional schema only.
//! No backfill, marker, existing record mutation or startup activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum ContactSearchTriggerError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ContactSearchTriggerError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

// Generated once from the exact legacy fixed trigger loops; no runtime
// interpolation or externally supplied SQL.
const TRIGGERS: &[(&str, &str)] = &[
    (
        "search_chat_insert",
        r#"CREATE TRIGGER search_chat_insert AFTER INSERT ON conversations BEGIN
          DELETE FROM search_documents WHERE user_id=new.user_id AND conversation_id=new.id AND kind='contact';
          INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.id=new.id; END"#,
    ),
    (
        "search_chat_update",
        r#"CREATE TRIGGER search_chat_update AFTER UPDATE OF sender,identity_id,account_ref,peer_id ON conversations BEGIN
          DELETE FROM search_documents WHERE user_id=new.user_id AND conversation_id=new.id AND kind='contact';
          INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.id=new.id; END"#,
    ),
    (
        "search_chat_delete",
        r#"CREATE TRIGGER search_chat_delete AFTER DELETE ON conversations BEGIN
          DELETE FROM search_documents WHERE user_id=old.user_id AND conversation_id=old.id AND kind='contact';
           END"#,
    ),
    (
        "search_contact_names_insert",
        r#"CREATE TRIGGER search_contact_names_insert AFTER INSERT ON contact_names BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=new.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=new.user_id AND c.source=new.source AND (c.sender=new.sender OR 'chat:'||c.account_ref||':'||c.peer_id=new.sender));
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.source=new.source AND (c.sender=new.sender OR 'chat:'||c.account_ref||':'||c.peer_id=new.sender); END"#,
    ),
    (
        "search_contact_names_update",
        r#"CREATE TRIGGER search_contact_names_update AFTER UPDATE ON contact_names BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=new.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=new.user_id AND c.source=new.source AND (c.sender=new.sender OR 'chat:'||c.account_ref||':'||c.peer_id=new.sender));
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.source=new.source AND (c.sender=new.sender OR 'chat:'||c.account_ref||':'||c.peer_id=new.sender); END"#,
    ),
    (
        "search_contact_names_delete",
        r#"CREATE TRIGGER search_contact_names_delete AFTER DELETE ON contact_names BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=old.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=old.user_id AND c.source=old.source AND (c.sender=old.sender OR 'chat:'||c.account_ref||':'||c.peer_id=old.sender));
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=old.user_id AND c.source=old.source AND (c.sender=old.sender OR 'chat:'||c.account_ref||':'||c.peer_id=old.sender); END"#,
    ),
    (
        "search_search_profiles_insert",
        r#"CREATE TRIGGER search_search_profiles_insert AFTER INSERT ON search_profiles BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=new.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=new.user_id AND c.id=new.conversation_id);
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.id=new.conversation_id; END"#,
    ),
    (
        "search_search_profiles_update",
        r#"CREATE TRIGGER search_search_profiles_update AFTER UPDATE ON search_profiles BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=new.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=new.user_id AND c.id=new.conversation_id);
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=new.user_id AND c.id=new.conversation_id; END"#,
    ),
    (
        "search_search_profiles_delete",
        r#"CREATE TRIGGER search_search_profiles_delete AFTER DELETE ON search_profiles BEGIN
              DELETE FROM search_documents WHERE kind='contact' AND user_id=old.user_id AND conversation_id IN (SELECT c.id FROM conversations c WHERE c.user_id=old.user_id AND c.id=old.conversation_id);
              INSERT INTO search_documents(user_id,conversation_id,kind,text) SELECT c.user_id,c.id,'contact',userio_search_text(
        c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
        COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,''))
        FROM conversations c LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source
        AND n.sender=CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
          THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
        LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id WHERE c.user_id=old.user_id AND c.id=old.conversation_id; END"#,
    ),
];

type Column = (&'static str, &'static str, i64, Option<i64>);
const CONVERSATIONS: &[Column] = &[
    ("user_id", "TEXT", 1, Some(1)),
    ("id", "TEXT", 2, Some(1)),
    ("source", "TEXT", 0, Some(1)),
    ("sender", "TEXT", 0, Some(1)),
    ("identity_id", "TEXT", 0, None),
    ("account_ref", "TEXT", 0, Some(1)),
    ("peer_id", "TEXT", 0, Some(1)),
];
const CONTACTS: &[Column] = &[
    ("user_id", "TEXT", 1, None),
    ("source", "TEXT", 2, None),
    ("sender", "TEXT", 3, None),
    ("name", "TEXT", 0, None),
];
const PROFILES: &[Column] = &[
    ("user_id", "TEXT", 1, Some(1)),
    ("conversation_id", "TEXT", 2, Some(1)),
    ("username", "TEXT", 0, Some(1)),
    ("first_name", "TEXT", 0, Some(1)),
    ("last_name", "TEXT", 0, Some(1)),
    ("phone", "TEXT", 0, Some(1)),
];

fn validate_table(
    db: &Connection,
    table: &str,
    columns: &[Column],
    key_count: i64,
) -> Result<(), ContactSearchTriggerError> {
    let suitable:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1) WHERE schema='main' AND type='table' AND wr=0 AND name=?1 COLLATE BINARY)
         AND NOT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND instr(upper(COALESCE(sql,'')),'COLLATE')>0)
         AND (SELECT count(*) FROM pragma_table_xinfo(?1,'main') WHERE pk>0)=?2",
        rusqlite::params![table,key_count], |r|r.get(0),
    )?;
    if !suitable {
        return Err(ContactSearchTriggerError::Incompatible);
    }
    for &(name, ty, pk, nn) in columns {
        let facts:Option<(String,i64,i64,i64)>=db.query_row(
            r#"SELECT type,"notnull",pk,hidden FROM pragma_table_xinfo(?1,'main') WHERE name=?2 COLLATE BINARY"#,
            [table,name], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional()?;
        if !facts.is_some_and(|(kind, not_null, actual_pk, hidden)| {
            kind.eq_ignore_ascii_case(ty)
                && actual_pk == pk
                && hidden == 0
                && nn.map_or(true, |required| required == not_null)
        }) {
            return Err(ContactSearchTriggerError::Incompatible);
        }
    }
    Ok(())
}

fn normalized(sql: &str) -> String {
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

fn validate_catalogue(db: &Connection) -> Result<bool, ContactSearchTriggerError> {
    let mut found = 0;
    for &(name, ddl) in TRIGGERS {
        let existing: Option<(String, Option<String>)> = db
            .query_row(
                "SELECT type,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((kind, sql)) = existing {
            if kind != "trigger"
                || !sql
                    .as_deref()
                    .is_some_and(|actual| normalized(actual) == normalized(ddl))
            {
                return Err(ContactSearchTriggerError::Incompatible);
            }
            found += 1;
        }
    }
    match found {
        0 => Ok(false),
        n if n == TRIGGERS.len() => Ok(true),
        _ => Err(ContactSearchTriggerError::Incompatible),
    }
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ContactSearchTriggerError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(ContactSearchTriggerError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(ContactSearchTriggerError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(ContactSearchTriggerError::NotIsolated);
    }
    Ok(())
}

/// Verify only existing source-table and fixed contact trigger metadata.
/// Does not register, call or certify the connection-local scalar.
pub(super) fn validate_existing_contact_catalogue(
    db: &Connection,
) -> Result<(), ContactSearchTriggerError> {
    validate_table(db, "conversations", CONVERSATIONS, 2)?;
    validate_table(db, "contact_names", CONTACTS, 3)?;
    validate_table(db, "search_profiles", PROFILES, 2)?;
    if !validate_catalogue(db)? {
        return Err(ContactSearchTriggerError::Incompatible);
    }
    Ok(())
}

/// Install only the nine exact derived-contact triggers, never an initial
/// population. Require the existing document structure, source keys/columns,
/// and exact shared scalar on this isolated connection.
pub(crate) fn stage_contact_search_triggers(
    tx: &mut Transaction<'_>,
) -> Result<(), ContactSearchTriggerError> {
    require_isolated(tx)?;
    crate::search_document_base_schema::validate(tx)
        .map_err(|_| ContactSearchTriggerError::Incompatible)?;
    validate_table(tx, "conversations", CONVERSATIONS, 2)?;
    validate_table(tx, "contact_names", CONTACTS, 3)?;
    validate_table(tx, "search_profiles", PROFILES, 2)?;
    let present = validate_catalogue(tx)?;
    // Exact existing implementation, not a caller-supplied scalar or a
    // different registration. Its own guard rejects non-isolated connections.
    crate::search_text_udf::register_search_text_udf(tx)?;
    let scalar: String = tx.query_row("SELECT userio_search_text(' FIXTURE  TEXT ')", [], |r| {
        r.get(0)
    })?;
    if scalar != "fixture text" {
        return Err(ContactSearchTriggerError::Incompatible);
    }
    if present {
        return Ok(());
    }
    let phase = tx.savepoint()?;
    for &(_, ddl) in TRIGGERS {
        phase.execute_batch(ddl)?;
    }
    if !validate_catalogue(&phase)? {
        return Err(ContactSearchTriggerError::Incompatible);
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "contact_search_triggers_tests.rs"]
mod tests;

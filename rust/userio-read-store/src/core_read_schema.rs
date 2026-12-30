//! Metadata-only inspection for the currently implemented core read routes:
//! account list/freshness, conversation list/preview/analysis policy and
//! owner preference metadata and workspace events. No search benchmark,
//! voice/audio, phone history, provider/authentication tables or data-row reads.
//! Phone aliases and Telegram read state are stored core joins, not workers.
//! A structurally complete report does not certify rows, grants or readiness.

use crate::ReadStore;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadSchemaTable {
    ProviderAccounts,
    Messages,
    Conversations,
    PhoneConversationAliases,
    TelegramReadState,
    SearchProfiles,
    ContactNames,
    UserPreferences,
    WorkspacePolicyDefaults,
    WorkspaceChatRules,
    WorkspaceExclusions,
    WorkspaceEvents,
}

impl ReadSchemaTable {
    fn name(self) -> &'static str {
        match self {
            Self::ProviderAccounts => "provider_accounts",
            Self::Messages => "messages",
            Self::Conversations => "conversations",
            Self::PhoneConversationAliases => "phone_conversation_aliases",
            Self::TelegramReadState => "telegram_read_state",
            Self::SearchProfiles => "search_profiles",
            Self::ContactNames => "contact_names",
            Self::UserPreferences => "user_preferences",
            Self::WorkspacePolicyDefaults => "workspace_policy_defaults",
            Self::WorkspaceChatRules => "workspace_chat_rules",
            Self::WorkspaceExclusions => "workspace_exclusions",
            Self::WorkspaceEvents => "workspace_events",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadSchemaIssue {
    MissingTable(ReadSchemaTable),
    IncompatibleTable(ReadSchemaTable),
    MissingColumn(ReadSchemaTable, &'static str),
    IncompatibleColumn(ReadSchemaTable, &'static str),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadSchemaUnavailable {
    MainNotReadOnly,
    MetadataUnavailable,
    SchemaChanged,
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ReadCoreSchemaFacts {
    issues: Vec<ReadSchemaIssue>,
}
impl ReadCoreSchemaFacts {
    pub(crate) fn issues(&self) -> &[ReadSchemaIssue] {
        &self.issues
    }
}

// Column declaration, NOT NULL and primary-key position are the structural
// facts used by these read methods. An ordinal of zero denotes no PK member.
// Check only columns required by these reads or their row identity. In
// particular do not require or read provider-account private credentials.
type ColumnSpec = (&'static str, &'static str, bool, i64);
type TableSpec = (ReadSchemaTable, bool, &'static [ColumnSpec]);
use ReadSchemaTable::*;
const REQUIRED: &[TableSpec] = &[
    (
        ProviderAccounts,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("id", "TEXT", true, 2),
            ("provider", "TEXT", true, 0),
            ("display_name", "TEXT", true, 0),
            ("can_read", "INTEGER", true, 0),
            ("can_reply", "INTEGER", true, 0),
            ("enabled", "INTEGER", true, 0),
        ],
    ),
    (
        Messages,
        true,
        &[
            ("user_id", "TEXT", true, 1),
            ("source", "TEXT", true, 2),
            ("message_id", "TEXT", true, 3),
            ("conversation_id", "TEXT", true, 0),
            ("sender", "TEXT", true, 0),
            ("body", "TEXT", true, 0),
            ("direction", "TEXT", true, 0),
            ("sender_is_bot", "INTEGER", true, 0),
            ("received_at", "REAL", true, 0),
            ("seen_at", "REAL", false, 0),
            ("provider_read", "INTEGER", false, 0),
            ("deleted_at", "REAL", false, 0),
        ],
    ),
    (
        Conversations,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("id", "TEXT", true, 2),
            ("route_id", "TEXT", true, 0),
            ("source", "TEXT", true, 0),
            ("sender", "TEXT", true, 0),
            ("identity_id", "TEXT", false, 0),
            ("updated_at", "REAL", true, 0),
            ("account_ref", "TEXT", true, 0),
            ("conversation_kind", "TEXT", true, 0),
            ("peer_id", "TEXT", true, 0),
        ],
    ),
    (
        PhoneConversationAliases,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("old_id", "TEXT", true, 2),
            ("canonical_id", "TEXT", true, 0),
        ],
    ),
    (
        TelegramReadState,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("account_ref", "TEXT", true, 2),
            ("peer_id", "TEXT", true, 3),
            ("unread_count", "INTEGER", false, 0),
            ("unread_observed_at", "REAL", false, 0),
        ],
    ),
    (
        SearchProfiles,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("conversation_id", "TEXT", true, 2),
            ("username", "TEXT", true, 0),
            ("first_name", "TEXT", true, 0),
            ("last_name", "TEXT", true, 0),
            ("phone", "TEXT", true, 0),
        ],
    ),
    (
        ContactNames,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("source", "TEXT", true, 2),
            ("sender", "TEXT", true, 3),
            ("name", "TEXT", true, 0),
            ("is_explicit", "INTEGER", true, 0),
        ],
    ),
    (
        UserPreferences,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("key", "TEXT", true, 2),
            ("value", "TEXT", true, 0),
        ],
    ),
    (
        WorkspacePolicyDefaults,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("conversation_kind", "TEXT", true, 2),
            ("enabled", "INTEGER", true, 0),
        ],
    ),
    (
        WorkspaceChatRules,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("conversation_id", "TEXT", true, 2),
            ("action", "TEXT", true, 0),
            ("reason", "TEXT", true, 0),
        ],
    ),
    (
        WorkspaceExclusions,
        false,
        &[
            ("user_id", "TEXT", true, 1),
            ("conversation_id", "TEXT", true, 2),
            ("reason", "TEXT", true, 0),
        ],
    ),
    (
        WorkspaceEvents,
        false,
        &[
            // Exact SQLite INTEGER PRIMARY KEY reports notnull=0.
            ("seq", "INTEGER", false, 1),
            ("user_id", "TEXT", true, 0),
            ("source", "TEXT", true, 0),
            ("message_id", "TEXT", true, 0),
            ("conversation_id", "TEXT", true, 0),
            ("eligible", "INTEGER", true, 0),
        ],
    ),
];

fn schema_versions(db: &Connection) -> rusqlite::Result<(i64, i64)> {
    Ok((
        db.query_row("PRAGMA main.schema_version", [], |row| row.get(0))?,
        db.query_row("PRAGMA temp.schema_version", [], |row| row.get(0))?,
    ))
}

fn inspect_schema(db: &Connection) -> Result<ReadCoreSchemaFacts, ReadSchemaUnavailable> {
    let unavailable = |_| ReadSchemaUnavailable::MetadataUnavailable;
    if !db.is_readonly("main").map_err(unavailable)? {
        return Err(ReadSchemaUnavailable::MainNotReadOnly);
    }
    let before = schema_versions(db).map_err(unavailable)?;
    // Fixed table/column names only, bound as values to read-only metadata
    // table-valued PRAGMAs. Do not select user/content/credential rows.
    let mut table = db
        .prepare("SELECT type,wr FROM pragma_table_list(?1) WHERE schema=?2")
        .map_err(unavailable)?;
    let mut column = db
        .prepare(
            r#"SELECT type,"notnull",pk,hidden
                FROM pragma_table_xinfo(?1,'main') WHERE name=?2"#,
        )
        .map_err(unavailable)?;
    let mut issues = Vec::new();
    for &(required, needs_rowid, columns) in REQUIRED {
        let name = required.name();
        let main: Option<(String, i64)> = table
            .query_row(params![name, "main"], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(unavailable)?;
        let Some((kind, without_rowid)) = main else {
            issues.push(ReadSchemaIssue::MissingTable(required));
            continue;
        };
        // Unqualified existing read queries must not resolve a temp object
        // in place of their main table. An attached table cannot fill a
        // missing main table. Messages rely on the actual implicit rowid.
        let temp: Option<String> = table
            .query_row(params![name, "temp"], |row| row.get(0))
            .optional()
            .map_err(unavailable)?;
        let rowid_shadow = if needs_rowid {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo(?1,'main')
                  WHERE name='rowid' COLLATE NOCASE)",
                [name],
                |row| row.get::<_, bool>(0),
            )
            .map_err(unavailable)?
        } else {
            false
        };
        // table_xinfo does not expose a column's collation. The actual
        // selected Python schema uses no explicit COLLATE declarations and
        // the unqualified owner/id equality joins expect default BINARY
        // semantics. An explicit collation is conservatively incompatible:
        // checking only PK-index collation misses column overrides. Query a
        // boolean from schema metadata, not DDL text or any stored values.
        let explicit_collation: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
                WHERE type='table' AND name=?1 COLLATE NOCASE
                  AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
                [name],
                |row| row.get(0),
            )
            .map_err(unavailable)?;
        // Checking ordinals of required columns alone cannot establish the
        // complete primary key if an additional column extends it. Missing
        // members still receive the existing per-column diagnostics below.
        let pk_members: i64 = db
            .query_row(
                "SELECT count(*) FROM pragma_table_xinfo(?1,'main') WHERE pk>0",
                [name],
                |row| row.get(0),
            )
            .map_err(unavailable)?;
        let expected_pk_members = columns.iter().filter(|spec| spec.3 > 0).count() as i64;
        if kind != "table"
            || temp.is_some()
            || (needs_rowid && without_rowid != 0)
            || pk_members > expected_pk_members
            || rowid_shadow
            || explicit_collation
        {
            issues.push(ReadSchemaIssue::IncompatibleTable(required));
            continue;
        }
        for &(name_col, declared_type, not_null, primary_key) in columns {
            let actual: Option<(String, i64, i64, i64)> = column
                .query_row(params![name, name_col], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .optional()
                .map_err(unavailable)?;
            match actual {
                None => issues.push(ReadSchemaIssue::MissingColumn(required, name_col)),
                Some((ty, nn, pk, hidden))
                    if !ty.trim().eq_ignore_ascii_case(declared_type)
                        || nn != if not_null { 1 } else { 0 }
                        || pk != primary_key
                        || hidden != 0 =>
                {
                    issues.push(ReadSchemaIssue::IncompatibleColumn(required, name_col));
                }
                Some(_) => {}
            }
        }
    }
    if schema_versions(db).map_err(unavailable)? != before {
        return Err(ReadSchemaUnavailable::SchemaChanged);
    }
    Ok(ReadCoreSchemaFacts { issues })
}

impl ReadStore {
    pub(crate) fn inspect_core_read_schema(
        &self,
    ) -> Result<ReadCoreSchemaFacts, ReadSchemaUnavailable> {
        inspect_schema(&self.connection)
    }
}

#[cfg(test)]
#[path = "core_read_schema_tests.rs"]
mod tests;

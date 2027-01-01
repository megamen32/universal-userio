//! Fixed initial legacy auth schema definition stage only.
//! No credential, account, user or token row is read or written. No bootstrap,
//! additive auth data migration, authorization decision, marker or activation.
//! Caller-owned isolated transaction; no opening of a database.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum AuthBaseSchemaError {
    NotIsolated,
    IncompatibleObject(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AuthBaseSchemaError {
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
        name: "users",
        kind: "table",
        table: "users",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.users (
                id TEXT PRIMARY KEY,
                username TEXT UNIQUE NOT NULL COLLATE NOCASE,
                password_salt BLOB NOT NULL,
                password_hash BLOB NOT NULL,
                password_iterations INTEGER NOT NULL,
                role TEXT NOT NULL,
                created_at REAL NOT NULL,
                updated_at REAL NOT NULL,
                auth_kind TEXT NOT NULL DEFAULT 'password'
            );"#,
    },
    Object {
        name: "api_tokens",
        kind: "table",
        table: "api_tokens",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.api_tokens (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                token_hash BLOB UNIQUE NOT NULL,
                created_at REAL NOT NULL,
                revoked_at REAL,
                kind TEXT NOT NULL DEFAULT 'personal',
                token_type TEXT NOT NULL DEFAULT 'access',
                expires_at REAL,
                oauth_client_id TEXT,
                scope TEXT
            );"#,
    },
    Object {
        name: "api_tokens_user_idx",
        kind: "index",
        table: "api_tokens",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.api_tokens_user_idx ON api_tokens(user_id,revoked_at);"#,
    },
    Object {
        name: "account_links",
        kind: "table",
        table: "account_links",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.account_links (
                id TEXT PRIMARY KEY, token TEXT NOT NULL, attempt TEXT NOT NULL,
                product_id TEXT NOT NULL, destination TEXT NOT NULL, expires INTEGER NOT NULL,
                ticket TEXT UNIQUE, browser TEXT, consent INTEGER DEFAULT 0,
                state TEXT DEFAULT 'awaiting_person', reason TEXT, account TEXT, name TEXT,
                premium INTEGER, host_account TEXT, login INTEGER NOT NULL DEFAULT 0, UNIQUE(token,attempt)
            );"#,
    },
    Object {
        name: "active_link",
        kind: "index",
        table: "account_links",
        ddl: r#"CREATE UNIQUE INDEX IF NOT EXISTS main.active_link ON account_links(account)
                WHERE state='connected' OR reason='logout_pending';"#,
    },
    Object {
        name: "settings",
        kind: "table",
        table: "settings",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.settings (key TEXT PRIMARY KEY,value TEXT NOT NULL);"#,
    },
    Object {
        name: "oauth_clients",
        kind: "table",
        table: "oauth_clients",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.oauth_clients (
                id TEXT PRIMARY KEY,
                secret_hash BLOB,
                redirect_uris TEXT NOT NULL,
                token_endpoint_auth_method TEXT NOT NULL,
                created_at REAL NOT NULL
            );"#,
    },
    Object {
        name: "oauth_authorization_codes",
        kind: "table",
        table: "oauth_authorization_codes",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.oauth_authorization_codes (
                code_hash BLOB PRIMARY KEY,
                user_id TEXT NOT NULL,
                client_id TEXT NOT NULL,
                redirect_uri TEXT NOT NULL,
                code_challenge TEXT,
                scope TEXT NOT NULL,
                expires_at REAL NOT NULL,
                used_at REAL
            );"#,
    },
    Object {
        name: "oauth_sessions",
        kind: "table",
        table: "oauth_sessions",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.oauth_sessions (
                session_hash BLOB PRIMARY KEY,
                user_id TEXT NOT NULL,
                expires_at REAL NOT NULL
            );"#,
    },
    Object {
        name: "web_session_tickets",
        kind: "table",
        table: "web_session_tickets",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.web_session_tickets (
                ticket_hash BLOB PRIMARY KEY,
                user_id TEXT NOT NULL,
                audience TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                expires_at REAL NOT NULL
            );"#,
    },
    Object {
        name: "visitor_sessions",
        kind: "table",
        table: "visitor_sessions",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.visitor_sessions (
                visitor_hash BLOB PRIMARY KEY,
                user_id TEXT UNIQUE NOT NULL,
                created_at REAL NOT NULL,
                last_seen REAL NOT NULL
            );"#,
    },
    Object {
        name: "login_challenges",
        kind: "table",
        table: "login_challenges",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.login_challenges (
                id TEXT PRIMARY KEY,
                channel TEXT NOT NULL,
                destination TEXT NOT NULL,
                code_hash BLOB NOT NULL,
                salt BLOB NOT NULL,
                created_at REAL NOT NULL,
                expires_at REAL NOT NULL,
                consumed_at REAL,
                attempts INTEGER NOT NULL DEFAULT 0,
                request_ip TEXT NOT NULL DEFAULT ''
            );"#,
    },
    Object {
        name: "login_challenges_destination_idx",
        kind: "index",
        table: "login_challenges",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.login_challenges_destination_idx
                ON login_challenges(channel,destination,created_at);"#,
    },
    Object {
        name: "login_challenges_ip_idx",
        kind: "index",
        table: "login_challenges",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.login_challenges_ip_idx
                ON login_challenges(request_ip,created_at);"#,
    },
    Object {
        name: "login_identities",
        kind: "table",
        table: "login_identities",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.login_identities (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                channel TEXT NOT NULL,
                identifier TEXT NOT NULL,
                display_name TEXT NOT NULL DEFAULT '',
                verified_at REAL NOT NULL,
                created_at REAL NOT NULL,
                UNIQUE(channel,identifier)
            );"#,
    },
    Object {
        name: "login_identities_user_idx",
        kind: "index",
        table: "login_identities",
        ddl: r#"CREATE INDEX IF NOT EXISTS main.login_identities_user_idx ON login_identities(user_id);"#,
    },
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), AuthBaseSchemaError> {
    if crate::migration_stage_file_matches(tx) {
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
        return Err(AuthBaseSchemaError::NotIsolated);
    }
    Ok(())
}

// Tokenize only to compare exact known fixed schema declarations. Ignore
// whitespace between tokens, never token boundaries, case or quoted content.
fn schema_tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut result = Vec::new();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        let mut token = String::from(ch);
        if ch == '\'' {
            while let Some(next) = chars.next() {
                token.push(next);
                if next == '\'' {
                    break;
                }
            }
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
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

const TOKEN_OPTIONAL_COLUMNS: &[&str] = &[
    "kind TEXT NOT NULL DEFAULT 'personal'",
    "token_type TEXT NOT NULL DEFAULT 'access'",
    "expires_at REAL",
    "oauth_client_id TEXT",
    "scope TEXT",
    "account_refs TEXT",
    "mandate_id TEXT",
    "hidden_chats TEXT",
];

fn exact_compatible_sql(object: &Object, actual: &str) -> bool {
    let canonical = object.ddl.replacen("IF NOT EXISTS main.", "", 1);
    let observed = schema_tokens(actual);
    if observed == schema_tokens(&canonical) {
        return true;
    }
    // Existing original users table and api_tokens table may predate the
    // fixed subsequent additions. Recognize only exact known prefix shapes;
    // never add a field, infer an auth value or rebuild an existing table.
    if object.name == "users" {
        return observed
            == schema_tokens(&canonical.replace(
                ",\n                auth_kind TEXT NOT NULL DEFAULT 'password'",
                "",
            ));
    }
    if object.name == "api_tokens" {
        let Some((prefix, _)) =
            canonical.split_once(",\n                kind TEXT NOT NULL DEFAULT 'personal'")
        else {
            return false;
        };
        let mut candidate = prefix.to_owned();
        if observed == schema_tokens(&format!("{candidate})")) {
            return true;
        }
        for column in TOKEN_OPTIONAL_COLUMNS {
            candidate.push(',');
            candidate.push_str(column);
            if observed == schema_tokens(&format!("{candidate})")) {
                return true;
            }
        }
    }
    false
}

fn compatible_exists(db: &Connection, object: &Object) -> Result<bool, AuthBaseSchemaError> {
    let refuse = || AuthBaseSchemaError::IncompatibleObject(object.name);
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
    if name != object.name
        || kind != object.kind
        || table != object.table
        || !exact_compatible_sql(object, &sql)
    {
        return Err(refuse());
    }
    if object.kind == "table" {
        let ordinary: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
           WHERE schema='main' AND type='table' AND name=?1 COLLATE BINARY AND wr=0 AND strict=0)",
            [object.name],
            |r| r.get(0),
        )?;
        if !ordinary {
            return Err(refuse());
        }
    }
    Ok(true)
}

/// Read only the exact existing ordinary users/settings catalogue. Missing
/// tables and unknown shapes are refusals, not a reason to initialize them.
pub(crate) fn validate_existing_owner_catalogue(
    db: &Connection,
) -> Result<(), AuthBaseSchemaError> {
    for name in ["users", "settings"] {
        let object = OBJECTS
            .iter()
            .find(|object| object.name == name)
            .ok_or(AuthBaseSchemaError::IncompatibleObject(name))?;
        if !compatible_exists(db, object)? {
            return Err(AuthBaseSchemaError::IncompatibleObject(name));
        }
    }
    Ok(())
}

fn preflight_auth_base(db: &Connection) -> Result<Vec<bool>, AuthBaseSchemaError> {
    OBJECTS
        .iter()
        .map(|object| compatible_exists(db, object))
        .collect()
}

fn apply_auth_base(db: &Connection, present: Vec<bool>) -> Result<usize, AuthBaseSchemaError> {
    let mut created = 0;
    for (object, exists) in OBJECTS.iter().zip(present) {
        if !exists {
            db.execute_batch(object.ddl)?;
            created += 1;
        }
    }
    for object in OBJECTS {
        if !compatible_exists(db, object)? {
            return Err(AuthBaseSchemaError::IncompatibleObject(object.name));
        }
    }
    Ok(created)
}

/// Execute precisely the initial fixed CREATE block, in legacy order, under
/// existing caller transaction custody. All existing objects are preflighted;
/// a failed stage releases no partial schema. Subsequent schema additions,
/// owner bootstrap and future writable custody remain separate prerequisites.
pub(crate) fn stage_auth_base_schema(
    tx: &mut Transaction<'_>,
) -> Result<usize, AuthBaseSchemaError> {
    require_isolated(tx)?;
    let present = preflight_auth_base(tx)?;
    let phase = tx.savepoint()?;
    let created = apply_auth_base(&phase, present)?;
    phase.commit()?;
    Ok(created)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct AuthSchemaOutcome {
    pub(crate) base_objects_created: usize,
    pub(crate) additive: additive::AuthAdditiveSchemaOutcome,
}

/// Exact initial auth schema CREATE then additive stage under one shared
/// savepoint. Failure in the later stage rolls back even earlier creation.
/// Only schema is initialized; no owner, grant or readiness is inferred.
pub(crate) fn stage_auth_schema(
    tx: &mut Transaction<'_>,
) -> Result<AuthSchemaOutcome, AuthBaseSchemaError> {
    require_isolated(tx)?;
    let present = preflight_auth_base(tx)?;
    let phase = tx.savepoint()?;
    let base_objects_created = apply_auth_base(&phase, present)?;
    let plan = additive::preflight(&phase)?;
    let additive = additive::apply(&phase, plan)?;
    phase.commit()?;
    Ok(AuthSchemaOutcome {
        base_objects_created,
        additive,
    })
}

#[cfg(test)]
#[path = "auth_base_schema_tests.rs"]
mod tests;

// Separate exact legacy additive phase; no owner or credential operation.
#[path = "auth_additive_schema_migration.rs"]
pub(crate) mod additive;

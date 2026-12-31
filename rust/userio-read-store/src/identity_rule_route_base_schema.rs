//! Exact empty identity/rule and enrollment/route base schema objects.
//! Never map an identity, create enrollment/rule/route rows, infer access
//! or activate provider/account routing. Caller-owned fictional transaction.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum IdentityRuleRouteBaseError {
    NotIsolated,
    IncompatibleObject(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for IdentityRuleRouteBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct Table {
    name: &'static str,
    ddl: &'static str,
}

const IDENTITY_RULES: &[Table] = &[
    Table {
        name: "identities",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.identities (
                user_id TEXT NOT NULL,source TEXT NOT NULL,external_id TEXT NOT NULL,
                identity_id TEXT NOT NULL,display_name TEXT NOT NULL,
                PRIMARY KEY(user_id,source,external_id)
            );"#,
    },
    Table {
        name: "reply_rules",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.reply_rules (
                user_id TEXT NOT NULL,identity_id TEXT NOT NULL,source TEXT NOT NULL,
                route_id TEXT NOT NULL,response_mode TEXT NOT NULL,
                PRIMARY KEY(user_id,identity_id,source)
            );"#,
    },
];
const ENROLLMENT_ROUTES: &[Table] = &[
    Table {
        name: "legacy_default_account_enrollments",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.legacy_default_account_enrollments (
                user_id TEXT NOT NULL,provider TEXT NOT NULL CHECK(provider IN ('sms','chatgpt')),
                PRIMARY KEY(user_id,provider)
            );"#,
    },
    Table {
        name: "channel_routes",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.channel_routes (
                user_id TEXT NOT NULL,source TEXT NOT NULL,route_id TEXT NOT NULL,
                PRIMARY KEY(user_id,source,route_id)
            );"#,
    },
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), IdentityRuleRouteBaseError> {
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
        return Err(IdentityRuleRouteBaseError::NotIsolated);
    }
    Ok(())
}

// Exact fixed schema tokens. Whitespace between tokens is immaterial;
// literal content, token boundaries, case and constraint order are not.
fn schema_tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut tokens = Vec::new();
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
        tokens.push(token);
    }
    if tokens.last().is_some_and(|value| value == ";") {
        tokens.pop();
    }
    tokens
}

fn compatible_exists(db: &Connection, table: &Table) -> Result<bool, IdentityRuleRouteBaseError> {
    let refuse = || IdentityRuleRouteBaseError::IncompatibleObject(table.name);
    let stored: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [table.name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, kind, tbl, sql)) = stored else {
        return Ok(false);
    };
    let Some(sql) = sql else {
        return Err(refuse());
    };
    let canonical = table.ddl.replacen("IF NOT EXISTS main.", "", 1);
    if name != table.name
        || kind != "table"
        || tbl != table.name
        || schema_tokens(&sql) != schema_tokens(&canonical)
    {
        return Err(refuse());
    }
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
        [table.name],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Err(refuse());
    }
    Ok(true)
}

fn stage_pair(
    tx: &mut Transaction<'_>,
    tables: &[Table],
) -> Result<usize, IdentityRuleRouteBaseError> {
    require_isolated(tx)?;
    let present = tables
        .iter()
        .map(|table| compatible_exists(tx, table))
        .collect::<Result<Vec<_>, _>>()?;
    let phase = tx.savepoint()?;
    let mut created = 0;
    for (table, exists) in tables.iter().zip(present) {
        if !exists {
            phase.execute_batch(table.ddl)?;
            created += 1;
        }
    }
    for table in tables {
        if !compatible_exists(&phase, table)? {
            return Err(IdentityRuleRouteBaseError::IncompatibleObject(table.name));
        }
    }
    phase.commit()?;
    Ok(created)
}

/// Adjacent legacy definitions immediately before provider_accounts.
pub(crate) fn stage_identity_reply_rules_bases(
    tx: &mut Transaction<'_>,
) -> Result<usize, IdentityRuleRouteBaseError> {
    stage_pair(tx, IDENTITY_RULES)
}

/// Adjacent legacy definitions immediately after provider_accounts. Empty
/// enrollment metadata is not an enrollment or a route authorization.
pub(crate) fn stage_enrollment_channel_routes_bases(
    tx: &mut Transaction<'_>,
) -> Result<usize, IdentityRuleRouteBaseError> {
    stage_pair(tx, ENROLLMENT_ROUTES)
}

#[cfg(test)]
#[path = "identity_rule_route_base_schema_tests.rs"]
mod tests;

//! Conservative negative subset of legacy _workspace_policy_migration.
//! The positive metadata classification, singleton/occupied-key rekey
//! ordering, eligible backfill and actual writable base proof are absent.
//! Only known duplicate identities and already-stable non-direct kinds can
//! be handled independently. This stages on an isolated caller transaction,
//! neither opens a store nor grants access, enables eligibility or commits.
use rusqlite::{params, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const MARKER: &str = "workspace_conversation_kind_backfilled_v1";
const REASON: &str = "ambiguous legacy Telegram account and peer";
const SELECT_CANDIDATES: &str =
    "SELECT user_id,id,account_ref,peer_id,conversation_kind
     FROM main.conversations WHERE source='telegram' COLLATE BINARY AND account_ref!='' AND peer_id!=''";
const MARK_UNKNOWN: &str = "UPDATE main.conversations SET conversation_kind='unknown'
     WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY
       AND source='telegram' COLLATE BINARY AND account_ref=?3 COLLATE BINARY
       AND peer_id=?4 COLLATE BINARY AND conversation_kind=?5 COLLATE BINARY";
const INSERT_EXCLUSION: &str = "INSERT OR IGNORE INTO main.workspace_exclusions
     (user_id,conversation_id,source,reason,created_at,updated_at)
     VALUES (?1,?2,'telegram',?3,?4,?4)";
const ZERO_DUPLICATE_EVENTS: &str = "UPDATE main.workspace_events SET eligible=0
     WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY AND eligible!=0";
const ZERO_STABLE_NON_DIRECT_EVENTS: &str = "UPDATE main.workspace_events SET eligible=0
     WHERE eligible!=0 AND EXISTS (SELECT 1 FROM main.conversations c
       WHERE c.user_id=workspace_events.user_id COLLATE BINARY
         AND c.id=workspace_events.conversation_id COLLATE BINARY
         AND c.conversation_kind IN ('group','channel','telegram_bot'))";

#[derive(Debug)]
pub(crate) enum WorkspaceNegativeError {
    NotIsolatedTransaction,
    IncompatibleSchema,
    InvalidClock,
    MalformedRow,
    UnexpectedWrite,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspaceNegativeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// No variant is a complete policy migration or an eligibility authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceNegativeStage {
    ExistingMarkerObservedNoChange,
    PendingPositiveIdentityAndKeyOrderingProof {
        proven_duplicate_groups: usize,
        proven_duplicate_rows: usize,
        deferred_noncanonical_rows: usize,
        kinds_changed: usize,
        exclusions_added: usize,
        events_zeroed: usize,
    },
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WorkspaceNegativeError> {
    if tx.is_autocommit() {
        return Err(WorkspaceNegativeError::NotIsolatedTransaction);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(WorkspaceNegativeError::NotIsolatedTransaction);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(WorkspaceNegativeError::NotIsolatedTransaction);
    }
    Ok(())
}

type ExpectedColumn<'a> = (&'a str, &'a str, bool, i64, Option<&'a str>);

fn require_columns(
    tx: &Transaction<'_>,
    table: &str,
    expected: &[ExpectedColumn<'_>],
) -> Result<(), WorkspaceNegativeError> {
    let kind: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT type,wr,strict FROM pragma_table_list(?1)
         WHERE schema='main' AND name=?1 COLLATE BINARY",
            [table],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if kind != Some(("table".into(), 0, 0)) {
        return Err(WorkspaceNegativeError::IncompatibleSchema);
    }
    let mut statement = tx.prepare(
        r#"SELECT name,type,"notnull",pk,dflt_value,hidden FROM pragma_table_xinfo(?1,'main')"#,
    )?;
    let rows = statement
        .query_map([table], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (name, declared, required, pk, default) in expected {
        if !rows.iter().any(|row| {
            row.0 == *name
                && row.1.eq_ignore_ascii_case(declared)
                && row.2 == *required
                && row.3 == *pk
                && row.4.as_deref() == *default
                && row.5 == 0
        }) {
            return Err(WorkspaceNegativeError::IncompatibleSchema);
        }
    }
    if rows.iter().filter(|row| row.3 != 0).count()
        != expected.iter().filter(|column| column.3 != 0).count()
    {
        return Err(WorkspaceNegativeError::IncompatibleSchema);
    }
    Ok(())
}

fn require_key(
    tx: &Transaction<'_>,
    table: &str,
    origin: &str,
    expected: &[&str],
) -> Result<(), WorkspaceNegativeError> {
    let mut statement = tx.prepare(
        r#"SELECT name FROM pragma_index_list(?1,'main')
           WHERE "unique"=1 AND partial=0 AND origin=?2"#,
    )?;
    let names = statement
        .query_map([table, origin], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for name in names {
        let mut keys = tx.prepare(
            r#"SELECT name,coll,"desc" FROM pragma_index_xinfo(?1,'main')
               WHERE "key"=1 ORDER BY seqno"#,
        )?;
        let parts = keys
            .query_map([name], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if parts.len() == expected.len()
            && parts.iter().zip(expected).all(|(part, name)| {
                part.0.as_deref() == Some(*name)
                    && part.1.as_deref() == Some("BINARY")
                    && part.2 == 0
            })
        {
            return Ok(());
        }
    }
    Err(WorkspaceNegativeError::IncompatibleSchema)
}

fn verify_scope_schema(tx: &Transaction<'_>) -> Result<(), WorkspaceNegativeError> {
    require_columns(
        tx,
        "conversations",
        &[
            ("user_id", "TEXT", true, 1, None),
            ("id", "TEXT", true, 2, None),
            ("conversation_key", "TEXT", true, 0, None),
            ("source", "TEXT", true, 0, None),
            ("account_ref", "TEXT", true, 0, Some("''")),
            ("peer_id", "TEXT", true, 0, Some("''")),
            ("conversation_kind", "TEXT", true, 0, Some("'unknown'")),
        ],
    )?;
    require_key(tx, "conversations", "pk", &["user_id", "id"])?;
    require_key(tx, "conversations", "u", &["user_id", "conversation_key"])?;
    require_columns(
        tx,
        "workspace_exclusions",
        &[
            ("user_id", "TEXT", true, 1, None),
            ("conversation_id", "TEXT", true, 2, None),
            ("source", "TEXT", true, 0, None),
            ("reason", "TEXT", true, 0, Some("''")),
            ("created_at", "REAL", true, 0, None),
            ("updated_at", "REAL", true, 0, None),
        ],
    )?;
    require_key(
        tx,
        "workspace_exclusions",
        "pk",
        &["user_id", "conversation_id"],
    )?;
    require_columns(
        tx,
        "workspace_events",
        &[
            ("seq", "INTEGER", false, 1, None),
            ("user_id", "TEXT", true, 0, None),
            ("source", "TEXT", true, 0, None),
            ("message_id", "TEXT", true, 0, None),
            ("conversation_id", "TEXT", true, 0, None),
            ("eligible", "INTEGER", true, 0, Some("0")),
        ],
    )?;
    require_key(
        tx,
        "workspace_events",
        "u",
        &["user_id", "source", "message_id"],
    )?;
    // The known legacy tables have no triggers here. An unexpected trigger
    // might turn the fixed negative writes into unrelated effects.
    let triggers: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
         WHERE type='trigger' AND tbl_name COLLATE NOCASE IN ('conversations','workspace_exclusions','workspace_events'))",
        [], |row|row.get(0),
    )?;
    if triggers {
        return Err(WorkspaceNegativeError::IncompatibleSchema);
    }
    Ok(())
}

struct Candidate {
    owner: String,
    id: String,
    account: String,
    peer: String,
    kind: String,
}

fn canonical_peer(peer: &str) -> bool {
    // Conservative subset of the Python lstrip('-').isdigit() check:
    // canonical ASCII digit string with at most one leading minus. No
    // normalization, guessed peer or grouping of unsupported forms.
    let digits = peer.strip_prefix('-').unwrap_or(peer);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn plan_known_duplicates(
    rows: &[Candidate],
) -> Result<(Vec<Vec<&Candidate>>, usize), WorkspaceNegativeError> {
    let mut groups = BTreeMap::<(&str, &str, &str), Vec<&Candidate>>::new();
    let mut seen = BTreeSet::new();
    let mut deferred = 0;
    for row in rows {
        if row.owner.is_empty()
            || row.id.is_empty()
            || !seen.insert((row.owner.as_str(), row.id.as_str()))
        {
            return Err(WorkspaceNegativeError::MalformedRow);
        }
        if row.account.trim().is_empty() || !canonical_peer(&row.peer) {
            deferred += 1;
            continue;
        }
        if !matches!(
            row.kind.as_str(),
            "direct" | "group" | "channel" | "unknown" | "telegram_bot"
        ) {
            return Err(WorkspaceNegativeError::MalformedRow);
        }
        // This is a sufficient condition for the legacy ambiguous branch:
        // the earlier peer backfill only changes empty peers, and a group
        // with >1 members is ambiguous irrespective of any occupied key or
        // singleton rekey order. Do not select any occupied outsider here.
        groups
            .entry((row.owner.as_str(), row.account.as_str(), row.peer.as_str()))
            .or_default()
            .push(row);
    }
    Ok((
        groups
            .into_values()
            .filter(|group| group.len() > 1)
            .collect(),
        deferred,
    ))
}

fn read_candidates(tx: &Transaction<'_>) -> Result<Vec<Candidate>, WorkspaceNegativeError> {
    let mut statement = tx.prepare(SELECT_CANDIDATES)?;
    let rows = statement.query_map([], |row| {
        Ok(Candidate {
            owner: row.get(0)?,
            id: row.get(1)?,
            account: row.get(2)?,
            peer: row.get(3)?,
            kind: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Stage only certain negative consequences. Callers must still roll back
/// an incomplete migration or any error; no marker is written here. Stable
/// group/channel/telegram_bot kinds cannot be reclassified by the preceding
/// legacy unknown-kind pass, so this SQL is a subset of its non-direct zero.
/// Unknown singletons and occupied-key conflicts remain explicitly pending.
pub(crate) fn stage_workspace_policy_negative(
    tx: &Transaction<'_>,
    now: f64,
) -> Result<WorkspaceNegativeStage, WorkspaceNegativeError> {
    require_isolated(tx)?;
    require_columns(
        tx,
        "settings",
        &[
            ("key", "TEXT", false, 1, None),
            ("value", "TEXT", true, 0, None),
        ],
    )?;
    require_key(tx, "settings", "pk", &["key"])?;
    let marked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.settings WHERE key=?1 COLLATE BINARY)",
        [MARKER],
        |row| row.get(0),
    )?;
    if marked {
        // Exactly the observed legacy marker behavior; no new proof.
        return Ok(WorkspaceNegativeStage::ExistingMarkerObservedNoChange);
    }
    if !now.is_finite() {
        return Err(WorkspaceNegativeError::InvalidClock);
    }
    verify_scope_schema(tx)?;
    let rows = read_candidates(tx)?;
    let (duplicates, deferred) = plan_known_duplicates(&rows)?;
    let mut kinds_changed = 0;
    let mut exclusions_added = 0;
    let mut events_zeroed = 0;
    for group in &duplicates {
        for row in group {
            if row.kind != "unknown" {
                let changed = tx.execute(
                    MARK_UNKNOWN,
                    params![row.owner, row.id, row.account, row.peer, row.kind],
                )?;
                if changed != 1 {
                    return Err(WorkspaceNegativeError::UnexpectedWrite);
                }
                kinds_changed += changed;
            }
            exclusions_added +=
                tx.execute(INSERT_EXCLUSION, params![row.owner, row.id, REASON, now])?;
            let present:bool=tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM main.workspace_exclusions WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY)",
                params![row.owner,row.id],|r|r.get(0),
            )?;
            if !present {
                return Err(WorkspaceNegativeError::UnexpectedWrite);
            }
            events_zeroed += tx.execute(ZERO_DUPLICATE_EVENTS, params![row.owner, row.id])?;
        }
    }
    events_zeroed += tx.execute(ZERO_STABLE_NON_DIRECT_EVENTS, [])?;
    Ok(
        WorkspaceNegativeStage::PendingPositiveIdentityAndKeyOrderingProof {
            proven_duplicate_groups: duplicates.len(),
            proven_duplicate_rows: duplicates.iter().map(Vec::len).sum(),
            deferred_noncanonical_rows: deferred,
            kinds_changed,
            exclusions_added,
            events_zeroed,
        },
    )
}

#[cfg(test)]
#[path = "workspace_policy_negative_migration_tests.rs"]
mod tests;

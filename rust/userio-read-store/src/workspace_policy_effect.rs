//! Actual legacy workspace policy row/marker phase on the existing isolated
//! pending constructor. No owner credential or writable deployment grant is
//! derived. The parent must roll the entire constructor back on any error.
use super::{require_isolated_transaction, AdditiveFlagsError, WorkspaceFlagsStage};
use rusqlite::{params, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const MARKER: &str = "workspace_conversation_kind_backfilled_v1";
const NEGATIVE: &str = include_str!("workspace_policy_effect_eligibility_negative.sql");
const POSITIVE: &str = include_str!("workspace_policy_effect_eligibility_positive.sql");

#[derive(Debug)]
pub(crate) enum WorkspacePolicyEffectError {
    Isolation(AdditiveFlagsError),
    Storage(rusqlite::Error),
    AmbiguousPeer,
    UnsupportedKey,
    InvalidClock,
    Changed,
}
impl From<rusqlite::Error> for WorkspacePolicyEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspacePolicyEffectOutcome {
    ExistingMarker,
    Applied,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Chat {
    owner: String,
    id: String,
    key: String,
    source: String,
    account: String,
    peer: String,
    sender: String,
    kind: String,
}
fn chat_snapshot(tx: &Transaction<'_>, sql: &str) -> Result<Vec<Chat>, rusqlite::Error> {
    let mut statement = tx.prepare(sql)?;
    let rows = statement.query_map([], |r| {
        Ok(Chat {
            owner: r.get(0)?,
            id: r.get(1)?,
            key: r.get(2)?,
            source: r.get(3)?,
            account: r.get(4)?,
            peer: r.get(5)?,
            sender: r.get(6)?,
            kind: r.get(7)?,
        })
    })?;
    rows.collect()
}
fn chats(tx: &Transaction<'_>) -> Result<Vec<Chat>, rusqlite::Error> {
    chat_snapshot(tx,"SELECT user_id,id,conversation_key,source,account_ref,peer_id,sender,conversation_kind FROM main.conversations ORDER BY user_id,id")
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct Exclusion {
    owner: String,
    id: String,
    source: String,
    reason: String,
    created_bits: u64,
    updated_bits: u64,
}
fn exclusions(tx: &Transaction<'_>) -> Result<Vec<Exclusion>, rusqlite::Error> {
    let mut statement=tx.prepare("SELECT user_id,conversation_id,source,reason,created_at,updated_at FROM main.workspace_exclusions ORDER BY user_id,conversation_id")?;
    let rows = statement.query_map([], |r| {
        Ok(Exclusion {
            owner: r.get(0)?,
            id: r.get(1)?,
            source: r.get(2)?,
            reason: r.get(3)?,
            created_bits: r.get::<_, f64>(4)?.to_bits(),
            updated_bits: r.get::<_, f64>(5)?.to_bits(),
        })
    })?;
    rows.collect()
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct Event {
    sequence: i64,
    owner: String,
    source: String,
    message: String,
    chat: String,
    eligible: i64,
    reconciled: i64,
    queued: Option<u64>,
}
fn events(tx: &Transaction<'_>) -> Result<Vec<Event>, rusqlite::Error> {
    let queued:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_events','main') WHERE name='queued_at')",[],|r|r.get(0))?;
    let sql = if queued {
        "SELECT seq,user_id,source,message_id,conversation_id,eligible,reconciled,queued_at FROM main.workspace_events ORDER BY seq"
    } else {
        "SELECT seq,user_id,source,message_id,conversation_id,eligible,reconciled FROM main.workspace_events ORDER BY seq"
    };
    let mut statement = tx.prepare(sql)?;
    let rows = statement.query_map([], |r| {
        Ok(Event {
            sequence: r.get(0)?,
            owner: r.get(1)?,
            source: r.get(2)?,
            message: r.get(3)?,
            chat: r.get(4)?,
            eligible: r.get(5)?,
            reconciled: r.get(6)?,
            queued: if queued {
                Some(r.get::<_, f64>(7)?.to_bits())
            } else {
                None
            },
        })
    })?;
    rows.collect()
}

fn ambiguous_earliest(tx: &Transaction<'_>) -> Result<bool, rusqlite::Error> {
    // Refuse ambiguous earliest rows rather than choose an unproved
    // Telegram identity, matching the existing conservative proposal rule.
    tx.query_row(r#"SELECT EXISTS(SELECT 1 FROM main.conversations c
        WHERE c.source='telegram' AND c.peer_id='' AND EXISTS
         (SELECT 1 FROM main.messages m WHERE m.user_id=c.user_id AND m.conversation_id=c.id AND m.message_id GLOB '*:*')
        AND (SELECT COUNT(*) FROM main.messages m WHERE m.user_id=c.user_id
             AND m.conversation_id=c.id AND m.source='telegram'
             AND m.received_at=(SELECT MIN(t.received_at) FROM main.messages t
                      WHERE t.user_id=c.user_id AND t.conversation_id=c.id AND t.source='telegram'))>1)"#,[],|r|r.get(0))
}

type Key = (String, String);
type Group = (String, String, Vec<String>);
fn legacy_target(account: &str, peer: &str) -> Result<Option<String>, WorkspacePolicyEffectError> {
    let digits = peer.trim_start_matches('-');
    if digits.is_empty() {
        return Ok(None);
    }
    if !digits.bytes().all(|v| v.is_ascii_digit()) {
        // Python isdigit also covers Unicode numeric symbols. This audited
        // narrow execution refuses uncertain numeric identity instead of
        // minting a Telegram key or completing the policy marker.
        return if digits.chars().all(char::is_numeric) {
            Err(WorkspacePolicyEffectError::UnsupportedKey)
        } else {
            Ok(None)
        };
    }
    if peer.starts_with("--") {
        return Err(WorkspacePolicyEffectError::UnsupportedKey);
    }
    Ok(Some(format!("telegram:{account}:{peer}")))
}
fn observed_groups(
    tx: &Transaction<'_>,
    expected: &[Chat],
) -> Result<Vec<Group>, WorkspacePolicyEffectError> {
    use WorkspacePolicyEffectError::*;
    let identities: BTreeMap<_, _> = expected
        .iter()
        .map(|r| ((r.owner.as_str(), r.id.as_str()), r))
        .collect();
    let mut statement=tx.prepare("SELECT user_id,id,account_ref,peer_id,conversation_key FROM main.conversations WHERE source='telegram' AND account_ref!='' AND peer_id!=''")?;
    let rows = statement.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    let mut groups = Vec::<Group>::new();
    let mut indexes = BTreeMap::<Key, usize>::new();
    let mut seen = BTreeSet::new();
    // Exact SELECT's observed order is retained; later group occupancy is
    // evaluated after prior singleton moves just as in the Python dict loop.
    for row in rows {
        let (owner, id, account, peer, key) = row?;
        let actual = identities
            .get(&(owner.as_str(), id.as_str()))
            .ok_or(Changed)?;
        if actual.account != account
            || actual.peer != peer
            || actual.key != key
            || actual.source != "telegram"
            || !seen.insert((owner.clone(), id.clone()))
        {
            return Err(Changed);
        }
        let Some(target) = legacy_target(&account, &peer)? else {
            continue;
        };
        let group_key = (owner.clone(), target.clone());
        if let Some(index) = indexes.get(&group_key).copied() {
            groups[index].2.push(id);
        } else {
            indexes.insert(group_key, groups.len());
            groups.push((owner, target, vec![id]));
        }
    }
    Ok(groups)
}
fn clock_value(
    clock: &mut impl FnMut() -> Result<f64, WorkspacePolicyEffectError>,
) -> Result<f64, WorkspacePolicyEffectError> {
    let value = clock()?;
    if !value.is_finite() || value < 0.0 {
        return Err(WorkspacePolicyEffectError::InvalidClock);
    }
    Ok(value)
}
fn rekey(
    tx: &Transaction<'_>,
    expected: &mut [Chat],
    expected_exclusions: &mut Vec<Exclusion>,
    clock: &mut impl FnMut() -> Result<f64, WorkspacePolicyEffectError>,
) -> Result<(), WorkspacePolicyEffectError> {
    use WorkspacePolicyEffectError::*;
    let groups = observed_groups(tx, expected)?;
    let indexes: BTreeMap<_, _> = expected
        .iter()
        .enumerate()
        .map(|(i, r)| ((r.owner.clone(), r.id.clone()), i))
        .collect();
    for (owner, key, ids) in groups {
        let occupied: Option<String> = tx
            .query_row(
                "SELECT id FROM main.conversations WHERE user_id=?1 AND conversation_key=?2",
                params![owner, key],
                |r| r.get(0),
            )
            .optional()?;
        if ids.len() == 1 && (occupied.is_none() || occupied.as_deref() == Some(ids[0].as_str())) {
            let index = *indexes
                .get(&(owner.clone(), ids[0].clone()))
                .ok_or(Changed)?;
            let row = &mut expected[index];
            if tx.execute("UPDATE main.conversations SET conversation_key=?1 WHERE user_id=?2 AND id=?3 AND conversation_key=?4",
                params![key,owner,row.id,row.key])?!=1 {return Err(Changed);}
            row.key = key;
            continue;
        }
        let affected: BTreeSet<_> = ids.into_iter().chain(occupied).collect();
        for id in affected {
            let index = *indexes.get(&(owner.clone(), id.clone())).ok_or(Changed)?;
            let row = &mut expected[index];
            if tx.execute("UPDATE main.conversations SET conversation_kind='unknown' WHERE user_id=?1 AND id=?2 AND conversation_kind=?3",params![owner,id,row.kind])?!=1 {
                return Err(Changed);
            }
            row.kind = "unknown".to_owned();
            let created = clock_value(clock)?;
            let updated = clock_value(clock)?;
            let reason = "ambiguous legacy Telegram account and peer";
            let existing = expected_exclusions
                .iter()
                .any(|e| e.owner == owner && e.id == id);
            let changed=tx.execute("INSERT OR IGNORE INTO main.workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6)",
                params![owner,id,row.source,reason,created,updated])?;
            let expected_changes = if existing { 0 } else { 1 };
            if changed != expected_changes {
                return Err(Changed);
            }
            if !existing {
                expected_exclusions.push(Exclusion {
                    owner: owner.clone(),
                    id,
                    source: row.source.clone(),
                    reason: reason.to_owned(),
                    created_bits: created.to_bits(),
                    updated_bits: updated.to_bits(),
                });
            }
        }
    }
    expected_exclusions.sort_by(|a, b| (&a.owner, &a.id).cmp(&(&b.owner, &b.id)));
    Ok(())
}
fn eligibility(
    tx: &Transaction<'_>,
    expected: &mut [Event],
    positive: bool,
) -> Result<(), WorkspacePolicyEffectError> {
    use WorkspacePolicyEffectError::*;
    for (sql, prefix, from, value) in [
        (
            NEGATIVE,
            "UPDATE main.workspace_events SET eligible=0\n",
            "main.workspace_events",
            0,
        ),
        (
            POSITIVE,
            "UPDATE main.workspace_events AS e SET eligible=1\n",
            "main.workspace_events AS e",
            1,
        ),
    ] {
        if value == 1 && !positive {
            continue;
        }
        let predicate = sql.strip_prefix(prefix).ok_or(Changed)?;
        let query = format!("SELECT seq FROM {from} {predicate}");
        let mut statement = tx.prepare(&query)?;
        let rows = statement.query_map([], |r| r.get::<_, i64>(0))?;
        let selected = rows.collect::<Result<BTreeSet<_>, _>>()?;
        drop(statement);
        let mut matched = 0usize;
        for row in expected.iter_mut() {
            if selected.contains(&row.sequence) {
                row.eligible = value;
                matched += 1;
            }
        }
        if matched != selected.len() || tx.execute(sql, [])? != matched {
            return Err(Changed);
        }
    }
    Ok(())
}

/// Actual isolated policy phase. The historical marker has the same skip
/// semantics as legacy, not a permission claim. For a fresh phase, no
/// marker is written until all exact row and eligibility readbacks succeed.
pub(crate) fn stage_isolated_workspace_policy(
    tx: &Transaction<'_>,
    flags: &WorkspaceFlagsStage,
    mut clock: impl FnMut() -> Result<f64, WorkspacePolicyEffectError>,
) -> Result<WorkspacePolicyEffectOutcome, WorkspacePolicyEffectError> {
    use WorkspacePolicyEffectError::*;
    require_isolated_transaction(tx).map_err(Isolation)?;
    let marked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.settings WHERE key=?1)",
        [MARKER],
        |r| r.get(0),
    )?;
    if marked {
        return Ok(WorkspacePolicyEffectOutcome::ExistingMarker);
    }
    if ambiguous_earliest(tx)? {
        return Err(AmbiguousPeer);
    }
    let mut expected = chat_snapshot(
        tx,
        include_str!("workspace_policy_effect_expected_chats.sql"),
    )?;
    let mut expected_exclusions = exclusions(tx)?;
    let mut expected_events = events(tx)?;
    tx.execute_batch(include_str!("workspace_policy_effect_classification.sql"))?;
    if chats(tx)? != expected
        || exclusions(tx)? != expected_exclusions
        || events(tx)? != expected_events
    {
        return Err(Changed);
    }
    rekey(tx, &mut expected, &mut expected_exclusions, &mut clock)?;
    if chats(tx)? != expected
        || exclusions(tx)? != expected_exclusions
        || events(tx)? != expected_events
    {
        return Err(Changed);
    }
    eligibility(tx, &mut expected_events, flags.eligible_added)?;
    if chats(tx)? != expected
        || exclusions(tx)? != expected_exclusions
        || events(tx)? != expected_events
    {
        return Err(Changed);
    }
    if tx.execute(
        "INSERT OR IGNORE INTO main.settings(key,value) VALUES (?1,'1')",
        [MARKER],
    )? != 1
    {
        return Err(Changed);
    }
    let marker: String = tx.query_row(
        "SELECT value FROM main.settings WHERE key=?1",
        [MARKER],
        |r| r.get(0),
    )?;
    if marker != "1"
        || chats(tx)? != expected
        || exclusions(tx)? != expected_exclusions
        || events(tx)? != expected_events
    {
        return Err(Changed);
    }
    Ok(WorkspacePolicyEffectOutcome::Applied)
}

#[cfg(test)]
#[path = "workspace_policy_effect_tests.rs"]
mod tests;

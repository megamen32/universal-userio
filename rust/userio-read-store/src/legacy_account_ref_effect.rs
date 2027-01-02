//! Actual legacy account_ref row migration on the existing *isolated*
//! constructor transaction. The synthetic scope is checked before any
//! read/write. Complete minimal before/after snapshots prove the effect;
//! no production owner/commit/marker receipt or connection escapes.
use super::{
    legacy_account_ref_recovery::{
        propose_legacy_account_ref, LegacyAccountFacts, LegacyConversationFacts, RecoveryDecision,
    },
    require_isolated_transaction, ConversationSchemaMigrationError,
};
use rusqlite::{params, Transaction};

#[derive(Debug)]
pub(crate) enum LegacyAccountRefEffectError {
    Isolation(ConversationSchemaMigrationError),
    Storage(rusqlite::Error),
    InvalidFacts,
    Changed,
}

impl From<rusqlite::Error> for LegacyAccountRefEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Conversation {
    owner: String,
    id: String,
    source: Option<String>,
    account_ref: String,
}
#[derive(Debug, Eq, PartialEq)]
struct Account {
    owner: String,
    id: String,
    provider: String,
    enabled: i64,
}

fn conversations(tx: &Transaction<'_>) -> Result<Vec<Conversation>, rusqlite::Error> {
    let mut statement = tx.prepare(include_str!("legacy_account_ref_effect_conversations.sql"))?;
    let rows = statement.query_map([], |r| {
        Ok(Conversation {
            owner: r.get(0)?,
            id: r.get(1)?,
            source: r.get(2)?,
            account_ref: r.get(3)?,
        })
    })?;
    rows.collect()
}
fn accounts(tx: &Transaction<'_>) -> Result<Vec<Account>, rusqlite::Error> {
    let mut statement = tx.prepare(include_str!("legacy_account_ref_effect_accounts.sql"))?;
    let rows = statement.query_map([], |r| {
        Ok(Account {
            owner: r.get(0)?,
            id: r.get(1)?,
            provider: r.get(2)?,
            enabled: r.get(3)?,
        })
    })?;
    rows.collect()
}

/// Same exact order point as the legacy _data_schema account_ref recovery.
/// Use the existing pure deterministic proposal only in this isolated
/// transaction. It is not a production writer principal. The parent
/// pending constructor owns the transaction and rolls the entire staged
/// schema back on error; nothing here commits or advances a version.
pub(crate) fn stage_isolated_legacy_account_ref_backfill(
    tx: &Transaction<'_>,
) -> Result<usize, LegacyAccountRefEffectError> {
    use LegacyAccountRefEffectError::*;
    require_isolated_transaction(tx).map_err(Isolation)?;
    let mut expected = conversations(tx)?;
    let original_accounts = accounts(tx)?;
    let facts: Vec<_> = original_accounts
        .iter()
        .map(|account| LegacyAccountFacts {
            owner_id: &account.owner,
            id: &account.id,
            provider: &account.provider,
            enabled: account.enabled,
        })
        .collect();
    let mut changed_count = 0usize;
    for row in &mut expected {
        let target = match propose_legacy_account_ref(
            &LegacyConversationFacts {
                owner_id: &row.owner,
                conversation_id: &row.id,
                source: row.source.as_deref().unwrap_or(""),
                account_ref: &row.account_ref,
            },
            &facts,
        ) {
            RecoveryDecision::AlreadyBound | RecoveryDecision::LeaveUnbound => continue,
            RecoveryDecision::InvalidIdentityFacts => return Err(InvalidFacts),
            // This proposal remains uncommittable on a production writer.
            // Only our checked in-memory constructor owns this effect.
            RecoveryDecision::Proposed(proposal) => proposal.proposed_account_ref.to_owned(),
        };
        let changed = tx.execute(
            include_str!("legacy_account_ref_effect_update.sql"),
            params![target, row.owner, row.id, row.source],
        )?;
        if changed != 1 {
            return Err(Changed);
        }
        row.account_ref = target;
        changed_count += 1;
    }
    // Require the complete minimal post-state: original identities and
    // unrelated rows unchanged, every expected account_ref present, and
    // candidate account metadata unchanged. Detect ignored or trigger-
    // replaced writes and foreign-row mutations before returning.
    if conversations(tx)? != expected || accounts(tx)? != original_accounts {
        return Err(Changed);
    }
    Ok(changed_count)
}

#[cfg(test)]
#[path = "legacy_account_ref_effect_tests.rs"]
mod tests;

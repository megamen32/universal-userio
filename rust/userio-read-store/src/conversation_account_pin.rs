//! Exact local reply-account pinning for an already admitted operation.
//! No account grant, provider action, dispatch, or request admission.
//! A future caller must provide its own selected writable connection and
//! write authorization; this is never routed through the read-only runtime.
use super::lookup_conversation_identity;
use crate::AdmittedOwner;
use rusqlite::{params, Connection, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum AccountPinError {
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AccountPinError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Legacy SQLiteUserIOStore.set_conversation_account: false for a missing
/// scoped conversation or a protected account, true for the same account
/// even while a pending approval pins it. Read alias, check pending drafts
/// and immutable phone key, update, and verify exact row before commit.
pub(crate) fn pin_account(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    raw_account: &str,
) -> Result<bool, AccountPinError> {
    let account = raw_account
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'));
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(selected) = lookup_conversation_identity(&tx, owner, conversation_id)? else {
        return Ok(false);
    };
    let changed = tx.execute(
        include_str!("conversation_account_pin.sql"),
        params![owner.user_id(), selected.id, account],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    if changed != 1 {
        return Err(AccountPinError::UnexpectedReadback);
    }
    // The selected canonical id must be read back directly. Resolving it
    // through aliases again could select a different row in a chain.
    let observed: (String, String, String, String, String) = tx.query_row(
        "SELECT user_id,id,source,peer_id,account_ref FROM conversations WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), selected.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    if observed.0 != owner.user_id()
        || observed.1 != selected.id
        || observed.2 != selected.source
        || observed.3 != selected.peer_id
        || observed.4 != account
    {
        return Err(AccountPinError::UnexpectedReadback);
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "conversation_account_pin_tests.rs"]
mod tests;

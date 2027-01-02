//! Existing Gmail contact-start alias persistence for an already admitted
//! operation. No contact resolution, delivery, account grant, or authority.
//! The caller retains the verified Gmail contact and the selected writable
//! connection; this entry point cannot be reached from the read-only store.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, TransactionBehavior};
use userio_core::peer_identity::contact_address_key;

#[derive(Debug)]
pub(crate) enum ContactAliasBindError {
    InvalidAddress,
    InvalidScope,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ContactAliasBindError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Actual legacy ContactStartService.conversation binds a bare address after
/// the Gmail contact was resolved and its conversation created or reused.
/// The exact retained owner, returned conversation id, source and account
/// all have to select the same existing row. The alias writes no authority;
/// it only associates the owner's normalized key with that conversation.
pub(crate) fn bind_gmail_contact_address(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    raw_address: &str,
    conversation_id: &str,
    source: &str,
    account_ref: &str,
) -> Result<(), ContactAliasBindError> {
    use ContactAliasBindError::*;
    let address = contact_address_key(raw_address).ok_or(InvalidAddress)?;
    if conversation_id.is_empty()
        || account_ref.is_empty()
        || !(source == "gmail"
            || source
                .strip_prefix("gmail:")
                .is_some_and(|alias| !alias.is_empty()))
    {
        return Err(InvalidScope);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        include_str!("contact_address_alias_bind.sql"),
        params![
            owner.user_id(),
            address,
            conversation_id,
            source,
            account_ref
        ],
    )?;
    if changed == 0 {
        return Err(InvalidScope);
    }
    if changed != 1 {
        return Err(UnexpectedReadback);
    }
    {
        let mut statement = tx.prepare(include_str!("contact_address_alias_bind_readback.sql"))?;
        let mut rows = statement.query(params![
            owner.user_id(),
            address,
            conversation_id,
            source,
            account_ref
        ])?;
        let observed = rows.next()?.ok_or(UnexpectedReadback)?;
        let observed: (String, String, String, String, String) = (
            observed.get(0)?,
            observed.get(1)?,
            observed.get(2)?,
            observed.get(3)?,
            observed.get(4)?,
        );
        if rows.next()?.is_some()
            || observed.0 != owner.user_id()
            || observed.1 != address
            || observed.2 != conversation_id
            || observed.3 != source
            || observed.4 != account_ref
        {
            return Err(UnexpectedReadback);
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "contact_address_alias_bind_tests.rs"]
mod tests;

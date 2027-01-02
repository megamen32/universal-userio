//! Exact selected existing modern Gmail (provider=email) account source.
//! A retained read slot is not a write/ingress grant.
use super::{configured_connected_poll_source::SelectedEmailSlot, VerifiedConfiguredOwner};
use crate::ReadStore;
use rusqlite::params;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GmailConnectedError {
    MissingBinding,
    Incompatible,
    Changed,
}
type Error = GmailConnectedError;
#[derive(Eq, PartialEq)]
struct GmailRow {
    user_id: String,
    account_id: String,
    display_name: String,
    reference: String,
}
fn observe(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    slot: &SelectedEmailSlot<'_, '_, '_>,
) -> Result<GmailRow, Error> {
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    let identity = owner
        .current_identity(store)
        .map_err(|_| Error::MissingBinding)?;
    let mut statement=store.connection.prepare("SELECT user_id,id,provider,display_name,can_read,enabled,credential_ref FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::MissingBinding)?;
    let mut rows = statement
        .query(params![identity.user_id(), slot.account_id()])
        .map_err(|_| Error::MissingBinding)?;
    let row = rows
        .next()
        .map_err(|_| Error::Changed)?
        .ok_or(Error::MissingBinding)?;
    let user_id: String = row.get(0).map_err(|_| Error::Incompatible)?;
    let account_id: String = row.get(1).map_err(|_| Error::Incompatible)?;
    let provider: String = row.get(2).map_err(|_| Error::Incompatible)?;
    let display_name: String = row.get(3).map_err(|_| Error::Incompatible)?;
    let read: i64 = row.get(4).map_err(|_| Error::Incompatible)?;
    let enabled: i64 = row.get(5).map_err(|_| Error::Incompatible)?;
    let reference: String = row.get(6).map_err(|_| Error::Incompatible)?;
    let account_valid = account_id.strip_prefix("email:").is_some_and(|s| {
        s.len() == 28
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    });
    let reference_valid = reference.strip_prefix("connector:").is_some_and(|s| {
        (24..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    if user_id != identity.user_id()
        || account_id != slot.account_id()
        || provider != "email"
        || read != 1
        || enabled != 1
        || !account_valid
        || !reference_valid
        || display_name.is_empty()
        || display_name.chars().any(char::is_control)
        || rows.next().map_err(|_| Error::Changed)?.is_some()
    {
        return Err(Error::Incompatible);
    }
    drop(rows);
    drop(statement);
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    Ok(GmailRow {
        user_id,
        account_id,
        display_name,
        reference,
    })
}
pub(crate) struct RetainedGmailImap<'a, 'owner, 'store> {
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedEmailSlot<'a, 'owner, 'store>,
    row: GmailRow,
}
pub(crate) fn retain_selected_gmail<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedEmailSlot<'a, 'owner, 'store>,
) -> Result<RetainedGmailImap<'a, 'owner, 'store>, Error> {
    let row = observe(store, owner, &slot)?;
    Ok(RetainedGmailImap {
        store,
        owner,
        slot,
        row,
    })
}
impl RetainedGmailImap<'_, '_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), Error> {
        if observe(self.store, self.owner, &self.slot)? != self.row {
            return Err(Error::Changed);
        }
        Ok(())
    }
    pub(crate) fn read_cursor(&self) -> Result<Option<String>, Error> {
        self.recheck()?;
        let key = format!("source_cursor:{}", self.row.account_id);
        let mut statement=self.store.connection.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::MissingBinding)?;
        let mut rows = statement
            .query(params![self.row.user_id, key])
            .map_err(|_| Error::MissingBinding)?;
        let result = rows
            .next()
            .map_err(|_| Error::Changed)?
            .map(|row| row.get::<_, String>(0).map_err(|_| Error::Incompatible))
            .transpose()?;
        if rows.next().map_err(|_| Error::Changed)?.is_some() {
            return Err(Error::Incompatible);
        }
        drop(rows);
        drop(statement);
        self.recheck()?;
        Ok(result)
    }
}
#[cfg(all(target_os = "linux", feature = "gmail-native-imap"))]
#[path = "configured_gmail_connected_vault.rs"]
#[allow(dead_code)]
mod configured_gmail_connected_vault;

#[cfg(all(target_os = "linux", feature = "gmail-native-imap"))]
pub(crate) use configured_gmail_connected_vault::run_selected_gmail_slot;

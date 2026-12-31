//! Already admitted owner, exact selected native SMS registration metadata.
//! The legacy gateway-account category is not a provider credential, scope
//! grant, transport binding, ingress sink or authorization to acknowledge.
use super::PublicAccountRow;
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegisteredNativeSmsError {
    ReadOnlyRequired,
    ScopeMismatch,
    MissingAccount,
    AmbiguousAccount,
    Changed,
    StoreUnavailable,
}

pub(crate) struct RegisteredNativeSmsAccount<'s> {
    store: &'s ReadStore,
    owner_id: String,
    account: PublicAccountRow,
}

fn same_row(left: &PublicAccountRow, right: &PublicAccountRow) -> bool {
    left.id == right.id
        && left.provider == right.provider
        && left.display_name == right.display_name
        && left.can_read == right.can_read
        && left.can_reply == right.can_reply
        && left.enabled == right.enabled
}

fn observe(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    row: &PublicAccountRow,
) -> Result<PublicAccountRow, RegisteredNativeSmsError> {
    use RegisteredNativeSmsError::*;
    // Existing legacy native branch selected enabled native category. Require
    // an already read-capable public row too; this narrower source cannot
    // manufacture read capability from the category itself.
    if owner.user_id().is_empty()
        || row.id.is_empty()
        || row.provider != "sms"
        || !row.enabled
        || !row.can_read
    {
        return Err(ScopeMismatch);
    }
    let connection = &store.connection;
    let query_only: bool = connection
        .query_row("PRAGMA query_only", [], |record| record.get(0))
        .map_err(|_| StoreUnavailable)?;
    if !query_only
        && !connection
            .is_readonly("main")
            .map_err(|_| StoreUnavailable)?
    {
        return Err(ReadOnlyRequired);
    }
    // Existing store.accounts orders by id; legacy poll picks the first
    // enabled native SMS category. Do not select or export credential_ref.
    // Read exactly the first category plus one collision check, no real
    // discovery, provider scope derivation, or device/credential retrieval.
    let mut statement = connection
        .prepare(
            "SELECT user_id,id,provider,display_name,can_read,can_reply,enabled
         FROM main.provider_accounts
         WHERE user_id=?1 COLLATE BINARY AND provider='sms' COLLATE BINARY
           AND enabled=1 AND typeof(credential_ref)='text'
           AND credential_ref='sms-native:default' COLLATE BINARY
         ORDER BY id COLLATE BINARY LIMIT 2",
        )
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![owner.user_id()])
        .map_err(|_| StoreUnavailable)?;
    let Some(record) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingAccount);
    };
    let stored_owner: String = record.get(0).map_err(|_| StoreUnavailable)?;
    let can_read: i64 = record.get(4).map_err(|_| StoreUnavailable)?;
    let can_reply: i64 = record.get(5).map_err(|_| StoreUnavailable)?;
    let enabled: i64 = record.get(6).map_err(|_| StoreUnavailable)?;
    if !matches!(can_read, 0 | 1) || !matches!(can_reply, 0 | 1) || enabled != 1 {
        return Err(Changed);
    }
    let stored = PublicAccountRow {
        id: record.get(1).map_err(|_| StoreUnavailable)?,
        provider: record.get(2).map_err(|_| StoreUnavailable)?,
        display_name: record.get(3).map_err(|_| StoreUnavailable)?,
        can_read: can_read == 1,
        can_reply: can_reply == 1,
        enabled: enabled == 1,
    };
    if let Some(second) = rows.next().map_err(|_| StoreUnavailable)? {
        let second_id: String = second.get(1).map_err(|_| StoreUnavailable)?;
        if second_id == stored.id {
            return Err(AmbiguousAccount);
        }
    }
    if stored_owner != owner.user_id() || stored.id != row.id {
        return Err(ScopeMismatch);
    }
    if !same_row(&stored, row) {
        return Err(Changed);
    }
    Ok(stored)
}

impl RegisteredNativeSmsAccount<'_> {
    pub(crate) fn recheck_same_registration(
        &self,
        store: &ReadStore,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<(), RegisteredNativeSmsError> {
        if !std::ptr::eq(self.store, store)
            || self.owner_id != owner.user_id()
            || self.account.id != row.id
        {
            return Err(RegisteredNativeSmsError::ScopeMismatch);
        }
        if !same_row(&self.account, row) {
            return Err(RegisteredNativeSmsError::Changed);
        }
        observe(store, owner, row).map(|_| ())
    }
}

impl ReadStore {
    pub(crate) fn observe_registered_native_sms_account(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<RegisteredNativeSmsAccount<'_>, RegisteredNativeSmsError> {
        Ok(RegisteredNativeSmsAccount {
            store: self,
            owner_id: owner.user_id().to_owned(),
            account: observe(self, owner, row)?,
        })
    }
}

#[cfg(test)]
#[path = "registered_native_sms_account_tests.rs"]
mod tests;

//! Private registration-category observation for an already admitted Matrix
//! account row. No provider credential, vault, poller, scheduling, grant or
//! route. The real connector verifier and operation-specific authorization
//! remain separate requirements.

use super::PublicAccountRow;
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegisteredMatrixAccountError {
    ReadOnlyRequired,
    ScopeMismatch,
    MissingAccount,
    AmbiguousAccount,
    RowChanged,
    NotRegistered,
    StoreUnavailable,
}

/// Exact same-store observation of the legacy registered-category relation.
/// It contains no reference value or permission and never proves credential
/// identity, validity, vault ownership or provider readiness.
pub(crate) struct RegisteredMatrixAccount<'s> {
    store: &'s ReadStore,
    owner_id: String,
    account: PublicAccountRow,
}

impl RegisteredMatrixAccount<'_> {
    /// Reobserve only the same admitted owner/account and exact public row
    /// on the previous store. A later credential verifier is still required.
    pub(crate) fn recheck_same_registration(
        &self,
        store: &ReadStore,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<(), RegisteredMatrixAccountError> {
        if !std::ptr::eq(self.store, store)
            || self.owner_id != owner.user_id()
            || self.account.id != row.id
        {
            return Err(RegisteredMatrixAccountError::ScopeMismatch);
        }
        if !same_public_row(&self.account, row) {
            return Err(RegisteredMatrixAccountError::RowChanged);
        }
        observe_row(store, owner, row).map(|_| ())
    }
}

fn same_public_row(left: &PublicAccountRow, right: &PublicAccountRow) -> bool {
    left.id == right.id
        && left.provider == right.provider
        && left.display_name == right.display_name
        && left.can_read == right.can_read
        && left.can_reply == right.can_reply
        && left.enabled == right.enabled
}

fn observe_row(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    row: &PublicAccountRow,
) -> Result<PublicAccountRow, RegisteredMatrixAccountError> {
    use RegisteredMatrixAccountError::*;
    if owner.user_id().is_empty() || row.id.is_empty() || row.provider != "matrix" {
        return Err(ScopeMismatch);
    }
    if !row.enabled {
        return Err(NotRegistered);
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

    // Existing UserAccountPoller.run selects enabled=1, provider matrix and
    // credential_ref LIKE 'connector:%'. Retain only that boolean category,
    // never select or expose the reference itself or any credential data.
    // Malformed nontext references cannot establish this observation.
    let mut statement = connection
        .prepare(
            "SELECT user_id,id,provider,display_name,can_read,can_reply,enabled,
                    CASE WHEN enabled=1 AND provider='matrix'
                              AND typeof(credential_ref)='text'
                              AND credential_ref LIKE 'connector:%'
                         THEN 1 ELSE 0 END
             FROM main.provider_accounts
             WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2",
        )
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![owner.user_id(), row.id.as_str()])
        .map_err(|_| StoreUnavailable)?;
    let Some(record) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingAccount);
    };
    let stored_owner: String = record.get(0).map_err(|_| StoreUnavailable)?;
    let stored = PublicAccountRow {
        id: record.get(1).map_err(|_| StoreUnavailable)?,
        provider: record.get(2).map_err(|_| StoreUnavailable)?,
        display_name: record.get(3).map_err(|_| StoreUnavailable)?,
        can_read: record.get::<_, i64>(4).map_err(|_| StoreUnavailable)? != 0,
        can_reply: record.get::<_, i64>(5).map_err(|_| StoreUnavailable)? != 0,
        enabled: record.get::<_, i64>(6).map_err(|_| StoreUnavailable)? != 0,
    };
    let registered: i64 = record.get(7).map_err(|_| StoreUnavailable)?;
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(AmbiguousAccount);
    }
    if stored_owner != owner.user_id() || stored.id != row.id {
        return Err(ScopeMismatch);
    }
    if !same_public_row(&stored, row) {
        return Err(RowChanged);
    }
    if registered != 1 {
        return Err(NotRegistered);
    }
    Ok(stored)
}

impl ReadStore {
    /// Existing admitted owner and already selected account row are mandatory.
    /// No account discovery, credential retrieval or new authorization.
    pub(crate) fn observe_registered_matrix_account(
        &self,
        owner: &AdmittedOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<RegisteredMatrixAccount<'_>, RegisteredMatrixAccountError> {
        let account = observe_row(self, owner, row)?;
        Ok(RegisteredMatrixAccount {
            store: self,
            owner_id: owner.user_id().to_owned(),
            account,
        })
    }
}

#[cfg(test)]
#[path = "registered_matrix_account_tests.rs"]
mod tests;

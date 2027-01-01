//! Same-store private configured-owner Telegram account read metadata.
//! Exact registered branch of legacy messenger._allow and provider condition
//! in resolve. Registry membership/history capability remains independent;
//! no credential column, token-file binding, account grant or route authority.

use super::{
    super::owner_capability_preferences::{
        ConfiguredCapabilityError, ObservedConfiguredCapabilities,
    },
    PublicAccountRow,
};
use crate::{
    configured_owner_principal::{ConfiguredOwnerError, VerifiedConfiguredOwner},
    ReadStore,
};
use rusqlite::params;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TelegramAccountReadError {
    ReadOnlyRequired,
    ScopeMismatch,
    OwnerUnavailable,
    MissingAccount,
    AmbiguousAccount,
    RowChanged,
    AccountOrUserReadDisabled,
    NotTelegram,
    CapabilityUnavailable,
    CapabilityChanged,
    StoreUnavailable,
}

/// Retained exact configured-owner receipt, same store, public account row
/// and observed capability preferences. Not a registry selection, admitted
/// owner conversion, credential category or permission. No raw getters.
pub(crate) struct ConfiguredTelegramReadAccount<'store, 'receipt> {
    store: &'store ReadStore,
    owner: &'receipt VerifiedConfiguredOwner<'store>,
    row: PublicAccountRow,
    capabilities: ObservedConfiguredCapabilities<'store, 'receipt>,
}

fn owner_error(error: ConfiguredOwnerError) -> TelegramAccountReadError {
    use ConfiguredOwnerError as Owner;
    use TelegramAccountReadError as Error;
    match error {
        Owner::ReadOnlyRequired => Error::ReadOnlyRequired,
        Owner::StoreMismatch => Error::ScopeMismatch,
        _ => Error::OwnerUnavailable,
    }
}
fn capability_error(error: ConfiguredCapabilityError) -> TelegramAccountReadError {
    match error {
        ConfiguredCapabilityError::Owner(error) => owner_error(error),
        ConfiguredCapabilityError::PreferencesChanged => {
            TelegramAccountReadError::CapabilityChanged
        }
        _ => TelegramAccountReadError::CapabilityUnavailable,
    }
}

fn same_row(left: &PublicAccountRow, right: &PublicAccountRow) -> bool {
    left.id == right.id
        && left.provider == right.provider
        && left.display_name == right.display_name
        && left.can_read == right.can_read
        && left.can_reply == right.can_reply
        && left.enabled == right.enabled
}

fn observe_row(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    row: &PublicAccountRow,
) -> Result<PublicAccountRow, TelegramAccountReadError> {
    use TelegramAccountReadError::*;
    let identity = owner.current_identity(store).map_err(owner_error)?;
    if row.id.is_empty() {
        return Err(ScopeMismatch);
    }
    // The existing accounts() truthiness of public integer flags, exact
    // owner/account readback. Never select credential_ref or infer a Matrix
    // connector category for Telegram; configured registration is separate.
    let mut statement = store
        .connection
        .prepare(
            "SELECT user_id,id,provider,display_name,can_read,can_reply,enabled
         FROM main.provider_accounts
         WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2",
        )
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement
        .query(params![identity.user_id(), row.id.as_str()])
        .map_err(|_| StoreUnavailable)?;
    let Some(record) = rows.next().map_err(|_| StoreUnavailable)? else {
        return Err(MissingAccount);
    };
    let selected_owner: String = record.get(0).map_err(|_| StoreUnavailable)?;
    let stored = PublicAccountRow {
        id: record.get(1).map_err(|_| StoreUnavailable)?,
        provider: record.get(2).map_err(|_| StoreUnavailable)?,
        display_name: record.get(3).map_err(|_| StoreUnavailable)?,
        can_read: record.get::<_, i64>(4).map_err(|_| StoreUnavailable)? != 0,
        can_reply: record.get::<_, i64>(5).map_err(|_| StoreUnavailable)? != 0,
        enabled: record.get::<_, i64>(6).map_err(|_| StoreUnavailable)? != 0,
    };
    if rows.next().map_err(|_| StoreUnavailable)?.is_some() {
        return Err(AmbiguousAccount);
    }
    if selected_owner != identity.user_id() || stored.id != row.id {
        return Err(ScopeMismatch);
    }
    if !same_row(&stored, row) {
        return Err(RowChanged);
    }
    if !stored.enabled || !stored.can_read {
        return Err(AccountOrUserReadDisabled);
    }
    owner.current_identity(store).map_err(owner_error)?;
    Ok(stored)
}

fn observe_read(
    capabilities: &ObservedConfiguredCapabilities<'_, '_>,
) -> Result<(), TelegramAccountReadError> {
    if !capabilities
        .current_values()
        .map_err(capability_error)?
        .read()
    {
        return Err(TelegramAccountReadError::AccountOrUserReadDisabled);
    }
    Ok(())
}

impl<'store, 'receipt> ConfiguredTelegramReadAccount<'store, 'receipt> {
    /// Fresh observations are from the same existing read-only store and
    /// configured receipt. Do not claim a cross-snapshot atomic grant.
    pub(crate) fn recheck_same_account(
        &self,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
        row: &PublicAccountRow,
    ) -> Result<(), TelegramAccountReadError> {
        use TelegramAccountReadError::*;
        if !std::ptr::eq(self.store, store) || !std::ptr::eq(self.owner, owner) {
            return Err(ScopeMismatch);
        }
        if !same_row(&self.row, row) {
            return Err(RowChanged);
        }
        observe_row(store, owner, row)?;
        observe_read(&self.capabilities)?;
        if row.provider != "telegram" {
            return Err(NotTelegram);
        }
        owner.current_identity(store).map_err(owner_error)?;
        Ok(())
    }
}

impl ReadStore {
    /// Exact configured-owner account/read predicate only. Existing registry
    /// snapshot and uniquely selected entry are still required; no conversion
    /// to a provider-http binding or authority across the crate boundary.
    pub(crate) fn observe_configured_telegram_read_account<'store, 'receipt>(
        &'store self,
        owner: &'receipt VerifiedConfiguredOwner<'store>,
        row: &PublicAccountRow,
    ) -> Result<ConfiguredTelegramReadAccount<'store, 'receipt>, TelegramAccountReadError> {
        let stored = observe_row(self, owner, row)?;
        let capabilities = self
            .observe_configured_capabilities(owner)
            .map_err(capability_error)?;
        observe_read(&capabilities)?;
        if stored.provider != "telegram" {
            return Err(TelegramAccountReadError::NotTelegram);
        }
        // Fresh exact same row and owner check after capability observation.
        observe_row(self, owner, &stored)?;
        Ok(ConfiguredTelegramReadAccount {
            store: self,
            owner,
            row: stored,
            capabilities,
        })
    }
}

#[path = "configured_telegram_registry_entry.rs"]
pub(super) mod registry_entry;

#[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite",feature="raw-http-transport",feature="telegram-native-registry-http"))]
#[path = "configured_telegram_voice_download.rs"]
pub(crate) mod voice_retry_download;


#[cfg(test)]
#[path = "configured_telegram_account_read_tests.rs"]
mod tests;

#[cfg(unix)]
pub(crate) use registry_entry::{
    AuthenticatedPassiveTelegram, ConfiguredPassiveInboundRegistry, PassiveInboundError,
};

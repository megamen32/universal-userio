//! Same-crate retained configured Telegram account and exact fixed registry
//! process snapshot. No caller-selected entry, raw endpoint/token path,
//! credential, connector handle, route, permission or dispatch is exposed.
//! This is an ordinary metadata predecessor; private fixed consumers still
//! establish actual capability discovery and protected credential/path custody.
use super::{ConfiguredTelegramReadAccount, TelegramAccountReadError};

#[path = "../../userio-core/src/registry_process_snapshot.rs"]
mod snapshot;
use snapshot::{SelectedRegistryProcessConfig, SelectionError, UniqueHttpEntryMetadata};

// Exact fixed legacy local factory names used by both passive registration and voice read.
pub(super) const LOCAL_ADAPTERS: &[&str] = &[
    "matrix",
    "matrix-reply",
    "whatsapp",
    "whatsapp-reply",
    "max-reply",
    "dion-history",
    "vk-history",
    "vk-reply",
    "yandex-reply",
    "gmail-reply",
    "chatgpt-reply",
    "sms-reply",
    "dion-reply",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RegistryEntryError {
    Account(TelegramAccountReadError),
    SourceUnavailable,
    MissingBinding,
    AmbiguousEntry,
    NotHttpEntry,
    ScopeMismatch,
    EntryChanged,
}

fn entry_error(error: SelectionError) -> RegistryEntryError {
    match error {
        SelectionError::MissingBinding => RegistryEntryError::MissingBinding,
        SelectionError::AmbiguousEntry => RegistryEntryError::AmbiguousEntry,
        SelectionError::NotHttpEntry => RegistryEntryError::NotHttpEntry,
        SelectionError::ScopeMismatch => RegistryEntryError::ScopeMismatch,
        _ => RegistryEntryError::SourceUnavailable,
    }
}

/// Actual fixed process source available only within the private configured
/// account path. Uncalled; no environment access occurs in source tests.
pub(super) fn select_registry_snapshot(
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, RegistryEntryError> {
    snapshot::select_current_process_registry_config(declared_local_adapters).map_err(entry_error)
}

/// Exact existing configured-account receipt and one unique configured entry
/// shape on the same retained process snapshot. No value getters, Debug,
/// serialization, provider-http conversion or credential authorization.
pub(super) struct RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot> {
    account: &'account ConfiguredTelegramReadAccount<'store, 'owner>,
    snapshot: &'snapshot SelectedRegistryProcessConfig,
    entry: UniqueHttpEntryMetadata,
}

impl<'store, 'owner> ConfiguredTelegramReadAccount<'store, 'owner> {
    /// Derive the exact account key from its retained verified source, never
    /// from a caller argument. Multiple configured entries need actual
    /// registered capability discovery, not guessed ordinal selection.
    pub(super) fn retain_unique_registry_entry<'account, 'snapshot>(
        &'account self,
        snapshot: &'snapshot SelectedRegistryProcessConfig,
    ) -> Result<RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>, RegistryEntryError>
    {
        self.recheck_same_account(self.store, self.owner, &self.row)
            .map_err(RegistryEntryError::Account)?;
        let identity = self
            .owner
            .current_identity(self.store)
            .map_err(|e| RegistryEntryError::Account(super::owner_error(e)))?;
        let entry = snapshot
            .unique_http_entry_metadata(identity.user_id(), &self.row.id)
            .map_err(entry_error)?;
        self.recheck_same_account(self.store, self.owner, &self.row)
            .map_err(RegistryEntryError::Account)?;
        Ok(RetainedRegistryEntry {
            account: self,
            snapshot,
            entry,
        })
    }
}

impl RetainedRegistryEntry<'_, '_, '_, '_> {
    /// Fresh owner/account/capability recheck and exact same immutable
    /// snapshot/slot/limits. Never a dispatch ticket or token-file binding.
    pub(super) fn recheck_same_entry(
        &self,
        account: &ConfiguredTelegramReadAccount<'_, '_>,
        snapshot: &SelectedRegistryProcessConfig,
    ) -> Result<(), RegistryEntryError> {
        if !std::ptr::eq(account, self.account) || !std::ptr::eq(snapshot, self.snapshot) {
            return Err(RegistryEntryError::ScopeMismatch);
        }
        let current = account.retain_unique_registry_entry(snapshot)?;
        if current.entry != self.entry {
            return Err(RegistryEntryError::EntryChanged);
        }
        Ok(())
    }
}

#[cfg(unix)]
#[path = "configured_telegram_registry_token.rs"]
mod token_custody;

#[cfg(test)]
#[path = "configured_telegram_registry_entry_tests.rs"]
mod tests;

#[cfg(unix)]
pub(crate) use token_custody::{
    AuthenticatedPassiveTelegram, ConfiguredPassiveInboundRegistry, PassiveInboundError,
};

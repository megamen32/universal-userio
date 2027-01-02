//! Fixed application startup source for the ordinary registry configuration
//! in ConnectorRegistry.from_environment (USERIO_CONNECTORS_V1). Dormant:
//! no runtime caller or verified owner/account/entry witness producer exists.
//! This never enumerates environment, exports raw endpoint/token-file data,
//! opens a file, constructs a connector or creates a registry/route grant.

use super::OpaqueRegistryConfig;

#[cfg(test)]
use std::ffi::OsString;

#[path = "../../userio-core/src/registry_process_snapshot.rs"]
mod snapshot;
#[cfg(test)]
use snapshot::{select_process, CONFIG_NAME};
pub(super) use snapshot::{SelectedRegistryProcessConfig, SelectionError};

/// The only maintained fixed-name selector is the shared source module.
pub(super) fn select_current_process_registry_config(
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    snapshot::select_current_process_registry_config(declared_local_adapters)
}

/// Private witness for the already independently verified current deployment
/// owner/account and exact registry entry. There is deliberately no constructor
/// from request fields, structural config, or raw owner/account assertions.
/// The actual trusted producer is missing; tests supply fictional witnesses.
pub(super) struct CurrentOwnerAccountEntry<'a> {
    selected: &'a SelectedRegistryProcessConfig,
    owner_ref: &'a str,
    account_ref: &'a str,
    entry_slot: usize,
}

impl SelectedRegistryProcessConfig {
    /// Retain the exact selected HTTP entry as opaque constructor input only.
    /// No checked config facts, token ownership, descriptor or permission are
    /// minted here. Missing actual current owner/account witness stays blocked.
    pub(super) fn retain_http_entry<'a>(
        &'a self,
        witness: Option<&CurrentOwnerAccountEntry<'a>>,
    ) -> Result<OpaqueRegistryConfig<'a>, SelectionError> {
        let witness = witness.ok_or(SelectionError::MissingBinding)?;
        if !std::ptr::eq(self, witness.selected)
            || witness.owner_ref.is_empty()
            || witness.account_ref.is_empty()
        {
            return Err(SelectionError::ScopeMismatch);
        }
        let source = self.retain_exact_http_entry(
            witness.owner_ref,
            witness.account_ref,
            witness.entry_slot,
        )?;
        Ok(OpaqueRegistryConfig {
            owner_ref: source.owner_ref,
            account_ref: source.account_ref,
            entry_slot: source.entry_slot,
            endpoint: source.endpoint,
            token_file: source.token_file,
            max_bytes: source.max_bytes,
            max_index: source.max_index,
        })
    }
}

#[cfg(test)]
#[path = "registry_http_process_source_tests.rs"]
mod tests;

//! Fixed application startup source for the ordinary registry configuration
//! in ConnectorRegistry.from_environment (USERIO_CONNECTORS_V1). Dormant:
//! no runtime caller or verified owner/account/entry witness producer exists.
//! This never enumerates environment, exports raw endpoint/token-file data,
//! opens a file, constructs a connector or creates a registry/route grant.

use super::OpaqueRegistryConfig;
use serde_json::Value;
use std::ffi::OsString;
use userio_core::{exact_registry_http_entry_limits, validate_registry_config_shape};

const CONFIG_NAME: &str = "USERIO_CONNECTORS_V1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SelectionError {
    SourceUnavailable,
    InvalidText,
    InvalidJson,
    InvalidShape,
    MissingBinding,
    ScopeMismatch,
    EntryMissing,
    NotHttpEntry,
}

/// No raw config access or Debug. Keep the exact immutable selected JSON and
/// predeclared local factory names solely to revalidate the same entry shape.
pub(super) struct SelectedRegistryProcessConfig {
    entries: Value,
    declared_local_adapters: Vec<String>,
}

/// Actual fixed process source entry, deliberately uncalled. Only the exact
/// legacy name is selected, never the entire process environment.
pub(super) fn select_current_process_registry_config(
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    select_process(|name| Ok(std::env::var_os(name)), declared_local_adapters)
}

fn select_process(
    mut select: impl FnMut(&str) -> Result<Option<OsString>, SelectionError>,
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    let raw = select(CONFIG_NAME)?
        .map(OsString::into_string)
        .transpose()
        .map_err(|_| SelectionError::InvalidText)?;
    // Legacy os.environ.get(..., '[]'): absent distinct from empty/malformed.
    let entries = serde_json::from_str(raw.as_deref().unwrap_or("[]"))
        .map_err(|_| SelectionError::InvalidJson)?;
    validate_registry_config_shape(&entries, declared_local_adapters)
        .map_err(|_| SelectionError::InvalidShape)?;
    Ok(SelectedRegistryProcessConfig {
        entries,
        declared_local_adapters: declared_local_adapters
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
    })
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
        let row = self
            .entries
            .as_array()
            .and_then(|rows| rows.get(witness.entry_slot))
            .and_then(Value::as_object)
            .ok_or(SelectionError::EntryMissing)?;
        let owner = row
            .get("user_id")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        let account = row
            .get("account_ref")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        if owner != witness.owner_ref || account != witness.account_ref {
            return Err(SelectionError::ScopeMismatch);
        }
        let local: Vec<&str> = self
            .declared_local_adapters
            .iter()
            .map(String::as_str)
            .collect();
        let (max_bytes, max_index) = exact_registry_http_entry_limits(
            &self.entries,
            &local,
            owner,
            account,
            witness.entry_slot,
        )
        .map_err(|_| SelectionError::InvalidShape)?
        .ok_or(SelectionError::NotHttpEntry)?;
        // Exact same structurally validated HTTP entry; no alternate slot,
        // normalization, endpoint getter, credential read or file operation.
        let endpoint = row
            .get("url")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        let token_file = row
            .get("token_file")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        Ok(OpaqueRegistryConfig {
            owner_ref: owner,
            account_ref: account,
            entry_slot: witness.entry_slot,
            endpoint,
            token_file,
            max_bytes,
            max_index,
        })
    }
}

#[cfg(test)]
#[path = "registry_http_process_source_tests.rs"]
mod tests;

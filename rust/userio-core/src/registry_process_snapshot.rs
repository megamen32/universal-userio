//! One maintained fixed USERIO_CONNECTORS_V1 source for private consumers in
//! read-store and provider-http. Included as source, not a public core module.
//! No caller-selected env name, raw config getter or credential authority.
use serde_json::Value;
use std::ffi::OsString;
use userio_core::{exact_registry_http_entry_limits, validate_registry_config_shape};

pub(super) const CONFIG_NAME: &str = "USERIO_CONNECTORS_V1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectionError {
    SourceUnavailable,
    InvalidText,
    InvalidJson,
    InvalidShape,
    MissingBinding,
    ScopeMismatch,
    EntryMissing,
    NotHttpEntry,
    AmbiguousEntry,
}

/// No raw config access or Debug. Keep the exact immutable selected JSON and
/// predeclared local factory names solely to revalidate the same entry shape.
pub(crate) struct SelectedRegistryProcessConfig {
    pub(super) entries: Value,
    pub(super) declared_local_adapters: Vec<String>,
}

/// Actual fixed process source entry, deliberately uncalled. Only the exact
/// legacy name is selected, never the entire process environment.
pub(super) fn select_current_process_registry_config(
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    select_process(|name| Ok(std::env::var_os(name)), declared_local_adapters)
}

pub(super) fn select_process(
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

/// Internal nonsecret exact entry position and configured read limits, not a
/// selected connector, account grant, credential or HTTP transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct UniqueHttpEntryMetadata {
    pub slot: usize,
    pub max_bytes: u64,
    pub max_index: u64,
}

impl SelectedRegistryProcessConfig {
    /// Only a uniquely configured entry can be retained without the actual
    /// registered capability discovery producer. Do not select one connector
    /// from multiple entries or infer a linked fallback from missing config.
    pub(super) fn unique_http_entry_metadata(
        &self,
        owner: &str,
        account: &str,
    ) -> Result<UniqueHttpEntryMetadata, SelectionError> {
        let rows = self
            .entries
            .as_array()
            .ok_or(SelectionError::InvalidShape)?;
        let mut selected = None;
        for (slot, row) in rows.iter().enumerate() {
            if row.get("user_id").and_then(Value::as_str) == Some(owner)
                && row.get("account_ref").and_then(Value::as_str) == Some(account)
            {
                if selected.replace(slot).is_some() {
                    return Err(SelectionError::AmbiguousEntry);
                }
            }
        }
        let slot = selected.ok_or(SelectionError::MissingBinding)?;
        let local: Vec<&str> = self
            .declared_local_adapters
            .iter()
            .map(String::as_str)
            .collect();
        let (max_bytes, max_index) =
            exact_registry_http_entry_limits(&self.entries, &local, owner, account, slot)
                .map_err(|_| SelectionError::InvalidShape)?
                .ok_or(SelectionError::NotHttpEntry)?;
        Ok(UniqueHttpEntryMetadata {
            slot,
            max_bytes,
            max_index,
        })
    }
}

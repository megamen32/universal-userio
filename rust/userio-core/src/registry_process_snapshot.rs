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
#[derive(Clone, Copy, Eq, PartialEq)]
enum SelectionOrigin {
    UnverifiedInput,
    FixedCurrentProcess,
    #[cfg(test)]
    FictionalProcessFixture,
}

pub(crate) struct SelectedRegistryProcessConfig {
    entries: Value,
    declared_local_adapters: Vec<String>,
    origin: SelectionOrigin,
}

/// Actual fixed process source entry, deliberately uncalled. Only the exact
/// legacy name is selected, never the entire process environment.
pub(super) fn select_current_process_registry_config(
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    let mut selected = select_process(|name| Ok(std::env::var_os(name)), declared_local_adapters)?;
    selected.origin = SelectionOrigin::FixedCurrentProcess;
    Ok(selected)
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
        origin: SelectionOrigin::UnverifiedInput,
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

impl SelectedRegistryProcessConfig {
    /// Actual documented operator-controlled process source only. A JSON
    /// snapshot from arbitrary input is not the fixed backend selection.
    fn has_fixed_process_origin(&self) -> bool {
        match self.origin {
            SelectionOrigin::FixedCurrentProcess => true,
            SelectionOrigin::UnverifiedInput => false,
            #[cfg(test)]
            SelectionOrigin::FictionalProcessFixture => true,
        }
    }
}

/// Fictional source marker is compiled only in native tests, never a
/// production constructor or a way to bless request-supplied configuration.
#[cfg(test)]
pub(super) fn select_fictional_process_fixture(
    select: impl FnMut(&str) -> Result<Option<OsString>, SelectionError>,
    declared_local_adapters: &[&str],
) -> Result<SelectedRegistryProcessConfig, SelectionError> {
    let mut selected = select_process(select, declared_local_adapters)?;
    selected.origin = SelectionOrigin::FictionalProcessFixture;
    Ok(selected)
}

/// Internal exact same-entry constructor metadata for the previous private
/// provider-http caller. No public raw output or mutable snapshot access.
pub(super) struct PrivateHttpEntry<'a> {
    pub(super) owner_ref: &'a str,
    pub(super) account_ref: &'a str,
    pub(super) entry_slot: usize,
    pub(super) endpoint: &'a str,
    pub(super) token_file: &'a str,
    pub(super) max_bytes: u64,
    pub(super) max_index: u64,
}

impl SelectedRegistryProcessConfig {
    pub(super) fn retain_exact_http_entry(
        &self,
        owner: &str,
        account: &str,
        slot: usize,
    ) -> Result<PrivateHttpEntry<'_>, SelectionError> {
        let row = self
            .entries
            .as_array()
            .and_then(|rows| rows.get(slot))
            .and_then(Value::as_object)
            .ok_or(SelectionError::EntryMissing)?;
        let stored_owner = row
            .get("user_id")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        let stored_account = row
            .get("account_ref")
            .and_then(Value::as_str)
            .ok_or(SelectionError::InvalidShape)?;
        if stored_owner != owner || stored_account != account {
            return Err(SelectionError::ScopeMismatch);
        }
        let local: Vec<&str> = self
            .declared_local_adapters
            .iter()
            .map(String::as_str)
            .collect();
        let (max_bytes, max_index) =
            exact_registry_http_entry_limits(&self.entries, &local, owner, account, slot)
                .map_err(|_| SelectionError::InvalidShape)?
                .ok_or(SelectionError::NotHttpEntry)?;
        Ok(PrivateHttpEntry {
            owner_ref: stored_owner,
            account_ref: stored_account,
            entry_slot: slot,
            endpoint: row
                .get("url")
                .and_then(Value::as_str)
                .ok_or(SelectionError::InvalidShape)?,
            token_file: row
                .get("token_file")
                .and_then(Value::as_str)
                .ok_or(SelectionError::InvalidShape)?,
            max_bytes,
            max_index,
        })
    }

    /// Private retained-source reference for the same-crate protected reader
    /// only. No raw export outside the immediate private consumer, no caller
    /// path, no token read or grant. Unverified generic input stays blocked.
    pub(super) fn protected_token_file_reference(
        &self,
        owner: &str,
        account: &str,
        entry: UniqueHttpEntryMetadata,
    ) -> Result<&str, SelectionError> {
        if !self.has_fixed_process_origin() {
            return Err(SelectionError::MissingBinding);
        }
        if self.unique_http_entry_metadata(owner, account)? != entry {
            return Err(SelectionError::ScopeMismatch);
        }
        let selected = self.retain_exact_http_entry(owner, account, entry.slot)?;
        let reference = selected.token_file;
        // Documentation requires a distinct token per registration. Reject
        // exact reference overlap before opening any selected file.
        let rows = self
            .entries
            .as_array()
            .ok_or(SelectionError::InvalidShape)?;
        if rows.iter().enumerate().any(|(slot, row)| {
            slot != entry.slot && row.get("token_file").and_then(Value::as_str) == Some(reference)
        }) {
            return Err(SelectionError::AmbiguousEntry);
        }
        Ok(reference)
    }

    /// Private token-file collision boundary for the exact actual process
    /// registry. This does not select a connector or expose bearer values.
    pub(super) fn registered_token_file_references(&self) -> Result<Vec<&str>, SelectionError> {
        if !self.has_fixed_process_origin() {
            return Err(SelectionError::MissingBinding);
        }
        let rows = self
            .entries
            .as_array()
            .ok_or(SelectionError::InvalidShape)?;
        Ok(rows
            .iter()
            .filter_map(|row| row.get("token_file").and_then(Value::as_str))
            .collect())
    }

    /// The fixed startup registry is immutable. Rotating actual token files
    /// is permitted; replacing process registration is not a request grant.
    pub(super) fn recheck_current_process(&self) -> Result<(), SelectionError> {
        if !self.has_fixed_process_origin() {
            return Err(SelectionError::MissingBinding);
        }
        let local: Vec<&str> = self
            .declared_local_adapters
            .iter()
            .map(String::as_str)
            .collect();
        let current = select_current_process_registry_config(&local)?;
        if current.entries != self.entries {
            return Err(SelectionError::ScopeMismatch);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fixture_entries(&self) -> &Value {
        &self.entries
    }
}

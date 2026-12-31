//! Nonsecret structural predecessor of ConnectorRegistry.from_environment.
//! Caller must provide the already admitted application configuration shape,
//! not MCP input or live environment access. URL/token-file fields are only
//! checked for being nonempty strings, never returned, interpreted or opened.
//! HTTP constructor validation and local factory success remain separate;
//! this plan is not a registry binding, credential, grant or route.

use serde_json::Value;

pub(crate) const DEFAULT_HTTP_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HTTP_BYTES: u64 = 20 * 1024 * 1024;
const DEFAULT_HTTP_INDEX: u64 = 99;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DownloadLimits {
    pub max_bytes: u64,
    pub max_index: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EntryKind<'a> {
    HttpShapeRequiresConstructorValidation,
    LocalShapeRequiresFactory { declared_adapter: &'a str },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EntryMetadata<'a> {
    pub input_slot: usize,
    pub kind: EntryKind<'a>,
    pub limits: DownloadLimits,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AccountGroup<'a> {
    pub owner_ref: &'a str,
    pub account_ref: &'a str,
    pub entries: Vec<EntryMetadata<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfigError {
    InvalidConfiguration,
    InvalidHttpDownloadPolicy,
    MissingUserId,
    MissingAccountRef,
}

fn policy(bytes: Option<&Value>, index: Option<&Value>) -> Result<DownloadLimits, ConfigError> {
    let max_bytes = match bytes {
        None => DEFAULT_HTTP_BYTES,
        Some(v) => v
            .as_u64()
            .filter(|v| (1..=MAX_HTTP_BYTES).contains(v))
            .ok_or(ConfigError::InvalidHttpDownloadPolicy)?,
    };
    let max_index = match index {
        None => DEFAULT_HTTP_INDEX,
        Some(v) => v
            .as_u64()
            .filter(|v| *v <= DEFAULT_HTTP_INDEX)
            .ok_or(ConfigError::InvalidHttpDownloadPolicy)?,
    };
    Ok(DownloadLimits {
        max_bytes,
        max_index,
    })
}

fn policy_key(key: &str) -> bool {
    matches!(key, "http_download_max_bytes" | "http_download_max_index")
}

/// Preserve exact nonempty string tests (no trim or guessed account), fixed
/// key sets, local declaration membership, and per-owner/account encounter
/// order. An empty input does not create an explicit configured account key;
/// explicit empty keys from other application registrars are separate facts.
pub(crate) fn plan<'a>(
    entries: &'a Value,
    declared_local_adapters: &'a [&'a str],
) -> Result<Vec<AccountGroup<'a>>, ConfigError> {
    let rows = entries
        .as_array()
        .ok_or(ConfigError::InvalidConfiguration)?;
    let mut groups: Vec<AccountGroup<'a>> = Vec::new();
    for (input_slot, row) in rows.iter().enumerate() {
        let row = row.as_object().ok_or(ConfigError::InvalidConfiguration)?;
        // Legacy validates optional policy first, before inspecting field shapes.
        let limits = policy(
            row.get("http_download_max_bytes"),
            row.get("http_download_max_index"),
        )?;
        let fields: Vec<_> = row.iter().filter(|(key, _)| !policy_key(key)).collect();
        if fields
            .iter()
            .any(|(_, value)| !value.as_str().is_some_and(|s| !s.is_empty()))
        {
            return Err(ConfigError::InvalidConfiguration);
        }
        let owner = row
            .get("user_id")
            .and_then(Value::as_str)
            .ok_or(ConfigError::MissingUserId)?;
        let account = row
            .get("account_ref")
            .and_then(Value::as_str)
            .ok_or(ConfigError::MissingAccountRef)?;
        let has = |key| fields.iter().any(|(name, _)| name.as_str() == key);
        let kind = if fields.len() == 4 && has("url") && has("token_file") {
            EntryKind::HttpShapeRequiresConstructorValidation
        } else if fields.len() == 3 && has("adapter") {
            let adapter = row
                .get("adapter")
                .and_then(Value::as_str)
                .ok_or(ConfigError::InvalidConfiguration)?;
            let declared_adapter = declared_local_adapters
                .iter()
                .copied()
                .find(|name| *name == adapter)
                .ok_or(ConfigError::InvalidConfiguration)?;
            EntryKind::LocalShapeRequiresFactory { declared_adapter }
        } else {
            return Err(ConfigError::InvalidConfiguration);
        };
        let metadata = EntryMetadata {
            input_slot,
            kind,
            limits,
        };
        if let Some(group) = groups
            .iter_mut()
            .find(|g| g.owner_ref == owner && g.account_ref == account)
        {
            group.entries.push(metadata);
        } else {
            groups.push(AccountGroup {
                owner_ref: owner,
                account_ref: account,
                entries: vec![metadata],
            });
        }
    }
    Ok(groups)
}

fn error_code(error: ConfigError) -> &'static str {
    match error {
        ConfigError::InvalidConfiguration => "invalid connector configuration",
        ConfigError::InvalidHttpDownloadPolicy => "invalid_http_download_policy",
        ConfigError::MissingUserId => "missing_user_id",
        ConfigError::MissingAccountRef => "missing_account_ref",
    }
}

/// Pure nonsecret cross-crate shape check. It returns no configured account,
/// endpoint, path, credential, executable config or permission.
pub fn validate_registry_config_shape(
    entries: &Value,
    declared_local_adapters: &[&str],
) -> Result<(), &'static str> {
    plan(entries, declared_local_adapters)
        .map(|_| ())
        .map_err(error_code)
}

/// Pure exact-entry HTTP limit lookup for the caller's already retained
/// configuration snapshot and scoped owner/account/index. No raw fields or
/// account identity are returned. This is not a verified binding or grant.
pub fn exact_registry_http_entry_limits(
    entries: &Value,
    declared_local_adapters: &[&str],
    owner: &str,
    account: &str,
    slot: usize,
) -> Result<Option<(u64, u64)>, &'static str> {
    let groups = plan(entries, declared_local_adapters).map_err(error_code)?;
    Ok(groups
        .iter()
        .find(|g| g.owner_ref == owner && g.account_ref == account)
        .and_then(|g| {
            g.entries.iter().find(|e| {
                e.input_slot == slot
                    && matches!(e.kind, EntryKind::HttpShapeRequiresConstructorValidation)
            })
        })
        .map(|e| (e.limits.max_bytes, e.limits.max_index)))
}

#[cfg(test)]
#[path = "connector_registry_config_metadata_tests.rs"]
mod tests;

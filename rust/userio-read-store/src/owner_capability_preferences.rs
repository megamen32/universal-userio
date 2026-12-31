//! Read-only display of the four legacy owner capability preferences.
//! Output is local status metadata only. It never establishes read/send/
//! subscribe/download authority, changes a setting, or invokes an effect.
use super::owner_send_preference::project_capability_status;
use crate::{
    configured_owner_principal::{ConfiguredOwnerError, VerifiedConfiguredOwner},
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) fn read_capabilities(store: &ReadStore, owner: &AdmittedOwner<'_>) -> Result<Value> {
    // All four fixed preferences and the one legacy fallback share a single
    // owner-scoped SQLite snapshot; no caller-selected key or default owner.
    let mut stmt = store.connection.prepare(
        "SELECT key,value FROM user_preferences WHERE user_id=?1 AND key IN (
            'capability:read','capability:subscribe','capability:download',
            'capability:send','send_enabled'
         )",
    )?;
    let rows = stmt.query_map(params![owner.user_id()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut raw = BTreeMap::new();
    for row in rows {
        let (key, value) = row?;
        raw.insert(key, value);
    }
    let values = project_values(&raw);
    Ok(json!({
        "read": values.read(),
        "subscribe": values.subscribe(),
        "download": values.download(),
        "send": values.send(),
    }))
}

/// Observed preference status only. Fields are private, with no constructor,
/// serialization, grant conversion or request/admission interpretation.
pub(crate) struct ObservedCapabilityValues {
    read: bool,
    subscribe: bool,
    download: bool,
    send: bool,
}

impl ObservedCapabilityValues {
    pub(crate) fn read(&self) -> bool {
        self.read
    }
    pub(crate) fn subscribe(&self) -> bool {
        self.subscribe
    }
    pub(crate) fn download(&self) -> bool {
        self.download
    }
    pub(crate) fn send(&self) -> bool {
        self.send
    }
}

fn project_values(raw: &BTreeMap<String, String>) -> ObservedCapabilityValues {
    let field = |key: &str| raw.get(key).map(String::as_str);
    // An explicitly empty capability:send still overrides its fallback.
    let send = field("capability:send").or_else(|| field("send_enabled"));
    ObservedCapabilityValues {
        read: project_capability_status(field("capability:read")),
        subscribe: project_capability_status(field("capability:subscribe")),
        download: project_capability_status(field("capability:download")),
        send: project_capability_status(send),
    }
}

#[derive(Debug)]
pub(crate) enum ConfiguredCapabilityError {
    Owner(ConfiguredOwnerError),
    StoreUnavailable,
    MalformedPreferences,
    PreferencesChanged,
}

impl From<ConfiguredOwnerError> for ConfiguredCapabilityError {
    fn from(error: ConfiguredOwnerError) -> Self {
        Self::Owner(error)
    }
}

// Explicit main identity and exact binary owner/fixed key selection. Do not
// infer an owner/key from a request, read unrelated preferences or accept
// duplicate/malformed rows; absence of a *valid* fixed row is legacy default.
const CONFIGURED_CAPABILITY_SQL: &str = "SELECT user_id,key,value FROM main.user_preferences
    WHERE user_id=?1 COLLATE BINARY AND key COLLATE BINARY IN (
        'capability:read','capability:subscribe','capability:download',
        'capability:send','send_enabled'
    )";

const CONFIGURED_CAPABILITY_TABLE_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM pragma_table_list('user_preferences')
              WHERE schema='main' AND type='table' AND name='user_preferences' COLLATE BINARY),
                EXISTS(SELECT 1 FROM pragma_table_list('user_preferences') WHERE schema='temp')";
const CONFIGURED_CAPABILITY_SCHEMA_SQL: &str =
    "SELECT (SELECT count(*) FROM pragma_table_xinfo('user_preferences','main') WHERE pk>0),
                    EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
                      AND name='user_preferences' COLLATE BINARY
                      AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)";
const CONFIGURED_CAPABILITY_COLUMN_SQL: &str = r#"SELECT type,"notnull",pk,hidden
                    FROM pragma_table_xinfo('user_preferences','main') WHERE name=?1 COLLATE BINARY"#;

// Metadata-only validator shared with the verified stored self display.
pub(crate) fn validate_preference_schema(
    db: &Connection,
) -> std::result::Result<(), ConfiguredCapabilityError> {
    use ConfiguredCapabilityError::*;
    let (main_table, temp_shadow): (bool, bool) = db
        .query_row(CONFIGURED_CAPABILITY_TABLE_SQL, [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(|_| StoreUnavailable)?;
    if !main_table || temp_shadow {
        return Err(MalformedPreferences);
    }
    // A malformed preference schema must not impersonate an absent row,
    // whose valid legacy default is enabled. Check just this fixed schema
    // dependency inside the same read snapshot, not any unrelated table.
    let (pk_members, explicit_collation): (i64, bool) = db
        .query_row(CONFIGURED_CAPABILITY_SCHEMA_SQL, [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(|_| StoreUnavailable)?;
    if pk_members != 2 || explicit_collation {
        return Err(MalformedPreferences);
    }
    for (name, pk_member) in [("user_id", 1), ("key", 2), ("value", 0)] {
        let facts: (String, i64, i64, i64) = db
            .query_row(CONFIGURED_CAPABILITY_COLUMN_SQL, [name], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(|_| MalformedPreferences)?;
        if !facts.0.trim().eq_ignore_ascii_case("TEXT")
            || (facts.1, facts.2, facts.3) != (1, pk_member, 0)
        {
            return Err(MalformedPreferences);
        }
    }
    Ok(())
}

fn strict_preference_rows(
    db: &Connection,
    owner_id: &str,
) -> std::result::Result<BTreeMap<String, String>, ConfiguredCapabilityError> {
    use ConfiguredCapabilityError::*;
    validate_preference_schema(db)?;
    let mut statement = db
        .prepare(CONFIGURED_CAPABILITY_SQL)
        .map_err(|_| StoreUnavailable)?;
    let mut rows = statement.query([owner_id]).map_err(|_| StoreUnavailable)?;
    let mut raw = BTreeMap::new();
    while let Some(row) = rows.next().map_err(|_| StoreUnavailable)? {
        let selected_owner: String = row.get(0).map_err(|_| MalformedPreferences)?;
        let key: String = row.get(1).map_err(|_| MalformedPreferences)?;
        let value: String = row.get(2).map_err(|_| MalformedPreferences)?;
        if selected_owner != owner_id
            || !matches!(
                key.as_str(),
                "capability:read"
                    | "capability:subscribe"
                    | "capability:download"
                    | "capability:send"
                    | "send_enabled"
            )
            || raw.insert(key, value).is_some()
        {
            return Err(MalformedPreferences);
        }
    }
    Ok(raw)
}

// Only selected connected worker identity consumes this same-connection
// preference projection; it never creates an HTTP or sender principal.
pub(crate) fn connected_read_preference(db:&Connection, owner_id:&str)
    -> std::result::Result<bool,ConfiguredCapabilityError> {
    Ok(observed_direct_capabilities(db,owner_id)?.read())
}
pub(crate) fn observed_direct_capabilities(db:&Connection,owner_id:&str)
    ->std::result::Result<ObservedCapabilityValues,ConfiguredCapabilityError> {
    Ok(project_values(&strict_preference_rows(db,owner_id)?))
}

fn observe_same_store_snapshot(
    store: &ReadStore,
    receipt: &VerifiedConfiguredOwner<'_>,
) -> std::result::Result<BTreeMap<String, String>, ConfiguredCapabilityError> {
    use ConfiguredCapabilityError::StoreUnavailable;
    // Refuse wrong store/stale configured row before even opening a snapshot.
    receipt.current_identity(store)?;
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| StoreUnavailable)?;
    let identity = receipt.current_identity(store)?;
    let raw = strict_preference_rows(&snapshot, identity.user_id())?;
    // The observed owner and preference rows are from the same SQLite
    // snapshot. Recheck the existing receipt in it and after commit; the
    // result remains an observation, never a promise about later requests.
    receipt.current_identity(store)?;
    snapshot.commit().map_err(|_| StoreUnavailable)?;
    receipt.current_identity(store)?;
    Ok(raw)
}

/// Opaque observation binds the existing configured receipt and the same
/// store. It cannot be constructed from booleans or exposed independently of
/// those facts. Subsequent consumers must reobserve before reading values.
pub(crate) struct ObservedConfiguredCapabilities<'store, 'receipt> {
    store: &'store ReadStore,
    receipt: &'receipt VerifiedConfiguredOwner<'store>,
    raw: BTreeMap<String, String>,
}

impl ObservedConfiguredCapabilities<'_, '_> {
    /// Fresh same-store read and exact preference comparison. A changed
    /// configured row or any changed fixed preference refuses this old
    /// observation; only a new observation can report the new status.
    pub(crate) fn current_values(
        &self,
    ) -> std::result::Result<ObservedCapabilityValues, ConfiguredCapabilityError> {
        let fresh = observe_same_store_snapshot(self.store, self.receipt)?;
        if fresh != self.raw {
            return Err(ConfiguredCapabilityError::PreferencesChanged);
        }
        Ok(project_values(&fresh))
    }
}

impl ReadStore {
    /// Observe the exact fixed preference projection inside an already held,
    /// actual same-store read transaction. No nested transaction, alternate
    /// owner, request-supplied booleans or capability/admission constructor.
    pub(crate) fn configured_capabilities_in_snapshot(
        &self,
        receipt: &VerifiedConfiguredOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> std::result::Result<ObservedCapabilityValues, ConfiguredCapabilityError> {
        if !std::ptr::eq(&self.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(ConfiguredCapabilityError::StoreUnavailable);
        }
        let identity = receipt.current_identity(self)?;
        let raw = strict_preference_rows(snapshot, identity.user_id())?;
        receipt.current_identity(self)?;
        Ok(project_values(&raw))
    }

    /// This read-only observation requires the existing validated receipt.
    /// No identity constructor, credential comparison, authorization decision,
    /// capability mask, runtime ticket or route activation occurs here.
    pub(crate) fn observe_configured_capabilities<'store, 'receipt>(
        &'store self,
        receipt: &'receipt VerifiedConfiguredOwner<'store>,
    ) -> std::result::Result<
        ObservedConfiguredCapabilities<'store, 'receipt>,
        ConfiguredCapabilityError,
    > {
        Ok(ObservedConfiguredCapabilities {
            store: self,
            receipt,
            raw: observe_same_store_snapshot(self, receipt)?,
        })
    }
}

#[cfg(test)]
#[path = "configured_capability_observation_tests.rs"]
mod configured_observation_tests;

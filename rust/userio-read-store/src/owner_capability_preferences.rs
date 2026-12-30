//! Read-only display of the four legacy owner capability preferences.
//! Output is local status metadata only. It never establishes read/send/
//! subscribe/download authority, changes a setting, or invokes an effect.
use super::owner_send_preference::project_capability_status;
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Result};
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
    let field = |key: &str| raw.get(key).map(String::as_str);
    // An explicitly empty capability:send still overrides its fallback.
    let send = field("capability:send").or_else(|| field("send_enabled"));
    Ok(json!({
        "read": project_capability_status(field("capability:read")),
        "subscribe": project_capability_status(field("capability:subscribe")),
        "download": project_capability_status(field("capability:download")),
        "send": project_capability_status(send),
    }))
}

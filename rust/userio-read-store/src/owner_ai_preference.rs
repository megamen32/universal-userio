//! Owner-scoped local read of the existing automatic AI pause preference.
//! Fixed storage mutation is private and separate from any personal-login
//! operation admission. No generic key, grant, model operation or dispatch.

use super::owner_reading_preference::{
    write_fixed_bool, FixedOwnerPreference, FixedPreferenceWriteError,
};
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension, Result};

fn project_paused(value: Option<&str>) -> bool {
    // Match SQLiteUserIOStore.automatic_ai_paused: absent is "0", and only
    // the exact persisted string "1" means paused.
    value.unwrap_or("0") == "1"
}

pub(super) fn read_paused(store: &ReadStore, owner: &AdmittedOwner<'_>) -> Result<bool> {
    let value: Option<String> = store
        .connection
        .query_row(
            "SELECT value FROM user_preferences WHERE user_id=?1 AND key='automatic_ai_paused'",
            params![owner.user_id()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(project_paused(value.as_deref()))
}

/// Existing personal-login-only POST /v1/preferences/ai storage operation.
/// The actual caller must already have verified the non-service principal,
/// exact paused boolean payload, owner and writable store. The GET
/// runtime does not provide that proof; no service-token route is activated.
#[allow(dead_code)]
pub(super) fn write_paused(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    paused: bool,
    now: f64,
) -> std::result::Result<bool, FixedPreferenceWriteError> {
    write_fixed_bool(
        connection,
        owner,
        FixedOwnerPreference::AiPause,
        paused,
        now,
    )
}

#[cfg(test)]
#[path = "owner_ai_preference_write_tests.rs"]
mod tests;

//! Owner-scoped local read of the one existing reading preference.
//! Fixed-key local read and write for an already admitted owner. The write
//! requires the caller's selected writable connection and operation admission;
//! this module does not activate a transport, issue admission, or grant rights.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension, Result, TransactionBehavior};

fn project_auto_read(value: Option<&str>) -> bool {
    // Existing Python GET defaults to the exact string "true" when absent.
    // Other persisted strings (including empty or upper-case) are false.
    value.unwrap_or("true") == "true"
}

pub(super) fn read_auto_read(store: &ReadStore, owner: &AdmittedOwner<'_>) -> Result<bool> {
    let value: Option<String> = store
        .connection
        .query_row(
            "SELECT value FROM user_preferences WHERE user_id=?1 AND key='auto_read'",
            params![owner.user_id()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(project_auto_read(value.as_deref()))
}

#[derive(Debug)]
#[allow(dead_code)] // Private until the actual admitted writer is composed.
pub(super) enum FixedPreferenceWriteError {
    InvalidClock,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for FixedPreferenceWriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Only the two existing fixed boolean preference storage effects. No generic
/// preference key, permission name, account, model, or resource selector.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(super) enum FixedOwnerPreference {
    Reading,
    AiPause,
}

/// Shared exact fixed-key transaction. Each caller retains its own existing
/// write operation admission (the AI pause caller additionally requires
/// personal login) and selected writable store custody. This helper never
/// decides principal kind, grants rights, or transitions from the GET runtime.
#[allow(dead_code)]
pub(super) fn write_fixed_bool(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    preference: FixedOwnerPreference,
    enabled: bool,
    now: f64,
) -> std::result::Result<bool, FixedPreferenceWriteError> {
    use FixedPreferenceWriteError::*;
    if !now.is_finite() {
        return Err(InvalidClock);
    }
    let (value, write_sql, read_sql) = match preference {
        FixedOwnerPreference::Reading => (
            if enabled { "true" } else { "false" },
            include_str!("owner_reading_preference_write.sql"),
            "SELECT value,updated_at FROM user_preferences WHERE user_id=?1 AND key='auto_read'",
        ),
        FixedOwnerPreference::AiPause => (
            if enabled { "1" } else { "0" },
            include_str!("owner_ai_preference_write.sql"),
            "SELECT value,updated_at FROM user_preferences WHERE user_id=?1 AND key='automatic_ai_paused'",
        ),
    };
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(write_sql, params![owner.user_id(), value, now])?;
    if changed != 1 {
        return Err(UnexpectedReadback);
    }
    let observed: (String, f64) = tx.query_row(read_sql, params![owner.user_id()], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    if observed.0 != value || observed.1 != now {
        return Err(UnexpectedReadback);
    }
    tx.commit()?;
    Ok(enabled)
}

/// Persist the exact legacy POST reading preference only. Its existing
/// actual owner operation admission must precede selected writable storage.
#[allow(dead_code)]
pub(super) fn write_auto_read(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    enabled: bool,
    now: f64,
) -> std::result::Result<bool, FixedPreferenceWriteError> {
    write_fixed_bool(
        connection,
        owner,
        FixedOwnerPreference::Reading,
        enabled,
        now,
    )
}

#[cfg(test)]
#[path = "owner_reading_preference_tests.rs"]
mod tests;

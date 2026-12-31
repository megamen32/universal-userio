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
pub(super) enum ReadingPreferenceWriteError {
    InvalidClock,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ReadingPreferenceWriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Persist the exact legacy POST reading preference only. The caller retains
/// operation admission and writable store custody; this is not a transition
/// from the GET-only runtime. No generic key, owner hint, or capability input.
///
/// Same INSERT OR REPLACE semantics as the legacy store, with the key fixed
/// at the SQL boundary and readback inside the same immediate transaction.
/// Return the requested boolean only after the row is verified and committed.
#[allow(dead_code)]
pub(super) fn write_auto_read(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    enabled: bool,
    now: f64,
) -> std::result::Result<bool, ReadingPreferenceWriteError> {
    use ReadingPreferenceWriteError::*;
    if !now.is_finite() {
        return Err(InvalidClock);
    }
    let value = if enabled { "true" } else { "false" };
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        include_str!("owner_reading_preference_write.sql"),
        params![owner.user_id(), value, now],
    )?;
    if changed != 1 {
        return Err(UnexpectedReadback);
    }
    let observed: (String, f64) = tx.query_row(
        "SELECT value,updated_at FROM user_preferences WHERE user_id=?1 AND key='auto_read'",
        params![owner.user_id()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if observed.0 != value || observed.1 != now {
        return Err(UnexpectedReadback);
    }
    tx.commit()?;
    Ok(enabled)
}

#[cfg(test)]
#[path = "owner_reading_preference_tests.rs"]
mod tests;

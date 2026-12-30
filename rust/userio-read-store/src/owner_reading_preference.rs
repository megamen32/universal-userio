//! Owner-scoped local read of the one existing reading preference.
//! No generic key lookup, session decision, capability grant or mutation.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Result};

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

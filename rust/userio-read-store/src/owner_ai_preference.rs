//! Owner-scoped local read of the existing automatic AI pause preference.
//! No generic key lookup, grant, model operation or mutation.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Result};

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

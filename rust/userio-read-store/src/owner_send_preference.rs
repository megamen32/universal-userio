//! Read-only display of the existing owner's send preference. No permission
//! grant, capability decision, send attempt, credential or mutation.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Result};

pub(super) fn project_capability_status(value: Option<&str>) -> bool {
    // Match str(value).strip().lower() not in {'0', 'false', 'no', 'off'}.
    // Python str.strip includes U+001C..U+001F beyond Unicode White_Space.
    let text = value
        .unwrap_or("1")
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{001c}'..='\u{001f}'));
    !["0", "false", "no", "off"]
        .iter()
        .any(|disabled| text.eq_ignore_ascii_case(disabled))
}

pub(super) fn read_send_enabled(store: &ReadStore, owner: &AdmittedOwner<'_>) -> Result<bool> {
    // Existing capability:send overrides the legacy send_enabled fallback,
    // including an explicitly stored empty string. One scoped SQLite read;
    // missing rows alone select the default. Malformed storage fails closed.
    let value: Option<String> = store
        .connection
        .query_row(
            "SELECT value FROM user_preferences
         WHERE user_id=?1 AND key IN ('capability:send','send_enabled')
         ORDER BY CASE key WHEN 'capability:send' THEN 0 ELSE 1 END LIMIT 1",
            params![owner.user_id()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(project_capability_status(value.as_deref()))
}

// Test-only exact self-connection diagnostic; shares the legacy preference
// display projection, never introduces a public route or permission grant.
#[cfg(test)]
#[path = "connection_principal_fixture.rs"]
mod connection_principal_fixture;

//! Exact legacy checkpoint policy selection, not an actual WAL effect.
//! Caller-owned fictional in-memory connection only. No path, real database,
//! file checkpoint, scheduler, public route or writable authority.
use rusqlite::Connection;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WalCheckpointMode {
    Passive,
    Truncate,
}

#[derive(Debug)]
pub(crate) enum WalCheckpointPolicyError {
    UnsupportedMode,
    NotIsolated,
    Storage(rusqlite::Error),
}

impl std::fmt::Display for WalCheckpointPolicyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedMode => formatter.write_str("unsupported WAL checkpoint mode"),
            Self::NotIsolated => {
                formatter.write_str("checkpoint policy requires isolated in-memory connection")
            }
            Self::Storage(_) => {
                formatter.write_str("checkpoint policy connection metadata unavailable")
            }
        }
    }
}

impl From<rusqlite::Error> for WalCheckpointPolicyError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl WalCheckpointMode {
    fn parse(raw: Option<&str>) -> Result<Self, WalCheckpointPolicyError> {
        // Legacy's typed string input uses mode or "PASSIVE", then upper().
        // Do not trim or accept other modes. Unicode uppercase matters for
        // the long-s spelling that Python's existing upper() also accepts.
        let normalized = raw
            .filter(|value| !value.is_empty())
            .unwrap_or("PASSIVE")
            .to_uppercase();
        match normalized.as_str() {
            "PASSIVE" => Ok(Self::Passive),
            "TRUNCATE" => Ok(Self::Truncate),
            _ => Err(WalCheckpointPolicyError::UnsupportedMode),
        }
    }

    pub(crate) fn fixed_statement(self) -> &'static str {
        match self {
            Self::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Self::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        }
    }
}

/// Pure selection over an already supplied fictional connection. This
/// observes connection metadata only; it does not dispatch the statement.
pub(crate) fn select_wal_checkpoint_policy(
    connection: &Connection,
    raw: Option<&str>,
) -> Result<WalCheckpointMode, WalCheckpointPolicyError> {
    let mode = WalCheckpointMode::parse(raw)?;
    let memory: i64 = connection.query_row(
        "SELECT count(*) FROM pragma_database_list WHERE name='main' AND file=''",
        [],
        |row| row.get(0),
    )?;
    let total: i64 =
        connection.query_row("SELECT count(*) FROM pragma_database_list", [], |row| {
            row.get(0)
        })?;
    if memory != 1 || total != 1 {
        return Err(WalCheckpointPolicyError::NotIsolated);
    }
    Ok(mode)
}

/// Legacy's SQLite result is three integers: busy, log frames, checkpointed
/// frames. Preserve all values (including negative sentinels), and the exact
/// no-row fallback. No execution or interpretation of an unknown outcome.
pub(crate) fn map_wal_checkpoint_result(row: Option<(i64, i64, i64)>) -> (i64, i64, i64) {
    row.unwrap_or((0, 0, 0))
}

#[cfg(test)]
#[path = "wal_checkpoint_policy_tests.rs"]
mod tests;

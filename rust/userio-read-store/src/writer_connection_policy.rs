//! Legacy connection tuning only; not writer permission or startup readiness.
//! Actual environment ownership, durable WAL connection and custody are absent.
//! The private executable fixture stage accepts only isolated memory SQLite.
use crate::read_contract::decimal;
use rusqlite::Connection;
use std::time::Duration;

const BUSY: (i64, i64, i64) = (30_000, 1_000, 120_000);
const AUTOCHECKPOINT: (i64, i64, i64) = (1_000, 100, 100_000);
const JOURNAL_LIMIT: (i64, i64, i64) = (64 * 1024 * 1024, 1024 * 1024, 4 * 1024 * 1024 * 1024);
const REQUEST_JOURNAL_MODE: &str = "PRAGMA journal_mode=WAL";
const MEMORY_JOURNAL_MODE: &str = "memory";
const SYNCHRONOUS_NORMAL: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectedPolicy {
    busy_timeout_ms: i64,
    wal_autocheckpoint_pages: i64,
    journal_size_limit_bytes: i64,
}

impl SelectedPolicy {
    pub(crate) fn selected_values(self) -> (i64,i64,i64) {
        (self.busy_timeout_ms, self.wal_autocheckpoint_pages, self.journal_size_limit_bytes)
    }
}

// Python 3.12 default int(str) syntax and conversion digit bound. Saturate
// magnitude at the selected maximum while validating the entire input.
fn clamped(raw: Option<&str>, (default, minimum, maximum): (i64, i64, i64)) -> i64 {
    let Some(raw) = raw else {
        return default;
    };
    let text = raw.trim();
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (0_i64, 0_usize, false);
    for c in digits.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            if count > 4300 {
                return default;
            }
            value = (10 * value + i64::from(digit)).min(maximum);
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return default;
        }
    }
    if count == 0 || !after_digit {
        return default;
    }
    (if negative { -value } else { value }).clamp(minimum, maximum)
}

/// The exact initial legacy busy setting can be selected independently of
/// the deferred journal transition and later connection settings.
pub(crate) fn select_busy_timeout(raw: Option<&str>) -> i64 {
    clamped(raw, BUSY)
}

/// These three optional strings are selected values, not an environment reader.
/// Names in legacy are USERIO_SQLITE_BUSY_TIMEOUT_MS,
/// USERIO_SQLITE_WAL_AUTOCHECKPOINT_PAGES, USERIO_SQLITE_JOURNAL_SIZE_LIMIT_BYTES.
pub(crate) fn select(
    busy_timeout_ms: Option<&str>,
    wal_autocheckpoint_pages: Option<&str>,
    journal_size_limit_bytes: Option<&str>,
) -> SelectedPolicy {
    SelectedPolicy {
        busy_timeout_ms: select_busy_timeout(busy_timeout_ms),
        wal_autocheckpoint_pages: clamped(wal_autocheckpoint_pages, AUTOCHECKPOINT),
        journal_size_limit_bytes: clamped(journal_size_limit_bytes, JOURNAL_LIMIT),
    }
}

#[derive(Debug)]
pub(crate) enum PolicyError {
    UnsupportedFixture,
    UnexpectedResult,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PolicyError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn verify_isolated_memory(connection: &Connection) -> Result<(), PolicyError> {
    if !connection.is_autocommit() {
        return Err(PolicyError::UnsupportedFixture);
    }
    // Never open a path, nor keep a filename. Only the single anonymous main
    // database is supported; ATTACH and TEMP schemas are refused.
    let isolated: bool = connection.query_row(
        "SELECT count(*)=1 AND sum(name='main' AND file='')=1 FROM pragma_database_list",
        [],
        |r| r.get(0),
    )?;
    if !isolated {
        return Err(PolicyError::UnsupportedFixture);
    }
    let mode: String = connection.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    let query_only: i64 = connection.pragma_query_value(None, "query_only", |r| r.get(0))?;
    if mode != MEMORY_JOURNAL_MODE || query_only != 0 {
        return Err(PolicyError::UnsupportedFixture);
    }
    Ok(())
}

fn read_integer(connection: &Connection, pragma: &'static str) -> Result<i64, PolicyError> {
    Ok(connection.pragma_query_value(None, pragma, |r| r.get(0))?)
}

/// Consume a caller-owned fictional in-memory connection and return that same
/// connection only after all readbacks agree. SQLite connection PRAGMAs are
/// not transactionally rollbackable, so failure drops this fixture rather than
/// handing a partially configured one back. Never call on a real connection.
/// The ordinary open-on-file WAL policy remains unproven here.
pub(crate) fn apply_isolated_memory_policy(
    connection: Connection,
    policy: SelectedPolicy,
) -> Result<Connection, PolicyError> {
    verify_isolated_memory(&connection)?;
    connection.busy_timeout(Duration::from_millis(policy.busy_timeout_ms as u64))?;
    if read_integer(&connection, "busy_timeout")? != policy.busy_timeout_ms {
        return Err(PolicyError::UnexpectedResult);
    }
    // Legacy asks SQLite for WAL also when :memory: was selected. SQLite
    // returns "memory"; never label this fixture a durable WAL writer.
    let mode: String = connection.query_row(REQUEST_JOURNAL_MODE, [], |r| r.get(0))?;
    if mode != MEMORY_JOURNAL_MODE {
        return Err(PolicyError::UnexpectedResult);
    }
    connection.execute_batch("PRAGMA synchronous=NORMAL")?;
    if read_integer(&connection, "synchronous")? != SYNCHRONOUS_NORMAL {
        return Err(PolicyError::UnexpectedResult);
    }
    connection.pragma_update(None, "wal_autocheckpoint", policy.wal_autocheckpoint_pages)?;
    if read_integer(&connection, "wal_autocheckpoint")? != policy.wal_autocheckpoint_pages {
        return Err(PolicyError::UnexpectedResult);
    }
    connection.pragma_update(None, "journal_size_limit", policy.journal_size_limit_bytes)?;
    if read_integer(&connection, "journal_size_limit")? != policy.journal_size_limit_bytes {
        return Err(PolicyError::UnexpectedResult);
    }
    Ok(connection)
}

#[cfg(test)]
#[path = "writer_connection_policy_tests.rs"]
mod tests;

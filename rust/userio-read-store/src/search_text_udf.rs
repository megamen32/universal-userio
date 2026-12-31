//! Private SQLite search scalar compatibility for fictional connection fixtures.
//! The existing persisted trigger name/arity/flags are retained. The source
//! normalization is the shared Unicode15 lexical implementation, not a local
//! approximation. No production connection selection, opening, FTS or indexing.
use rusqlite::{functions::FunctionFlags, types::ValueRef, Connection, Error};
use std::io;
use userio_core::search_raw_normalize::normalize_search_text;

fn refused(reason: &'static str) -> Error {
    Error::UserFunctionError(Box::new(io::Error::new(
        io::ErrorKind::InvalidInput,
        reason,
    )))
}

fn normalize_sql_value(value: ValueRef<'_>) -> rusqlite::Result<String> {
    match value {
        // Python normalize(None) is the same as normalize("").
        ValueRef::Null => Ok(String::new()),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| refused("search scalar requires valid UTF-8 text"))?;
            Ok(normalize_search_text(text))
        }
        // Persisted trigger expressions produce TEXT or NULL. Python object
        // stringification for other storage classes is not the text contract;
        // fail rather than produce a differently indexed value.
        _ => Err(refused("search scalar requires text or null")),
    }
}

/// Register only on a caller-owned fictional in-memory connection. This
/// prerequisite does not grant writable custody or activate persisted FTS.
pub(crate) fn register_search_text_udf(connection: &Connection) -> rusqlite::Result<()> {
    let owned: i64 = connection.query_row(
        "SELECT count(*) FROM pragma_database_list WHERE name='main' AND file=''",
        [],
        |row| row.get(0),
    )?;
    let total: i64 =
        connection.query_row("SELECT count(*) FROM pragma_database_list", [], |row| {
            row.get(0)
        })?;
    if (owned != 1 || total != 1) && !crate::migration_stage_effect_matches(connection) {
        return Err(refused(
            "search scalar fixture requires isolated in-memory connection",
        ));
    }
    connection.create_scalar_function(
        "userio_search_text",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| normalize_sql_value(context.get_raw(0)),
    )
}

#[cfg(test)]
#[path = "search_text_udf_tests.rs"]
mod tests;

#[path = "search_normalization_custody.rs"]
pub(crate) mod search_normalization_custody;

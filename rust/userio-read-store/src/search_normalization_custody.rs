//! Actual exclusive fictional search normalization registration custody.
//! The caller lends an already-owned in-memory connection exclusively.
//! No writer selection/permission, marker, FTS, corpus or activation.
use super::register_search_text_udf;
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum NormalizationCustodyError {
    NotIsolatedIdleConnection,
    PriorRegistration,
    Storage(rusqlite::Error),
    Registration(rusqlite::Error),
    RegistrationAndRollback {
        registration: rusqlite::Error,
        rollback: rusqlite::Error,
    },
    Cleanup(rusqlite::Error),
    Rollback(rusqlite::Error),
    CleanupAndRollback {
        cleanup: rusqlite::Error,
        rollback: rusqlite::Error,
    },
}

impl From<rusqlite::Error> for NormalizationCustodyError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Opaque custody of the actual successfully registered function. The
/// transaction was created from an exclusive &mut Connection borrow, not
/// from an independently supplied &mut Transaction (which could have been
/// created via unchecked_transaction using an aliased &Connection).
///
/// No Deref, transaction/connection getter, arbitrary closure or commit
/// is exposed. Future narrowly scoped operations must live inside this
/// custody boundary rather than lend out the underlying connection.
#[must_use = "close the custody scope to observe cleanup and rollback failures"]
pub(crate) struct SearchNormalizationCustody<'connection> {
    transaction: Option<Transaction<'connection>>,
}

fn require_idle_isolated(connection: &Connection) -> Result<(), NormalizationCustodyError> {
    use NormalizationCustodyError::NotIsolatedIdleConnection;
    if !connection.is_autocommit() {
        return Err(NotIsolatedIdleConnection);
    }
    let mut statement = connection.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(NotIsolatedIdleConnection);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(NotIsolatedIdleConnection);
    }
    Ok(())
}

/// Acquire only from an already-owned synthetic connection. A prior
/// registration of this name (any arity/case) is not evidence of our
/// callback and is never replaced. Success is based on actual registration
/// under exclusive Rust borrowing, not a pointer or a behavior probe.
pub(crate) fn begin_search_normalization_custody(
    connection: &mut Connection,
) -> Result<SearchNormalizationCustody<'_>, NormalizationCustodyError> {
    require_idle_isolated(connection)?;
    let prior:bool=connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",
        [],|row|row.get(0))?;
    if prior {
        return Err(NormalizationCustodyError::PriorRegistration);
    }
    let transaction = connection.transaction()?;
    if let Err(registration) = register_search_text_udf(&transaction) {
        return match transaction.rollback() {
            Ok(()) => Err(NormalizationCustodyError::Registration(registration)),
            Err(rollback) => Err(NormalizationCustodyError::RegistrationAndRollback {
                registration,
                rollback,
            }),
        };
    }
    Ok(SearchNormalizationCustody {
        transaction: Some(transaction),
    })
}

impl SearchNormalizationCustody<'_> {
    fn finish(&mut self) -> Result<(), NormalizationCustodyError> {
        let Some(transaction) = self.transaction.take() else {
            return Ok(());
        };
        // Only this registration was established by this scope. Function
        // removal is connection-local and separate from transaction rollback.
        let cleanup = transaction.remove_function("userio_search_text", 1);
        let rollback = transaction.rollback();
        match (cleanup, rollback) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) => Err(NormalizationCustodyError::Cleanup(error)),
            (Ok(()), Err(error)) => Err(NormalizationCustodyError::Rollback(error)),
            (Err(cleanup), Err(rollback)) => {
                Err(NormalizationCustodyError::CleanupAndRollback { cleanup, rollback })
            }
        }
    }

    /// The caller can reclaim its borrowed connection only after this scope
    /// ends. Explicit close reports cleanup and rollback failures distinctly.
    /// No successful close is a writer or readiness fact.
    pub(crate) fn close(mut self) -> Result<(), NormalizationCustodyError> {
        self.finish()
    }
}

impl Drop for SearchNormalizationCustody<'_> {
    fn drop(&mut self) {
        // Best effort on unwinding; explicit close is required to observe
        // cleanup errors. A later acquisition never assumes/removes a prior
        // callback left on the connection.
        let _ = self.finish();
    }
}

#[cfg(test)]
#[path = "search_normalization_custody_tests.rs"]
mod tests;

// Separate existing lexical initialization branch; no marker write or readiness.
#[path = "search_existing_init_observation.rs"]
pub(crate) mod search_existing_init_observation;

// Separate existing lexical branch + bounded backfill candidate composition.
#[path = "search_startup_backfill_compose.rs"]
pub(crate) mod search_startup_backfill_compose;

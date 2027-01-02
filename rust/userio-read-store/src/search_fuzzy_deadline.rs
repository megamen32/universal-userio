//! Private indexed fuzzy-page deadline on a dedicated, owned read-only connection.
//! Requires the pinned rusqlite "hooks" feature when this module is declared.
//! Never installs a hook on the service's shared ReadStore. The caller must pass
//! the already-validated store path and admitted owner; no public route here.
//! The legacy 2s monotonic budget and 100 VM instruction cadence are retained.
//! Unlike legacy partial interruption, an incomplete page is not successful.
//! SQLite callback cadence is cooperative, not a hard wall-clock guarantee:
//! connection open, foreign VFS work and non-interruptible operations may lag.
//! Busy waiting is disabled only on this private reader, never globally.

use crate::{
    search_fuzzy_page::{FuzzyPageError, FuzzyTextCandidate, FuzzyTextScope},
    AdmittedOwner, ReadStore,
};
use rusqlite::{Connection, Error, ErrorCode, OpenFlags};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use userio_core::search_fuzzy_driver::{
    drive_scoped_fuzzy_candidates, FuzzyDriverCandidate, FuzzyDriverError, FuzzyDriverPage,
};

const FUZZY_BUDGET: Duration = Duration::from_secs(2);
const VM_INSTRUCTIONS: i32 = 100;

#[derive(Debug)]
pub(crate) enum FuzzyDeadlineError {
    Deadline,
    Busy,
    RankingUnavailable,
    Page(FuzzyPageError),
}

/// One deadline shared across successive pages, never renewed per SQL query.
#[derive(Clone, Copy)]
struct Deadline(Instant);

impl Deadline {
    fn start(now: Instant) -> Self {
        Self(now + FUZZY_BUDGET)
    }

    fn expired_at(self, now: Instant) -> bool {
        now >= self.0
    }
}

/// Safe here only because the connection was newly opened exclusively for
/// this reader and no other caller can register a handler on it.
struct ClearProgress<'a>(&'a Connection);

impl Drop for ClearProgress<'_> {
    fn drop(&mut self) {
        self.0.progress_handler(0, None::<fn() -> bool>);
    }
}

pub(crate) struct FuzzyDeadlineReader {
    store: ReadStore,
    deadline: Deadline,
}

impl FuzzyDeadlineReader {
    pub(crate) fn open_read_only(path: &Path) -> Result<Self, FuzzyDeadlineError> {
        let deadline = Deadline::start(Instant::now());
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| map_page_error(FuzzyPageError::Storage(error), false))?;
        // Never allow SQLite's default busy wait to consume the 2s VM budget.
        // Lock contention is an explicit refusal, not an empty result.
        connection
            .busy_timeout(Duration::ZERO)
            .map_err(|error| map_page_error(FuzzyPageError::Storage(error), false))?;
        if deadline.expired_at(Instant::now()) {
            return Err(FuzzyDeadlineError::Deadline);
        }
        Ok(Self {
            store: ReadStore { connection },
            deadline,
        })
    }

    pub(crate) fn indexed_page(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: FuzzyTextScope<'_>,
        tokens: &[&str],
        limit: i64,
        offset: i64,
    ) -> Result<Vec<FuzzyTextCandidate>, FuzzyDeadlineError> {
        self.run(Instant::now, |store| {
            store.indexed_fuzzy_text_page(owner, scope, tokens, limit, offset)
        })
    }

    /// Compose the existing owned reader with the exact pure rank coordinator
    /// on a single read snapshot. Only untrusted index rank metadata leaves
    /// this stage. No new reader constructor or selected runtime binding:
    /// a future caller still needs actual same-store/owner custody and final
    /// independently revalidated current rows.
    pub(crate) fn rank_indexed_candidates(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: FuzzyTextScope<'_>,
        tokens: &[&str],
        seen_exact_message_rows: &[i64],
        offset: usize,
        limit: usize,
    ) -> Result<FuzzyDriverPage, FuzzyDeadlineError> {
        if self.deadline.expired_at(Instant::now()) {
            return Err(FuzzyDeadlineError::Deadline);
        }
        let snapshot = self
            .store
            .connection
            .unchecked_transaction()
            .map_err(|error| map_page_error(FuzzyPageError::Storage(error), false))?;
        let ranked = drive_scoped_fuzzy_candidates(
            tokens,
            seen_exact_message_rows,
            offset,
            limit,
            |request| {
                self.indexed_page(
                    owner,
                    FuzzyTextScope {
                        source: scope.source,
                        account_ref: scope.account_ref,
                        conversation_ids: scope.conversation_ids,
                    },
                    tokens,
                    i64::try_from(request.limit)
                        .map_err(|_| FuzzyDeadlineError::RankingUnavailable)?,
                    i64::try_from(request.offset)
                        .map_err(|_| FuzzyDeadlineError::RankingUnavailable)?,
                )
                .map(|batch| {
                    batch
                        .into_iter()
                        .map(|row| FuzzyDriverCandidate {
                            document_id: row.document_id,
                            message_rowid: row.message_rowid,
                            indexed_text: row.indexed_text,
                        })
                        .collect()
                })
            },
            || !self.deadline.expired_at(Instant::now()),
        );
        // A read transaction is discarded on all paths; no public effects
        // or partial rank page on failed cleanup/expiry.
        snapshot
            .rollback()
            .map_err(|error| map_page_error(FuzzyPageError::Storage(error), false))?;
        if self.deadline.expired_at(Instant::now()) {
            return Err(FuzzyDeadlineError::Deadline);
        }
        ranked.map_err(|error| match error {
            FuzzyDriverError::Read(error) => error,
            FuzzyDriverError::Deadline => FuzzyDeadlineError::Deadline,
            FuzzyDriverError::InvalidReceipt | FuzzyDriverError::RankRejected => {
                FuzzyDeadlineError::RankingUnavailable
            }
        })
    }

    // Private generic closure is only an implementation detail of the scoped
    // query above and deterministic unit tests; no arbitrary SQL service API.
    fn run<T, C, Q>(&self, clock: C, query: Q) -> Result<T, FuzzyDeadlineError>
    where
        C: Fn() -> Instant + Clone + Send + 'static,
        Q: FnOnce(&ReadStore) -> Result<T, FuzzyPageError>,
    {
        if self.deadline.expired_at(clock()) {
            return Err(FuzzyDeadlineError::Deadline);
        }
        let deadline = self.deadline;
        let stopped = Arc::new(AtomicBool::new(false));
        let callback_stopped = Arc::clone(&stopped);
        let callback_clock = clock.clone();
        let connection = &self.store.connection;
        let guard = ClearProgress(connection);
        connection.progress_handler(
            VM_INSTRUCTIONS,
            Some(move || {
                let expired = deadline.expired_at(callback_clock());
                if expired {
                    callback_stopped.store(true, Ordering::Relaxed);
                }
                expired
            }),
        );
        let value = query(&self.store);
        drop(guard);
        match value {
            Ok(_) if self.deadline.expired_at(clock()) => Err(FuzzyDeadlineError::Deadline),
            Ok(result) => Ok(result),
            Err(error) => Err(map_page_error(error, stopped.load(Ordering::Relaxed))),
        }
    }
}

fn map_page_error(error: FuzzyPageError, own_timeout: bool) -> FuzzyDeadlineError {
    match &error {
        FuzzyPageError::Storage(Error::SqliteFailure(code, _))
            if own_timeout && code.code == ErrorCode::OperationInterrupted =>
        {
            FuzzyDeadlineError::Deadline
        }
        FuzzyPageError::Storage(Error::SqliteFailure(code, _))
            if matches!(
                code.code,
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
            ) =>
        {
            FuzzyDeadlineError::Busy
        }
        _ => FuzzyDeadlineError::Page(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn fixture(start: Instant) -> FuzzyDeadlineReader {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_fuzzy_page.sql"))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        FuzzyDeadlineReader {
            store: ReadStore { connection },
            deadline: Deadline::start(start),
        }
    }

    fn scope() -> FuzzyTextScope<'static> {
        FuzzyTextScope {
            source: Some("telegram"),
            account_ref: Some("telegram:10"),
            conversation_ids: None,
        }
    }

    #[test]
    fn exact_boundary_and_one_deadline_for_multiple_scoped_pages() {
        let start = Instant::now();
        let reader = fixture(start);
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let first = reader
            .run(
                move || start,
                |store| store.indexed_fuzzy_text_page(&owner, scope(), &["alphanum"], 1, 0),
            )
            .unwrap();
        let second = reader
            .run(
                move || start + Duration::from_millis(1999),
                |store| store.indexed_fuzzy_text_page(&owner, scope(), &["alphanum"], 1, 1),
            )
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_ne!(first[0].document_id, second[0].document_id);
        for row in first.iter().chain(&second) {
            assert_eq!(row.conversation_id, "same");
            assert_eq!(row.account_ref, "telegram:10");
        }
        let expired = reader.run(
            move || start + FUZZY_BUDGET,
            |_| -> Result<(), FuzzyPageError> { panic!("expired query ran") },
        );
        assert!(matches!(expired, Err(FuzzyDeadlineError::Deadline)));
    }

    #[test]
    fn owned_reader_composes_scoped_index_pages_and_exact_suppression() {
        let reader = fixture(Instant::now());
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let rank = reader
            .rank_indexed_candidates(&owner, scope(), &["alphanim"], &[11], 0, 5)
            .unwrap();
        assert_eq!(rank.rows.len(), 1);
        assert_eq!(rank.rows[0].document_id, 102);
        assert_eq!(rank.rows[0].message_rowid, 12);
        assert_eq!(rank.rows[0].distance, 1);
        assert_eq!(rank.rows[0].score, 0.5);
        assert!(reader.store.connection.is_autocommit());
        assert!(matches!(
            reader.rank_indexed_candidates(&owner, scope(), &["alpha"], &[], 0, 5),
            Err(FuzzyDeadlineError::RankingUnavailable)
        ));
        assert!(reader.store.connection.is_autocommit());
        let expired = fixture(Instant::now() - FUZZY_BUDGET);
        assert!(matches!(
            expired.rank_indexed_candidates(&owner, scope(), &["alphanim"], &[], 0, 5),
            Err(FuzzyDeadlineError::Deadline)
        ));
    }

    #[test]
    fn vm_interrupt_refuses_whole_result_and_clears_hook() {
        let start = Instant::now();
        let reader = fixture(start);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let clock = move || {
            if counter.fetch_add(1, Ordering::Relaxed) == 0 {
                start
            } else {
                start + FUZZY_BUDGET
            }
        };
        // Bounded synthetic VM work only, no user schema/query or actual data.
        let interrupted = reader.run(clock, |store| {
            store.connection.query_row(
                "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<500) SELECT sum(i) FROM n",
                [],
                |row| row.get::<_, i64>(0),
            ).map_err(FuzzyPageError::Storage)
        });
        assert!(matches!(interrupted, Err(FuzzyDeadlineError::Deadline)));
        assert!(calls.load(Ordering::Relaxed) > 1);
        // Same expired callback would interrupt this if it were left installed.
        let count: i64 = reader.store.connection.query_row(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<500) SELECT sum(i) FROM n",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(count, 125250);
    }

    #[test]
    fn late_success_and_unrelated_storage_error_are_distinct() {
        let start = Instant::now();
        let reader = fixture(start);
        let calls = Arc::new(AtomicUsize::new(0));
        let clock = move || {
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                start
            } else {
                start + FUZZY_BUDGET
            }
        };
        assert!(matches!(
            reader.run(clock, |_| Ok(123)),
            Err(FuzzyDeadlineError::Deadline)
        ));
        assert!(matches!(
            reader.run(
                move || start,
                |store| {
                    store
                        .connection
                        .query_row("SELECT x FROM missing_synthetic_table", [], |row| {
                            row.get::<_, i64>(0)
                        })
                        .map_err(FuzzyPageError::Storage)
                }
            ),
            Err(FuzzyDeadlineError::Page(FuzzyPageError::Storage(_)))
        ));
    }
}

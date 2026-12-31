//! Narrow pure adapter for the existing fuzzy coordinator; untrusted ranked
//! index candidates only, no owner, live row, coverage or result authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FuzzyDriverRequest {
    pub offset: usize,
    pub limit: usize,
}
#[derive(Clone)]
pub struct FuzzyDriverCandidate {
    pub document_id: i64,
    pub message_rowid: i64,
    pub indexed_text: String,
}
#[derive(Debug, PartialEq)]
pub struct FuzzyDriverRankedCandidate {
    pub document_id: i64,
    pub message_rowid: i64,
    pub distance: usize,
    pub score: f64,
}
#[derive(Debug, Eq, PartialEq)]
pub enum FuzzyDriverStop {
    EnoughCandidates,
    BudgetExhausted,
    InputExhausted,
}
#[derive(Debug, PartialEq)]
pub struct FuzzyDriverPage {
    pub initial_budget: usize,
    pub remaining: usize,
    pub stop: FuzzyDriverStop,
    pub rows: Vec<FuzzyDriverRankedCandidate>,
}
#[derive(Debug, Eq, PartialEq)]
pub enum FuzzyDriverError<E> {
    Read(E),
    Deadline,
    InvalidReceipt,
    RankRejected,
}
use crate::{
    search_fuzzy_coordinator::{
        CoordinatorError, FuzzyCoordinator, FuzzyPageReceipt, FuzzyPageRequest,
    },
    search_fuzzy_rank::{FuzzyRankInput, RankStop},
};

fn map_coordinator<E>(error: CoordinatorError) -> FuzzyDriverError<E> {
    match error {
        CoordinatorError::DeadlineUnavailable => FuzzyDriverError::Deadline,
        CoordinatorError::InvalidReceipt => FuzzyDriverError::InvalidReceipt,
        CoordinatorError::Rank(_) => FuzzyDriverError::RankRejected,
    }
}

/// Read/scoring adapter for ordinary scoped index batches. The callback
/// holds the actual storage/scope and shared deadline; this function cannot
/// establish either. Its output remains untrusted ranked candidate IDs.
pub fn drive_scoped_fuzzy_candidates<E>(
    tokens: &[&str],
    seen_exact_rows: &[i64],
    offset: usize,
    limit: usize,
    mut read: impl FnMut(FuzzyDriverRequest) -> Result<Vec<FuzzyDriverCandidate>, E>,
    mut deadline_open: impl FnMut() -> bool,
) -> Result<FuzzyDriverPage, FuzzyDriverError<E>> {
    let mut coordinator =
        FuzzyCoordinator::new(tokens, seen_exact_rows, offset, limit).map_err(map_coordinator)?;
    loop {
        // Once expiry is observed, return immediately even in a terminal
        // state. No later callback observation can reopen that deadline.
        if !deadline_open() {
            return Err(FuzzyDriverError::Deadline);
        }
        let Some(request) = coordinator.next_request(true).map_err(map_coordinator)? else {
            break;
        };
        let FuzzyPageRequest { offset, limit } = request;
        let batch = read(FuzzyDriverRequest { offset, limit }).map_err(FuzzyDriverError::Read)?;
        let completed_before_deadline = deadline_open();
        // Reject interruption before allocating the borrowed rank projection.
        if !completed_before_deadline {
            return Err(FuzzyDriverError::Deadline);
        }
        if batch.len() > limit {
            return Err(FuzzyDriverError::InvalidReceipt);
        }
        let rows: Vec<_> = batch
            .iter()
            .map(|row| FuzzyRankInput {
                document_id: row.document_id,
                message_rowid: row.message_rowid,
                indexed_text: &row.indexed_text,
            })
            .collect();
        coordinator = coordinator
            .consume(FuzzyPageReceipt {
                request,
                rows: &rows,
                completed_before_deadline,
            })
            .map_err(map_coordinator)?;
        // Reobserve the same deadline after scoring on the next loop or
        // final finish. A terminal score is not a timely result by itself.
    }
    let page = coordinator
        .finish(deadline_open())
        .map_err(map_coordinator)?;
    let stop = match page.stop {
        RankStop::EnoughCandidates => FuzzyDriverStop::EnoughCandidates,
        RankStop::BudgetExhausted => FuzzyDriverStop::BudgetExhausted,
        RankStop::InputExhausted => FuzzyDriverStop::InputExhausted,
        RankStop::NeedMore => return Err(FuzzyDriverError::RankRejected),
    };
    Ok(FuzzyDriverPage {
        initial_budget: page.initial_budget,
        remaining: page.remaining,
        stop,
        rows: page
            .rows
            .into_iter()
            .map(|row| FuzzyDriverRankedCandidate {
                document_id: row.document_id,
                message_rowid: row.message_rowid,
                distance: row.distance,
                score: row.score,
            })
            .collect(),
    })
}

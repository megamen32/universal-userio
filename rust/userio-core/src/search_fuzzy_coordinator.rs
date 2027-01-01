//! Pure scoped fuzzy candidate paging coordinator. The actual read-only
//! reader owns the single query deadline and exact admitted scope. This
//! module never fetches candidates, derives authority, or claims coverage.
//! A completed scoped page must echo the requested offset/limit. Deadline
//! interruption refuses rather than presenting a partial ranking as complete.

use crate::search_fuzzy_rank::{FuzzyRankInput, FuzzyRanker, RankError, RankedFuzzyPage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FuzzyPageRequest {
    pub(crate) offset: usize,
    pub(crate) limit: usize,
}

/// Only actual completed scoped reads, not arbitrary supplied candidates.
/// The adapter must supply the original read request and completion from its
/// single shared deadline; partial/interrupted SQL is never a completed page.
pub(crate) struct FuzzyPageReceipt<'a> {
    pub(crate) request: FuzzyPageRequest,
    pub(crate) rows: &'a [FuzzyRankInput<'a>],
    pub(crate) completed_before_deadline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoordinatorError {
    DeadlineUnavailable,
    InvalidReceipt,
    Rank(RankError),
}

impl From<RankError> for CoordinatorError {
    fn from(error: RankError) -> Self {
        Self::Rank(error)
    }
}

pub(crate) struct FuzzyCoordinator<'a> {
    ranker: FuzzyRanker<'a>,
    // Cursor counts eligible scoped candidates, not global FTS rowids or
    // successful scores. Exact-seen and nonmatches still consume budget.
    next_offset: usize,
}

impl<'a> FuzzyCoordinator<'a> {
    pub(crate) fn new(
        tokens: &'a [&'a str],
        seen_exact_message_rows: &[i64],
        result_offset: usize,
        result_limit: usize,
    ) -> Result<Self, CoordinatorError> {
        Ok(Self {
            ranker: FuzzyRanker::new(tokens, seen_exact_message_rows, result_offset, result_limit)?,
            next_offset: 0,
        })
    }

    /// Caller supplies actual state of its existing deadline before each
    /// read. A terminal rank requires no further reads or clock extension.
    pub(crate) fn next_request(
        &self,
        deadline_open: bool,
    ) -> Result<Option<FuzzyPageRequest>, CoordinatorError> {
        let limit = self.ranker.next_batch_limit();
        if limit == 0 {
            return Ok(None);
        }
        if !deadline_open {
            return Err(CoordinatorError::DeadlineUnavailable);
        }
        Ok(Some(FuzzyPageRequest {
            offset: self.next_offset,
            limit,
        }))
    }

    /// Advance exactly one completed bounded page. A short *completed*
    /// eligible page is exhausted; a full one requires further evidence
    /// unless ranking already reached its existing budget/target.
    pub(crate) fn consume(self, receipt: FuzzyPageReceipt<'_>) -> Result<Self, CoordinatorError> {
        if !receipt.completed_before_deadline {
            return Err(CoordinatorError::DeadlineUnavailable);
        }
        let expected = self
            .next_request(true)?
            .ok_or(CoordinatorError::InvalidReceipt)?;
        if receipt.request != expected || receipt.rows.len() > expected.limit {
            return Err(CoordinatorError::InvalidReceipt);
        }
        let next_offset = self
            .next_offset
            .checked_add(receipt.rows.len())
            .ok_or(CoordinatorError::InvalidReceipt)?;
        let exhausted = receipt.rows.len() < expected.limit;
        let ranker = self.ranker.consume(receipt.rows, exhausted)?;
        Ok(Self {
            ranker,
            next_offset,
        })
    }

    /// A page of candidate locators/scores only; actual live revalidation is
    /// still mandatory. Caller must sample the same real deadline after the
    /// last scoring work, not just reuse SQL completion. Terminal state
    /// means no further read, not permission to finish after expiry.
    pub(crate) fn finish(self, deadline_open: bool) -> Result<RankedFuzzyPage, CoordinatorError> {
        if !deadline_open {
            return Err(CoordinatorError::DeadlineUnavailable);
        }
        Ok(self.ranker.finish()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search_fuzzy_rank::RankStop;
    use serde_json::{json, Value};

    #[test]
    fn exact_old_scoped_budget_and_rank_over_complete_pages() {
        let cases: Value = Value::Array([
            include_str!("../tests/fixtures/search_fuzzy_coordinator.json"),
            include_str!("../tests/fixtures/search_fuzzy_coordinator_budget.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect());
        for case in cases.as_array().unwrap() {
            let tokens: Vec<_> = case["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect();
            let seen: Vec<_> = case["seen"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_i64().unwrap())
                .collect();
            let mut rows = Vec::new();
            for run in case["runs"].as_array().unwrap() {
                for _ in 0..run["count"].as_u64().unwrap() {
                    let id = (rows.len() + 1) as i64;
                    rows.push(FuzzyRankInput {
                        document_id: id,
                        message_rowid: id + 100_000,
                        indexed_text: run["text"].as_str().unwrap(),
                    });
                }
            }
            let mut state = FuzzyCoordinator::new(
                &tokens,
                &seen,
                case["result_offset"].as_u64().unwrap() as usize,
                case["result_limit"].as_u64().unwrap() as usize,
            )
            .unwrap();
            let mut requests = Vec::new();
            while let Some(request) = state.next_request(true).unwrap() {
                requests.push(json!([request.offset, request.limit]));
                let start = request.offset.min(rows.len());
                let end = (start + request.limit).min(rows.len());
                state = state
                    .consume(FuzzyPageReceipt {
                        request,
                        rows: &rows[start..end],
                        completed_before_deadline: true,
                    })
                    .unwrap();
            }
            let page = state.finish(true).unwrap();
            let stop = match page.stop {
                RankStop::EnoughCandidates => "enough_candidates",
                RankStop::BudgetExhausted => "budget_exhausted",
                RankStop::InputExhausted => "input_exhausted",
                RankStop::NeedMore => panic!("incomplete result"),
            };
            let got: Vec<_> = page
                .rows
                .iter()
                .map(|r| json!({"document":r.document_id,"distance":r.distance,"score":r.score}))
                .collect();
            assert_eq!(
                json!({"requests":requests,"remaining":page.remaining,"stop":stop,"rows":got}),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn interrupted_wrong_or_oversized_receipts_never_finish() {
        let tokens = ["abcdefghij"];
        let make = || FuzzyCoordinator::new(&tokens, &[], 0, 1).unwrap();
        assert_eq!(
            make().next_request(false),
            Err(CoordinatorError::DeadlineUnavailable)
        );
        assert_eq!(
            make().finish(true).err(),
            Some(CoordinatorError::Rank(RankError::Incomplete))
        );
        let request = make().next_request(true).unwrap().unwrap();
        assert_eq!(
            make()
                .consume(FuzzyPageReceipt {
                    request,
                    rows: &[],
                    completed_before_deadline: false
                })
                .err(),
            Some(CoordinatorError::DeadlineUnavailable)
        );
        assert_eq!(
            make()
                .consume(FuzzyPageReceipt {
                    request: FuzzyPageRequest {
                        offset: 1,
                        ..request
                    },
                    rows: &[],
                    completed_before_deadline: true
                })
                .err(),
            Some(CoordinatorError::InvalidReceipt)
        );
        let rows: Vec<_> = (0..251)
            .map(|id| FuzzyRankInput {
                document_id: id,
                message_rowid: id + 100_000,
                indexed_text: "abcdefghix",
            })
            .collect();
        assert_eq!(
            make()
                .consume(FuzzyPageReceipt {
                    request,
                    rows: &rows,
                    completed_before_deadline: true
                })
                .err(),
            Some(CoordinatorError::InvalidReceipt)
        );
        let state = make()
            .consume(FuzzyPageReceipt {
                request,
                rows: &[],
                completed_before_deadline: true,
            })
            .unwrap();
        assert_eq!(state.next_request(false), Ok(None));
        assert_eq!(
            state.finish(false).err(),
            Some(CoordinatorError::DeadlineUnavailable)
        );

        // A successful short SQL batch can still take too long to score.
        // Even a terminal nonempty ranking must refuse on actual expiry.
        let complete = || {
            make()
                .consume(FuzzyPageReceipt {
                    request,
                    rows: &rows[..1],
                    completed_before_deadline: true,
                })
                .unwrap()
        };
        let terminal = complete();
        assert_eq!(terminal.next_request(false), Ok(None));
        assert_eq!(
            terminal.finish(false).err(),
            Some(CoordinatorError::DeadlineUnavailable)
        );
        assert_eq!(
            complete().finish(true).unwrap().stop,
            RankStop::EnoughCandidates
        );
    }
}

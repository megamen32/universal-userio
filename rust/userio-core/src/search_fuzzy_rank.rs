//! Pure bounded message fuzzy ranking over the already scoped indexed page.
//! No DB, scope decision, body output or deadline/coverage assertion.
//! The caller supplies only the candidate locator and normalized index text
//! from the verified scoped read and must still revalidate live results.
//! This follows the existing compiled fuzzy_score contract (including the
//! zero/99 rejection). The older no-core _typo_score rare sum-99 difference
//! is intentionally not reproduced. Conversation grouping is a separate stage.

use crate::search_distance::fuzzy_score;
use std::collections::{BTreeSet, HashSet};

const MAX_BATCH: usize = 250;
const MAX_WINDOW: usize = 128_000;
const MAX_ROW_BYTES: usize = 128 * 1024;
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RankError {
    InvalidRequest,
    UnsupportedUnindexed,
    InvalidPage,
    ResourceLimit,
    BudgetExceeded,
    DuplicateCandidate,
    AlreadyStopped,
    Incomplete,
}

/// Borrowed scoring projection of the native scoped indexed candidate.
/// Identity and scope correlation remain the caller's responsibility.
/// No live text is supplied by the ranker or emitted from it.
pub(crate) struct FuzzyRankInput<'a> {
    pub(crate) document_id: i64,
    pub(crate) message_rowid: i64,
    pub(crate) indexed_text: &'a str,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ScoredFuzzyLocator {
    pub(crate) document_id: i64,
    pub(crate) message_rowid: i64,
    pub(crate) distance: usize,
    pub(crate) score: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RankStop {
    NeedMore,
    EnoughCandidates,
    BudgetExhausted,
    InputExhausted,
}

#[derive(Debug, PartialEq)]
pub(crate) struct RankedFuzzyPage {
    pub(crate) initial_budget: usize,
    pub(crate) remaining: usize,
    pub(crate) stop: RankStop,
    pub(crate) rows: Vec<ScoredFuzzyLocator>,
}

pub(crate) struct FuzzyRanker<'a> {
    tokens: &'a [&'a str],
    seen: HashSet<i64>,
    visited_docs: HashSet<i64>,
    visited_rows: HashSet<i64>,
    found: Vec<ScoredFuzzyLocator>,
    offset: usize,
    limit: usize,
    initial_budget: usize,
    remaining: usize,
    stop: RankStop,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

fn validate_tokens(tokens: &[&str]) -> Result<(), RankError> {
    if tokens.is_empty() || tokens.len() > 128 {
        return Err(RankError::InvalidRequest);
    }
    let mut total = tokens.len() - 1;
    let mut indexed = false;
    for token in tokens {
        if token.is_empty() || token.contains('\0') || token.chars().any(python_space) {
            return Err(RankError::InvalidRequest);
        }
        let length = token.chars().count();
        indexed |= length >= 6;
        total = total.checked_add(length).ok_or(RankError::InvalidRequest)?;
        if total > 256 {
            return Err(RankError::InvalidRequest);
        }
    }
    if !indexed {
        return Err(RankError::UnsupportedUnindexed);
    }
    Ok(())
}

fn score_candidate(tokens: &[&str], text: &str) -> Option<usize> {
    // The existing _fuzzy_score uses substring (not whole word) exact flags.
    // Words are deduplicated and filtered to the widest candidate distance
    // length windows before entering the shared core.
    let exact: Vec<_> = tokens.iter().map(|token| text.contains(*token)).collect();
    let lengths: BTreeSet<_> = tokens
        .iter()
        .zip(&exact)
        .filter(|(_, matched)| !**matched)
        .flat_map(|(token, _)| {
            let length = token.chars().count();
            length.saturating_sub(2)..=length + 2
        })
        .collect();
    let words: BTreeSet<_> = text
        .split(python_space)
        .filter(|word| !word.is_empty() && lengths.contains(&word.chars().count()))
        .collect();
    let words: Vec<_> = words.into_iter().collect();
    fuzzy_score(tokens, &exact, &words)
}

/// The same indexed scoring kernel for independently reread live text.
/// No identity, authorization, coverage or ranking claim is made here.
pub fn matches_ranked_fuzzy_distance(tokens: &[&str], text: &str, distance: usize) -> bool {
    validate_tokens(tokens).is_ok()
        && text.len() <= MAX_ROW_BYTES
        && score_candidate(tokens, text) == Some(distance)
}

impl<'a> FuzzyRanker<'a> {
    pub(crate) fn new(
        tokens: &'a [&'a str],
        seen_exact_message_rows: &[i64],
        offset: usize,
        limit: usize,
    ) -> Result<Self, RankError> {
        validate_tokens(tokens)?;
        let target = offset
            .checked_add(limit)
            .filter(|target| *target <= MAX_WINDOW)
            .ok_or(RankError::InvalidRequest)?;
        if !(1..=200).contains(&limit) || seen_exact_message_rows.len() > 200 {
            return Err(RankError::InvalidRequest);
        }
        // Exact old per-message scoring budget; count all supplied eligible
        // candidates, even exact-seen/nonmatches. Refuse rather than overshoot.
        let initial_budget = 2_000 * (2 + target / 50).clamp(4, 64);
        Ok(Self {
            tokens,
            seen: seen_exact_message_rows.iter().copied().collect(),
            visited_docs: HashSet::new(),
            visited_rows: HashSet::new(),
            found: Vec::new(),
            offset,
            limit,
            initial_budget,
            remaining: initial_budget,
            stop: RankStop::NeedMore,
        })
    }

    pub(crate) fn stop(&self) -> RankStop {
        self.stop
    }
    pub(crate) fn next_batch_limit(&self) -> usize {
        if self.stop == RankStop::NeedMore {
            self.remaining.min(MAX_BATCH)
        } else {
            0
        }
    }

    /// Consume an immutable eligible rank batch. The caller reports actual
    /// exhaustion from its bounded query, not "coverage complete." A caller
    /// must check its real deadline before/between batches; this pure score
    /// stage has no clock and does not claim deadline parity.
    pub(crate) fn consume(
        mut self,
        page: &[FuzzyRankInput<'_>],
        input_exhausted: bool,
    ) -> Result<Self, RankError> {
        if self.stop != RankStop::NeedMore {
            return Err(RankError::AlreadyStopped);
        }
        if page.len() > MAX_BATCH || (page.is_empty() && !input_exhausted) {
            return Err(RankError::InvalidPage);
        }
        if page.len() > self.remaining {
            return Err(RankError::BudgetExceeded);
        }
        let mut bytes = 0usize;
        for row in page {
            if row.indexed_text.len() > MAX_ROW_BYTES {
                return Err(RankError::ResourceLimit);
            }
            bytes = bytes
                .checked_add(row.indexed_text.len())
                .filter(|x| *x <= MAX_BATCH_BYTES)
                .ok_or(RankError::ResourceLimit)?;
            // Old global rank-ID list is immutable/unique. Scoped batches
            // drawn from changing storage must not double-score a candidate.
            if !self.visited_docs.insert(row.document_id)
                || !self.visited_rows.insert(row.message_rowid)
            {
                return Err(RankError::DuplicateCandidate);
            }
        }
        self.remaining -= page.len();
        for row in page {
            if self.seen.contains(&row.message_rowid) {
                continue;
            }
            if let Some(distance) = score_candidate(self.tokens, row.indexed_text) {
                self.found.push(ScoredFuzzyLocator {
                    document_id: row.document_id,
                    message_rowid: row.message_rowid,
                    distance,
                    score: 1.0 / (1.0 + distance as f64),
                });
            }
        }
        self.stop = if self.found.len() >= self.offset + self.limit {
            RankStop::EnoughCandidates
        } else if self.remaining == 0 {
            RankStop::BudgetExhausted
        } else if input_exhausted {
            RankStop::InputExhausted
        } else {
            RankStop::NeedMore
        };
        Ok(self)
    }

    /// Only a terminal score decision yields the candidate page. It is not a
    /// final search response or coverage claim. The caller must handle the
    /// stop reason and the real live deadline/re-read before disclosing hits.
    pub(crate) fn finish(mut self) -> Result<RankedFuzzyPage, RankError> {
        if self.stop == RankStop::NeedMore {
            return Err(RankError::Incomplete);
        }
        // Exact sorted(found) tuple order (distance, -document_id, doc_id).
        // Descending compare avoids signed negation overflow.
        self.found.sort_unstable_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then_with(|| b.document_id.cmp(&a.document_id))
        });
        Ok(RankedFuzzyPage {
            initial_budget: self.initial_budget,
            remaining: self.remaining,
            stop: self.stop,
            rows: self
                .found
                .into_iter()
                .skip(self.offset)
                .take(self.limit)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn stop_name(stop: RankStop) -> &'static str {
        match stop {
            RankStop::NeedMore => "need_more",
            RankStop::EnoughCandidates => "enough_candidates",
            RankStop::BudgetExhausted => "budget_exhausted",
            RankStop::InputExhausted => "input_exhausted",
        }
    }

    #[test]
    fn exact_existing_python_message_score_budget_rank_reference() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_fuzzy_rank.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let tokens = case["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>();
            let seen = case["seen"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_i64().unwrap())
                .collect::<Vec<_>>();
            let mut ranker = FuzzyRanker::new(
                &tokens,
                &seen,
                case["offset"].as_u64().unwrap() as usize,
                case["limit"].as_u64().unwrap() as usize,
            )
            .unwrap();
            for batch in case["pages"].as_array().unwrap() {
                if ranker.stop() != RankStop::NeedMore {
                    break;
                }
                let rows = batch["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| FuzzyRankInput {
                        document_id: row[0].as_i64().unwrap(),
                        message_rowid: row[1].as_i64().unwrap(),
                        indexed_text: row[2].as_str().unwrap(),
                    })
                    .collect::<Vec<_>>();
                ranker = ranker
                    .consume(&rows, batch["exhausted"].as_bool().unwrap())
                    .unwrap();
            }
            let page = ranker.finish().unwrap();
            let projected = json!({
                "initial_budget":page.initial_budget,"remaining":page.remaining,"stop":stop_name(page.stop),
                "rows":page.rows.iter().map(|row|json!([row.document_id,row.message_rowid,row.distance,row.score])).collect::<Vec<_>>(),
            });
            assert_eq!(projected, case["expected"], "{}", case["name"]);
        }
    }

    fn row(doc: i64, message: i64, text: &str) -> FuzzyRankInput<'_> {
        FuzzyRankInput {
            document_id: doc,
            message_rowid: message,
            indexed_text: text,
        }
    }
    #[test]
    fn duplicate_budget_and_incomplete_decisions_refuse() {
        assert!(matches!(
            FuzzyRanker::new(&["alpha"], &[], 0, 1),
            Err(RankError::UnsupportedUnindexed)
        ));
        assert!(matches!(
            FuzzyRanker::new(&["alphanum"], &[], 128_000, 1),
            Err(RankError::InvalidRequest)
        ));
        assert!(matches!(
            FuzzyRanker::new(&["alphanum"], &[], 0, 1).unwrap().finish(),
            Err(RankError::Incomplete)
        ));
        let ranker = FuzzyRanker::new(&["alphanum"], &[], 0, 2)
            .unwrap()
            .consume(&[row(1, 1, "alphanum")], false)
            .unwrap();
        assert!(matches!(
            ranker.consume(&[row(2, 1, "alphnum")], false),
            Err(RankError::DuplicateCandidate)
        ));
        let ranker = FuzzyRanker::new(&["alphanum"], &[], 0, 2).unwrap();
        let huge = "x".repeat(MAX_ROW_BYTES + 1);
        assert!(matches!(
            ranker.consume(&[row(1, 1, &huge)], false),
            Err(RankError::ResourceLimit)
        ));
        let ranker = FuzzyRanker::new(&["alphanum"], &[], 0, 2).unwrap();
        assert!(matches!(
            ranker.consume(&[], false),
            Err(RankError::InvalidPage)
        ));
        let mut ranker = FuzzyRanker::new(&["alphanum"], &[], 0, 1).unwrap();
        // 8,000 is the actual initial minimum budget. Exact zero scores still
        // exhaust it, never emit match or silently extend the budget.
        for batch in 0..32 {
            assert_eq!(ranker.next_batch_limit(), 250);
            let page = (0..250)
                .map(|i| row(1 + batch * 250 + i, 1 + batch * 250 + i, "alphanum"))
                .collect::<Vec<_>>();
            ranker = ranker.consume(&page, false).unwrap();
        }
        assert_eq!(ranker.stop(), RankStop::BudgetExhausted);
        assert_eq!(ranker.next_batch_limit(), 0);
        let done = ranker.finish().unwrap();
        assert_eq!(done.remaining, 0);
        assert!(done.rows.is_empty());
    }
}

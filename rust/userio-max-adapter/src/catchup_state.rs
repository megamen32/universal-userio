//! Exact network-free timestamp planning for the legacy MAX connected
//! worker catch-up loop. Input timestamps are already decoded/trusted
//! observations, not rows, IDs, cursor bytes, or provider calls. No cursor
//! write or permission to issue a history request is created here.

const PAGE_SIZE: usize = 100;
const EXTRA_PAGES: usize = 7;
const BUDGET_SECONDS: f64 = 25.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreviousCursor {
    Missing,
    Present(i64), // existing caller's int(previous or 0), including empty
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PageHint {
    pub before: i64,
    pub backward: usize,
}

#[derive(Debug)]
pub(crate) enum PageObservation<'a> {
    Timestamps(&'a [i64]),
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CatchupError {
    PageTooLarge,
    UnexpectedPage,
    UnverifiedElapsed,
    BoundOverflow,
    Unavailable,
    Incomplete,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CatchupPlan {
    /// Stable positions in the concatenated pages, not provider row IDs.
    pub ordered_positions: Vec<usize>,
    /// A legacy proposal only. The already trusted writer must still
    /// complete the actual row effects and their checks before any advance.
    pub candidate_cursor: Option<i64>,
    pub reached: bool,
}

pub(crate) struct CatchupState {
    cursor: i64,
    missing: bool,
    times: Vec<i64>,
    attempts: usize,
    awaiting: Option<PageHint>,
    reached: bool,
    done: bool,
    failed: bool,
}

impl CatchupState {
    pub(crate) fn begin(previous: PreviousCursor, first: &[i64]) -> Result<Self, CatchupError> {
        if first.len() > PAGE_SIZE {
            return Err(CatchupError::PageTooLarge);
        }
        let (cursor, missing) = match previous {
            PreviousCursor::Missing => (0, true),
            PreviousCursor::Present(cursor) => (cursor, false),
        };
        Ok(Self {
            cursor,
            missing,
            times: first.to_vec(),
            attempts: 0,
            awaiting: None,
            reached: missing || first.is_empty(),
            done: false,
            failed: false,
        })
    }

    fn fail<T>(&mut self, error: CatchupError) -> Result<T, CatchupError> {
        self.failed = true;
        Err(error)
    }

    /// The caller supplies fictional or already trusted elapsed time from
    /// the EXISTING whole-poll start. A hint is not a request/effect ticket.
    pub(crate) fn next(&mut self, elapsed: f64) -> Result<Option<PageHint>, CatchupError> {
        if self.failed {
            return Err(CatchupError::Failed);
        }
        if self.awaiting.is_some() {
            return self.fail(CatchupError::UnexpectedPage);
        }
        if self.done {
            return Ok(None);
        }
        // Exact Python range(7) boundary: after the seventh nonempty
        // response the loop does not re-check min<=cursor. Preserve it.
        if self.attempts >= EXTRA_PAGES {
            self.done = true;
            return Ok(None);
        }
        let minimum = self.times.iter().copied().min();
        if minimum.map_or(true, |minimum| minimum <= self.cursor) {
            self.reached = true;
            self.done = true;
            return Ok(None);
        }
        if self.missing {
            self.done = true;
            return Ok(None);
        }
        if !elapsed.is_finite() || elapsed < 0.0 {
            return self.fail(CatchupError::UnverifiedElapsed);
        }
        if elapsed > BUDGET_SECONDS {
            self.done = true;
            return Ok(None);
        }
        let Some(before) = minimum.and_then(|minimum| minimum.checked_sub(1)) else {
            return self.fail(CatchupError::BoundOverflow);
        };
        let hint = PageHint {
            before,
            backward: PAGE_SIZE,
        };
        self.attempts += 1;
        self.awaiting = Some(hint);
        Ok(Some(hint))
    }

    /// Accept only the outstanding fictional page observation. Empty marks
    /// reached immediately; failure/incoherence never emits a cursor plan.
    pub(crate) fn observe(
        &mut self,
        hint: PageHint,
        page: PageObservation<'_>,
    ) -> Result<(), CatchupError> {
        if self.failed {
            return Err(CatchupError::Failed);
        }
        if self.awaiting != Some(hint) {
            return self.fail(CatchupError::UnexpectedPage);
        }
        self.awaiting = None;
        let PageObservation::Timestamps(times) = page else {
            return self.fail(CatchupError::Unavailable);
        };
        if times.len() > PAGE_SIZE {
            return self.fail(CatchupError::PageTooLarge);
        }
        if times.is_empty() {
            self.reached = true;
            self.done = true;
        } else {
            self.times.extend_from_slice(times);
        }
        Ok(())
    }

    pub(crate) fn plan(&self) -> Result<CatchupPlan, CatchupError> {
        if self.failed {
            return Err(CatchupError::Failed);
        }
        if !self.done || self.awaiting.is_some() {
            return Err(CatchupError::Incomplete);
        }
        let mut ordered_positions: Vec<_> = (0..self.times.len()).collect();
        // Stable sort matches Python sorted(rows,key=time), including equal
        // timestamps across pages. No dedupe/row rejection is invented.
        ordered_positions.sort_by_key(|index| self.times[*index]);
        let candidate_cursor = if self.reached {
            self.times
                .iter()
                .copied()
                .max()
                .map(|maximum| maximum.max(self.cursor))
        } else {
            None
        };
        Ok(CatchupPlan {
            ordered_positions,
            candidate_cursor,
            reached: self.reached,
        })
    }
}

#[cfg(test)]
#[path = "catchup_state_tests.rs"]
mod tests;

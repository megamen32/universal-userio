//! Exact network-free VK registered-worker history-page planning.
//! Inputs are already decoded/trusted ordinal observations only. No raw
//! rows/messages, account/peer selection, actual cursor bytes, provider
//! calls, cursor writes, or import/admission authority.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Personal,
    Community,
}
impl Mode {
    fn page_size(self) -> usize {
        match self {
            Self::Personal => 40,
            Self::Community => 35,
        }
    }
    fn max_pages(self) -> usize {
        match self {
            Self::Personal => 5,
            Self::Community => 4,
        }
    }
}

/// Exact Python int values participate in min/max and import selection.
/// Known comparable non-int values (e.g. null/bool/float) are ignored by
/// the legacy selected-row guard. Unverified mixed sort keys fail closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ordinal {
    ExactInt(i64),
    IgnoredComparable,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PageHint {
    pub offset: usize,
    pub count: usize,
}

#[derive(Debug)]
pub(crate) enum PageObservation<'a> {
    Ordinals(&'a [Ordinal]),
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CatchupError {
    PageTooLarge,
    UnsupportedOrdinal,
    UnexpectedPage,
    BudgetExceeded,
    Unavailable,
    Incomplete,
    Failed,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CatchupPlan {
    /// Stable positions in concatenated pages after the exact int/>prior
    /// filter. Not provider message IDs or authorization to import rows.
    pub selected_positions: Vec<usize>,
    /// Original personal/community candidate difference, including the
    /// personal max/default even if it is less than previous. This is a
    /// proposal only; no cursor update is performed or authorized.
    pub candidate_cursor: Option<i64>,
    pub reconciliation: bool,
}

pub(crate) struct CatchupState {
    mode: Mode,
    previous: i64,
    ordinals: Vec<Ordinal>,
    pages: usize,
    awaiting: Option<PageHint>,
    done: bool,
    failed: bool,
}

fn validate_page(mode: Mode, values: &[Ordinal]) -> Result<(), CatchupError> {
    if values.len() > mode.page_size() {
        return Err(CatchupError::PageTooLarge);
    }
    if values.contains(&Ordinal::Unsupported) {
        return Err(CatchupError::UnsupportedOrdinal);
    }
    Ok(())
}

impl CatchupState {
    /// Caller supplies its existing prior normalized int and ordered first
    /// page observations. No saved cursor value is read here.
    pub(crate) fn begin(
        mode: Mode,
        previous: i64,
        first: &[Ordinal],
    ) -> Result<Self, CatchupError> {
        validate_page(mode, first)?;
        Ok(Self {
            mode,
            previous,
            ordinals: first.to_vec(),
            pages: 1,
            awaiting: None,
            done: false,
            failed: false,
        })
    }

    fn fail<T>(&mut self, error: CatchupError) -> Result<T, CatchupError> {
        self.failed = true;
        Err(error)
    }

    /// Exact inner while-loop continuation and offset hint, not a provider
    /// request or authority. A full unreached budget is an error, never a
    /// partial successful cursor candidate.
    pub(crate) fn next(&mut self) -> Result<Option<PageHint>, CatchupError> {
        if self.failed {
            return Err(CatchupError::Failed);
        }
        if self.awaiting.is_some() {
            return self.fail(CatchupError::UnexpectedPage);
        }
        if self.done {
            return Ok(None);
        }
        let count = self.mode.page_size();
        if self.previous == 0 || self.ordinals.len() < self.pages * count {
            self.done = true;
            return Ok(None);
        }
        let earliest = self
            .ordinals
            .iter()
            .filter_map(|ordinal| match ordinal {
                Ordinal::ExactInt(value) => Some(*value),
                _ => None,
            })
            .min()
            .unwrap_or(0);
        if earliest <= self.previous {
            self.done = true;
            return Ok(None);
        }
        if self.pages >= self.mode.max_pages() {
            return self.fail(CatchupError::BudgetExceeded);
        }
        let hint = PageHint {
            offset: self.pages * count,
            count,
        };
        self.awaiting = Some(hint);
        Ok(Some(hint))
    }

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
        let PageObservation::Ordinals(values) = page else {
            return self.fail(CatchupError::Unavailable);
        };
        if let Err(error) = validate_page(self.mode, values) {
            return self.fail(error);
        }
        self.ordinals.extend_from_slice(values);
        self.pages += 1;
        if values.len() < self.mode.page_size() {
            self.done = true;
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
        // Legacy sorts the complete sequence stably then skips non-int and
        // <=previous. Sorting only these exact ints has the same selected
        // order for supported comparable values (no new deduplication).
        let mut selected: Vec<_> = self
            .ordinals
            .iter()
            .enumerate()
            .filter_map(|(position, ordinal)| match ordinal {
                Ordinal::ExactInt(value) if *value > self.previous => Some((position, *value)),
                _ => None,
            })
            .collect();
        selected.sort_by_key(|(_, value)| *value);
        let highest = self
            .ordinals
            .iter()
            .filter_map(|ordinal| match ordinal {
                Ordinal::ExactInt(value) => Some(*value),
                _ => None,
            })
            .max()
            .unwrap_or(self.previous);
        let candidate_cursor = match self.mode {
            Mode::Personal => Some(highest),
            Mode::Community => (highest > self.previous).then_some(highest),
        };
        Ok(CatchupPlan {
            selected_positions: selected.into_iter().map(|(position, _)| position).collect(),
            candidate_cursor,
            reconciliation: self.previous == 0,
        })
    }
}

#[cfg(test)]
#[path = "vk_registered_catchup_tests.rs"]
mod tests;

//! Provider-agnostic positional scheduling from the existing connected
//! account worker. No account lookup, admission, credential, provider,
//! queue, clock, or worker execution. The eventual owned worker supplies its
//! already selected ordered snapshot and applies the returned bounds.
use std::time::Duration;

const BATCH_CAP: usize = 16;
const MAX_CONCURRENT: usize = 4;
const WAIT_AFTER_ITERATION: Duration = Duration::from_secs(15);

#[derive(Default, Debug)]
pub(crate) struct ConnectedPollCursor {
    position: usize,
}

#[derive(Debug)]
pub(crate) struct ConnectedPollBatch<'a, T> {
    pub selected: Vec<&'a T>,
    pub max_concurrent: usize,
    pub wait_after_iteration: Duration,
}

impl ConnectedPollCursor {
    /// Match the legacy UserAccountPoller.run positional round-robin:
    /// upstream snapshot already ordered by its existing owner/id query,
    /// no reordering or additional account selection here. Advance cursor
    /// before the caller submits any work; an empty snapshot resets it.
    /// This result is scheduling metadata, not permission to poll a row.
    pub(crate) fn next<'a, T>(&mut self, ordered: &'a [T]) -> ConnectedPollBatch<'a, T> {
        let n = ordered.len();
        let limit = BATCH_CAP.min(n);
        let mut selected = Vec::with_capacity(limit);
        if n == 0 {
            self.position = 0;
        } else {
            // Rebase modulo the CURRENT snapshot length exactly as legacy.
            let mut index = self.position % n;
            for _ in 0..limit {
                selected.push(&ordered[index]);
                index = if index == n - 1 { 0 } else { index + 1 };
            }
            self.position = index;
        }
        ConnectedPollBatch {
            selected,
            max_concurrent: MAX_CONCURRENT,
            wait_after_iteration: WAIT_AFTER_ITERATION,
        }
    }
}

#[cfg(test)]
#[path = "connected_poll_schedule_tests.rs"]
mod tests;

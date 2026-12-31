//! Exact legacy request lifetime count and bounded shutdown drain.
//! No request identity, authority, worker, provider or delivery effect.
//! Stop accepting before drain; a drain timeout never cancels a send.
use crate::process_bootstrap_selection::select_current_process_shutdown_drain;
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, Eq, PartialEq)]
pub enum InFlightError {
    Overflow,
    Poisoned,
    Invariant,
    DeadlineUnavailable,
    ShutdownTimingUnavailable,
}

#[derive(Default)]
struct State {
    count: usize,
    invalid: bool,
}

/// Owned by one receiver for its lifetime. Each tracked request holds a
/// non-cloneable guard until its actual handler exits, including unwinding.
pub struct InFlightRequests {
    state: Mutex<State>,
    changed: Condvar,
}

#[must_use]
pub struct RequestInFlight<'a> {
    owner: &'a InFlightRequests,
}

impl InFlightRequests {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        }
    }

    pub fn track(&self) -> Result<RequestInFlight<'_>, InFlightError> {
        let mut state = self.state.lock().map_err(|_| InFlightError::Poisoned)?;
        if state.invalid {
            return Err(InFlightError::Invariant);
        }
        state.count = state.count.checked_add(1).ok_or(InFlightError::Overflow)?;
        Ok(RequestInFlight { owner: self })
    }

    /// Wait on the same condition until count is zero or its original
    /// monotonic deadline. Spurious wake/release never starts another window.
    /// No cancellation, signal or new request admission. Caller stops accepts.
    pub fn drain(&self, timeout: Duration) -> Result<usize, InFlightError> {
        let mut state = self.state.lock().map_err(|_| InFlightError::Poisoned)?;
        if state.invalid {
            return Err(InFlightError::Invariant);
        }
        if state.count == 0 {
            return Ok(0);
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(InFlightError::DeadlineUnavailable)?;
        while state.count != 0 {
            let Some(remaining) = deadline
                .checked_duration_since(Instant::now())
                .filter(|value| !value.is_zero())
            else {
                break;
            };
            let (next, timed) = self
                .changed
                .wait_timeout(state, remaining)
                .map_err(|_| InFlightError::Poisoned)?;
            state = next;
            if state.invalid {
                return Err(InFlightError::Invariant);
            }
            if timed.timed_out() {
                break;
            }
        }
        Ok(state.count)
    }

    /// Legacy runtime reads its shutdown drain setting in the stop/finally
    /// phase. Existing selected finite timing or explicit refusal only.
    pub fn drain_current_process_shutdown(&self) -> Result<usize, InFlightError> {
        let timeout = select_current_process_shutdown_drain()
            .map_err(|_| InFlightError::ShutdownTimingUnavailable)?;
        self.drain(timeout)
    }
}

impl Drop for RequestInFlight<'_> {
    fn drop(&mut self) {
        // Even a poisoned lock must release this exact tracked request.
        // Never clear poison or turn a broken count into a clean drain.
        let mut state = match self.owner.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        match state.count.checked_sub(1) {
            Some(count) => state.count = count,
            None => state.invalid = true,
        }
        self.owner.changed.notify_all();
    }
}

#[cfg(test)]
#[path = "request_inflight_tests.rs"]
mod tests;

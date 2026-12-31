//! Periodic summary retention scheduling only. The caller supplies the
//! selected interval and monotonic observations; there is no clock, storage,
//! writer authority, callback execution, or background task here.
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SummaryScheduleError {
    InvalidSelectedInterval,
    DeadlineOverflow,
}

#[derive(Debug)]
pub(crate) struct SummaryMaintenanceSchedule {
    interval: Duration,
    next_run: Duration,
}

impl SummaryMaintenanceSchedule {
    /// Startup already selected the legacy clamped interval. Reject an
    /// invalid selected value rather than inventing a second policy.
    pub(crate) fn new(
        interval: Duration,
        started_at: Duration,
    ) -> Result<Self, SummaryScheduleError> {
        if !(Duration::from_secs(60)..=Duration::from_secs(86_400)).contains(&interval) {
            return Err(SummaryScheduleError::InvalidSelectedInterval);
        }
        let next_run = started_at
            .checked_add(interval)
            .ok_or(SummaryScheduleError::DeadlineOverflow)?;
        Ok(Self { interval, next_run })
    }

    /// The legacy HTTP service action advances its deadline before calling
    /// retention. Late observations consume exactly one sweep, not a backlog;
    /// callback failure does not immediately retry or move the deadline back.
    pub(crate) fn take_due(&mut self, now: Duration) -> Result<bool, SummaryScheduleError> {
        if now < self.next_run {
            return Ok(false);
        }
        self.next_run = now
            .checked_add(self.interval)
            .ok_or(SummaryScheduleError::DeadlineOverflow)?;
        Ok(true)
    }
}

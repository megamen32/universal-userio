//! Close an already-owned worker, without starting or selecting processes.
//!
//! The native supervisor must retain a pending handle until it can be reaped.
//! Only the caller's existing owned-worker transport may perform stop effects.
//! No PID/command/environment/path is supplied by this interface.

use std::{
    collections::VecDeque,
    io,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const GRACE: Duration = Duration::from_secs(5);
const FORCE_GRACE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);
const RESTART_DELAY: Duration = Duration::from_secs(3);
const RESTART_WINDOW: Duration = Duration::from_secs(300);
const START_CAP: usize = 5;

/// All operations must return promptly. A terminal result must mean the
/// worker is actually finished and reaped, not merely that a signal was sent.
pub trait OwnedWorkerHandle {
    fn try_reap(&mut self) -> io::Result<Option<bool>>;
    fn request_graceful_stop(&mut self) -> io::Result<()>;
    fn force_stop(&mut self) -> io::Result<()>;
}

/// Monotonic time and bounded sleep, separate from worker effects.
pub trait StopClock {
    fn now(&self) -> Duration;
    fn sleep(&mut self, duration: Duration);
}

pub struct MonotonicClock(Instant);

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl StopClock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopOutcome {
    Exited { success: bool, forced: bool },
    Pending { forced: bool },
}

impl StopOutcome {
    pub fn clean(self) -> bool {
        matches!(
            self,
            Self::Exited {
                success: true,
                forced: false
            }
        )
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Running,
    Grace(Duration),
    Forced(Duration),
    Finished(StopOutcome),
}

/// Owns the sole worker handle and the clock for its original stop deadlines.
/// Repeated calls never resend a stop effect or reset the deadlines.
pub struct WorkerLifecycle<H, C = MonotonicClock> {
    handle: Option<H>,
    clock: C,
    phase: Phase,
}

impl<H: OwnedWorkerHandle> WorkerLifecycle<H, MonotonicClock> {
    pub fn new(handle: H) -> Self {
        Self::with_clock(handle, MonotonicClock::default())
    }
}

impl<H: OwnedWorkerHandle, C> WorkerLifecycle<H, C> {
    fn from_handle(handle: H, clock: C) -> Self {
        Self {
            handle: Some(handle),
            clock,
            phase: Phase::Running,
        }
    }

    /// Reconcile completion without sending signals or sleeping. On errors
    /// ownership is retained. The final result is cached and the handle
    /// released exactly once, only after confirmed completion.
    pub fn reconcile(&mut self) -> io::Result<Option<StopOutcome>> {
        if let Phase::Finished(result) = self.phase {
            return Ok(Some(result));
        }
        let Some(success) = self
            .handle
            .as_mut()
            .expect("unfinished worker owns handle")
            .try_reap()?
        else {
            return Ok(None);
        };
        let result = StopOutcome::Exited {
            success,
            forced: matches!(self.phase, Phase::Forced(_)),
        };
        self.phase = Phase::Finished(result);
        drop(self.handle.take());
        Ok(Some(result))
    }

    fn begin_graceful(&mut self, deadline: Duration) -> io::Result<()> {
        if matches!(self.phase, Phase::Running) {
            // An error may mean the request was delivered. Record before effect.
            self.phase = Phase::Grace(deadline);
            self.handle
                .as_mut()
                .expect("worker handle")
                .request_graceful_stop()?;
        }
        Ok(())
    }

    fn begin_force(&mut self, deadline: Duration) -> io::Result<()> {
        if matches!(self.phase, Phase::Grace(_)) {
            self.phase = Phase::Forced(deadline);
            self.handle.as_mut().expect("worker handle").force_stop()?;
        }
        Ok(())
    }

    fn outcome(&self) -> StopOutcome {
        match self.phase {
            Phase::Finished(result) => result,
            phase => StopOutcome::Pending {
                forced: matches!(phase, Phase::Forced(_)),
            },
        }
    }
}

impl<H: OwnedWorkerHandle, C: StopClock> WorkerLifecycle<H, C> {
    pub fn with_clock(handle: H, clock: C) -> Self {
        Self::from_handle(handle, clock)
    }

    /// Use the Python supervisor's five-second graceful window and
    /// three-second forced-reap window, without an unbounded wait.
    /// Pending explicitly means ownership and cleanup are still outstanding.
    pub fn stop(&mut self) -> io::Result<StopOutcome> {
        loop {
            if let Some(result) = self.reconcile()? {
                return Ok(result);
            }
            let now = self.clock.now();
            match self.phase {
                Phase::Running => {
                    self.begin_graceful(now.saturating_add(GRACE))?;
                }
                Phase::Grace(deadline) if now >= deadline => {
                    // Reconcile above first, so an already-reaped worker is
                    // never force-stopped. As for the grouped supervisor,
                    // the force window is anchored to the original grace
                    // deadline, not the time of a delayed retry.
                    let force_deadline = deadline.saturating_add(FORCE_GRACE);
                    if now >= force_deadline {
                        // No force effect has occurred. Retain the handle
                        // for future reconciliation, never create a new window.
                        return Ok(StopOutcome::Pending { forced: false });
                    }
                    self.begin_force(force_deadline)?;
                }
                Phase::Forced(deadline) if now >= deadline => {
                    return Ok(StopOutcome::Pending { forced: true });
                }
                Phase::Grace(deadline) | Phase::Forced(deadline) => {
                    self.clock.sleep(POLL.min(deadline.saturating_sub(now)));
                }
                Phase::Finished(result) => return Ok(result),
            }
        }
    }
}

#[path = "worker_supervisor.rs"]
mod supervisor;
pub(crate) use supervisor::InitialTicket;
pub use supervisor::{
    RegistrationError, RejectedWorker, ReplacementTicket, SupervisorReport, WorkerGeneration,
    WorkerReport, WorkerStatus, WorkerSupervisor,
};

#[cfg(test)]
#[path = "worker_lifecycle_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "worker_supervisor_tests.rs"]
mod supervisor_tests;

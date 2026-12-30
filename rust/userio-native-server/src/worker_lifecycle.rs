//! Close an already-owned worker, without starting or selecting processes.
//!
//! The native supervisor must retain a pending handle until it can be reaped.
//! Only the caller's existing owned-worker transport may perform stop effects.
//! No PID/command/environment/path is supplied by this interface.

use std::{
    io, thread,
    time::{Duration, Instant},
};

const GRACE: Duration = Duration::from_secs(5);
const FORCE_GRACE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);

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

impl<H: OwnedWorkerHandle, C: StopClock> WorkerLifecycle<H, C> {
    pub fn with_clock(handle: H, clock: C) -> Self {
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
                    // Record the attempt before the effect: even an error may
                    // mean the request was delivered. Never send it twice.
                    self.phase = Phase::Grace(now.saturating_add(GRACE));
                    self.handle
                        .as_mut()
                        .expect("worker handle")
                        .request_graceful_stop()?;
                }
                Phase::Grace(deadline) if now >= deadline => {
                    // Reconcile above first, so an already-reaped worker is
                    // never force-stopped.
                    self.phase = Phase::Forced(now.saturating_add(FORCE_GRACE));
                    self.handle.as_mut().expect("worker handle").force_stop()?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct State {
        now: Duration,
        exit_at: Option<Duration>,
        success: bool,
        graceful: usize,
        forced: usize,
        dropped: usize,
        poll_error: bool,
        graceful_error: bool,
        force_error: bool,
    }

    struct FakeHandle(Rc<RefCell<State>>);
    impl OwnedWorkerHandle for FakeHandle {
        fn try_reap(&mut self) -> io::Result<Option<bool>> {
            let state = self.0.borrow();
            if state.poll_error {
                return Err(io::Error::other("reap status unavailable"));
            }
            Ok(state
                .exit_at
                .filter(|at| *at <= state.now)
                .map(|_| state.success))
        }

        fn request_graceful_stop(&mut self) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.graceful += 1;
            if state.graceful_error {
                return Err(io::Error::other("uncertain request"));
            }
            Ok(())
        }

        fn force_stop(&mut self) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.forced += 1;
            if state.force_error {
                return Err(io::Error::other("uncertain force"));
            }
            Ok(())
        }
    }
    impl Drop for FakeHandle {
        fn drop(&mut self) {
            self.0.borrow_mut().dropped += 1;
        }
    }

    struct FakeClock(Rc<RefCell<State>>);
    impl StopClock for FakeClock {
        fn now(&self) -> Duration {
            self.0.borrow().now
        }
        fn sleep(&mut self, duration: Duration) {
            self.0.borrow_mut().now += duration;
        }
    }

    fn fixture(state: State) -> (WorkerLifecycle<FakeHandle, FakeClock>, Rc<RefCell<State>>) {
        let state = Rc::new(RefCell::new(state));
        let worker =
            WorkerLifecycle::with_clock(FakeHandle(state.clone()), FakeClock(state.clone()));
        (worker, state)
    }

    #[test]
    fn already_reaped_has_no_stop_effect_and_drops_once() {
        let (mut worker, state) = fixture(State {
            exit_at: Some(Duration::ZERO),
            success: true,
            ..State::default()
        });
        assert!(worker.stop().unwrap().clean());
        assert!(worker.stop().unwrap().clean());
        let state = state.borrow();
        assert_eq!((state.graceful, state.forced, state.dropped), (0, 0, 1));
    }

    #[test]
    fn graceful_exit_reconciles_and_repeated_stop_is_cached() {
        let (mut worker, state) = fixture(State {
            exit_at: Some(Duration::from_millis(250)),
            success: true,
            ..State::default()
        });
        assert!(worker.stop().unwrap().clean());
        assert!(worker.stop().unwrap().clean());
        let state = state.borrow();
        assert_eq!(state.now, Duration::from_millis(300));
        assert_eq!((state.graceful, state.forced, state.dropped), (1, 0, 1));
    }

    #[test]
    fn exact_grace_deadline_exit_is_not_forced() {
        let (mut worker, state) = fixture(State {
            exit_at: Some(GRACE),
            success: true,
            ..State::default()
        });
        assert!(worker.stop().unwrap().clean());
        assert_eq!(state.borrow().forced, 0);
    }

    #[test]
    fn forced_exit_never_counts_as_clean() {
        let (mut worker, state) = fixture(State {
            exit_at: Some(GRACE + Duration::from_secs(1)),
            success: true,
            ..State::default()
        });
        let result = worker.stop().unwrap();
        assert_eq!(
            result,
            StopOutcome::Exited {
                success: true,
                forced: true
            }
        );
        assert!(!result.clean());
        assert_eq!(worker.stop().unwrap(), result);
        let state = state.borrow();
        assert_eq!((state.graceful, state.forced, state.dropped), (1, 1, 1));
    }

    #[test]
    fn timeout_retains_handle_and_later_reconcile_releases_once() {
        let (mut worker, state) = fixture(State::default());
        let pending = StopOutcome::Pending { forced: true };
        assert_eq!(worker.stop().unwrap(), pending);
        assert_eq!(worker.stop().unwrap(), pending);
        {
            let mut state = state.borrow_mut();
            assert_eq!(state.now, GRACE + FORCE_GRACE);
            assert_eq!((state.graceful, state.forced, state.dropped), (1, 1, 0));
            state.exit_at = Some(state.now);
        }
        let result = StopOutcome::Exited {
            success: false,
            forced: true,
        };
        assert_eq!(worker.reconcile().unwrap(), Some(result));
        assert_eq!(worker.stop().unwrap(), result);
        assert_eq!(state.borrow().dropped, 1);
    }

    #[test]
    fn unavailable_reap_never_signals_and_nonzero_exit_is_not_clean() {
        let (mut worker, state) = fixture(State {
            poll_error: true,
            exit_at: Some(Duration::ZERO),
            ..State::default()
        });
        assert!(worker.stop().is_err());
        {
            let mut state = state.borrow_mut();
            assert_eq!((state.graceful, state.forced, state.dropped), (0, 0, 0));
            state.poll_error = false;
        }
        let result = worker.stop().unwrap();
        assert_eq!(
            result,
            StopOutcome::Exited {
                success: false,
                forced: false
            }
        );
        assert!(!result.clean());
        assert_eq!(state.borrow().dropped, 1);
    }

    #[test]
    fn uncertain_effects_are_never_retried() {
        let (mut worker, state) = fixture(State {
            graceful_error: true,
            force_error: true,
            ..State::default()
        });
        assert!(worker.stop().is_err());
        assert!(worker.stop().is_err());
        assert_eq!(
            worker.stop().unwrap(),
            StopOutcome::Pending { forced: true }
        );
        let state = state.borrow();
        assert_eq!(state.now, GRACE + FORCE_GRACE);
        assert_eq!((state.graceful, state.forced, state.dropped), (1, 1, 0));
    }
}

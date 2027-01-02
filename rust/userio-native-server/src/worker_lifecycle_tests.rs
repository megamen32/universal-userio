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
    let worker = WorkerLifecycle::with_clock(FakeHandle(state.clone()), FakeClock(state.clone()));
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

#[test]
fn retry_inside_force_window_uses_original_absolute_deadline() {
    let (mut worker, state) = fixture(State {
        graceful_error: true,
        ..State::default()
    });
    assert!(worker.stop().is_err());
    {
        let mut state = state.borrow_mut();
        assert_eq!(state.now, Duration::ZERO);
        assert_eq!((state.graceful, state.forced, state.dropped), (1, 0, 0));
        state.now = GRACE + Duration::from_secs(2);
        state.graceful_error = false;
    }
    assert_eq!(
        worker.stop().unwrap(),
        StopOutcome::Pending { forced: true }
    );
    {
        let state = state.borrow();
        assert_eq!(state.now, GRACE + FORCE_GRACE);
        assert_eq!((state.graceful, state.forced, state.dropped), (1, 1, 0));
    }
    assert_eq!(
        worker.stop().unwrap(),
        StopOutcome::Pending { forced: true }
    );
    assert_eq!(state.borrow().now, GRACE + FORCE_GRACE);
}

#[test]
fn expired_force_window_never_creates_late_effect_and_reaps_naturally() {
    for delay in [
        GRACE + FORCE_GRACE,
        GRACE + FORCE_GRACE + Duration::from_secs(20),
    ] {
        let (mut worker, state) = fixture(State {
            graceful_error: true,
            ..State::default()
        });
        assert!(worker.stop().is_err());
        {
            let mut state = state.borrow_mut();
            state.now = delay;
            state.graceful_error = false;
        }
        let pending = StopOutcome::Pending { forced: false };
        assert_eq!(worker.stop().unwrap(), pending);
        assert_eq!(worker.stop().unwrap(), pending);
        {
            let mut state = state.borrow_mut();
            assert_eq!(state.now, delay);
            assert_eq!((state.graceful, state.forced, state.dropped), (1, 0, 0));
            state.exit_at = Some(delay);
            state.success = false;
        }
        let exit = StopOutcome::Exited {
            success: false,
            forced: false,
        };
        assert_eq!(worker.reconcile().unwrap(), Some(exit));
        assert_eq!(worker.stop().unwrap(), exit);
        assert_eq!(
            (
                state.borrow().graceful,
                state.borrow().forced,
                state.borrow().dropped
            ),
            (1, 0, 1)
        );
    }
}

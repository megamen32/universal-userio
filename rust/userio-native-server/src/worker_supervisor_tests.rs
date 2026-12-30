use super::*;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Default)]
struct GroupState {
    now: Duration,
    exits: HashMap<&'static str, (Duration, bool)>,
    poll_error: Option<&'static str>,
    effects: Vec<(&'static str, &'static str, Duration)>,
}
struct GroupHandle(&'static str, Rc<RefCell<GroupState>>);
impl GroupHandle {
    fn effect(&self, effect: &'static str) {
        let mut state = self.1.borrow_mut();
        let at = state.now;
        state.effects.push((self.0, effect, at));
    }
}
impl OwnedWorkerHandle for GroupHandle {
    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        let state = self.1.borrow();
        if state.poll_error == Some(self.0) {
            return Err(io::Error::other("unavailable worker status"));
        }
        Ok(state
            .exits
            .get(self.0)
            .filter(|(at, _)| *at <= state.now)
            .map(|(_, success)| *success))
    }
    fn request_graceful_stop(&mut self) -> io::Result<()> {
        self.effect("grace");
        Ok(())
    }
    fn force_stop(&mut self) -> io::Result<()> {
        self.effect("force");
        Ok(())
    }
}
impl Drop for GroupHandle {
    fn drop(&mut self) {
        self.effect("release");
    }
}
struct GroupClock(Rc<RefCell<GroupState>>);
impl StopClock for GroupClock {
    fn now(&self) -> Duration {
        self.0.borrow().now
    }
    fn sleep(&mut self, duration: Duration) {
        self.0.borrow_mut().now += duration;
    }
}

fn supervisor() -> (
    WorkerSupervisor<GroupHandle, GroupClock>,
    Rc<RefCell<GroupState>>,
) {
    let state = Rc::new(RefCell::new(GroupState::default()));
    let mut supervisor = WorkerSupervisor::with_clock(
        ["primary", "ingress", "dispatcher", "not-started"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        "primary",
        GroupClock(state.clone()),
    )
    .unwrap();
    for id in ["primary", "ingress", "dispatcher"] {
        assert!(supervisor
            .register(id, GroupHandle(id, state.clone()))
            .is_ok());
    }
    (supervisor, state)
}

fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn one_shared_window_and_primary_last_even_when_both_workers_need_force() {
    let (mut supervisor, state) = supervisor();
    state.borrow_mut().exits.extend([
        ("ingress", (seconds(6), true)),
        ("dispatcher", (seconds(7), false)),
        ("primary", (seconds(8), true)),
    ]);
    let report = supervisor.stop().unwrap();
    assert!(report.complete());
    assert!(!report.clean());
    assert_eq!(report.workers[3].status, WorkerStatus::NotStarted);
    assert_eq!(supervisor.stop().unwrap(), report);
    assert_eq!(
        state.borrow().effects,
        vec![
            ("ingress", "grace", seconds(0)),
            ("dispatcher", "grace", seconds(0)),
            ("ingress", "force", seconds(5)),
            ("dispatcher", "force", seconds(5)),
            ("ingress", "release", seconds(6)),
            ("dispatcher", "release", seconds(7)),
            ("primary", "grace", seconds(7)),
            ("primary", "release", seconds(8)),
        ]
    );
}

#[test]
fn bounded_pending_group_keeps_primary_and_never_resends() {
    let (mut supervisor, state) = supervisor();
    state
        .borrow_mut()
        .exits
        .insert("primary", (seconds(9), true));
    let report = supervisor.stop().unwrap();
    assert!(!report.complete());
    assert!(!report.clean());
    assert_eq!(state.borrow().now, seconds(8));
    assert_eq!(supervisor.stop().unwrap(), report);
    assert_eq!(state.borrow().effects.len(), 4);
    // Both children actually finish; the next call may release them and
    // then begin the primary's own, previously unused shared window.
    state.borrow_mut().exits.extend([
        ("ingress", (seconds(8), true)),
        ("dispatcher", (seconds(8), true)),
    ]);
    let report = supervisor.stop().unwrap();
    assert!(report.complete());
    assert!(!report.clean()); // forced secondary exits remain recorded
    assert_eq!(state.borrow().effects[6], ("primary", "grace", seconds(8)));
    assert_eq!(state.borrow().effects.len(), 8);
}

#[test]
fn unresolved_secondary_initial_reservation_holds_primary_until_caller_resolves() {
    let (mut supervisor, state) = supervisor();
    assert!(supervisor.reserve_initial("not-started").is_ok());
    state.borrow_mut().exits.extend([
        ("ingress", (seconds(1), true)),
        ("dispatcher", (seconds(1), true)),
        ("primary", (seconds(2), true)),
    ]);
    let first = supervisor.stop().unwrap();
    assert!(!first.complete());
    assert!(!first.clean());
    assert!(first.workers[3].initial_start_pending);
    assert_eq!(state.borrow().now, seconds(1));
    assert_eq!(supervisor.stop().unwrap(), first);
    assert_eq!(
        state.borrow().effects,
        vec![
            ("ingress", "grace", seconds(0)),
            ("dispatcher", "grace", seconds(0)),
            ("ingress", "release", seconds(1)),
            ("dispatcher", "release", seconds(1)),
        ]
    );

    // The caller has proved that the reservation produced no live child
    // (or independently reaped a returned handle). Only now is the
    // supervisor allowed to reach the primary worker's stop window.
    supervisor.resolve_initial_failure("not-started").unwrap();
    let final_report = supervisor.stop().unwrap();
    assert!(final_report.complete());
    assert!(final_report.clean());
    assert_eq!(
        state.borrow().effects[4..],
        [
            ("primary", "grace", seconds(1)),
            ("primary", "release", seconds(2)),
        ]
    );
}

#[test]
fn unresolved_secondary_replacement_holds_primary_even_after_prior_generation_reaped() {
    let (mut supervisor, state) = supervisor();
    state.borrow_mut().exits.extend([
        ("ingress", (seconds(0), true)),
        ("dispatcher", (seconds(4), true)),
        ("primary", (seconds(5), true)),
    ]);
    supervisor.reconcile().unwrap();
    let first_generation = supervisor.report().workers[1].generation.clone().unwrap();
    state.borrow_mut().now = seconds(3);
    let ticket = supervisor
        .reserve_replacement("ingress", &first_generation)
        .unwrap();

    let first = supervisor.stop().unwrap();
    assert!(!first.complete());
    assert!(!first.clean());
    assert!(first.workers[1].replacement_pending);
    assert_eq!(state.borrow().now, seconds(4));
    assert_eq!(supervisor.stop().unwrap(), first);
    assert_eq!(
        state.borrow().effects,
        vec![
            ("ingress", "release", seconds(0)),
            ("dispatcher", "grace", seconds(3)),
            ("dispatcher", "release", seconds(4)),
        ]
    );

    // The caller resolves the attempted replacement after independent
    // ownership reconciliation; the prior generation was already reaped.
    supervisor.cancel_replacement(&ticket).unwrap();
    let final_report = supervisor.stop().unwrap();
    assert!(final_report.complete());
    assert!(final_report.clean());
    assert_eq!(
        state.borrow().effects[3..],
        [
            ("primary", "grace", seconds(4)),
            ("primary", "release", seconds(5)),
        ]
    );
}

#[test]
fn unavailable_status_preserves_handle_and_signals_other_known_workers() {
    let (mut supervisor, state) = supervisor();
    state.borrow_mut().poll_error = Some("ingress");
    assert!(supervisor.stop().is_err());
    assert_eq!(
        state.borrow().effects,
        vec![("dispatcher", "grace", seconds(0))]
    );
    assert!(supervisor.stop().is_err());
    assert_eq!(state.borrow().effects.len(), 1);
    {
        let mut state = state.borrow_mut();
        state.now = seconds(8);
        state.poll_error = None;
        state.exits.insert("dispatcher", (seconds(7), true));
    }
    let report = supervisor.stop().unwrap();
    assert!(!report.complete());
    assert_eq!(
        state.borrow().effects,
        vec![
            ("dispatcher", "grace", seconds(0)),
            ("dispatcher", "release", seconds(8)),
        ]
    ); // no force on unknown/never-graceful worker; primary still held
}

#[test]
fn clean_graceful_shutdown_and_configured_id_admission() {
    let (mut supervisor, state) = supervisor();
    assert!(WorkerSupervisor::<GroupHandle, _>::with_clock(
        vec!["a".into(), "a".into()],
        "a",
        GroupClock(state.clone())
    )
    .is_err());
    assert!(WorkerSupervisor::<GroupHandle, _>::with_clock(
        vec!["a".into()],
        "unknown",
        GroupClock(state.clone())
    )
    .is_err());
    let rejected = supervisor
        .register("unknown", GroupHandle("rejected", state.clone()))
        .err()
        .unwrap();
    assert_eq!(rejected.reason, RegistrationError::UnknownWorker);
    assert_eq!(rejected.handle.0, "rejected");
    let duplicate = supervisor
        .register("ingress", GroupHandle("duplicate", state.clone()))
        .err()
        .unwrap();
    assert_eq!(duplicate.reason, RegistrationError::AlreadyRegistered);
    assert_eq!(duplicate.handle.0, "duplicate");
    state.borrow_mut().exits.extend([
        ("ingress", (seconds(1), true)),
        ("dispatcher", (seconds(1), true)),
        ("primary", (seconds(2), true)),
    ]);
    assert!(supervisor.stop().unwrap().clean());
    let late = supervisor
        .register("not-started", GroupHandle("late", state.clone()))
        .err()
        .unwrap();
    assert_eq!(late.reason, RegistrationError::Stopping);
    assert_eq!(late.handle.0, "late");
    assert!(!state
        .borrow()
        .effects
        .iter()
        .any(|(id, _, _)| ["rejected", "duplicate", "late"].contains(id)));
}

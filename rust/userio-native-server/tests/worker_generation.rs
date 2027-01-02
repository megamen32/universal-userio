//! Fictional worker generations; no processes, PIDs, or external effects.

use std::{cell::Cell, io, rc::Rc, time::Duration};
use userio_native_server::worker_lifecycle::{
    OwnedWorkerHandle, RegistrationError, StopClock, WorkerGeneration, WorkerSupervisor,
};

#[derive(Default)]
struct WorkerState {
    exit: Cell<Option<bool>>,
    wait_error: Cell<bool>,
    dropped: Cell<usize>,
    signals: Cell<usize>,
}

struct Handle(Rc<WorkerState>);
impl OwnedWorkerHandle for Handle {
    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        if self.0.wait_error.get() {
            Err(io::Error::other("fictional status unavailable"))
        } else {
            Ok(self.0.exit.get())
        }
    }
    fn request_graceful_stop(&mut self) -> io::Result<()> {
        self.0.signals.set(self.0.signals.get() + 1);
        Ok(())
    }
    fn force_stop(&mut self) -> io::Result<()> {
        self.0.signals.set(self.0.signals.get() + 1);
        Ok(())
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.0.dropped.set(self.0.dropped.get() + 1);
    }
}

struct Clock(Rc<Cell<Duration>>);
impl StopClock for Clock {
    fn now(&self) -> Duration {
        self.0.get()
    }
    fn sleep(&mut self, duration: Duration) {
        self.0.set(self.0.get() + duration);
    }
}

type Supervisor = WorkerSupervisor<Handle, Clock>;

fn fixture() -> (Supervisor, Rc<Cell<Duration>>, Rc<WorkerState>) {
    let now = Rc::new(Cell::new(Duration::ZERO));
    let state = Rc::new(WorkerState::default());
    let mut supervisor = WorkerSupervisor::with_clock(
        ["primary", "ingress", "spare"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        "primary",
        Clock(now.clone()),
    )
    .unwrap();
    assert!(supervisor
        .register("ingress", Handle(state.clone()))
        .is_ok());
    (supervisor, now, state)
}

fn generation(supervisor: &Supervisor, id: &str) -> WorkerGeneration {
    supervisor
        .report()
        .workers
        .into_iter()
        .find(|row| row.id == id)
        .unwrap()
        .generation
        .unwrap()
}

fn seconds(value: u64) -> Duration {
    Duration::from_secs(value)
}

#[test]
fn observed_exact_generation_and_three_second_delay_before_adoption() {
    let (mut supervisor, now, state) = fixture();
    let first = generation(&supervisor, "ingress");
    assert_eq!(first.number(), 1);
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::NotReaped)
    );
    assert_eq!(
        supervisor.reserve_replacement("unknown", &first).err(),
        Some(RegistrationError::UnknownWorker)
    );
    assert_eq!(
        supervisor.reserve_replacement("spare", &first).err(),
        Some(RegistrationError::MissingGeneration)
    );
    now.set(seconds(1));
    state.exit.set(Some(false));
    state.wait_error.set(true);
    assert!(supervisor.reconcile().is_err());
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::NotReaped)
    );
    assert_eq!(state.dropped.get(), 0);
    state.wait_error.set(false);
    supervisor.reconcile().unwrap();
    now.set(seconds(3));
    supervisor.reconcile().unwrap(); // must not reset time of first known exit
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::Backoff {
            remaining: seconds(1)
        })
    );
    now.set(seconds(4));
    let ticket = supervisor.reserve_replacement("ingress", &first).unwrap();
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::PendingReplacement)
    );
    assert_eq!(state.dropped.get(), 1);
    let next = Rc::new(WorkerState::default());
    assert!(supervisor
        .register_replacement(&ticket, Handle(next.clone()))
        .is_ok());
    let second = generation(&supervisor, "ingress");
    assert_eq!(second.number(), 2);
    assert_ne!(first, second);
    let duplicate = Rc::new(WorkerState::default());
    let rejected = supervisor
        .register_replacement(&ticket, Handle(duplicate.clone()))
        .err()
        .unwrap();
    assert_eq!(rejected.reason, RegistrationError::StaleGeneration);
    assert!(Rc::ptr_eq(&rejected.handle.0, &duplicate));
    assert_eq!(duplicate.dropped.get(), 0);
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::StaleGeneration)
    );
    assert_eq!(
        supervisor.reserve_replacement("ingress", &second).err(),
        Some(RegistrationError::NotReaped)
    );
    assert_eq!((next.dropped.get(), state.dropped.get()), (0, 1));
}

#[test]
fn failed_launch_reservations_count_and_cap_latches_stopping() {
    let (mut supervisor, now, state) = fixture();
    state.exit.set(Some(true));
    supervisor.reconcile().unwrap();
    let first = generation(&supervisor, "ingress");
    // Initial registration + 4 cancelled replacement attempts = cap of five.
    for at in [3, 6, 9, 12] {
        now.set(seconds(at));
        let ticket = supervisor.reserve_replacement("ingress", &first).unwrap();
        supervisor.cancel_replacement(&ticket).unwrap();
        assert_eq!(
            supervisor.cancel_replacement(&ticket),
            Err(RegistrationError::InvalidTicket)
        );
    }
    now.set(seconds(15));
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::RestartLimit)
    );
    now.set(seconds(600));
    assert_eq!(
        supervisor.reserve_replacement("ingress", &first).err(),
        Some(RegistrationError::Stopping)
    );
    assert!(supervisor.stop().unwrap().clean());
    assert_eq!(state.dropped.get(), 1);
}

#[test]
fn exact_300_second_boundary_is_retained_and_older_attempt_expires() {
    for (at, accepted) in [(300, false), (301, true)] {
        let (mut supervisor, now, state) = fixture();
        state.exit.set(Some(false));
        supervisor.reconcile().unwrap();
        let first = generation(&supervisor, "ingress");
        for first_at in [3, 6, 9, 12] {
            now.set(seconds(first_at));
            let ticket = supervisor.reserve_replacement("ingress", &first).unwrap();
            supervisor.cancel_replacement(&ticket).unwrap();
        }
        now.set(seconds(at));
        if accepted {
            assert!(supervisor.reserve_replacement("ingress", &first).is_ok());
        } else {
            assert_eq!(
                supervisor.reserve_replacement("ingress", &first).err(),
                Some(RegistrationError::RestartLimit)
            );
        }
    }
}

#[test]
fn foreign_generation_and_cancelled_ticket_cannot_replace_current_slot() {
    let (mut supervisor, now, state) = fixture();
    let (mut other, other_now, other_state) = fixture();
    state.exit.set(Some(false));
    other_state.exit.set(Some(false));
    supervisor.reconcile().unwrap();
    other.reconcile().unwrap();
    now.set(seconds(3));
    other_now.set(seconds(3));
    let first = generation(&supervisor, "ingress");
    let foreign = generation(&other, "ingress");
    assert_eq!(first.number(), foreign.number());
    assert_ne!(first, foreign);
    assert_eq!(
        supervisor.reserve_replacement("ingress", &foreign).err(),
        Some(RegistrationError::StaleGeneration)
    );
    let cancelled = supervisor.reserve_replacement("ingress", &first).unwrap();
    supervisor.cancel_replacement(&cancelled).unwrap();
    let current = supervisor.reserve_replacement("ingress", &first).unwrap();
    let replacement = Rc::new(WorkerState::default());
    let rejected = other
        .register_replacement(&current, Handle(replacement.clone()))
        .err()
        .unwrap();
    assert_eq!(rejected.reason, RegistrationError::StaleGeneration);
    let rejected = supervisor
        .register_replacement(&cancelled, rejected.handle)
        .err()
        .unwrap();
    assert_eq!(rejected.reason, RegistrationError::InvalidTicket);
    assert!(supervisor
        .register_replacement(&current, rejected.handle)
        .is_ok());
    assert_eq!(replacement.dropped.get(), 0);
}

#[test]
fn stopping_with_unresolved_reservation_cannot_report_clean_or_take_replacement() {
    let (mut supervisor, now, state) = fixture();
    state.exit.set(Some(true));
    supervisor.reconcile().unwrap();
    now.set(seconds(3));
    let first = generation(&supervisor, "ingress");
    let ticket = supervisor.reserve_replacement("ingress", &first).unwrap();
    let report = supervisor.stop().unwrap();
    assert!(!report.complete());
    assert!(!report.clean());
    assert!(report.workers[1].replacement_pending);
    let existing = Rc::new(WorkerState::default());
    let rejected = supervisor
        .register_replacement(&ticket, Handle(existing.clone()))
        .err()
        .unwrap();
    assert_eq!(rejected.reason, RegistrationError::Stopping);
    assert_eq!(existing.dropped.get(), 0);
    // Model the caller reconciling its returned already-owned handle before
    // marking the attempted replacement resolved; no process is launched.
    existing.exit.set(Some(true));
    let mut returned = rejected.handle;
    assert_eq!(returned.try_reap().unwrap(), Some(true));
    drop(returned);
    supervisor.cancel_replacement(&ticket).unwrap();
    assert!(supervisor.stop().unwrap().clean());
    assert_eq!(existing.dropped.get(), 1);
}

use super::*;
use serde_json::json;
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Default)]
struct State {
    exit: Cell<Option<bool>>,
    dropped: Cell<usize>,
    reap_error: Cell<bool>,
}

struct Fake(Rc<State>);
impl OwnedWorkerHandle for Fake {
    fn try_reap(&mut self) -> io::Result<Option<bool>> {
        if self.0.reap_error.get() {
            Err(io::Error::other("fictional status unavailable"))
        } else {
            Ok(self.0.exit.get())
        }
    }
    fn request_graceful_stop(&mut self) -> io::Result<()> {
        panic!("no actual stop expected")
    }
    fn force_stop(&mut self) -> io::Result<()> {
        panic!("no actual stop expected")
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.0.dropped.set(self.0.dropped.get() + 1);
    }
}

struct Clock(Rc<Cell<Duration>>);
impl StopClock for Clock {
    fn now(&self) -> Duration {
        self.0.get()
    }
    fn sleep(&mut self, time: Duration) {
        self.0.set(self.0.get() + time);
    }
}

fn supervisor() -> (WorkerSupervisor<Fake, Clock>, Rc<Cell<Duration>>) {
    let clock = Rc::new(Cell::new(Duration::ZERO));
    (
        WorkerSupervisor::with_clock(vec![ID.to_owned()], ID, Clock(clock.clone())).unwrap(),
        clock,
    )
}

fn spec() -> TelegramProcessSpec {
    let value: Value = serde_json::from_str(include_str!(
        "../../../deploy/containers/telegram-rust.process.example.json"
    ))
    .unwrap();
    TelegramProcessSpec::from_existing_process(&value)
        .ok()
        .unwrap()
}

fn generation(supervisor: &WorkerSupervisor<Fake, Clock>) -> WorkerGeneration {
    supervisor.report().workers[0].generation.clone().unwrap()
}

#[test]
fn exact_existing_command_defaults_and_configures_without_launch() {
    let spec = spec();
    let command = spec.command(0);
    assert_eq!(command.get_program(), EXECUTABLE);
    assert_eq!(command.get_args().count(), 0);
    assert_eq!(
        command.get_current_dir(),
        Some(std::path::Path::new(DEFAULT_CWD))
    );
    assert_eq!(spec.environment.get("PATH").unwrap(), DEFAULT_PATH);
    assert_eq!(spec.environment.get("PYTHONUNBUFFERED").unwrap(), "1");
    assert_eq!(command.get_envs().count(), 3); // example journal + two defaults
    let credentials = spec.credentials.as_ref().unwrap();
    assert_eq!((credentials.uid, credentials.gid), (1000, 1000));
    assert!(credentials.groups.is_empty());
    let synthetic = TelegramProcessSpec::from_existing_process(&json!({
        "name": ID, "command": [EXECUTABLE], "cwd": "/fixture",
        "uid": 1000, "gid": 1001, "groups": [1002],
        "environment": {"PATH": "/fixture/bin", "PYTHONUNBUFFERED": "old"}
    }))
    .ok()
    .unwrap();
    assert_eq!(synthetic.environment.get("PATH").unwrap(), "/fixture/bin");
    assert_eq!(synthetic.environment.get("PYTHONUNBUFFERED").unwrap(), "1");
    assert_eq!(synthetic.credentials.as_ref().unwrap().groups, [1002]);
    assert!(TelegramProcessSpec::from_existing_process(&json!({
        "name": ID, "command": [EXECUTABLE, "unexpected"]
    }))
    .is_err());
    assert!(TelegramProcessSpec::from_existing_process(&json!({
        "name": "unknown", "command": [EXECUTABLE]
    }))
    .is_err());
}

#[test]
fn aggregate_config_starts_only_the_one_existing_fixed_telegram_row() {
    let (mut supervisor, _) = supervisor();
    let launch_count = Cell::new(0);
    let fake = Rc::new(State::default());
    let release_row: Value = serde_json::from_str(include_str!(
        "../../../deploy/containers/telegram-rust.process.example.json"
    ))
    .unwrap();
    let without = json!({"processes": [{"name": "core", "command": ["fixture"]}]});
    let skipped = start_configured_with(
        &mut supervisor,
        &without,
        |_| -> Result<Fake, LaunchError<()>> { panic!("no configured Telegram") },
    );
    assert!(matches!(skipped, Ok(None)));
    let duplicate = json!({"processes": [release_row.clone(), release_row.clone()]});
    let refused = start_configured_with(
        &mut supervisor,
        &duplicate,
        |_| -> Result<Fake, LaunchError<()>> { panic!("duplicate config") },
    );
    assert!(matches!(refused, Err(StartError::Config(_))));
    let wrong = json!({"processes": [{"name": ID, "command": ["not-telegram"]}]});
    let refused = start_configured_with(
        &mut supervisor,
        &wrong,
        |_| -> Result<Fake, LaunchError<()>> { panic!("wrong fixed command") },
    );
    assert!(matches!(refused, Err(StartError::Config(_))));
    let config = json!({"primary": "core", "processes": [
        {"name": "core", "command": ["fixture"]}, release_row
    ]});
    let chosen = start_configured_with(&mut supervisor, &config, |spec| {
        assert_eq!(spec.environment.get("PATH").unwrap(), DEFAULT_PATH);
        launch_count.set(launch_count.get() + 1);
        Ok::<_, LaunchError<()>>(Fake(fake.clone()))
    });
    assert!(matches!(chosen, Ok(Some(_))));
    assert_eq!(launch_count.get(), 1);
    assert_eq!(generation(&supervisor).number(), 1);
}

#[test]
fn acquired_worker_tick_waits_restarts_once_and_never_launches_after_stop() {
    let (mut supervisor, clock) = supervisor();
    let spec = spec();
    let first = Rc::new(State::default());
    let next = Rc::new(State::default());
    let launches = Cell::new(0);
    let mut launch = |_: &TelegramProcessSpec| {
        launches.set(launches.get() + 1);
        Ok::<_, LaunchError<()>>(Fake(next.clone()))
    };
    assert!(start_with(&mut supervisor, &spec, None, |_| {
        Ok::<_, LaunchError<()>>(Fake(first.clone()))
    })
    .is_ok());
    assert!(matches!(
        poll_configured_with(&mut supervisor, None, &mut launch),
        Ok(TickState::NotConfigured)
    ));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Waiting)
    ));
    first.exit.set(Some(false));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Backoff)
    ));
    clock.set(Duration::from_secs(2));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Backoff)
    ));
    assert_eq!(launches.get(), 0);
    clock.set(Duration::from_secs(3));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Restarted)
    ));
    assert_eq!(generation(&supervisor).number(), 2);
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Waiting)
    ));
    assert_eq!(launches.get(), 1);
    next.exit.set(Some(false));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Backoff)
    ));
    clock.set(Duration::from_secs(6));
    supervisor.request_shutdown();
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), &mut launch),
        Ok(TickState::Stopping)
    ));
    assert_eq!(launches.get(), 1);
}

#[test]
fn configured_but_not_acquired_worker_does_not_infer_initial_launch() {
    let (mut supervisor, _) = supervisor();
    let result = poll_configured_with(
        &mut supervisor,
        Some(&spec()),
        |_| -> Result<Fake, LaunchError<()>> { panic!("no registration proof") },
    );
    assert!(matches!(result, Err(TickError::Unowned)));
}

#[test]
fn uncertain_worker_reconciliation_cannot_launch_a_new_generation() {
    let (mut supervisor, _) = supervisor();
    let spec = spec();
    let first = Rc::new(State::default());
    let forbidden = |_: &TelegramProcessSpec| -> Result<Fake, LaunchError<()>> {
        panic!("uncertain ownership must not launch")
    };
    let ticket = supervisor.reserve_initial(ID).unwrap();
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), forbidden),
        Err(TickError::Unresolved)
    ));
    assert!(supervisor.resolve_initial_failure(&ticket).is_ok());
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), forbidden),
        Ok(TickState::Stopping)
    ));
    // A separate successful startup exercises fatal polling failure; the
    // previous unresolved startup is not revived on the same supervisor.
    let (mut supervisor, clock) = self::supervisor();
    assert!(start_with(&mut supervisor, &spec, None, |_| {
        Ok::<_, LaunchError<()>>(Fake(first.clone()))
    })
    .is_ok());
    first.exit.set(Some(false));
    first.reap_error.set(true);
    clock.set(Duration::from_secs(30));
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), forbidden),
        Err(TickError::Poll(_))
    ));
    assert_eq!(generation(&supervisor).number(), 1);
    assert_eq!(first.dropped.get(), 0);
    // Even when status becomes available, a fatal tick cannot be retried
    // into a new start. Only the stop path may reconcile the old handle.
    first.reap_error.set(false);
    assert!(matches!(
        poll_configured_with(&mut supervisor, Some(&spec), forbidden),
        Ok(TickState::Stopping)
    ));
    assert_eq!(first.dropped.get(), 0);
    assert!(supervisor.stop().unwrap().complete());
    assert_eq!(first.dropped.get(), 1);
}

#[test]
fn starts_once_and_restarts_only_owned_reaped_generation_after_delay() {
    let (mut supervisor, clock) = supervisor();
    let spec = spec();
    let first = Rc::new(State::default());
    let launches = Cell::new(0);
    assert!(start_with(&mut supervisor, &spec, None, |_| {
        launches.set(launches.get() + 1);
        Ok::<_, LaunchError<()>>(Fake(first.clone()))
    })
    .is_ok());
    let prior = generation(&supervisor);
    let duplicate = start_with(
        &mut supervisor,
        &spec,
        None,
        |_| -> Result<Fake, LaunchError<()>> { panic!("duplicate initial launch") },
    );
    assert!(matches!(
        duplicate,
        Err(StartError::Registration(
            RegistrationError::AlreadyRegistered
        ))
    ));
    let denied = start_with(
        &mut supervisor,
        &spec,
        Some(&prior),
        |_| -> Result<Fake, LaunchError<()>> { panic!("prior active") },
    );
    assert!(matches!(
        denied,
        Err(StartError::Registration(RegistrationError::NotReaped))
    ));
    first.exit.set(Some(false));
    supervisor.reconcile().unwrap();
    let premature = start_with(
        &mut supervisor,
        &spec,
        Some(&prior),
        |_| -> Result<Fake, LaunchError<()>> { panic!("backoff") },
    );
    assert!(matches!(
        premature,
        Err(StartError::Registration(RegistrationError::Backoff { .. }))
    ));
    clock.set(Duration::from_secs(3));
    let next = Rc::new(State::default());
    assert!(start_with(&mut supervisor, &spec, Some(&prior), |_| {
        launches.set(launches.get() + 1);
        Ok::<_, LaunchError<()>>(Fake(next.clone()))
    })
    .is_ok());
    assert_eq!(launches.get(), 2);
    assert_eq!(first.dropped.get(), 1);
    assert_eq!(generation(&supervisor).number(), 2);
}

#[test]
fn failed_initial_launch_enters_shutdown_without_unowned_child() {
    let (mut supervisor, _) = supervisor();
    let spec = spec();
    let failure = start_with(&mut supervisor, &spec, None, |_| {
        Err::<Fake, _>(LaunchError::<()>::Spawn(io::Error::other(
            "fixture failure",
        )))
    });
    assert!(matches!(failure, Err(StartError::Spawn(_))));
    assert!(supervisor.stop().unwrap().clean());
    let denied = start_with(
        &mut supervisor,
        &spec,
        None,
        |_| -> Result<Fake, LaunchError<()>> { panic!("stopping") },
    );
    assert!(matches!(
        denied,
        Err(StartError::Registration(RegistrationError::Stopping))
    ));
}

#[test]
fn attachment_failure_retains_owned_handle_and_initial_pending() {
    let (mut supervisor, _) = supervisor();
    let state = Rc::new(State::default());
    let failure = start_with(&mut supervisor, &spec(), None, |_| {
        Err::<Fake, _>(LaunchError::Unattached(Fake(state.clone())))
    });
    let Err(StartError::Unattached(mut pending)) = failure else {
        panic!("must retain unattached owned handle")
    };
    let report = supervisor.stop().unwrap();
    assert!(!report.complete());
    assert!(!report.clean());
    assert!(report.workers[0].initial_start_pending);
    assert!(report.workers[0].unattached_exit.is_none());
    assert_eq!(state.dropped.get(), 0);
    assert_eq!(
        pending
            .reconcile_with(&mut supervisor, Fake::try_reap)
            .unwrap(),
        CleanupState::Pending
    );
    state.reap_error.set(true);
    assert!(matches!(
        pending.reconcile_with(&mut supervisor, Fake::try_reap),
        Err(CleanupError::Reap(_))
    ));
    assert!(supervisor.report().workers[0].initial_start_pending);
    assert!(supervisor.report().workers[0].unattached_exit.is_none());
    state.reap_error.set(false);
    state.exit.set(Some(false));
    assert_eq!(
        pending
            .reconcile_with(&mut supervisor, Fake::try_reap)
            .unwrap(),
        CleanupState::Reaped { success: false }
    );
    assert_eq!(
        pending
            .reconcile_with(&mut supervisor, |_| panic!("never re-reap"))
            .unwrap(),
        CleanupState::AlreadyResolved { success: false }
    );
    let report = supervisor.stop().unwrap();
    assert!(report.complete());
    assert!(
        !report.clean(),
        "a nonzero reaped child was not a clean stop"
    );
    assert!(report.workers[0].generation.is_none());
    let exit = report.workers[0].unattached_exit.as_ref().unwrap();
    assert!(!exit.success);
    assert!(exit.prior_generation.is_none());
    assert_eq!(state.dropped.get(), 1);
}

#[test]
fn attachment_failure_during_restart_retains_exact_reservation() {
    let (mut supervisor, clock) = supervisor();
    let spec = spec();
    let first = Rc::new(State::default());
    assert!(start_with(&mut supervisor, &spec, None, |_| {
        Ok::<_, LaunchError<Fake>>(Fake(first.clone()))
    })
    .is_ok());
    let prior = generation(&supervisor);
    first.exit.set(Some(true));
    supervisor.reconcile().unwrap();
    clock.set(Duration::from_secs(3));
    let state = Rc::new(State::default());
    let failure = start_with(&mut supervisor, &spec, Some(&prior), |_| {
        Err::<Fake, _>(LaunchError::Unattached(Fake(state.clone())))
    });
    let Err(StartError::Unattached(mut pending)) = failure else {
        panic!("must retain unattached owned handle and exact ticket")
    };
    assert_eq!(generation(&supervisor), prior);
    assert!(!supervisor.stop().unwrap().complete());
    state.exit.set(Some(false));
    assert_eq!(
        pending
            .reconcile_with(&mut supervisor, Fake::try_reap)
            .unwrap(),
        CleanupState::Reaped { success: false }
    );
    let report = supervisor.stop().unwrap();
    assert!(report.complete());
    assert!(
        !report.clean(),
        "the successful prior exit cannot hide the failed unattached replacement"
    );
    assert_eq!(report.workers[0].generation.as_ref(), Some(&prior));
    assert_eq!(
        report.workers[0].status,
        WorkerStatus::Owned(StopOutcome::Exited {
            success: true,
            forced: false
        })
    );
    let exit = report.workers[0].unattached_exit.as_ref().unwrap();
    assert!(!exit.success);
    assert_eq!(exit.prior_generation.as_ref(), Some(&prior));
    assert_eq!(state.dropped.get(), 1);
}

#[test]
fn reaped_initial_child_cannot_resolve_another_supervisors_same_named_reservation() {
    let (mut owner, _) = supervisor();
    let (mut foreign, _) = supervisor();
    let foreign_ticket = foreign.reserve_initial(ID).unwrap();
    let state = Rc::new(State::default());
    let failure = start_with(&mut owner, &spec(), None, |_| {
        Err::<Fake, _>(LaunchError::Unattached(Fake(state.clone())))
    });
    let Err(StartError::Unattached(mut pending)) = failure else {
        panic!("attachment failure");
    };
    state.exit.set(Some(false));
    assert!(matches!(
        pending.reconcile_with(&mut foreign, Fake::try_reap),
        Err(CleanupError::Reservation(RegistrationError::InvalidTicket))
    ));
    assert!(foreign.report().workers[0].initial_start_pending);
    assert!(owner.report().workers[0].initial_start_pending);
    assert!(foreign.report().workers[0].unattached_exit.is_none());
    assert!(owner.report().workers[0].unattached_exit.is_none());
    assert_eq!(state.dropped.get(), 0);
    assert_eq!(
        pending
            .reconcile_with(&mut owner, |_| panic!("terminal already observed"))
            .unwrap(),
        CleanupState::Reaped { success: false }
    );
    assert_eq!(state.dropped.get(), 1);
    assert!(!owner.report().workers[0].initial_start_pending);
    assert!(
        !owner.report().workers[0]
            .unattached_exit
            .as_ref()
            .unwrap()
            .success
    );
    assert!(foreign.report().workers[0].initial_start_pending);
    assert!(foreign.report().workers[0].unattached_exit.is_none());
    assert_eq!(
        pending
            .reconcile_with(&mut foreign, |_| panic!("already resolved"))
            .unwrap(),
        CleanupState::AlreadyResolved { success: false }
    );
    assert!(foreign.report().workers[0].initial_start_pending);
    foreign.resolve_initial_failure(&foreign_ticket).unwrap();
    assert!(foreign.report().workers[0].unattached_exit.is_none());
}

#[test]
fn successful_unattached_terminal_is_reported_without_installing_a_generation() {
    let (mut owner, _) = supervisor();
    let state = Rc::new(State::default());
    let failure = start_with(&mut owner, &spec(), None, |_| {
        Err::<Fake, _>(LaunchError::Unattached(Fake(state.clone())))
    });
    let Err(StartError::Unattached(mut pending)) = failure else {
        panic!("attachment failure");
    };
    state.exit.set(Some(true));
    assert_eq!(
        pending.reconcile_with(&mut owner, Fake::try_reap).unwrap(),
        CleanupState::Reaped { success: true }
    );
    let report = owner.stop().unwrap();
    assert!(report.complete());
    // Clean shutdown outcome only, not success of the original startup.
    assert!(report.clean());
    assert!(report.workers[0].generation.is_none());
    assert_eq!(report.workers[0].status, WorkerStatus::NotStarted);
    let exit = report.workers[0].unattached_exit.as_ref().unwrap();
    assert!(exit.success);
    assert!(exit.prior_generation.is_none());
}

#[test]
fn stopping_tick_neither_polls_owned_handle_nor_launches_even_without_a_spec() {
    let (mut owner, _) = supervisor();
    let spec = spec();
    let state = Rc::new(State::default());
    assert!(
        start_with(&mut owner, &spec, None, |_| Ok::<_, LaunchError<()>>(Fake(
            state.clone()
        )))
        .is_ok()
    );
    owner.request_shutdown();
    state.reap_error.set(true); // any attempted reconciliation would fail
    let forbidden = |_: &TelegramProcessSpec| -> Result<Fake, LaunchError<()>> {
        panic!("stopping must not launch")
    };
    assert!(matches!(
        poll_configured_with(&mut owner, Some(&spec), forbidden),
        Ok(TickState::Stopping)
    ));
    assert!(matches!(
        poll_configured_with(&mut owner, None, forbidden),
        Ok(TickState::Stopping)
    ));
    assert_eq!(state.dropped.get(), 0);
    assert!(!owner.report().complete());
    state.reap_error.set(false);
    state.exit.set(Some(true));
    assert!(owner.stop().unwrap().clean());
    assert_eq!(state.dropped.get(), 1);
}

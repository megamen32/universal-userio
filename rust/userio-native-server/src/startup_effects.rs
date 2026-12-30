//! Fixed Telegram worker launch for the existing operator-generated release
//! configuration. Not reachable from HTTP/CLI, no runtime activation here.
//! Input is the trusted existing process spec, never a request/env/argv from a
//! caller. The native image must first provide this exact deployed binary and
//! the existing operator-bound configuration/identity.

use crate::{
    owned_child::{ChildAttachError, OwnedChild},
    worker_lifecycle::{
        OwnedWorkerHandle, RegistrationError, RejectedWorker, ReplacementTicket, StopClock,
        StopOutcome, WorkerGeneration, WorkerStatus, WorkerSupervisor,
    },
};
use serde_json::Value;
use std::{collections::BTreeMap, io, os::unix::process::CommandExt, process::Command};

const ID: &str = "telegram";
const EXECUTABLE: &str = "/usr/local/bin/userio-telegram-grammers";
const DEFAULT_CWD: &str = "/opt/universal-userio";
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

struct Credentials {
    uid: u32,
    gid: u32,
    groups: Vec<u32>,
}

/// Existing release-generator fields; no arbitrary executable or arguments.
pub(crate) struct TelegramProcessSpec {
    cwd: String,
    environment: BTreeMap<String, String>,
    credentials: Option<Credentials>,
}

fn numeric(value: &Value) -> Result<u32, &'static str> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or("invalid worker identity")
}

impl TelegramProcessSpec {
    /// Select the existing Telegram row from the already-admitted aggregate
    /// release process configuration. No alternate file or supplied argv is
    /// accepted. Other already-configured workers belong to their own lanes.
    pub(crate) fn from_existing_configuration(
        config: &Value,
    ) -> Result<Option<Self>, &'static str> {
        let processes = config
            .get("processes")
            .and_then(Value::as_array)
            .filter(|rows| !rows.is_empty())
            .ok_or("invalid worker process configuration")?;
        let mut telegram = processes
            .iter()
            .filter(|row| row.get("name").and_then(Value::as_str) == Some(ID));
        let Some(row) = telegram.next() else {
            return Ok(None);
        };
        if telegram.next().is_some() {
            return Err("duplicate configured Telegram worker");
        }
        Self::from_existing_process(row).map(Some)
    }

    /// Translate the already-admitted release spec. The release generator
    /// emits string-valued environment entries and numeric credentials.
    /// No file is loaded or inferred, and errors never echo configuration.
    pub(crate) fn from_existing_process(spec: &Value) -> Result<Self, &'static str> {
        if spec.get("name").and_then(Value::as_str) != Some(ID)
            || spec
                .get("command")
                .and_then(Value::as_array)
                .is_none_or(|argv| argv.len() != 1 || argv[0].as_str() != Some(EXECUTABLE))
        {
            return Err("not the existing fixed Telegram worker");
        }
        let cwd = match spec.get("cwd") {
            Some(value) => value.as_str().ok_or("invalid worker directory")?,
            None => DEFAULT_CWD,
        }
        .to_owned();
        let mut environment = BTreeMap::new();
        if let Some(values) = spec.get("environment") {
            for (key, value) in values.as_object().ok_or("invalid worker environment")? {
                environment.insert(
                    key.clone(),
                    value
                        .as_str()
                        .ok_or("invalid worker environment")?
                        .to_owned(),
                );
            }
        }
        environment
            .entry("PATH".into())
            .or_insert_with(|| DEFAULT_PATH.into());
        environment.insert("PYTHONUNBUFFERED".into(), "1".into());
        let uid = spec.get("uid").map(numeric).transpose()?.unwrap_or(0);
        let credentials = if uid == 0 {
            None
        } else {
            let gid = spec.get("gid").map(numeric).transpose()?.unwrap_or(uid);
            let groups = match spec.get("groups") {
                Some(values) => values
                    .as_array()
                    .ok_or("invalid worker groups")?
                    .iter()
                    .map(numeric)
                    .collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
            };
            Some(Credentials { uid, gid, groups })
        };
        Ok(Self {
            cwd,
            environment,
            credentials,
        })
    }

    /// Preserve Popen's explicit environment, working directory, new session,
    /// and existing root-to-worker identity drop. An already unprivileged
    /// supervisor does not acquire or switch privileges (legacy condition).
    fn command(&self, parent_uid: u32) -> Command {
        let mut command = Command::new(EXECUTABLE);
        command
            .current_dir(&self.cwd)
            .env_clear()
            .envs(&self.environment);
        let drop_identity = self
            .credentials
            .as_ref()
            .filter(|_| parent_uid == 0)
            .map(|credentials| (credentials.uid, credentials.gid, credentials.groups.clone()));
        // SAFETY: this closure executes only in the forked child before exec.
        // Capture owned values first; only fixed signal-safe system calls and
        // errno conversion occur inside. No shell, allocation, or parent
        // identity changes. Supplementary groups precede dropping gid/uid.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some((uid, gid, groups)) = &drop_identity {
                    if libc::syscall(libc::SYS_setgroups, groups.len(), groups.as_ptr()) != 0
                        || libc::setgid(*gid) != 0
                        || libc::setuid(*uid) != 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        command
    }
}

enum LaunchError<U> {
    Spawn(io::Error),
    Unattached(U),
}

fn launch_telegram(
    spec: &TelegramProcessSpec,
) -> Result<OwnedChild, LaunchError<ChildAttachError>> {
    // SAFETY: read the existing real supervisor UID; no privilege change.
    let uid = unsafe { libc::getuid() };
    let child = spec.command(uid).spawn().map_err(LaunchError::Spawn)?;
    OwnedChild::attach(child).map_err(LaunchError::Unattached)
}

/// A failed spawn has no child; an attachment/adoption failure retains the
/// actual returned handle and pending reservation until the caller reaps it.
pub(crate) enum StartError<H, U> {
    Config(&'static str),
    Registration(RegistrationError),
    Spawn(io::Error),
    Resolution {
        cause: io::Error,
        reason: RegistrationError,
        ticket: Option<ReplacementTicket>,
    },
    Unattached {
        child: U,
        ticket: Option<ReplacementTicket>,
    },
    Rejected {
        worker: RejectedWorker<H>,
        ticket: Option<ReplacementTicket>,
    },
}

/// The trusted startup composition invokes this only after the existing
/// primary readiness/identity boundary succeeded. The returned spec is kept
/// for generation restarts; no configuration is re-read or supplied by HTTP.
pub(crate) fn start_telegram<C: StopClock>(
    supervisor: &mut WorkerSupervisor<OwnedChild, C>,
    existing_config: &Value,
) -> Result<Option<TelegramProcessSpec>, StartError<OwnedChild, ChildAttachError>> {
    start_configured_with(supervisor, existing_config, launch_telegram)
}

fn start_configured_with<H: OwnedWorkerHandle, C: StopClock, U>(
    supervisor: &mut WorkerSupervisor<H, C>,
    existing_config: &Value,
    launch: impl FnOnce(&TelegramProcessSpec) -> Result<H, LaunchError<U>>,
) -> Result<Option<TelegramProcessSpec>, StartError<H, U>> {
    let Some(spec) = TelegramProcessSpec::from_existing_configuration(existing_config)
        .map_err(StartError::Config)?
    else {
        return Ok(None);
    };
    start_with(supervisor, &spec, None, launch)?;
    Ok(Some(spec))
}

/// Outcomes of one poll in the existing post-start supervisor loop.
/// These indicate process ownership only, never service or store readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TickState {
    NotConfigured,
    Waiting,
    Backoff,
    Restarted,
    Stopping,
}

pub(crate) enum TickError<H, U> {
    Poll(io::Error),
    Unowned,
    Unresolved,
    Start(StartError<H, U>),
}

/// The caller retains the original admitted startup spec. Reconcile and
/// select the exact owned generation here rather than accepting a generation
/// from a caller. No initial launch can occur through this path.
pub(crate) fn poll_configured_telegram<C: StopClock>(
    supervisor: &mut WorkerSupervisor<OwnedChild, C>,
    spec: Option<&TelegramProcessSpec>,
) -> Result<TickState, TickError<OwnedChild, ChildAttachError>> {
    poll_configured_with(supervisor, spec, launch_telegram)
}

fn poll_configured_with<H: OwnedWorkerHandle, C: StopClock, U>(
    supervisor: &mut WorkerSupervisor<H, C>,
    spec: Option<&TelegramProcessSpec>,
    launch: impl FnOnce(&TelegramProcessSpec) -> Result<H, LaunchError<U>>,
) -> Result<TickState, TickError<H, U>> {
    let Some(spec) = spec else {
        return Ok(TickState::NotConfigured);
    };
    let report = supervisor.reconcile().map_err(TickError::Poll)?;
    let row = report
        .workers
        .into_iter()
        .find(|row| row.id == ID)
        .ok_or(TickError::Unowned)?;
    if row.initial_start_pending || row.replacement_pending {
        return Err(TickError::Unresolved);
    }
    let generation = row.generation.ok_or(TickError::Unowned)?;
    match row.status {
        WorkerStatus::NotStarted => return Err(TickError::Unowned),
        WorkerStatus::Owned(StopOutcome::Pending { .. }) => return Ok(TickState::Waiting),
        WorkerStatus::Owned(StopOutcome::Exited { .. }) => {}
    }
    // Reserve again inside start_with. The supervisor owns the backoff,
    // start budget, stopping state, generation token and launch reservation.
    match start_with(supervisor, spec, Some(&generation), launch) {
        Ok(()) => Ok(TickState::Restarted),
        Err(StartError::Registration(RegistrationError::Backoff { .. })) => Ok(TickState::Backoff),
        Err(StartError::Registration(RegistrationError::Stopping)) => Ok(TickState::Stopping),
        Err(error) => Err(TickError::Start(error)),
    }
}

/// Shared real effect path, with a private fake launcher for deterministic
/// fixtures. The existing supervisor reserves before calling the launcher.
fn start_with<H: OwnedWorkerHandle, C: StopClock, U>(
    supervisor: &mut WorkerSupervisor<H, C>,
    spec: &TelegramProcessSpec,
    generation: Option<&WorkerGeneration>,
    launch: impl FnOnce(&TelegramProcessSpec) -> Result<H, LaunchError<U>>,
) -> Result<(), StartError<H, U>> {
    let ticket = match generation {
        Some(generation) => Some(
            supervisor
                .reserve_replacement(ID, generation)
                .map_err(StartError::Registration)?,
        ),
        None => {
            supervisor
                .reserve_initial(ID)
                .map_err(StartError::Registration)?;
            None
        }
    };
    match launch(spec) {
        Ok(handle) => {
            let registered = match &ticket {
                Some(ticket) => supervisor.register_replacement(ticket, handle),
                None => supervisor.register_reserved_initial(ID, handle),
            };
            registered.map_err(|worker| {
                supervisor.request_shutdown();
                StartError::Rejected { worker, ticket }
            })
        }
        Err(LaunchError::Spawn(cause)) => {
            let resolved = match &ticket {
                Some(ticket) => supervisor.cancel_replacement(ticket),
                None => supervisor.resolve_initial_failure(ID),
            };
            // Legacy initial/restart start error raises and enters shutdown.
            supervisor.request_shutdown();
            match resolved {
                Ok(()) => Err(StartError::Spawn(cause)),
                Err(reason) => Err(StartError::Resolution {
                    cause,
                    reason,
                    ticket,
                }),
            }
        }
        Err(LaunchError::Unattached(child)) => {
            supervisor.request_shutdown();
            // The returned child is still owned by the caller; never mark
            // this startup resolved until actual reap.
            Err(StartError::Unattached { child, ticket })
        }
    }
}

#[cfg(test)]
mod tests {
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
        let (mut supervisor, clock) = supervisor();
        let spec = spec();
        let first = Rc::new(State::default());
        let forbidden = |_: &TelegramProcessSpec| -> Result<Fake, LaunchError<()>> {
            panic!("uncertain ownership must not launch")
        };
        assert!(supervisor.reserve_initial(ID).is_ok());
        assert!(matches!(
            poll_configured_with(&mut supervisor, Some(&spec), forbidden),
            Err(TickError::Unresolved)
        ));
        assert!(supervisor.resolve_initial_failure(ID).is_ok());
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
        let Err(StartError::Unattached {
            child: mut owned,
            ticket: None,
        }) = failure
        else {
            panic!("must retain unattached owned handle")
        };
        let report = supervisor.stop().unwrap();
        assert!(!report.complete());
        assert!(!report.clean());
        assert!(report.workers[0].initial_start_pending);
        assert_eq!(state.dropped.get(), 0);
        // Caller reconciles the returned child, then resolves the reservation.
        state.exit.set(Some(false));
        assert_eq!(owned.try_reap().unwrap(), Some(false));
        drop(owned);
        supervisor.resolve_initial_failure(ID).unwrap();
        assert!(supervisor.stop().unwrap().complete());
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
        first.exit.set(Some(false));
        supervisor.reconcile().unwrap();
        clock.set(Duration::from_secs(3));
        let state = Rc::new(State::default());
        let failure = start_with(&mut supervisor, &spec, Some(&prior), |_| {
            Err::<Fake, _>(LaunchError::Unattached(Fake(state.clone())))
        });
        let Err(StartError::Unattached {
            child: mut owned,
            ticket: Some(ticket),
        }) = failure
        else {
            panic!("must retain owned handle and exact ticket")
        };
        assert_eq!(generation(&supervisor), prior);
        assert!(!supervisor.stop().unwrap().complete());
        state.exit.set(Some(false));
        assert_eq!(owned.try_reap().unwrap(), Some(false));
        drop(owned);
        supervisor.cancel_replacement(&ticket).unwrap();
        assert!(supervisor.stop().unwrap().complete());
        assert_eq!(state.dropped.get(), 1);
    }
}

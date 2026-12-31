//! Fixed Telegram worker launch for the existing operator-generated release
//! configuration. Not reachable from HTTP/CLI, no runtime activation here.
//! Input is the trusted existing process spec, never a request/env/argv from a
//! caller. The native image must first provide this exact deployed binary and
//! the existing operator-bound configuration/identity.

use crate::{
    owned_child::{ChildAttachError, OwnedChild},
    worker_lifecycle::{
        InitialTicket, OwnedWorkerHandle, RegistrationError, RejectedWorker, ReplacementTicket,
        StopClock, StopOutcome, WorkerGeneration, WorkerStatus, WorkerSupervisor,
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

pub(crate) enum StartReservation {
    Initial(InitialTicket),
    Replacement(ReplacementTicket),
}

impl StartReservation {
    fn resolve<H: OwnedWorkerHandle, C: StopClock>(
        &self,
        supervisor: &mut WorkerSupervisor<H, C>,
    ) -> Result<(), RegistrationError> {
        match self {
            Self::Initial(ticket) => supervisor.resolve_initial_failure(ticket),
            Self::Replacement(ticket) => supervisor.cancel_replacement(ticket),
        }
    }

    /// Only PendingUnattached's cached terminal observation calls this.
    /// Spawn failures without a child continue to use ordinary resolve.
    fn resolve_reaped<H: OwnedWorkerHandle, C: StopClock>(
        &self,
        supervisor: &mut WorkerSupervisor<H, C>,
        success: bool,
    ) -> Result<(), RegistrationError> {
        match self {
            Self::Initial(ticket) => supervisor.resolve_initial_reaped(ticket, success),
            Self::Replacement(ticket) => supervisor.resolve_replacement_reaped(ticket, success),
        }
    }
}

/// A failed pidfd attachment leaves the exact original child with the
/// caller. Only a terminal wait result may resolve the matching reservation.
/// Never signal this unverified child or retry a launch through this object.
#[must_use]
pub(crate) struct PendingUnattached<U> {
    child: Option<U>,
    reservation: StartReservation,
    terminal: Option<bool>,
    resolved: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CleanupState {
    Pending,
    Reaped { success: bool },
    AlreadyResolved { success: bool },
}

#[derive(Debug)]
pub(crate) enum CleanupError {
    Reap(io::Error),
    Reservation(RegistrationError),
}

impl<U> PendingUnattached<U> {
    fn reconcile_with<H: OwnedWorkerHandle, C: StopClock>(
        &mut self,
        supervisor: &mut WorkerSupervisor<H, C>,
        wait: impl FnOnce(&mut U) -> io::Result<Option<bool>>,
    ) -> Result<CleanupState, CleanupError> {
        if self.terminal.is_none() {
            let child = self.child.as_mut().expect("unreaped child retained");
            self.terminal = wait(child).map_err(CleanupError::Reap)?;
        }
        let Some(success) = self.terminal else {
            return Ok(CleanupState::Pending);
        };
        if self.resolved {
            // Cached receipt for the original resolution, never a new proof
            // about the supplied supervisor.
            return Ok(CleanupState::AlreadyResolved { success });
        }
        // Terminal observation is cached, but ownership/reservation are
        // held if the caller supplied the wrong supervisor or slot.
        self.reservation
            .resolve_reaped(supervisor, success)
            .map_err(CleanupError::Reservation)?;
        self.resolved = true;
        drop(self.child.take());
        Ok(CleanupState::Reaped { success })
    }
}

impl PendingUnattached<ChildAttachError> {
    /// Preserve the original attachment error for the owning caller's report.
    /// No access to the child handle is exposed by this accessor.
    pub(crate) fn attachment_error(&self) -> Option<&io::Error> {
        self.child.as_ref().map(|owned| &owned.error)
    }
}

/// Real nonblocking cleanup of the exact owned Child returned by attachment
/// failure. No pidfd/kill fallback, raw PID, process launch, or external
/// selection. Pending preserves the reservation and therefore core custody.
pub(crate) fn reconcile_unattached<C: StopClock>(
    supervisor: &mut WorkerSupervisor<OwnedChild, C>,
    pending: &mut PendingUnattached<ChildAttachError>,
) -> Result<CleanupState, CleanupError> {
    pending.reconcile_with(supervisor, |owned| {
        owned
            .child
            .try_wait()
            .map(|status| status.map(|value| value.success()))
    })
}

/// A failed spawn has no child; an attachment/adoption failure retains the
/// actual returned handle and pending reservation until confirmed terminal.
pub(crate) enum StartError<H, U> {
    Config(&'static str),
    Registration(RegistrationError),
    Spawn(io::Error),
    Resolution {
        cause: io::Error,
        reason: RegistrationError,
        reservation: StartReservation,
    },
    Unattached(PendingUnattached<U>),
    Rejected {
        worker: RejectedWorker<H>,
        reservation: StartReservation,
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
    // Legacy Supervisor.run never enters another worker poll after stop
    // and its finally block latches shutdown on any fatal poll/start error.
    // The existing supervisor, not this restart tick, owns shutdown/reaping.
    if supervisor.is_stopping() {
        return Ok(TickState::Stopping);
    }
    let result = (|| {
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
            Err(StartError::Registration(RegistrationError::Backoff { .. })) => {
                Ok(TickState::Backoff)
            }
            Err(StartError::Registration(RegistrationError::Stopping)) => Ok(TickState::Stopping),
            Err(error) => Err(TickError::Start(error)),
        }
    })();
    if result.is_err() {
        supervisor.request_shutdown();
    }
    result
}

/// Shared real effect path, with a private fake launcher for deterministic
/// fixtures. The existing supervisor reserves before calling the launcher.
fn start_with<H: OwnedWorkerHandle, C: StopClock, U>(
    supervisor: &mut WorkerSupervisor<H, C>,
    spec: &TelegramProcessSpec,
    generation: Option<&WorkerGeneration>,
    launch: impl FnOnce(&TelegramProcessSpec) -> Result<H, LaunchError<U>>,
) -> Result<(), StartError<H, U>> {
    let reservation = match generation {
        Some(generation) => StartReservation::Replacement(
            supervisor
                .reserve_replacement(ID, generation)
                .map_err(StartError::Registration)?,
        ),
        None => StartReservation::Initial(
            supervisor
                .reserve_initial(ID)
                .map_err(StartError::Registration)?,
        ),
    };
    match launch(spec) {
        Ok(handle) => {
            let registered = match &reservation {
                StartReservation::Replacement(ticket) => {
                    supervisor.register_replacement(ticket, handle)
                }
                StartReservation::Initial(ticket) => {
                    supervisor.register_reserved_initial(ticket, handle)
                }
            };
            registered.map_err(|worker| {
                supervisor.request_shutdown();
                StartError::Rejected {
                    worker,
                    reservation,
                }
            })
        }
        Err(LaunchError::Spawn(cause)) => {
            let resolved = reservation.resolve(supervisor);
            // Legacy initial/restart start error raises and enters shutdown.
            supervisor.request_shutdown();
            match resolved {
                Ok(()) => Err(StartError::Spawn(cause)),
                Err(reason) => Err(StartError::Resolution {
                    cause,
                    reason,
                    reservation,
                }),
            }
        }
        Err(LaunchError::Unattached(child)) => {
            supervisor.request_shutdown();
            // The returned child is still owned by the caller; never mark
            // this startup resolved until actual reap.
            Err(StartError::Unattached(PendingUnattached {
                child: Some(child),
                reservation,
                terminal: None,
                resolved: false,
            }))
        }
    }
}

#[cfg(test)]
#[path = "startup_effects_tests.rs"]
mod tests;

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
#[path = "startup_effects_tests.rs"]
mod tests;

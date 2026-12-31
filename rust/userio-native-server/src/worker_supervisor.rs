use super::{
    io, Arc, Duration, MonotonicClock, OwnedWorkerHandle, StopClock, StopOutcome, VecDeque,
    WorkerLifecycle, FORCE_GRACE, GRACE, POLL, RESTART_DELAY, RESTART_WINDOW, START_CAP,
};

/// A configured slot may never have started; only an actually registered
/// owned handle may be signalled. Its identity is retained after completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerStatus {
    NotStarted,
    Owned(StopOutcome),
}

/// An exact registration identity, not merely a reused worker name or number.
/// Equality includes the private allocation identity, so a report from another
/// supervisor or another slot cannot authorize this generation's replacement.
#[derive(Clone, Debug)]
pub struct WorkerGeneration {
    number: u64,
    identity: Arc<()>,
}

impl WorkerGeneration {
    fn new(number: u64) -> Self {
        Self {
            number,
            identity: Arc::new(()),
        }
    }

    pub fn number(&self) -> u64 {
        self.number
    }
}

impl PartialEq for WorkerGeneration {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number && Arc::ptr_eq(&self.identity, &other.identity)
    }
}
impl Eq for WorkerGeneration {}

/// Terminal observation of a child that was launched but could not attach.
/// The installed generation remains a separate observation; a failed
/// replacement never acquires the prior generation's identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UnattachedExit {
    pub(crate) success: bool,
    pub(crate) prior_generation: Option<WorkerGeneration>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerReport {
    pub id: String,
    pub generation: Option<WorkerGeneration>,
    pub replacement_pending: bool,
    pub initial_start_pending: bool,
    pub(crate) unattached_exit: Option<UnattachedExit>,
    pub status: WorkerStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupervisorReport {
    pub workers: Vec<WorkerReport>,
}

impl SupervisorReport {
    pub fn complete(&self) -> bool {
        self.workers.iter().all(|row| {
            !row.replacement_pending
                && !row.initial_start_pending
                && matches!(
                    row.status,
                    WorkerStatus::NotStarted | WorkerStatus::Owned(StopOutcome::Exited { .. })
                )
        })
    }

    /// Clean shutdown only: every owned terminal child, including a launch
    /// that never attached, exited successfully without force. This does
    /// not clear the original startup error or imply runtime readiness.
    pub fn clean(&self) -> bool {
        self.workers.iter().all(|row| {
            !row.replacement_pending
                && !row.initial_start_pending
                && row
                    .unattached_exit
                    .as_ref()
                    .map_or(true, |exit| exit.success)
                && match row.status {
                    WorkerStatus::NotStarted => true,
                    WorkerStatus::Owned(outcome) => outcome.clean(),
                }
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationError {
    UnknownWorker,
    AlreadyRegistered,
    Stopping,
    MissingGeneration,
    StaleGeneration,
    NotReaped,
    Backoff { remaining: Duration },
    RestartLimit,
    PendingReplacement,
    PendingInitial,
    InvalidTicket,
    GenerationExhausted,
}

/// Return a refused handle to its existing owner, rather than silently
/// discarding it or taking responsibility for an unknown worker.
pub struct RejectedWorker<H> {
    pub reason: RegistrationError,
    pub handle: H,
}

/// One restart reservation for a trusted caller's already-authorized startup.
/// It does not launch a worker and cannot be minted outside the supervisor.
#[must_use]
pub struct ReplacementTicket {
    id: String,
    prior: WorkerGeneration,
    attempt: u64,
    next_generation: u64,
}

/// Exact one-shot reservation for the initial launch. The private allocation
/// identity prevents another supervisor's same-named slot from resolving it.
#[must_use]
pub(crate) struct InitialTicket {
    id: String,
    identity: Arc<()>,
}

struct WorkerSlot<H> {
    id: String,
    lifecycle: Option<WorkerLifecycle<H, ()>>,
    generation: Option<WorkerGeneration>,
    observed_exit: Option<Duration>,
    starts: VecDeque<Duration>,
    pending_attempt: Option<u64>,
    initial_pending: Option<Arc<()>>,
    unattached_exit: Option<UnattachedExit>,
}

impl<H: OwnedWorkerHandle> WorkerSlot<H> {
    fn validate_generation(&self, expected: &WorkerGeneration) -> Result<(), RegistrationError> {
        match self.generation.as_ref() {
            None => Err(RegistrationError::MissingGeneration),
            Some(current) if current != expected => Err(RegistrationError::StaleGeneration),
            Some(_) => Ok(()),
        }
    }

    fn validate_ticket(&self, ticket: &ReplacementTicket) -> Result<(), RegistrationError> {
        self.validate_generation(&ticket.prior)?;
        if self.pending_attempt != Some(ticket.attempt) {
            return Err(RegistrationError::InvalidTicket);
        }
        Ok(())
    }

    fn install(&mut self, handle: H, number: u64) {
        self.lifecycle = Some(WorkerLifecycle::from_handle(handle, ()));
        self.generation = Some(WorkerGeneration::new(number));
        self.observed_exit = None;
        self.pending_attempt = None;
        self.initial_pending = None;
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Group {
    Secondary,
    Primary,
    Done,
}

#[derive(Clone, Copy)]
enum Window {
    New,
    Grace(Duration),
    Forced(Duration),
}

/// Ordered shutdown of already-owned workers. The primary writer is stopped
/// only after all started secondary workers are confirmed reaped. Each group
/// has one monotonic 5s + 3s budget, not a fresh window per worker.
/// Registration is a trusted supervisor composition step, not a request API.
pub struct WorkerSupervisor<H, C = MonotonicClock> {
    slots: Vec<WorkerSlot<H>>,
    primary: usize,
    clock: C,
    stopping: bool,
    group: Group,
    window: Window,
    next_attempt: u64,
}

impl<H: OwnedWorkerHandle> WorkerSupervisor<H> {
    pub fn new(ids: Vec<String>, primary: &str) -> Result<Self, &'static str> {
        Self::with_clock(ids, primary, MonotonicClock::default())
    }
}

impl<H: OwnedWorkerHandle, C: StopClock> WorkerSupervisor<H, C> {
    pub fn with_clock(ids: Vec<String>, primary: &str, clock: C) -> Result<Self, &'static str> {
        let mut unique = std::collections::HashSet::new();
        if ids.iter().any(|id| id.is_empty() || !unique.insert(id)) {
            return Err("empty or duplicate worker identity");
        }
        let primary = ids
            .iter()
            .position(|id| id == primary)
            .ok_or("unknown primary worker")?;
        Ok(Self {
            slots: ids
                .into_iter()
                .map(|id| WorkerSlot {
                    id,
                    lifecycle: None,
                    generation: None,
                    observed_exit: None,
                    starts: VecDeque::new(),
                    pending_attempt: None,
                    initial_pending: None,
                    unattached_exit: None,
                })
                .collect(),
            primary,
            clock,
            stopping: false,
            group: Group::Secondary,
            window: Window::New,
            next_attempt: 0,
        })
    }

    pub fn register(&mut self, id: &str, handle: H) -> Result<(), RejectedWorker<H>> {
        let reason = if self.stopping {
            RegistrationError::Stopping
        } else if let Some(slot) = self.slots.iter_mut().find(|slot| slot.id == id) {
            if slot.initial_pending.is_some() {
                return Err(RejectedWorker {
                    reason: RegistrationError::PendingInitial,
                    handle,
                });
            }
            if slot.lifecycle.is_none() {
                // The caller already owns this first successfully started
                // worker. All subsequent startup attempts are reserved first.
                slot.starts.push_back(self.clock.now());
                slot.install(handle, 1);
                return Ok(());
            }
            RegistrationError::AlreadyRegistered
        } else {
            RegistrationError::UnknownWorker
        };
        Err(RejectedWorker { reason, handle })
    }

    /// Reserve an initial start before the fixed private launch effect.
    /// No arbitrary command or process is accepted here.
    pub(crate) fn reserve_initial(&mut self, id: &str) -> Result<InitialTicket, RegistrationError> {
        if self.stopping {
            return Err(RegistrationError::Stopping);
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == id)
            .ok_or(RegistrationError::UnknownWorker)?;
        if slot.lifecycle.is_some() {
            return Err(RegistrationError::AlreadyRegistered);
        }
        if slot.initial_pending.is_some() {
            return Err(RegistrationError::PendingInitial);
        }
        let identity = Arc::new(());
        slot.initial_pending = Some(identity.clone());
        slot.starts.push_back(self.clock.now());
        Ok(InitialTicket {
            id: id.into(),
            identity,
        })
    }

    pub(crate) fn register_reserved_initial(
        &mut self,
        ticket: &InitialTicket,
        handle: H,
    ) -> Result<(), RejectedWorker<H>> {
        let reason = if self.stopping {
            RegistrationError::Stopping
        } else if let Some(slot) = self.slots.iter_mut().find(|slot| slot.id == ticket.id) {
            if slot
                .initial_pending
                .as_ref()
                .is_some_and(|identity| Arc::ptr_eq(identity, &ticket.identity))
                && slot.lifecycle.is_none()
            {
                slot.install(handle, 1);
                return Ok(());
            }
            RegistrationError::InvalidTicket
        } else {
            RegistrationError::UnknownWorker
        };
        Err(RejectedWorker { reason, handle })
    }

    /// The caller resolves only a failed launch with no child, or an already
    /// reaped child returned by attachment/adoption failure.
    pub(crate) fn resolve_initial_failure(
        &mut self,
        ticket: &InitialTicket,
    ) -> Result<(), RegistrationError> {
        self.resolve_initial(ticket, None)
    }

    /// The caller's exact owned wait has confirmed terminal, not merely
    /// failed attachment or an unavailable status.
    pub(crate) fn resolve_initial_reaped(
        &mut self,
        ticket: &InitialTicket,
        success: bool,
    ) -> Result<(), RegistrationError> {
        self.resolve_initial(
            ticket,
            Some(UnattachedExit {
                success,
                prior_generation: None,
            }),
        )
    }

    fn resolve_initial(
        &mut self,
        ticket: &InitialTicket,
        exit: Option<UnattachedExit>,
    ) -> Result<(), RegistrationError> {
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == ticket.id)
            .ok_or(RegistrationError::UnknownWorker)?;
        if !slot
            .initial_pending
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(identity, &ticket.identity))
        {
            return Err(RegistrationError::InvalidTicket);
        }
        slot.initial_pending = None;
        if let Some(exit) = exit {
            slot.unattached_exit = Some(exit);
        }
        Ok(())
    }

    pub(crate) fn request_shutdown(&mut self) {
        self.stopping = true;
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping
    }

    /// Reconcile the current handle first, then reserve once per observed
    /// generation. The trusted runtime run loop calls this only after startup
    /// succeeds, never for a failed initial primary readiness check. The
    /// three-second delay starts at the first successful terminal observation.
    /// A failed external launch still consumes one attempt when cancelled.
    pub fn reserve_replacement(
        &mut self,
        id: &str,
        expected: &WorkerGeneration,
    ) -> Result<ReplacementTicket, RegistrationError> {
        if self.stopping {
            return Err(RegistrationError::Stopping);
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == id)
            .ok_or(RegistrationError::UnknownWorker)?;
        slot.validate_generation(expected)?;
        if slot.pending_attempt.is_some() {
            return Err(RegistrationError::PendingReplacement);
        }
        if !matches!(
            slot.lifecycle.as_ref().map(WorkerLifecycle::outcome),
            Some(StopOutcome::Exited { .. })
        ) {
            return Err(RegistrationError::NotReaped);
        }
        let observed = slot.observed_exit.ok_or(RegistrationError::NotReaped)?;
        let now = self.clock.now();
        let ready_at = observed.saturating_add(RESTART_DELAY);
        if now < ready_at {
            return Err(RegistrationError::Backoff {
                remaining: ready_at - now,
            });
        }
        // Python removes a start only when its age is strictly >300s.
        while slot
            .starts
            .front()
            .is_some_and(|at| now.saturating_sub(*at) > RESTART_WINDOW)
        {
            slot.starts.pop_front();
        }
        if slot.starts.len() >= START_CAP {
            // The legacy run loop raises and enters shutdown, not a delayed retry.
            self.stopping = true;
            return Err(RegistrationError::RestartLimit);
        }
        let next_generation = expected
            .number
            .checked_add(1)
            .ok_or(RegistrationError::GenerationExhausted)?;
        self.next_attempt = self
            .next_attempt
            .checked_add(1)
            .ok_or(RegistrationError::GenerationExhausted)?;
        slot.pending_attempt = Some(self.next_attempt);
        slot.starts.push_back(now);
        Ok(ReplacementTicket {
            id: id.to_owned(),
            prior: expected.clone(),
            attempt: self.next_attempt,
            next_generation,
        })
    }

    /// Adopt an already-owned replacement, not a process specification. A
    /// wrong, stale, reused or cancelled ticket returns the supplied handle to
    /// its caller. The caller must launch at most once per reservation.
    pub fn register_replacement(
        &mut self,
        ticket: &ReplacementTicket,
        handle: H,
    ) -> Result<(), RejectedWorker<H>> {
        let reason = if self.stopping {
            RegistrationError::Stopping
        } else if let Some(slot) = self.slots.iter_mut().find(|slot| slot.id == ticket.id) {
            match slot.validate_ticket(ticket) {
                Ok(()) => {
                    // The prior generation was confirmed reaped before this
                    // ticket was issued, and cannot change while it is pending.
                    slot.install(handle, ticket.next_generation);
                    return Ok(());
                }
                Err(reason) => reason,
            }
        } else {
            RegistrationError::UnknownWorker
        };
        Err(RejectedWorker { reason, handle })
    }

    /// Resolve a failed external start: release only the reservation, retaining
    /// the rolling attempt history. If stopping rejected an already-created
    /// replacement, the caller must first reconcile its returned handle.
    /// Pending reservations prevent a clean/complete report until resolved.
    pub fn cancel_replacement(
        &mut self,
        ticket: &ReplacementTicket,
    ) -> Result<(), RegistrationError> {
        self.resolve_replacement(ticket, None)
    }

    /// Retain the actual reaped-but-unattached replacement outcome without
    /// changing the prior installed generation or claiming a new one.
    pub(crate) fn resolve_replacement_reaped(
        &mut self,
        ticket: &ReplacementTicket,
        success: bool,
    ) -> Result<(), RegistrationError> {
        self.resolve_replacement(
            ticket,
            Some(UnattachedExit {
                success,
                prior_generation: Some(ticket.prior.clone()),
            }),
        )
    }

    fn resolve_replacement(
        &mut self,
        ticket: &ReplacementTicket,
        exit: Option<UnattachedExit>,
    ) -> Result<(), RegistrationError> {
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == ticket.id)
            .ok_or(RegistrationError::UnknownWorker)?;
        slot.validate_ticket(ticket)?;
        slot.pending_attempt = None;
        if let Some(exit) = exit {
            slot.unattached_exit = Some(exit);
        }
        Ok(())
    }

    pub fn report(&self) -> SupervisorReport {
        SupervisorReport {
            workers: self
                .slots
                .iter()
                .map(|slot| WorkerReport {
                    id: slot.id.clone(),
                    generation: slot.generation.clone(),
                    replacement_pending: slot.pending_attempt.is_some(),
                    initial_start_pending: slot.initial_pending.is_some(),
                    unattached_exit: slot.unattached_exit.clone(),
                    status: slot
                        .lifecycle
                        .as_ref()
                        .map(|worker| WorkerStatus::Owned(worker.outcome()))
                        .unwrap_or(WorkerStatus::NotStarted),
                })
                .collect(),
        }
    }

    /// Check existing handles without sending any stop effects. A failure from
    /// one worker does not discard its handle or prevent siblings being reaped.
    pub fn reconcile(&mut self) -> io::Result<SupervisorReport> {
        let mut error = None;
        for slot in &mut self.slots {
            let Some(worker) = slot.lifecycle.as_mut() else {
                continue;
            };
            match worker.reconcile() {
                Ok(Some(_)) => {
                    // Keep the first known terminal observation for this exact
                    // generation, never reset the delay on subsequent polls.
                    if slot.observed_exit.is_none() {
                        slot.observed_exit = Some(self.clock.now());
                    }
                }
                Ok(None) => (),
                Err(cause) => {
                    error.get_or_insert(cause);
                }
            }
        }
        match error {
            Some(cause) => Err(cause),
            None => Ok(self.report()),
        }
    }

    /// Advance each group in configured order. If a worker's stop/poll
    /// result is uncertain, preserve the attempt and surface the error; a
    /// later call may reconcile but cannot restart the shared window.
    pub fn stop(&mut self) -> io::Result<SupervisorReport> {
        self.stopping = true;
        loop {
            if self.group == Group::Done {
                return Ok(self.report());
            }
            let now = self.clock.now();
            self.window = match self.window {
                Window::New => Window::Grace(now.saturating_add(GRACE)),
                Window::Grace(deadline) if now >= deadline => {
                    Window::Forced(deadline.saturating_add(FORCE_GRACE))
                }
                window => window,
            };
            let mut error = None;
            let mut pending = false;
            let mut unresolved = false;
            for (index, slot) in self.slots.iter_mut().enumerate() {
                if (index == self.primary) != (self.group == Group::Primary) {
                    continue;
                }
                // A failed attachment or an unresolved launch reservation can
                // still own a child outside this supervisor. Keep the current
                // stop group until the caller has reconciled that ownership,
                // even if there is no tracked handle or the prior is reaped.
                unresolved |= slot.initial_pending.is_some() || slot.pending_attempt.is_some();
                let Some(worker) = slot.lifecycle.as_mut() else {
                    continue;
                };
                match worker.reconcile() {
                    Ok(Some(_)) => continue,
                    Ok(None) => pending = true,
                    Err(cause) => {
                        pending = true;
                        error.get_or_insert(cause);
                        continue; // unknown state is not permission to signal
                    }
                }
                let effect = match self.window {
                    Window::Grace(deadline) if self.clock.now() < deadline => {
                        worker.begin_graceful(deadline)
                    }
                    Window::Forced(deadline) if self.clock.now() < deadline => {
                        worker.begin_force(deadline)
                    }
                    // A worker never gracefully signalled because its status
                    // was unavailable must not skip straight to forced stop.
                    // Expired windows never create fresh effects.
                    _ => Ok(()),
                };
                if let Err(cause) = effect {
                    error.get_or_insert(cause);
                }
            }
            if let Some(cause) = error {
                return Err(cause);
            }
            if !pending {
                if unresolved {
                    // There is nothing more this call can signal or reap.
                    // Return the incomplete receipt so the caller can
                    // resolve its external ownership before advancing.
                    // Do not wait merely on a reservation, reset the shared
                    // stop window, or start the primary's own window.
                    return Ok(self.report());
                }
                self.group = if self.group == Group::Secondary {
                    Group::Primary
                } else {
                    Group::Done
                };
                self.window = Window::New;
                continue;
            }
            let deadline = match self.window {
                Window::Grace(deadline) => deadline,
                Window::Forced(deadline) if now >= deadline => return Ok(self.report()),
                Window::Forced(deadline) => deadline,
                Window::New => unreachable!("window initialized above"),
            };
            // Recompute remaining time after effects, so no extra sleep is
            // granted if the shared deadline expired while reconciling.
            self.clock
                .sleep(POLL.min(deadline.saturating_sub(self.clock.now())));
        }
    }
}

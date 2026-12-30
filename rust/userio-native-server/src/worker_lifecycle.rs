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
                    // never force-stopped.
                    self.begin_force(now.saturating_add(FORCE_GRACE))?;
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerReport {
    pub id: String,
    pub generation: Option<WorkerGeneration>,
    pub replacement_pending: bool,
    pub initial_start_pending: bool,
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

    pub fn clean(&self) -> bool {
        self.workers.iter().all(|row| {
            !row.replacement_pending
                && !row.initial_start_pending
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

struct WorkerSlot<H> {
    id: String,
    lifecycle: Option<WorkerLifecycle<H, ()>>,
    generation: Option<WorkerGeneration>,
    observed_exit: Option<Duration>,
    starts: VecDeque<Duration>,
    pending_attempt: Option<u64>,
    initial_pending: bool,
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
        self.initial_pending = false;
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
                    initial_pending: false,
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
            if slot.initial_pending {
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
    pub(crate) fn reserve_initial(&mut self, id: &str) -> Result<(), RegistrationError> {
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
        if slot.initial_pending {
            return Err(RegistrationError::PendingInitial);
        }
        slot.initial_pending = true;
        slot.starts.push_back(self.clock.now());
        Ok(())
    }

    pub(crate) fn register_reserved_initial(
        &mut self,
        id: &str,
        handle: H,
    ) -> Result<(), RejectedWorker<H>> {
        let reason = if self.stopping {
            RegistrationError::Stopping
        } else if let Some(slot) = self.slots.iter_mut().find(|slot| slot.id == id) {
            if slot.initial_pending && slot.lifecycle.is_none() {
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
    pub(crate) fn resolve_initial_failure(&mut self, id: &str) -> Result<(), RegistrationError> {
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == id)
            .ok_or(RegistrationError::UnknownWorker)?;
        if !slot.initial_pending {
            return Err(RegistrationError::InvalidTicket);
        }
        slot.initial_pending = false;
        Ok(())
    }

    pub(crate) fn request_shutdown(&mut self) {
        self.stopping = true;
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
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.id == ticket.id)
            .ok_or(RegistrationError::UnknownWorker)?;
        slot.validate_ticket(ticket)?;
        slot.pending_attempt = None;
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
                    initial_start_pending: slot.initial_pending,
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
                unresolved |= slot.initial_pending || slot.pending_attempt.is_some();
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

#[cfg(test)]
mod supervisor_tests {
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
}

use super::{
    io, Group, OwnedWorkerHandle, StopClock, SupervisorReport, Window, WorkerSupervisor,
    FORCE_GRACE, GRACE, POLL,
};

impl<H: OwnedWorkerHandle, C: StopClock> WorkerSupervisor<H, C> {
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

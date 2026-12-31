//! Connected polling on the actual activated retained stage. The stage
//! publisher never starts a provider worker while legacy roles are active.
//! This worker is an internal owned iteration, not deployment activation.
use super::{
    configured_connected_poll_source::{ConnectedPollCursor, SelectedEmailSlot, SelectedMaxSlot},
    VerifiedConfiguredOwner,
};
use crate::{read_process_startup::trusted_composition::ActivatedPrimaryStage, ReadStore};
use rusqlite::Connection;
use std::time::Duration;

#[path = "../../userio-core/src/connected_poll_retry.rs"]
mod retry;
use retry::{ConnectedPollRetry, DueObservation, PollObservation, PollSnapshotKey};

pub(crate) enum SelectedSlot<'a, 'owner, 'store> {
    Max(SelectedMaxSlot<'a, 'owner, 'store>),
    Gmail(SelectedEmailSlot<'a, 'owner, 'store>),
}
impl SelectedSlot<'_, '_, '_> {
    pub(crate) fn account_id(&self) -> &str {
        match self {
            Self::Max(slot) => slot.account_id(),
            Self::Gmail(slot) => slot.account_id(),
        }
    }
    fn provider(&self) -> &'static str {
        match self {
            Self::Max(_) => "max",
            Self::Gmail(_) => "email",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SlotOutcome {
    Completed,
    Failed,
    // Any indeterminate actual commit or postcommit readback is terminal
    // for this worker. Do not select another slot or replay this one.
    Fatal,
}

pub(crate) struct ConnectedIteration {
    pub(crate) selected: usize,
    pub(crate) completed: usize,
    pub(crate) failed: usize,
    pub(crate) skipped: usize,
    pub(crate) deferred: usize,
    pub(crate) wait: Duration,
}

#[derive(Default)]
pub(crate) struct ConnectedPollWorker {
    cursor: ConnectedPollCursor,
    retry: ConnectedPollRetry,
    poisoned: bool,
}
impl ConnectedPollWorker {
    // At most the existing 16 positions per iteration. The actual held
    // writer is serialized; never issue parallel SQLite writer operations.
    pub(crate) fn iteration_with(
        &mut self,
        primary: &mut ActivatedPrimaryStage,
        mut clock: impl FnMut() -> f64,
        mut run: impl for<'a, 'owner, 'store> FnMut(
            &'store ReadStore,
            &'owner VerifiedConfiguredOwner<'store>,
            SelectedSlot<'a, 'owner, 'store>,
            &mut Connection,
        ) -> SlotOutcome,
    ) -> Result<ConnectedIteration, &'static str> {
        if self.poisoned {
            return Err("connected worker requires recovery");
        }
        let result = primary.with_connected_owner(|store, owner, writer| {
            let identity = owner
                .current_identity(store)
                .map_err(|_| "connected owner changed")?;
            let source = owner
                .observe_configured_connected_poll_source(store)
                .map_err(|_| "connected selection unavailable")?;
            let batch = source
                .next_batch(&mut self.cursor)
                .map_err(|_| "connected selection changed")?;
            let mut receipt = ConnectedIteration {
                selected: batch.selected_count(),
                completed: 0,
                failed: 0,
                skipped: 0,
                deferred: 0,
                wait: batch.wait_after_iteration(),
            };
            for index in 0..receipt.selected {
                let max = batch
                    .max_slot(index)
                    .map_err(|_| "connected selection changed")?;
                let email = batch
                    .email_slot(index)
                    .map_err(|_| "connected selection changed")?;
                let slot = match (max, email) {
                    (Some(slot), None) => SelectedSlot::Max(slot),
                    (None, Some(slot)) => SelectedSlot::Gmail(slot),
                    (None, None) => {
                        receipt.skipped += 1;
                        continue;
                    }
                    _ => return Err("connected category ambiguous"),
                };
                let account = slot.account_id().to_owned();
                let key = PollSnapshotKey {
                    owner: identity.user_id(),
                    account: &account,
                    provider: slot.provider(),
                };
                if self
                    .retry
                    .due(&key, clock())
                    .map_err(|_| "connected clock unavailable")?
                    == DueObservation::Deferred
                {
                    receipt.deferred += 1;
                    continue;
                }
                let observation = match run(store, owner, slot, writer) {
                    SlotOutcome::Completed => {
                        receipt.completed += 1;
                        PollObservation::Completed
                    }
                    SlotOutcome::Failed => {
                        receipt.failed += 1;
                        PollObservation::FailedAt(clock())
                    }
                    SlotOutcome::Fatal => return Err("connected commit or readback indeterminate"),
                };
                self.retry
                    .observe(&key, observation)
                    .map_err(|_| "connected clock unavailable")?;
                source
                    .recheck()
                    .map_err(|_| "connected selection changed")?;
            }
            Ok(receipt)
        });
        match result {
            Ok(Ok(receipt)) => Ok(receipt),
            Ok(Err(reason)) => {
                self.poisoned = true;
                Err(reason)
            }
            Err(_) => {
                self.poisoned = true;
                Err("connected writer custody changed")
            }
        }
    }
}

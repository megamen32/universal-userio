//! Connected polling on the actual activated retained stage. The stage
//! publisher never starts a provider worker while legacy roles are active.
//! This worker is an internal owned iteration, not deployment activation.
#[cfg(feature = "matrix-native-provider-config")]
use super::{
    configured_connected_poll_source::SelectedMatrixSlot,
    configured_matrix_poll_source::run_selected_matrix_slot,
};
#[cfg(feature="vk-native-provider-config")]
use super::{configured_connected_poll_source::SelectedVkSlot,configured_vk_personal_source::run_selected_vk_slot};
use super::{
    configured_connected_poll_source::{
        ConnectedOwnerPollError, ConnectedPollCursor, ConnectedSlotRunReceipt, SelectedEmailSlot,
        SelectedMaxSlot,
    },
    configured_global_connected_poll_source::GlobalConnectedPollSource,
    configured_gmail_connected_source::run_selected_gmail_slot,
    configured_max_poll_source::run_selected_max_slot,
    configured_post_ingress_consumer::consume_selected_listener_queue,
    ConfiguredOwnerError, VerifiedConfiguredOwner,
};
use crate::{read_process_startup::trusted_composition::ActivatedPrimaryStage, ReadStore};
use rusqlite::Connection;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "../../userio-core/src/connected_poll_retry.rs"]
mod retry;
use retry::{ConnectedPollRetry, DueObservation, PollObservation, PollSnapshotKey};

pub(crate) enum SelectedSlot<'a, 'owner, 'store> {
    Max(SelectedMaxSlot<'a, 'owner, 'store>),
    Gmail(SelectedEmailSlot<'a, 'owner, 'store>),
    #[cfg(feature="vk-native-provider-config")]
    Vk(SelectedVkSlot<'a,'owner,'store>),
    #[cfg(feature = "matrix-native-provider-config")]
    Matrix(SelectedMatrixSlot<'a, 'owner, 'store>),
}
impl SelectedSlot<'_, '_, '_> {
    pub(crate) fn account_id(&self) -> &str {
        match self {
            Self::Max(slot) => slot.account_id(),
            Self::Gmail(slot) => slot.account_id(),
            #[cfg(feature="vk-native-provider-config")]
            Self::Vk(slot)=>slot.account_id(),
            #[cfg(feature = "matrix-native-provider-config")]
            Self::Matrix(slot) => slot.account_id(),
        }
    }
    fn provider(&self) -> &'static str {
        match self {
            Self::Max(_) => "max",
            Self::Gmail(_) => "email",
            #[cfg(feature="vk-native-provider-config")]
            Self::Vk(_)=>"vk",
            #[cfg(feature = "matrix-native-provider-config")]
            Self::Matrix(_) => "matrix",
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
    pub(crate) listener_retired: usize,
    pub(crate) listener_pending: usize,
}

#[derive(Debug)]
pub(crate) struct ConnectedIterationFailure {
    pub(crate) reason: &'static str,
    pub(crate) verified: ConnectedSlotRunReceipt,
}

fn combine_verified(total: &mut ConnectedSlotRunReceipt, partial: ConnectedSlotRunReceipt) {
    // All values originate in bounded selected provider pages. No pending
    // transactions or inferred provider successes enter this receipt.
    total.durable_pages += partial.durable_pages;
    total.inserted += partial.inserted;
    total.existing += partial.existing;
    total.metadata_changed += partial.metadata_changed;
    total.cursor_changes += partial.cursor_changes;
    total.empty_pages += partial.empty_pages;
}

#[derive(Default)]
pub(crate) struct ConnectedPollWorker {
    cursor: ConnectedPollCursor,
    retry: ConnectedPollRetry,
    poisoned: bool,
}
impl ConnectedPollWorker {
    /// Actual selected provider effects. The operator's future exclusive-role
    /// runner supplies the activated owner/store and monotonic clock. The
    /// ordinary stage-only listener intentionally never invokes this method.
    pub(crate) fn iteration(
        &mut self,
        primary: &mut ActivatedPrimaryStage,
        clock: impl FnMut() -> f64,
    ) -> Result<(ConnectedIteration, ConnectedSlotRunReceipt), ConnectedIterationFailure> {
        let mut verified = ConnectedSlotRunReceipt::default();
        let (mut listener_retired, mut listener_pending) = (0, 0);
        let result = self.iteration_with(primary, clock, |store, owner, slot, writer| {
            let effect = match slot {
                SelectedSlot::Max(slot) => run_selected_max_slot(store, owner, slot, writer),
                SelectedSlot::Gmail(slot) => run_selected_gmail_slot(store, owner, slot, writer),
                #[cfg(feature="vk-native-provider-config")]
                SelectedSlot::Vk(slot)=>run_selected_vk_slot(store,owner,slot,writer),
                #[cfg(feature = "matrix-native-provider-config")]
                SelectedSlot::Matrix(slot) => run_selected_matrix_slot(store, owner, slot, writer),
            };
            let (outcome, verified_pages) = match effect {
                Ok(receipt) => {
                    let pages = receipt.durable_pages;
                    combine_verified(&mut verified, receipt);
                    (SlotOutcome::Completed, pages)
                }
                Err(failure) => {
                    let pages = failure.verified.durable_pages;
                    combine_verified(&mut verified, failure.verified);
                    (
                        if failure.reason.fatal() {
                            SlotOutcome::Fatal
                        } else {
                            SlotOutcome::Failed
                        },
                        pages,
                    )
                }
            };
            // Only after the real selected provider has returned its verified
            // durable page(s), or an authoritative empty observation, retire
            // exact existing terminal no-send listener events. No reply is
            // sent and no delivery claim is created by this reader worker.
            if matches!(outcome, SlotOutcome::Completed)
                || (matches!(outcome, SlotOutcome::Failed) && verified_pages > 0)
            {
                let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                    return SlotOutcome::Fatal;
                };
                match consume_selected_listener_queue(store, owner, writer, now.as_secs_f64()) {
                    Ok(receipt) => {
                        listener_retired += receipt.retired;
                        listener_pending += receipt.pending;
                    }
                    Err(_) => return SlotOutcome::Fatal,
                }
            }
            outcome
        });
        result
            .map(|mut summary| {
                summary.listener_retired = listener_retired;
                summary.listener_pending = listener_pending;
                (summary, verified)
            })
            .map_err(|reason| ConnectedIterationFailure { reason, verified })
    }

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
        let result = primary.with_connected_owner(|store, anchor, writer| {
            let global = GlobalConnectedPollSource::observe(store, anchor)?;
            let batch = global.next_batch(&mut self.cursor)?;
            let mut receipt = ConnectedIteration {
                selected: batch.len(),
                completed: 0,
                failed: 0,
                skipped: 0,
                deferred: 0,
                wait: batch.wait(),
                listener_retired: 0,
                listener_pending: 0,
            };
            for index in 0..receipt.selected {
                let selected = batch.slot(index)?;
                if !selected.can_read()
                    || !(matches!(selected.provider(), "max" | "email")
                        || (cfg!(feature = "matrix-native-provider-config")
                            && selected.provider() == "matrix")
                        || (cfg!(feature="vk-native-provider-config")&&selected.provider()=="vk"))
                {
                    receipt.skipped += 1;
                    continue;
                }
                let owner = match anchor.observe_selected_connected_owner(store, &selected, writer)
                {
                    Ok(owner) => owner,
                    Err(
                        ConfiguredOwnerError::MissingConfiguredOwner
                        | ConfiguredOwnerError::InvalidOwnerIdentity,
                    ) => {
                        receipt.skipped += 1;
                        continue;
                    }
                    Err(_) => return Err("global selected owner custody changed"),
                };
                let identity = owner
                    .current_identity(store)
                    .map_err(|_| "global connected owner changed")?;
                let local = match owner.observe_configured_connected_poll_source(store) {
                    Ok(local) => local,
                    Err(ConnectedOwnerPollError::ReadUnavailable) => {
                        receipt.skipped += 1;
                        continue;
                    }
                    Err(_) => return Err("global selected account changed"),
                };
                let one = local
                    .next_batch(&mut ConnectedPollCursor::default())
                    .map_err(|_| "global selected account changed")?;
                if one.selected_count() != 1 {
                    return Err("global selection did not bind one account");
                }
                let slot = match selected.provider() {
                    "max" => SelectedSlot::Max(
                        one.max_slot(0)
                            .map_err(|_| "global selected account changed")?
                            .ok_or("global MAX slot unavailable")?,
                    ),
                    "email" => SelectedSlot::Gmail(
                        one.email_slot(0)
                            .map_err(|_| "global selected account changed")?
                            .ok_or("global Gmail slot unavailable")?,
                    ),
                    #[cfg(feature="vk-native-provider-config")]
                    "vk"=>SelectedSlot::Vk(one.vk_slot(0).map_err(|_|"global selected account changed")?.ok_or("global VK slot unavailable")?),
                    #[cfg(feature = "matrix-native-provider-config")]
                    "matrix" => SelectedSlot::Matrix(
                        one.matrix_slot(0)
                            .map_err(|_| "global selected account changed")?
                            .ok_or("global Matrix slot unavailable")?,
                    ),
                    _ => return Err("global category ambiguous"),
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
                let observation = match run(store, &owner, slot, writer) {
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
                global.recheck()?;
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

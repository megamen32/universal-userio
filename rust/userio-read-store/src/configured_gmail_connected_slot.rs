use super::super::super::configured_connected_poll_source::{
    ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
};
use super::super::super::configured_inbound_write::InboundWriteError;
use super::super::{retain_selected_gmail, ReadStore, SelectedEmailSlot, VerifiedConfiguredOwner};
use super::{Error, PreparedGmailImap};
use rusqlite::{Connection, TransactionBehavior};

/// Selected actual modern Gmail read, ordinary complete ingress and
/// commit/readback on the retained activated writer. No provider mark-read.
pub(crate) fn run_selected_gmail_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedEmailSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let source = retain_selected_gmail(store, owner, slot).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let prepared = PreparedGmailImap::prepare(&source).map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::SourceUnavailable,
        })
    })?;
    let observation = prepared.observe().map_err(|e| {
        verified.failure(match e {
            Error::Changed => Failure::CustodyChanged,
            _ => Failure::ObservationFailed,
        })
    })?;
    if observation.parsed.messages.is_empty()
        && !observation.parsed.initial
        && observation.parsed.candidate_cursor.is_none()
    {
        verified.empty_pages += 1;
        return Ok(verified);
    }
    // A sealed initial empty UIDVALIDITY:0 is a real preference effect,
    // not a no-op; it follows the exact same writer commit/readback path.
    let mut tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let staged = match observation.stage_complete_text(&mut tx) {
        Ok(staged) => staged,
        Err(error) => {
            tx.rollback()
                .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
            return Err(verified.failure(match error {
                InboundWriteError::Scope => Failure::CustodyChanged,
                InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                _ => Failure::IngressUnavailable,
            }));
        }
    };
    tx.commit()
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    let receipt = staged
        .verify_committed(writer)
        .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
    verified.record_durable(receipt);
    Ok(verified)
}

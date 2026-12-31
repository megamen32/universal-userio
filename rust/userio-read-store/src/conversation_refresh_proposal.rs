//! Exact legacy post-ingest presentation/time refresh source proposal.
//! No sender/body values, SQL execution, writer, message ACK or routing.
use crate::AdmittedOwner;

const OBSERVE_SENDER: &str = "SELECT sender FROM conversations WHERE user_id=? AND id=?";
const REFRESH_SENDER: &str = "UPDATE conversations SET sender=? WHERE user_id=? AND id=?";
const REFRESH_TIME: &str = "UPDATE conversations SET updated_at=? WHERE user_id=? AND id=?";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConversationRefreshScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedBodyRefresh {
    Unchanged,
    ChangeVerified,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedMessageOutcome {
    Inserted,
    Replay(ObservedBodyRefresh),
    ConflictingKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageRefreshObservation<'a> {
    pub(crate) scope: ConversationRefreshScope<'a>,
    pub(crate) outcome: ObservedMessageOutcome,
    // Observed completion of applicable prior attachment stages, not inferred
    // from a submitted descriptor or an acknowledged message.
    pub(crate) attachment_stages_observed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SenderComparison {
    Equal,
    Different,
    MissingRow,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConversationSenderObservation<'a> {
    pub(crate) scope: ConversationRefreshScope<'a>,
    // Exact equality already compared by the retained producer; no label.
    pub(crate) comparison: SenderComparison,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ConversationRefreshProposal {
    pub(crate) replace_sender_label: bool,
    // Legacy sets the captured ingest now, never max(old,now).
    pub(crate) updated_at_candidate: Option<f64>,
    // Diagnostic only. Summary invalidation itself belongs to the confirmed
    // replay body stage before its updated_at refresh.
    pub(crate) replay_body_summary_change: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RefreshFactsError {
    MissingObservation,
    IncoherentObservation,
    MissingConversation,
    UnavailableBodyComparison,
}

/// A candidate only after exact retained scoped outcome and sender comparison.
/// A duplicate key collision, missing parent or unconfirmed prior effects
/// cannot imply a successful message or a conversation refresh.
pub(crate) fn propose_conversation_refresh(
    owner: &AdmittedOwner<'_>,
    scope: ConversationRefreshScope<'_>,
    outcome: Option<MessageRefreshObservation<'_>>,
    sender: Option<ConversationSenderObservation<'_>>,
    ingest_now: f64,
) -> Result<ConversationRefreshProposal, RefreshFactsError> {
    use RefreshFactsError::*;
    let outcome = outcome.ok_or(MissingObservation)?;
    let sender = sender.ok_or(MissingObservation)?;
    if scope.owner != owner.user_id()
        || scope.source.is_empty()
        || scope.conversation_id.is_empty()
        || scope.message_id.is_empty()
        || outcome.scope != scope
        || sender.scope != scope
        || !outcome.attachment_stages_observed
        || !ingest_now.is_finite()
    {
        return Err(IncoherentObservation);
    }
    let replace_sender_label = match sender.comparison {
        SenderComparison::Equal => false,
        SenderComparison::Different => true,
        SenderComparison::MissingRow => return Err(MissingConversation),
    };
    let (refresh, body_change) = match outcome.outcome {
        ObservedMessageOutcome::Inserted => (true, false),
        ObservedMessageOutcome::Replay(ObservedBodyRefresh::Unchanged) => (false, false),
        ObservedMessageOutcome::Replay(ObservedBodyRefresh::ChangeVerified) => (true, true),
        ObservedMessageOutcome::Replay(ObservedBodyRefresh::Unavailable) => {
            return Err(UnavailableBodyComparison)
        }
        ObservedMessageOutcome::ConflictingKey => return Err(IncoherentObservation),
    };
    Ok(ConversationRefreshProposal {
        replace_sender_label,
        updated_at_candidate: refresh.then_some(ingest_now),
        replay_body_summary_change: body_change,
    })
}

#[cfg(test)]
#[path = "conversation_refresh_proposal_tests.rs"]
mod tests;

//! Exact ordinary inbound metadata preservation after an observed prior row.
//! No record mutation, body access, ACK, routing, provider effects or grants.
use crate::AdmittedOwner;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageMergeScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
    // Retained caller account context, not a value inferred from messages.
    pub(crate) account_ref: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MessageMetadata<'a> {
    pub(crate) direction: &'a str,
    pub(crate) received_at: f64,
    pub(crate) provider_read: Option<bool>,
    pub(crate) sender_is_bot: bool,
    pub(crate) edited_at: Option<f64>,
    pub(crate) provider_reply_to: Option<&'a str>,
    pub(crate) provider_thread_id: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PriorMetadata<'a> {
    pub(crate) scope: MessageMergeScope<'a>,
    pub(crate) values: MessageMetadata<'a>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct IncomingMetadata<'a> {
    pub(crate) scope: MessageMergeScope<'a>,
    pub(crate) direction: &'a str,
    pub(crate) received_at: f64,
    pub(crate) provider_read: Option<bool>,
    pub(crate) sender_is_bot: bool,
    pub(crate) edited_at: Option<f64>,
    pub(crate) provider_reply_to: &'a str,
    pub(crate) provider_thread_id: &'a str,
    pub(crate) reconciliation: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum MetadataUpdateCandidate<'a> {
    Unchanged,
    Proposed(MessageMetadata<'a>),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SummaryComparison {
    MetadataChanged,
    NoMetadataChange,
    // Legacy summary invalidation also compares SMS reconciliation bodies;
    // no actual body comparison or summary mutation is performed here.
    RequiresSmsBodyComparison,
}

#[derive(Debug, PartialEq)]
pub(crate) struct OrdinaryMetadataProposal<'a> {
    pub(crate) update: MetadataUpdateCandidate<'a>,
    pub(crate) summary: SummaryComparison,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum MetadataMergeError {
    MissingPriorObservation,
    IncoherentObservation,
    RequiresTelegramEditClock,
}

fn valid_direction(direction: &str) -> bool {
    matches!(direction, "incoming" | "outgoing")
}

/// The trusted producer must supply exact same-owner/source/key/conversation
/// prior metadata and the retained account context. A Telegram reconciliation
/// needs its separate monotonic edit-clock path, not this ordinary merge.
/// No input permits an actual receipt, ACK or SQL execution.
pub(crate) fn propose_ordinary_metadata_merge<'a>(
    owner: &AdmittedOwner<'_>,
    incoming: IncomingMetadata<'a>,
    prior: Option<PriorMetadata<'a>>,
) -> Result<OrdinaryMetadataProposal<'a>, MetadataMergeError> {
    propose_ordinary_metadata_merge_for_owner(owner.user_id(), incoming, prior)
}

/// Shared pure calculation for the selected writer's transaction-owned
/// observation. This computes values only; no owner or operation grant.
pub(crate) fn propose_ordinary_metadata_merge_for_owner<'a>(
    expected_owner_id: &str,
    incoming: IncomingMetadata<'a>,
    prior: Option<PriorMetadata<'a>>,
) -> Result<OrdinaryMetadataProposal<'a>, MetadataMergeError> {
    use MetadataMergeError::*;
    let prior = prior.ok_or(MissingPriorObservation)?;
    let scope = incoming.scope;
    let old = prior.values;
    if scope.owner != expected_owner_id
        || scope != prior.scope
        || scope.source.is_empty()
        || scope.message_id.is_empty()
        || scope.conversation_id.is_empty()
        || !valid_direction(incoming.direction)
        || !valid_direction(old.direction)
        || !incoming.received_at.is_finite()
        || !old.received_at.is_finite()
        || incoming.edited_at.is_some_and(|v| !v.is_finite())
        || old.edited_at.is_some_and(|v| !v.is_finite())
    {
        return Err(IncoherentObservation);
    }
    if scope.source == "telegram" && incoming.reconciliation {
        return Err(RequiresTelegramEditClock);
    }

    // Python incoming edit timestamp uses `or None`. Existing edit survives
    // a missing incoming edit, but legacy timing invalidation compares before
    // that fallback. Keep those two decisions separate.
    let edited = incoming.edited_at.filter(|v| *v != 0.0);
    let summary = if old.direction != incoming.direction
        || old.received_at != incoming.received_at
        || old.edited_at != edited
    {
        SummaryComparison::MetadataChanged
    } else if scope.source == "sms" && incoming.reconciliation {
        SummaryComparison::RequiresSmsBodyComparison
    } else {
        SummaryComparison::NoMetadataChange
    };
    let provider_read = if old.provider_read == Some(true) {
        Some(true)
    } else {
        incoming.provider_read.or(old.provider_read)
    };
    let values = MessageMetadata {
        direction: incoming.direction,
        received_at: incoming.received_at,
        provider_read,
        sender_is_bot: incoming.sender_is_bot,
        edited_at: edited.or(old.edited_at),
        provider_reply_to: old
            .provider_reply_to
            .filter(|s| !s.is_empty())
            .or(Some(incoming.provider_reply_to)),
        provider_thread_id: old
            .provider_thread_id
            .filter(|s| !s.is_empty())
            .or(Some(incoming.provider_thread_id)),
    };
    Ok(OrdinaryMetadataProposal {
        update: if values == old {
            MetadataUpdateCandidate::Unchanged
        } else {
            MetadataUpdateCandidate::Proposed(values)
        },
        summary,
    })
}

#[cfg(test)]
#[path = "inbound_message_metadata_merge_tests.rs"]
mod tests;

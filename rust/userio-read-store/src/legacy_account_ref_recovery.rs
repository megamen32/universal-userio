//! Exact deterministic account_ref recovery rule from legacy _data_schema.
//! Pure projection of already observed, nonsecret facts. It is not a trusted
//! snapshot, principal, account selection permission, or a usable write token.
//! The existing bootstrap/owner-bound writer and revalidation remain absent.

pub(crate) struct LegacyConversationFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
}

pub(crate) struct LegacyAccountFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) id: &'a str,
    pub(crate) provider: &'a str,
    // Preserve the actual legacy SQL predicate enabled=1, not truthiness.
    pub(crate) enabled: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryBlocker {
    MissingVerifiedWriterOwner,
}

/// Descriptive proposal, never a migration receipt. No execution/connection
/// or authority can be obtained from it. Future effects must independently
/// prove the same owner, complete candidate snapshot and unchanged row.
#[derive(PartialEq, Eq)]
pub(crate) struct UncommittableRecoveryProposal<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) expected_account_ref: &'static str,
    pub(crate) proposed_account_ref: &'a str,
    pub(crate) blocked: RecoveryBlocker,
}

#[derive(PartialEq, Eq)]
pub(crate) enum RecoveryDecision<'a> {
    AlreadyBound,
    LeaveUnbound,
    InvalidIdentityFacts,
    Proposed(UncommittableRecoveryProposal<'a>),
}

fn unique_id<'a>(mut ids: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let candidate = ids.next()?;
    if ids.next().is_none() {
        Some(candidate)
    } else {
        None
    }
}

/// Preserve exact literal provider/source rules, SQL enabled=1 semantics,
/// and cardinality (do not deduplicate or guess an ambiguous account). Facts
/// are not authority: the result cannot be applied without an independent,
/// trusted writer proof even if the input claims a complete snapshot.
pub(crate) fn propose_legacy_account_ref<'a>(
    conversation: &LegacyConversationFacts<'a>,
    accounts: &[LegacyAccountFacts<'a>],
) -> RecoveryDecision<'a> {
    if !conversation.account_ref.is_empty() {
        return RecoveryDecision::AlreadyBound;
    }
    // A malformed identity is never eligible for an owner-bound proposal.
    if conversation.owner_id.is_empty() || conversation.conversation_id.is_empty() {
        return RecoveryDecision::InvalidIdentityFacts;
    }
    let same_owner = accounts
        .iter()
        .filter(|account| account.owner_id == conversation.owner_id);
    let candidate = if conversation.source.starts_with("chatgpt:") {
        // Namespaced legacy rows select exact account id irrespective of
        // enabled; this does not authorize use of disabled accounts.
        unique_id(
            same_owner
                .filter(|account| {
                    account.provider == "chatgpt" && account.id == conversation.source
                })
                .map(|account| account.id),
        )
    } else if conversation.source == "chatgpt" {
        unique_id(
            same_owner
                .filter(|account| account.provider == "chatgpt" && account.enabled == 1)
                .map(|account| account.id),
        )
    } else if conversation.source == "sms" {
        let sms = same_owner.filter(|account| account.provider == "sms" && account.enabled == 1);
        let mut exact = sms.clone().filter(|account| account.id == "sms");
        if let Some(first) = exact.next() {
            if exact.next().is_none() {
                Some(first.id)
            } else {
                None
            }
        } else {
            unique_id(sms.map(|account| account.id))
        }
    } else {
        None
    };
    match candidate {
        Some(proposed_account_ref) => RecoveryDecision::Proposed(UncommittableRecoveryProposal {
            owner_id: conversation.owner_id,
            conversation_id: conversation.conversation_id,
            expected_account_ref: "",
            proposed_account_ref,
            blocked: RecoveryBlocker::MissingVerifiedWriterOwner,
        }),
        None => RecoveryDecision::LeaveUnbound,
    }
}

#[cfg(test)]
#[path = "legacy_account_ref_recovery_tests.rs"]
mod tests;

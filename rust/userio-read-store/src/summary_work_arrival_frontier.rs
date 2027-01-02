//! Actual conversation_summary_work candidate selection over complete
//! retained metadata. No read, body, summary, model, maintenance or grant.
use super::{
    select_anchor, summary_anchor_ordering, validate_scope, AnchorMetadataError, AnchorRequest,
    MessageAnchorMetadata, SummaryAnchorOrdering,
};
use crate::{conversation_identity::ConversationIdentity, AdmittedOwner};

#[derive(Clone, Copy, Debug)]
pub(crate) enum ObservedCache<'a> {
    Absent,
    Present {
        through_rowid: i64,
        summarized_count: i64,
        // Existing cached-for-anchor path resolves canonical input once more.
        // Require an explicit matching observation for that nested lookup.
        nested_canonical_id: Option<&'a str>,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SummaryWorkObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) account_ai_disabled: Option<bool>,
    pub(crate) cache_enabled: Option<bool>,
    // Completed existing maintenance observed, not performed here.
    pub(crate) post_retention_cache: Option<ObservedCache<'a>>,
    pub(crate) token_budget: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SummaryWorkError {
    MissingObservation,
    IncoherentObservation,
    Anchor(AnchorMetadataError),
}
impl From<AnchorMetadataError> for SummaryWorkError {
    fn from(error: AnchorMetadataError) -> Self {
        Self::Anchor(error)
    }
}

#[derive(Debug)]
pub(crate) struct SummaryWorkMetadata<'a> {
    pub(crate) expected_through_rowid: i64,
    pub(crate) summarized_count: i64,
    pub(crate) history_highwater: i64,
    pub(crate) token_budget: i64,
    pub(crate) blocked_arrival_rowid: Option<i64>,
    pub(crate) selected: Vec<MessageAnchorMetadata<'a>>,
}

fn later(row: &MessageAnchorMetadata<'_>, anchor: &MessageAnchorMetadata<'_>) -> bool {
    row.received_at > anchor.received_at
        || (row.received_at == anchor.received_at && row.rowid > anchor.rowid)
}

/// Exact source order: first arrival frontier excluded by an old anchor
/// constrains the following page even if later-arriving history is older.
/// Take 100 by arrival, then output chronological order. Highwater covers
/// all rows, including deleted. None is observed unavailable, not readiness.
pub(crate) fn summary_work_metadata<'a>(
    owner: &AdmittedOwner<'_>,
    conversation: &ConversationIdentity,
    request: AnchorRequest<'_>,
    o: SummaryWorkObservation<'_>,
    complete_rows: Option<&[MessageAnchorMetadata<'a>]>,
) -> Result<Option<SummaryWorkMetadata<'a>>, SummaryWorkError> {
    use SummaryWorkError::*;
    if conversation.id.is_empty()
        || o.owner != owner.user_id()
        || o.conversation_id != conversation.id
        || o.source != conversation.source
        || o.account_ref != conversation.account_ref
    {
        return Err(IncoherentObservation);
    }
    // Existing legacy early policy vetoes are observations only.
    let disabled = o.account_ai_disabled.ok_or(MissingObservation)?;
    if disabled {
        return Ok(None);
    }
    if !o.cache_enabled.ok_or(MissingObservation)? {
        return Ok(None);
    }
    let cached = o.post_retention_cache.ok_or(MissingObservation)?;
    let tokens = o.token_budget.ok_or(MissingObservation)?;
    let rows = complete_rows.ok_or(MissingObservation)?;
    validate_scope(owner, conversation, rows)?;
    let (cursor, count) = match cached {
        ObservedCache::Absent => (0, 0),
        ObservedCache::Present {
            through_rowid,
            summarized_count,
            ..
        } => (through_rowid, summarized_count),
    };
    if count < 0 || tokens < 0 {
        return Err(IncoherentObservation);
    }
    let mut anchor = None;
    if !request.message_id.is_empty() || request.rowid.is_some() {
        let Some(resolved) = select_anchor(request, rows)? else {
            return Ok(None);
        };
        if let ObservedCache::Present {
            nested_canonical_id,
            ..
        } = cached
        {
            if nested_canonical_id.ok_or(MissingObservation)? != conversation.id {
                return Err(IncoherentObservation);
            }
            if !matches!(
                summary_anchor_ordering(
                    owner,
                    conversation,
                    AnchorRequest {
                        message_id: "",
                        source: "",
                        rowid: Some(resolved.rowid)
                    },
                    cursor,
                    rows
                )?,
                SummaryAnchorOrdering::NoOrderingConflict { .. }
            ) {
                return Ok(None);
            }
        }
        anchor = Some(resolved);
    }
    let blocked = anchor.and_then(|a| {
        rows.iter()
            .filter(|r| r.rowid > cursor && r.deleted_at.is_none() && later(r, a))
            .map(|r| r.rowid)
            .min()
    });
    let highwater = rows.iter().map(|r| r.rowid).max().unwrap_or(0);
    let mut selected: Vec<_> = rows
        .iter()
        .filter(|r| {
            r.deleted_at.is_none()
                && r.rowid > cursor
                && anchor.is_none_or(|a| !later(r, a))
                && blocked.is_none_or(|limit| r.rowid < limit)
        })
        .copied()
        .collect();
    selected.sort_by_key(|r| r.rowid);
    selected.truncate(100);
    // Finite times validated above; -0.0 and +0.0 are SQL equal.
    selected.sort_by(|l, r| {
        l.received_at
            .partial_cmp(&r.received_at)
            .unwrap()
            .then(l.rowid.cmp(&r.rowid))
    });
    Ok(Some(SummaryWorkMetadata {
        expected_through_rowid: cursor,
        summarized_count: count,
        history_highwater: highwater,
        token_budget: tokens,
        blocked_arrival_rowid: blocked,
        selected,
    }))
}
#[cfg(test)]
#[path = "summary_work_arrival_frontier_tests.rs"]
mod tests;

//! Pure legacy summary anchor selection and arrival/time-order conflict.
//! No DB query, body, summary, permission, or content-read receipt.
use crate::{conversation_identity::ConversationIdentity, read_contract::decimal, AdmittedOwner};
use std::collections::HashSet;

/// Exact fields needed by the two existing metadata predicates. The caller
/// must obtain a coherent same-owner snapshot containing every possible
/// anchor match (including deleted rows) and every row at or below the
/// retained arrival frontier. No summary or message body is needed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MessageAnchorMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) rowid: i64,
    pub(crate) received_at: f64,
    pub(crate) deleted_at: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AnchorRequest<'a> {
    pub(crate) message_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) rowid: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SummaryAnchorOrdering {
    Unrequested,
    Unresolved,
    ConflictingArrivalFrontier { anchor_rowid: i64 },
    NoOrderingConflict { anchor_rowid: i64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnchorMetadataError {
    IncoherentFacts,
    RowidOutOfRange,
}

pub(crate) fn parse_rowid(raw: &str) -> Result<Option<i64>, AnchorMetadataError> {
    // Reuse the existing Unicode decimal table. Preserve CPython int's
    // decimal sign, surrounding whitespace and single internal underscores.
    let raw = raw.trim();
    let (negative, digits) = if let Some(rest) = raw.strip_prefix('-') {
        (true, rest)
    } else {
        (false, raw.strip_prefix('+').unwrap_or(raw))
    };
    let mut value = Some(0_i64);
    let mut count = 0;
    let mut after_digit = false;
    for c in digits.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            if count > 4300 {
                return Ok(None);
            }
            value = value.and_then(|v| v.checked_mul(10)).and_then(|v| {
                if negative {
                    v.checked_sub(i64::from(digit))
                } else {
                    v.checked_add(i64::from(digit))
                }
            });
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return Ok(None);
        }
    }
    if count == 0 || !after_digit {
        return Ok(None);
    }
    // A syntactically valid integer outside SQLite's signed 64-bit binding
    // range is not a successful lookup; do not silently wrap or coerce it.
    value.map(Some).ok_or(AnchorMetadataError::RowidOutOfRange)
}

fn validate_scope(
    owner: &AdmittedOwner<'_>,
    conversation: &ConversationIdentity,
    rows: &[MessageAnchorMetadata<'_>],
) -> Result<(), AnchorMetadataError> {
    let mut rowids = HashSet::new();
    let mut message_keys = HashSet::new();
    if conversation.id.is_empty()
        || rows.iter().any(|row| {
            row.owner != owner.user_id()
                || row.conversation_id != conversation.id.as_str()
                || !row.received_at.is_finite()
                || row.deleted_at.is_some_and(|at| !at.is_finite())
                || !rowids.insert(row.rowid)
                || !message_keys.insert((row.source, row.message_id))
        })
    {
        return Err(AnchorMetadataError::IncoherentFacts);
    }
    Ok(())
}

fn select_anchor<'a, 'r>(
    request: AnchorRequest<'_>,
    rows: &'r [MessageAnchorMetadata<'a>],
) -> Result<Option<&'r MessageAnchorMetadata<'a>>, AnchorMetadataError> {
    // Explicit rowid wins even when message_id or source disagrees. A
    // rowid-prefixed string is interpreted only without an explicit rowid.
    let rowid = if let Some(rowid) = request.rowid {
        Some(rowid)
    } else if let Some(raw) = request.message_id.strip_prefix("rowid:") {
        let Some(rowid) = parse_rowid(raw)? else {
            return Ok(None);
        };
        Some(rowid)
    } else {
        None
    };
    let mut matches = rows.iter().filter(|row| match rowid {
        Some(rowid) => row.rowid == rowid,
        None => {
            row.message_id == request.message_id
                && (request.source.is_empty() || row.source == request.source)
        }
    });
    let selected = matches.next();
    // Legacy LIMIT 2 returns an anchor only for exactly one match. Deleted
    // anchor rows are still eligible; the later predicate excludes deleted
    // *conflicting* rows, not anchors.
    if matches.next().is_some() {
        Ok(None)
    } else {
        Ok(selected)
    }
}

/// Pure equivalent of _message_anchor over already selected same-owner
/// metadata. No alias lookup or authorization is performed here.
pub(crate) fn resolve_message_anchor(
    owner: &AdmittedOwner<'_>,
    conversation: &ConversationIdentity,
    request: AnchorRequest<'_>,
    rows: &[MessageAnchorMetadata<'_>],
) -> Result<Option<i64>, AnchorMetadataError> {
    validate_scope(owner, conversation, rows)?;
    Ok(select_anchor(request, rows)?.map(|row| row.rowid))
}

/// Pure equivalent of conversation_summary's anchored ordering predicate.
/// The caller still needs the existing owner admission, same transaction
/// alias resolution, complete cache retention/token-bound maintenance and
/// summary row selection. No ordering conflict is not permission to read.
pub(crate) fn summary_anchor_ordering(
    owner: &AdmittedOwner<'_>,
    conversation: &ConversationIdentity,
    request: AnchorRequest<'_>,
    through_message_rowid: i64,
    rows: &[MessageAnchorMetadata<'_>],
) -> Result<SummaryAnchorOrdering, AnchorMetadataError> {
    if request.message_id.is_empty() && request.rowid.is_none() {
        return Ok(SummaryAnchorOrdering::Unrequested);
    }
    validate_scope(owner, conversation, rows)?;
    let Some(anchor) = select_anchor(request, rows)? else {
        return Ok(SummaryAnchorOrdering::Unresolved);
    };
    // Preserve independent arrival frontier and event time ordering:
    // rowid <= cached frontier, nondeleted, then strict (received_at,rowid)
    // comparison. A late old message with a large rowid is not conflict.
    let conflict = rows.iter().any(|row| {
        row.rowid <= through_message_rowid
            && row.deleted_at.is_none()
            && (row.received_at > anchor.received_at
                || (row.received_at == anchor.received_at && row.rowid > anchor.rowid))
    });
    Ok(if conflict {
        SummaryAnchorOrdering::ConflictingArrivalFrontier {
            anchor_rowid: anchor.rowid,
        }
    } else {
        SummaryAnchorOrdering::NoOrderingConflict {
            anchor_rowid: anchor.rowid,
        }
    })
}

#[cfg(test)]
#[path = "summary_anchor_order_tests.rs"]
mod tests;

// Private exact observed-only summary work candidate stage.
#[path = "summary_work_arrival_frontier.rs"]
pub(crate) mod work;

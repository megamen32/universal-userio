//! Exact legacy bounded context final budget over retained selected metadata
//! and explicitly observed normalized text/metadata wire. No content reads,
//! model calls, database, route, or authority. The trusted producer is absent.
use crate::{bounded_context_metadata_window::ContextMetadataRow, AdmittedOwner};
use serde_json::Value;
use std::collections::HashSet;
use userio_core::{allocate_tokens, estimated_tokens, prefix_for_tokens, select_suffix};

#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextCandidateObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) direction: &'a str,
    pub(crate) received_at: f64,
    // Observed exact Python string coercions, before strip/split. A missing
    // observation is not the same as an observed empty lexical value.
    pub(crate) sender_lexeme: Option<&'a str>,
    pub(crate) body_lexeme: Option<&'a str>,
    pub(crate) attachment_list_nonempty: Option<bool>,
    // Exact legacy compact JSON serialization of candidate metadata with
    // body="" and body_truncated=false, already observed by trusted producer.
    // Keep its bytes/order; do not reconstruct Python serialization from
    // serde or guess the attachment projection.
    pub(crate) metadata_wire: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct BudgetedContextRow<'a> {
    pub(crate) rowid: i64,
    pub(crate) metadata_wire: &'a str,
    pub(crate) body_prefix: &'a str,
    pub(crate) body_truncated: bool,
    pub(crate) allocated_tokens: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ContextBudgetFactsError {
    MissingObservation,
    IncoherentObservation,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
pub(super) fn trimmed(s: &str) -> &str {
    s.trim_matches(python_space)
}
pub(super) fn prefix_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
pub(super) fn words(s: &str, n: usize) -> String {
    prefix_chars(
        &s.split(python_space)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        n,
    )
}

fn compact_wire(wire: &str) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    for c in wire.chars() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
        } else if c == '"' {
            quoted = true;
        } else if python_space(c) {
            return false;
        }
    }
    !quoted && !escaped
}
fn wire_matches(wire: &str, row: &ContextMetadataRow, sender: &str, has_attachments: bool) -> bool {
    if !compact_wire(wire) {
        return false;
    }
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(wire) else {
        return false;
    };
    const KEYS: [&str; 9] = [
        "message_rowid",
        "anchor_id",
        "source",
        "message_id",
        "sender",
        "direction",
        "received_at",
        "body",
        "body_truncated",
    ];
    if m.len() != KEYS.len() + (if has_attachments { 1 } else { 0 })
        || KEYS.iter().any(|key| !m.contains_key(*key))
    {
        return false;
    }
    let text = |key: &str| m.get(key).and_then(Value::as_str);
    let anchor = format!("rowid:{}", row.rowid);
    let source = prefix_chars(trimmed(&row.source), 128);
    let message_id = prefix_chars(trimmed(&row.message_id), 256);
    let sender = words(sender, 320);
    let direction = words(&row.direction, 32);
    if m.get("message_rowid").and_then(Value::as_i64) != Some(row.rowid)
        || text("anchor_id") != Some(anchor.as_str())
        || text("source") != Some(source.as_str())
        || text("message_id") != Some(message_id.as_str())
        || text("sender") != Some(sender.as_str())
        || text("direction") != Some(direction.as_str())
        || m.get("received_at").and_then(Value::as_f64) != Some(row.received_at)
        || text("body") != Some("")
        || m.get("body_truncated").and_then(Value::as_bool) != Some(false)
    {
        return false;
    }
    if has_attachments {
        const ATTACHMENT_KEYS: [&str; 5] =
            ["kind", "content_type", "filename", "size", "attachment_id"];
        let Some(items) = m.get("attachments").and_then(Value::as_array) else {
            return false;
        };
        if items.len() > 8
            || items.iter().any(|v| match v.as_object() {
                Some(fields) => fields.iter().any(|(key, value)| {
                    !ATTACHMENT_KEYS.contains(&key.as_str()) || value.is_null()
                }),
                None => true,
            })
        {
            return false;
        }
    } else if m.contains_key("attachments") {
        return false;
    }
    true
}

/// Compose the existing exact core budget helpers with the legacy candidate
/// filtering/suffix ordering. The caller must supply the actual exact retained
/// pre-token window and matching observations; this function never obtains
/// or grants access to message content on its own. Wire shape is checked but
/// the exact Python serializer/content receipt remains a producer obligation.
pub(crate) fn project_context_budget<'a>(
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    window: &[ContextMetadataRow],
    observations: &[ContextCandidateObservation<'a>],
    message_limit: usize,
    token_limit: usize,
) -> Result<Vec<BudgetedContextRow<'a>>, ContextBudgetFactsError> {
    use ContextBudgetFactsError::*;
    if conversation_id.is_empty()
        || message_limit > 1000
        || token_limit > 100_000
        || window.len() > message_limit
        || window.len() != observations.len()
    {
        return Err(IncoherentObservation);
    }
    if message_limit == 0 || token_limit == 0 {
        return if window.is_empty() {
            Ok(Vec::new())
        } else {
            Err(IncoherentObservation)
        };
    }
    let mut keys = HashSet::new();
    let mut candidates = Vec::new();
    for (row, o) in window.iter().zip(observations) {
        if o.owner != owner.user_id()
            || o.conversation_id != conversation_id
            || o.rowid != row.rowid
            || o.source != row.source
            || o.message_id != row.message_id
            || o.direction != row.direction
            || !row.received_at.is_finite()
            || o.received_at != row.received_at
            || !keys.insert(row.rowid)
        {
            return Err(IncoherentObservation);
        }
        let body = trimmed(o.body_lexeme.ok_or(MissingObservation)?);
        let attachments = o.attachment_list_nonempty.ok_or(MissingObservation)?;
        // Legacy drops only blank-body records without a nonempty attachment
        // list, before applying the metadata suffix budget.
        if body.is_empty() && !attachments {
            continue;
        }
        let sender = o.sender_lexeme.ok_or(MissingObservation)?;
        let metadata = o.metadata_wire.ok_or(MissingObservation)?;
        if !wire_matches(metadata, row, sender, attachments) {
            return Err(IncoherentObservation);
        }
        candidates.push((row.rowid, metadata, body));
    }
    // Window was already bounded by message_limit; keep original order.
    let metadata: Vec<_> = candidates.iter().map(|(_, m, _)| *m).collect();
    let (start, available) = select_suffix(&metadata, token_limit);
    let selected = &candidates[start..];
    let needs: Vec<_> = selected
        .iter()
        .map(|(_, _, body)| estimated_tokens(body))
        .collect();
    let allocations = allocate_tokens(&needs, available);
    Ok(selected
        .iter()
        .zip(allocations)
        .zip(needs)
        .map(
            |(((rowid, metadata, body), allocation), need)| BudgetedContextRow {
                rowid: *rowid,
                metadata_wire: *metadata,
                body_prefix: prefix_for_tokens(*body, allocation),
                body_truncated: allocation < need,
                allocated_tokens: allocation,
            },
        )
        .collect())
}

#[cfg(test)]
#[path = "bounded_context_final_budget_tests.rs"]
mod tests;

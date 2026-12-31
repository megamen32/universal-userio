//! Private exact body-empty bounded-context metadata wire. Input is a
//! coherent retained selected row and complete observed descriptor metadata;
//! no content lookup, file access, authority, route or database operation.
use crate::{
    bounded_context_final_budget::{prefix_chars, trimmed, words},
    bounded_context_metadata_window::ContextMetadataRow,
    AdmittedOwner,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WireError {
    MissingObservation,
    IncoherentObservation,
    UnsupportedLexeme,
}

pub(crate) struct AttachmentMetadata<'a> {
    pub(crate) idx: i64,
    pub(crate) kind: Option<&'a str>,
    pub(crate) content_type: Option<&'a str>,
    pub(crate) filename: Option<&'a str>,
    pub(crate) size: Option<i64>,
    pub(crate) attachment_id: Option<&'a str>,
}

pub(crate) struct ContextMetadataObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) direction: &'a str,
    pub(crate) received_at: f64,
    // Observed Python float lexical form from the same retained timestamp.
    // Fractional timestamps need this independent evidence; no guessing.
    pub(crate) timestamp_lexeme: Option<&'a str>,
    pub(crate) sender_lexeme: Option<&'a str>,
    // Complete same-message descriptor snapshot in actual idx order.
    pub(crate) attachments: Option<&'a [AttachmentMetadata<'a>]>,
}

fn timestamp(value: f64, observed: Option<&str>) -> Result<String, WireError> {
    // Python and Rust fixed decimal form agree on exactly representable
    // integral values in this range, including the sign of negative zero.
    // Scientific and nonfinite/ambiguous forms deliberately unavailable.
    if !value.is_finite() || value.abs() >= 1e16 || (value != 0.0 && value.abs() < 1e-4) {
        return Err(WireError::UnsupportedLexeme);
    }
    let fixed = format!("{value:?}");
    if fixed.contains(['e', 'E']) {
        return Err(WireError::UnsupportedLexeme);
    }
    if value.fract() != 0.0 && observed.is_none() {
        return Err(WireError::MissingObservation);
    }
    if observed.is_some_and(|lexeme| lexeme != fixed)
        || fixed.parse::<f64>().ok().map(f64::to_bits) != Some(value.to_bits())
    {
        return Err(WireError::UnsupportedLexeme);
    }
    Ok(fixed)
}

fn quote(value: &str) -> Result<String, WireError> {
    // serde's JSON string serializer uses UTF-8 literal scalar values and
    // the same control/quote/backslash escapes as ensure_ascii=False.
    serde_json::to_string(value).map_err(|_| WireError::UnsupportedLexeme)
}

fn attachment_wire(a: &AttachmentMetadata<'_>) -> Result<String, WireError> {
    let mut fields = Vec::new();
    if let Some(value) = a.kind {
        fields.push(format!("\"kind\":{}", quote(value)?));
    }
    if let Some(value) = a.content_type {
        fields.push(format!("\"content_type\":{}", quote(value)?));
    }
    if let Some(value) = a.filename {
        fields.push(format!("\"filename\":{}", quote(value)?));
    }
    if let Some(value) = a.size {
        fields.push(format!("\"size\":{value}"));
    }
    if let Some(value) = a.attachment_id {
        fields.push(format!("\"attachment_id\":{}", quote(value)?));
    }
    Ok(format!("{{{}}}", fields.join(",")))
}

/// Exact fixed key order from bounded_conversation_context, not the public
/// message projection. Output includes empty body only. The downstream
/// budget still decides whether blank records are skipped; no body is read.
pub(crate) fn context_metadata_wire(
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    selected: &ContextMetadataRow,
    o: &ContextMetadataObservation<'_>,
) -> Result<String, WireError> {
    use WireError::*;
    if conversation_id.is_empty()
        || o.owner != owner.user_id()
        || o.conversation_id != conversation_id
        || o.rowid != selected.rowid
        || o.source != selected.source
        || o.message_id != selected.message_id
        || o.direction != selected.direction
        || o.received_at.to_bits() != selected.received_at.to_bits()
    {
        return Err(IncoherentObservation);
    }
    let sender = o.sender_lexeme.ok_or(MissingObservation)?;
    let attachments = o.attachments.ok_or(MissingObservation)?;
    if attachments.windows(2).any(|p| p[0].idx >= p[1].idx) {
        return Err(IncoherentObservation);
    }
    let mut fields = vec![
        format!("\"message_rowid\":{}", selected.rowid),
        format!(
            "\"anchor_id\":{}",
            quote(&format!("rowid:{}", selected.rowid))?
        ),
        format!(
            "\"source\":{}",
            quote(&prefix_chars(trimmed(&selected.source), 128))?
        ),
        format!(
            "\"message_id\":{}",
            quote(&prefix_chars(trimmed(&selected.message_id), 256))?
        ),
        format!("\"sender\":{}", quote(&words(sender, 320))?),
        format!("\"direction\":{}", quote(&words(&selected.direction, 32))?),
        format!(
            "\"received_at\":{}",
            timestamp(selected.received_at, o.timestamp_lexeme)?
        ),
        "\"body\":\"\"".into(),
    ];
    if !attachments.is_empty() {
        let items: Vec<_> = attachments
            .iter()
            .take(8)
            .map(attachment_wire)
            .collect::<Result<_, _>>()?;
        fields.push(format!("\"attachments\":[{}]", items.join(",")));
    }
    fields.push("\"body_truncated\":false".into());
    Ok(format!("{{{}}}", fields.join(",")))
}
#[cfg(test)]
#[path = "bounded_context_metadata_wire_tests.rs"]
mod tests;

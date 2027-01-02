//! Complete ordinary pure universal.inbox.message.v1 envelope decode, composed
//! from the existing metadata, opaque descriptor and content relations.
//! This is parsed, untrusted data: it confers no route/account authority,
//! acceptance, receipt, provenance or effect. Actual native ingress binding
//! is deliberately separate and must validate the configured owner/account.
use crate::{
    inbox_attachment_descriptors::{self, Descriptor, DescriptorError},
    inbox_content_normalization,
    inbox_envelope_metadata::{self, raw_scalar_text, scalar_text, DecodeError, Metadata},
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub(crate) struct DecodedInbox<'a> {
    pub metadata: Metadata,
    pub attachments: Vec<Descriptor<'a>>,
    pub body: String,
    pub peer_profile: Option<BTreeMap<&'static str, String>>,
    pub conversation_title: String,
    // These are claims carried by the envelope, never a verified receipt.
    pub outbox_receipt: String,
    pub provider_reply_to: String,
    pub provider_thread_id: String,
    // Deliberately no trusted_event_type, approval_required or
    // provenance_verified fields: legacy envelope decoder never copies them.
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EnvelopeError {
    Metadata(DecodeError),
    Descriptors(DescriptorError),
    Content(DecodeError),
    Tail(DecodeError),
}

fn bounded_text(value: Option<&Value>, cap: usize) -> Result<String, DecodeError> {
    Ok(raw_scalar_text(value, "")?.chars().take(cap).collect())
}

/// Profile whitelist retains None vs Some(empty), no unknown keys, and
/// direct str(value) (including None/False) capped by Unicode codepoints.
fn peer_profile(
    value: Option<&Value>,
) -> Result<Option<BTreeMap<&'static str, String>>, DecodeError> {
    let Some(profile) = value.and_then(Value::as_object) else {
        return Ok(None);
    };
    let mut result = BTreeMap::new();
    for key in ["username", "first_name", "last_name", "phone"] {
        if let Some(value) = profile.get(key) {
            result.insert(key, scalar_text(value)?.chars().take(256).collect());
        }
    }
    Ok(Some(result))
}

/// Legacy metadata validation precedes descriptors and present transcript
/// normalization, then the final filtered profile and bounded references.
/// Ordinary scalar body conversion cannot fail in that earlier legacy
/// prefix. Unsupported arbitrary repr/float textual forms or lossy sizes are
/// refused instead of inventing a stable value.
pub(crate) fn decode(payload: &Value, arrival: f64) -> Result<DecodedInbox<'_>, EnvelopeError> {
    let metadata =
        inbox_envelope_metadata::decode(payload, arrival).map_err(EnvelopeError::Metadata)?;
    let attachments = inbox_attachment_descriptors::normalize(payload.get("attachments"))
        .map_err(EnvelopeError::Descriptors)?;
    let body = inbox_content_normalization::normalize(&metadata, payload.get("body"), &attachments)
        .map_err(EnvelopeError::Content)?;
    let profile = peer_profile(payload.get("peer_profile")).map_err(EnvelopeError::Tail)?;
    Ok(DecodedInbox {
        metadata,
        attachments,
        body,
        peer_profile: profile,
        conversation_title: bounded_text(payload.get("conversation_title"), 256)
            .map_err(EnvelopeError::Tail)?,
        outbox_receipt: bounded_text(payload.get("outbox_receipt"), 256)
            .map_err(EnvelopeError::Tail)?,
        provider_reply_to: bounded_text(payload.get("provider_reply_to"), 128)
            .map_err(EnvelopeError::Tail)?,
        provider_thread_id: bounded_text(payload.get("provider_thread_id"), 128)
            .map_err(EnvelopeError::Tail)?,
    })
}

#[cfg(test)]
#[path = "inbox_envelope_tests.rs"]
mod tests;

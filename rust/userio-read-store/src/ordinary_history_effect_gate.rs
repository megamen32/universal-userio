//! Private next gate for the actual ordinary post-expiry stored snapshot.
//! There is no production receipt constructor: neither the legacy Messenger
//! provider capability nor the authority-owned archive recording adapter has
//! been ported. Only synthetic tests may construct observed receipts here.
//! The result is a pure envelope projection, never HTTP admission or a route.
use super::{EffectBinding, MissingEnrichment, OrdinaryCompletion};
use crate::call_audio_projection::{
    eligible_message, project_verified_call_audio, OwnedAudioScope, VerifiedAudioMetadata,
};
use serde_json::{json, Value};

type Gate<'s, 'f, 'a, 'r> = OrdinaryCompletion<'s, 'f, 'a, 'r>;

#[derive(Debug, Eq, PartialEq)]
enum GateError {
    NotPending,
    WrongReceiptScope,
    UnexpectedReceipt,
    WrongMessageCoverage,
    InvalidStoredShape,
    InvalidAudio,
}

/// Observed combined legacy capability and conversation support result. The
/// provider effect runs once for this exact snapshot; per-message edit
/// eligibility remains the pure legacy predicate below. No authority grant.
struct EditReceipt<'g, 's, 'f, 'a, 'r> {
    gate: &'g Gate<'s, 'f, 'a, 'r>,
    allowed: bool,
}

/// An independently verified lookup of this exact message. None means the
/// actual trusted lookup returned no recording, not an unexecuted lookup.
struct AudioObservation<'g> {
    message: &'g Value,
    metadata: Option<VerifiedAudioMetadata<'g>>,
}

struct AudioReceipt<'g, 's, 'f, 'a, 'r> {
    gate: &'g Gate<'s, 'f, 'a, 'r>,
    observations: Vec<AudioObservation<'g>>,
}

#[derive(Debug, PartialEq)]
enum GateResolution {
    /// Still not a response. The original snapshot stays immutable.
    Pending {
        messages: Vec<Value>,
        missing: Vec<MissingEnrichment>,
    },
    /// Pure exact body for a fully observed fictional gate. This is not a
    /// status code, authorization, HTTP route, or provider effect.
    Shaped(Value),
}

fn same_binding<'s, 'f, 'a, 'r>(
    a: &EffectBinding<'s, 'f, 'a, 'r>,
    b: &EffectBinding<'s, 'f, 'a, 'r>,
) -> bool {
    std::ptr::eq(a.store, b.store) && std::ptr::eq(a.request, b.request)
}

fn belongs_to<'s, 'f, 'a, 'r>(
    gate: &Gate<'s, 'f, 'a, 'r>,
    receipt_gate: &Gate<'s, 'f, 'a, 'r>,
    binding: &EffectBinding<'s, 'f, 'a, 'r>,
) -> bool {
    // Even another selection with the same textual IDs, same admitted
    // request and same store is not this immutable observed snapshot.
    std::ptr::eq(gate, receipt_gate)
        && matches!(receipt_gate, Gate::Partial { binding: other, .. }
            if same_binding(binding, other))
}

pub(super) fn edit_allowed(message: &Value, observed: bool) -> bool {
    observed
        && message["direction"].as_str() == Some("outgoing")
        && message.get("attachments").is_none_or(|value| {
            value.is_null() || value.as_array().is_some_and(|items| items.is_empty())
        })
        && message["body"].as_str().is_some_and(|body| {
            !body
                .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
                .is_empty()
        })
}

fn insert(message: &mut Value, key: &str, value: Value) -> Result<(), GateError> {
    if message
        .as_object_mut()
        .ok_or(GateError::InvalidStoredShape)?
        .insert(key.to_owned(), value)
        .is_some()
    {
        return Err(GateError::InvalidStoredShape);
    }
    Ok(())
}

impl<'s, 'f, 'a, 'r> OrdinaryCompletion<'s, 'f, 'a, 'r> {
    /// Exact next-gate description comes from the immutable selected page.
    /// No caller chooses arbitrary owner, conversation, or message scope.
    fn resolve_effects<'g>(
        &'g self,
        edit: Option<EditReceipt<'g, 's, 'f, 'a, 'r>>,
        audio: Option<AudioReceipt<'g, 's, 'f, 'a, 'r>>,
    ) -> Result<GateResolution, GateError> {
        let Self::Partial {
            header,
            messages,
            drafts,
            missing,
            binding,
        } = self
        else {
            return Err(GateError::NotPending);
        };
        let mut projected = messages.clone();
        let mut remaining = missing.clone();
        let source = header["source"]
            .as_str()
            .ok_or(GateError::InvalidStoredShape)?;

        if let Some(edit) = edit {
            if !belongs_to(self, edit.gate, binding) {
                return Err(GateError::WrongReceiptScope);
            }
            if !missing.contains(&MissingEnrichment::TelegramEditCapability) || source != "telegram"
            {
                return Err(GateError::UnexpectedReceipt);
            }
            // Legacy adds a bool on EVERY Telegram message, including false.
            for (original, output) in messages.iter().zip(&mut projected) {
                insert(
                    output,
                    "can_edit",
                    json!(edit_allowed(original, edit.allowed)),
                )?;
            }
            remaining.retain(|entry| *entry != MissingEnrichment::TelegramEditCapability);
        }

        if let Some(audio) = audio {
            if !belongs_to(self, audio.gate, binding) {
                return Err(GateError::WrongReceiptScope);
            }
            if !missing.contains(&MissingEnrichment::CallAudio) {
                return Err(GateError::UnexpectedReceipt);
            }
            let eligible: Vec<_> = messages
                .iter()
                .enumerate()
                .filter(|(_, message)| eligible_message(source, message))
                .collect();
            if eligible.len() != audio.observations.len() {
                return Err(GateError::WrongMessageCoverage);
            }
            let scope = OwnedAudioScope {
                owner: binding.request.owner.user_id(),
                conversation_id: header["id"].as_str().ok_or(GateError::InvalidStoredShape)?,
                source,
                account_ref: header["account_ref"]
                    .as_str()
                    .ok_or(GateError::InvalidStoredShape)?,
                peer_ref: header["peer_id"]
                    .as_str()
                    .ok_or(GateError::InvalidStoredShape)?,
            };
            for ((index, original), observed) in eligible.into_iter().zip(audio.observations) {
                if !std::ptr::eq(original, observed.message) {
                    return Err(GateError::WrongMessageCoverage);
                }
                let output = project_verified_call_audio(
                    binding.request.owner,
                    scope,
                    original,
                    observed.metadata.as_ref(),
                )
                .map_err(|_| GateError::InvalidAudio)?;
                if let Some(metadata) = output.call_audio {
                    insert(&mut projected[index], "call_audio", metadata)?;
                }
            }
            remaining.retain(|entry| *entry != MissingEnrichment::CallAudio);
        }

        if !remaining.is_empty() {
            return Ok(GateResolution::Pending {
                messages: projected,
                missing: remaining,
            });
        }
        let mut envelope = header.clone();
        insert(&mut envelope, "messages", json!(projected))?;
        insert(
            &mut envelope,
            "drafts",
            json!(drafts.as_ref().ok_or(GateError::InvalidStoredShape)?),
        )?;
        Ok(GateResolution::Shaped(envelope))
    }
}

#[cfg(test)]
#[path = "ordinary_history_effect_gate_tests.rs"]
mod tests;

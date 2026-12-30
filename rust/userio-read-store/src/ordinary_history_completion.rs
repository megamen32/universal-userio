//! Private composition for the exact ordinary detail envelope only when the
//! required post-expiry stored facts and enrichment are complete.
//! No route, status 200, expiry/write, provider, audio, ACK, download or grant.
//! The complete variant is not itself HTTP admission.
use super::{
    enriched_history_in_snapshot, require_read, AdmittedOrdinaryHistory, EnrichedStoredHistory,
    OrdinaryEnrichmentError,
};
use crate::{
    call_audio_projection::eligible_message, pending_draft_list::CompletedPendingDraftExpiry,
    ReadStore,
};
use serde_json::{json, Value};

#[derive(Debug)]
enum CompletionError {
    Stored(OrdinaryEnrichmentError),
    MissingCurrentExpiry,
    ExpiryRequestOrScopeMismatch,
}

impl From<OrdinaryEnrichmentError> for CompletionError {
    fn from(error: OrdinaryEnrichmentError) -> Self {
        Self::Stored(error)
    }
}

/// A just-completed existing owner-wide expiry receipt must be bound to
/// the exact immutable admitted request. No production constructor; fixture
/// tests may assemble the already observed post-expiry state. Consume it
/// once in this method; no claim of cross-connection atomic expiry.
struct CurrentOrdinaryExpiry<'f, 'a, 'r> {
    request: &'f AdmittedOrdinaryHistory<'a, 'r>,
    completed: CompletedPendingDraftExpiry<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MissingEnrichment {
    AllDraftDetails,
    TelegramEditCapability,
    CallAudio,
}

/// Immutable identity of the selected store and admitted request. Only the
/// actual completed snapshot path below creates it; no claimed owner field.
struct EffectBinding<'s, 'f, 'a, 'r> {
    store: &'s ReadStore,
    request: &'f AdmittedOrdinaryHistory<'a, 'r>,
}

impl std::fmt::Debug for EffectBinding<'_, '_, '_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoundOrdinaryEffects")
    }
}

#[derive(Debug)]
enum OrdinaryCompletion<'s, 'f, 'a, 'r> {
    Missing,
    UnsupportedPhone,
    /// Real stored slice, explicitly incomplete. Never serialized as a
    /// legacy response or silently filled with missing facts.
    Partial {
        header: Value,
        messages: Vec<Value>,
        drafts: Option<Vec<Value>>,
        missing: Vec<MissingEnrichment>,
        binding: EffectBinding<'s, 'f, 'a, 'r>,
    },
    /// Exact legacy envelope for complete stored drafts and no
    /// applicable provider/audio enrichment. Still not a public route.
    Complete(Value),
}

impl ReadStore {
    fn complete_ordinary_history<'s, 'f, 'a, 'r>(
        &'s self,
        admitted: &'f AdmittedOrdinaryHistory<'a, 'r>,
        expiry: Option<CurrentOrdinaryExpiry<'f, 'a, 'r>>,
    ) -> Result<OrdinaryCompletion<'s, 'f, 'a, 'r>, CompletionError> {
        // Legacy detail requires read admission and completes owner-wide
        // expiry even before determining the conversation is missing.
        require_read(admitted)?;
        let expiry = expiry.ok_or(CompletionError::MissingCurrentExpiry)?;
        if !std::ptr::eq(admitted, expiry.request)
            || !expiry.completed.matches(admitted.owner, self)
        {
            return Err(CompletionError::ExpiryRequestOrScopeMismatch);
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(OrdinaryEnrichmentError::from)?;
        let result = match enriched_history_in_snapshot(&snapshot, admitted)? {
            EnrichedStoredHistory::Missing => OrdinaryCompletion::Missing,
            EnrichedStoredHistory::UnsupportedPhone => OrdinaryCompletion::UnsupportedPhone,
            EnrichedStoredHistory::Stored {
                mut header,
                messages,
            } => {
                let id = header["id"]
                    .as_str()
                    .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;
                let source = header["source"]
                    .as_str()
                    .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;

                // Resolve once using the already-selected canonical conversation.
                // All retained statuses and events are from this same snapshot.
                let drafts = draft_details::read_all(&snapshot, admitted.owner, id)?;
                let mut missing = Vec::new();
                if drafts.is_none() {
                    missing.push(MissingEnrichment::AllDraftDetails);
                }
                // The legacy handler adds can_edit even when the answer is
                // false. Without its actual verified capability/support
                // outcome, do not manufacture false or omit the required field.
                if source == "telegram" && !messages.is_empty() {
                    missing.push(MissingEnrichment::TelegramEditCapability);
                }
                // Reuse the reviewed exact legacy audio eligibility predicate.
                // Eligible rows need an observed recording outcome, not a
                // guessed absence.
                if messages
                    .iter()
                    .any(|message| eligible_message(source, message))
                {
                    missing.push(MissingEnrichment::CallAudio);
                }
                if !missing.is_empty() {
                    OrdinaryCompletion::Partial {
                        header,
                        messages,
                        drafts,
                        missing,
                        binding: EffectBinding {
                            store: self,
                            request: admitted,
                        },
                    }
                } else {
                    let object = header
                        .as_object_mut()
                        .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;
                    if object
                        .insert("messages".to_owned(), json!(messages))
                        .is_some()
                        || object
                            .insert(
                                "drafts".to_owned(),
                                json!(drafts.ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?),
                            )
                            .is_some()
                    {
                        return Err(OrdinaryEnrichmentError::InvalidStoredFacts.into());
                    }
                    OrdinaryCompletion::Complete(header)
                }
            }
        };
        snapshot.commit().map_err(OrdinaryEnrichmentError::from)?;
        Ok(result)
    }
}

#[path = "ordinary_history_draft_details.rs"]
mod draft_details;

#[path = "ordinary_history_effect_gate.rs"]
mod effect_gate;

#[cfg(test)]
#[path = "ordinary_history_completion_tests.rs"]
mod tests;

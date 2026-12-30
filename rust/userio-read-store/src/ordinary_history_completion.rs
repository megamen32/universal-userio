//! Private composition for the exact ordinary detail envelope only when the
//! required post-expiry stored facts prove no dynamic enrichment is needed.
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
use rusqlite::params;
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

#[derive(Debug, PartialEq)]
enum OrdinaryCompletion {
    Missing,
    UnsupportedPhone,
    /// Real stored slice, explicitly incomplete. Never serialized as a
    /// legacy response or silently filled with an empty drafts list.
    Partial {
        header: Value,
        messages: Vec<Value>,
        missing: Vec<MissingEnrichment>,
    },
    /// Exact legacy envelope for a proven empty draft collection and no
    /// applicable provider/audio enrichment. Still not a public route.
    Complete(Value),
}

impl ReadStore {
    fn complete_ordinary_history<'f, 'a, 'r>(
        &self,
        admitted: &'f AdmittedOrdinaryHistory<'a, 'r>,
        expiry: Option<CurrentOrdinaryExpiry<'f, 'a, 'r>>,
    ) -> Result<OrdinaryCompletion, CompletionError> {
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

                // The independent pending-draft list is proposed-only and
                // bounded, not the legacy detail's ALL draft records. Only
                // actual absence of any same-owner Conversation draft row,
                // in this exact post-expiry read snapshot, proves [].
                let has_drafts: bool = snapshot.query_row(
                    "SELECT EXISTS(SELECT 1 FROM drafts WHERE user_id=?1 AND conversation_id=?2)",
                    params![admitted.owner.user_id(), id],
                    |row| row.get(0),
                ).map_err(OrdinaryEnrichmentError::from)?;

                let mut missing = Vec::new();
                if has_drafts {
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
                        missing,
                    }
                } else {
                    let object = header
                        .as_object_mut()
                        .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;
                    if object
                        .insert("messages".to_owned(), json!(messages))
                        .is_some()
                        || object.insert("drafts".to_owned(), json!([])).is_some()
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

#[cfg(test)]
#[path = "ordinary_history_completion_tests.rs"]
mod tests;

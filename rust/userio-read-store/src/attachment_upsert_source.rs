//! Fixed legacy attachment upsert statement and scoped metadata comparison.
//! No attachment contents, references, transcript retrieval or writer effects.
use crate::AdmittedOwner;

// Exact legacy SQL source. The actual writer, normalized values and parent
// receipt are missing; no accessor/executor is provided. REPLACE can delete
// an existing row, so a replacement decision is withheld here.
pub(crate) const UPSERT_ATTACHMENT: &str = "INSERT OR REPLACE INTO message_attachments
    (user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
     transcript,transcription_status,transcription_model,provider_media_id)
    VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AttachmentScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) idx: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AttachmentDefaultLexemes<'a> {
    // False/missing legacy inputs must have been represented as None or "" by
    // the retained descriptor converter; no Python object coercion here.
    pub(crate) kind: Option<&'a str>,
    pub(crate) content_type: Option<&'a str>,
    pub(crate) filename: Option<&'a str>,
    // Exact already converted SQLite integer, None on legacy invalid size.
    pub(crate) size: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PreparedAttachment<'a> {
    scope: AttachmentScope<'a>,
    pub(crate) kind: &'a str,
    pub(crate) content_type: &'a str,
    pub(crate) filename: String,
    pub(crate) size: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OpaqueFieldEquality {
    pub(crate) src: bool,
    pub(crate) attachment_id: bool,
    pub(crate) provider_ref: bool,
    pub(crate) transcript: bool,
    pub(crate) transcription_status: bool,
    pub(crate) transcription_model: bool,
    // Caller must compare the exact source-specific normalized media field.
    pub(crate) provider_media_id: bool,
}

impl OpaqueFieldEquality {
    fn all(self) -> bool {
        self.src
            && self.attachment_id
            && self.provider_ref
            && self.transcript
            && self.transcription_status
            && self.transcription_model
            && self.provider_media_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedAttachment<'a> {
    Absent,
    Present {
        kind: &'a str,
        content_type: &'a str,
        filename: &'a str,
        size: Option<i64>,
        // Missing comparison is not inequality and never licenses replacement.
        opaque_equal: Option<OpaqueFieldEquality>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AttachmentObservation<'a> {
    pub(crate) scope: AttachmentScope<'a>,
    pub(crate) exact_parent_verified: bool,
    pub(crate) existing: ObservedAttachment<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AttachmentProposal {
    InsertCandidate {
        summary_invalidation_candidate: bool,
    },
    Unchanged,
    ReplacementRequiresCompleteSnapshot {
        summary_invalidation_candidate: bool,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AttachmentFactsError {
    MissingObservation,
    IncoherentObservation,
}

/// Defaults after exact retained ordinal and size conversion. No data or
/// reference is fetched and no attachment is written.
pub(crate) fn prepare_attachment<'a>(
    owner: &AdmittedOwner<'_>,
    scope: AttachmentScope<'a>,
    p: AttachmentDefaultLexemes<'a>,
) -> Result<PreparedAttachment<'a>, AttachmentFactsError> {
    prepare_attachment_for_owner(owner.user_id(), scope, p)
}

/// Pure legacy defaults for the selected writer's transaction-owned scope.
/// This creates no attachment or owner authority.
pub(crate) fn prepare_attachment_for_owner<'a>(
    expected_owner_id: &str,
    scope: AttachmentScope<'a>,
    p: AttachmentDefaultLexemes<'a>,
) -> Result<PreparedAttachment<'a>, AttachmentFactsError> {
    if scope.owner != expected_owner_id
        || scope.source.is_empty()
        || scope.message_id.is_empty()
        || scope.conversation_id.is_empty()
    {
        return Err(AttachmentFactsError::IncoherentObservation);
    }
    Ok(PreparedAttachment {
        scope,
        kind: p.kind.filter(|s| !s.is_empty()).unwrap_or("doc"),
        content_type: p
            .content_type
            .filter(|s| !s.is_empty())
            .unwrap_or("application/octet-stream"),
        filename: p
            .filename
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("attachment-{}", scope.idx)),
        size: p.size,
    })
}

impl PreparedAttachment<'_> {
    pub(crate) fn propose(
        &self,
        skip_unchanged: bool,
        observed: Option<AttachmentObservation<'_>>,
    ) -> Result<AttachmentProposal, AttachmentFactsError> {
        use AttachmentFactsError::*;
        let observed = observed.ok_or(MissingObservation)?;
        if observed.scope != self.scope || !observed.exact_parent_verified {
            return Err(IncoherentObservation);
        }
        let ObservedAttachment::Present {
            kind,
            content_type,
            filename,
            size,
            opaque_equal,
        } = observed.existing
        else {
            return Ok(AttachmentProposal::InsertCandidate {
                summary_invalidation_candidate: true,
            });
        };
        let opaque_equal = opaque_equal.ok_or(MissingObservation)?;
        let equal = kind == self.kind
            && content_type == self.content_type
            && filename == self.filename
            && size == self.size
            && opaque_equal.all();
        if skip_unchanged && equal {
            return Ok(AttachmentProposal::Unchanged);
        }
        // Even skip_unchanged=false with equal values was an old REPLACE.
        // No replacement is authorized by metadata comparison alone.
        Ok(AttachmentProposal::ReplacementRequiresCompleteSnapshot {
            summary_invalidation_candidate: !equal,
        })
    }
}

#[cfg(test)]
#[path = "attachment_upsert_source_tests.rs"]
mod tests;

// Private MAX ordinal sequence; stale candidates require observed upserts.
#[path = "max_attachment_ordinal_plan.rs"]
pub(crate) mod max_ordinals;

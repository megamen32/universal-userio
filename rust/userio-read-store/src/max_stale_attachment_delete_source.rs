//! Exact legacy MAX stale-ordinal DELETE statement source candidate only.
//! The real admitted writer, transaction and observation producer are absent.
use super::{MaxAttachmentSequence, MaxOrdinalError, OrdinalEffectObservation};

const MAX_STALE_DELETE_PREFIX: &str =
    "DELETE FROM message_attachments WHERE user_id=? AND source='max' AND message_id=? AND idx IN (";
const MAX_STALE_DELETE_SUFFIX: &str = ")";

pub(super) struct MaxStaleDeleteSource<'a> {
    owner: &'a str,
    message_id: &'a str,
    sorted_ordinals: Vec<i64>,
    statement: String,
}

impl MaxAttachmentSequence<'_> {
    /// Build only the fixed statement metadata from this exact plan and
    /// verified ordered upsert observations. Empty stale set means no SQL
    /// candidate, as in legacy. There is deliberately no accessor accepting
    /// arbitrary ordinals and no executor or deletion authority.
    pub(super) fn stale_delete_source_candidate<'a>(
        &'a self,
        observed: Option<&[OrdinalEffectObservation<'_>]>,
    ) -> Result<Option<MaxStaleDeleteSource<'a>>, MaxOrdinalError> {
        let stale = self.stale_after_observed_upserts(observed)?.0;
        if stale.is_empty() {
            return Ok(None);
        }
        let placeholders = vec!["?"; stale.len()].join(",");
        Ok(Some(MaxStaleDeleteSource {
            owner: self.scope.owner,
            message_id: self.scope.message_id,
            sorted_ordinals: stale,
            statement: format!("{MAX_STALE_DELETE_PREFIX}{placeholders}{MAX_STALE_DELETE_SUFFIX}"),
        }))
    }
}

#[cfg(test)]
#[path = "max_stale_attachment_delete_source_tests.rs"]
mod tests;

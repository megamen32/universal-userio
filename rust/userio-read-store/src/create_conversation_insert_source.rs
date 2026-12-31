//! Fixed dashboard create_conversation insert statement and normalized
//! metadata defaults. No production writer/candidate ID authority exists.
use super::PreparedCreateKey;

// Exact legacy SQL. The future admitted writer must supply an exact candidate
// ID, retain the lookup/transaction binding and verify the resulting row.
// This module deliberately exposes no executor or ID constructor.
pub(super) const INSERT_CONVERSATION: &str = "INSERT OR IGNORE INTO conversations
    (user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at)
    VALUES (?,?,?,?,?,?,NULL,'approve',?)";

#[derive(Debug, PartialEq)]
pub(crate) struct InsertMetadata<'a> {
    pub(crate) owner: &'a str,
    pub(crate) key: &'a str,
    // Legacy stored label, not a route grant.
    pub(crate) route_label: &'a str,
    pub(crate) source: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) identity_id: Option<&'a str>,
    pub(crate) response_mode: &'static str,
    pub(crate) observed_at: f64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct InvalidInsertMetadata;

impl PreparedCreateKey<'_> {
    /// Preserve the original normalized source/sender, exact owner and key.
    /// No time source or state change is invoked here. A missing/empty route
    /// label defaults to source exactly as in the old INSERT's parameters.
    pub(crate) fn insert_metadata<'a>(
        &'a self,
        route_label: Option<&'a str>,
        observed_at: f64,
    ) -> Result<InsertMetadata<'a>, InvalidInsertMetadata> {
        if !observed_at.is_finite() {
            return Err(InvalidInsertMetadata);
        }
        Ok(InsertMetadata {
            owner: self.owner,
            key: &self.key,
            route_label: route_label
                .filter(|label| !label.is_empty())
                .unwrap_or(self.source),
            source: self.source,
            sender: self.sender,
            identity_id: None,
            response_mode: "approve",
            observed_at,
        })
    }
}

#[cfg(test)]
#[path = "create_conversation_insert_source_tests.rs"]
mod tests;

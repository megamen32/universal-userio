//! Private mirror of GET /v1/source-cursors/{source}. The legacy route
//! applies its existing outer principal/scope gate, not a local send/read
//! capability check. No new grant, public listener, mutation, or provider call.
//! The real authority binds the exact raw target and selected source.
//! Configured and direct requests use their existing retained verified
//! admission and the same immutable selected-source read.
use crate::{
    private_read_target::{decode_source_cursor_path, parse_read_target},
    read_process_startup::trusted_composition::ConfiguredSourceCursorReceipt,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, OptionalExtension};
use serde_json::{json, Value};

#[derive(Debug)]
enum SourceCursorError {
    AdmissionUnavailable,
    ScopeMismatch,
    InvalidTarget,
    SourceRequired,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SourceCursorError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing verified direct-owner selection and same opened store. This is
/// not a claim from a path/query or a capability inferred from a DB row.
struct AdmittedSourceCursor<'s, 'a, 'r> {
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    method: &'r str,
    raw_target: &'r str,
    decoded_source: &'r str,
}

#[derive(Debug)]
pub(crate) enum ConfiguredCursorReadError {
    SourceRequired,
    Unavailable,
}

impl ReadStore {
    fn source_cursor_metadata(
        &self,
        method: &str,
        raw_target: &str,
        fact: Option<AdmittedSourceCursor<'_, '_, '_>>,
    ) -> Result<Value, SourceCursorError> {
        // Outer authority first, including exact raw target/query identity.
        // Neither parsing nor a store lookup implies an admitted selection.
        let fact = fact.ok_or(SourceCursorError::AdmissionUnavailable)?;
        if method != "GET"
            || fact.method != method
            || fact.raw_target != raw_target
            || !std::ptr::eq(fact.store, self)
        {
            return Err(SourceCursorError::ScopeMismatch);
        }
        let target = parse_read_target(raw_target).map_err(|_| SourceCursorError::InvalidTarget)?;
        let source =
            decode_source_cursor_path(target.path).ok_or(SourceCursorError::InvalidTarget)?;
        if source != fact.decoded_source {
            return Err(SourceCursorError::ScopeMismatch);
        }
        if source.is_empty() {
            return Err(SourceCursorError::SourceRequired);
        }

        let observed = self.read_source_cursor_snapshot(fact.owner.user_id(), &source)?;
        let SourceCursorSnapshot { cursor, recent } = observed;
        // Absent preference is JSON null; a stored empty string is distinct.
        // This is the exact body only, not a public HTTP response.
        Ok(json!({"source": source, "cursor": cursor, "recent_message_ids": recent}))
    }
    /// The actual configured transport supplies a single-use receipt for
    /// exactly this route, not a general owner ID or resource capability.
    /// This route preserves the historical metadata gate: it does not mint
    /// read authority merely because the owner can inspect their cursor.
    pub(crate) fn configured_source_cursor_metadata(
        &self,
        receipt: ConfiguredSourceCursorReceipt<'_, '_, '_>,
    ) -> Result<Value, ConfiguredCursorReadError> {
        use ConfiguredCursorReadError::{SourceRequired, Unavailable};
        let parsed = parse_read_target(receipt.raw_target()).map_err(|_| Unavailable)?;
        let source = decode_source_cursor_path(parsed.path).ok_or(Unavailable)?;
        if source.is_empty() {
            return Err(SourceRequired);
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(|_| Unavailable)?;
        let owner = receipt
            .owner_for_in_snapshot(self, &snapshot)
            .ok_or(Unavailable)?;
        let body = self.source_cursor_body_in_snapshot(&snapshot, owner, &source)?;
        if receipt.owner_for_in_snapshot(self, &snapshot) != Some(owner) {
            return Err(Unavailable);
        }
        snapshot.commit().map_err(|_| Unavailable)?;
        Ok(body)
    }

    /// The caller is the existing staged direct stored/web verifier. It
    /// already bound the exact raw target and owner before this call, and
    /// rechecks both credential observations before delivering the result.
    /// No local resource-read grant is inferred from this metadata route.
    pub(crate) fn direct_source_cursor_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        raw_target: &str,
    ) -> Result<Value, ConfiguredCursorReadError> {
        use ConfiguredCursorReadError::{SourceRequired, Unavailable};
        let parsed = parse_read_target(raw_target).map_err(|_| Unavailable)?;
        let source = decode_source_cursor_path(parsed.path).ok_or(Unavailable)?;
        if source.is_empty() {
            return Err(SourceRequired);
        }
        let snapshot = self.connection.unchecked_transaction().map_err(|_| Unavailable)?;
        let body = self.source_cursor_body_in_snapshot(&snapshot, owner.user_id(), &source)?;
        snapshot.commit().map_err(|_| Unavailable)?;
        Ok(body)
    }

    fn source_cursor_body_in_snapshot(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
        owner: &str,
        source: &str,
    ) -> Result<Value, ConfiguredCursorReadError> {
        use ConfiguredCursorReadError::Unavailable;
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main").map_err(|_| Unavailable)?
            || !snapshot.query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))
                .map_err(|_| Unavailable)?
            || !self.inspect_core_read_schema().map_err(|_| Unavailable)?.issues().is_empty()
        {
            return Err(Unavailable);
        }
        let observed = Self::read_source_cursor_snapshot_in(snapshot, owner, source)
            .map_err(|_| Unavailable)?;
        Ok(json!({"source":source,"cursor":observed.cursor,"recent_message_ids":observed.recent}))
    }

    fn read_source_cursor_snapshot(
        &self,
        owner: &str,
        source: &str,
    ) -> Result<SourceCursorSnapshot, SourceCursorError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = Self::read_source_cursor_snapshot_in(&snapshot, owner, source)?;
        snapshot.commit()?;
        Ok(result)
    }

    fn read_source_cursor_snapshot_in(
        snapshot: &rusqlite::Transaction<'_>,
        owner: &str,
        source: &str,
    ) -> Result<SourceCursorSnapshot, SourceCursorError> {
        let cursor: Option<String> = snapshot
            .query_row(
                "SELECT value FROM user_preferences WHERE user_id=?1 AND key=?2",
                params![owner, format!("source_cursor:{source}")],
                |r| r.get(0),
            )
            .optional()?;
        // Exact legacy _source_filter: aliases select the conversation's
        // source, not the message source; the preference key itself remains
        // the original case-sensitive selected source. Recent IDs include
        // read/outgoing/deleted messages, and no dedup or alias exclusion.
        let mut values = vec![SqlValue::Text(owner.to_owned())];
        let filter = match source {
            "mail" | "email" | "gmail" =>
                " AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')",
            "matrix" => " AND (c.source='matrix' OR c.source LIKE 'matrix:%')",
            _ => {
                values.push(SqlValue::Text(source.to_owned()));
                " AND c.source=?"
            }
        };
        let sql = format!(
            "SELECT m.message_id FROM messages m JOIN conversations c
             ON c.user_id=m.user_id AND c.id=m.conversation_id
             WHERE m.user_id=? {filter}
             ORDER BY m.received_at DESC LIMIT 500"
        );
        let recent = {
            let mut statement = snapshot.prepare(&sql)?;
            let rows = statement.query_map(params_from_iter(values), |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(SourceCursorSnapshot { cursor, recent })
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct SourceCursorSnapshot {
    cursor: Option<String>,
    recent: Vec<String>,
}
#[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
impl ReadStore {
    /// Actual same-store verified configured Gmail source only. The caller
    /// keeps its retained protected mailbox and expected identity. No route,
    /// arbitrary source, owner selection, body or cursor mutation.
    pub(crate) fn observe_configured_gmail_poll_cursor<'store>(
        &'store self,
        owner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'store>,
        alias: &userio_core::gmail_role_aliases::GmailAlias,
    ) -> Result<SourceCursorSnapshot, ()> {
        let registration = owner
            .observe_configured_gmail_registration(self, alias)
            .map_err(|_| ())?;
        let verified = owner.current_identity(self).map_err(|_| ())?;
        let capability = self
            .observe_configured_capabilities(owner)
            .map_err(|_| ())?;
        if !capability.current_values().map_err(|_| ())?.read() {
            return Err(());
        }
        let source = alias.source();
        let mut observed = self
            .read_source_cursor_snapshot(verified.user_id(), &source)
            .map_err(|_| ())?;
        registration.recheck_same_registration().map_err(|_| ())?;
        owner.current_identity(self).map_err(|_| ())?;
        if !capability.current_values().map_err(|_| ())?.read() {
            return Err(());
        }
        // Exact Gmail sink converts recent to frozenset of nonblank ids;
        // retaining sorted unique raw strings preserves that membership.
        observed.recent.retain(|id| {
            !id.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
                .is_empty()
        });
        observed.recent.sort_unstable();
        observed.recent.dedup();
        Ok(observed)
    }
}

#[cfg(test)]
#[path = "source_cursor_read_tests.rs"]
mod tests;

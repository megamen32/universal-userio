//! Fixed current-row observation for untrusted semantic candidate locators.
//! Only private retained owner/scope caller may invoke this read source.
//! No content, indexed hash, account ID, owner or provider payload is
//! returned. Legacy refresh proposal is inert; never a hit/authorization.
const LIVE_SQL: &str = r#"SELECT m.rowid,d.message_rowid,m.user_id,d.user_id,c.user_id,
 d.conversation_id,c.id,m.message_id,COALESCE(c.account_ref,''),
 m.deleted_at IS NOT NULL,m.body,m.conversation_id,d.kind,c.source,m.source,
 EXISTS(SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id),d.id
 FROM search_documents d JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
 JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
 WHERE m.rowid=?1 AND m.user_id=?2 COLLATE BINARY AND m.deleted_at IS NULL
 AND (?3 IS NULL OR c.account_ref=?3 COLLATE BINARY) LIMIT 2"#;
const ACCOUNT_SQL: &str = r#"SELECT user_id,id,can_read,enabled FROM provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY ORDER BY id LIMIT 2"#;

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use userio_core::{
    semantic_live_candidate::{
        audit_candidate_consistency, legacy_live_row_decision, AccountReadMetadata,
        CandidateConsistencyAudit, CandidateQueryScope, LegacyLiveRowDecision,
        LiveCandidateRowMetadata,
    },
    semantic_qdrant_response::UntrustedQdrantCandidate,
};

#[derive(Debug)]
pub(super) enum RowObservationError {
    InvalidScope,
    Ambiguous,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for RowObservationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Negative checks only. Even two non-refusals cannot emit a hit; the
/// actual provider response, verified live result/display and coverage
/// custody remain separate. No raw fields or serialized content.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct CandidateRowObservation {
    legacy: LegacyLiveRowDecision,
    consistency: Option<CandidateConsistencyAudit>,
}

fn missing() -> CandidateRowObservation {
    CandidateRowObservation {
        legacy: LegacyLiveRowDecision::MissingOrOutsideLegacyScope,
        consistency: None,
    }
}

// Exact legacy body_hash: Python str(body or "").split(), single ASCII
// space join, UTF-8 SHA256. Python additionally considers U+001C-001F
// whitespace. No casefold, normalization, index text or full normalized
// copy; streaming digest never leaves private row observation.
fn body_hash(body: Option<&str>) -> String {
    let mut digest = Sha256::new();
    let mut first = true;
    for part in body
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .filter(|part| !part.is_empty())
    {
        if !first {
            digest.update(b" ");
        }
        digest.update(part.as_bytes());
        first = false;
    }
    format!("{:x}", digest.finalize())
}

struct CurrentRow {
    document_id: i64,
    message_rowid: i64,
    document_message_rowid: i64,
    message_owner: String,
    document_owner: String,
    conversation_owner: String,
    document_conversation_id: String,
    conversation_id: String,
    message_id: String,
    account_ref: String,
    deleted: bool,
    current_body_hash: String,
    message_conversation_id: Option<String>,
    document_kind: Option<String>,
    conversation_source: Option<String>,
    message_source: Option<String>,
    is_phone_alias: bool,
}

impl CurrentRow {
    fn from_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let body: Option<String> = row.get(10)?;
        let current_body_hash = body_hash(body.as_deref());
        drop(body);
        Ok(Self {
            document_id: row.get(16)?,
            message_rowid: row.get(0)?,
            document_message_rowid: row.get(1)?,
            message_owner: row.get(2)?,
            document_owner: row.get(3)?,
            conversation_owner: row.get(4)?,
            document_conversation_id: row.get(5)?,
            conversation_id: row.get(6)?,
            message_id: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
            account_ref: row.get(8)?,
            deleted: row.get(9)?,
            current_body_hash,
            message_conversation_id: row.get(11)?,
            document_kind: row.get(12)?,
            conversation_source: row.get(13)?,
            message_source: row.get(14)?,
            is_phone_alias: row.get(15)?,
        })
    }

    fn metadata(&self) -> LiveCandidateRowMetadata<'_> {
        LiveCandidateRowMetadata {
            message_rowid: self.message_rowid,
            document_message_rowid: self.document_message_rowid,
            message_owner: &self.message_owner,
            document_owner: &self.document_owner,
            conversation_owner: &self.conversation_owner,
            document_conversation_id: &self.document_conversation_id,
            conversation_id: &self.conversation_id,
            message_id: &self.message_id,
            account_ref: &self.account_ref,
            deleted: self.deleted,
            current_body_hash: Some(&self.current_body_hash),
            message_conversation_id: self.message_conversation_id.as_deref(),
            document_kind: self.document_kind.as_deref(),
            conversation_source: self.conversation_source.as_deref(),
            message_source: self.message_source.as_deref(),
            is_phone_alias: Some(self.is_phone_alias),
        }
    }
}

fn current_account(
    snapshot: &Connection,
    owner: &str,
    account_id: &str,
) -> Result<Option<(String, String, bool, bool)>, RowObservationError> {
    let mut statement = snapshot.prepare(ACCOUNT_SQL)?;
    let mut rows = statement.query(params![owner, account_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let account = (
        row.get(0)?,
        row.get(1)?,
        row.get::<_, i64>(2)? != 0,
        row.get::<_, i64>(3)? != 0,
    );
    if rows.next()?.is_some() {
        return Err(RowObservationError::Ambiguous);
    }
    Ok(Some(account))
}

/// Called only inside the actual retained read snapshot. Fixed legacy
/// MESSAGE_SELECT join/owner/row/deleted/account predicates, but only
/// identity fields needed for checks. No untrusted source/query/SQL/path
/// expression, no wide account projection or credential column. Candidate
/// source/conversation/document/hash consistency is a separate stricter
/// negative audit; it never broadens the legacy scope.
pub(super) fn observe_current_row(
    snapshot: &Connection,
    scope: &CandidateQueryScope<'_>,
    candidate: &UntrustedQdrantCandidate,
) -> Result<CandidateRowObservation, RowObservationError> {
    inspect_current_row(snapshot, scope, candidate).map(|(observation, _)| observation)
}

fn inspect_current_row(
    snapshot: &Connection,
    scope: &CandidateQueryScope<'_>,
    candidate: &UntrustedQdrantCandidate,
) -> Result<(CandidateRowObservation, Option<CurrentRow>), RowObservationError> {
    if scope.owner.is_empty() {
        return Err(RowObservationError::InvalidScope);
    }
    let Ok(rowid) = candidate.message_rowid.parse::<i64>() else {
        return Ok((missing(), None));
    };
    if rowid.to_string() != candidate.message_rowid {
        return Ok((missing(), None));
    }
    let expected_account = scope.account_ref.filter(|value| !value.is_empty());
    let mut statement = snapshot.prepare(LIVE_SQL)?;
    let mut rows = statement.query(params![rowid, scope.owner, expected_account])?;
    let Some(row) = rows.next()? else {
        return Ok((missing(), None));
    };
    let current = CurrentRow::from_record(row)?;
    if rows.next()?.is_some() {
        return Err(RowObservationError::Ambiguous);
    }
    drop(rows);
    drop(statement);
    let metadata = current.metadata();
    let mut legacy = legacy_live_row_decision(
        scope.owner,
        expected_account,
        candidate,
        Some(&metadata),
        None,
    );
    // Exact legacy order: body hash mismatch proposes refresh before any
    // account read. Empty account is the legacy unbound read case; never
    // query arbitrary owner or credentials. An absent account row refuses.
    if legacy == LegacyLiveRowDecision::AccountEvidenceUnavailable {
        let account = current_account(snapshot, scope.owner, &current.account_ref)?;
        let facts: Vec<_> = account
            .iter()
            .map(|(owner, id, read, enabled)| AccountReadMetadata {
                owner,
                id,
                read: *read,
                enabled: *enabled,
            })
            .collect();
        legacy = legacy_live_row_decision(
            scope.owner,
            expected_account,
            candidate,
            Some(&metadata),
            Some(&facts),
        );
    }
    let consistency = Some(audit_candidate_consistency(scope, candidate, &metadata));
    let eligible = legacy == LegacyLiveRowDecision::LegacyChecksDidNotRefuse
        && consistency == Some(CandidateConsistencyAudit::NoContradictionObserved);
    Ok((
        CandidateRowObservation {
            legacy,
            consistency,
        },
        eligible.then_some(current),
    ))
}

/// A current locator only inside the same still-held transaction. It is
/// not owner authority, a provider claim or a display result. The enclosing
/// retained proof must check current capabilities before creating any hit.
pub(super) struct CurrentSemanticLocator<'snapshot> {
    connection: &'snapshot Connection,
    current: CurrentRow,
    score: f64,
}

pub(super) fn select_current_display_locator<'snapshot>(
    snapshot: &'snapshot rusqlite::Transaction<'_>,
    scope: &CandidateQueryScope<'_>,
    candidate: &UntrustedQdrantCandidate,
) -> Result<Option<CurrentSemanticLocator<'snapshot>>, RowObservationError> {
    if snapshot.is_autocommit() || !candidate.score.is_finite() {
        return Err(RowObservationError::InvalidScope);
    }
    let (_, current) = inspect_current_row(snapshot, scope, candidate)?;
    Ok(current.map(|current| CurrentSemanticLocator {
        connection: snapshot,
        current,
        score: candidate.score,
    }))
}

impl CurrentSemanticLocator<'_> {
    pub(super) fn final_locator(&self) -> crate::search_final_rows::SearchFinalLocator<'_> {
        crate::search_final_rows::SearchFinalLocator {
            document_id: self.current.document_id,
            message_rowid: self.current.message_rowid,
            source: self
                .current
                .conversation_source
                .as_deref()
                .unwrap_or_default(),
            account_ref: &self.current.account_ref,
            conversation_id: &self.current.conversation_id,
            message_id: &self.current.message_id,
        }
    }

    pub(super) fn score(&self) -> f64 {
        self.score
    }

    /// The actual display row must still be exactly this matched identity
    /// and normalized hash within the same snapshot. No body/index string
    /// or hash can escape via a locator; no caller-supplied equality flag.
    pub(super) fn matches_display_row(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
        row: &crate::search_final_rows::SearchFinalRow,
    ) -> bool {
        std::ptr::eq(self.connection, &**snapshot)
            && !snapshot.is_autocommit()
            && row.admitted_owner == self.current.message_owner
            && row.document_id == self.current.document_id
            && row.message_rowid == self.current.message_rowid
            && self.current.conversation_source.as_deref() == Some(row.source.as_str())
            && row.account_ref == self.current.account_ref
            && row.conversation_id == self.current.conversation_id
            && row.message_id == self.current.message_id
            && row.body_present
            && body_hash(Some(&row.body)) == self.current.current_body_hash
    }
}

#[cfg(test)]
#[path = "semantic_live_row_observation_tests.rs"]
mod tests;

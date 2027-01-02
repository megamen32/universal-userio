//! Pure metadata-only decisions for legacy semantic candidate reconciliation.
//! The caller has NOT proven provider response identity or live row custody by
//! constructing these ordinary values. Neither a legacy non-refusal nor the
//! separate stricter audit is sufficient to emit a hit. No SQL, content,
//! hashing, credentials, provider, refresh execution or authorization.
use crate::semantic_qdrant_response::UntrustedQdrantCandidate;

/// Inputs of the fixed legacy MESSAGE_SELECT join and live-row predicate.
/// All fields are plain facts for a pure decision, not a verified row receipt.
pub struct LiveCandidateRowMetadata<'a> {
    pub message_rowid: i64,
    pub document_message_rowid: i64,
    pub message_owner: &'a str,
    pub document_owner: &'a str,
    pub conversation_owner: &'a str,
    pub document_conversation_id: &'a str,
    pub conversation_id: &'a str,
    pub message_id: &'a str,
    pub account_ref: &'a str,
    pub deleted: bool,
    /// Optional already-observed version identity only. Never compute or
    /// return the body's actual text here.
    pub current_body_hash: Option<&'a str>,
    /// Additional metadata for a negative native scope consistency audit.
    /// The actual legacy semantic live query does not validate these fields.
    pub message_conversation_id: Option<&'a str>,
    pub document_kind: Option<&'a str>,
    pub conversation_source: Option<&'a str>,
    pub message_source: Option<&'a str>,
    pub is_phone_alias: Option<bool>,
}

/// Corresponds to existing owner-scoped account listing metadata only.
/// No account row, capability or owner authority is inferred from this type.
pub struct AccountReadMetadata<'a> {
    pub owner: &'a str,
    pub id: &'a str,
    pub enabled: bool,
    pub read: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyLiveRowDecision {
    MissingOrOutsideLegacyScope,
    HashEvidenceUnavailable,
    /// Legacy would enqueue refresh and commit; this is only an inert proposal.
    RefreshWouldBeNeeded,
    AccountEvidenceUnavailable,
    AccountUnreadable,
    /// Explicit non-refusal only, not a verified live candidate or admission.
    LegacyChecksDidNotRefuse,
}

fn sqlite_rowid(candidate: &UntrustedQdrantCandidate) -> Option<i64> {
    // The existing reducer canonicalizes Python integers. Invalid or
    // unrepresentable arbitrary precision cannot be bound to SQLite rowid.
    let parsed = candidate.message_rowid.parse::<i64>().ok()?;
    (parsed.to_string() == candidate.message_rowid).then_some(parsed)
}

/// Mirrors actual _live_message order: fixed same-owner joins and WHERE,
/// optional indexed body hash comparison, then current account-readability.
/// Legacy skips hash comparison if absent, does not independently validate
/// provider payload message/conversation identities or query source allow-list.
/// Keep those differences explicit; do not make a legacy non-refusal a grant.
pub fn legacy_live_row_decision(
    expected_owner: &str,
    expected_account: Option<&str>,
    candidate: &UntrustedQdrantCandidate,
    row: Option<&LiveCandidateRowMetadata<'_>>,
    accounts: Option<&[AccountReadMetadata<'_>]>,
) -> LegacyLiveRowDecision {
    use LegacyLiveRowDecision::*;
    let (Some(rowid), Some(row)) = (sqlite_rowid(candidate), row) else {
        return MissingOrOutsideLegacyScope;
    };
    if expected_owner.is_empty()
        || rowid != row.message_rowid
        || row.message_rowid != row.document_message_rowid
        || row.message_owner != expected_owner
        || row.document_owner != expected_owner
        || row.conversation_owner != expected_owner
        || row.document_conversation_id != row.conversation_id
        || row.deleted
        || expected_account.is_some_and(|account| !account.is_empty() && account != row.account_ref)
    {
        return MissingOrOutsideLegacyScope;
    }
    if !candidate.body_sha256.is_empty() {
        let Some(current) = row.current_body_hash else {
            return HashEvidenceUnavailable;
        };
        if current != candidate.body_sha256 {
            return RefreshWouldBeNeeded;
        }
    }
    // Legacy _account_readable permits unbound row; otherwise any exact
    // matching enabled account with read capability in the same owner's list.
    if !row.account_ref.is_empty() {
        let Some(accounts) = accounts else {
            return AccountEvidenceUnavailable;
        };
        if !accounts
            .iter()
            .any(|a| a.owner == expected_owner && a.id == row.account_ref && a.enabled && a.read)
        {
            return AccountUnreadable;
        }
    }
    LegacyChecksDidNotRefuse
}

/// Query constraints as ordinary comparison inputs, never a request proof.
pub struct CandidateQueryScope<'a> {
    pub owner: &'a str,
    pub source: Option<&'a str>,
    pub account_ref: Option<&'a str>,
    pub conversation_ids: &'a [&'a str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateContradiction {
    OwnerOrRowIdentity,
    Deleted,
    MessageIdentity,
    ConversationIdentity,
    OutsideConversationAllowList,
    WrongAccount,
    WrongSource,
    WrongDocumentKind,
    PhoneAlias,
    IndexedVersionMismatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateConsistencyAudit {
    Contradiction(CandidateContradiction),
    MissingMetadata,
    /// No contradiction among the supplied metadata. This is still NOT
    /// authorization, verified transport provenance or a live-row receipt.
    NoContradictionObserved,
}

// Exact source family predicates in legacy _message_scope/source_clause.
// SQLite LIKE uses ASCII-insensitive prefix comparison by default.
fn ascii_prefix(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}
fn source_matches(requested: &str, current: &str) -> bool {
    match requested {
        "mail" | "email" | "gmail" => {
            matches!(current, "mail" | "email" | "gmail")
                || ascii_prefix(current, "gmail:")
                || ascii_prefix(current, "email:")
        }
        "matrix" => current == "matrix" || ascii_prefix(current, "matrix:"),
        _ => current == requested,
    }
}

/// Separate conservative negative audit using only metadata actually present.
/// The legacy exact-text scope applies source, conversation and alias checks;
/// its semantic live row path did not independently apply them. A caller
/// must not treat a missing or merely non-contradictory candidate as a hit.
/// The body hash is the legacy indexed version; no unprovided version token
/// is invented and absent hash metadata is never considered a match here.
pub fn audit_candidate_consistency(
    scope: &CandidateQueryScope<'_>,
    candidate: &UntrustedQdrantCandidate,
    row: &LiveCandidateRowMetadata<'_>,
) -> CandidateConsistencyAudit {
    use CandidateConsistencyAudit::*;
    use CandidateContradiction::*;
    if scope.owner.is_empty()
        || sqlite_rowid(candidate) != Some(row.message_rowid)
        || row.message_rowid != row.document_message_rowid
        || row.message_owner != scope.owner
        || row.document_owner != scope.owner
        || row.conversation_owner != scope.owner
    {
        return Contradiction(OwnerOrRowIdentity);
    }
    if row.deleted {
        return Contradiction(Deleted);
    }
    let mut missing = false;
    if candidate.message_id.is_empty() || row.message_id.is_empty() {
        missing = true
    } else if candidate.message_id != row.message_id {
        return Contradiction(MessageIdentity);
    }
    if row.document_conversation_id != row.conversation_id {
        return Contradiction(ConversationIdentity);
    }
    if candidate.conversation_id.is_empty() || row.conversation_id.is_empty() {
        missing = true
    } else if candidate.conversation_id != row.conversation_id {
        return Contradiction(ConversationIdentity);
    }
    match row.message_conversation_id {
        Some(id) if id != row.conversation_id => return Contradiction(ConversationIdentity),
        None => missing = true,
        _ => {}
    }
    if !scope.conversation_ids.is_empty() && !scope.conversation_ids.contains(&row.conversation_id)
    {
        return Contradiction(OutsideConversationAllowList);
    }
    if scope
        .account_ref
        .is_some_and(|account| !account.is_empty() && account != row.account_ref)
    {
        return Contradiction(WrongAccount);
    }
    match (row.conversation_source, row.message_source) {
        (Some(c), Some(m)) if c != m => return Contradiction(WrongSource),
        (Some(_), Some(_)) => {}
        _ => missing = true,
    }
    if let Some(requested) = scope.source.filter(|s| !s.is_empty()) {
        match row.conversation_source {
            Some(current) if !source_matches(requested, current) => {
                return Contradiction(WrongSource)
            }
            None => missing = true,
            _ => {}
        }
    }
    match row.document_kind {
        Some(kind) if kind != "message" => return Contradiction(WrongDocumentKind),
        None => missing = true,
        _ => {}
    }
    match row.is_phone_alias {
        Some(true) => return Contradiction(PhoneAlias),
        None => missing = true,
        _ => {}
    }
    match row.current_body_hash {
        Some(current) if !candidate.body_sha256.is_empty() && current != candidate.body_sha256 => {
            return Contradiction(IndexedVersionMismatch)
        }
        Some(current) if !candidate.body_sha256.is_empty() && !current.is_empty() => {}
        _ => missing = true,
    }
    if missing {
        MissingMetadata
    } else {
        NoContradictionObserved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate() -> UntrustedQdrantCandidate {
        UntrustedQdrantCandidate {
            message_rowid: "7".into(),
            score: 0.6,
            message_id: "fictional-message".into(),
            conversation_id: "fictional-chat".into(),
            body_sha256: "fictional-version".into(),
        }
    }
    fn row() -> LiveCandidateRowMetadata<'static> {
        LiveCandidateRowMetadata {
            message_rowid: 7,
            document_message_rowid: 7,
            message_owner: "fictional-owner",
            document_owner: "fictional-owner",
            conversation_owner: "fictional-owner",
            document_conversation_id: "fictional-chat",
            conversation_id: "fictional-chat",
            message_id: "fictional-message",
            account_ref: "fictional-account",
            deleted: false,
            current_body_hash: Some("fictional-version"),
            message_conversation_id: Some("fictional-chat"),
            document_kind: Some("message"),
            conversation_source: Some("gmail:fixture"),
            message_source: Some("gmail:fixture"),
            is_phone_alias: Some(false),
        }
    }
    const SCOPE: CandidateQueryScope<'static> = CandidateQueryScope {
        owner: "fictional-owner",
        source: Some("mail"),
        account_ref: Some("fictional-account"),
        conversation_ids: &["fictional-chat"],
    };
    const READ: AccountReadMetadata<'static> = AccountReadMetadata {
        owner: "fictional-owner",
        id: "fictional-account",
        enabled: true,
        read: true,
    };

    #[test]
    fn exact_legacy_checks_and_conservative_audit_are_not_admission() {
        let candidate = candidate();
        let row = row();
        assert_eq!(
            legacy_live_row_decision(
                SCOPE.owner,
                SCOPE.account_ref,
                &candidate,
                Some(&row),
                Some(&[READ])
            ),
            LegacyLiveRowDecision::LegacyChecksDidNotRefuse
        );
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::NoContradictionObserved
        );
    }

    #[test]
    fn legacy_scope_then_version_then_account_precedence() {
        let candidate = candidate();
        let mut row = row();
        let decide = |row: &LiveCandidateRowMetadata<'_>| {
            legacy_live_row_decision(
                SCOPE.owner,
                SCOPE.account_ref,
                &candidate,
                Some(row),
                Some(&[]),
            )
        };
        row.current_body_hash = Some("fictional-new-version");
        row.deleted = true;
        assert_eq!(
            decide(&row),
            LegacyLiveRowDecision::MissingOrOutsideLegacyScope
        );
        row.deleted = false;
        row.document_owner = "fictional-foreign";
        assert_eq!(
            decide(&row),
            LegacyLiveRowDecision::MissingOrOutsideLegacyScope
        );
        row.document_owner = SCOPE.owner;
        assert_eq!(decide(&row), LegacyLiveRowDecision::RefreshWouldBeNeeded);
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(
                CandidateContradiction::IndexedVersionMismatch
            )
        );
        row.current_body_hash = None;
        assert_eq!(decide(&row), LegacyLiveRowDecision::HashEvidenceUnavailable);
        row.current_body_hash = Some("fictional-version");
        assert_eq!(decide(&row), LegacyLiveRowDecision::AccountUnreadable);
    }

    #[test]
    fn missing_hash_legacy_skips_but_audit_cannot_confirm_version() {
        let mut candidate = candidate();
        candidate.body_sha256.clear();
        let mut row = row();
        row.current_body_hash = None;
        row.account_ref = "";
        assert_eq!(
            legacy_live_row_decision(SCOPE.owner, None, &candidate, Some(&row), None),
            LegacyLiveRowDecision::LegacyChecksDidNotRefuse
        );
        let scope = CandidateQueryScope {
            account_ref: None,
            ..SCOPE
        };
        assert_eq!(
            audit_candidate_consistency(&scope, &candidate, &row),
            CandidateConsistencyAudit::MissingMetadata
        );
        candidate.message_rowid = "9223372036854775808123".into();
        assert_eq!(
            legacy_live_row_decision(SCOPE.owner, None, &candidate, Some(&row), None),
            LegacyLiveRowDecision::MissingOrOutsideLegacyScope
        );
    }

    #[test]
    fn legacy_ignores_payload_identity_but_audit_rejects_foreign_or_unscoped() {
        let mut candidate = candidate();
        let mut row = row();
        candidate.message_id = "other-message".into();
        assert_eq!(
            legacy_live_row_decision(
                SCOPE.owner,
                SCOPE.account_ref,
                &candidate,
                Some(&row),
                Some(&[READ])
            ),
            LegacyLiveRowDecision::LegacyChecksDidNotRefuse
        );
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::MessageIdentity)
        );
        candidate.message_id = row.message_id.into();
        candidate.conversation_id = "other-chat".into();
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::ConversationIdentity)
        );
        candidate.conversation_id = row.conversation_id.into();
        let scope = CandidateQueryScope {
            conversation_ids: &["other-chat"],
            ..SCOPE
        };
        assert_eq!(
            audit_candidate_consistency(&scope, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(
                CandidateContradiction::OutsideConversationAllowList
            )
        );
        row.conversation_source = Some("matrix");
        row.message_source = Some("matrix");
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::WrongSource)
        );
        row.conversation_source = Some("GMAIL:fixture");
        row.message_source = Some("GMAIL:fixture");
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::NoContradictionObserved
        );
        row.message_conversation_id = Some("other-chat");
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::ConversationIdentity)
        );
    }

    #[test]
    fn no_account_or_row_authority_can_be_minted_by_plain_metadata() {
        let candidate = candidate();
        let mut row = row();
        let foreign = AccountReadMetadata {
            owner: "fictional-foreign",
            ..READ
        };
        let revoked = AccountReadMetadata {
            read: false,
            ..READ
        };
        assert_eq!(
            legacy_live_row_decision(
                SCOPE.owner,
                None,
                &candidate,
                Some(&row),
                Some(&[foreign, revoked])
            ),
            LegacyLiveRowDecision::AccountUnreadable
        );
        assert_eq!(
            legacy_live_row_decision(SCOPE.owner, None, &candidate, Some(&row), None),
            LegacyLiveRowDecision::AccountEvidenceUnavailable
        );
        row.document_kind = Some("conversation");
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::WrongDocumentKind)
        );
        row.document_kind = Some("message");
        row.is_phone_alias = Some(true);
        assert_eq!(
            audit_candidate_consistency(&SCOPE, &candidate, &row),
            CandidateConsistencyAudit::Contradiction(CandidateContradiction::PhoneAlias)
        );
    }
}

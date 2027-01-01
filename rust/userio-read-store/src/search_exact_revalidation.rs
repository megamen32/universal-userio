//! Private exact live text revalidation. Never use stale candidate/index text.
//! Exact Python NFKC + full casefold normalizer remains a trusted adapter
//! boundary. Evidence must bind to the exact current stored message; missing
//! or stale evidence refuses without approximate output.
use crate::{search_final_rows::SearchFinalRow, AdmittedOwner};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExactRevalidationError {
    InvalidLiveRow,
    InvalidTerms,
    NormalizerRequired,
    EvidenceMismatch,
}

/// Private adapter input supplied only by the trusted exact normalizer, not
/// requests, providers or index. Correlation binds the fact, not its origin.
pub(crate) struct NormalizedLiveEvidence<'a> {
    pub(crate) owner: &'a str,
    pub(crate) document_id: i64,
    pub(crate) message_rowid: i64,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) body: &'a str,
    pub(crate) message_sender: &'a str,
    pub(crate) normalized_text: &'a str,
}
fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}
fn valid_terms(terms: &[&str]) -> bool {
    // Existing normalized query is clipped at 256 codepoints before split.
    // Repeated terms and partial last word are valid.
    !terms.is_empty()
        && terms.len() <= 256
        && terms
            .iter()
            .all(|t| !t.is_empty() && !t.chars().any(|c| python_space(c) || c == '\0'))
        && terms
            .iter()
            .try_fold(terms.len() - 1, |n, t| n.checked_add(t.chars().count()))
            .is_some_and(|n| (2..=256).contains(&n))
}
fn checked_sender<'a>(
    owner: &AdmittedOwner<'_>,
    row: &'a SearchFinalRow,
) -> Result<&'a str, ExactRevalidationError> {
    if row.admitted_owner != owner.user_id()
        || !row.body_present
        || !row.received_at.is_some_and(f64::is_finite)
    {
        return Err(ExactRevalidationError::InvalidLiveRow);
    }
    row.message_sender
        .as_deref()
        .ok_or(ExactRevalidationError::InvalidLiveRow)
}
/// Exact raw input in existing message index trigger: stored message body
/// plus one space and stored message sender, NOT the conversation sender.
pub(crate) fn exact_live_normalizer_input(
    owner: &AdmittedOwner<'_>,
    row: &SearchFinalRow,
) -> Result<String, ExactRevalidationError> {
    let sender = checked_sender(owner, row)?;
    Ok(format!("{} {}", row.body, sender))
}
/// Eligibility only, no JSON or route activation. Ok(false) means the live
/// exact text no longer satisfies every original condition.
pub(crate) fn exact_live_matches(
    owner: &AdmittedOwner<'_>,
    row: &SearchFinalRow,
    terms: &[&str],
    evidence: Option<NormalizedLiveEvidence<'_>>,
) -> Result<bool, ExactRevalidationError> {
    let sender = checked_sender(owner, row)?;
    if !valid_terms(terms) {
        return Err(ExactRevalidationError::InvalidTerms);
    }
    let fact = evidence.ok_or(ExactRevalidationError::NormalizerRequired)?;
    if fact.owner != owner.user_id()
        || fact.document_id != row.document_id
        || fact.message_rowid != row.message_rowid
        || fact.source != row.source
        || fact.account_ref != row.account_ref
        || fact.conversation_id != row.conversation_id
        || fact.message_id != row.message_id
        || fact.body != row.body
        || fact.message_sender != sender
    {
        return Err(ExactRevalidationError::EvidenceMismatch);
    }
    // Existing Python exact pass uses AND instr(normalized_text,?) > 0
    // for every original term, equivalent for valid UTF-8 normalized text.
    Ok(terms
        .iter()
        .all(|term| fact.normalized_text.contains(*term)))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    fn row(body: &str, sender: &str) -> SearchFinalRow {
        SearchFinalRow {
            admitted_owner: "fixture-owner".into(),
            document_id: 1,
            conversation_id: "fixture-room".into(),
            message_rowid: 10,
            message_id: "fixture-message".into(),
            body: body.into(),
            body_present: true,
            message_sender: Some(sender.into()),
            received_at: Some(12.5),
            source: "telegram".into(),
            sender: "conversation counterpart".into(),
            account_ref: "fiction-account".into(),
            peer_id: "fixture-peer".into(),
            conversation_kind: "direct".into(),
            direction: "incoming".into(),
            provider_thread_id: "".into(),
            provider_reply_to: "".into(),
            sender_name: "".into(),
            peer_username: "".into(),
            display_name: "Fixture".into(),
        }
    }
    fn evidence<'a>(r: &'a SearchFinalRow, normalized: &'a str) -> NormalizedLiveEvidence<'a> {
        NormalizedLiveEvidence {
            owner: &r.admitted_owner,
            document_id: r.document_id,
            message_rowid: r.message_rowid,
            source: &r.source,
            account_ref: &r.account_ref,
            conversation_id: &r.conversation_id,
            message_id: &r.message_id,
            body: &r.body,
            message_sender: r.message_sender.as_deref().unwrap(),
            normalized_text: normalized,
        }
    }
    #[test]
    fn exact_existing_python_normalization_and_exact_match_conditions() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_exact_revalidation.json"
        ))
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let r = row(
                case["body"].as_str().unwrap(),
                case["message_sender"].as_str().unwrap(),
            );
            let terms: Vec<_> = case["terms"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap())
                .collect();
            assert_eq!(
                exact_live_normalizer_input(&owner, &r).unwrap(),
                case["raw_input"].as_str().unwrap()
            );
            assert_eq!(
                exact_live_matches(
                    &owner,
                    &r,
                    &terms,
                    Some(evidence(&r, case["normalized"].as_str().unwrap()))
                ),
                Ok(case["matches"].as_bool().unwrap()),
                "{}",
                case["name"]
            );
        }
    }
    #[test]
    fn unavailable_stale_and_wrong_scope_facts_never_match() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("other-owner").unwrap();
        let r = row("new body", "author");
        assert_eq!(
            exact_live_matches(&owner, &r, &["new"], None),
            Err(ExactRevalidationError::NormalizerRequired)
        );
        let old = row("old body", "author");
        assert_eq!(
            exact_live_matches(
                &owner,
                &r,
                &["old"],
                Some(evidence(&old, "old body author"))
            ),
            Err(ExactRevalidationError::EvidenceMismatch)
        );
        let old_sender = row("new body", "former author");
        assert_eq!(
            exact_live_matches(
                &owner,
                &r,
                &["former"],
                Some(evidence(&old_sender, "new body former author"))
            ),
            Err(ExactRevalidationError::EvidenceMismatch)
        );
        for change in 0..7 {
            let mut fact = evidence(&r, "new body author");
            match change {
                0 => fact.owner = "other-owner",
                1 => fact.document_id = 99,
                2 => fact.message_rowid = 99,
                3 => fact.source = "vk",
                4 => fact.account_ref = "other-account",
                5 => fact.conversation_id = "other-room",
                _ => fact.message_id = "other-message",
            }
            assert_eq!(
                exact_live_matches(&owner, &r, &["new"], Some(fact)),
                Err(ExactRevalidationError::EvidenceMismatch)
            );
        }
        assert_eq!(
            exact_live_matches(
                &foreign,
                &r,
                &["new"],
                Some(evidence(&r, "new body author"))
            ),
            Err(ExactRevalidationError::InvalidLiveRow)
        );
        assert_eq!(
            exact_live_matches(
                &owner,
                &r,
                &["absent"],
                Some(evidence(&r, "new body author"))
            ),
            Ok(false)
        );
        for terms in [&[][..], &[""][..], &["a b"][..], &["x"][..]] {
            assert_eq!(
                exact_live_matches(&owner, &r, terms, Some(evidence(&r, "new body author"))),
                Err(ExactRevalidationError::InvalidTerms)
            );
        }
    }
    #[test]
    fn nonfinite_missing_timestamp_and_raw_null_refuse() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for ts in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ] {
            let mut r = row("body", "author");
            r.received_at = ts;
            assert_eq!(
                exact_live_matches(&owner, &r, &["body"], Some(evidence(&r, "body author"))),
                Err(ExactRevalidationError::InvalidLiveRow)
            );
        }
        let mut r = row("", "author");
        r.body_present = false;
        assert_eq!(
            exact_live_normalizer_input(&owner, &r),
            Err(ExactRevalidationError::InvalidLiveRow)
        );
        let mut r = row("body", "");
        r.message_sender = None;
        assert_eq!(
            exact_live_normalizer_input(&owner, &r),
            Err(ExactRevalidationError::InvalidLiveRow)
        );
    }
}

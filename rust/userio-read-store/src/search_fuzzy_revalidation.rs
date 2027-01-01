//! Private fuzzy final live-score revalidation. Same already admitted locator,
//! original normalized terms, current body+actual message sender and existing
//! compiled scorer. No SQL, row substitution, backfill, public result or grant.
//! A changed live text with the same nonzero distance preserves the selected
//! row's score/tie order, not original FTS candidate-window coverage.

use crate::{
    search_exact_revalidation::exact_live_normalizer_input,
    search_final_rows::{SearchFinalLocator, SearchFinalRow},
    AdmittedOwner,
};
use userio_core::{matches_ranked_fuzzy_distance, search_raw_normalize::normalize_search_text};

// Before normalizing current data, limit the same row-sized scorer resource.
// Expansion from normalization is bounded again by the shared core helper.
const MAX_LIVE_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FuzzyRevalidationError {
    InvalidLiveRow,
    LocatorMismatch,
    UnsupportedResource,
    ChangedOrUnsupportedScore,
}

/// Caller must provide the selected full locator from the admitted indexed
/// result. Never infer identity from text, fuzzy rank or a request parameter.
/// Refuse changed distance instead of silently rescore/re-sort a selected page.
pub(crate) fn revalidate_live_fuzzy_distance(
    owner: &AdmittedOwner<'_>,
    selected: &SearchFinalLocator<'_>,
    row: &SearchFinalRow,
    original_terms: &[&str],
    selected_distance: usize,
) -> Result<(), FuzzyRevalidationError> {
    if row.admitted_owner != owner.user_id()
        || !row.body_present
        || !row.received_at.is_some_and(f64::is_finite)
    {
        return Err(FuzzyRevalidationError::InvalidLiveRow);
    }
    let sender = row
        .message_sender
        .as_deref()
        .ok_or(FuzzyRevalidationError::InvalidLiveRow)?;
    if selected.document_id != row.document_id
        || selected.message_rowid != row.message_rowid
        || selected.source != row.source
        || selected.account_ref != row.account_ref
        || selected.conversation_id != row.conversation_id
        || selected.message_id != row.message_id
        || selected.source.is_empty()
        || selected.conversation_id.is_empty()
    {
        return Err(FuzzyRevalidationError::LocatorMismatch);
    }
    if row
        .body
        .len()
        .checked_add(sender.len())
        .and_then(|n| n.checked_add(1))
        .is_none_or(|n| n > MAX_LIVE_BYTES)
    {
        return Err(FuzzyRevalidationError::UnsupportedResource);
    }
    let raw = exact_live_normalizer_input(owner, row)
        .map_err(|_| FuzzyRevalidationError::InvalidLiveRow)?;
    let normalized = normalize_search_text(&raw);
    if normalized.len() > MAX_LIVE_BYTES {
        return Err(FuzzyRevalidationError::UnsupportedResource);
    }
    if !matches_ranked_fuzzy_distance(original_terms, &normalized, selected_distance) {
        return Err(FuzzyRevalidationError::ChangedOrUnsupportedScore);
    }
    Ok(())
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
            sender: "unrelated conversation sender".into(),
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

    fn selected() -> SearchFinalLocator<'static> {
        SearchFinalLocator {
            document_id: 1,
            conversation_id: "fixture-room",
            message_rowid: 10,
            message_id: "fixture-message",
            source: "telegram",
            account_ref: "fiction-account",
        }
    }

    #[test]
    fn actual_current_body_and_sender_keep_only_equal_legacy_distance() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/search_fuzzy_revalidation.json"
        ))
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases.as_array().unwrap() {
            let item = row(
                case["body"].as_str().unwrap(),
                case["message_sender"].as_str().unwrap(),
            );
            let terms: Vec<_> = case["terms"]
                .as_array()
                .unwrap()
                .iter()
                .map(|term| term.as_str().unwrap())
                .collect();
            let raw = exact_live_normalizer_input(&owner, &item).unwrap();
            assert_eq!(
                normalize_search_text(&raw),
                case["normalized"].as_str().unwrap()
            );
            let got = revalidate_live_fuzzy_distance(
                &owner,
                &selected(),
                &item,
                &terms,
                case["selected_distance"].as_u64().unwrap() as usize,
            );
            assert_eq!(
                got.is_ok(),
                case["expected"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn invalid_identity_time_and_resource_refuse_before_score() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign-owner").unwrap();
        let acceptable = row("alphanmu", "");
        let check =
            |owner: &AdmittedOwner<'_>, locator: &SearchFinalLocator<'_>, row: &SearchFinalRow| {
                revalidate_live_fuzzy_distance(owner, locator, row, &["alphanum"], 1)
            };
        assert!(check(&owner, &selected(), &acceptable).is_ok());
        assert_eq!(
            check(&foreign, &selected(), &acceptable),
            Err(FuzzyRevalidationError::InvalidLiveRow)
        );
        for locator in [
            SearchFinalLocator {
                document_id: 2,
                ..selected()
            },
            SearchFinalLocator {
                message_rowid: 11,
                ..selected()
            },
            SearchFinalLocator {
                source: "matrix",
                ..selected()
            },
            SearchFinalLocator {
                account_ref: "other",
                ..selected()
            },
            SearchFinalLocator {
                conversation_id: "other",
                ..selected()
            },
            SearchFinalLocator {
                message_id: "other",
                ..selected()
            },
        ] {
            assert_eq!(
                check(&owner, &locator, &acceptable),
                Err(FuzzyRevalidationError::LocatorMismatch)
            );
        }
        let mut malformed = row("alphanmu", "");
        for time in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ] {
            malformed.received_at = time;
            assert_eq!(
                check(&owner, &selected(), &malformed),
                Err(FuzzyRevalidationError::InvalidLiveRow)
            );
        }
        malformed.received_at = Some(12.5);
        malformed.body_present = false;
        assert_eq!(
            check(&owner, &selected(), &malformed),
            Err(FuzzyRevalidationError::InvalidLiveRow)
        );
        malformed.body_present = true;
        malformed.message_sender = None;
        assert_eq!(
            check(&owner, &selected(), &malformed),
            Err(FuzzyRevalidationError::InvalidLiveRow)
        );
        let oversized = row(&"x".repeat(MAX_LIVE_BYTES), "");
        assert_eq!(
            check(&owner, &selected(), &oversized),
            Err(FuzzyRevalidationError::UnsupportedResource)
        );
        for (terms, distance) in [
            (&["tiny"][..], 1),
            (&["alphanum"][..], 0),
            (&["alphanum"][..], 99),
        ] {
            assert_eq!(
                revalidate_live_fuzzy_distance(&owner, &selected(), &acceptable, terms, distance),
                Err(FuzzyRevalidationError::ChangedOrUnsupportedScore)
            );
        }
    }
}

use super::*;

const O: &str = "fictional-owner";
const A: &str = "fictional-account";
fn direct(account: Option<&'static str>) -> DirectKeyObservation<'static> {
    DirectKeyObservation {
        owner: O,
        id: "old",
        exact_key_matches: true,
        alias: Some(AliasObservation {
            owner: O,
            old_id: "old",
            canonical_id: Some("canonical"),
            canonical_target_exists: Some(true),
        }),
        canonical_account: Some(CanonicalAccountObservation {
            owner: O,
            id: "canonical",
            account_ref: account,
        }),
    }
}
fn fallback(account: &'static str) -> FirstFallbackObservation<'static> {
    FirstFallbackObservation {
        owner: O,
        joined_owner: O,
        id: "historical",
        joined_id: "historical",
        source: "phone",
        sender_matches: true,
        account_ref: account,
        alias: Some(AliasObservation {
            owner: O,
            old_id: "historical",
            canonical_id: Some("resolved"),
            canonical_target_exists: Some(true),
        }),
    }
}
fn selected(
    origin: SelectionOrigin,
    id: &'static str,
) -> Option<ObservedConversationCandidate<'static>> {
    Some(ObservedConversationCandidate { origin, id })
}

#[test]
fn direct_exact_or_unbound_account_takes_one_alias_without_fallback() {
    for account in [A, ""] {
        assert_eq!(
            select_phone_key_candidate(
                O,
                Some(A),
                Some(ObservedSelection::First(direct(Some(account)))),
                None
            )
            .unwrap(),
            selected(SelectionOrigin::Direct, "canonical")
        );
    }
    assert_eq!(
        select_phone_key_candidate(O, None, Some(ObservedSelection::First(direct(None))), None)
            .unwrap(),
        selected(SelectionOrigin::Direct, "canonical")
    );
}
#[test]
fn mismatched_direct_account_and_absence_take_actual_first_fallback() {
    for first in [
        ObservedSelection::First(direct(Some("other-account"))),
        ObservedSelection::Absent,
    ] {
        assert_eq!(
            select_phone_key_candidate(
                O,
                Some(A),
                Some(first),
                Some(ObservedSelection::First(fallback("")))
            )
            .unwrap(),
            selected(SelectionOrigin::HistoricalFallback, "resolved")
        );
    }
    assert_eq!(
        select_phone_key_candidate(
            O,
            Some(A),
            Some(ObservedSelection::Absent),
            Some(ObservedSelection::Absent)
        )
        .unwrap(),
        None
    );
    assert_eq!(
        select_phone_key_candidate(
            O,
            None,
            Some(ObservedSelection::Absent),
            Some(ObservedSelection::First(fallback("other-account")))
        )
        .unwrap(),
        selected(SelectionOrigin::HistoricalFallback, "resolved")
    );
}
#[test]
fn unavailable_direct_canonical_account_is_not_implicit_ownership() {
    assert_eq!(
        select_phone_key_candidate(
            O,
            Some(A),
            Some(ObservedSelection::First(direct(None))),
            None
        ),
        Err(PhoneKeyFactsError::UnverifiedCanonicalAccount)
    );
    assert_eq!(
        select_phone_key_candidate(
            O,
            Some(A),
            Some(ObservedSelection::First(DirectKeyObservation {
                canonical_account: None,
                ..direct(Some(A))
            })),
            None
        ),
        Err(PhoneKeyFactsError::MissingObservation)
    );
}
#[test]
fn foreign_key_alias_join_account_or_sender_refuses() {
    let good = direct(Some(A));
    assert!(select_phone_key_candidate(
        O,
        None,
        Some(ObservedSelection::First(DirectKeyObservation {
            alias: Some(AliasObservation {
                canonical_target_exists: Some(false),
                ..good.alias.unwrap()
            }),
            ..good
        })),
        None
    )
    .is_err());
    for row in [
        DirectKeyObservation {
            owner: "foreign",
            ..good
        },
        DirectKeyObservation {
            exact_key_matches: false,
            ..good
        },
        DirectKeyObservation {
            alias: Some(AliasObservation {
                owner: "foreign",
                ..good.alias.unwrap()
            }),
            ..good
        },
        DirectKeyObservation {
            canonical_account: Some(CanonicalAccountObservation {
                id: "unrelated",
                ..good.canonical_account.unwrap()
            }),
            ..good
        },
    ] {
        assert!(
            select_phone_key_candidate(O, Some(A), Some(ObservedSelection::First(row)), None)
                .is_err()
        );
    }
    let good = fallback(A);
    for row in [
        FirstFallbackObservation {
            owner: "foreign",
            ..good
        },
        FirstFallbackObservation {
            joined_owner: "foreign",
            ..good
        },
        FirstFallbackObservation {
            joined_id: "unrelated",
            ..good
        },
        FirstFallbackObservation {
            source: "other",
            ..good
        },
        FirstFallbackObservation {
            sender_matches: false,
            ..good
        },
        FirstFallbackObservation {
            account_ref: "unrelated",
            ..good
        },
        FirstFallbackObservation {
            alias: None,
            ..good
        },
    ] {
        assert!(select_phone_key_candidate(
            O,
            Some(A),
            Some(ObservedSelection::Absent),
            Some(ObservedSelection::First(row))
        )
        .is_err());
    }
    assert!(select_phone_key_candidate(O, Some(A), None, None).is_err());
    assert!(select_phone_key_candidate(O, Some(A), Some(ObservedSelection::Absent), None).is_err());
}

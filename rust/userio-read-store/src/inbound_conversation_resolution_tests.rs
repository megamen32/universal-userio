use super::*;

fn scope(
    source: &'static str,
    account: &'static str,
    peer_present: bool,
) -> ResolutionScope<'static> {
    ResolutionScope {
        owner: "fictional-owner",
        source,
        account_ref: account,
        peer_present,
    }
}
fn obs(
    scope: ResolutionScope<'static>,
    kind: LookupKind,
    outcome: ObservedLookup<'static>,
) -> Option<ResolutionObservation<'static>> {
    Some(ResolutionObservation {
        scope,
        kind,
        exact_selector_matches: true,
        outcome,
    })
}
fn absent(
    scope: ResolutionScope<'static>,
    kind: LookupKind,
) -> Option<ResolutionObservation<'static>> {
    obs(scope, kind, ObservedLookup::Absent)
}
fn existing(id: &'static str, origin: LookupKind) -> ResolutionCandidate<'static> {
    ResolutionCandidate::Existing { id, origin }
}

#[test]
fn first_existing_primary_wins_without_later_observations() {
    for s in [
        scope("gmail", "", false),
        scope("phone", "fictional-account", false),
        scope("local", "", false),
    ] {
        assert_eq!(
            resolve_inbound_candidate(
                s,
                obs(s, LookupKind::PrimaryKey, ObservedLookup::Found("primary")),
                None,
                None
            )
            .unwrap(),
            existing("primary", LookupKind::PrimaryKey)
        );
    }
}
#[test]
fn normalized_email_family_consults_only_email_alias_after_absence() {
    for source in [
        "mail",
        "email",
        "gmail",
        "gmail:fictional",
        "email:fictional",
        " \u{1c}GMAIL:fictional ",
    ] {
        let s = scope(source, "fictional-account", false);
        assert_eq!(
            resolve_inbound_candidate(
                s,
                absent(s, LookupKind::PrimaryKey),
                obs(
                    s,
                    LookupKind::EmailAddressAlias,
                    ObservedLookup::Found("alias")
                ),
                None
            )
            .unwrap(),
            existing("alias", LookupKind::EmailAddressAlias)
        );
        assert_eq!(
            resolve_inbound_candidate(
                s,
                absent(s, LookupKind::PrimaryKey),
                absent(s, LookupKind::EmailAddressAlias),
                None
            )
            .unwrap(),
            ResolutionCandidate::RequiresNewCandidate
        );
        assert!(
            resolve_inbound_candidate(s, absent(s, LookupKind::PrimaryKey), None, None).is_err()
        );
    }
}
#[test]
fn old_phone_fallback_requires_exact_source_account_and_missing_peer() {
    let s = scope("phone", "fictional-account", false);
    assert_eq!(
        resolve_inbound_candidate(
            s,
            absent(s, LookupKind::PrimaryKey),
            None,
            obs(s, LookupKind::OldPhoneKey, ObservedLookup::Found("old-key"))
        )
        .unwrap(),
        existing("old-key", LookupKind::OldPhoneKey)
    );
    assert_eq!(
        resolve_inbound_candidate(
            s,
            absent(s, LookupKind::PrimaryKey),
            None,
            absent(s, LookupKind::OldPhoneKey)
        )
        .unwrap(),
        ResolutionCandidate::RequiresNewCandidate
    );
    assert!(resolve_inbound_candidate(s, absent(s, LookupKind::PrimaryKey), None, None).is_err());
    for s in [
        scope("phone", "", false),
        scope("phone", "fictional-account", true),
        scope("PHONE", "fictional-account", false),
        scope("local", "", false),
    ] {
        assert_eq!(
            resolve_inbound_candidate(s, absent(s, LookupKind::PrimaryKey), None, None).unwrap(),
            ResolutionCandidate::RequiresNewCandidate
        );
    }
}
#[test]
fn missing_foreign_mismatched_and_malformed_receipts_refuse() {
    let s = scope("gmail", "fictional-account", false);
    let primary = absent(s, LookupKind::PrimaryKey).unwrap();
    let alias = obs(
        s,
        LookupKind::EmailAddressAlias,
        ObservedLookup::Found("alias"),
    );
    assert!(resolve_inbound_candidate(s, None, alias, None).is_err());
    for bad in [
        ResolutionObservation {
            scope: ResolutionScope {
                owner: "foreign",
                ..s
            },
            ..primary
        },
        ResolutionObservation {
            scope: ResolutionScope {
                source: "other",
                ..s
            },
            ..primary
        },
        ResolutionObservation {
            scope: ResolutionScope {
                account_ref: "other",
                ..s
            },
            ..primary
        },
        ResolutionObservation {
            scope: ResolutionScope {
                peer_present: true,
                ..s
            },
            ..primary
        },
        ResolutionObservation {
            exact_selector_matches: false,
            ..primary
        },
        ResolutionObservation {
            kind: LookupKind::EmailAddressAlias,
            ..primary
        },
        ResolutionObservation {
            outcome: ObservedLookup::Found(""),
            ..primary
        },
    ] {
        assert!(resolve_inbound_candidate(s, Some(bad), alias, None).is_err());
    }
}

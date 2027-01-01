use super::*;
const URI: &str = "https://fixture.invalid/callback";
fn client(method: AuthMethod) -> VerifiedClient<'static> {
    VerifiedClient {
        id: "fictional-client",
        method,
        registered_redirects: &[URI],
    }
}
fn request<'a>(client: &'a VerifiedClient<'a>, verifier: VerifierPresence) -> ExchangeRequest<'a> {
    ExchangeRequest {
        client: ClientObservation::Verified(client),
        redirect_uri: URI,
        code_present: true,
        verifier,
    }
}
fn row<'a>(
    lookup: &'a LookupRequired<'a>,
    challenge: StoredChallengePresence,
) -> MatchedCodeRow<'a> {
    MatchedCodeRow {
        lookup,
        owner_id: "fictional-owner",
        client_id: "fictional-client",
        redirect_uri: URI,
        scope: "userio",
        used: false,
        expires_at: 101.0,
        challenge,
    }
}
fn proof<'a>(
    lookup: &'a LookupRequired<'a>,
    row: &'a MatchedCodeRow<'a>,
    comparison: Comparison,
) -> ProofObservation<'a> {
    ProofObservation {
        lookup,
        row,
        comparison,
    }
}
#[test]
fn legacy_client_redirect_and_verifier_presence_precede_code_lookup() {
    let public = client(AuthMethod::PublicNone);
    let req = request(&public, VerifierPresence::Absent);
    assert!(matches!(
        plan_lookup(&req, 100.0),
        Err(Refusal::VerifierRequired)
    ));
    let req = request(&public, VerifierPresence::Present);
    assert!(plan_lookup(&req, 100.0).is_ok());
    let unavailable = ExchangeRequest {
        client: ClientObservation::Unavailable,
        ..request(&public, VerifierPresence::Present)
    };
    assert!(matches!(
        plan_lookup(&unavailable, 100.0),
        Err(Refusal::Unavailable)
    ));
    for req in [
        ExchangeRequest {
            client: ClientObservation::Denied,
            ..request(&public, VerifierPresence::Present)
        },
        ExchangeRequest {
            redirect_uri: "https://fixture.invalid/callback/",
            ..request(&public, VerifierPresence::Present)
        },
        ExchangeRequest {
            code_present: false,
            ..request(&public, VerifierPresence::Present)
        },
    ] {
        assert!(plan_lookup(&req, 100.0).is_err());
    }
    for method in [AuthMethod::ConfidentialBasic, AuthMethod::ConfidentialPost] {
        let confidential = client(method);
        let req = request(&confidential, VerifierPresence::Absent);
        let lookup = plan_lookup(&req, 100.0).unwrap();
        let row = row(&lookup, StoredChallengePresence::NoneOrEmpty);
        assert!(plan_consumption(
            &lookup,
            CodeLookup::Matched(&row),
            Some(proof(&lookup, &row, Comparison::Matched))
        )
        .is_ok());
    }
}
#[test]
fn strict_bound_current_row_and_exact_proof_then_one_commit() {
    let public = client(AuthMethod::PublicNone);
    let req = request(&public, VerifierPresence::Present);
    let lookup = plan_lookup(&req, 100.0).unwrap();
    let row = row(&lookup, StoredChallengePresence::Nonempty);
    let other_lookup = plan_lookup(&req, 100.0).unwrap();
    let other_row = super::tests::row(&lookup, StoredChallengePresence::Nonempty);
    assert!(matches!(
        plan_consumption(&lookup, CodeLookup::NoMatch, None),
        Err(Refusal::InvalidGrant)
    ));
    assert!(matches!(
        plan_consumption(&lookup, CodeLookup::Unavailable, None),
        Err(Refusal::Unavailable)
    ));
    assert!(matches!(
        plan_consumption(
            &lookup,
            CodeLookup::Matched(&row),
            Some(proof(&lookup, &row, Comparison::Mismatch))
        ),
        Err(Refusal::InvalidGrant)
    ));
    assert!(matches!(
        plan_consumption(
            &lookup,
            CodeLookup::Matched(&row),
            Some(proof(&lookup, &row, Comparison::Unavailable))
        ),
        Err(Refusal::Unavailable)
    ));
    assert!(matches!(
        plan_consumption(
            &lookup,
            CodeLookup::Matched(&row),
            Some(proof(&other_lookup, &row, Comparison::Matched))
        ),
        Err(Refusal::Unavailable)
    ));
    assert!(matches!(
        plan_consumption(
            &lookup,
            CodeLookup::Matched(&row),
            Some(proof(&lookup, &other_row, Comparison::Matched))
        ),
        Err(Refusal::Unavailable)
    ));
    for (candidate, reason) in [
        (
            MatchedCodeRow {
                used: true,
                ..super::tests::row(&lookup, StoredChallengePresence::Nonempty)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedCodeRow {
                expires_at: 100.0,
                ..super::tests::row(&lookup, StoredChallengePresence::Nonempty)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedCodeRow {
                client_id: "other-client",
                ..super::tests::row(&lookup, StoredChallengePresence::Nonempty)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedCodeRow {
                redirect_uri: "https://other.invalid",
                ..super::tests::row(&lookup, StoredChallengePresence::Nonempty)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedCodeRow {
                challenge: StoredChallengePresence::NoneOrEmpty,
                ..super::tests::row(&lookup, StoredChallengePresence::Nonempty)
            },
            Refusal::InvalidGrant,
        ),
    ] {
        assert!(
            matches!(plan_consumption(&lookup,CodeLookup::Matched(&candidate),Some(proof(&lookup,&candidate,Comparison::Matched))),Err(r) if r==reason)
        );
    }
    let plan = plan_consumption(
        &lookup,
        CodeLookup::Matched(&row),
        Some(proof(&lookup, &row, Comparison::Matched)),
    )
    .unwrap();
    let other_plan = plan_consumption(
        &lookup,
        CodeLookup::Matched(&row),
        Some(proof(&lookup, &row, Comparison::Matched)),
    )
    .unwrap();
    assert_eq!(
        status(
            &plan,
            ConsumeObservation::Committed {
                plan: &other_plan,
                rows: 1
            }
        ),
        Status::Unavailable
    );
    assert_eq!(plan.row.owner_id, "fictional-owner");
    assert_eq!(plan.lookup.client.id, "fictional-client");
    assert_eq!(
        status(&plan, ConsumeObservation::NotAttempted),
        Status::ConsumeRequired
    );
    assert_eq!(
        status(&plan, ConsumeObservation::LostRace),
        Status::InvalidGrant
    );
    assert_eq!(
        status(&plan, ConsumeObservation::Unavailable),
        Status::Unavailable
    );
    assert_eq!(
        status(
            &plan,
            ConsumeObservation::Committed {
                plan: &plan,
                rows: 1
            }
        ),
        Status::ExactCodeConsumed
    );
    assert_eq!(
        status(
            &plan,
            ConsumeObservation::Committed {
                plan: &plan,
                rows: 0
            }
        ),
        Status::InvalidGrant
    );
    assert_eq!(
        status(
            &plan,
            ConsumeObservation::Committed {
                plan: &plan,
                rows: 2
            }
        ),
        Status::Unavailable
    );
}

use super::*;

const CHALLENGE: &str = "7w_YNF9DSfIdPf_pRjSq646_kPr-2-o9NAl16JGghdM";

fn prepared() -> PreparedTicketLookup {
    prepare_ticket_lookup(&"t".repeat(40), &"v".repeat(43), AUDIENCE).unwrap()
}

fn row<'a>(db: &'a Connection, prepared: &PreparedTicketLookup) -> VerifiedTicketRow<'a> {
    VerifiedTicketRow {
        connection: db,
        ticket_digest: *prepared.ticket_digest(),
        audience: AUDIENCE,
        user_id: "fictional-user",
        code_challenge: CHALLENGE,
        source_token_id: None,
        expires_at: 101.0,
    }
}

fn proof(prepared: &PreparedTicketLookup) -> PkceObservation<'_> {
    verify_pkce_proof(prepared, CHALLENGE)
}

#[test]
fn exact_shape_and_standard_digest_without_any_lookup() {
    assert_eq!(
        prepared().verifier_digest(),
        &[
            0xef, 0x0f, 0xd8, 0x34, 0x5f, 0x43, 0x49, 0xf2, 0x1d, 0x3d, 0xff, 0xe9, 0x46, 0x34,
            0xaa, 0xeb, 0x8e, 0xbf, 0x90, 0xfa, 0xfe, 0xdb, 0xea, 0x3d, 0x34, 0x09, 0x75, 0xe8,
            0x91, 0xa0, 0x85, 0xd3
        ]
    );
    for (ticket, verifier) in [
        ("t".repeat(39), "v".repeat(43)),
        ("t".repeat(129), "v".repeat(43)),
        ("t".repeat(40), "v".repeat(42)),
        ("t".repeat(40), "v".repeat(129)),
        ("t".repeat(40), format!("{}é", "v".repeat(42))),
        (format!("{}!", "t".repeat(40)), "v".repeat(43)),
    ] {
        assert!(matches!(
            prepare_ticket_lookup(&ticket, &verifier, AUDIENCE),
            Err(TicketRefusal::InvalidOrExpiredTicket)
        ));
    }
    assert!(matches!(
        prepare_ticket_lookup(&"t".repeat(40), &"v".repeat(43), "https://other.invalid"),
        Err(TicketRefusal::AudienceNotAllowed)
    ));
}

#[test]
fn matching_verified_facts_only_require_a_transaction_never_authorize() {
    let db = Connection::open_in_memory().unwrap();
    let prepared = prepared();
    let result = plan_ticket_consumption(
        &db,
        &prepared,
        TicketLookupObservation::Verified(row(&db, &prepared)),
        proof(&prepared),
        100.0,
    )
    .unwrap();
    // Only the exact row is retained as a plan; no consumed receipt, user
    // principal, session or write occurs in this source-only layer.
    assert_eq!(result.row.user_id, "fictional-user");
    assert_eq!(result.row.expires_at, 101.0);
    assert_eq!(result.row.ticket_digest, *prepared.ticket_digest());
}

#[test]
fn unavailable_missing_mismatch_expiry_and_foreign_row_refuse() {
    let db = Connection::open_in_memory().unwrap();
    let other = Connection::open_in_memory().unwrap();
    let foreign_request = prepared();
    let prepared = prepared();
    for (observation, proof, now, reason) in [
        (
            TicketLookupObservation::NoMatch,
            proof(&prepared),
            100.0,
            TicketRefusal::InvalidOrExpiredTicket,
        ),
        (
            TicketLookupObservation::Unavailable,
            proof(&prepared),
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(row(&db, &prepared)),
            PkceObservation::Mismatch,
            100.0,
            TicketRefusal::InvalidOrExpiredTicket,
        ),
        (
            TicketLookupObservation::Verified(row(&db, &prepared)),
            PkceObservation::Unavailable,
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(row(&db, &prepared)),
            proof(&prepared),
            101.0,
            TicketRefusal::InvalidOrExpiredTicket,
        ),
        (
            TicketLookupObservation::Verified(row(&db, &prepared)),
            proof(&prepared),
            f64::NAN,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(row(&other, &prepared)),
            proof(&prepared),
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(VerifiedTicketRow {
                ticket_digest: [0; 32],
                ..row(&db, &prepared)
            }),
            proof(&prepared),
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(VerifiedTicketRow {
                expires_at: f64::INFINITY,
                ..row(&db, &prepared)
            }),
            proof(&prepared),
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(row(&db, &prepared)),
            proof(&foreign_request),
            100.0,
            TicketRefusal::Unavailable,
        ),
        (
            TicketLookupObservation::Verified(VerifiedTicketRow {
                code_challenge: "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
                ..row(&db, &prepared)
            }),
            proof(&prepared),
            100.0,
            TicketRefusal::Unavailable,
        ),
    ] {
        assert!(
            matches!(plan_ticket_consumption(&db, &prepared, observation, proof, now), Err(actual) if actual == reason)
        );
    }
}

#[test]
fn maintained_proof_matches_exact_unpadded_vector_only() {
    let candidate = prepared();
    assert!(matches!(
        verify_pkce_proof(&candidate, CHALLENGE),
        PkceObservation::Verified(_)
    ));
    let wrong_first = format!("x{}", &CHALLENGE[1..]);
    let wrong_last = format!("{}x", &CHALLENGE[..42]);
    for wrong in [&wrong_first, &wrong_last] {
        assert!(matches!(
            verify_pkce_proof(&candidate, wrong),
            PkceObservation::Mismatch
        ));
    }
    for invalid in [
        format!("{CHALLENGE}="),
        CHALLENGE[..42].to_owned(),
        format!("{}é", &CHALLENGE[..42]),
    ] {
        assert!(matches!(
            verify_pkce_proof(&candidate, &invalid),
            PkceObservation::Unavailable
        ));
    }
    let different = prepare_ticket_lookup(&"t".repeat(40), &"w".repeat(43), AUDIENCE).unwrap();
    assert!(matches!(
        verify_pkce_proof(&different, CHALLENGE),
        PkceObservation::Mismatch
    ));
}

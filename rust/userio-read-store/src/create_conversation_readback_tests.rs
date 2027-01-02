use super::*;
use crate::{
    create_conversation_key_candidate::{prepare_create_key, CreateConversationLexemes},
    AdmittedOwner,
};

fn lex(
    source: &'static str,
    account: &'static str,
    peer: &'static str,
) -> CreateConversationLexemes<'static> {
    CreateConversationLexemes {
        source,
        sender: "Fictional-Marker",
        sender_folded: "fictional-marker",
        account_ref: account,
        peer_id: peer,
    }
}
fn candidate<'a>(
    key: &'a str,
    source: &'a str,
    account: &'a str,
    peer: &'a str,
) -> CandidateIdObservation<'a> {
    CandidateIdObservation {
        owner: "fictional-owner",
        key,
        source,
        account_ref: account,
        peer_id: peer,
        id: "fictional-id",
    }
}
fn row<'a>(key: &'a str, source: &'a str) -> ConversationRowObservation<'a> {
    ConversationRowObservation {
        owner: "fictional-owner",
        id: "fictional-id",
        key,
        source,
        account_ref: "old-account",
        peer_id: "old-peer",
        conversation_kind: "unknown",
        route_label: "old-label",
    }
}

#[test]
fn observed_same_key_id_is_not_claimed_insert_success() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared = prepare_create_key(&owner, lex("local", "", "")).unwrap();
    let c = candidate(prepared.key(), "local", "", "");
    let r = Some(ObservedReadback::Found(row(prepared.key(), "local")));
    assert_eq!(
        prepared.readback_candidate(c, r, r, "unknown", None),
        Ok(ReadbackCandidate::ObservedIdentity {
            telegram_proposal: None
        })
    );
}
#[test]
fn missing_and_duplicate_collision_are_distinct_from_unavailable() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared = prepare_create_key(&owner, lex("local", "", "")).unwrap();
    let c = candidate(prepared.key(), "local", "", "");
    let good = row(prepared.key(), "local");
    let present = Some(ObservedReadback::Found(good));
    assert_eq!(
        prepared.readback_candidate(c, None, present, "unknown", None),
        Err(ReadbackFactsError::MissingObservation)
    );
    assert_eq!(
        prepared.readback_candidate(c, Some(ObservedReadback::Absent), present, "unknown", None),
        Ok(ReadbackCandidate::KnownAbsent {
            by_key: true,
            by_id: false
        })
    );
    assert_eq!(
        prepared.readback_candidate(
            c,
            present,
            Some(ObservedReadback::Found(ConversationRowObservation {
                key: "other-key",
                ..good
            })),
            "unknown",
            None
        ),
        Ok(ReadbackCandidate::ObservedMismatch)
    );
    assert_eq!(
        prepared.readback_candidate(
            c,
            Some(ObservedReadback::Found(ConversationRowObservation {
                id: "different-id",
                ..good
            })),
            present,
            "unknown",
            None
        ),
        Ok(ReadbackCandidate::ObservedMismatch)
    );
    assert_eq!(
        prepared.readback_candidate(
            c,
            present,
            Some(ObservedReadback::Found(ConversationRowObservation {
                owner: "foreign",
                ..good
            })),
            "unknown",
            None
        ),
        Err(ReadbackFactsError::IncoherentObservation)
    );
    assert_eq!(
        prepared.readback_candidate(
            CandidateIdObservation {
                owner: "foreign",
                ..c
            },
            present,
            present,
            "unknown",
            None
        ),
        Err(ReadbackFactsError::IncoherentObservation)
    );
}
#[test]
fn telegram_metadata_is_only_proposed_after_exact_observed_row() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared = prepare_create_key(
        &owner,
        lex("telegram", "telegram:fictional", "fictional-peer"),
    )
    .unwrap();
    let c = candidate(
        prepared.key(),
        "telegram",
        "telegram:fictional",
        "fictional-peer",
    );
    let r = Some(ObservedReadback::Found(row(prepared.key(), "telegram")));
    assert_eq!(
        prepared.readback_candidate(c, r, r, "direct", None),
        Ok(ReadbackCandidate::ObservedIdentity {
            telegram_proposal: Some(TelegramMetadataProposal {
                owner: "fictional-owner",
                id: "fictional-id",
                account_ref: "telegram:fictional",
                peer_id: "fictional-peer",
                conversation_kind: "direct",
                route_label: "telegram"
            })
        })
    );
    let wrong = Some(ObservedReadback::Found(row(prepared.key(), "other")));
    assert_eq!(
        prepared.readback_candidate(c, wrong, wrong, "direct", None),
        Ok(ReadbackCandidate::ObservedMismatch)
    );
}
#[test]
fn incomplete_telegram_account_or_peer_has_no_update_proposal() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    for (account, peer) in [("", "fictional-peer"), ("telegram:fictional", "")] {
        let prepared = prepare_create_key(&owner, lex("telegram", account, peer)).unwrap();
        let c = candidate(prepared.key(), "telegram", account, peer);
        let r = Some(ObservedReadback::Found(row(prepared.key(), "telegram")));
        assert_eq!(
            prepared.readback_candidate(c, r, r, "direct", None),
            Ok(ReadbackCandidate::ObservedIdentity {
                telegram_proposal: None
            })
        );
    }
}

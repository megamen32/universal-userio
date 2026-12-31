use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-kind-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn facts<'a>(
    source: &'a str,
    peer_id: &'a str,
    sender: &'a str,
    kind: &'a str,
) -> ConversationKindFacts<'a> {
    ConversationKindFacts {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
        source,
        peer_id,
        sender,
        conversation_kind: kind,
    }
}
fn proposed(decision: KindProposalDecision<'_>, kind: ProposedLegacyKind) {
    let KindProposalDecision::Proposed(proposal) = decision else {
        panic!("expected blocked kind proposal")
    };
    assert_eq!(proposal.owner_id, "fixture-owner");
    assert_eq!(proposal.conversation_id, "fixture-chat");
    assert_eq!(proposal.expected_kind, "unknown");
    assert!(proposal.proposed_kind == kind);
    assert!(matches!(
        proposal.blocked,
        [
            KindProposalBlocker::MissingVerifiedWriterOwner,
            KindProposalBlocker::MissingCompleteWriterSnapshot,
            KindProposalBlocker::MissingPolicyEligibilityProof
        ]
    ));
}

#[test]
fn exact_telegram_glob_is_not_an_identity_or_policy_proof() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    proposed(
        propose_legacy_conversation_kind(
            &observed,
            &facts("telegram", "1fictional", "sender", "unknown"),
        ),
        ProposedLegacyKind::Direct,
    );
    for peer in ["-fictional", "１fictional", "", "fictional"] {
        assert!(matches!(
            propose_legacy_conversation_kind(
                &observed,
                &facts("telegram", peer, "sender", "unknown")
            ),
            KindProposalDecision::NoChange
        ));
    }
}

#[test]
fn exact_in_and_ascii_like_semantics_not_unicode_folding() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    for source in [
        "mail",
        "email",
        "gmail",
        "sms",
        "phone",
        "chatgpt",
        "max",
        "GMAIL:fixture",
        "CHATGPT:fixture",
    ] {
        proposed(
            propose_legacy_conversation_kind(&observed, &facts(source, "", "sender", "unknown")),
            ProposedLegacyKind::Direct,
        );
    }
    for source in ["GMAIL", "Other", "Telegram", "Whatsapp"] {
        assert!(matches!(
            propose_legacy_conversation_kind(
                &observed,
                &facts(source, "1fictional", "fixture@g.us", "unknown")
            ),
            KindProposalDecision::NoChange
        ));
    }
    proposed(
        propose_legacy_conversation_kind(
            &observed,
            &facts("whatsapp", "", "fixture@G.US", "unknown"),
        ),
        ProposedLegacyKind::Group,
    );
    for sender in ["fixture@S.WHATSAPP.NET", "fixture@LID"] {
        proposed(
            propose_legacy_conversation_kind(&observed, &facts("whatsapp", "", sender, "unknown")),
            ProposedLegacyKind::Direct,
        );
    }
    assert!(matches!(
        propose_legacy_conversation_kind(
            &observed,
            &facts("whatsapp", "", "fixture@g.us.suffix", "unknown")
        ),
        KindProposalDecision::NoChange
    ));
}

#[test]
fn retained_owner_boundary_and_known_kind_never_reclassified() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut foreign = facts("mail", "", "sender", "unknown");
    foreign.owner_id = "foreign-owner";
    assert!(matches!(
        propose_legacy_conversation_kind(&observed, &foreign),
        KindProposalDecision::OwnerMismatch
    ));
    for kind in ["direct", "group", "channel", "telegram_bot", "other"] {
        assert!(matches!(
            propose_legacy_conversation_kind(
                &observed,
                &facts("telegram", "1fictional", "sender", kind)
            ),
            KindProposalDecision::NoChange
        ));
    }
    assert!(matches!(
        propose_legacy_conversation_kind(&observed, &facts("gmail:bad\0", "", "sender", "unknown")),
        KindProposalDecision::MalformedMetadata
    ));
}

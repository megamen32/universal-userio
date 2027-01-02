use super::*;

fn lex(
    source: &'static str,
    sender: &'static str,
    folded: &'static str,
    account: &'static str,
    peer: &'static str,
) -> CreateConversationLexemes<'static> {
    CreateConversationLexemes {
        source,
        sender,
        sender_folded: folded,
        account_ref: account,
        peer_id: peer,
    }
}

#[test]
fn telegram_dashboard_uses_any_nonempty_peer_and_untrimmed_account_peer() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    for (account, peer, expected) in [
        (
            "telegram:fictional",
            "non-numeric-peer",
            "telegram:telegram:fictional:non-numeric-peer",
        ),
        (
            " telegram:fictional ",
            " peer ",
            "telegram: telegram:fictional : peer ",
        ),
        ("", "non-numeric-peer", "telegram:Sender"),
        ("telegram:fictional", "", "telegram:Sender"),
    ] {
        let candidate =
            prepare_create_key(&owner, lex("telegram", "Sender", "sender", account, peer)).unwrap();
        assert_eq!(candidate.key(), expected);
    }
}
#[test]
fn exact_dashboard_mail_aliases_not_general_peer_logic() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    for source in ["mail", "email", "gmail", "gmail:fictional"] {
        assert_eq!(
            prepare_create_key(
                &owner,
                lex(
                    source,
                    "Fictional-Marker",
                    "fictional-marker",
                    "unused",
                    "unused"
                )
            )
            .unwrap()
            .key(),
            "email:fictional-marker"
        );
    }
    for (source, expected) in [
        ("email:fictional", "email:fictional:Fictional-Marker"),
        ("MAIL", "MAIL:Fictional-Marker"),
        ("max", "max:Fictional-Marker"),
    ] {
        assert_eq!(
            prepare_create_key(
                &owner,
                lex(
                    source,
                    "Fictional-Marker",
                    "fictional-marker",
                    "unused",
                    "unused"
                )
            )
            .unwrap()
            .key(),
            expected
        );
    }
}
#[test]
fn verified_observation_selects_existing_or_requires_new_without_id_creation() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared =
        prepare_create_key(&owner, lex("local", "Sender", "sender", "account", "peer")).unwrap();
    let observation = CreateKeyObservation {
        owner: "fictional-owner",
        source: "local",
        account_ref: "account",
        peer_id: "peer",
        key: "local:Sender",
        existing: ObservedExistingConversation::Found("fictional-existing"),
    };
    assert_eq!(
        prepared.select_candidate(Some(observation)),
        Ok(CreateKeyCandidate::Existing("fictional-existing"))
    );
    assert_eq!(
        prepared.select_candidate(Some(CreateKeyObservation {
            existing: ObservedExistingConversation::Absent,
            ..observation
        })),
        Ok(CreateKeyCandidate::RequiresNewCandidate)
    );
    assert_eq!(
        prepared.select_candidate(None),
        Err(CreateKeyError::MissingObservation)
    );
    for changed in [
        CreateKeyObservation {
            owner: "foreign",
            ..observation
        },
        CreateKeyObservation {
            source: "other",
            ..observation
        },
        CreateKeyObservation {
            account_ref: "other",
            ..observation
        },
        CreateKeyObservation {
            peer_id: "other",
            ..observation
        },
        CreateKeyObservation {
            key: "different-key",
            ..observation
        },
        CreateKeyObservation {
            existing: ObservedExistingConversation::Found(""),
            ..observation
        },
    ] {
        assert!(prepared.select_candidate(Some(changed)).is_err());
    }
}
#[test]
fn required_normalized_source_and_sender() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    for pair in [
        ("", "sender"),
        ("local", ""),
        (" local", "sender"),
        ("local", "sender "),
    ] {
        assert!(prepare_create_key(&owner, lex(pair.0, pair.1, "sender", "", "")).is_err());
    }
}

use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/conversation_key_read.sql"))
        .unwrap();
    ReadStore { connection }
}

fn peer<'a>(
    source: &'a str,
    account: &'a str,
    peer_id: &'a str,
    sender: &'a str,
    folded: &'a str,
) -> PeerLexemes<'a> {
    PeerLexemes {
        source,
        account_ref: account,
        peer_id,
        sender,
        sender_folded: folded,
        telegram_numeric_peer: peer_id == "101",
        native_sms: false,
    }
}
fn lookup(store: &ReadStore, owner: &str, peer: PeerLexemes<'_>) -> Option<String> {
    let owner = AdmittedOwner::from_admission(owner).unwrap();
    store
        .ordinary_conversation_id_for_peer_key(&owner, peer)
        .unwrap()
}

#[test]
fn exact_normalized_key_and_same_owner_alias_hop() {
    let store = fixture();
    let p = peer(
        "telegram",
        "telegram:fictional-a",
        "101",
        "fictional-peer",
        "fictional-peer",
    );
    assert_eq!(
        lookup(&store, "fictional-a", p).as_deref(),
        Some("canonical")
    );
    assert_eq!(
        lookup(&store, "fictional-b", p).as_deref(),
        Some("foreign-canonical")
    );
    assert_eq!(lookup(&store, "fictional-missing", p), None);
    assert_eq!(
        lookup(
            &store,
            "fictional-a",
            PeerLexemes {
                account_ref: "telegram:fictional-b",
                ..p
            }
        )
        .as_deref(),
        Some("second")
    );
    assert_eq!(
        lookup(
            &store,
            "fictional-a",
            PeerLexemes {
                account_ref: "telegram:absent",
                ..p
            }
        ),
        None
    );
}

#[test]
fn mail_keys_share_legacy_alias_without_stored_account_filter() {
    let store = fixture();
    let mail = peer(
        "gmail:fictional-link",
        "different-mail-account",
        "",
        "FICTIONAL",
        "fictional",
    );
    assert_eq!(
        lookup(&store, "fictional-a", mail).as_deref(),
        Some("mail-shared")
    );
    assert_eq!(
        lookup(
            &store,
            "fictional-a",
            PeerLexemes {
                source: "email",
                ..mail
            }
        )
        .as_deref(),
        Some("mail-shared")
    );
    assert_eq!(
        lookup(
            &store,
            "fictional-a",
            PeerLexemes {
                source: "email:fictional-link",
                ..mail
            }
        )
        .as_deref(),
        Some("imap-private")
    );
}

#[test]
fn alias_is_one_hop_metadata_only_and_foreign_alias_never_used() {
    let store = fixture();
    let p = peer("local", "", "", "plain", "plain");
    assert_eq!(lookup(&store, "fictional-a", p).as_deref(), Some("plain"));
    assert_eq!(
        lookup(
            &store,
            "fictional-a",
            PeerLexemes {
                sender: "dangling",
                sender_folded: "dangling",
                ..p
            }
        )
        .as_deref(),
        Some("missing-target")
    );
}

#[test]
fn phone_unsupported_before_any_query_and_storage_errors_propagate() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    assert!(matches!(
        store.ordinary_conversation_id_for_peer_key(
            &owner,
            peer("phone", "", "", "fictional-call", "fictional-call")
        ),
        Err(ConversationKeyReadError::UnsupportedPhone)
    ));
    assert!(matches!(
        store
            .ordinary_conversation_id_for_peer_key(&owner, peer("local", "", "", "plain", "plain")),
        Err(ConversationKeyReadError::Storage(_))
    ));
}

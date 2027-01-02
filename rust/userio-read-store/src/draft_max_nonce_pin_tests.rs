use super::*;
use serde_json::{json, Value};

fn database() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
         CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,status TEXT,delivery_evidence_json TEXT,PRIMARY KEY(user_id,id));
         INSERT INTO conversations VALUES('a','chat','max','account','42'),('b','chat','max','account','42');
         INSERT INTO drafts VALUES('a','draft','chat','sending','{\"existing\":1}'),('b','draft','chat','sending','{\"foreign\":true}');"
    ).unwrap();
    c
}

fn evidence(c: &Connection, user: &str) -> Value {
    let raw: String = c
        .query_row(
            "SELECT delivery_evidence_json FROM drafts WHERE user_id=?1 AND id='draft'",
            [user],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn pins_first_exact_nonce_and_refuses_conflict() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let b = AdmittedOwner::from_admission("b").unwrap();
    let expected = json!({"existing":1,"native_claim":{"version":1,"source":"max","account_ref":"account","peer_id":"42","native_id":"0123"}});
    pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "0123").unwrap();
    assert_eq!(evidence(&c, "a"), expected);
    assert_eq!(evidence(&c, "b"), json!({"foreign":true}));
    pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "0123").unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::Conflict)
    ));
    assert_eq!(evidence(&c, "a"), expected);
    pin_max_nonce(&mut c, &b, "draft", "max", "account", "42", "456").unwrap();
    assert_eq!(evidence(&c, "b")["native_claim"]["native_id"], "456");
    assert_eq!(evidence(&c, "a"), expected);
}

#[test]
fn refuses_non_sending_wrong_source_peer_account_and_malformed_evidence() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let missing = AdmittedOwner::from_admission("missing").unwrap();
    for (source, account, peer, id) in [
        ("matrix", "account", "42", "123"),
        ("max", "", "42", "123"),
        ("max", "account", "", "123"),
        ("max", "account", "42", ""),
        ("max", "account", "42", "１２"),
        ("max", "account", "42", "-12"),
    ] {
        assert!(matches!(
            pin_max_nonce(&mut c, &a, "draft", source, account, peer, id),
            Err(PinMaxNonceError::InvalidIdentity)
        ));
    }
    for (owner, account, peer) in [
        (&missing, "account", "42"),
        (&a, "other", "42"),
        (&a, "account", "43"),
    ] {
        assert!(matches!(
            pin_max_nonce(&mut c, owner, "draft", "max", account, peer, "123"),
            Err(PinMaxNonceError::ChangedClaim)
        ));
    }
    c.execute("UPDATE drafts SET status='approved' WHERE user_id='a'", [])
        .unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::ChangedClaim)
    ));
    c.execute(
        "UPDATE drafts SET status='sending',delivery_evidence_json='[]' WHERE user_id='a'",
        [],
    )
    .unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::InvalidEvidence)
    ));
    assert_eq!(evidence(&c, "a"), json!([]));
    c.execute(
        "UPDATE drafts SET delivery_evidence_json='not-json' WHERE user_id='a'",
        [],
    )
    .unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::InvalidEvidence)
    ));
    c.execute("UPDATE drafts SET delivery_evidence_json='{\"native_claim\":null,\"existing\":1}' WHERE user_id='a'",[]).unwrap();
    pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123").unwrap();
    assert_eq!(evidence(&c, "a")["native_claim"]["native_id"], "123");
}

#[test]
fn suppressed_or_replaced_update_cannot_return_success() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    c.execute_batch("CREATE TRIGGER suppress BEFORE UPDATE OF delivery_evidence_json ON drafts WHEN NEW.user_id='a' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::ChangedClaim)
    ));
    assert_eq!(evidence(&c, "a"), json!({"existing":1}));
    c.execute_batch("DROP TRIGGER suppress; CREATE TRIGGER replace_evidence AFTER UPDATE OF delivery_evidence_json ON drafts WHEN NEW.user_id='a' BEGIN UPDATE drafts SET delivery_evidence_json='{}' WHERE user_id='a'; END;").unwrap();
    assert!(matches!(
        pin_max_nonce(&mut c, &a, "draft", "max", "account", "42", "123"),
        Err(PinMaxNonceError::ChangedClaim)
    ));
    assert_eq!(evidence(&c, "a"), json!({"existing":1}));
}

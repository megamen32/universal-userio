use super::*;
use serde_json::{json, Value};

fn database() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
         CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,status TEXT,body TEXT,delivery_attempt_generation INTEGER,delivery_evidence_json TEXT,PRIMARY KEY(user_id,id));
         INSERT INTO conversations VALUES('a','chat','whatsapp','account','peer'),('b','chat','whatsapp','account','peer');
         INSERT INTO drafts VALUES('a','draft','chat','sending','hello',2,'{\"other\":1}'),('b','draft','chat','sending','hello',2,'{\"foreign\":true}');"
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
fn pins_original_attempt_and_preserves_owner_evidence_on_replay() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello").unwrap();
    let value = json!({"other":1,"whatsapp_connector_claim":{"version":1,"attempt_id":"draft:2","account_ref":"account","peer_id":"peer","body_sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824","generation":2}});
    assert_eq!(evidence(&c, "a"), value);
    assert_eq!(evidence(&c, "b"), json!({"foreign":true}));
    pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello").unwrap();
    assert_eq!(evidence(&c, "a"), value);
}

#[test]
fn refuses_foreign_changed_claim_and_existing_conflict() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let absent = AdmittedOwner::from_admission("absent").unwrap();
    for (owner, account, peer, generation, body) in [
        (&absent, "account", "peer", 2, "hello"),
        (&a, "other", "peer", 2, "hello"),
        (&a, "account", "other", 2, "hello"),
        (&a, "account", "peer", 1, "hello"),
        (&a, "account", "peer", 2, "changed"),
    ] {
        assert!(matches!(
            pin_whatsapp_connector_attempt(&mut c, owner, "draft", account, peer, generation, body),
            Err(WhatsappPinError::ChangedClaim)
        ));
    }
    assert_eq!(evidence(&c, "a"), json!({"other":1}));
    c.execute("UPDATE drafts SET status='approved' WHERE user_id='a'", [])
        .unwrap();
    assert!(matches!(
        pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello"),
        Err(WhatsappPinError::ChangedClaim)
    ));
    c.execute("UPDATE drafts SET status='sending' WHERE user_id='a'", [])
        .unwrap();
    c.execute(
        "UPDATE conversations SET source='max' WHERE user_id='a'",
        [],
    )
    .unwrap();
    assert!(matches!(
        pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello"),
        Err(WhatsappPinError::ChangedClaim)
    ));
    c.execute(
        "UPDATE conversations SET source='whatsapp' WHERE user_id='a'",
        [],
    )
    .unwrap();
    for invalid in [
        "[]",
        "{\"whatsapp_connector_claim\":null}",
        "{\"whatsapp_connector_claim\":{\"version\":1}}",
    ] {
        c.execute(
            "UPDATE drafts SET delivery_evidence_json=?1 WHERE user_id='a'",
            [invalid],
        )
        .unwrap();
        assert!(
            pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello")
                .is_err()
        );
        assert_eq!(
            evidence(&c, "a"),
            serde_json::from_str::<Value>(invalid).unwrap()
        );
    }
}

#[test]
fn suppressed_or_replaced_update_cannot_return_a_pin() {
    let mut c = database();
    let a = AdmittedOwner::from_admission("a").unwrap();
    c.execute_batch("CREATE TRIGGER suppress BEFORE UPDATE OF delivery_evidence_json ON drafts WHEN NEW.user_id='a' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(matches!(
        pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello"),
        Err(WhatsappPinError::ChangedClaim)
    ));
    assert_eq!(evidence(&c, "a"), json!({"other":1}));
    c.execute_batch("DROP TRIGGER suppress; CREATE TRIGGER replace_evidence AFTER UPDATE OF delivery_evidence_json ON drafts WHEN NEW.user_id='a' BEGIN UPDATE drafts SET delivery_evidence_json='{}' WHERE user_id='a'; END;").unwrap();
    assert!(matches!(
        pin_whatsapp_connector_attempt(&mut c, &a, "draft", "account", "peer", 2, "hello"),
        Err(WhatsappPinError::ChangedClaim)
    ));
    assert_eq!(evidence(&c, "a"), json!({"other":1}));
}

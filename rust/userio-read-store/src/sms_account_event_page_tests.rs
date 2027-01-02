use super::*;
use rusqlite::Connection;
use serde_json::json;

fn projection(row: &SmsAccountEventRow) -> Result<Value, SmsAccountEventError> {
    Ok(json!({"message_id":row.message_id,"conversation_id":row.conversation_id,"text":row.body}))
}

#[test]
fn actual_legacy_sms_feed_head_filter_and_cursor_fixture() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/sms_account_events.sql"))
        .unwrap();
    let tx = db.transaction().unwrap();
    let original_changes = tx.total_changes();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/sms_account_events.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let account = case["account"].as_str().unwrap();
        let after = case["after"].as_i64();
        let limit = case["limit"].as_u64().unwrap() as usize;
        assert_eq!(
            sms_account_events(&tx, &owner, account, after, limit, projection).unwrap(),
            case["expected"],
            "{account} {after:?} {limit}"
        );
    }
    for (account, after, limit) in [
        ("sms-disabled", Some(0), 1),
        ("sms-no-read", Some(0), 1),
        ("missing-account", Some(0), 1),
        ("non-sms", Some(0), 1),
        ("sms-alpha", Some(-1), 1),
        ("sms-alpha", Some(0), 0),
        ("sms-alpha", Some(0), 101),
    ] {
        assert!(
            sms_account_events(&tx, &owner, account, after, limit, projection).is_err(),
            "{account}"
        );
    }
    let linked = AdmittedOwner::from_admission("link_fixture").unwrap();
    assert!(sms_account_events(&tx, &linked, "sms-alpha", Some(0), 1, projection).is_err());
    let other = AdmittedOwner::from_admission("fixture-other").unwrap();
    let foreign = sms_account_events(&tx, &other, "sms-alpha", Some(0), 100, projection).unwrap();
    assert_eq!(foreign["events"].as_array().unwrap().len(), 1);
    assert_eq!(foreign["events"][0]["message"]["message_id"], "f");
    assert_eq!(foreign["head"], 6);
    assert_eq!(tx.total_changes(), original_changes);
    tx.rollback().unwrap();
    // All reads use one snapshot; the caller owns transaction lifetime.
}

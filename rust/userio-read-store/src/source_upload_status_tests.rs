use super::*;
use rusqlite::Connection;

const SCHEMA: &str = "CREATE TABLE messenger_uploads (
  user_id TEXT NOT NULL,id TEXT NOT NULL,request_id TEXT NOT NULL,
  binding TEXT NOT NULL,metadata TEXT NOT NULL,hash TEXT NOT NULL,
  data BLOB,expires_at REAL NOT NULL,action_id TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(user_id,id),UNIQUE(user_id,request_id))";

#[test]
fn actual_legacy_upload_status_uses_owned_marker_and_integrity_without_writes() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/source_upload_status.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let db = Connection::open_in_memory().unwrap();
        if let Some(row) = case["row"].as_object() {
            db.execute_batch(SCHEMA).unwrap();
            db.execute(
                "INSERT INTO messenger_uploads VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![
                    row["user_id"].as_str().unwrap(),
                    row["id"].as_str().unwrap(),
                    row["request_id"].as_str().unwrap(),
                    row["binding"].as_str().unwrap(),
                    row["metadata"].as_str().unwrap(),
                    row["hash"].as_str().unwrap(),
                    row["data"].as_str().map(str::as_bytes),
                    row["expires_at"].as_f64().unwrap(),
                    row["action_id"].as_str().unwrap()
                ],
            )
            .unwrap();
        }
        db.execute_batch("PRAGMA query_only=ON").unwrap();
        let before = db.total_changes();
        let tx = db.unchecked_transaction().unwrap();
        let input = &case["scope"];
        let scope = SourceUploadScope {
            account_ref: input["account_ref"].as_str().unwrap(),
            conversation_id: input["conversation_id"].as_str().unwrap(),
            source_message_id: input["source_message_id"].as_str().unwrap(),
        };
        let result = read_status_in_snapshot(
            &tx,
            "fictional-owner",
            &scope,
            case["request_id"].as_str().unwrap(),
            case["now"].as_f64().unwrap(),
        );
        let reply = match result {
            Ok(body) => json!({"status":200,"body":body}),
            Err(UploadStatusError::Refused(reason)) => {
                json!({"status":409,"body":{"error":reason}})
            }
            Err(other) => panic!("unexpected unavailable for {}: {other:?}", case["name"]),
        };
        assert_eq!(reply, case["expected"], "{}", case["name"]);
        assert!(!reply.to_string().contains("fixture file contents"));
        assert!(!reply.to_string().contains("fixture-source-hash"));
        tx.commit().unwrap();
        assert_eq!(db.total_changes(), before, "{}", case["name"]);
    }
}

#[test]
fn missing_table_is_absent_but_counterfeit_view_refused() {
    let db = Connection::open_in_memory().unwrap();
    let scope = SourceUploadScope {
        account_ref: "fixture-account",
        conversation_id: "fixture-chat",
        source_message_id: "fixture-source",
    };
    let tx = db.unchecked_transaction().unwrap();
    assert_eq!(
        read_status_in_snapshot(&tx, "fictional-owner", &scope, "fixture-request-0001", 1.)
            .unwrap(),
        json!({"state":"absent"})
    );
    tx.commit().unwrap();
    db.execute_batch("CREATE VIEW messenger_uploads AS SELECT 1 AS marker")
        .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(matches!(
        read_status_in_snapshot(&tx, "fictional-owner", &scope, "fixture-request-0001", 1.),
        Err(UploadStatusError::Unavailable)
    ));
}

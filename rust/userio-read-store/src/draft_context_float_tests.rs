//! Synthetic parity cases from the exact cached locked formatter probe.
use super::*;

#[test]
fn ordinary_timestamp_bytes_unique_or_explicitly_unavailable() {
    let rows: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_context_float_values.json"
    ))
    .unwrap();
    for row in rows.as_array().unwrap() {
        let v = f64::from_bits(u64::from_str_radix(row["bits"].as_str().unwrap(), 16).unwrap());
        assert_eq!(
            context_time(v).is_ok(),
            row["supported"].as_bool().unwrap(),
            "{}",
            row["bits"]
        );
        if row["supported"] == true {
            assert_eq!(
                serde_json::to_string(&v).unwrap(),
                row["python"].as_str().unwrap(),
                "{}",
                row["bits"]
            );
        }
    }
}

#[test]
fn ordinary_saved_context_hash_matches_observed_legacy_snapshot() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: true,
    };
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_context_float_snapshot.json"
    ))
    .unwrap();
    let fixture = Fixture::new_detail().unwrap();
    fixture.db.execute_batch("INSERT INTO messages VALUES ('fictional-owner','telegram','anchor','chat','текст anchor 🧪','incoming',1234567890.123456,NULL,NULL),('fictional-owner','telegram','latest','chat','latest','incoming',1700000000.0,NULL,NULL),('foreign','telegram','foreign','chat','foreign text','incoming',500.0,NULL,NULL);").unwrap();
    fixture
        .db
        .execute(
            "INSERT INTO draft_context_snapshots VALUES ('fictional-owner','draft','chat',?)",
            params![expected["current"]["saved"].to_string()],
        )
        .unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let current = fixture.read_detail(&detail, &draft).unwrap();
    assert_eq!(current["reply_to"], expected["current"]["reply_to"]);
    assert_eq!(current["context_status"], "current");
}

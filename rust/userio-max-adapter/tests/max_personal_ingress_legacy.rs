use serde_json::Value;
use userio_max_adapter::{
    max_session::ObservedPersonalPeer, max_wire::WireValue as V,
    personal_ingress::project_personal_ingress,
};
fn wire(v: &Value) -> V {
    match v {
        Value::Null => V::Nil,
        Value::Bool(b) => V::Bool(*b),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                V::Integer(v.into())
            } else if let Some(v) = n.as_u64() {
                V::Integer(v.into())
            } else {
                V::Float(n.as_f64().unwrap())
            }
        }
        Value::String(s) => V::Text(s.clone()),
        Value::Array(a) => V::Array(a.iter().map(wire).collect()),
        Value::Object(o) => V::Map(
            o.iter()
                .map(|(k, v)| (V::Text(k.clone()), wire(v)))
                .collect(),
        ),
    }
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/max_personal_ingress_legacy.json")).unwrap()
}
fn observed(case: &Value) -> ObservedPersonalPeer {
    ObservedPersonalPeer {
        peer_id: case["peer"].as_i64().unwrap(),
        raw_chat: wire(&case["chat"]),
        raw_rows: case["raw_rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(wire)
            .collect(),
        prior_cursor: case["prior"].as_str().map(str::to_owned),
        candidate_cursor: case["candidate"].as_i64(),
        reached: true,
    }
}
#[test]
fn actual_legacy_personal_max_normalized_rows_keep_raw_id_cid_and_body() {
    let fixture = fixture();
    for (name, case) in fixture.as_object().unwrap() {
        let page = project_personal_ingress(&observed(case), "max:77", "77").unwrap();
        assert_eq!(page.peer_id, case["peer"].as_i64().unwrap());
        assert_eq!(page.candidate_cursor, case["candidate"].as_i64());
        assert_eq!(page.raw_count, case["raw_rows"].as_array().unwrap().len());
        assert_eq!(page.skipped, if name == "skipped" { 1 } else { 0 });
        let expected = case["accepted"].as_array().unwrap();
        assert_eq!(page.rows.len(), expected.len());
        for (row, want) in page.rows.iter().zip(expected) {
            assert_eq!(row.message_id, want["message_id"].as_str().unwrap());
            assert_eq!(row.sender, want["sender"].as_str().unwrap());
            assert_eq!(row.body, want["body"].as_str().unwrap());
            assert_eq!(row.received_at, want["received_at"].as_f64().unwrap());
            assert_eq!(
                row.edited_at.unwrap_or(0.0),
                want["edited_at"].as_f64().unwrap()
            );
            assert_eq!(row.direction, want["direction"].as_str().unwrap());
            assert_eq!(page.kind, want["conversation_kind"].as_str().unwrap());
            assert_eq!(page.title, want["conversation_title"].as_str().unwrap());
            assert_eq!(
                row.provider_reply_to,
                want["provider_reply_to"].as_str().unwrap()
            );
            assert_eq!(
                row.attachments_present,
                want["attachments_present"].as_bool().unwrap()
            );
            let already = case["stored"]
                .as_array()
                .unwrap()
                .iter()
                .any(|id| id.as_str() == Some(row.message_id.as_str()));
            assert_eq!(
                row.reconciliation_required || already,
                want["reconciliation"].as_bool().unwrap()
            );
            if row.native_message_id == 9223372036854775808 {
                assert_eq!(row.client_cid, Some(12345));
            }
        }
    }
}
#[test]
fn foreign_peer_duplicate_cid_and_false_candidate_refuse() {
    let fixture = fixture();
    let case = &fixture["current"];
    let mut raw = observed(case);
    raw.peer_id = 9;
    assert!(project_personal_ingress(&raw, "max:77", "77").is_err());
    let mut raw = observed(case);
    raw.candidate_cursor = Some(9999);
    assert!(project_personal_ingress(&raw, "max:77", "77").is_err());
    let mut raw = observed(case);
    if let V::Map(entries) = &mut raw.raw_rows[0] {
        entries.push((V::Text("cid".into()), V::Integer(9999)));
    }
    assert!(project_personal_ingress(&raw, "max:77", "77").is_err());
}

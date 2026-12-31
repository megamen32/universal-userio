use super::*;
use serde_json::{json, Value};

fn scalar(value: &Value) -> Scalar {
    match value {
        Value::Bool(v) => Scalar::Bool(*v),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                Scalar::Int(i128::from(v))
            } else if let Some(v) = n.as_u64() {
                Scalar::Int(i128::from(v))
            } else {
                Scalar::Float(n.as_f64().unwrap())
            }
        }
        _ => Scalar::Other,
    }
}

#[test]
fn actual_legacy_numeric_metadata_projection() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/vk_ingestion_metadata.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mode = if case["mode"] == "personal" {
            VkMode::Personal
        } else {
            VkMode::Community {
                group_id: case["group_id"].as_i64().unwrap(),
            }
        };
        let row = &case["row"];
        let result = project(
            mode,
            case["peer_id"].as_i64().unwrap(),
            case["peer_type"].as_str().unwrap(),
            RowMetadata {
                id: scalar(&row["id"]),
                date: scalar(&row["date"]),
                out: scalar(&row["out"]),
                author: scalar(&row["from_id"]),
            },
            scalar(&case["in_read"]),
        );
        let got=result.map_or(Value::Null,|metadata|json!({
            "direction":match metadata.direction{Direction::Incoming=>"incoming",Direction::Outgoing=>"outgoing"},
            "provider_read":metadata.provider_read,
            "conversation_kind":match metadata.kind{PeerKind::Direct=>"direct",PeerKind::Group=>"group",PeerKind::Unknown=>"unknown"}
        }));
        assert_eq!(got, case["expected"], "{case}");
    }
}

fn lexeme(value: &Value) -> SenderLexeme<'_> {
    match scalar(value) {
        Scalar::Int(value) => SenderLexeme::Int(value),
        _ => value
            .as_str()
            .map_or(SenderLexeme::Other, SenderLexeme::Text),
    }
}

#[test]
fn actual_legacy_timestamp_and_sender_envelope_reference() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/vk_ingestion_envelope.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mode = if case["mode"] == "personal" {
            VkMode::Personal
        } else {
            VkMode::Community { group_id: 42 }
        };
        let row = &case["row"];
        let result = project_envelope(
            mode,
            case["peer_id"].as_i64().unwrap(),
            scalar(&row["id"]),
            scalar(&row["date"]),
            scalar(&row["update_time"]),
            lexeme(&row["from_id"]),
            case["title"].as_str().unwrap(),
        )
        .unwrap();
        let got = result.map_or(Value::Null, |metadata| {
            json!({
                "sender":metadata.sender,"sender_name":metadata.sender_name,
                "received_at":metadata.received_at,"edited_at":metadata.edited_at
            })
        });
        assert_eq!(got, case["expected"], "{case}");
    }
}

#[test]
fn nonfinite_timestamp_is_not_an_ordinary_envelope() {
    assert_eq!(
        project_envelope(
            VkMode::Personal,
            1,
            Scalar::Int(1),
            Scalar::Int(9),
            Scalar::Float(f64::NAN),
            SenderLexeme::Other,
            "fixture"
        ),
        Err(UnverifiedTimestamp)
    );
}

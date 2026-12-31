//! Pure provider-response shape and ranking only. The legacy Qdrant request
//! filters by owner and optional conversation, but its response does not prove
//! that filter or the selected namespace was respected. These candidates are
//! UNTRUSTED hints, not admitted messages or a verified provider response.
//! A future actual transport receipt and same-owner live-row/body-hash check
//! are mandatory before emitting any candidate.
use crate::semantic_embedding_response::{falsey, response_index};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QdrantSearchError {
    Http(u16),
    InvalidResponse,
}

impl QdrantSearchError {
    pub fn reason(&self) -> String {
        match self {
            Self::Http(status) => format!("qdrant http {status}"),
            Self::InvalidResponse => "invalid qdrant search response".to_owned(),
        }
    }
}

/// Candidate identity metadata from an unverified response. No owner, source
/// or namespace authority is derived from these values, even if payload
/// contains fields of those names. Decimal row IDs preserve Python int
/// equality; a later SQLite binding must validate the database integer range.
#[derive(Clone, Debug, PartialEq)]
pub struct UntrustedQdrantCandidate {
    pub message_rowid: String,
    pub score: f64,
    pub message_id: String,
    pub conversation_id: String,
    pub body_sha256: String,
}

fn identity(value: Option<&Value>) -> Result<String, QdrantSearchError> {
    match value {
        None => Ok(String::new()),
        Some(value) if falsey(value) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        // Legacy str() accepts arbitrary truthy JSON objects as strings.
        // Such values are not source-generated identity metadata; do not
        // approximate Python container/float repr or make a malformed
        // identity appear valid.
        _ => Err(QdrantSearchError::InvalidResponse),
    }
}

/// Legacy candidate reduction: reject invalid response/item/score, skip
/// invalid message_rowid, retain the first position for each row and replace
/// only on a strictly higher score, then stable descending score sort.
/// No owner/namespace labels or request acceptance are inferred here.
pub fn reduce_untrusted_qdrant_search_response(
    http_status: u16,
    result: &Value,
) -> Result<Vec<UntrustedQdrantCandidate>, QdrantSearchError> {
    use QdrantSearchError::InvalidResponse;
    if http_status != 200 {
        return Err(QdrantSearchError::Http(http_status));
    }
    let object = result.as_object().ok_or(InvalidResponse)?;
    if object.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(InvalidResponse);
    }
    let candidates = object
        .get("result")
        .and_then(Value::as_array)
        .ok_or(InvalidResponse)?;
    let mut positions = BTreeMap::<String, usize>::new();
    let mut hits = Vec::<UntrustedQdrantCandidate>::new();
    for item in candidates {
        let item = item.as_object().ok_or(InvalidResponse)?;
        let payload = item
            .get("payload")
            .and_then(Value::as_object)
            .ok_or(InvalidResponse)?;
        let score = item
            .get("score")
            .and_then(Value::as_f64)
            .filter(|score| score.is_finite())
            .ok_or(InvalidResponse)?;
        let Some(rowid) = payload.get("message_rowid") else {
            continue;
        };
        let Ok(rowid) = response_index(Some(rowid)) else {
            continue;
        };
        let rowid = rowid.canonical_decimal();
        let position = positions.get(&rowid).copied();
        if position.is_some_and(|position| score <= hits[position].score) {
            continue;
        }
        let candidate = UntrustedQdrantCandidate {
            message_rowid: rowid.clone(),
            score,
            message_id: identity(payload.get("message_id"))?,
            conversation_id: identity(payload.get("conversation_id"))?,
            body_sha256: identity(payload.get("body_sha256"))?,
        };
        if let Some(position) = position {
            hits[position] = candidate;
        } else {
            positions.insert(rowid, hits.len());
            hits.push(candidate);
        }
    }
    // finite scores, including signed zero, compare like Python numbers.
    hits.sort_by(|left, right| right.score.partial_cmp(&left.score).expect("finite scores"));
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stable_first_position_with_best_score_and_python_integer_equivalence() {
        let response = json!({"status":"ok","result":[
            {"score":0.1,"payload":{"message_rowid":"٠_٢","message_id":"old"}},
            {"score":0.9,"payload":{"message_rowid":3,"message_id":"second"}},
            {"score":0.9,"payload":{"message_rowid":2.7,"message_id":"best","conversation_id":"c","body_sha256":"fictional"}},
            {"score":0.9,"payload":{"message_rowid":2,"message_id":"equal"}},
            {"score":-0.1,"payload":{"message_rowid":true}},
            {"score":0.0,"payload":{"message_rowid":"922337203685477580812345"}}
        ]});
        let hits = reduce_untrusted_qdrant_search_response(200, &response).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| h.message_rowid.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "922337203685477580812345", "1"]
        );
        assert_eq!(
            (&hits[0].message_id[..], &hits[0].body_sha256[..]),
            ("best", "fictional")
        );
    }

    #[test]
    fn bad_rowid_skips_and_missing_or_falsey_identity_is_empty() {
        let response = json!({"status":"ok","result":[
            {"score":1,"payload":{}},
            {"score":1,"payload":{"message_rowid":null}},
            {"score":1,"payload":{"message_rowid":"bad"}},
            {"score":1,"payload":{"message_rowid":4,"message_id":null,"conversation_id":false,"body_sha256":0}},
            {"score":1,"payload":{"message_rowid":5,"message_id":[],"body_sha256":{}}}
        ]});
        let hits = reduce_untrusted_qdrant_search_response(200, &response).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.message_id.is_empty()
            && h.conversation_id.is_empty()
            && h.body_sha256.is_empty()));
    }

    #[test]
    fn malformed_shape_or_score_aborts_even_if_rowid_invalid() {
        for response in [
            json!(null),
            json!({"status":"error","result":[]}),
            json!({"status":"ok","result":{}}),
            json!({"status":"ok","result":[null]}),
            json!({"status":"ok","result":[{"payload":[],"score":1}]}),
            json!({"status":"ok","result":[{"payload":{},"score":true}]}),
            json!({"status":"ok","result":[{"payload":{},"score":"0.3"}]}),
            json!({"status":"ok","result":[{"payload":{}}]}),
        ] {
            assert_eq!(
                reduce_untrusted_qdrant_search_response(200, &response),
                Err(QdrantSearchError::InvalidResponse)
            );
        }
        assert_eq!(
            reduce_untrusted_qdrant_search_response(503, &json!(null)),
            Err(QdrantSearchError::Http(503))
        );
    }

    #[test]
    fn malformed_truthy_identity_refused_but_losing_identity_not_used() {
        let response = json!({"status":"ok","result":[{"score":1,"payload":{"message_rowid":1,"message_id":"m"}},{"score":0,"payload":{"message_rowid":1,"message_id":{"untrusted":1}}}]});
        assert_eq!(
            reduce_untrusted_qdrant_search_response(200, &response).unwrap()[0].message_id,
            "m"
        );
        let response = json!({"status":"ok","result":[{"score":1,"payload":{"message_rowid":1,"message_id":{"untrusted":1}}}]});
        assert_eq!(
            reduce_untrusted_qdrant_search_response(200, &response),
            Err(QdrantSearchError::InvalidResponse)
        );
    }

    #[test]
    fn payload_owner_and_namespace_cannot_supply_a_binding() {
        let response = json!({"status":"ok","result":[{"score":0.5,"payload":{"message_rowid":1,"user_id":"fictional-other","source":"fictional","namespace":"fictional","message_id":"m"}}]});
        let hits = reduce_untrusted_qdrant_search_response(200, &response).unwrap();
        assert_eq!(
            hits,
            vec![UntrustedQdrantCandidate {
                message_rowid: "1".into(),
                score: 0.5,
                message_id: "m".into(),
                conversation_id: "".into(),
                body_sha256: "".into()
            }]
        );
    }
}

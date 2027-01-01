//! Effect-free JSON projection of an already admitted local phone history page.
//! Existing HTTP authorization, URL decoding, audio enrichment and expiry are
//! outside this module; it must not be installed as a public route on its own.
use crate::{
    message_history::{PhoneHistoryAttachment, PhoneHistoryError, PhoneHistoryMessage, PhoneHistoryPage},
    read_contract::{bounded_page, failure_response, HttpError, PhoneHistoryFailure,
                    PhoneHistoryPageEnvelope, PhoneHistoryQuery},
};
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub(crate) struct PhoneHistoryJsonResponse {
    pub(crate) status: u16,
    pub(crate) body: Value,
}

fn json_error(error: HttpError) -> PhoneHistoryJsonResponse {
    PhoneHistoryJsonResponse { status: error.status, body: json!({"error": error.error}) }
}

fn store_failure(error: PhoneHistoryError) -> HttpError {
    failure_response(match error {
        PhoneHistoryError::InvalidCursor => PhoneHistoryFailure::InvalidCursor,
        PhoneHistoryError::ConversationNotFound => PhoneHistoryFailure::ConversationNotFound,
        PhoneHistoryError::NotPhone => PhoneHistoryFailure::NotPhone,
        PhoneHistoryError::AnchorNotFound => PhoneHistoryFailure::AnchorNotFound,
        PhoneHistoryError::Storage(_) => PhoneHistoryFailure::Storage,
    })
}

fn attachment(value: PhoneHistoryAttachment) -> Value {
    // Match SQLiteUserIOStore.attachments_for_message: all selected fields
    // retain SQL null except provider_media_id, which is omitted when null.
    let mut body = json!({
        "idx": value.idx, "kind": value.kind, "content_type": value.content_type,
        "filename": value.filename, "size": value.size, "src": value.src,
        "attachment_id": value.attachment_id, "provider_ref": value.provider_ref,
        "transcript": value.transcript, "transcription_status": value.transcription_status,
        "transcription_model": value.transcription_model
    });
    if let Some(id) = value.provider_media_id {
        body["provider_media_id"] = json!(id);
    }
    body
}

fn message(value: PhoneHistoryMessage) -> Result<Value, HttpError> {
    // serde_json maps non-finite floats to null; do not silently alter a
    // malformed stored timestamp. Such exceptional rows need parity review.
    if !value.received_at.is_finite()
        || value.seen_at.is_some_and(|x| !x.is_finite())
        || value.edited_at.is_some_and(|x| !x.is_finite())
    {
        return Err(failure_response(PhoneHistoryFailure::InvalidResponse));
    }
    let mut body = json!({
        "source": value.source, "message_id": value.message_id,
        "sender": value.sender, "body": value.body, "direction": value.direction,
        "received_at": value.received_at, "seen_at": value.seen_at,
        "edited_at": value.edited_at, "provider_read": value.provider_read,
    });
    if !value.attachments.is_empty() {
        body["attachments"] = Value::Array(value.attachments.into_iter().map(attachment).collect());
    }
    Ok(body)
}

/// Construct the pre-enrichment JSON page from an already-admitted store result.
/// The resolved ID must be the authoritative same-owner result from the caller's
/// trusted read, not a caller-supplied route field. No public activation or
/// authorization proof is inferred from this parameter.
pub(crate) fn project_phone_history_response(
    query: &PhoneHistoryQuery,
    resolved_id: &str,
    result: Result<PhoneHistoryPage, PhoneHistoryError>,
) -> PhoneHistoryJsonResponse {
    let page = match result {
        Ok(page) => page,
        Err(error) => return json_error(store_failure(error)),
    };
    let envelope = PhoneHistoryPageEnvelope {
        conversation_id: page.conversation_id,
        messages: page.messages,
        oldest_id: page.oldest_id,
        has_more: page.has_more,
    };
    let page = match bounded_page(query, resolved_id, envelope, |m| m.message_id.as_str()) {
        Ok(page) => page,
        Err(error) => return json_error(error),
    };
    let messages: Result<Vec<_>, _> = page.messages.into_iter().map(message).collect();
    match messages {
        Ok(messages) => PhoneHistoryJsonResponse { status: 200, body: json!({
            "conversation_id": page.conversation_id, "messages": messages,
            "oldest_id": page.oldest_id, "has_more": page.has_more,
        }) },
        Err(error) => json_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AdmittedOwner, ReadStore};
    use rusqlite::Connection;

    #[test]
    fn actual_store_projection_matches_shared_python_reference_cases() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(include_str!("../tests/fixtures/phone_history_response.sql")).unwrap();
        let store = ReadStore { connection };
        let cases: Value = serde_json::from_str(include_str!("../tests/fixtures/phone_history_response.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let query = PhoneHistoryQuery {
                before_message_id: case["before"].as_str().unwrap().to_owned(),
                limit: case["limit"].as_u64().unwrap() as u16,
            };
            let result = store.phone_history_page(&owner, case["conversation"].as_str().unwrap(),
                                                  &query.before_message_id, i64::from(query.limit));
            let response = project_phone_history_response(&query, case["resolved_id"].as_str().unwrap(), result);
            assert_eq!(u64::from(response.status), case["status"].as_u64().unwrap());
            assert_eq!(response.body, case["body"]);
        }
    }

    #[test]
    fn impossible_identity_and_nonfinite_output_fail_closed() {
        let query = PhoneHistoryQuery { before_message_id: "anchor".into(), limit: 1 };
        let make = |received_at| PhoneHistoryPage {
            conversation_id: "resolved".into(), oldest_id: "m".into(), has_more: false,
            messages: vec![PhoneHistoryMessage { source: "phone".into(), message_id: "m".into(),
                sender: "fixture".into(), body: "synthetic".into(), direction: "incoming".into(),
                received_at, seen_at: None, edited_at: None, provider_read: None, attachments: vec![] }],
        };
        assert_eq!(project_phone_history_response(&query, "other", Ok(make(1.0))).status, 500);
        assert_eq!(project_phone_history_response(&query, "resolved", Ok(make(f64::NAN))).status, 500);
    }

    #[test]
    fn storage_error_is_opaque_not_missing_conversation() {
        let query = PhoneHistoryQuery { before_message_id: "anchor".into(), limit: 1 };
        let result = project_phone_history_response(&query, "resolved",
            Err(PhoneHistoryError::Storage(rusqlite::Error::InvalidQuery)));
        assert_eq!(result.status, 500);
        assert_eq!(result.body, json!({"error":"phone history unavailable"}));
    }
}

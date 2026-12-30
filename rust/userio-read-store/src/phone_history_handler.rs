//! Internal, owner-session-only composition for GET phone-history. The Python
//! HTTP handler gates read before parsing, reads the local page, then calls the
//! full conversation lookup and audio enrichment before returning the page.
//! No production adapter, public listener, new authority, URL decoding or
//! delegated-principal implementation exists here. Exceptional parser/error
//! precedence and URL parity still need real route-level acceptance.

use crate::{
    owner_read_service::{OwnerReadAdmission, OwnerReadError, OwnerReadRequest},
    phone_history_response::{project_phone_history_response, PhoneHistoryJsonResponse},
    read_contract::{failure_response, parse_query, HttpError, PhoneHistoryFailure},
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

/// The existing post-read conversation lookup (including its store lifecycle
/// effects) and call_audio.enrich must be implemented together by the actual
/// runtime adapter. Only the exact admitted owner, original decoded path ID and
/// the existing page messages may be supplied. An actual missing conversation
/// may skip enrichment as in Python; any unavailable/unimplemented effect must
/// fail, not return an unenriched HTTP success. No production impl here.
pub(crate) trait PhoneHistoryEffects {
    fn complete_conversation_and_audio(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
        messages: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError>;
}

/// One correlated optional audio object for each original message, in order.
/// No other message field can be changed through this effect boundary.
#[derive(Debug)]
pub(crate) struct PhoneAudioOutput {
    pub(crate) message_id: String,
    pub(crate) call_audio: Option<Value>,
}

#[derive(Debug)]
pub(crate) struct PhoneHistoryEffectError;

fn error_response(error: HttpError) -> PhoneHistoryJsonResponse {
    PhoneHistoryJsonResponse {
        status: error.status,
        body: json!({"error": error.error}),
    }
}

fn unavailable() -> PhoneHistoryJsonResponse {
    error_response(failure_response(PhoneHistoryFailure::Storage))
}

/// Exact owner admission sees the immutable decoded request before parsing or
/// SQLite. The page's canonical ID comes from the same authorized read snapshot,
/// not a caller field or an independent alias read. The only success path then
/// completes the required post-read effects. Generic admission denial remains
/// opaque; the actual outer HTTP principal-rejection mapping belongs to the
/// missing admission adapter and is not claimed equivalent here.
pub(crate) fn handle_owner_phone_history<'a>(
    store: &ReadStore,
    admission: &impl OwnerReadAdmission<'a>,
    effects: &impl PhoneHistoryEffects,
    conversation_id: &str,
    decoded_query: &[(&str, &str)],
) -> PhoneHistoryJsonResponse {
    let request = OwnerReadRequest::PhoneHistory {
        conversation_id,
        decoded_query,
    };
    let owner = match admission.admit_owner_read(&request) {
        Ok(owner) => owner,
        Err(OwnerReadError::ReadCapabilityDisabled) => {
            return error_response(failure_response(
                PhoneHistoryFailure::ReadCapabilityDisabled,
            ))
        }
        Err(OwnerReadError::Denied) => {
            return PhoneHistoryJsonResponse {
                status: 403,
                body: json!({"error":"forbidden"}),
            }
        }
        Err(_) => return unavailable(),
    };
    let query = match parse_query(decoded_query) {
        Ok(query) => query,
        Err(error) => return error_response(error),
    };
    let result = store.phone_history_page(
        owner,
        conversation_id,
        &query.before_message_id,
        i64::from(query.limit),
    );
    let resolved_id = result
        .as_ref()
        .map(|page| page.conversation_id.clone())
        .unwrap_or_default();
    let mut response = project_phone_history_response(&query, &resolved_id, result);
    if response.status != 200 {
        return response;
    }
    let Some(messages) = response
        .body
        .get_mut("messages")
        .and_then(Value::as_array_mut)
    else {
        return unavailable();
    };
    let audio = match effects.complete_conversation_and_audio(owner, conversation_id, messages) {
        Ok(audio) => audio,
        Err(_) => return unavailable(),
    };
    // Validate the entire effect result before publishing any success. It must
    // correlate exactly by position and ID, and change only a call_audio object.
    if audio.len() != messages.len()
        || messages.iter().zip(&audio).any(|(message, output)| {
            !message.is_object()
                || message.get("message_id").and_then(Value::as_str)
                    != Some(output.message_id.as_str())
                || output
                    .call_audio
                    .as_ref()
                    .is_some_and(|value| !value.is_object())
        })
    {
        return unavailable();
    }
    for (message, output) in messages.iter_mut().zip(audio) {
        if let Some(value) = output.call_audio {
            message["call_audio"] = value;
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::cell::Cell;

    struct Gate<'a> {
        owner: &'a AdmittedOwner<'a>,
        read: bool,
    }
    impl<'a> OwnerReadAdmission<'a> for Gate<'a> {
        fn admit_owner_read(
            &self,
            request: &OwnerReadRequest<'_>,
        ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
            match request {
                OwnerReadRequest::PhoneHistory {
                    conversation_id: "old" | "foreign-alias",
                    ..
                } if self.read => Ok(self.owner),
                OwnerReadRequest::PhoneHistory { .. } if !self.read => {
                    Err(OwnerReadError::ReadCapabilityDisabled)
                }
                _ => Err(OwnerReadError::Denied),
            }
        }
    }

    // Test-only effect spy: verifies forwarding; intentionally NOT an audio
    // enrichment implementation or evidence of complete HTTP route parity.
    struct Effects {
        calls: Cell<u32>,
        fail: bool,
    }
    impl PhoneHistoryEffects for Effects {
        fn complete_conversation_and_audio(
            &self,
            owner: &AdmittedOwner<'_>,
            conversation_id: &str,
            messages: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            assert_eq!(owner.user_id(), "fixture-a");
            assert_eq!(conversation_id, "old");
            assert_eq!(messages.len(), 2);
            self.calls.set(self.calls.get() + 1);
            if self.fail {
                Err(PhoneHistoryEffectError)
            } else {
                Ok(messages
                    .iter()
                    .map(|message| PhoneAudioOutput {
                        message_id: message["message_id"].as_str().unwrap().to_owned(),
                        call_audio: None,
                    })
                    .collect())
            }
        }
    }

    // Deliberately malformed adapter outputs cannot replace original identity
    // or reorder, omit, or add messages. The sole success mutation is audio.
    struct AudioOutputMode(u8);
    impl PhoneHistoryEffects for AudioOutputMode {
        fn complete_conversation_and_audio(
            &self,
            _: &AdmittedOwner<'_>,
            _: &str,
            messages: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            let mut rows: Vec<_> = messages
                .iter()
                .map(|message| PhoneAudioOutput {
                    message_id: message["message_id"].as_str().unwrap().to_owned(),
                    call_audio: Some(json!({"available":true})),
                })
                .collect();
            match self.0 {
                1 => rows[0].message_id = "other-identity".into(),
                2 => rows.reverse(),
                3 => {
                    rows.pop();
                }
                4 => rows[0].call_audio = Some(json!("not-an-object")),
                _ => {}
            }
            Ok(rows)
        }
    }

    #[test]
    fn scope_and_capability_denials_precede_invalid_query_and_sql() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let effects = Effects {
            calls: Cell::new(0),
            fail: false,
        };
        let denied = Gate {
            owner: &owner,
            read: false,
        };
        let allowed = Gate {
            owner: &owner,
            read: true,
        };
        assert_eq!(
            handle_owner_phone_history(&store, &denied, &effects, "old", &[]).status,
            403
        );
        assert_eq!(
            handle_owner_phone_history(&store, &allowed, &effects, "unadmitted", &[]).status,
            403
        );
        assert_eq!(
            handle_owner_phone_history(&store, &allowed, &effects, "old", &[]).status,
            400
        );
        assert_eq!(
            handle_owner_phone_history(&store, &allowed, &effects, "old", &[("before", "m3")])
                .status,
            500
        );
        assert_eq!(effects.calls.get(), 0);
    }

    #[test]
    fn actual_store_page_requires_effect_completion_and_missing_scope_stays_missing() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/phone_history_response.sql"))
            .unwrap();
        let store = ReadStore { connection };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let gate = Gate {
            owner: &owner,
            read: true,
        };
        let effects = Effects {
            calls: Cell::new(0),
            fail: false,
        };
        let failing = Effects {
            calls: Cell::new(0),
            fail: true,
        };
        let query = [("before", "m3"), ("limit", "2")];
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/phone_history_response.json"
        ))
        .unwrap();
        let response = handle_owner_phone_history(&store, &gate, &effects, "old", &query);
        assert_eq!(response.status, 200);
        assert_eq!(response.body, cases[0]["body"]);
        assert_eq!(effects.calls.get(), 1);
        for malformed in 1..=4 {
            let rejected = handle_owner_phone_history(
                &store,
                &gate,
                &AudioOutputMode(malformed),
                "old",
                &query,
            );
            assert_eq!(rejected.status, 500);
            assert!(rejected.body.get("messages").is_none());
        }
        let with_audio =
            handle_owner_phone_history(&store, &gate, &AudioOutputMode(0), "old", &query);
        assert_eq!(with_audio.status, 200);
        let mut expected = cases[0]["body"].clone();
        for message in expected["messages"].as_array_mut().unwrap() {
            message["call_audio"] = json!({"available":true});
        }
        assert_eq!(with_audio.body, expected);
        assert_eq!(
            handle_owner_phone_history(&store, &gate, &failing, "old", &query).status,
            500
        );
        assert_eq!(failing.calls.get(), 1);
        assert_eq!(
            handle_owner_phone_history(&store, &gate, &effects, "foreign-alias", &query).status,
            404
        );
        assert_eq!(effects.calls.get(), 1);
    }
}

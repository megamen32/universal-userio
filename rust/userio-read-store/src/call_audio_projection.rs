//! Pure projection of the metadata already verified by the missing archive
//! effect. This is not a recording lookup, proof of availability, authorization,
//! or implementation of PhoneHistoryEffects. The eventual adapter must first
//! perform the existing locked owner/receipt/Matrix/archive/WAV validation and
//! conversation lifecycle effects, using its authoritative admitted scope.
//! No file, audio sample, provider, network or process environment is read.
use crate::{phone_history_handler::PhoneAudioOutput, AdmittedOwner};
use serde_json::{json, Value};

const RATES: &[u32] = &[8000, 12000, 16000, 24000, 32000, 44100, 48000];
const MAX_SECONDS: u64 = 7200;
const MAX_TRANSCRIPT_BYTES: usize = 131072;
const MATRIX_EVENT_PREFIX: &str = "matrixcall-archive-";
const MATRIX_BODY: &str = "Запись входящего звонка Matrix";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnedAudioScope<'a> {
    // Conversation id is the authoritative resolved page/lookup ID, not the
    // original decoded alias or an unverified caller-provided value.
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_ref: &'a str,
}

/// Only previously validated metadata, with the original immutable message
/// coordinates. The effect owns UUID/manifest/receipt and exact transcript
/// normalization (live/final precedence); this DTO cannot grant or fetch it.
pub(crate) struct VerifiedAudioMetadata<'a> {
    pub(crate) scope: OwnedAudioScope<'a>,
    pub(crate) message_id: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) manifest_complete: bool,
    pub(crate) sample_rate: u32,
    pub(crate) caller_frames: u64,
    pub(crate) assistant_frames: u64,
    pub(crate) caller_transcript: &'a str,
    pub(crate) assistant_transcript: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AudioProjectionError {
    InvalidScope,
    InvalidMessage,
    InvalidVerifiedMetadata,
}

fn eligible_source(source: &str) -> bool {
    matches!(source, "phone" | "telegram") || source.starts_with("matrix:")
}

pub(crate) fn eligible_message(source: &str, message: &Value) -> bool {
    eligible_source(source)
        && message["direction"].as_str() == Some("system")
        && message["body"].as_str().is_some_and(|body| {
            body.starts_with("Звонок завершён")
                || (body == MATRIX_BODY
                    && message["message_id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with(MATRIX_EVENT_PREFIX)))
        })
}

/// Before any archive effect, omit only messages that the legacy recorder
/// cannot possibly resolve. Python UUID strips these decorations then requires
/// exactly 32 codepoints accepted by int(..., 16). For noncanonical or Unicode
/// spellings keep any plausible UUID on the existing strict archive path:
/// this negative-only filter must never manufacture recording absence.
fn legacy_uuid_may_resolve(sender: &str) -> bool {
    let stripped = sender.replace("urn:", "").replace("uuid:", "");
    let digits = stripped.trim_matches(|c| matches!(c, '{' | '}'));
    let mut count = 0;
    for c in digits.chars().filter(|c| *c != '-') {
        if c.is_ascii()
            && !c.is_ascii_hexdigit()
            && !matches!(c, '+' | '_' | 'x' | 'X')
            && !c.is_ascii_whitespace()
            && !c.is_ascii_control()
        {
            return false;
        }
        count += 1;
    }
    count == 32
}

/// The stored history caller has already selected the owner, conversation and
/// message. Do not query archives for an impossible historical message; all
/// plausible identities still invoke the existing verified effect, preserving
/// its success or refusal unchanged. This is not a download authorization.
pub(crate) fn read_history_recording_if_possible<T, E>(
    source: &str,
    message: &Value,
    read: impl FnOnce() -> Result<T, E>,
) -> Result<Option<T>, E> {
    if !eligible_message(source, message) || message["source"].as_str() != Some(source) {
        return Ok(None);
    }
    match message.get("sender") {
        Some(Value::String(sender)) if !legacy_uuid_may_resolve(sender) => Ok(None),
        None | Some(Value::Null) => Ok(None),
        // A malformed non-string stored value cannot prove absence.
        _ => read().map(Some),
    }
}

/// Python urllib.parse.quote(value, safe='') for synthetic relative route
/// segments. Unreserved ASCII survives; other UTF-8 bytes percent-encode.
/// This creates only the same relative presentation string, not an actual
/// media URL lookup or entitlement to serve it.
fn quote_segment(value: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            result.push(char::from(byte));
        } else {
            result.push('%');
            result.push(char::from(HEX[usize::from(byte >> 4)]));
            result.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    result
}

/// An absent verified recording yields the existing omitted call_audio field.
/// It is not proof that the mandatory effect ran: only the trusted effect
/// adapter may invoke this with its actual result. Invalid/mismatched verified
/// facts fail closed, never publish metadata or alter another message field.
pub(crate) fn project_verified_call_audio(
    owner: &AdmittedOwner<'_>,
    scope: OwnedAudioScope<'_>,
    message: &Value,
    verified: Option<&VerifiedAudioMetadata<'_>>,
) -> Result<PhoneAudioOutput, AudioProjectionError> {
    if scope.owner != owner.user_id() || scope.conversation_id.is_empty() || scope.source.is_empty()
    {
        return Err(AudioProjectionError::InvalidScope);
    }
    let id = message["message_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(AudioProjectionError::InvalidMessage)?;
    let result = |call_audio| PhoneAudioOutput {
        message_id: id.to_owned(),
        call_audio,
    };
    let wants_audio =
        eligible_message(scope.source, message) && message["source"].as_str() == Some(scope.source);
    let Some(verified) = verified else {
        return Ok(result(None));
    };
    if !wants_audio
        || scope.account_ref.is_empty()
        || verified.scope != scope
        || verified.message_id != id
        || message["sender"].as_str() != Some(verified.sender)
        || verified.sender.is_empty()
        || !RATES.contains(&verified.sample_rate)
        || [verified.caller_frames, verified.assistant_frames]
            .into_iter()
            .any(|frames| frames > u64::from(verified.sample_rate) * MAX_SECONDS)
        || [verified.caller_transcript, verified.assistant_transcript]
            .into_iter()
            .any(|text| text.len() > MAX_TRANSCRIPT_BYTES)
    {
        return Err(AudioProjectionError::InvalidVerifiedMetadata);
    }

    let rate = f64::from(verified.sample_rate);
    let base = format!(
        "/v1/conversations/{}/call-audio/{}",
        quote_segment(scope.conversation_id),
        quote_segment(id)
    );
    let caller_duration = verified.caller_frames as f64 / rate;
    let assistant_duration = verified.assistant_frames as f64 / rate;
    // Match _recording output, including caller/assistant order and label.
    Ok(result(Some(json!({
        "complete":verified.manifest_complete && verified.caller_frames == verified.assistant_frames,
        "duration":caller_duration.max(assistant_duration),
        "tracks":[
            {"name":"caller","label":"Собеседник","url":format!("{base}/caller"),
             "duration":caller_duration,"transcript":verified.caller_transcript},
            {"name":"assistant","label":if scope.source == "phone" {"Телефон"} else {"ИИ"},
             "url":format!("{base}/assistant"),"duration":assistant_duration,
             "transcript":verified.assistant_transcript},
        ]
    }))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope<'a>(conv: &'a Value) -> OwnedAudioScope<'a> {
        OwnedAudioScope {
            owner: "fixture-owner",
            conversation_id: conv["id"].as_str().unwrap(),
            source: conv["source"].as_str().unwrap(),
            account_ref: conv["account_ref"].as_str().unwrap(),
            peer_ref: conv["peer_id"].as_str().unwrap(),
        }
    }
    fn metadata<'a>(
        scope: OwnedAudioScope<'a>,
        message: &'a Value,
        m: &'a Value,
    ) -> VerifiedAudioMetadata<'a> {
        VerifiedAudioMetadata {
            scope,
            message_id: message["message_id"].as_str().unwrap(),
            sender: message["sender"].as_str().unwrap(),
            manifest_complete: m["complete"].as_bool().unwrap(),
            sample_rate: m["rate"].as_u64().unwrap() as u32,
            caller_frames: m["caller_frames"].as_u64().unwrap(),
            assistant_frames: m["assistant_frames"].as_u64().unwrap(),
            caller_transcript: m["caller_transcript"].as_str().unwrap(),
            assistant_transcript: m["assistant_transcript"].as_str().unwrap(),
        }
    }
    #[test]
    fn exact_synthetic_python_enrichment_metadata_and_immutable_message() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/call_audio_projection.json"))
                .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for row in cases.as_array().unwrap() {
            let conv = &row["conversation"];
            let msg = &row["message"];
            let initial = msg.clone();
            let scope = scope(conv);
            let meta = (!row["metadata"].is_null()).then(|| metadata(scope, msg, &row["metadata"]));
            let out = project_verified_call_audio(&owner, scope, msg, meta.as_ref()).unwrap();
            assert_eq!(out.message_id, msg["message_id"].as_str().unwrap());
            assert_eq!(
                out.call_audio.unwrap_or(Value::Null),
                row["expected"],
                "{}",
                row["id"]
            );
            assert_eq!(*msg, initial);
        }
    }
    #[test]
    fn refuses_mismatched_metadata_scope_message_rate_and_bounds() {
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let foreign = AdmittedOwner::from_admission("foreign").unwrap();
        let conv = json!({"id":"fixture/c","source":"phone","account_ref":"fixture-a","peer_id":"fixture-p"});
        let message = json!({"source":"phone","message_id":"fixture-m","sender":"fixture-s",
            "direction":"system","body":"Звонок завершён"});
        let raw = json!({"complete":true,"rate":8000,"caller_frames":8000,"assistant_frames":8000,
            "caller_transcript":"","assistant_transcript":""});
        let scope = scope(&conv);
        let valid = metadata(scope, &message, &raw);
        assert!(matches!(
            project_verified_call_audio(&foreign, scope, &message, None),
            Err(AudioProjectionError::InvalidScope)
        ));
        for bad in [
            VerifiedAudioMetadata {
                scope: OwnedAudioScope {
                    owner: "foreign",
                    ..scope
                },
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                scope: OwnedAudioScope {
                    account_ref: "other",
                    ..scope
                },
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                scope: OwnedAudioScope {
                    conversation_id: "other-chat",
                    ..scope
                },
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                scope: OwnedAudioScope {
                    source: "telegram",
                    ..scope
                },
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                scope: OwnedAudioScope {
                    peer_ref: "other",
                    ..scope
                },
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                message_id: "other",
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                sender: "other",
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                sample_rate: 123,
                ..metadata(scope, &message, &raw)
            },
            VerifiedAudioMetadata {
                caller_frames: 8000 * 7200 + 1,
                ..metadata(scope, &message, &raw)
            },
        ] {
            assert!(matches!(
                project_verified_call_audio(&owner, scope, &message, Some(&bad)),
                Err(AudioProjectionError::InvalidVerifiedMetadata)
            ));
        }
        let oversized = "a".repeat(MAX_TRANSCRIPT_BYTES + 1);
        let bad = VerifiedAudioMetadata {
            caller_transcript: &oversized,
            ..metadata(scope, &message, &raw)
        };
        assert!(matches!(
            project_verified_call_audio(&owner, scope, &message, Some(&bad)),
            Err(AudioProjectionError::InvalidVerifiedMetadata)
        ));
        let wrong = json!({"source":"phone","message_id":"fixture-m","sender":"fixture-s","direction":"incoming","body":"Звонок завершён"});
        assert!(matches!(
            project_verified_call_audio(&owner, scope, &wrong, Some(&valid)),
            Err(AudioProjectionError::InvalidVerifiedMetadata)
        ));
        assert!(project_verified_call_audio(&owner, scope, &message, None)
            .unwrap()
            .call_audio
            .is_none());
    }
}

#[cfg(test)]
#[path = "call_audio_history_candidate_tests.rs"]
mod history_candidate_tests;

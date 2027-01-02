//! Private transport-independent projection after the existing verified raw
//! boundary. No listener, cookie, principal, credential or route admission.
//! Only known ordinary preference envelopes have a proven byte shape;
//! arbitrary Value maps lose the legacy Python dictionary insertion order.

use super::*;
use crate::verified_read_admission::outer_refusal_envelope::{OrdinaryGetObservations, Projection};
use crate::verified_read_admission::VerifiedReadDecision;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ResponseParts {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Vec<u8>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ReadResponseProjection {
    Response(ResponseParts),
    Unavailable,
    NoResponseProjected,
}

fn json_parts(status: u16, body: Vec<u8>, cache_control: Option<&'static str>) -> ResponseParts {
    let mut headers = vec![
        ("Content-Type", "application/json; charset=utf-8".to_owned()),
        ("Content-Length", body.len().to_string()),
    ];
    if let Some(value) = cache_control {
        headers.push(("Cache-Control", value.to_owned()));
    }
    ResponseParts {
        status,
        headers,
        body,
    }
}

fn preference_key(raw_target: &str) -> Option<&'static str> {
    // Exact bare path or query on that exact path. The existing parser and
    // target-specific verified read admission still validate the full query.
    match raw_target.split('?').next()? {
        "/v1/preferences/ai" => Some("paused"),
        "/v1/preferences/reading" => Some("auto_read"),
        "/v1/preferences/send" => Some("send_enabled"),
        "/v1/preferences/capabilities" => Some("capabilities"),
        _ => None,
    }
}

/// Exact display-only capability preference order from SQLiteUserIOStore's
/// USER_CAPABILITIES tuple. The serde Value map's iteration order is not the
/// Python insertion order. Do not use any output boolean as permission.
fn capability_parts(body: &serde_json::Value) -> ReadResponseProjection {
    let Some(object) = body.as_object() else {
        return ReadResponseProjection::Unavailable;
    };
    let Some(capabilities) = object.get("capabilities").and_then(|v| v.as_object()) else {
        return ReadResponseProjection::Unavailable;
    };
    if object.len() != 1 || capabilities.len() != 4 {
        return ReadResponseProjection::Unavailable;
    }
    let mut fields = Vec::with_capacity(4);
    for key in ["read", "subscribe", "download", "send"] {
        let Some(value) = capabilities.get(key).and_then(|v| v.as_bool()) else {
            return ReadResponseProjection::Unavailable;
        };
        fields.push(format!("\"{key}\": {value}"));
    }
    ReadResponseProjection::Response(json_parts(
        200,
        format!("{{\"capabilities\": {{{}}}}}", fields.join(", ")).into_bytes(),
        None,
    ))
}

pub(crate) fn preference_parts(key: &'static str, reply: OwnerGetReply) -> ReadResponseProjection {
    match reply {
        OwnerGetReply::Handled { status: 200, body } => {
            if key == "capabilities" {
                return capability_parts(&body);
            }
            let Some(object) = body.as_object() else {
                return ReadResponseProjection::Unavailable;
            };
            let Some(value) = object.get(key).and_then(|v| v.as_bool()) else {
                return ReadResponseProjection::Unavailable;
            };
            if object.len() != 1 {
                return ReadResponseProjection::Unavailable;
            }
            // Exact legacy insertion order, separators, boolean and no
            // optional Cache-Control. No arbitrary JSON reserialization.
            ReadResponseProjection::Response(json_parts(
                200,
                format!("{{\"{key}\": {value}}}").into_bytes(),
                None,
            ))
        }
        // Unproven route-local error bytes must not be reinterpreted as a
        // verified outer refusal. Existing generic response is unchanged.
        OwnerGetReply::Handled { .. } => ReadResponseProjection::Unavailable,
        OwnerGetReply::Unhandled => ReadResponseProjection::NoResponseProjected,
    }
}

/// Runtime metadata has a separately proven four-field shape. A false
/// verification report preserves nulls; a true report must carry the
/// already projected fixed lowercase hex fields. No release file is read,
/// validated, or guessed here.
pub(crate) fn runtime_parts(reply: OwnerGetReply) -> ReadResponseProjection {
    let OwnerGetReply::Handled { status: 200, body } = reply else {
        return ReadResponseProjection::Unavailable;
    };
    let Some(object) = body.as_object() else {
        return ReadResponseProjection::Unavailable;
    };
    if object.len() != 4 || object.get("schema_version").and_then(|v| v.as_u64()) != Some(1) {
        return ReadResponseProjection::Unavailable;
    }
    let Some(verified) = object.get("verified").and_then(|v| v.as_bool()) else {
        return ReadResponseProjection::Unavailable;
    };
    let (Some(commit), Some(hash)) = (object.get("commit"), object.get("manifest_sha256")) else {
        return ReadResponseProjection::Unavailable;
    };
    let lower_hex = |s: &str, len: usize| {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let (commit, hash) = if verified {
        let (Some(commit), Some(hash)) = (commit.as_str(), hash.as_str()) else {
            return ReadResponseProjection::Unavailable;
        };
        if !lower_hex(commit, 40) || !lower_hex(hash, 64) {
            return ReadResponseProjection::Unavailable;
        }
        (format!("\"{commit}\""), format!("\"{hash}\""))
    } else {
        if !commit.is_null() || !hash.is_null() {
            return ReadResponseProjection::Unavailable;
        }
        ("null".to_owned(), "null".to_owned())
    };
    ReadResponseProjection::Response(json_parts(
        200,
        format!("{{\"schema_version\": 1, \"commit\": {commit}, \"manifest_sha256\": {hash}, \"verified\": {verified}}}").into_bytes(),
        None,
    ))
}

/// Existing SQL-selected analysis policy rows have exactly nine strings,
/// two booleans and one integer revision. No float or null is in the
/// supported shape; refuse both rather than invent Python float formatting.
/// Explicit Python SQL/assignment order, UTF-8 scalar strings with the
/// standard JSON string escapes. No general map or value encoder.
pub(crate) fn analysis_policy_parts(reply: OwnerGetReply) -> ReadResponseProjection {
    let OwnerGetReply::Handled { status, body } = reply else {
        return ReadResponseProjection::NoResponseProjected;
    };
    let Some(object) = body.as_object() else {
        return ReadResponseProjection::Unavailable;
    };
    // These are only the exact existing legacy route-local GET replies.
    // Generic forbidden/unavailable errors are not outer auth refusals.
    let known_error = match status {
        403 => Some("read_capability_disabled"),
        404 => Some("conversation not found"),
        _ => None,
    };
    if let Some(reason) = known_error {
        if object.len() == 1 && object.get("error").and_then(|v| v.as_str()) == Some(reason) {
            return ReadResponseProjection::Response(json_parts(
                status,
                format!("{{\"error\": \"{reason}\"}}").into_bytes(),
                None,
            ));
        }
        return ReadResponseProjection::Unavailable;
    }
    let Some(policy) = object.get("analysis_policy").and_then(|v| v.as_object()) else {
        return ReadResponseProjection::Unavailable;
    };
    if status != 200 || object.len() != 1 || policy.len() != 12 {
        return ReadResponseProjection::Unavailable;
    }
    let mut fields = Vec::with_capacity(12);
    for key in [
        "conversation_id",
        "source",
        "account_ref",
        "peer_id",
        "chat_name",
        "conversation_kind",
        "action",
        "reason",
        "allowed",
        "account_ai_disabled",
        "effective_action",
        "policy_revision",
    ] {
        let Some(value) = policy.get(key) else {
            return ReadResponseProjection::Unavailable;
        };
        let encoded = match key {
            "allowed" | "account_ai_disabled" => value.as_bool().map(|v| v.to_string()),
            "policy_revision" => value.as_i64().filter(|v| *v >= 0).map(|v| v.to_string()),
            _ => value.as_str().and_then(|v| serde_json::to_string(v).ok()),
        };
        let Some(encoded) = encoded else {
            return ReadResponseProjection::Unavailable;
        };
        fields.push(format!("\"{key}\": {encoded}"));
    }
    ReadResponseProjection::Response(json_parts(
        200,
        format!("{{\"analysis_policy\": {{{}}}}}", fields.join(", ")).into_bytes(),
        None,
    ))
}

/// Consume the same verified raw fact and store dependencies as the existing
/// service. The opaque request observations are from that very request;
/// unknown/pending cookie or route effects refuse projection before reads.
/// NoResponseProjected is not permission or permission to fall back.
pub(crate) fn serve_verified_read_response_parts<'a, 'r, L, P>(
    method: &str,
    raw_target: &str,
    fact: Option<VerifiedRawReadFact<'a, 'r>>,
    observations: &OrdinaryGetObservations<'_>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
) -> ReadResponseProjection
where
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    serve_verified_read_response_parts_with_context(
        method,
        raw_target,
        fact,
        observations,
        owner_dependencies,
        identity,
        None,
    )
}

pub(crate) fn serve_verified_read_response_parts_with_context<'a, 'r, L, P>(
    method: &str,
    raw_target: &str,
    fact: Option<VerifiedRawReadFact<'a, 'r>>,
    observations: &OrdinaryGetObservations<'_>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
    context: Option<&OpenedReadDependencies>,
) -> ReadResponseProjection
where
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    let Some(fact) = fact else {
        return ReadResponseProjection::Unavailable;
    };
    if method != "GET" || fact.method != method || fact.raw_target != raw_target {
        return ReadResponseProjection::Unavailable;
    }
    match &fact.decision {
        VerifiedReadDecision::Refused(_) => {
            match fact.project_outer_refusal_envelope(method, raw_target, observations) {
                Projection::Refused(envelope) => {
                    let (status, content_type, content_length, body, cache_control) =
                        envelope.into_application_parts();
                    if content_type != "application/json; charset=utf-8"
                        || content_length != body.len()
                    {
                        return ReadResponseProjection::Unavailable;
                    }
                    ReadResponseProjection::Response(json_parts(
                        status,
                        body.into_bytes(),
                        cache_control,
                    ))
                }
                _ => ReadResponseProjection::Unavailable,
            }
        }
        VerifiedReadDecision::DirectOwner { .. } => {
            if !observations.complete_without_refusal(raw_target) {
                return ReadResponseProjection::Unavailable;
            }
            let path = raw_target.split('?').next().unwrap_or("");
            if path == "/v1/preferences/context" {
                return match serve_verified_context_wire(method, raw_target, fact, context) {
                    Ok(body) => ReadResponseProjection::Response(json_parts(200, body, None)),
                    Err(_) => ReadResponseProjection::Unavailable,
                };
            }
            let runtime = path == "/v1/runtime";
            let analysis_policy =
                path.starts_with("/v1/conversations/") && path.ends_with("/analysis-policy");
            let preference = preference_key(raw_target);
            if !runtime && !analysis_policy && preference.is_none() {
                return ReadResponseProjection::NoResponseProjected;
            }
            let reply = serve_verified_raw_read(
                method,
                raw_target,
                Some(fact),
                owner_dependencies,
                identity,
            );
            if runtime {
                runtime_parts(reply)
            } else if analysis_policy {
                analysis_policy_parts(reply)
            } else if let Some(key) = preference {
                preference_parts(key, reply)
            } else {
                ReadResponseProjection::NoResponseProjected
            }
        }
        _ => ReadResponseProjection::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_known_boolean_json_and_reject_unproven_shape() {
        let reply = |body| OwnerGetReply::Handled { status: 200, body };
        for (path, key, value) in [
            ("/v1/preferences/ai", "paused", true),
            ("/v1/preferences/reading", "auto_read", false),
            ("/v1/preferences/send?ignored=x", "send_enabled", true),
        ] {
            assert_eq!(preference_key(path), Some(key));
            assert_eq!(
                preference_parts(key, reply(json!({(key): value}))),
                ReadResponseProjection::Response(json_parts(
                    200,
                    format!("{{\"{key}\": {value}}}").into_bytes(),
                    None
                ))
            );
            assert_eq!(
                preference_parts(key, reply(json!({(key): value, "extra": 1}))),
                ReadResponseProjection::Unavailable
            );
            assert_eq!(
                preference_parts(key, reply(json!({(key): "true"}))),
                ReadResponseProjection::Unavailable
            );
        }
        assert_eq!(preference_key("/v1/preferences/ai/"), None);
        assert_eq!(preference_key("/v1/accounts"), None);
        assert_eq!(
            preference_parts("paused", OwnerGetReply::Unhandled),
            ReadResponseProjection::NoResponseProjected
        );
        assert_eq!(
            preference_parts(
                "paused",
                OwnerGetReply::Handled {
                    status: 403,
                    body: json!({"error":"unauthorized"})
                }
            ),
            ReadResponseProjection::Unavailable
        );
    }
    #[test]
    fn capability_status_exact_order_and_shape_only() {
        let reply = |body| OwnerGetReply::Handled { status: 200, body };
        let good =
            json!({"capabilities":{"send":false,"download":true,"read":false,"subscribe":true}});
        let expected = b"{\"capabilities\": {\"read\": false, \"subscribe\": true, \"download\": true, \"send\": false}}".to_vec();
        assert_eq!(
            preference_key("/v1/preferences/capabilities?ignored=x"),
            Some("capabilities")
        );
        assert_eq!(
            preference_parts("capabilities", reply(good.clone())),
            ReadResponseProjection::Response(json_parts(200, expected, None))
        );
        for bad in [
            json!({"capabilities": {"read":true,"subscribe":true,"download":true}}),
            json!({"capabilities": {"read":true,"subscribe":true,"download":true,"send":"false"}}),
            json!({"capabilities": {"read":true,"subscribe":true,"download":true,"send":true,"extra":false}}),
            json!({"capabilities":good["capabilities"],"extra":false}),
        ] {
            assert_eq!(
                preference_parts("capabilities", reply(bad)),
                ReadResponseProjection::Unavailable
            );
        }
    }
    #[test]
    fn runtime_metadata_known_shape_only() {
        let reply = |body| OwnerGetReply::Handled { status: 200, body };
        for bad in [
            json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":true}),
            json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64),"verified":false}),
            json!({"schema_version":1,"commit":"A".repeat(40),"manifest_sha256":"b".repeat(64),"verified":true}),
            json!({"schema_version":true,"commit":null,"manifest_sha256":null,"verified":false}),
            json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false,"extra":"fictional"}),
        ] {
            assert_eq!(
                runtime_parts(reply(bad)),
                ReadResponseProjection::Unavailable
            );
        }
    }
    #[test]
    fn analysis_policy_refuses_unproven_shape_and_errors() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owner_analysis_policy_route.json"
        ))
        .unwrap();
        let body = fixture[0]["python_response"]["body"].clone();
        for (key, value) in [
            ("chat_name", json!(null)),
            ("reason", json!(7)),
            ("policy_revision", json!(1.5)),
            ("allowed", json!("true")),
            ("policy_revision", json!(-1)),
            ("extra", json!(false)),
        ] {
            let mut bad = body.clone();
            bad["analysis_policy"][key] = value;
            assert_eq!(
                analysis_policy_parts(OwnerGetReply::Handled {
                    status: 200,
                    body: bad
                }),
                ReadResponseProjection::Unavailable
            );
        }
        assert_eq!(
            analysis_policy_parts(OwnerGetReply::Handled {
                status: 403,
                body: json!({"error":"forbidden"})
            }),
            ReadResponseProjection::Unavailable
        );
        assert_eq!(
            analysis_policy_parts(OwnerGetReply::Handled {
                status: 500,
                body: json!({"error":"analysis policy unavailable"})
            }),
            ReadResponseProjection::Unavailable
        );
    }
}

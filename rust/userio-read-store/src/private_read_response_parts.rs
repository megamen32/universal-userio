//! Private transport-independent projection after the existing verified raw
//! boundary. No listener, cookie, principal, credential or route admission.
//! Only known ordinary boolean preference envelopes have a proven byte shape;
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
        _ => None,
    }
}

fn preference_parts(key: &'static str, reply: OwnerGetReply) -> ReadResponseProjection {
    match reply {
        OwnerGetReply::Handled { status: 200, body } => {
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
            let Some(key) = preference_key(raw_target) else {
                return ReadResponseProjection::NoResponseProjected;
            };
            preference_parts(
                key,
                serve_verified_raw_read(
                    method,
                    raw_target,
                    Some(fact),
                    owner_dependencies,
                    identity,
                ),
            )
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
}

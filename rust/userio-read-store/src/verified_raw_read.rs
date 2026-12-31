//! Private composition of already-authorized raw GET target, exact typed
//! owner admission, canonical parser and existing internal read adapter.
//! No public listener, credential inspection, principal validation or new
//! grant. Actual authority and service effects remain mandatory.

use crate::{
    owner_read_router::{ConversationListEffects, OwnerGetReply},
    phone_history_handler::PhoneHistoryEffects,
    private_read_http::{serve_private_read_with_context, CanonicalReadRequest, OwnerRouteDependencies},
    private_read_target::{parse_read_target, ParsedReadTarget, ReadTargetError},
    read_startup_dependencies::OpenedReadDependencies,
    runtime_identity::RuntimeIdentity,
    verified_read_admission::{VerifiedReadAdmission, VerifiedReadDecision},
};
use serde_json::json;

/// One immutable raw request binding from the existing authority. The caller
/// must supply the actual existing verified decision for these exact received
/// strings, not manufacture it from request text. This wrapper cannot
/// construct an owner or capability; it only binds the existing typed fact.
pub(crate) struct VerifiedRawReadFact<'a, 'r> {
    method: &'r str,
    raw_target: &'r str,
    decision: VerifiedReadDecision<'a, 'r>,
}

impl<'a, 'r> VerifiedRawReadFact<'a, 'r> {
    pub(crate) fn from_existing_authority(
        method: &'r str,
        raw_target: &'r str,
        decision: VerifiedReadDecision<'a, 'r>,
    ) -> Self {
        Self {
            method,
            raw_target,
            decision,
        }
    }
    /// The opaque cross-crate service ticket uses only this original bound
    /// request and capability from its existing admission decision. No second
    /// externally supplied capability can disagree with the actual decision.
    pub(crate) fn bound_request(
        &self,
    ) -> (&'r str, &'r str, crate::workspace_chat_policy::ReadCapabilityFact) {
        use crate::workspace_chat_policy::ReadCapabilityFact;
        let read = match &self.decision {
            VerifiedReadDecision::DirectOwner { capabilities, .. } if capabilities.read => {
                ReadCapabilityFact::Enabled
            }
            VerifiedReadDecision::DirectOwner { .. } => ReadCapabilityFact::Disabled,
            _ => ReadCapabilityFact::Unverified,
        };
        (self.method, self.raw_target, read)
    }

    /// Supplemental exact negative HTTP envelope for an already observed
    /// ordinary GET refusal. This does not change the existing generic
    /// OwnerGetReply path, create a cookie effect, or admit any request.
    pub(crate) fn project_outer_refusal_envelope(
        &self,
        method: &str,
        raw_target: &str,
        observations: &crate::verified_read_admission::outer_refusal_envelope::OrdinaryGetObservations<'_>,
    ) -> crate::verified_read_admission::outer_refusal_envelope::Projection {
        use crate::verified_read_admission::outer_refusal_envelope::{
            project_verified, Projection,
        };
        if method != "GET" || self.method != method || self.raw_target != raw_target {
            return Projection::Unavailable;
        }
        project_verified(raw_target, &self.decision, observations)
    }
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}

/// Execute one internal request, using the existing stores/effects without
/// introducing a second admission mechanism. Missing/unsupported authority
/// never triggers parsing or a store read. An exact raw binding is consumed
/// once, then the existing adapter performs its exact decoded route checks.
/// Runtime metadata still has no query-dependent selection. Existing per-store
/// snapshots/effects are untouched; no cross-effect atomicity claim is made.
pub(crate) fn serve_verified_raw_read<'a, 'r, L, P>(
    method: &str,
    raw_target: &str,
    fact: Option<VerifiedRawReadFact<'a, 'r>>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
) -> OwnerGetReply
where
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    serve_verified_raw_read_with_context(method, raw_target, fact, owner_dependencies, identity, None)
}

/// Reuse the same verified raw boundary for context; only the already-opened
/// trusted startup bundle is additionally supplied, not a request assertion.
pub(crate) fn serve_verified_raw_read_with_context<'a, 'r, L, P>(
    method: &str,
    raw_target: &str,
    fact: Option<VerifiedRawReadFact<'a, 'r>>,
    owner_dependencies: Option<OwnerRouteDependencies<'_, L, P>>,
    identity: Option<&RuntimeIdentity>,
    context: Option<&OpenedReadDependencies>,
) -> OwnerGetReply
where
    L: ConversationListEffects,
    P: PhoneHistoryEffects,
{
    let (admission, parsed) = match verified_raw_request(method, raw_target, fact) {
        Ok(result) => result,
        Err(refusal) => return refusal,
    };
    let pairs = parsed.query_pairs();
    let request = match CanonicalReadRequest::from_parts(method, parsed.path, &pairs) {
        Ok(request) => request,
        Err(_) => return error(400, "invalid request target"),
    };
    if parsed.path == "/v1/workspace/events" {
        // Only the already custody-opened service store is eligible. The
        // existing workspace handler consumes this exact verified admission
        // and rechecks the raw/query/read facts and bounded cursor itself.
        // List/phone effects are neither necessary nor substituted here.
        let Some(opened) = context else {
            return error(503, "read service unavailable");
        };
        return crate::workspace_events_read::serve_workspace_events(
            opened.store(),
            method,
            raw_target,
            Some(&admission),
        );
    }
    serve_private_read_with_context(request, Some(&admission), owner_dependencies, identity, context)
}

fn verified_raw_request<'a, 'r, 't>(
    method: &str,
    raw_target: &'t str,
    fact: Option<VerifiedRawReadFact<'a, 'r>>,
) -> Result<(VerifiedReadAdmission<'a, 'r>, ParsedReadTarget<'t>), OwnerGetReply> {
    // Same private adapter method restriction; this is only a GET composition.
    if method != "GET" {
        return Err(error(405, "method not allowed"));
    }
    let Some(fact) = fact else {
        return Err(error(503, "read service unavailable"));
    };
    if fact.method != method || fact.raw_target != raw_target {
        return Err(error(403, "forbidden"));
    }
    let admission = match VerifiedReadAdmission::from_verified(fact.decision) {
        Ok(admission) => admission,
        Err(refusal) => return Err(refusal),
    };
    let parsed = match parse_read_target(raw_target) {
        Ok(parsed) => parsed,
        Err(ReadTargetError::InvalidTarget) => return Err(error(400, "invalid request target")),
        Err(ReadTargetError::TooLong) => return Err(error(414, "request target too long")),
    };
    Ok((admission, parsed))
}

pub(crate) fn serve_verified_context_wire<'a, 'r>(
    method: &str,
    raw_target: &str,
    fact: VerifiedRawReadFact<'a, 'r>,
    context: Option<&OpenedReadDependencies>,
) -> Result<Vec<u8>, OwnerGetReply> {
    let (admission, parsed) = verified_raw_request(method, raw_target, Some(fact))?;
    let pairs = parsed.query_pairs();
    let request = CanonicalReadRequest::from_parts(method, parsed.path, &pairs)
        .map_err(|_| error(400, "invalid request target"))?;
    crate::private_read_http::serve_private_context_wire(request, &admission, context)
}

#[path = "private_read_response_parts.rs"]
pub(crate) mod private_read_response_parts;

#[cfg(test)]
#[path = "verified_raw_analysis_policy_tests.rs"]
mod analysis_policy_tests;

#[cfg(test)]
#[path = "verified_raw_ai_preference_tests.rs"]
mod ai_preference_tests;

#[cfg(test)]
#[path = "verified_raw_send_preference_tests.rs"]
mod send_preference_tests;

#[cfg(test)]
#[path = "verified_raw_capability_preferences_tests.rs"]
mod capability_preferences_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        conversations::ConversationListRow,
        owner_read_router::{ListEffectError, ListRowEnrichment},
        phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError},
        verified_read_admission::{
            VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget,
        },
        AdmittedOwner, ReadStore,
    };
    use rusqlite::Connection;
    use serde_json::Value;
    use std::cell::Cell;

    struct Effects {
        list_calls: Cell<u32>,
        policy: Value,
    }

    impl ConversationListEffects for Effects {
        fn complete_list(
            &self,
            owner: &AdmittedOwner<'_>,
            rows: &[ConversationListRow],
        ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
            // External policy work is deliberately a synthetic effect only;
            // the actual scoped store rows and admission are exercised.
            assert_eq!(owner.user_id(), "fixture-a");
            self.list_calls.set(self.list_calls.get() + 1);
            Ok(rows
                .iter()
                .map(|row| {
                    assert_eq!(row.id, "same");
                    ListRowEnrichment {
                        conversation_id: row.id.clone(),
                        placeholder_replacement: Some("actual fixture text 😀".into()),
                        analysis_policy: self.policy.clone(),
                    }
                })
                .collect())
        }
    }

    impl PhoneHistoryEffects for Effects {
        fn complete_conversation_and_audio(
            &self,
            _: &AdmittedOwner<'_>,
            _: &str,
            _: &[Value],
        ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
            panic!("list route must not touch the phone effect")
        }
    }

    fn mask(read: bool) -> VerifiedCapabilityMask {
        VerifiedCapabilityMask {
            read,
            send: false,
            download: false,
        }
    }

    fn no_dependencies() -> Option<OwnerRouteDependencies<'static, Effects, Effects>> {
        None
    }

    #[test]
    fn exact_old_list_body_through_verified_raw_fact_and_real_store() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/private_read_http_list.json"
        ))
        .unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/private_read_http_list.sql"))
            .unwrap();
        let store = ReadStore { connection: db };
        let case = &fixture["cases"][0];
        let raw = format!(
            "{}?{}",
            fixture["route"].as_str().unwrap(),
            case["raw_query"].as_str().unwrap()
        );
        // The authority's expected selection comes independently from the
        // old Python fixture, never from our parser output.
        let pairs: Vec<_> = case["decoded_pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_str().unwrap(), p[1].as_str().unwrap()))
            .collect();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let decision = VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(true),
            target: VerifiedOwnerTarget::Conversations { query: &pairs },
        };
        let effects = Effects {
            list_calls: Cell::new(0),
            policy: case["python_response"]["body"]["conversations"][0]["analysis_policy"].clone(),
        };
        let reply = serve_verified_raw_read(
            "GET",
            &raw,
            Some(VerifiedRawReadFact::from_existing_authority(
                "GET", &raw, decision,
            )),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        );
        assert_eq!(
            reply,
            OwnerGetReply::Handled {
                status: 200,
                body: case["python_response"]["body"].clone()
            }
        );
        assert_eq!(effects.list_calls.get(), 1);
    }

    #[test]
    fn missing_refused_legacy_and_raw_mismatch_precede_parsing() {
        let malformed = "//invalid.example";
        assert_eq!(
            serve_verified_raw_read("GET", malformed, None, no_dependencies(), None),
            error(503, "read service unavailable")
        );
        for (decision, expected) in [
            (
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::ReadOnlyToken),
                error(403, "read_only_token"),
            ),
            (
                VerifiedReadDecision::UnsupportedLegacy,
                error(403, "forbidden"),
            ),
            (
                VerifiedReadDecision::Unavailable,
                error(503, "read service unavailable"),
            ),
        ] {
            let fact = VerifiedRawReadFact::from_existing_authority("GET", malformed, decision);
            assert_eq!(
                serve_verified_raw_read("GET", malformed, Some(fact), no_dependencies(), None),
                expected
            );
        }
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let pairs = [("source", "telegram")];
        let direct = || VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(true),
            target: VerifiedOwnerTarget::Conversations { query: &pairs },
        };
        // Same decoded semantics, different raw target: do not reuse authority.
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            "/v1/conversations?source=telegram",
            direct(),
        );
        assert_eq!(
            serve_verified_raw_read(
                "GET",
                "/v1/conversations?%73ource=telegram",
                Some(fact),
                no_dependencies(),
                None
            ),
            error(403, "forbidden")
        );
        let fact = VerifiedRawReadFact::from_existing_authority("GET", malformed, direct());
        assert_eq!(
            serve_verified_raw_read("GET", malformed, Some(fact), no_dependencies(), None),
            error(400, "invalid request target")
        );
        let target = "/v1/conversations?source=telegram";
        let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
        assert_eq!(
            serve_verified_raw_read("GET", target, Some(fact), no_dependencies(), None),
            error(503, "read service unavailable")
        );
    }

    #[test]
    fn exact_decoded_binding_and_capability_still_precede_store() {
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let effects = Effects {
            list_calls: Cell::new(0),
            policy: json!({}),
        };
        let deps = || {
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            })
        };
        let raw = "/v1/conversations?source=mail";
        let expected_pairs = [("source", "telegram")];
        let decision = VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(true),
            target: VerifiedOwnerTarget::Conversations {
                query: &expected_pairs,
            },
        };
        let fact = VerifiedRawReadFact::from_existing_authority("GET", raw, decision);
        // No schema: if a mismatched decoded binding attempted SQL, error
        // would be 500 instead of the existing admission refusal.
        assert_eq!(
            serve_verified_raw_read("GET", raw, Some(fact), deps(), None),
            error(403, "forbidden")
        );
        let raw = "/v1/conversations?conversation_ids=";
        let pairs = [("conversation_ids", "")];
        let decision = VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(false),
            target: VerifiedOwnerTarget::Conversations { query: &pairs },
        };
        let fact = VerifiedRawReadFact::from_existing_authority("GET", raw, decision);
        assert_eq!(
            serve_verified_raw_read("GET", raw, Some(fact), deps(), None),
            error(403, "read_capability_disabled")
        );
        assert_eq!(effects.list_calls.get(), 0);
    }

    #[test]
    fn exact_old_reading_preference_through_verified_raw_fact() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owner_reading_preference.json"
        ))
        .unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/owner_reading_preference.sql"))
            .unwrap();
        let store = ReadStore { connection: db };
        let effects = Effects {
            list_calls: Cell::new(0),
            policy: Value::Null,
        };
        for case in fixture.as_array().unwrap() {
            let raw = format!(
                "/v1/preferences/reading?{}",
                case["query"].as_str().unwrap()
            );
            let pairs: Vec<_> = case["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
                .collect();
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let fact = VerifiedRawReadFact::from_existing_authority(
                "GET",
                &raw,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: mask(case["read"].as_bool().unwrap()),
                    target: VerifiedOwnerTarget::ReadingPreference { query: &pairs },
                },
            );
            let reply = serve_verified_raw_read(
                "GET",
                &raw,
                Some(fact),
                Some(OwnerRouteDependencies {
                    store: &store,
                    list: &effects,
                    phone: &effects,
                }),
                None,
            );
            assert_eq!(
                reply,
                OwnerGetReply::Handled {
                    status: 200,
                    body: json!({"auto_read": case["auto_read"]}),
                }
            );
        }
        assert_eq!(effects.list_calls.get(), 0);
    }

    #[test]
    fn reading_preference_refuses_wrong_scope_before_storage() {
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        // Missing table distinguishes an actual SQL read (500) from refusal.
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let effects = Effects {
            list_calls: Cell::new(0),
            policy: Value::Null,
        };
        let raw = "/v1/preferences/reading?unknown=1";
        let bound = [("unknown", "1")];
        let wrong = [("unknown", "2")];
        let reply = |target| {
            let fact = VerifiedRawReadFact::from_existing_authority(
                "GET",
                raw,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: mask(true),
                    target,
                },
            );
            serve_verified_raw_read(
                "GET",
                raw,
                Some(fact),
                Some(OwnerRouteDependencies {
                    store: &store,
                    list: &effects,
                    phone: &effects,
                }),
                None,
            )
        };
        assert_eq!(
            reply(VerifiedOwnerTarget::Accounts { query: &bound }),
            error(403, "forbidden")
        );
        assert_eq!(
            reply(VerifiedOwnerTarget::ReadingPreference { query: &wrong }),
            error(403, "forbidden")
        );
        assert_eq!(
            reply(VerifiedOwnerTarget::ReadingPreference { query: &bound }),
            error(500, "reading preference unavailable")
        );
        assert_eq!(effects.list_calls.get(), 0);
    }

    #[test]
    fn runtime_metadata_keeps_its_existing_query_independent_gate() {
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let target = "/v1/runtime?ignored=1";
        let direct = || VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: mask(false),
            target: VerifiedOwnerTarget::Runtime,
        };
        let identity = RuntimeIdentity::default();
        let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
        assert_eq!(
            serve_verified_raw_read(
                "GET",
                target,
                Some(fact),
                no_dependencies(),
                Some(&identity)
            ),
            OwnerGetReply::Handled {
                status: 200,
                body: identity.public_fields()
            }
        );
        let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
        assert_eq!(
            serve_verified_raw_read("GET", target, Some(fact), no_dependencies(), None),
            error(503, "read service unavailable")
        );
        // The private wire projection consumes the same verified raw fact
        // and existing synthetic release metadata, never a request map.
        use super::private_read_response_parts::{serve_verified_read_response_parts, ReadResponseProjection, ResponseParts};
        use crate::verified_read_admission::outer_refusal_envelope::OrdinaryGetObservations;
        use crate::runtime_identity::ReleaseFileFacts;
        let release = format!("{{\"schema_version\":1,\"commit\":\"{}\",\"manifest_sha256\":\"{}\"}}", "a".repeat(40), "b".repeat(64));
        let verified = RuntimeIdentity::from_release_facts(Some(ReleaseFileFacts {
            regular_file: true, mode: 0o644, reported_size: release.len() as u64, bytes: release.as_bytes(),
        }));
        let verified_body = format!("{{\"schema_version\": 1, \"commit\": \"{}\", \"manifest_sha256\": \"{}\", \"verified\": true}}", "a".repeat(40), "b".repeat(64));
        for (identity, body) in [
            (&identity, "{\"schema_version\": 1, \"commit\": null, \"manifest_sha256\": null, \"verified\": false}"),
            (&verified, verified_body.as_str()),
        ] {
            let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
            assert_eq!(serve_verified_read_response_parts(
                "GET", target, Some(fact), &OrdinaryGetObservations::fictional_complete(target),
                no_dependencies(), Some(identity),
            ), ReadResponseProjection::Response(ResponseParts {
                status: 200,
                headers: vec![("Content-Type","application/json; charset=utf-8".into()), ("Content-Length",body.len().to_string())],
                body: body.as_bytes().to_vec(),
            }));
        }
        let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
        assert_eq!(serve_verified_read_response_parts(
            "GET", target, Some(fact), &OrdinaryGetObservations::fictional_complete(target),
            no_dependencies(), None,
        ), ReadResponseProjection::Unavailable);
        // Outer raw request binding remains exact despite query-independent metadata.
        let fact = VerifiedRawReadFact::from_existing_authority("GET", target, direct());
        assert_eq!(
            serve_verified_raw_read(
                "GET",
                "/v1/runtime?ignored=2",
                Some(fact),
                no_dependencies(),
                Some(&identity)
            ),
            error(403, "forbidden")
        );
    }
}

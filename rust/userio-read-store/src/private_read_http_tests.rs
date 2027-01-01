use super::*;
use crate::{
    conversations::ConversationListRow,
    owner_read_router::{ListEffectError, ListRowEnrichment},
    owner_read_service::{OwnerReadAdmission, OwnerReadError, OwnerReadRequest},
    phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError},
    runtime_identity::RuntimeMetadataDenied,
    AdmittedOwner,
};
use rusqlite::Connection;
use serde_json::Value;
use std::cell::Cell;

struct Gate<'a> {
    owner: &'a AdmittedOwner<'a>,
    allowed: bool,
    list_calls: Cell<u32>,
    runtime_calls: Cell<u32>,
}
impl<'a> OwnerReadAdmission<'a> for Gate<'a> {
    fn admit_owner_read(
        &self,
        _: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }
}
impl<'a> OwnerGetAdmission<'a> for Gate<'a> {
    fn admit_conversation_list(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        self.list_calls.set(self.list_calls.get() + 1);
        assert_eq!(query, &[("limit", "2")]);
        if self.allowed {
            Ok(self.owner)
        } else {
            Err(OwnerReadError::Denied)
        }
    }
    fn admit_phone_route(
        &self,
        _: &str,
        _: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }
}
impl RuntimeMetadataAdmission for Gate<'_> {
    fn admit_runtime_metadata_get(
        &self,
        method: &str,
        path: &str,
    ) -> Result<(), RuntimeMetadataDenied> {
        self.runtime_calls.set(self.runtime_calls.get() + 1);
        assert_eq!((method, path), ("GET", "/v1/runtime"));
        if self.allowed {
            Ok(())
        } else {
            Err(RuntimeMetadataDenied::Unauthorized)
        }
    }
}

struct Effects(Cell<u32>);
impl ConversationListEffects for Effects {
    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        assert_eq!(owner.user_id(), "fixture-a");
        self.0.set(self.0.get() + 1);
        Ok(rows
            .iter()
            .map(|row| ListRowEnrichment {
                conversation_id: row.id.clone(),
                placeholder_replacement: row
                    .preview
                    .as_deref()
                    .filter(|preview| preview.starts_with('[') && preview.ends_with(']'))
                    .map(|_| "fixture replacement".into()),
                analysis_policy: json!({"fixture":true}),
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
        panic!("no phone effect in these synthetic routes")
    }
}

fn gate<'a>(owner: &'a AdmittedOwner<'a>, allowed: bool) -> Gate<'a> {
    Gate {
        owner,
        allowed,
        list_calls: Cell::new(0),
        runtime_calls: Cell::new(0),
    }
}
fn fixture_store() -> ReadStore {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(include_str!("../tests/fixtures/owner_read_router.sql"))
        .unwrap();
    ReadStore { connection: c }
}

#[test]
fn canonical_boundary_never_decodes_or_rewrites_path_or_query() {
    for invalid in [
        "",
        "http://local/v1/runtime",
        "//local/v1/runtime",
        "/v1/runtime?x=1",
        "/v1/runtime#x",
        "/v1/\n",
    ] {
        assert!(CanonicalReadRequest::from_parts("GET", invalid, &[]).is_err());
    }
    let raw = "/v1/conversations/fixture%252fphone/phone-history";
    let query = [("a", "x"), ("a", "y"), ("q", "")];
    let request = CanonicalReadRequest::from_parts("GET", raw, &query).unwrap();
    assert_eq!(request.path, raw);
    assert_eq!(request.decoded_query, &query);
}

#[test]
fn missing_dependencies_and_denied_admission_never_read_or_fall_back() {
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let no = gate(&owner, false);
    let e = Effects(Cell::new(0));
    // No schema: even accidental SQLite access must not turn denial into another result.
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let deps = || OwnerRouteDependencies {
        store: &blank,
        list: &e,
        phone: &e,
    };
    let request =
        || CanonicalReadRequest::from_parts("GET", "/v1/conversations", &[("limit", "2")]).unwrap();
    assert_eq!(
        serve_private_read::<Gate<'_>, Effects, Effects>(request(), None, Some(deps()), None),
        error(503, "read service unavailable")
    );
    assert_eq!(
        serve_private_read::<Gate<'_>, Effects, Effects>(request(), Some(&no), None, None),
        error(503, "read service unavailable")
    );
    assert_eq!(no.list_calls.get(), 0);
    assert_eq!(
        serve_private_read(request(), Some(&no), Some(deps()), None),
        error(403, "forbidden")
    );
    assert_eq!(no.list_calls.get(), 1);
    assert_eq!(e.0.get(), 0);
    assert_eq!(
        serve_private_read(
            CanonicalReadRequest::from_parts("GET", "/mcp", &[]).unwrap(),
            Some(&no),
            Some(deps()),
            None
        ),
        error(404, "route not available")
    );
    assert_eq!(
        serve_private_read(
            CanonicalReadRequest::from_parts("POST", "/v1/conversations", &[]).unwrap(),
            Some(&no),
            Some(deps()),
            None
        ),
        error(405, "method not allowed")
    );
    assert_eq!(no.list_calls.get(), 1);
}

#[test]
fn real_router_projection_and_runtime_identity_keep_separate_dependencies() {
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let yes = gate(&owner, true);
    let no = gate(&owner, false);
    let e = Effects(Cell::new(0));
    let store = fixture_store();
    let deps = || OwnerRouteDependencies {
        store: &store,
        list: &e,
        phone: &e,
    };
    let request =
        CanonicalReadRequest::from_parts("GET", "/v1/conversations", &[("limit", "2")]).unwrap();
    let expected = route_owner_get(
        &store,
        &yes,
        &e,
        &e,
        "GET",
        "/v1/conversations",
        &[("limit", "2")],
    );
    let actual = serve_private_read(request, Some(&yes), Some(deps()), None);
    assert_eq!(actual, expected);
    assert!(matches!(actual, OwnerGetReply::Handled { status: 200, .. }));
    assert_eq!(e.0.get(), 2);

    let runtime = RuntimeIdentity::from_release_facts(None);
    let request = || CanonicalReadRequest::from_parts("GET", "/v1/runtime", &[]).unwrap();
    assert_eq!(
        serve_private_read::<Gate<'_>, Effects, Effects>(request(), Some(&yes), None, None),
        error(503, "read service unavailable")
    );
    assert_eq!(yes.runtime_calls.get(), 0);
    assert_eq!(
        serve_private_read::<Gate<'_>, Effects, Effects>(
            request(),
            Some(&no),
            None,
            Some(&runtime)
        ),
        error(401, "unauthorized")
    );
    assert_eq!(
        serve_private_read::<Gate<'_>, Effects, Effects>(
            request(),
            Some(&yes),
            None,
            Some(&runtime)
        ),
        route_runtime_get(&yes, &runtime, "GET", "/v1/runtime")
    );
    assert_eq!(e.0.get(), 2);
}

/// Only this synthetic fixture gate may use the test owner's string. The
/// production entry point receives an already trusted adapter, never this test.
struct ListFixtureGate<'a, 'q> {
    owner: &'a AdmittedOwner<'a>,
    query: &'q [(&'q str, &'q str)],
    disabled: bool,
    calls: Cell<u32>,
}
impl<'a> OwnerReadAdmission<'a> for ListFixtureGate<'a, '_> {
    fn admit_owner_read(
        &self,
        _: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }
}
impl<'a> OwnerGetAdmission<'a> for ListFixtureGate<'a, '_> {
    fn admit_conversation_list(
        &self,
        query: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        assert_eq!(query, self.query);
        self.calls.set(self.calls.get() + 1);
        if self.disabled {
            Err(OwnerReadError::ReadCapabilityDisabled)
        } else {
            Ok(self.owner)
        }
    }
    fn admit_phone_route(
        &self,
        _: &str,
        _: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        Err(OwnerReadError::Denied)
    }
}
impl RuntimeMetadataAdmission for ListFixtureGate<'_, '_> {
    fn admit_runtime_metadata_get(&self, _: &str, _: &str) -> Result<(), RuntimeMetadataDenied> {
        Err(RuntimeMetadataDenied::Unauthorized)
    }
}
struct ListFixtureEffects(Cell<u32>);
impl ConversationListEffects for ListFixtureEffects {
    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        assert_eq!(owner.user_id(), "fixture-a");
        self.0.set(self.0.get() + 1);
        // Only the two external enrichment effects are fixture-supplied;
        // every list row/identity/account/timestamp is the real scoped store result.
        Ok(rows.iter().map(|row| {
            assert_eq!(row.id,"same");
            ListRowEnrichment {
                conversation_id: row.id.clone(),
                placeholder_replacement: Some("actual fixture text 😀".into()),
                analysis_policy: json!({"conversation_id":"same","source":"telegram",
                    "account_ref":"telegram:10","peer_id":"20","chat_name":"local",
                    "conversation_kind":"direct","action":"allow","reason":"fixture rule",
                    "allowed":true,"account_ai_disabled":false,"effective_action":"allow","policy_revision":7}),
            }
        }).collect())
    }
}
impl PhoneHistoryEffects for ListFixtureEffects {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        panic!("no phone effect in list fixture")
    }
}

#[test]
fn actual_legacy_owner_get_fixtures_match_native_private_composition() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/private_read_http_list.json"
    ))
    .unwrap();
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/private_read_http_list.sql"))
        .unwrap();
    let store = ReadStore { connection };
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 5);
    for case in cases {
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let pairs = case["decoded_pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect::<Vec<_>>();
        let name = case["name"].as_str().unwrap();
        let gate = ListFixtureGate {
            owner: &owner,
            query: &pairs,
            disabled: name == "read-disabled-before-bad-query",
            calls: Cell::new(0),
        };
        let effects = ListFixtureEffects(Cell::new(0));
        let request =
            CanonicalReadRequest::from_parts("GET", fixture["route"].as_str().unwrap(), &pairs)
                .unwrap();
        let actual = serve_private_read(
            request,
            Some(&gate),
            Some(OwnerRouteDependencies {
                store: &store,
                list: &effects,
                phone: &effects,
            }),
            None,
        );
        let expected = &case["python_response"];
        assert_eq!(
            actual,
            OwnerGetReply::Handled {
                status: expected["status"].as_u64().unwrap() as u16,
                body: expected["body"].clone()
            },
            "{name}"
        );
        assert_eq!(gate.calls.get(), 1, "{name}");
        if expected["status"] != 200 {
            assert_eq!(effects.0.get(), 0, "{name}");
        }
    }
}

// Composed raw-target acceptance, test-only.
include!("private_read_raw_target_tests.rs");

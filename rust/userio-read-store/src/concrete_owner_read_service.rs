//! Private concrete assembly for existing owner list/accounts and verified metadata.
//! The opened store and trusted direct-owner decision remain mandatory.
//! No credential binding, provider, public listener or readiness transition.

use crate::{
    owner_account_read_effects::PublicAccountReadEffects,
    owner_list_read_effects::ScopedConversationListEffects,
    owner_read_router::{is_analysis_policy_path, OwnerGetReply},
    phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError, PhoneHistoryEffects},
    private_read_service::{BoundReadEffects, PrivateReadService},
    verified_raw_read::VerifiedRawReadFact,
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner,
};
use serde_json::Value;

/// The combined private adapter's trait bundle includes phone effects. This
/// explicitly unavailable implementation is never a successful substitute.
/// The concrete list/accounts composition never supplies *any* owner
/// dependencies to a phone or other unsupported path.
struct UnavailablePhoneEffects;
impl PhoneHistoryEffects for UnavailablePhoneEffects {
    fn complete_conversation_and_audio(
        &self,
        _: &AdmittedOwner<'_>,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        Err(PhoneHistoryEffectError)
    }
}

impl PrivateReadService {
    /// Construct both actual public read effects from this instance's store.
    /// The capability fact must be supplied by the existing verified owner
    /// decision, never inferred from request fields or database rows.
    /// Only existing literal list/accounts, verified owner preference paths,
    /// and the existing analysis-policy classifier receive these dependencies.
    /// Both metadata families use only the same opened store, not list or
    /// phone effects. Recognizing the raw route is not admission: exact
    /// verified raw/decoded selection and read-capability checks still run
    /// inside the unchanged dispatcher. Unsupported paths keep absent
    /// dependencies and independent runtime metadata behavior.
    pub(crate) fn serve_concrete_owner_reads<'a, 'r>(
        &self,
        method: &str,
        raw_target: &str,
        fact: Option<VerifiedRawReadFact<'a, 'r>>,
        read: ReadCapabilityFact,
    ) -> OwnerGetReply {
        let path = raw_target
            .split_once('?')
            .map_or(raw_target, |(path, _)| path);
        if method != "GET"
            || (!matches!(
                path,
                "/v1/conversations"
                    | "/v1/accounts"
                    | "/v1/preferences/reading"
                    | "/v1/preferences/ai"
                    | "/v1/preferences/send"
                    | "/v1/preferences/capabilities"
            ) && !is_analysis_policy_path(path))
        {
            return self.serve(
                method,
                raw_target,
                fact,
                None::<
                    BoundReadEffects<
                        '_,
                        PublicAccountReadEffects<'_, ScopedConversationListEffects<'_>>,
                        UnavailablePhoneEffects,
                    >,
                >,
            );
        }
        let store = self.store();
        let conversations = ScopedConversationListEffects { store, read };
        let accounts = PublicAccountReadEffects {
            store,
            conversations: &conversations,
        };
        let phone = UnavailablePhoneEffects;
        self.serve(
            method,
            raw_target,
            fact,
            Some(BoundReadEffects::for_existing_store(
                store, &accounts, &phone,
            )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        read_startup_config::{ReadDependencyState, ReadStartupConfig},
        read_startup_dependencies::open_read_dependencies,
        verified_read_admission::{
            VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget, VerifiedReadDecision,
        },
    };
    use rusqlite::Connection;
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "userio-concrete-owner-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture directory: {e}"),
                }
            }
        }
        fn service(&self, dependent: bool) -> PrivateReadService {
            let path = self.0.join("fixture.sqlite");
            let db = Connection::open(&path).unwrap();
            db.execute_batch(include_str!("../tests/fixtures/private_read_http_list.sql"))
                .unwrap();
            // The shared fixture ends query_only=ON. Only this disposable
            // setup connection may extend it; close it before the actual
            // service opens the completed file read-only.
            db.execute_batch("PRAGMA query_only=OFF;").unwrap();
            // The existing list fixture has the minimal public provider join.
            // Extend only this synthetic database with public account columns
            // and the independent phone/account metadata reference rows. No
            // credential_ref column exists, so any accidental read fails.
            db.execute_batch("
                ALTER TABLE provider_accounts ADD COLUMN can_read INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE provider_accounts ADD COLUMN can_reply INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE provider_accounts ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
                INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,enabled)
                VALUES ('fixture-a','phone:sip:fixture','phone','Fixture phone',1,0,1),
                       ('fixture-b','phone:sip:fixture','phone','Foreign phone',1,1,1),
                       ('fixture-b','foreign-dependent','gmail','Foreign dependent',1,1,1);
                INSERT INTO conversations VALUES
                    ('fixture-a','phone-fixture','phone','fixture phone','phone-id',12.5,'phone:sip:fixture','fixture','direct'),
                    ('fixture-b','phone-fixture','phone','foreign phone','foreign-id',999,'phone:sip:fixture','fixture','direct');
                INSERT INTO messages VALUES
                    ('fixture-a','phone','phone-msg','phone-fixture','fixture',12.5,'incoming',NULL,NULL,NULL),
                    ('fixture-b','phone','phone-msg','phone-fixture','foreign',999,'incoming',NULL,NULL,NULL);
            ").unwrap();
            if dependent {
                db.execute_batch("INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,enabled)
                    VALUES ('fixture-a','own-dependent','gmail','Dependent fixture',1,1,1);").unwrap();
            }
            drop(db);
            let config = ReadStartupConfig::parse(Some(path.to_str().unwrap()), Some("")).unwrap();
            PrivateReadService::from_opened(open_read_dependencies(&config).unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mask(read: bool) -> VerifiedCapabilityMask {
        VerifiedCapabilityMask {
            read,
            send: false,
            download: false,
        }
    }
    fn error(status: u16, message: &str) -> OwnerGetReply {
        OwnerGetReply::Handled {
            status,
            body: json!({"error":message}),
        }
    }

    #[test]
    fn actual_list_and_account_effects_use_one_opened_readonly_store() {
        let f = Fixture::new();
        let service = f.service(false);
        let store = service.store();
        assert!(store.connection.is_readonly("main").unwrap());
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/private_read_http_list.json"
        ))
        .unwrap();
        let case = &reference["cases"][0];
        let raw = format!(
            "{}?{}",
            reference["route"].as_str().unwrap(),
            case["raw_query"].as_str().unwrap()
        );
        let pairs: Vec<_> = case["decoded_pairs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_str().unwrap(), p[1].as_str().unwrap()))
            .collect();
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let list_fact = || {
            VerifiedRawReadFact::from_existing_authority(
                "GET",
                &raw,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: mask(true),
                    target: VerifiedOwnerTarget::Conversations { query: &pairs },
                },
            )
        };
        assert_eq!(
            service.serve_concrete_owner_reads(
                "GET",
                &raw,
                Some(list_fact()),
                ReadCapabilityFact::Enabled
            ),
            OwnerGetReply::Handled {
                status: 200,
                body: case["python_response"]["body"].clone()
            }
        );
        let account = "/v1/accounts";
        for read in [true, false] {
            let fact = VerifiedRawReadFact::from_existing_authority(
                "GET",
                account,
                VerifiedReadDecision::DirectOwner {
                    owner: &owner,
                    capabilities: mask(read),
                    target: VerifiedOwnerTarget::Accounts { query: &[] },
                },
            );
            let expected_capabilities = if read { json!(["read"]) } else { json!([]) };
            assert_eq!(
                service.serve_concrete_owner_reads(
                    "GET",
                    account,
                    Some(fact),
                    if read {
                        ReadCapabilityFact::Enabled
                    } else {
                        ReadCapabilityFact::Disabled
                    }
                ),
                OwnerGetReply::Handled {
                    status: 200,
                    body: json!({"accounts":[{
                        "id":"phone:sip:fixture","provider":"phone","display_name":"Fixture phone",
                        "capabilities":expected_capabilities,"enabled":true,"source":"phone",
                        "last_message_at":12.5,"can_disconnect":true,"disconnect_reason":""
                    }]})
                }
            );
        }
        assert!(std::ptr::eq(store, service.store()));
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(
            service.serve_concrete_owner_reads(
                "GET",
                &raw,
                Some(list_fact()),
                ReadCapabilityFact::Unverified
            ),
            error(500, "conversation list unavailable")
        );
    }

    #[test]
    fn missing_binding_fact_refuses_entire_account_projection_and_phone_unavailable() {
        let f = Fixture::new();
        let service = f.service(true);
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let account = "/v1/accounts";
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            account,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(true),
                target: VerifiedOwnerTarget::Accounts { query: &[] },
            },
        );
        assert_eq!(
            service.serve_concrete_owner_reads(
                "GET",
                account,
                Some(fact),
                ReadCapabilityFact::Enabled
            ),
            error(500, "account list unavailable")
        );
        // Specific phone target deliberately points at a non-phone row. If
        // phone SQL were reached it would report a wrong source, not missing
        // dependencies. This route never receives concrete read effects.
        let path = "/v1/conversations/same/phone-history";
        let raw = "/v1/conversations/same/phone-history?before=m3";
        let pairs = [("before", "m3")];
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: mask(true),
                target: VerifiedOwnerTarget::PhoneHistory {
                    raw_path: path,
                    decoded_conversation: Some("same"),
                    query: &pairs,
                },
            },
        );
        assert_eq!(
            service.serve_concrete_owner_reads("GET", raw, Some(fact), ReadCapabilityFact::Enabled),
            error(503, "read service unavailable")
        );
        let refusal = VerifiedRawReadFact::from_existing_authority(
            "GET",
            raw,
            VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
        );
        assert_eq!(
            service.serve_concrete_owner_reads(
                "GET",
                raw,
                Some(refusal),
                ReadCapabilityFact::Enabled
            ),
            error(401, "unauthorized")
        );
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
    }
}

use super::*;
use crate::phone_history_handler::{PhoneAudioOutput, PhoneHistoryEffectError};
use rusqlite::Connection;
use std::cell::Cell;

struct Gate<'a> {
    owner: &'a AdmittedOwner<'a>,
    decoded_owner: Option<&'a AdmittedOwner<'a>>,
    enabled: bool,
    raw_phone_calls: Cell<u32>,
    decoded_phone_calls: Cell<u32>,
}
impl<'a> OwnerReadAdmission<'a> for Gate<'a> {
    fn admit_owner_read(
        &self,
        request: &OwnerReadRequest<'_>,
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        self.decoded_phone_calls
            .set(self.decoded_phone_calls.get() + 1);
        if !self.enabled {
            return Err(OwnerReadError::ReadCapabilityDisabled);
        }
        match request {
            OwnerReadRequest::PhoneHistory {
                conversation_id: "old",
                ..
            } => Ok(self.decoded_owner.unwrap_or(self.owner)),
            _ => Err(OwnerReadError::Denied),
        }
    }
}
impl<'a> OwnerGetAdmission<'a> for Gate<'a> {
    fn admit_conversation_list(
        &self,
        _: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        if self.enabled {
            Ok(self.owner)
        } else {
            Err(OwnerReadError::ReadCapabilityDisabled)
        }
    }
    fn admit_phone_route(
        &self,
        _: &str,
        _: &[(&str, &str)],
    ) -> Result<&'a AdmittedOwner<'a>, OwnerReadError> {
        self.raw_phone_calls.set(self.raw_phone_calls.get() + 1);
        if self.enabled {
            Ok(self.owner)
        } else {
            Err(OwnerReadError::ReadCapabilityDisabled)
        }
    }
}
struct Effects {
    list_calls: Cell<u32>,
    phone_calls: Cell<u32>,
    corrupt: bool,
}
impl ConversationListEffects for Effects {
    fn complete_list(
        &self,
        owner: &AdmittedOwner<'_>,
        rows: &[ConversationListRow],
    ) -> Result<Vec<ListRowEnrichment>, ListEffectError> {
        assert_eq!(owner.user_id(), "fixture-a");
        self.list_calls.set(self.list_calls.get() + 1);
        Ok(rows
            .iter()
            .map(|row| ListRowEnrichment {
                conversation_id: if self.corrupt {
                    "foreign".into()
                } else {
                    row.id.clone()
                },
                placeholder_replacement: Some("fixture replacement".into()),
                analysis_policy: json!({"fixture":true}),
            })
            .collect())
    }
}
impl PhoneHistoryEffects for Effects {
    fn complete_conversation_and_audio(
        &self,
        owner: &AdmittedOwner<'_>,
        id: &str,
        rows: &[Value],
    ) -> Result<Vec<PhoneAudioOutput>, PhoneHistoryEffectError> {
        assert_eq!(owner.user_id(), "fixture-a");
        assert_eq!(id, "old");
        self.phone_calls.set(self.phone_calls.get() + 1);
        Ok(rows
            .iter()
            .map(|row| PhoneAudioOutput {
                message_id: row["message_id"].as_str().unwrap().into(),
                call_audio: None,
            })
            .collect())
    }
}
fn effects(corrupt: bool) -> Effects {
    Effects {
        list_calls: Cell::new(0),
        phone_calls: Cell::new(0),
        corrupt,
    }
}
#[test]
fn decoded_route_and_query_edges() {
    for (raw, expected) in [
        (
            "/v1/conversations//old%2Fpart+%FF//phone-history",
            "old/part+�",
        ),
        ("/v1/conversations/%252F/phone-history", "%2F"),
        ("/v1/conversations/%GZ/phone-history", "%GZ"),
        ("/v1/conversations/phone-history", "phone-history"),
    ] {
        assert_eq!(decoded_phone_id(raw).as_deref(), Some(expected));
    }
    assert_eq!(
        parse_list_query(&[("source", "\u{001c}Mail\u{001f}")])
            .unwrap()
            .source
            .as_deref(),
        Some("mail")
    );
    let q = parse_list_query(&[
        ("source", ""),
        ("source", " Mail "),
        ("exact_source", "YES"),
        ("account_ref", " account "),
        ("conversation_ids", "a,b,a"),
    ])
    .unwrap();
    assert_eq!(
        q,
        ListQuery {
            source: Some("mail".into()),
            exact_source: true,
            account_ref: Some("account".into()),
            conversation_ids: Some(vec!["a".into(), "b".into()])
        }
    );
    for pairs in [
        vec![("conversation_ids", "")],
        vec![("conversation_ids", "a"), ("conversation_ids", "b")],
        vec![("conversation_ids", "a/b")],
    ] {
        assert_eq!(parse_list_query(&pairs), Err("invalid conversation_ids"));
    }
}
#[test]
fn admitted_route_list_and_phone_require_real_scoped_store_and_effects() {
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let yes = Gate {
        owner: &owner,
        decoded_owner: None,
        enabled: true,
        raw_phone_calls: Cell::new(0),
        decoded_phone_calls: Cell::new(0),
    };
    let no = Gate {
        owner: &owner,
        decoded_owner: None,
        enabled: false,
        raw_phone_calls: Cell::new(0),
        decoded_phone_calls: Cell::new(0),
    };
    let e = effects(false);
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert_eq!(
        route_owner_get(
            &blank,
            &no,
            &e,
            &e,
            "GET",
            "/v1/conversations",
            &[("conversation_ids", "")]
        ),
        error(403, "read_capability_disabled")
    );
    assert_eq!(
        route_owner_get(
            &blank,
            &yes,
            &e,
            &e,
            "GET",
            "/v1/conversations",
            &[("conversation_ids", "")]
        ),
        error(400, "invalid conversation_ids")
    );
    assert_eq!(
        route_owner_get(&blank, &yes, &e, &e, "GET", "/v1/conversations", &[]),
        unavailable()
    );
    assert_eq!(
        route_owner_get(&blank, &yes, &e, &e, "POST", "/v1/conversations", &[]),
        OwnerGetReply::Unhandled
    );
    assert_eq!(
        route_owner_get(&blank, &yes, &e, &e, "GET", "/v1/conversations/id", &[]),
        OwnerGetReply::Unhandled
    );
    assert_eq!(e.list_calls.get(), 0);
    // Malformed percent input plus invalid query cannot get to decoded
    // admission, SQL or enrichment on raw route denial.
    assert_eq!(
        route_owner_get(
            &blank,
            &no,
            &e,
            &e,
            "GET",
            "/v1/conversations/%FF%GZ/phone-history",
            &[]
        ),
        error(403, "read_capability_disabled")
    );
    assert_eq!(no.raw_phone_calls.get(), 1);
    assert_eq!(no.decoded_phone_calls.get(), 0);
    assert_eq!(e.phone_calls.get(), 0);
    let other = AdmittedOwner::from_admission("fixture-b").unwrap();
    let mismatched = Gate {
        owner: &owner,
        decoded_owner: Some(&other),
        enabled: true,
        raw_phone_calls: Cell::new(0),
        decoded_phone_calls: Cell::new(0),
    };
    assert_eq!(
        route_owner_get(
            &blank,
            &mismatched,
            &e,
            &e,
            "GET",
            "/v1/conversations/old/phone-history",
            &[]
        ),
        error(403, "forbidden")
    );
    assert_eq!(mismatched.raw_phone_calls.get(), 1);
    assert_eq!(mismatched.decoded_phone_calls.get(), 1);
    assert_eq!(e.phone_calls.get(), 0);
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/phone_history_response.sql"))
        .unwrap();
    let phone = ReadStore { connection };
    let reply = route_owner_get(
        &phone,
        &yes,
        &e,
        &e,
        "GET",
        "/v1/conversations/%6Fld/phone-history",
        &[("before", "m3"), ("limit", "2")],
    );
    assert!(matches!(reply, OwnerGetReply::Handled { status: 200, .. }));
    assert_eq!(e.phone_calls.get(), 1);
    assert_eq!(yes.raw_phone_calls.get(), 1);
    assert_eq!(yes.decoded_phone_calls.get(), 1);
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/owner_read_router.sql"))
        .unwrap();
    let list = ReadStore { connection };
    let params = [
        ("source", "telegram"),
        ("account_ref", "telegram:10"),
        ("conversation_ids", "same"),
    ];
    let reply = route_owner_get(&list, &yes, &e, &e, "GET", "/v1/conversations", &params);
    let OwnerGetReply::Handled { status: 200, body } = reply else {
        panic!("list failed")
    };
    assert_eq!(body["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(body["conversations"][0]["id"], "same");
    assert_eq!(body["conversations"][0]["sender"], "local");
    assert_eq!(body["conversations"][0]["preview"], "fixture replacement");
    assert_eq!(e.list_calls.get(), 1);
    let bad = effects(true);
    assert_eq!(
        route_owner_get(&list, &yes, &bad, &e, "GET", "/v1/conversations", &params),
        unavailable()
    );
}

//! Test-only owned memory fixture. One deferred read snapshot contains the
//! exact stored legacy message and validated current poll aggregate. No
//! conversion from arbitrary Connection and no active external route.
use super::message_field::{
    check_fact, read_field_from_snapshot, FieldError, PollField, VerifiedMessageRead,
};
#[path = "poll_message_metadata_fixture.rs"]
mod metadata;
#[path = "poll_task_association_fixture.rs"]
mod task_association;
use metadata::{project_metadata, MetadataFact};
use rusqlite::{named_params, Connection, OptionalExtension};
use serde_json::{json, Value};

struct Fixture {
    connection: Connection,
}
#[derive(Debug, PartialEq)]
struct Projected {
    envelope: Value,
    current_observation: bool,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(include_str!("../tests/fixtures/poll_message_snapshot.sql"))?;
        let schema = include_str!("../tests/fixtures/poll_observations_v1.sql")
            .split_once("-- upsert\n")
            .unwrap()
            .0;
        connection.execute_batch(schema)?;
        connection.execute_batch(include_str!("../tests/fixtures/poll_message_metadata.sql"))?;
        connection.execute_batch(include_str!("../tests/fixtures/poll_task_association.sql"))?;
        Ok(Self { connection })
    }

    fn project(&self, fact: &VerifiedMessageRead<'_>) -> Result<Option<Projected>, FieldError> {
        self.project_inner(fact, None)
    }

    fn enriched(
        &self,
        fact: &VerifiedMessageRead<'_>,
        metadata: &MetadataFact<'_>,
    ) -> Result<Option<Projected>, FieldError> {
        self.project_inner(fact, Some(metadata))
    }

    fn project_inner(
        &self,
        fact: &VerifiedMessageRead<'_>,
        metadata: Option<&MetadataFact<'_>>,
    ) -> Result<Option<Projected>, FieldError> {
        check_fact(fact)?;
        let db = &self.connection;
        let unavailable = |e| FieldError::Storage(super::PollStoreError::Storage(e));
        let query_only: i64 = db
            .query_row("PRAGMA query_only", [], |r| r.get(0))
            .map_err(unavailable)?;
        if query_only != 1 {
            return Err(FieldError::Refused);
        }
        let tx = db.unchecked_transaction().map_err(unavailable)?;
        let scope = fact.binding.scope;
        let message: Option<Value>=tx.query_row(
            "SELECT m.source,m.message_id,m.conversation_id,m.sender,m.body,m.direction,
                    m.received_at,m.seen_at,m.edited_at,m.provider_read,m.provider_reply_to,m.provider_thread_id
             FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
             WHERE m.user_id=:user AND m.source=:channel AND m.message_id=:id
               AND m.conversation_id=:conversation AND m.deleted_at IS NULL
               AND c.source=:channel AND c.account_ref=:account AND c.peer_id=:peer",
            named_params!{":user":scope.user_id,":channel":scope.channel,":id":scope.message_id,
                ":conversation":scope.conversation_id,":account":scope.account_ref,":peer":scope.peer_id},
            |r| {
                let body: String=r.get(4)?;
                Ok(json!({"source":r.get::<_,String>(0)?,"message_id":r.get::<_,String>(1)?,
                    "conversation_id":r.get::<_,String>(2)?,"sender":r.get::<_,String>(3)?,
                    "body":body.chars().take(65_536).collect::<String>(),"direction":r.get::<_,String>(5)?,
                    "received_at":r.get::<_,f64>(6)?,"seen_at":r.get::<_,Option<f64>>(7)?,
                    "edited_at":r.get::<_,Option<f64>>(8)?,"provider_read":r.get::<_,Option<i64>>(9)?,
                    "provider_reply_to":r.get::<_,String>(10)?,"provider_thread_id":r.get::<_,String>(11)?}))
            }).optional().map_err(unavailable)?;
        let Some(mut message) = message else {
            return Ok(None);
        };
        if message["received_at"].as_f64() != Some(fact.message_at) {
            return Err(FieldError::Refused);
        }
        let current_observation = match read_field_from_snapshot(&tx, fact)? {
            PollField::NoCurrentObservation => false,
            PollField::Field(field) => {
                message
                    .as_object_mut()
                    .ok_or(FieldError::Refused)?
                    .insert("poll".to_string(), field["poll"].clone());
                true
            }
        };
        let delivery = metadata
            .map(|m| project_metadata(&tx, fact, m, &mut message))
            .transpose()?;
        tx.commit().map_err(unavailable)?;
        let mut envelope = json!({"ok":true,"message":message});
        if let Some(delivery) = delivery {
            envelope["media_delivery"] = delivery;
        }
        Ok(Some(Projected {
            envelope,
            current_observation,
        }))
    }
}

#[test]
fn same_snapshot_only_current_aggregate_and_legacy_fields() {
    use super::{CanonicalProviderBinding, PollObservationScope};
    use crate::AdmittedOwner;
    let fixture = Fixture::new().unwrap();
    let owner = AdmittedOwner::from_admission("synthetic-owner").unwrap();
    let scope = PollObservationScope {
        user_id: "synthetic-owner",
        channel: "telegram",
        message_id: "legacy:77",
        conversation_id: "synthetic-room",
        account_ref: "telegram:123",
        peer_id: "synthetic-group",
        provider_message_id: "77",
    };
    let binding = CanonicalProviderBinding { scope };
    let mut fact = VerifiedMessageRead {
        owner: &owner,
        tool: "userio.channels.read",
        channel: scope.channel,
        message_id: scope.message_id,
        conversation_id: scope.conversation_id,
        account_ref: scope.account_ref,
        message_at: 1700000077.0,
        read_allowed: true,
        ignored: false,
        binding: &binding,
    };
    let db = &fixture.connection;
    assert!(matches!(fixture.project(&fact), Err(FieldError::Refused)));
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let absent = fixture.project(&fact).unwrap().unwrap();
    assert!(!absent.current_observation);
    assert!(absent.envelope["message"].get("poll").is_none());
    db.execute_batch("PRAGMA query_only=OFF; INSERT INTO poll_observations_v1 VALUES ('synthetic-owner','telegram','legacy:77','synthetic-room','telegram:123','synthetic-group','77',1700000077,1700000090,'{\"question\":\"Q\",\"options\":[{\"text\":\"A\",\"votes\":0},{\"text\":\"B\",\"votes\":null}],\"total_voters\":null}'); PRAGMA query_only=ON;").unwrap();
    let present = fixture.project(&fact).unwrap().unwrap();
    assert!(present.current_observation);
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/poll_message_snapshot.json")).unwrap();
    assert_eq!(present.envelope, expected);
    assert!(db
        .execute("UPDATE messages SET body='forbidden'", [])
        .is_err());
    fact.message_at = 1700000078.0;
    assert!(matches!(fixture.project(&fact), Err(FieldError::Refused)));
    fact.message_at = 1700000077.0;
    fact.read_allowed = false;
    assert!(matches!(fixture.project(&fact), Err(FieldError::Refused)));
    fact.read_allowed = true;
    db.execute_batch(
        "PRAGMA query_only=OFF; UPDATE messages SET received_at=1700000078; PRAGMA query_only=ON;",
    )
    .unwrap();
    fact.message_at = 1700000078.0;
    let stale = fixture.project(&fact).unwrap().unwrap();
    assert!(!stale.current_observation);
    assert!(stale.envelope["message"].get("poll").is_none());
    fact.account_ref = "unrelated";
    assert!(matches!(fixture.project(&fact), Err(FieldError::Refused)));
}

#[test]
fn metadata_only_order_legacy_author_and_explicit_missing_effect_refusal() {
    use super::{CanonicalProviderBinding, PollObservationScope};
    use crate::AdmittedOwner;
    use metadata::Association;
    let fixture = Fixture::new().unwrap();
    fixture
        .connection
        .execute_batch(include_str!(
            "../tests/fixtures/poll_message_metadata_rows.sql"
        ))
        .unwrap();
    fixture
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
    let owner = AdmittedOwner::from_admission("synthetic-owner").unwrap();
    let scope = PollObservationScope {
        user_id: "synthetic-owner",
        channel: "telegram",
        message_id: "legacy:77",
        conversation_id: "synthetic-room",
        account_ref: "telegram:123",
        peer_id: "synthetic-group",
        provider_message_id: "77",
    };
    let binding = CanonicalProviderBinding { scope };
    let fact = VerifiedMessageRead {
        owner: &owner,
        tool: "userio.channels.read",
        channel: scope.channel,
        message_id: scope.message_id,
        conversation_id: scope.conversation_id,
        account_ref: scope.account_ref,
        message_at: 1700000077.0,
        read_allowed: true,
        ignored: false,
        binding: &binding,
    };
    let mut metadata = MetadataFact {
        request: &fact,
        include_images: false,
        association: Association::Unavailable,
    };
    assert!(matches!(
        fixture.enriched(&fact, &metadata),
        Err(FieldError::Refused)
    ));
    metadata.association = Association::ObserveStored;
    let projected = fixture.enriched(&fact, &metadata).unwrap().unwrap();
    assert!(!projected.current_observation);
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/poll_message_metadata.json")).unwrap();
    assert_eq!(projected.envelope, expected);
    fixture.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO poll_observations_v1 VALUES ('synthetic-owner','telegram','legacy:77','synthetic-room','telegram:123','synthetic-group','77',1700000077,1700000090,'{\"question\":\"Q\",\"options\":[{\"text\":\"A\",\"votes\":0},{\"text\":\"B\",\"votes\":null}],\"total_voters\":null}'); PRAGMA query_only=ON;").unwrap();
    let with_poll = fixture.enriched(&fact, &metadata).unwrap().unwrap();
    assert!(with_poll.current_observation);
    let mut expected_with_poll = expected;
    expected_with_poll["message"]["poll"] = json!({"question":"Q","options":[{"text":"A","votes":0},{"text":"B","votes":null}],"total_voters":null});
    assert_eq!(with_poll.envelope, expected_with_poll);
    metadata.include_images = true;
    assert!(matches!(
        fixture.enriched(&fact, &metadata),
        Err(FieldError::Refused)
    ));
}

#[test]
fn task_association_exact_telegram_metadata_never_links_unproven_receipt() {
    use super::{CanonicalProviderBinding, PollObservationScope};
    use crate::AdmittedOwner;
    use metadata::Association;
    let fixture = Fixture::new().unwrap();
    let db = &fixture.connection;
    let owner = AdmittedOwner::from_admission("synthetic-owner").unwrap();
    let scope = PollObservationScope {
        user_id: "synthetic-owner",
        channel: "telegram",
        message_id: "legacy:77",
        conversation_id: "synthetic-room",
        account_ref: "telegram:123",
        peer_id: "synthetic-group",
        provider_message_id: "77",
    };
    let binding = CanonicalProviderBinding { scope };
    let fact = VerifiedMessageRead {
        owner: &owner,
        tool: "userio.channels.read",
        channel: scope.channel,
        message_id: scope.message_id,
        conversation_id: scope.conversation_id,
        account_ref: scope.account_ref,
        message_at: 1700000077.0,
        read_allowed: true,
        ignored: false,
        binding: &binding,
    };
    let metadata = MetadataFact {
        request: &fact,
        include_images: false,
        association: Association::ObserveStored,
    };
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert!(fixture
        .enriched(&fact, &metadata)
        .unwrap()
        .unwrap()
        .envelope["message"]
        .get("task_reply_association")
        .is_none());
    db.execute_batch("PRAGMA query_only=OFF; UPDATE messages SET provider_reply_to='parent'; PRAGMA query_only=ON;").unwrap();
    let orphan = fixture.enriched(&fact, &metadata).unwrap().unwrap();
    assert_eq!(
        orphan.envelope["message"]["task_reply_association"],
        json!({"status":"denied","reason":"orphan_reply_target"})
    );
    db.execute_batch("PRAGMA query_only=OFF;").unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/poll_task_association_rows.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let unresolved = fixture.enriched(&fact, &metadata).unwrap().unwrap();
    assert_eq!(
        unresolved.envelope["message"]["task_reply_association"],
        json!({"status":"unresolved","reason":"no_exact_replied_to_operation"})
    );
    let other = Fixture::new().unwrap();
    other
        .connection
        .execute_batch("UPDATE messages SET provider_reply_to='parent';")
        .unwrap();
    other
        .connection
        .execute_batch(
            &include_str!("../tests/fixtures/poll_task_association_rows.sql")
                .replace("telegram:123", "telegram:other"),
        )
        .unwrap();
    other
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
    assert_eq!(
        other.enriched(&fact, &metadata).unwrap().unwrap().envelope["message"]
            ["task_reply_association"],
        orphan.envelope["message"]["task_reply_association"]
    );
}

//! Synthetic compile-target effect tests. Always uses in-memory SQLite.
use super::*;
use rusqlite::params;

const FIXTURE_SQL: &str = include_str!("../tests/fixtures/poll_observations_v1.sql");

fn scope() -> PollObservationScope<'static> {
    PollObservationScope {
        user_id: "synthetic-owner",
        channel: "telegram",
        message_id: "legacy:77",
        conversation_id: "synthetic-room",
        account_ref: "telegram:123",
        peer_id: "67890",
        provider_message_id: "77",
    }
}

fn first() -> Value {
    json!({"question":" Какой сезон? ", "options":[
        {"text":" Весна ","votes":0}, {"text":"秋","votes":5}],
        "total_voters":5})
}

fn unknown() -> Value {
    json!({"question":" Какой сезон? ", "options":[
        {"text":" Весна ","votes":null}, {"text":"秋","votes":null}],
        "total_voters":null})
}

fn item(scope: PollObservationScope<'_>, aggregate: Value, at: Value) -> Value {
    json!({
        "source": {"channel":scope.channel,"message_id":scope.message_id,
            "conversation_id":scope.conversation_id,"account_ref":scope.account_ref,
            "peer_id":scope.peer_id,"provider_message_id":scope.provider_message_id},
        "at":at,"poll":aggregate,"author":{"id":"not-a-voter-record"}
    })
}

fn seed(db: &Connection, scope: PollObservationScope<'_>) {
    db.execute(
        "INSERT INTO conversations VALUES (?1,?2,?3,?4,?5)",
        params![
            scope.user_id,
            scope.conversation_id,
            scope.channel,
            scope.account_ref,
            scope.peer_id
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO messages VALUES (?1,?2,?3,?4,1700000077,NULL,'fixture')",
        params![
            scope.user_id,
            scope.channel,
            scope.message_id,
            scope.conversation_id
        ],
    )
    .unwrap();
}

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,
            source TEXT NOT NULL,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,
            PRIMARY KEY(user_id,id));
         CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,
            message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
            received_at REAL NOT NULL,deleted_at REAL,body TEXT NOT NULL,
            PRIMARY KEY(user_id,source,message_id));",
    )
    .unwrap();
    seed(&db, scope());
    let schema = FIXTURE_SQL.split_once("-- upsert\n").unwrap().0;
    db.execute_batch(schema).unwrap();
    db
}

fn apply(
    effect: &mut PollObservationEffect<'_>,
    owner: &AdmittedOwner<'_>,
    binding: Option<&CanonicalProviderBinding<'_>>,
    scope: PollObservationScope<'_>,
    aggregate: Value,
    message_at: Value,
    observed_at: Value,
) -> Result<Vec<ApplyStatus>, PollStoreError> {
    let item = item(scope, aggregate, message_at);
    let observation = PollObservation::parse(scope, &item, &observed_at)
        .unwrap()
        .unwrap();
    effect.apply_page(
        owner,
        &[BoundObservation {
            binding,
            observation: &observation,
        }],
    )
}

#[test]
fn effect_statements_match_the_sql_fixture_exactly() {
    let (_, statements) = FIXTURE_SQL.split_once("-- upsert\n").unwrap();
    let (upsert, read) = statements.split_once("-- read\n").unwrap();
    assert_eq!(UPSERT.trim(), upsert.trim());
    assert_eq!(READ.trim(), read.trim());
}

#[test]
fn round_trip_latest_scope_and_unknown_aggregate_are_preserved() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
    assert_eq!(
        apply(
            &mut effect,
            &owner,
            Some(&binding),
            s,
            first(),
            json!(1700000077),
            json!(1700000090.125)
        )
        .unwrap(),
        vec![ApplyStatus::Stored]
    );
    let first_record = effect.read(&owner, Some(&binding)).unwrap().unwrap();
    assert_eq!(first_record["poll"], first());
    assert_eq!(first_record["scope"]["provider_message_id"], "77");
    assert_eq!(first_record["message_at"].as_f64(), Some(1700000077.0));
    assert_eq!(
        apply(
            &mut effect,
            &owner,
            Some(&binding),
            s,
            unknown(),
            json!(1700000077),
            json!(1700000091.125)
        )
        .unwrap(),
        vec![ApplyStatus::Stored]
    );
    for stale in [1700000089.125, 1700000091.125] {
        assert_eq!(
            apply(
                &mut effect,
                &owner,
                Some(&binding),
                s,
                first(),
                json!(1700000077),
                json!(stale)
            )
            .unwrap(),
            vec![ApplyStatus::Superseded]
        );
    }
    let record = effect.read(&owner, Some(&binding)).unwrap().unwrap();
    assert_eq!(record["poll"], unknown());
    assert_eq!(record["observed_at"], json!(1700000091.125));
    assert!(!record.to_string().contains("not-a-voter-record"));
    assert_eq!(
        effect
            .connection
            .query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "fixture"
    );
}

#[test]
fn missing_binding_wrong_scope_and_time_fail_closed() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            None,
            s,
            first(),
            json!(1700000077),
            json!(1700000090)
        ),
        Err(PollStoreError::MissingCanonicalProviderBinding)
    ));
    assert!(matches!(
        effect.read(&owner, None),
        Err(PollStoreError::MissingCanonicalProviderBinding)
    ));
    let wrong_owner = AdmittedOwner::from_admission("another-owner").unwrap();
    assert!(matches!(
        apply(
            &mut effect,
            &wrong_owner,
            Some(&binding),
            s,
            first(),
            json!(1700000077),
            json!(1700000090)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
    let foreign = PollObservationScope {
        account_ref: "foreign",
        ..s
    };
    let foreign_binding = CanonicalProviderBinding { scope: foreign };
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            Some(&foreign_binding),
            s,
            first(),
            json!(1700000077),
            json!(1700000090)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            Some(&foreign_binding),
            foreign,
            first(),
            json!(1700000077),
            json!(1700000090)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            Some(&binding),
            s,
            first(),
            json!(1700000076),
            json!(1700000090)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
}

#[test]
fn canonical_binding_cannot_rebind_existing_provider_id_or_owner() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let other = PollObservationScope {
        user_id: "another-owner",
        ..s
    };
    seed(&db, other);
    let other_owner = AdmittedOwner::from_admission(other.user_id).unwrap();
    let other_binding = CanonicalProviderBinding { scope: other };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    apply(
        &mut effect,
        &owner,
        Some(&binding),
        s,
        first(),
        json!(1700000077),
        json!(10),
    )
    .unwrap();
    apply(
        &mut effect,
        &other_owner,
        Some(&other_binding),
        other,
        unknown(),
        json!(1700000077),
        json!(20),
    )
    .unwrap();
    let foreign = PollObservationScope {
        provider_message_id: "88",
        ..s
    };
    let foreign_binding = CanonicalProviderBinding { scope: foreign };
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            Some(&foreign_binding),
            foreign,
            unknown(),
            json!(1700000077),
            json!(30)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
    assert_eq!(
        effect.read(&owner, Some(&binding)).unwrap().unwrap()["poll"],
        first()
    );
    assert_eq!(
        effect
            .read(&other_owner, Some(&other_binding))
            .unwrap()
            .unwrap()["poll"],
        unknown()
    );
    assert!(effect
        .read(&owner, Some(&foreign_binding))
        .unwrap()
        .is_none());
}

#[test]
fn invalid_later_observation_rolls_back_whole_batch() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let first_input = item(s, first(), json!(1700000077));
    let second_input = item(s, unknown(), json!(1700000077));
    let t1 = json!(1700000090);
    let t2 = json!(1700000091);
    let first = PollObservation::parse(s, &first_input, &t1)
        .unwrap()
        .unwrap();
    let second = PollObservation::parse(s, &second_input, &t2)
        .unwrap()
        .unwrap();
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    let batch = [
        BoundObservation {
            binding: Some(&binding),
            observation: &first,
        },
        BoundObservation {
            binding: None,
            observation: &second,
        },
    ];
    assert!(matches!(
        effect.apply_page(&owner, &batch),
        Err(PollStoreError::MissingCanonicalProviderBinding)
    ));
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
}

#[test]
fn moved_deleted_and_malformed_aggregate_are_not_returned() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    apply(
        &mut effect,
        &owner,
        Some(&binding),
        s,
        first(),
        json!(1700000077),
        json!(1700000090),
    )
    .unwrap();
    let mut tainted = first();
    tainted["recent_voters"] = json!(["synthetic-voter"]);
    effect
        .connection
        .execute(
            "UPDATE poll_observations_v1 SET aggregate_json = ?1",
            params![tainted.to_string()],
        )
        .unwrap();
    assert!(matches!(
        effect.read(&owner, Some(&binding)),
        Err(PollStoreError::InvalidStoredObservation)
    ));
    effect
        .connection
        .execute("UPDATE conversations SET account_ref = 'moved'", [])
        .unwrap();
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
    effect
        .connection
        .execute("UPDATE conversations SET account_ref = 'telegram:123'", [])
        .unwrap();
    effect
        .connection
        .execute("UPDATE messages SET deleted_at = 9", [])
        .unwrap();
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
    assert!(matches!(
        apply(
            &mut effect,
            &owner,
            Some(&binding),
            s,
            unknown(),
            json!(1700000077),
            json!(1700000091)
        ),
        Err(PollStoreError::ScopeConflict)
    ));
}

#[test]
fn corrected_message_timestamp_hides_stale_poll_until_fresh_observation() {
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    apply(
        &mut effect,
        &owner,
        Some(&binding),
        s,
        first(),
        json!(1700000077),
        json!(1700000090),
    )
    .unwrap();
    effect
        .connection
        .execute("UPDATE messages SET received_at=1700000078", [])
        .unwrap();
    assert!(effect.read(&owner, Some(&binding)).unwrap().is_none());
    assert_eq!(
        apply(
            &mut effect,
            &owner,
            Some(&binding),
            s,
            unknown(),
            json!(1700000078),
            json!(1700000091)
        )
        .unwrap(),
        vec![ApplyStatus::Stored]
    );
    let record = effect.read(&owner, Some(&binding)).unwrap().unwrap();
    assert_eq!(record["message_at"].as_f64(), Some(1700000078.0));
    assert_eq!(record["observed_at"].as_f64(), Some(1700000091.0));
    assert_eq!(record["poll"], unknown());
}

#[test]
fn existing_message_field_preserves_aggregate_only_and_refuses_other_scope() {
    use super::message_field::{read_field, FieldError, PollField, VerifiedMessageRead};
    let mut db = fixture();
    let s = scope();
    let owner = AdmittedOwner::from_admission(s.user_id).unwrap();
    let binding = CanonicalProviderBinding { scope: s };
    let mut effect = PollObservationEffect {
        connection: &mut db,
    };
    let mut fact = VerifiedMessageRead {
        owner: &owner,
        tool: "userio.channels.read",
        channel: s.channel,
        message_id: s.message_id,
        conversation_id: s.conversation_id,
        account_ref: s.account_ref,
        read_allowed: true,
        ignored: false,
        message_at: 1700000077.0,
        binding: &binding,
    };
    assert_eq!(
        read_field(&effect, &fact).unwrap(),
        PollField::NoCurrentObservation
    );
    apply(
        &mut effect,
        &owner,
        Some(&binding),
        s,
        first(),
        json!(1700000077),
        json!(1700000090),
    )
    .unwrap();
    assert_eq!(
        read_field(&effect, &fact).unwrap(),
        PollField::Field(json!({"poll":first()}))
    );
    fact.read_allowed = false;
    assert!(matches!(
        read_field(&effect, &fact),
        Err(FieldError::Refused)
    ));
    fact.read_allowed = true;
    fact.ignored = true;
    assert!(matches!(
        read_field(&effect, &fact),
        Err(FieldError::Refused)
    ));
    fact.ignored = false;
    fact.message_id = "foreign";
    assert!(matches!(
        read_field(&effect, &fact),
        Err(FieldError::Refused)
    ));
    fact.message_id = s.message_id;
    fact.message_at = 1700000078.0;
    assert!(matches!(
        read_field(&effect, &fact),
        Err(FieldError::Refused)
    ));
    fact.message_at = 1700000077.0;
    apply(
        &mut effect,
        &owner,
        Some(&binding),
        s,
        unknown(),
        json!(1700000077),
        json!(1700000091),
    )
    .unwrap();
    assert_eq!(
        read_field(&effect, &fact).unwrap(),
        PollField::Field(json!({"poll":unknown()}))
    );
    effect
        .connection
        .execute("UPDATE messages SET received_at=1700000078", [])
        .unwrap();
    assert_eq!(
        read_field(&effect, &fact).unwrap(),
        PollField::NoCurrentObservation
    );
}

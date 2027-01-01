use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE profile_shares(id TEXT PRIMARY KEY,owner_id TEXT NOT NULL,grantee_id TEXT NOT NULL,
         account_ref TEXT NOT NULL,folder_id INTEGER NOT NULL,peers TEXT NOT NULL,created_at REAL NOT NULL,revoked_at REAL);",
    ).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/profile_share_metadata.sql"))
        .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}

fn bound<'s, 'a, 'r>(
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    target: &'r str,
    full: bool,
) -> BoundProfileShareRead<'s, 'a, 'r> {
    BoundProfileShareRead {
        store,
        method: "GET",
        raw_target: target,
        decision: if full {
            VerifiedFullProfile::Full(owner)
        } else {
            VerifiedFullProfile::FullProfileRequired
        },
    }
}

#[test]
fn actual_legacy_incoming_active_metadata_only_order_and_cache_header() {
    let store = fixture();
    let before: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let schema: i64 = store
        .connection
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/profile_share_metadata.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let target = case["target"].as_str().unwrap();
        let full = case["full"].as_bool().unwrap();
        let result = store
            .profile_share_metadata("GET", target, Some(bound(&store, &owner, target, full)))
            .unwrap();
        assert_eq!(json!(result.status), case["status"]);
        assert_eq!(result.body, case["body"]);
        assert_eq!(
            json!(result.cache_control),
            case["headers"]["Cache-Control"]
        );
    }
    let after: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let schema_after: i64 = store
        .connection
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(schema, schema_after);
}

#[test]
fn no_schema_initialization_or_peer_access_and_scope_refusal_before_read() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let other = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let target = "/v1/profile-shares";
    assert!(matches!(
        store.profile_share_metadata("GET", target, None),
        Err(ProfileShareReadError::AdmissionUnavailable)
    ));
    assert!(matches!(
        store.profile_share_metadata("GET", target, Some(bound(&other, &owner, target, true))),
        Err(ProfileShareReadError::ScopeMismatch)
    ));
    assert!(matches!(
        store.profile_share_metadata(
            "GET",
            target,
            Some(bound(&store, &owner, "/v1/profile-shares?x=1", true))
        ),
        Err(ProfileShareReadError::ScopeMismatch)
    ));
    assert!(matches!(
        store.profile_share_metadata("POST", target, Some(bound(&store, &owner, target, true))),
        Err(ProfileShareReadError::ScopeMismatch)
    ));
    let wrong = "/v1/profile-shares/other";
    assert!(matches!(
        store.profile_share_metadata("GET", wrong, Some(bound(&store, &owner, wrong, true))),
        Err(ProfileShareReadError::InvalidTarget)
    ));
    assert_eq!(
        store
            .profile_share_metadata("GET", target, Some(bound(&store, &owner, target, false)))
            .unwrap()
            .status,
        403
    );
    assert!(matches!(
        store.profile_share_metadata("GET", target, Some(bound(&store, &owner, target, true))),
        Err(ProfileShareReadError::Storage(_))
    ));
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE name='profile_shares'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    // Proof that the projection has no dependence on peers, audit/actions,
    // users, account rows, provider or grant validation.
    store.connection.execute_batch("CREATE TABLE profile_shares(id TEXT,owner_id TEXT,grantee_id TEXT,account_ref TEXT,folder_id INTEGER,created_at REAL,revoked_at REAL);
        INSERT INTO profile_shares VALUES('fixture-display-only','fixture-owner','fixture-a','telegram:fixture',2,1,NULL);
        PRAGMA query_only=ON;").unwrap();
    let display = store
        .profile_share_metadata("GET", target, Some(bound(&store, &owner, target, true)))
        .unwrap();
    assert_eq!(display.body["shares"][0]["id"], "fixture-display-only");
    assert!(display.body["shares"][0].get("peers").is_none());
}

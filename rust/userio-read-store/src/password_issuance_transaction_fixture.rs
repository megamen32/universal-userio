//! Owned, disposable test-only metadata witness. The inert fixture tables are
//! never the runtime credential/session tables and cannot be used for login.
//! No generation, returned opaque value, writable production API or grant.
use super::{seeded_fixture, FixturePasswordLookup};
use super::super::{
    fictional_access_value, login_plan, session_plan, status, CommitObservation, Identity, ObservedFixtureCommit,
    Plan, PlanStatus, Record, SessionLifetime,
};
use rusqlite::{params, Connection};
use serde_json::Value;

const INSERT_ACCESS: &str =
    "INSERT INTO fixture_access (id,user_id,digest,created_at,revoked_at,kind,token_type)
     VALUES (?1,?2,?3,?4,NULL,'personal','access')";
const INSERT_SESSION: &str =
    "INSERT INTO fixture_session (digest,user_id,expires_at) VALUES (?1,?2,?3)";

enum FixtureOperation {
    Access,
    Session(SessionLifetime),
}

fn disposable() -> FixturePasswordLookup {
    let store = seeded_fixture("Fictional-Person", "owner", "password");
    // Match current row, not the role supplied when this fixture was seeded.
    store.connection.execute_batch("
        UPDATE users SET role='user';
        PRAGMA foreign_keys=ON;
        CREATE TABLE fixture_access (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, digest BLOB UNIQUE NOT NULL,
            created_at REAL NOT NULL, revoked_at REAL,
            kind TEXT NOT NULL DEFAULT 'personal', token_type TEXT NOT NULL DEFAULT 'access',
            expires_at REAL, oauth_client_id TEXT, scope TEXT, name TEXT NOT NULL DEFAULT '',
            account_refs TEXT, mandate_id TEXT,
            hidden_chats TEXT, oauth_connection_id TEXT);
        CREATE TABLE fixture_session (
            digest BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL, source_token_id TEXT);
        CREATE TABLE fixture_parent (id INTEGER PRIMARY KEY);
        CREATE TABLE fixture_child (
            parent_id INTEGER REFERENCES fixture_parent(id) DEFERRABLE INITIALLY DEFERRED);
    ").unwrap();
    store
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/private_issuance_plan.json")).unwrap()
}

fn projected(
    store: &FixturePasswordLookup,
    username: &str,
    attempt: &str,
    operation: FixtureOperation,
) -> Result<Option<Plan>, ()> {
    let Some(actual) = store.verify(username, attempt).map_err(|_| ())? else {
        return Ok(None);
    };
    let proof = actual.fixture_observation(store).ok_or(())?;
    let f = fixture();
    let now = f["now"].as_f64().unwrap();
    // Existing pure plan operates on its fixed fictional projection witness.
    // Compare to independently precomputed digest; insert metadata only.
    let plan = match operation {
        FixtureOperation::Access => login_plan(Some(&proof),
            f["token_id"].as_str().unwrap(), &fictional_access_value(), now),
        FixtureOperation::Session(lifetime) => session_plan(Some(&proof),
            f["session"].as_str().unwrap(), now, lifetime),
    };
    Ok(plan)
}

fn current_identity(connection: &Connection, user_id: &str) -> rusqlite::Result<Identity> {
    connection.query_row("SELECT id,username,role FROM main.users WHERE id=?1", [user_id], |r| {
        Ok(Identity { user_id:r.get(0)?, username:r.get(1)?, role:r.get(2)? })
    })
}

fn insert_metadata(connection: &Connection, plan: &Plan) -> Result<usize, ()> {
    let f = fixture();
    match &plan.record {
        Record::PersonalAccess { token_id, owner_id, digest, created_at_bits, .. } => {
            let inert: Vec<u8> = serde_json::from_value(f["token_digest"].clone()).unwrap();
            if digest.as_slice()!=inert.as_slice() { return Err(()); }
            connection.execute(INSERT_ACCESS,
                params![token_id, owner_id, inert, f64::from_bits(*created_at_bits)]).map_err(|_| ())
        }
        Record::OAuthSession { owner_id, digest, expires_at_bits } => {
            let inert: Vec<u8> = serde_json::from_value(f["session_digest"].clone()).unwrap();
            if digest.as_slice()!=inert.as_slice() { return Err(()); }
            connection.execute(INSERT_SESSION,
                params![inert, owner_id, f64::from_bits(*expires_at_bits)]).map_err(|_| ())
        }
    }
}

fn read_record(connection: &Connection, plan: &Plan) -> Result<Record, ()> {
    match &plan.record {
        Record::PersonalAccess { token_id, .. } => {
            let row = connection.query_row(
                "SELECT id,user_id,digest,created_at,revoked_at,expires_at,scope,kind,token_type,oauth_client_id,account_refs,mandate_id,hidden_chats,oauth_connection_id,name
                 FROM main.fixture_access WHERE id=?1", [token_id], |r| {
                    Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Vec<u8>>(2)?,
                        r.get::<_,f64>(3)?,r.get::<_,Option<f64>>(4)?,r.get::<_,Option<f64>>(5)?,
                        r.get::<_,Option<String>>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,
                        r.get::<_,Option<String>>(9)?,r.get::<_,Option<String>>(10)?,
                        r.get::<_,Option<String>>(11)?,r.get::<_,Option<String>>(12)?,r.get::<_,Option<String>>(13)?,
                        r.get::<_,String>(14)?))
                }).map_err(|_| ())?;
            // Additional current-schema fields default NULL (or empty for
            // name) in a login insert; no delegation or client/mandate/account grant.
            if row.7!="personal" || row.8!="access" || row.9.is_some()
                || row.10.is_some() || row.11.is_some() || row.12.is_some() || row.13.is_some()
                || !row.14.is_empty() { return Err(()); }
            Ok(Record::PersonalAccess {
                token_id:row.0, owner_id:row.1, digest:row.2.try_into().map_err(|_| ())?,
                created_at_bits:row.3.to_bits(), revoked_at:row.4.map(f64::to_bits),
                expires_at:row.5.map(f64::to_bits), scope:row.6, kind:"personal",
                token_type:"access",
            })
        }
        Record::OAuthSession { digest, .. } => {
            let (owner_id, observed, expires, source_token_id) = connection.query_row(
                "SELECT user_id,digest,expires_at,source_token_id FROM main.fixture_session WHERE digest=?1",
                [digest.as_slice()], |r| Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?,
                                             r.get::<_,f64>(2)?,r.get::<_,Option<String>>(3)?))).map_err(|_| ())?;
            if source_token_id.is_some() { return Err(()); }
            Ok(Record::OAuthSession {owner_id, digest:observed.try_into().map_err(|_| ())?,
                                      expires_at_bits:expires.to_bits()})
        }
    }
}

fn isolated_fixture(connection: &Connection) -> Result<(), ()> {
    let foreign_keys: i64 = connection.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .map_err(|_| ())?;
    let mut statement = connection.prepare("PRAGMA database_list").map_err(|_| ())?;
    let mut rows = statement.query([]).map_err(|_| ())?;
    let first = rows.next().map_err(|_| ())?.ok_or(())?;
    let name: String = first.get(1).map_err(|_| ())?;
    let path: String = first.get(2).map_err(|_| ())?;
    if foreign_keys!=1 || name!="main" || !path.is_empty() || rows.next().map_err(|_| ())?.is_some() {
        return Err(());
    }
    Ok(())
}

// The only writable call takes an owned test fixture, never a connection or
// caller-supplied plan/identity. No success without actual same-plan readback
// and actual COMMIT; all failure paths return no committed receipt.
fn attempt(
    store: &mut FixturePasswordLookup,
    username: &str,
    password: &str,
    operation: FixtureOperation,
) -> Result<PlanStatus, ()> {
    if !store.connection.is_autocommit() { return Err(()); }
    isolated_fixture(&store.connection)?;
    let Some(plan) = projected(store, username, password, operation)? else {
        return Ok(PlanStatus::Refused);
    };
    let tx = store.connection.transaction().map_err(|_| ())?;
    if current_identity(&tx, &plan.identity.user_id).map_err(|_| ())? != plan.identity {
        return Err(());
    }
    let changed = insert_metadata(&tx, &plan)?;
    let observed = read_record(&tx, &plan)?;
    if changed!=1 || observed!=plan.record {
        return Err(());
    }
    assert_eq!(status(Some(&plan), CommitObservation::Pending), PlanStatus::CommitRequired);
    tx.commit().map_err(|_| ())?;
    if !store.connection.is_autocommit() { return Err(()); }
    let identity = current_identity(&store.connection, &plan.identity.user_id).map_err(|_| ())?;
    let record = read_record(&store.connection, &plan)?;
    let result = status(Some(&plan), CommitObservation::Committed(ObservedFixtureCommit {
        identity:&identity, record:&record, committed_rows:changed,
    }));
    if result!=PlanStatus::CommittedExactRecord { return Err(()); }
    Ok(result)
}

fn counts(store:&FixturePasswordLookup) -> (i64,i64,i64) {
    store.connection.query_row(
        "SELECT (SELECT count(*) FROM fixture_access),(SELECT count(*) FROM fixture_session),
                (SELECT count(*) FROM fixture_child)", [],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}

const FICTIONAL: &str = "fictional-example-é";

#[test]
fn exact_metadata_has_no_committed_outcome_for_refusal_or_duplicates() {
    let mut store=disposable();
    for (name, value) in [("missing-fictional-user",FICTIONAL),("fictional-person","wrong")] {
        assert_eq!(attempt(&mut store,name,value,FixtureOperation::Access),Ok(PlanStatus::Refused));
    }
    assert_eq!(counts(&store),(0,0,0));
    assert_eq!(attempt(&mut store,"fictional-person",FICTIONAL,FixtureOperation::Access),
               Ok(PlanStatus::CommittedExactRecord));
    assert_eq!(attempt(&mut store,"fictional-person",FICTIONAL,FixtureOperation::Access),Err(()));
    assert_eq!(counts(&store),(1,0,0));
    for lifetime in [SessionLifetime::OAuth,SessionLifetime::Dashboard] {
        let mut session=disposable();
        let seconds=lifetime.seconds();
        assert_eq!(attempt(&mut session,"fictional-person",FICTIONAL,FixtureOperation::Session(lifetime)),
                   Ok(PlanStatus::CommittedExactRecord));
        let expires:f64=session.connection.query_row("SELECT expires_at FROM fixture_session",[],|r|r.get(0)).unwrap();
        assert_eq!(expires,fixture()["now"].as_f64().unwrap()+seconds);
        assert_eq!(attempt(&mut session,"fictional-person",FICTIONAL,FixtureOperation::Session(SessionLifetime::OAuth)),Err(()));
        assert_eq!(counts(&session),(0,1,0));
        assert!(session.connection.is_autocommit());
    }
    assert!(store.connection.is_autocommit());
}

#[test]
fn deferred_commit_failure_rolls_back_metadata_and_never_returns_success() {
    for (table,op) in [("fixture_access",FixtureOperation::Access),
                      ("fixture_session",FixtureOperation::Session(SessionLifetime::Dashboard))] {
        let mut store=disposable();
        store.connection.execute_batch(&format!(
            "CREATE TRIGGER fixture_fail AFTER INSERT ON {table}
             BEGIN INSERT INTO fixture_child VALUES (404); END;")).unwrap();
        assert_eq!(attempt(&mut store,"fictional-person",FICTIONAL,op),Err(()));
        assert!(store.connection.is_autocommit());
        assert_eq!(counts(&store),(0,0,0));
    }
}

#[test]
fn altered_metadata_or_nonisolated_store_cannot_commit() {
    // A login receipt cannot accept any added delegated metadata, including
    // a name that now distinguishes delegated personal tokens from logins.
    for field in ["account_refs", "name"] {
        let mut store=disposable();
        store.connection.execute_batch(&format!(
            "CREATE TRIGGER fixture_alter AFTER INSERT ON fixture_access
             BEGIN UPDATE fixture_access SET {field}='fictional-mismatch'; END;"
        )).unwrap();
        assert_eq!(attempt(&mut store,"fictional-person",FICTIONAL,FixtureOperation::Access),Err(()));
        assert!(store.connection.is_autocommit());
        assert_eq!(counts(&store),(0,0,0));
    }

    let mut attached=disposable();
    attached.connection.execute_batch("ATTACH DATABASE ':memory:' AS other;").unwrap();
    assert_eq!(attempt(&mut attached,"fictional-person",FICTIONAL,FixtureOperation::Access),Err(()));
    assert_eq!(counts(&attached),(0,0,0));
}

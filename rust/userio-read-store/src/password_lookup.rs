//! Synthetic-only composition of the legacy username lookup and reviewed
//! password comparison. This module is compiled only for tests. The store
//! is always a newly-created disposable in-memory database; no file/real
//! credential access, caller-provided identity, admission or login effects.

use crate::password_verification::{verify_password, PasswordMatch, PasswordRecord};
use rusqlite::{params, Connection, Row};
use serde_json::Value;

#[path = "password_issuance_transaction_fixture.rs"]
mod password_issuance_transaction_fixture;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LookupUnavailable;

struct StoredRow {
    user_id: String,
    username: String,
    role: String,
    salt: Vec<u8>,
    expected: Vec<u8>,
    iterations: i64,
    auth_kind: Option<String>,
}

impl StoredRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            user_id: row.get(0)?,
            username: row.get(1)?,
            role: row.get(2)?,
            salt: row.get(3)?,
            expected: row.get(4)?,
            iterations: row.get(5)?,
            auth_kind: row.get(6)?,
        })
    }

    fn password_record(&self) -> PasswordRecord<'_> {
        PasswordRecord {
            salt: &self.salt,
            expected: &self.expected,
            iterations: self.iterations,
            auth_kind: self.auth_kind.as_deref(),
        }
    }
}

/// A private observation of an exact fictional matched row and store.
/// No public constructor or conversion into any principal or permission.
struct ObservedPasswordMatch<'a> {
    store: &'a FixturePasswordLookup,
    _comparison: PasswordMatch,
    user_id: String,
    username: String,
    role: String,
}

impl ObservedPasswordMatch<'_> {
    fn fixture_observation(&self, store: &FixturePasswordLookup) -> Option<super::VerifiedFixture> {
        if !std::ptr::eq(self.store, store) {
            return None;
        }
        // Only the existing same-store verified observation. This
        // synthetic users fixture has no service or scoped grants.
        Some(super::VerifiedFixture {
            origin: super::VerifiedFixtureOrigin::Password,
            identity: super::Identity {
                user_id: self.user_id.clone(),
                username: self.username.clone(),
                role: self.role.clone(),
            },
            restricted: false,
        })
    }
}

struct FixturePasswordLookup {
    connection: Connection,
}

impl FixturePasswordLookup {
    fn new() -> Self {
        let connection = Connection::open_in_memory().unwrap();
        // Exact users declaration from the legacy synthetic store, including
        // username NOCASE uniqueness. No actual user rows or other tables.
        connection.execute_batch(
            "CREATE TABLE users (
              id TEXT PRIMARY KEY,
              username TEXT UNIQUE NOT NULL COLLATE NOCASE,
              password_salt BLOB NOT NULL,
              password_hash BLOB NOT NULL,
              password_iterations INTEGER NOT NULL,
              role TEXT NOT NULL,
              created_at REAL NOT NULL,
              updated_at REAL NOT NULL,
              auth_kind TEXT NOT NULL DEFAULT 'password'
            );"
        ).unwrap();
        Self { connection }
    }

    fn verify(
        &self,
        requested_username: &str,
        password: &str,
    ) -> Result<Option<ObservedPasswordMatch<'_>>, LookupUnavailable> {
        // Python str.strip includes U+001C..U+001F beyond Rust whitespace.
        // Leave case normalization entirely to existing SQLite NOCASE.
        let username = requested_username.trim_matches(|c: char| {
            c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
        });
        let mut query = self.connection.prepare(
            "SELECT id,username,role,password_salt,password_hash,password_iterations,auth_kind
             FROM main.users WHERE username=?1 COLLATE NOCASE"
        ).map_err(|_| LookupUnavailable)?;
        let mut rows = query.query(params![username]).map_err(|_| LookupUnavailable)?;
        let selected = match rows.next().map_err(|_| LookupUnavailable)? {
            Some(row) => Some(StoredRow::read(row).map_err(|_| LookupUnavailable)?),
            None => None,
        };
        // A valid Python schema makes this impossible. Refuse an ambiguous
        // row instead of taking any arbitrary principal from malformed data.
        if rows.next().map_err(|_| LookupUnavailable)?.is_some() {
            return Err(LookupUnavailable);
        }
        let comparison = verify_password(
            password, selected.as_ref().map(StoredRow::password_record)
        ).map_err(|_| LookupUnavailable)?;
        match (selected, comparison) {
            (Some(row), Some(marker)) => Ok(Some(ObservedPasswordMatch {
                store: self,
                _comparison: marker,
                user_id: row.user_id,
                username: row.username,
                role: row.role,
            })),
            _ => Ok(None),
        }
    }
}

fn bytes(value: &Value) -> Vec<u8> {
    value.as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as u8).collect()
}

fn seeded_fixture(user: &str, role: &str, auth_kind: &str) -> FixturePasswordLookup {
    let store = FixturePasswordLookup::new();
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/password_verification.json"
    )).unwrap();
    let password = fixture.as_array().unwrap().iter()
        .find(|case| case["name"] == "historical_rounds").unwrap();
    store.connection.execute(
        "INSERT INTO users (id,username,password_salt,password_hash,password_iterations,
         role,created_at,updated_at,auth_kind) VALUES (?1,?2,?3,?4,?5,?6,0,0,?7)",
        params!["fictional-lookup", user, bytes(&password["salt"]),
                bytes(&password["expected"]), password["iterations"].as_i64().unwrap(),
                role, auth_kind],
    ).unwrap();
    store
}

#[test]
fn actual_legacy_lookup_cases_keep_exact_selected_row_current_role() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/password_lookup_contract.json"
    )).unwrap();
    for case in cases.as_array().unwrap() {
        let store = seeded_fixture(
            case["stored_username"].as_str().unwrap(),
            case["role"].as_str().unwrap(),
            case["auth_kind"].as_str().unwrap(),
        );
        let candidate = store.verify(
            case["requested_username"].as_str().unwrap(),
            case["attempt"].as_str().unwrap(),
        ).unwrap();
        if case["outcome"] == "match" {
            let matched = candidate.expect("fictional matching row");
            assert!(std::ptr::eq(matched.store, &store));
            assert_eq!(matched.user_id, "fictional-lookup");
            assert_eq!(matched.username.as_str(), case["stored_username"].as_str().unwrap());
            assert_eq!(matched.role.as_str(), case["role"].as_str().unwrap());
        } else {
            assert!(candidate.is_none(), "{}", case["name"]);
        }
    }
}

#[test]
fn lookup_does_not_cache_identity_or_turn_unavailable_into_match() {
    let store = seeded_fixture("Fictional-Person", "owner", "password");
    let password = "fictional-example-é";
    assert_eq!(store.verify("fictional-person", password).unwrap().unwrap().role, "owner");
    store.connection.execute("UPDATE users SET role='user'", []).unwrap();
    assert_eq!(store.verify("fictional-person", password).unwrap().unwrap().role, "user");
    store.connection.execute("UPDATE users SET auth_kind='anonymous'", []).unwrap();
    assert!(store.verify("fictional-person", password).unwrap().is_none());
    store.connection.execute("UPDATE users SET password_iterations=0", []).unwrap();
    assert!(matches!(store.verify("fictional-person", password), Err(LookupUnavailable)));
    store.connection.execute("DROP TABLE users", []).unwrap();
    assert!(matches!(store.verify("fictional-person", password), Err(LookupUnavailable)));
    // No matched record and no credential effect on a missing store.
}

// No credential generation or insertion: exercise the existing pure
// record/commit prerequisite using its fixed fictional projection fixture.
#[test]
fn actual_owned_match_reaches_only_private_issuance_prerequisite() {
    use super::{fictional_access_value, login_plan, session_plan, status, CommitObservation,
                PlanStatus, SessionLifetime};
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/private_issuance_plan.json"
    )).unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/password_lookup_contract.json"
    )).unwrap();
    for case in cases.as_array().unwrap() {
        let store = seeded_fixture(
            case["stored_username"].as_str().unwrap(),
            case["role"].as_str().unwrap(),
            case["auth_kind"].as_str().unwrap(),
        );
        // A pre-verification role change in this same owned store must be
        // reflected in both pure projections, rather than a seeded role.
        if case["name"] == "exact" {
            store.connection.execute("UPDATE users SET role='user'", []).unwrap();
        }
        store.connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        let matched = store.verify(
            case["requested_username"].as_str().unwrap(),
            case["attempt"].as_str().unwrap(),
        ).unwrap();
        let observed = matched.as_ref().and_then(|actual| actual.fixture_observation(&store));
        let login = login_plan(observed.as_ref(),
            fixture["token_id"].as_str().unwrap(),
            &fictional_access_value(),
            fixture["now"].as_f64().unwrap());
        let session = session_plan(observed.as_ref(),
            fixture["session"].as_str().unwrap(),
            fixture["now"].as_f64().unwrap(),
            SessionLifetime::Dashboard);
        if case["outcome"] == "match" {
            let actual = matched.as_ref().unwrap();
            if case["name"] == "exact" {
                assert_eq!(actual.role, "user");
            }
            let login = login.as_ref().unwrap();
            let session = session.as_ref().unwrap();
            assert_eq!(login.identity.user_id, actual.user_id);
            assert_eq!(login.identity.username, actual.username);
            assert_eq!(login.identity.role, actual.role);
            assert_eq!(session.identity, login.identity);
            assert_eq!(status(Some(login), CommitObservation::NotObserved),
                       PlanStatus::CommitRequired);
            assert_eq!(status(Some(session), CommitObservation::NotObserved),
                       PlanStatus::CommitRequired);
        } else {
            assert!(login.is_none() && session.is_none());
            assert_eq!(status(login.as_ref(), CommitObservation::NotObserved),
                       PlanStatus::Refused);
        }
    }
    // Existing verifier refusal, including missing user and malformed
    // stored rounds, must not produce any observed fixture.
    let missing = FixturePasswordLookup::new();
    missing.connection.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert!(missing.verify("missing-fictional-user", "fictional").unwrap().is_none());
    let malformed = seeded_fixture("Fictional-Person", "user", "password");
    malformed.connection.execute("UPDATE users SET password_iterations=0", []).unwrap();
    malformed.connection.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert!(matches!(malformed.verify("fictional-person", "fictional"), Err(LookupUnavailable)));
}

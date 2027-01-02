//! Test-only adapter proving parser -> shared digest -> exact SQLite join ->
//! private verified projection, not a credential boundary or principal grant.
//! Only privately owned fresh disposable memory or temporary-file fixtures are opened here.

use super::{
    observe_session as observe_fixture_session, resolve_session_stage, ObservedWebSession as Stage,
    WebSessionStageError,
};
use crate::private_token_digest::credential_digest;
use rusqlite::{params, Connection};

// Compose the same existing observer, not a second cookie verifier.
#[path = "principal_verified_stage_tests.rs"]
mod principal_verified_stage_tests;

enum Scenario {
    Normal,
    CurrentRole,
    Derived,
    Revoked,
    Orphan,
    Unavailable,
}

fn fictional_cookie() -> String {
    "fictional_".to_owned() + &"x".repeat(33)
}
struct Fixture {
    connection: Connection,
}
impl Fixture {
    fn new(scenario: Scenario) -> rusqlite::Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
             CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL, source_token_id TEXT);
             INSERT INTO users VALUES ('fictional-user','fictional-name','owner');",
        )?;
        let digest = credential_digest(&fictional_cookie());
        connection.execute(
            "INSERT INTO oauth_sessions VALUES (?, 'fictional-user', 21.0,NULL)",
            params![digest.as_slice()],
        )?;
        match scenario {
            Scenario::Normal => {}
            Scenario::CurrentRole => {
                connection
                    .execute_batch("UPDATE users SET role='user',username='fictional-renamed';")?;
            }
            Scenario::Derived => connection.execute_batch("UPDATE oauth_sessions SET source_token_id='fixture-source';")?,
            Scenario::Revoked => connection.execute_batch("DELETE FROM oauth_sessions;")?,
            Scenario::Orphan => connection.execute_batch("DELETE FROM users;")?,
            Scenario::Unavailable => connection.execute_batch("DROP TABLE oauth_sessions;")?,
        }
        connection.execute_batch("PRAGMA query_only=ON;")?;
        Ok(Self { connection })
    }

    fn observe(&self, headers: &[&str], now: f64) -> Stage {
        observe_fixture_session(&self.connection, headers, now)
    }
}

#[test]
fn actual_quoted_cookie_digest_join_and_current_role() {
    let store = Fixture::new(Scenario::Normal).unwrap();
    let raw = format!("userio_web_session={}", fictional_cookie());
    let quoted = format!("theme=day; userio_web_session=\"{}\"", fictional_cookie());
    let expected = Stage::Projected {
        user_id: "fictional-user".into(),
        username: "fictional-name".into(),
        role: "owner".into(),
        service_account: false,
        read_only: false,
    };
    assert_eq!(store.observe(&[&raw], 20.999), expected);
    assert_eq!(store.observe(&[&quoted], 20.999), expected);
    let changed = Fixture::new(Scenario::CurrentRole).unwrap();
    assert_eq!(
        changed.observe(&[&quoted], 20.999),
        Stage::Projected {
            user_id: "fictional-user".into(),
            username: "fictional-renamed".into(),
            role: "user".into(),
            service_account: false,
            read_only: false,
        }
    );
    assert_eq!(
        resolve_session_stage(&changed.connection, &[&quoted], 20.999),
        Ok(Some(changed.observe(&[&quoted], 20.999)))
    );
}

#[test]
fn refuses_missing_invalid_revoked_expired_or_unavailable() {
    let raw = format!("userio_web_session={}", fictional_cookie());
    let duplicate = format!("{raw}; {raw}");
    let other = "userio_web_session=".to_owned() + &"y".repeat(43);
    let store = Fixture::new(Scenario::Normal).unwrap();
    assert_eq!(store.observe(&[], 20.0), Stage::MissingCookie);
    assert_eq!(store.observe(&["theme=day"], 20.0), Stage::MissingCookie);
    assert_eq!(
        store.observe(&["userio_web_session=invalid"], 20.0),
        Stage::RefusedCookie
    );
    assert_eq!(store.observe(&[&duplicate], 20.0), Stage::RefusedCookie);
    assert_eq!(store.observe(&[&other], 20.0), Stage::NoMatch);
    for now in [21.0, 21.01] {
        assert_eq!(store.observe(&[&raw], now), Stage::NoMatch);
    }
    assert_eq!(store.observe(&[&raw], f64::NAN), Stage::Unavailable);
    for scenario in [Scenario::Revoked, Scenario::Orphan] {
        let store = Fixture::new(scenario).unwrap();
        assert_eq!(store.observe(&[&raw], 20.0), Stage::NoMatch);
        assert_eq!(
            resolve_session_stage(&store.connection, &[&raw], 20.0),
            Ok(None)
        );
    }
    let store = Fixture::new(Scenario::Unavailable).unwrap();
    assert_eq!(store.observe(&[&raw], 20.0), Stage::Unavailable);
    assert_eq!(
        resolve_session_stage(&store.connection, &[&raw], 20.0),
        Err(WebSessionStageError::Unavailable)
    );
}

// This fixture exercises the exact existing startup/opened ReadStore
// connection, unlike the independent in-memory query-only proof above.
// No production constructor or path is accepted from a request.
struct ReadOnlyFixtureFile(std::path::PathBuf);

impl ReadOnlyFixtureFile {
    fn new() -> Self {
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "userio-ro-auth-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    }
                    return Self(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("fictional directory: {error}"),
            }
        }
    }

    fn database(&self) -> std::path::PathBuf {
        let path = self.0.join("fictional.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
             CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL, source_token_id TEXT);
             CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
                revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT,oauth_client_id TEXT,oauth_connection_id TEXT,hidden_chats TEXT);
             CREATE TABLE oauth_connections(id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER,hidden_chats TEXT);
             INSERT INTO users VALUES ('fictional-session-user','fixture-session','owner'),
                                      ('fictional-stored-user','fixture-stored','user');"
        ).unwrap();
        db.execute(
            "INSERT INTO oauth_sessions VALUES (?1,'fictional-session-user',21.0,NULL)",
            params![credential_digest(&fictional_cookie()).as_slice()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO api_tokens (id,user_id,token_hash,kind,token_type,expires_at,scope)
             VALUES ('fictional-restricted','fictional-stored-user',?1,'personal','access',21.0,'read_only')",
            params![credential_digest("fictional-stored-only").as_slice()],
        ).unwrap();
        drop(db);
        path
    }
}

impl Drop for ReadOnlyFixtureFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn same_opened_read_store_observes_both_fictional_credentials_without_admission() {
    use crate::{
        private_stored_token::{match_stored_bearer, Scope},
        read_startup_config::{ReadDependencyState, ReadStartupConfig},
        read_startup_dependencies::open_read_dependencies,
    };
    let fixture = ReadOnlyFixtureFile::new();
    let path = fixture.database();
    let before = std::fs::read(&path).unwrap();
    let config = ReadStartupConfig::parse(path.to_str(), Some("")).unwrap();
    let opened = open_read_dependencies(&config).unwrap();
    let connection = &opened.store().connection;
    assert!(connection.is_readonly("main").unwrap());
    // Existing read-store open is SQLite read-only, not just query_only.
    // The private observation selects the actual current user row on this
    // exact connection and cannot produce an admitted owner.
    let header = format!("theme=day; userio_web_session=\"{}\"", fictional_cookie());
    assert_eq!(
        opened.store().observe_web_session(&[&header], 20.999),
        Stage::Projected {
            user_id: "fictional-session-user".into(),
            username: "fixture-session".into(),
            role: "owner".into(),
            service_account: false,
            read_only: false,
        }
    );
    assert_eq!(
        opened.store().observe_web_session(&[&header], 21.0),
        Stage::NoMatch
    );

    let foreign = format!("userio_web_session=fictional_{}", "y".repeat(33));
    assert_eq!(
        opened.store().observe_web_session(&[&foreign], 20.999),
        Stage::NoMatch
    );

    assert_eq!(
        opened.store().resolve_web_session_stage(&[&header], 20.999),
        Ok(Some(Stage::Projected {
            user_id: "fictional-session-user".into(),
            username: "fixture-session".into(),
            role: "owner".into(),
            service_account: false,
            read_only: false,
        }))
    );
    assert_eq!(
        opened.store().resolve_web_session_stage(&[], 20.999),
        Ok(None)
    );
    assert_eq!(
        opened.store().resolve_web_session_stage(&[&header], 21.0),
        Ok(None)
    );
    assert_eq!(
        opened
            .store()
            .resolve_web_session_stage(&[&foreign], 20.999),
        Ok(None)
    );
    assert_eq!(
        opened
            .store()
            .resolve_web_session_stage(&["userio_web_session=invalid"], 20.999),
        Err(WebSessionStageError::Refused)
    );
    assert_eq!(
        opened
            .store()
            .resolve_web_session_stage(&[&header], f64::NAN),
        Err(WebSessionStageError::Unavailable)
    );

    let bearer = match_stored_bearer(connection, "fictional-stored-only", 20.999)
        .unwrap()
        .unwrap();
    assert_eq!(bearer.metadata().owner_id(), "fictional-stored-user");
    assert_eq!(bearer.metadata().username(), "fixture-stored");
    assert_eq!(bearer.metadata().role(), "user");
    assert!(matches!(bearer.metadata().scope(), Scope::PersonalReadOnly));
    assert!(bearer.still_matches(20.999).unwrap());
    assert!(!bearer.still_matches(21.0).unwrap());
    assert!(
        match_stored_bearer(connection, "fictional-restricted", 20.0)
            .unwrap()
            .is_none()
    );
    assert!(
        match_stored_bearer(connection, "fictional-stored-only", 21.0)
            .unwrap()
            .is_none()
    );
    assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
    drop(bearer);
    drop(opened);
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn actual_linked_cookie_never_projects_an_unrestricted_user() {
    let store = Fixture::new(Scenario::Derived).unwrap();
    let header = format!("userio_web_session={}", fictional_cookie());
    assert_eq!(store.observe(&[&header], 20.0), Stage::Unavailable);
}

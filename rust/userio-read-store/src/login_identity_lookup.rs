//! Test-only lookup of a fictional previously verified login identity.
//! No external verifier, credentials, caller-provided identity assertion,
//! registration, principal admission, public route or actual database handle.
//! Legacy login_identity_user delegates to user(id OR username); this fixture
//! requires the exact stored user id and refuses orphan or ambiguous matches.

use rusqlite::{params, Connection};

enum Channel {
    Email,
    Telegram,
}
impl Channel {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Telegram => "telegram",
        }
    }
}

/// A verified identity from a completed email challenge or independent
/// Telegram verification. This test-only module has no production constructor.
/// No raw request fields are accepted alongside the exact fact.
struct VerifiedLoginIdentity<'a> {
    channel: Channel,
    identifier: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
struct CurrentUser {
    id: String,
    username: String,
    role: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Lookup {
    Unbound,
    Refused,
    Unavailable,
    Projected(CurrentUser),
}

// Own a newly created disposable DB only. Never accept a raw connection or
// URI. Fixtures populate fictional metadata, then freeze query_only.
struct Fixture {
    connection: Connection,
}
enum Scenario {
    Normal,
    RoleChanged,
    DuplicateIdentity,
    AliasCollision,
}
impl Fixture {
    fn new(scenario: Scenario) -> rusqlite::Result<Self> {
        let connection = Connection::open_in_memory()?;
        seed_rows(&connection, scenario)?;
        connection.execute_batch("PRAGMA query_only=ON;")?;
        Ok(Self { connection })
    }

    fn lookup(&self, verified: &VerifiedLoginIdentity<'_>) -> Lookup {
        self.lookup_rows(verified).unwrap_or(Lookup::Unavailable)
    }

    fn lookup_rows(&self, verified: &VerifiedLoginIdentity<'_>) -> rusqlite::Result<Lookup> {
        lookup_owned_rows(&self.connection, verified)
    }
}

fn seed_rows(connection: &Connection, scenario: Scenario) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE users (
            id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
            role TEXT NOT NULL
        );
        CREATE TABLE login_identities (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, channel TEXT NOT NULL,
            identifier TEXT NOT NULL, display_name TEXT NOT NULL DEFAULT '',
            verified_at REAL NOT NULL, created_at REAL NOT NULL
        );
        INSERT INTO users VALUES ('fictional-owner','fictional-owner-name','owner'),
            ('fictional-user','fictional-user-name','user'),
            ('fictional-alias','missing-id','user');
        INSERT INTO login_identities VALUES
            ('identity-a','fictional-owner','email','fictional@example.invalid','stale display',1,1),
            ('identity-b','fictional-user','telegram','fictional@example.invalid','stale display',1,1),
            ('identity-c','missing-id','email','orphan@example.invalid','stale display',1,1),
            ('identity-d','absent-id','email','removed@example.invalid','stale display',1,1);",
    )?;
    match scenario {
        Scenario::Normal => connection.execute_batch(
            "CREATE UNIQUE INDEX identity_unique ON login_identities(channel,identifier);",
        )?,
        Scenario::RoleChanged => connection.execute_batch(
            "CREATE UNIQUE INDEX identity_unique ON login_identities(channel,identifier);
            UPDATE users SET role='user',username='fictional-renamed' WHERE id='fictional-owner';",
        )?,
        Scenario::DuplicateIdentity => connection.execute_batch(
            "INSERT INTO login_identities VALUES
                ('identity-duplicate','fictional-user','email','fictional@example.invalid','duplicate',1,1);",
        )?,
        Scenario::AliasCollision => connection.execute_batch(
            "CREATE UNIQUE INDEX identity_unique ON login_identities(channel,identifier);
            INSERT INTO users VALUES ('fictional-collision','FICTIONAL-OWNER','user');",
        )?,
    }
    Ok(())
}

fn lookup_owned_rows(connection: &Connection, verified: &VerifiedLoginIdentity<'_>) -> rusqlite::Result<Lookup> {
    let query_only: bool = connection.query_row("PRAGMA query_only", [], |row| row.get(0))?;
    if !query_only || verified.identifier.is_empty() {
        return Ok(Lookup::Refused);
    }
    let mut identity = connection.prepare(
        "SELECT user_id FROM main.login_identities
         WHERE channel=? AND identifier=? LIMIT 2",
    )?;
    let mut rows = identity.query(params![verified.channel.as_str(), verified.identifier])?;
    let Some(row) = rows.next()? else {
        return Ok(Lookup::Unbound);
    };
    let user_id: String = row.get(0)?;
    if user_id.is_empty() || rows.next()?.is_some() {
        return Ok(Lookup::Refused);
    }
    // Count any legacy alias collision but never return a username-only
    // match, even if it is the sole row after the exact id was deleted.
    let mut users = connection.prepare(
        "SELECT id,username,role FROM main.users
         WHERE id=? OR username=? COLLATE NOCASE LIMIT 2",
    )?;
    let mut rows = users.query(params![&user_id, &user_id])?;
    let Some(row) = rows.next()? else {
        return Ok(Lookup::Refused);
    };
    let user = CurrentUser {
        id: row.get(0)?,
        username: row.get(1)?,
        role: row.get(2)?,
    };
    if user.id != user_id || rows.next()?.is_some() {
        return Ok(Lookup::Refused);
    }
    Ok(Lookup::Projected(user))
}

#[test]
fn exact_channel_and_current_user_row_only() {
    let store = Fixture::new(Scenario::Normal).unwrap();
    let identity = VerifiedLoginIdentity {
        channel: Channel::Email,
        identifier: "fictional@example.invalid",
    };
    assert_eq!(
        store.lookup(&identity),
        Lookup::Projected(CurrentUser {
            id: "fictional-owner".into(),
            username: "fictional-owner-name".into(),
            role: "owner".into(),
        })
    );
    let changed = Fixture::new(Scenario::RoleChanged).unwrap();
    assert_eq!(
        changed.lookup(&identity),
        Lookup::Projected(CurrentUser {
            id: "fictional-owner".into(),
            username: "fictional-renamed".into(),
            role: "user".into(),
        })
    );
    let identity = VerifiedLoginIdentity {
        channel: Channel::Telegram,
        identifier: "fictional@example.invalid",
    };
    assert_eq!(
        store.lookup(&identity),
        Lookup::Projected(CurrentUser {
            id: "fictional-user".into(),
            username: "fictional-user-name".into(),
            role: "user".into(),
        })
    );
}

#[test]
fn refuses_missing_bound_user_alias_or_duplicate_but_reports_unbound() {
    let store = Fixture::new(Scenario::Normal).unwrap();
    for identifier in ["orphan@example.invalid", "removed@example.invalid"] {
        assert_eq!(
            store.lookup(&VerifiedLoginIdentity {
                channel: Channel::Email,
                identifier,
            }),
            Lookup::Refused
        );
    }
    assert_eq!(
        store.lookup(&VerifiedLoginIdentity {
            channel: Channel::Email,
            identifier: "unbound@example.invalid",
        }),
        Lookup::Unbound
    );
    for scenario in [Scenario::DuplicateIdentity, Scenario::AliasCollision] {
        let store = Fixture::new(scenario).unwrap();
        assert_eq!(
            store.lookup(&VerifiedLoginIdentity {
                channel: Channel::Email,
                identifier: "fictional@example.invalid",
            }),
            Lookup::Refused
        );
    }
    assert!(store
        .connection
        .execute("DELETE FROM main.users", [])
        .is_err());
}

// Called only inside the same owned challenge fixture's post-COMMIT callback.
// Re-read exact committed row on that frozen connection; the identifier
// used below is read from the row, not independently supplied by a caller.
fn project_committed_fixture_identity(
    connection: &Connection,
    challenge_id: &str,
    destination: &str,
    consumed_at: f64,
) -> Lookup {
    let check = || -> rusqlite::Result<Lookup> {
        let read_only: bool = connection.query_row("PRAGMA query_only", [], |r| r.get(0))?;
        if !read_only || !connection.is_autocommit() || !consumed_at.is_finite() {
            return Ok(Lookup::Refused);
        }
        let mut stmt = connection.prepare(
            "SELECT channel,destination,consumed_at FROM main.login_challenges
             WHERE id=?1 AND channel='email' AND destination=?2 AND consumed_at=?3 LIMIT 2",
        )?;
        let mut rows = stmt.query(params![challenge_id, destination, consumed_at])?;
        let Some(row) = rows.next()? else { return Ok(Lookup::Refused); };
        let channel: String = row.get(0)?;
        let identifier: String = row.get(1)?;
        let observed_at: f64 = row.get(2)?;
        if channel != "email" || identifier != destination || observed_at != consumed_at || rows.next()?.is_some() {
            return Ok(Lookup::Refused);
        }
        let identity = VerifiedLoginIdentity { channel: Channel::Email, identifier: &identifier };
        lookup_owned_rows(connection, &identity)
    };
    check().unwrap_or(Lookup::Unavailable)
}

#[test]
fn actual_owned_committed_challenge_only_projects_current_exact_identity() {
    use crate::login_challenge_plan::transaction_fixture_tests::{FixtureFailure, FixtureOutcome, OwnedChallengeFixture};
    for (scenario, orphan, unbound, expected) in [
        (Scenario::Normal, false, false, Lookup::Projected(CurrentUser {
            id: "fictional-owner".into(), username: "fictional-owner-name".into(), role: "owner".into(),
        })),
        (Scenario::RoleChanged, false, false, Lookup::Projected(CurrentUser {
            id: "fictional-owner".into(), username: "fictional-renamed".into(), role: "user".into(),
        })),
        (Scenario::Normal, true, false, Lookup::Refused),
        (Scenario::Normal, false, true, Lookup::Unbound),
        (Scenario::DuplicateIdentity, false, false, Lookup::Refused),
        (Scenario::AliasCollision, false, false, Lookup::Refused),
    ] {
        let mut fixture = OwnedChallengeFixture::new_with_identity_seed(FixtureFailure::None, |db| {
            seed_rows(db, scenario).unwrap();
            if orphan {
                db.execute("UPDATE login_identities SET user_id='missing-id' WHERE id='identity-a'", []).unwrap();
            }
            if unbound {
                db.execute("DELETE FROM login_identities WHERE id='identity-a'", []).unwrap();
            }
        });
        let mut observations = Vec::new();
        let actual = fixture.attempt_then_observe(
            true, "fictional@example.invalid", "123456", 10.0,
            &mut |db, challenge_id, destination, at| {
                assert_eq!((challenge_id, destination, at), ("match", "fictional@example.invalid", 10.0));
                observations.push(project_committed_fixture_identity(db, challenge_id, destination, at));
                // No other channel/identifier or stale time may reuse this row.
                assert_eq!(project_committed_fixture_identity(db, challenge_id, "other@example.invalid", at), Lookup::Refused);
                assert_eq!(project_committed_fixture_identity(db, challenge_id, destination, 11.0), Lookup::Refused);
            },
        );
        assert_eq!(actual, FixtureOutcome::ConsumePrerequisiteCommitted);
        assert_eq!(observations, [expected]);
    }
}

#[test]
fn wrong_proof_and_rollback_never_invoke_same_store_observer() {
    use crate::login_challenge_plan::transaction_fixture_tests::{FixtureFailure, FixtureOutcome, OwnedChallengeFixture};
    for (failure, code, expected) in [
        (FixtureFailure::None, "000000", FixtureOutcome::AttemptsCommitted),
        (FixtureFailure::Consume, "123456", FixtureOutcome::Unavailable),
    ] {
        let mut fixture = OwnedChallengeFixture::new_with_identity_seed(failure, |db| {
            seed_rows(db, Scenario::Normal).unwrap();
        });
        let mut called = false;
        assert_eq!(fixture.attempt_then_observe(
            true, "fictional@example.invalid", code, 10.0, &mut |_, _, _, _| { called = true; }
        ), expected);
        assert!(!called);
    }
}

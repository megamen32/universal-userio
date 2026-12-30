//! Test-only adapter proving parser -> shared digest -> exact SQLite join ->
//! private verified projection, not a credential boundary or principal grant.
//! Only a privately owned fresh disposable memory DB can be opened here.

use super::{
    project_web_session, VerifiedWebSessionMatch, WebSessionObservation, WebSessionProjection,
};
use crate::private_token_digest::credential_digest;
use crate::web_session_cookie::{select_web_session_digest, CookieDigestSelection};
use rusqlite::{params, Connection};

enum Scenario {
    Normal,
    CurrentRole,
    Revoked,
    Orphan,
    Unavailable,
}
#[derive(Debug, PartialEq, Eq)]
enum Stage {
    MissingCookie,
    RefusedCookie,
    NoMatch,
    Unavailable,
    Projected {
        user_id: String,
        username: String,
        role: String,
        service_account: bool,
        read_only: bool,
    },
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
             CREATE TABLE oauth_sessions (session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL);
             INSERT INTO users VALUES ('fictional-user','fictional-name','owner');",
        )?;
        let digest = credential_digest(&fictional_cookie());
        connection.execute(
            "INSERT INTO oauth_sessions VALUES (?, 'fictional-user', 21.0)",
            params![digest.as_slice()],
        )?;
        match scenario {
            Scenario::Normal => {}
            Scenario::CurrentRole => {
                connection
                    .execute_batch("UPDATE users SET role='user',username='fictional-renamed';")?;
            }
            Scenario::Revoked => connection.execute_batch("DELETE FROM oauth_sessions;")?,
            Scenario::Orphan => connection.execute_batch("DELETE FROM users;")?,
            Scenario::Unavailable => connection.execute_batch("DROP TABLE oauth_sessions;")?,
        }
        connection.execute_batch("PRAGMA query_only=ON;")?;
        Ok(Self { connection })
    }

    fn observe(&self, headers: &[&str], now: f64) -> Stage {
        match select_web_session_digest(headers) {
            CookieDigestSelection::Missing => Stage::MissingCookie,
            CookieDigestSelection::Refused => Stage::RefusedCookie,
            CookieDigestSelection::Parsed(digest) => {
                self.lookup(digest, now).unwrap_or(Stage::Unavailable)
            }
        }
    }

    // Only the test parser's exact selected digest reaches this private step.
    // No API accepts a raw DB, user id, role, or precomputed match assertion.
    fn lookup(&self, digest: [u8; 32], now: f64) -> rusqlite::Result<Stage> {
        let query_only: bool = self
            .connection
            .query_row("PRAGMA query_only", [], |row| row.get(0))?;
        if !query_only || !now.is_finite() {
            return Ok(Stage::Unavailable);
        }
        let mut statement = self.connection.prepare(
            "SELECT u.id,u.username,u.role,s.expires_at FROM main.oauth_sessions s
             JOIN main.users u ON u.id=s.user_id
             WHERE s.session_hash=? AND s.expires_at>? LIMIT 2",
        )?;
        let mut rows = statement.query(params![digest.as_slice(), now])?;
        let Some(row) = rows.next()? else {
            return Ok(Stage::NoMatch);
        };
        let user_id: String = row.get(0)?;
        let username: String = row.get(1)?;
        let current_role: String = row.get(2)?;
        let expires_at: f64 = row.get(3)?;
        if rows.next()?.is_some() {
            return Ok(Stage::Unavailable);
        }
        // The fact is created exclusively after the actual matched same-store
        // row; projection rechecks strict expiry at precisely the same time.
        let observation = WebSessionObservation::Verified(VerifiedWebSessionMatch {
            user_id: &user_id,
            username: &username,
            current_role: &current_role,
            expires_at,
        });
        Ok(match project_web_session(observation, now) {
            WebSessionProjection::Matched(row) => Stage::Projected {
                user_id: row.user_id().to_owned(),
                username: row.username().to_owned(),
                role: row.role().to_owned(),
                service_account: row.service_account(),
                read_only: row.read_only(),
            },
            WebSessionProjection::NoMatch => Stage::NoMatch,
            WebSessionProjection::Unavailable => Stage::Unavailable,
        })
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
    }
    let store = Fixture::new(Scenario::Unavailable).unwrap();
    assert_eq!(store.observe(&[&raw], 20.0), Stage::Unavailable);
}

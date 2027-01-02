//! Existing visitor transaction: reuse only, after the existing host gate.
//! No token creation, user creation, cookie issuance, principal or route.
//! The mutable visitor store adapter remains unconnected to the HTTP runtime.

use crate::{
    anonymous_visitor_plan::{plan_visitor_request, AutoAccountHosts, VisitorRequestStep},
    private_token_digest::credential_digest,
};
use rusqlite::{params, Connection, TransactionBehavior};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ObservedVisitor {
    user_id: String,
    username: String,
    role: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VisitorReuse {
    DisabledByHost,
    FreshTokenRequired,
    CreationRequired,
    Reused(ObservedVisitor),
}

#[derive(Debug)]
pub(crate) enum VisitorReuseError {
    InvalidClock,
    AmbiguousExistingRow,
    Store(rusqlite::Error),
}

impl From<rusqlite::Error> for VisitorReuseError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Store(value)
    }
}

/// Actual existing-session branch. The future writable adapter owns this
/// connection and must have completed the earlier credential stages. The
/// returned observation does not grant resource access.
pub(crate) fn reuse_existing_visitor(
    connection: &mut Connection,
    hosts: &AutoAccountHosts,
    host_headers: &[&str],
    decoded_cookie: Option<&str>,
    now: f64,
) -> Result<VisitorReuse, VisitorReuseError> {
    match plan_visitor_request(hosts, host_headers, false, decoded_cookie).step() {
        VisitorRequestStep::DisabledByHost => return Ok(VisitorReuse::DisabledByHost),
        VisitorRequestStep::NeedFreshOpaqueToken => return Ok(VisitorReuse::FreshTokenRequired),
        VisitorRequestStep::LookupUsingValidCookie => {}
        VisitorRequestStep::ReuseRequestCache => unreachable!("cache not supplied"),
    }
    if !now.is_finite() {
        return Err(VisitorReuseError::InvalidClock);
    }
    // The existing planner established that this exact decoded cookie was valid.
    let Some(cookie) = decoded_cookie else {
        return Ok(VisitorReuse::FreshTokenRequired);
    };
    let digest = credential_digest(cookie);
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let observed = {
        let mut statement = tx.prepare(
            "SELECT u.id,u.username,u.role FROM main.visitor_sessions v
             JOIN main.users u ON u.id=v.user_id WHERE v.visitor_hash=? LIMIT 2",
        )?;
        let mut rows = statement.query(params![digest.as_slice()])?;
        let observed = if let Some(row) = rows.next()? {
            Some(ObservedVisitor {
                user_id: row.get(0)?,
                username: row.get(1)?,
                role: row.get(2)?,
            })
        } else {
            None
        };
        if rows.next()?.is_some() {
            return Err(VisitorReuseError::AmbiguousExistingRow);
        }
        observed
    };
    let Some(observed) = observed else {
        tx.rollback()?;
        // Never fabricate a matched visitor or issue a new credential.
        return Ok(VisitorReuse::CreationRequired);
    };
    let changed = tx.execute(
        "UPDATE main.visitor_sessions SET last_seen=?
         WHERE visitor_hash=? AND user_id=?",
        params![now, digest.as_slice(), observed.user_id],
    )?;
    if changed != 1 {
        return Err(VisitorReuseError::AmbiguousExistingRow);
    }
    tx.commit()?;
    Ok(VisitorReuse::Reused(observed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT NOT NULL, role TEXT NOT NULL);
             CREATE TABLE visitor_sessions (visitor_hash BLOB PRIMARY KEY, user_id TEXT UNIQUE NOT NULL,
                created_at REAL NOT NULL, last_seen REAL NOT NULL);
             INSERT INTO users VALUES ('fictional-user','fictional-name','user'), ('other-user','other-name','user');",
        )
        .unwrap();
        for (cookie, user) in [
            ("x".repeat(43), "fictional-user"),
            ("y".repeat(43), "other-user"),
        ] {
            conn.execute(
                "INSERT INTO visitor_sessions VALUES (?, ?, 1, 2)",
                params![credential_digest(&cookie).as_slice(), user],
            )
            .unwrap();
        }
        conn
    }

    fn seen(conn: &Connection, user: &str) -> f64 {
        conn.query_row(
            "SELECT last_seen FROM visitor_sessions WHERE user_id=?",
            [user],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn exact_existing_row_updates_then_returns_current_observation() {
        let mut conn = fixture();
        let hosts = AutoAccountHosts::from_explicit_config("fictional.invalid");
        let cookie = "x".repeat(43);
        assert_eq!(
            reuse_existing_visitor(
                &mut conn,
                &hosts,
                &["fictional.invalid"],
                Some(&cookie),
                10.0
            )
            .unwrap(),
            VisitorReuse::Reused(ObservedVisitor {
                user_id: "fictional-user".into(),
                username: "fictional-name".into(),
                role: "user".into(),
            })
        );
        assert_eq!(seen(&conn, "fictional-user"), 10.0);
        assert_eq!(seen(&conn, "other-user"), 2.0);
    }

    #[test]
    fn no_match_or_bad_host_or_cookie_never_updates_and_failure_rolls_back() {
        let mut conn = fixture();
        let hosts = AutoAccountHosts::from_explicit_config("fictional.invalid");
        let cookie = "x".repeat(43);
        let foreign = "z".repeat(43);
        assert_eq!(
            reuse_existing_visitor(&mut conn, &hosts, &["foreign.invalid"], Some(&cookie), 10.0)
                .unwrap(),
            VisitorReuse::DisabledByHost
        );
        assert_eq!(
            reuse_existing_visitor(
                &mut conn,
                &hosts,
                &["fictional.invalid"],
                Some("invalid"),
                10.0
            )
            .unwrap(),
            VisitorReuse::FreshTokenRequired
        );
        assert_eq!(
            reuse_existing_visitor(
                &mut conn,
                &hosts,
                &["fictional.invalid"],
                Some(&foreign),
                10.0
            )
            .unwrap(),
            VisitorReuse::CreationRequired
        );
        assert!(matches!(
            reuse_existing_visitor(
                &mut conn,
                &hosts,
                &["fictional.invalid"],
                Some(&cookie),
                f64::NAN
            ),
            Err(VisitorReuseError::InvalidClock)
        ));
        conn.execute_batch("CREATE TRIGGER refuse_update BEFORE UPDATE ON visitor_sessions BEGIN SELECT RAISE(ABORT,'fictional refusal'); END;").unwrap();
        assert!(matches!(
            reuse_existing_visitor(
                &mut conn,
                &hosts,
                &["fictional.invalid"],
                Some(&cookie),
                10.0
            ),
            Err(VisitorReuseError::Store(_))
        ));
        assert_eq!(seen(&conn, "fictional-user"), 2.0);
        assert_eq!(seen(&conn, "other-user"), 2.0);
    }
}

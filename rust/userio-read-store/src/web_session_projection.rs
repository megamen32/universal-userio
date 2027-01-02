//! Pure projection of an independently verified legacy web-session join.
//! No cookie parser, token digest, row query, session creation, auth fallback,
//! or owner admission. A maintained compatible cookie parser and a verified
//! same-store session lookup must still be supplied before this can be used.
//! There is intentionally no production constructor for a successful match.

use crate::web_session_cookie::{select_web_session_digest, CookieDigestSelection};
use rusqlite::{params, Connection};

/// Current joined user row from an independently checked session lookup.
/// Neither a supplied user id nor a caller assertion can construct this fact.
pub(crate) struct VerifiedWebSessionMatch<'a> {
    user_id: &'a str,
    username: &'a str,
    current_role: &'a str,
    expires_at: f64,
    source_token_id: Option<&'a str>,
}

pub(crate) enum WebSessionObservation<'a> {
    Unavailable,
    NoMatch,
    Verified(VerifiedWebSessionMatch<'a>),
}

/// Private diagnostic projection only, never an AdmittedOwner or capability.
#[derive(PartialEq, Eq)]
pub(crate) struct ProjectedWebSessionPrincipal<'a> {
    user_id: &'a str,
    username: &'a str,
    role: &'a str,
}

impl<'a> ProjectedWebSessionPrincipal<'a> {
    pub(crate) fn user_id(&self) -> &'a str {
        self.user_id
    }

    pub(crate) fn username(&self) -> &'a str {
        self.username
    }

    pub(crate) fn role(&self) -> &'a str {
        self.role
    }

    pub(crate) fn service_account(&self) -> bool {
        false
    }

    pub(crate) fn read_only(&self) -> bool {
        false
    }
}

pub(crate) enum WebSessionProjection<'a> {
    Unavailable,
    NoMatch,
    Matched(ProjectedWebSessionPrincipal<'a>),
}

/// Preserve the strict expiry boundary of the existing SQL selection.
/// NoMatch includes a missing/removed session or a missing joined user.
/// Invalid clock/expiry metadata is an explicit refusal, not a match.
/// The eventual verified lookup must compare expiry at its own observed
/// time on the same connection. No authorization is inferred from this DTO.
pub(crate) fn project_web_session(
    observation: WebSessionObservation<'_>,
    observed_at: f64,
) -> WebSessionProjection<'_> {
    use WebSessionObservation::*;
    if !observed_at.is_finite() {
        return WebSessionProjection::Unavailable;
    }
    let row = match observation {
        Unavailable => return WebSessionProjection::Unavailable,
        NoMatch => return WebSessionProjection::NoMatch,
        Verified(row) => row,
    };
    // A linked session requires the originating credential and live family policy.
    // This candidate cannot resolve that policy; error, not fallback or owner.
    if row.source_token_id.is_some() || !row.expires_at.is_finite() {
        return WebSessionProjection::Unavailable;
    }
    if row.expires_at <= observed_at {
        return WebSessionProjection::NoMatch;
    }
    WebSessionProjection::Matched(ProjectedWebSessionPrincipal {
        user_id: row.user_id,
        username: row.username,
        role: row.current_role,
    })
}

// The result is a credential observation only; the resolver and owner admission remain separate.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ObservedWebSession {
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

fn observe_session(connection: &Connection, headers: &[&str], now: f64) -> ObservedWebSession {
    match select_web_session_digest(headers) {
        CookieDigestSelection::Missing => ObservedWebSession::MissingCookie,
        CookieDigestSelection::Refused => ObservedWebSession::RefusedCookie,
        CookieDigestSelection::Parsed(digest) => {
            lookup_session(connection, digest, now).unwrap_or(ObservedWebSession::Unavailable)
        }
    }
}

fn lookup_session(
    connection: &Connection,
    digest: [u8; 32],
    now: f64,
) -> rusqlite::Result<ObservedWebSession> {
    let query_only: bool = connection.query_row("PRAGMA query_only", [], |row| row.get(0))?;
    if (!query_only && !connection.is_readonly("main")?) || !now.is_finite() {
        return Ok(ObservedWebSession::Unavailable);
    }
    lookup_session_row(connection,digest,now)
}

/// Same exact cookie digest/user/expiry join; callers establish custody.
fn lookup_session_row(connection:&Connection,digest:[u8;32],now:f64)->rusqlite::Result<ObservedWebSession>{
    let mut statement = connection.prepare(
        "SELECT u.id,u.username,u.role,s.expires_at FROM main.oauth_sessions s
         JOIN main.users u ON u.id=s.user_id
         WHERE s.session_hash=? AND s.expires_at>? LIMIT 2",
    )?;
    let mut rows = statement.query(params![digest.as_slice(), now])?;
    let Some(row) = rows.next()? else {
        return Ok(ObservedWebSession::NoMatch);
    };
    let user_id: String = row.get(0)?;
    let username: String = row.get(1)?;
    let current_role: String = row.get(2)?;
    let expires_at: f64 = row.get(3)?;
    if rows.next()?.is_some() {
        return Ok(ObservedWebSession::Unavailable);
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
        WebSessionProjection::Matched(row) => ObservedWebSession::Projected {
            user_id: row.user_id().to_owned(),
            username: row.username().to_owned(),
            role: row.role().to_owned(),
            service_account: row.service_account(),
            read_only: row.read_only(),
        },
        WebSessionProjection::NoMatch => ObservedWebSession::NoMatch,
        WebSessionProjection::Unavailable => ObservedWebSession::Unavailable,
    })
}

/// A refusal or unavailable verifier must stop the existing lazy resolver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WebSessionStageError {
    Refused,
    Unavailable,
}

fn resolve_session_stage(
    connection: &Connection,
    headers: &[&str],
    now: f64,
) -> crate::principal_resolution::StageResult<ObservedWebSession, WebSessionStageError> {
    match observe_session(connection, headers, now) {
        ObservedWebSession::MissingCookie | ObservedWebSession::NoMatch => Ok(None),
        ObservedWebSession::RefusedCookie => Err(WebSessionStageError::Refused),
        ObservedWebSession::Unavailable => Err(WebSessionStageError::Unavailable),
        matched @ ObservedWebSession::Projected { .. } => Ok(Some(matched)),
    }
}

/// Reobserve the exact already presented web cookie on an actual retained
/// writable transaction. This returns identity only, not a write grant.
pub(crate) fn observe_web_session_in_write_transaction(
    tx:&rusqlite::Transaction<'_>,headers:&[&str],now:f64,
)->ObservedWebSession{
    let writable=tx.query_row("PRAGMA query_only",[],|r|r.get::<_,bool>(0)).ok()==Some(false)
        &&tx.is_readonly("main").ok()==Some(false)&&!tx.is_autocommit()&&now.is_finite();
    if !writable{return ObservedWebSession::Unavailable;}
    match select_web_session_digest(headers){
        CookieDigestSelection::Missing=>ObservedWebSession::MissingCookie,
        CookieDigestSelection::Refused=>ObservedWebSession::RefusedCookie,
        CookieDigestSelection::Parsed(digest)=>lookup_session_row(tx,digest,now).unwrap_or(ObservedWebSession::Unavailable),
    }
}

impl crate::ReadStore {
    /// Observe the existing session on this exact opened store. This is not admission.
    pub(crate) fn observe_web_session(&self, headers: &[&str], now: f64) -> ObservedWebSession {
        observe_session(&self.connection, headers, now)
    }

    /// The existing resolver's stage result, retaining the already observed row
    /// and never establishing an admitted owner or permission.
    pub(crate) fn resolve_web_session_stage(
        &self,
        headers: &[&str],
        now: f64,
    ) -> crate::principal_resolution::StageResult<ObservedWebSession, WebSessionStageError> {
        resolve_session_stage(&self.connection, headers, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fictional_join(role: &str, expires_at: f64) -> WebSessionObservation<'_> {
        WebSessionObservation::Verified(VerifiedWebSessionMatch {
            user_id: "fictional-user",
            username: "Synthetic Display",
            current_role: role,
            expires_at,
            source_token_id: None,
        })
    }

    #[test]
    fn exact_current_row_and_strict_expiry_without_owner_admission() {
        for role in ["owner", "user", "unrecognized"] {
            let WebSessionProjection::Matched(principal) =
                project_web_session(fictional_join(role, 20.25), 20.0)
            else {
                panic!("verified fictional match");
            };
            assert_eq!(principal.user_id(), "fictional-user");
            assert_eq!(principal.username(), "Synthetic Display");
            assert_eq!(principal.role(), role);
            assert!(!principal.service_account());
            assert!(!principal.read_only());
        }
        for expiry in [19.9, 20.0] {
            assert!(matches!(
                project_web_session(fictional_join("owner", expiry), 20.0),
                WebSessionProjection::NoMatch
            ));
        }
    }

    #[test]
    fn missing_removed_and_unavailable_never_project_a_principal() {
        assert!(matches!(
            project_web_session(WebSessionObservation::NoMatch, 20.0),
            WebSessionProjection::NoMatch
        ));
        assert!(matches!(
            project_web_session(WebSessionObservation::Unavailable, 20.0),
            WebSessionProjection::Unavailable
        ));
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                project_web_session(fictional_join("owner", 21.0), invalid),
                WebSessionProjection::Unavailable
            ));
            assert!(matches!(
                project_web_session(fictional_join("owner", invalid), 20.0),
                WebSessionProjection::Unavailable
            ));
        }
    }
    #[test]
    fn exact_existing_cookie_reobserved_on_actual_write_transaction() {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE oauth_sessions(user_id TEXT,session_hash BLOB,expires_at REAL);INSERT INTO users VALUES('owner','owner','owner')").unwrap();
        let cookie=format!("userio_web_session=fictional_{}","x".repeat(33));
        let wrong=format!("userio_web_session=fictional_{}","y".repeat(33));
        let CookieDigestSelection::Parsed(digest)=select_web_session_digest(&[cookie.as_str()]) else{panic!("fixture cookie")};
        db.execute("INSERT INTO oauth_sessions VALUES('owner',?1,50.)",[digest.as_slice()]).unwrap();
        assert_eq!(observe_session(&db,&[cookie.as_str()],10.),ObservedWebSession::Unavailable);
        let tx=db.transaction().unwrap();
        assert!(matches!(observe_web_session_in_write_transaction(&tx,&[cookie.as_str()],10.),ObservedWebSession::Projected{user_id,..} if user_id=="owner"));
        assert_eq!(observe_web_session_in_write_transaction(&tx,&[cookie.as_str()],50.),ObservedWebSession::NoMatch);
        assert_eq!(observe_web_session_in_write_transaction(&tx,&[wrong.as_str()],10.),ObservedWebSession::NoMatch);
        tx.rollback().unwrap();
    }

}

// The child alone may construct a verified match after a fictional SQL join.
// No production constructor or arbitrary connection is introduced.
#[cfg(test)]
#[path = "web_session_stage_fixture.rs"]
mod stage_fixture;

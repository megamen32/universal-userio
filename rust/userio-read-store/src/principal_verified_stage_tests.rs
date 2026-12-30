//! Test-only composition of actual private comparison/digest/store stages.
//! Fictional database and configured value live solely in this fixture.
//! No public auth adapter, principal admission or unsupported-stage fallback.
use crate::{
    configured_auth_match::{
        configured_service_match, ConfiguredAuthMatchError, ConfiguredServiceMatch,
    },
    principal_resolution::{resolve, PrincipalOrigin, StageResult, VerifiedPrincipalStages},
    private_stored_token::{match_stored_bearer, Scope, StoredTokenError, VerifiedStoredToken},
    private_token_digest::credential_digest,
};
use rusqlite::{params, Connection};
use super::{fictional_cookie, observe_fixture_session, Stage as CookieStage};

const SERVICE: &str = "fictional-stage-service";
const STORED: &str = "fictional-stage-stored";

enum FixtureVerified<'s> {
    Service {
        _matched: ConfiguredServiceMatch,
        owner_id: String,
        username: String,
        role: String,
    },
    Stored(VerifiedStoredToken<'s>),
    Web(CookieStage),
}

#[derive(Debug)]
enum FixtureError {
    Comparison(ConfiguredAuthMatchError),
    Stored(StoredTokenError),
    MissingConfiguredOwner(rusqlite::Error),
    WebSessionUnavailable,
    WebSessionRefused,
    UnexpectedLowerStage,
}

struct Fixture<'s> {
    db: &'s OwnedFixtureDatabase,
    authorization: &'s str,
    cookie_headers: &'s [&'s str],
    called: Vec<PrincipalOrigin>,
}

impl<'s> VerifiedPrincipalStages for Fixture<'s> {
    type Principal = FixtureVerified<'s>;
    type Error = FixtureError;

    fn configured_service(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::ConfiguredService);
        let Some(matched) = configured_service_match(self.authorization, SERVICE)
            .map_err(FixtureError::Comparison)?
        else {
            return Ok(None);
        };
        // Same legacy configured owner selection, only in the fictional
        // in-memory database. Missing owner is not a fallback or default.
        let (owner_id, username, role) = self
            .db
            .connection
            .query_row(
                "SELECT u.id,u.username,u.role FROM settings s JOIN users u ON u.id=s.value
             WHERE s.key='service_owner_user_id'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(FixtureError::MissingConfiguredOwner)?;
        Ok(Some(FixtureVerified::Service {
            _matched: matched,
            owner_id,
            username,
            role,
        }))
    }

    fn stored_bearer(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::StoredBearer);
        let Some(raw) = self.authorization.strip_prefix("Bearer ") else {
            return Ok(None);
        };
        let raw =
            raw.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c));
        let db: &'s Connection = &self.db.connection;
        Ok(match_stored_bearer(db, raw, 10.0)
            .map_err(FixtureError::Stored)?
            .map(FixtureVerified::Stored))
    }

    fn web_session(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::WebSession);
        match observe_fixture_session(&self.db.connection, self.cookie_headers, 10.0) {
            CookieStage::MissingCookie | CookieStage::NoMatch => Ok(None),
            CookieStage::RefusedCookie => Err(FixtureError::WebSessionRefused),
            CookieStage::Unavailable => Err(FixtureError::WebSessionUnavailable),
            matched @ CookieStage::Projected { .. } => Ok(Some(FixtureVerified::Web(matched))),
        }
    }

    fn anonymous_visitor(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::AnonymousVisitor);
        Err(FixtureError::UnexpectedLowerStage)
    }

    fn trusted_proxy(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::TrustedProxy);
        Err(FixtureError::UnexpectedLowerStage)
    }
}

enum Scenario {
    Normal,
    MissingConfiguredOwner,
    MissingStoredTable,
    MissingWebTable,
    ExpiredWeb,
    OrphanWeb,
}

// This wrapper is private to the test and cannot be supplied an external
// connection. All three stages borrow the same new query-only database.
struct OwnedFixtureDatabase {
    connection: Connection,
}

fn database(scenario: Scenario) -> OwnedFixtureDatabase {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
         CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
             revoked_at REAL, kind TEXT NOT NULL, token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
         INSERT INTO users VALUES('fictional-service-owner','fixture-service','owner'),
                                 ('fictional-stored-user','fixture-stored','user'),
                                 ('fictional-session-user','fixture-session','owner');
         CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL);
         INSERT INTO settings VALUES('service_owner_user_id','fictional-service-owner');"
    ).unwrap();
    // Two fictional restricted rows, one matches the configured value too.
    // The overlap is evidence for precedence, never a production setting.
    for (id, value) in [("fixture-overlap", SERVICE), ("fixture-stored", STORED)] {
        db.execute(
            "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope)
             VALUES(?1,'fictional-stored-user',?2,'personal','access','read_only')",
            params![id, credential_digest(value).as_slice()],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO oauth_sessions VALUES(?1,'fictional-session-user',11.0)",
        params![credential_digest(&fictional_cookie()).as_slice()],
    ).unwrap();
    // Current role/username are deliberately changed before any verifier.
    db.execute("UPDATE users SET username='fixture-session-current',role='user'
                WHERE id='fictional-session-user'", []).unwrap();
    match scenario {
        Scenario::Normal => {}
        Scenario::MissingConfiguredOwner => {
            db.execute("DELETE FROM settings WHERE key='service_owner_user_id'", []).unwrap();
        }
        Scenario::MissingStoredTable => { db.execute_batch("DROP TABLE api_tokens").unwrap(); }
        Scenario::MissingWebTable => { db.execute_batch("DROP TABLE oauth_sessions").unwrap(); }
        Scenario::ExpiredWeb => { db.execute("UPDATE oauth_sessions SET expires_at=10.0", []).unwrap(); }
        Scenario::OrphanWeb => { db.execute("DELETE FROM users WHERE id='fictional-session-user'", []).unwrap(); }
    }
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    OwnedFixtureDatabase { connection: db }
}

#[test]
fn actual_configured_match_precedes_stored_match_and_preserves_origin() {
    let db = database(Scenario::Normal);
    let authorization = format!("Bearer {SERVICE}");
    let cookie = format!("userio_web_session={}", fictional_cookie());
    // Independently establish that the exact synthetic stored row also matches.
    assert!(match_stored_bearer(&db.connection, SERVICE, 10.0).unwrap().is_some());
    assert!(matches!(observe_fixture_session(&db.connection, &[&cookie], 10.0),
                     CookieStage::Projected { .. }));
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
        cookie_headers: &[&cookie],
        called: vec![],
    };
    let match_result = resolve(&mut f, true).unwrap().unwrap();
    assert_eq!(match_result.origin(), PrincipalOrigin::ConfiguredService);
    let FixtureVerified::Service {
        owner_id,
        username,
        role,
        ..
    } = match_result.principal()
    else {
        panic!("wrong verified origin")
    };
    assert_eq!(
        (owner_id.as_str(), username.as_str(), role.as_str()),
        ("fictional-service-owner", "fixture-service", "owner")
    );
    assert_eq!(f.called, [PrincipalOrigin::ConfiguredService]);
}

#[test]
fn actual_stored_match_keeps_restriction_facts_and_does_not_evaluate_lower_stages() {
    let db = database(Scenario::Normal);
    let authorization = format!("Bearer  {STORED}  ");
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
        cookie_headers: &[&cookie],
        called: vec![],
    };
    let match_result = resolve(&mut f, true).unwrap().unwrap();
    assert_eq!(match_result.origin(), PrincipalOrigin::StoredBearer);
    let FixtureVerified::Stored(receipt) = match_result.principal() else {
        panic!("wrong verified origin")
    };
    assert_eq!(receipt.metadata().owner_id(), "fictional-stored-user");
    assert_eq!(receipt.metadata().token_id(), "fixture-stored");
    assert_eq!(receipt.metadata().role(), "user");
    assert!(matches!(
        receipt.metadata().scope(),
        Scope::PersonalReadOnly
    ));
    assert!(receipt.still_matches(10.0).unwrap());
    assert_eq!(
        f.called,
        [
            PrincipalOrigin::ConfiguredService,
            PrincipalOrigin::StoredBearer
        ]
    );
}

#[test]
fn actual_no_match_or_error_differs_from_unavailable_lower_stage() {
    let db = database(Scenario::Normal);
    for authorization in ["Bearer fictional-absent", ""] {
        let mut f = Fixture {
            db: &db,
            authorization,
            cookie_headers: &[],
            called: vec![],
        };
        assert!(matches!(
            resolve(&mut f, true),
            Err(FixtureError::UnexpectedLowerStage)
        ));
        assert_eq!(
            f.called,
            [
                PrincipalOrigin::ConfiguredService,
                PrincipalOrigin::StoredBearer,
                PrincipalOrigin::WebSession,
                PrincipalOrigin::AnonymousVisitor
            ]
        );
    }
    let db = database(Scenario::MissingConfiguredOwner);
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let authorization = format!("Bearer {SERVICE}");
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
        cookie_headers: &[&cookie],
        called: vec![],
    };
    assert!(matches!(
        resolve(&mut f, true),
        Err(FixtureError::MissingConfiguredOwner(_))
    ));
    assert_eq!(f.called, [PrincipalOrigin::ConfiguredService]);
}

#[test]
fn same_owned_store_web_is_third_and_preserves_current_unrestricted_identity() {
    let db = database(Scenario::Normal);
    let cookie = format!("theme=day; userio_web_session=\"{}\"", fictional_cookie());
    for authorization in ["", "Bearer fictional-absent"] {
        let mut f = Fixture {
            db: &db, authorization, cookie_headers: &[&cookie], called: vec![],
        };
        let observed = resolve(&mut f, true).unwrap().unwrap();
        assert_eq!(observed.origin(), PrincipalOrigin::WebSession);
        assert!(matches!(observed.principal(), FixtureVerified::Web(CookieStage::Projected {
            user_id, username, role, service_account: false, read_only: false,
        }) if user_id=="fictional-session-user" && username=="fixture-session-current" && role=="user"));
        assert_eq!(f.called, [PrincipalOrigin::ConfiguredService, PrincipalOrigin::StoredBearer,
                              PrincipalOrigin::WebSession]);
    }
    assert!(db.connection.execute("DELETE FROM oauth_sessions", []).is_err());
}

#[test]
fn unresolved_lower_stage_is_not_fabricated_and_web_errors_stop() {
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let prefix = [PrincipalOrigin::ConfiguredService, PrincipalOrigin::StoredBearer,
                  PrincipalOrigin::WebSession];
    for scenario in [Scenario::ExpiredWeb, Scenario::OrphanWeb] {
        let db = database(scenario);
        let mut f = Fixture {
            db: &db, authorization:"", cookie_headers:&[&cookie], called:vec![],
        };
        assert!(matches!(resolve(&mut f,true),Err(FixtureError::UnexpectedLowerStage)));
        assert_eq!(f.called, [prefix[0],prefix[1],prefix[2],PrincipalOrigin::AnonymousVisitor]);
    }
    let db = database(Scenario::MissingWebTable);
    let mut f = Fixture {
        db:&db, authorization:"", cookie_headers:&[&cookie], called:vec![],
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::WebSessionUnavailable)));
    assert_eq!(f.called,prefix);
    let db = database(Scenario::Normal);
    let mut refused = Fixture {
        db:&db, authorization:"", cookie_headers:&[&cookie,&cookie], called:vec![],
    };
    assert!(matches!(resolve(&mut refused,true),Err(FixtureError::WebSessionRefused)));
    assert_eq!(refused.called,prefix);
}

#[test]
fn upper_stage_errors_never_fall_into_valid_web_and_upper_matches_skip_unavailable_web() {
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let db = database(Scenario::MissingStoredTable);
    let mut f = Fixture {
        db:&db, authorization:"Bearer fictional-absent", cookie_headers:&[&cookie], called:vec![],
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::Stored(_))));
    assert_eq!(f.called,[PrincipalOrigin::ConfiguredService,PrincipalOrigin::StoredBearer]);
    let db = database(Scenario::Normal);
    let mut f = Fixture {
        db:&db, authorization:"Bearer fictional-é", cookie_headers:&[&cookie], called:vec![],
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::Comparison(_))));
    assert_eq!(f.called,[PrincipalOrigin::ConfiguredService]);
    let db = database(Scenario::MissingWebTable);
    for (token,expected) in [(SERVICE,PrincipalOrigin::ConfiguredService),(STORED,PrincipalOrigin::StoredBearer)] {
        let authorization = format!("Bearer {token}");
        let mut f = Fixture {
            db:&db, authorization:&authorization, cookie_headers:&[&cookie], called:vec![],
        };
        assert_eq!(resolve(&mut f,true).unwrap().unwrap().origin(),expected);
        assert!(!f.called.contains(&PrincipalOrigin::WebSession));
    }
}

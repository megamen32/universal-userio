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
}

#[derive(Debug)]
enum FixtureError {
    Comparison(ConfiguredAuthMatchError),
    Stored(StoredTokenError),
    MissingConfiguredOwner(rusqlite::Error),
    WebSessionUnavailable,
    UnexpectedLowerStage,
}

struct Fixture<'s> {
    db: &'s Connection,
    authorization: &'s str,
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
        let db: &'s Connection = self.db;
        Ok(match_stored_bearer(db, raw, 10.0)
            .map_err(FixtureError::Stored)?
            .map(FixtureVerified::Stored))
    }

    fn web_session(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::WebSession);
        Err(FixtureError::WebSessionUnavailable)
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

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
         CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
             revoked_at REAL, kind TEXT NOT NULL, token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
         INSERT INTO users VALUES('fictional-service-owner','fixture-service','owner'),
                                 ('fictional-stored-user','fixture-stored','user');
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
    db
}

#[test]
fn actual_configured_match_precedes_stored_match_and_preserves_origin() {
    let db = database();
    let authorization = format!("Bearer {SERVICE}");
    // Independently establish that the exact synthetic stored row also matches.
    assert!(match_stored_bearer(&db, SERVICE, 10.0).unwrap().is_some());
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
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
    let db = database();
    let authorization = format!("Bearer  {STORED}  ");
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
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
    let db = database();
    for authorization in ["Bearer fictional-absent", ""] {
        let mut f = Fixture {
            db: &db,
            authorization,
            called: vec![],
        };
        assert!(matches!(
            resolve(&mut f, true),
            Err(FixtureError::WebSessionUnavailable)
        ));
        assert_eq!(
            f.called,
            [
                PrincipalOrigin::ConfiguredService,
                PrincipalOrigin::StoredBearer,
                PrincipalOrigin::WebSession
            ]
        );
    }
    db.execute("DELETE FROM settings WHERE key='service_owner_user_id'", [])
        .unwrap();
    let authorization = format!("Bearer {SERVICE}");
    let mut f = Fixture {
        db: &db,
        authorization: &authorization,
        called: vec![],
    };
    assert!(matches!(
        resolve(&mut f, true),
        Err(FixtureError::MissingConfiguredOwner(_))
    ));
    assert_eq!(f.called, [PrincipalOrigin::ConfiguredService]);
}

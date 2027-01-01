//! Test-only composition of actual private comparison/digest/store stages.
//! Fictional database and configured value live solely in this fixture.
//! No public auth adapter, principal admission or unsupported-stage fallback.
use crate::{
    anonymous_visitor_plan::{plan_visitor_request, AutoAccountHosts, VisitorRequestStep},
    configured_auth_match::{
        configured_service_match, trusted_proxy_match, ConfiguredAuthMatchError,
        ConfiguredServiceMatch, ProxyRouteEligibility, TrustedProxyMatch,
    },
    principal_resolution::{resolve, PrincipalOrigin, ResolvedPrincipal, StageResult, VerifiedPrincipalStages},
    private_stored_token::{match_stored_bearer, Scope, StoredTokenError, VerifiedStoredToken},
    private_token_digest::credential_digest,
};
use rusqlite::{params, Connection};
use super::{fictional_cookie, observe_fixture_session, resolve_session_stage, Stage as CookieStage, WebSessionStageError};

use crate::request_credential_selection::{HeaderSelectionError, RequestCredentialSelection};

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
    Proxy {
        _matched: TrustedProxyMatch,
        owner_id: String,
        username: String,
        role: String,
        service_account: bool,
        read_only: bool,
    },
}

#[derive(Debug)]
enum FixtureError {
    HeaderSelection(HeaderSelectionError),
    Comparison(ConfiguredAuthMatchError),
    Stored(StoredTokenError),
    MissingConfiguredOwner(rusqlite::Error),
    WebSessionUnavailable,
    WebSessionRefused,
    VisitorEffectUnresolved,
    ProxyRouteUnresolved,
    UnexpectedLowerStage,
}

struct Fixture<'s> {
    db: &'s OwnedFixtureDatabase,
    credentials: RequestCredentialSelection<'s>,
    called: Vec<PrincipalOrigin>,
    fallback: Option<FallbackFixture>,
}

// Fixed synthetic observations only, never a request routing interface.
// Route context is supplied separately from the already-tested proxy input
// fixture; a header cannot supply permission or route eligibility.
struct FallbackFixture {
    visitor_case: &'static str,
    proxy_case: &'static str,
    route: Option<ProxyRouteEligibility>,
}

fn fixture_case(raw: &str, list: Option<&str>, name: &str) -> serde_json::Value {
    let source: serde_json::Value = serde_json::from_str(raw).unwrap();
    let cases = list.map_or(&source, |key| &source[key]);
    cases.as_array().unwrap().iter().find(|case| case["name"]==name).unwrap().clone()
}

impl Fixture<'_> {
    fn configured_owner(&self) -> Result<(String,String,String),FixtureError> {
        self.db.connection.query_row(
            "SELECT u.id,u.username,u.role FROM settings s JOIN users u ON u.id=s.value
             WHERE s.key='service_owner_user_id'", [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
        ).map_err(FixtureError::MissingConfiguredOwner)
    }
}

fn fixture_credentials<'a>(authorization:&'a str, cookies:&[&'a str]) -> RequestCredentialSelection<'a> {
    let mut headers=vec![("Authorization",authorization)];
    headers.extend(cookies.iter().map(|&cookie|("Cookie",cookie)));
    RequestCredentialSelection::from_headers(&headers)
}

fn resolve_fallback<'s>(fixture: &mut Fixture<'s>) -> Result<Option<ResolvedPrincipal<FixtureVerified<'s>>>,FixtureError> {
    let route = fixture.fallback.as_ref().and_then(|f| f.route);
    let result = resolve(fixture, route == Some(ProxyRouteEligibility::Allowed))?;
    if result.is_none() && route.is_none() {
        return Err(FixtureError::ProxyRouteUnresolved);
    }
    Ok(result)
}

impl<'s> VerifiedPrincipalStages for Fixture<'s> {
    type Principal = FixtureVerified<'s>;
    type Error = FixtureError;

    fn configured_service(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::ConfiguredService);
        let presented = self.credentials.configured_authorization().map_err(FixtureError::HeaderSelection)?;
        let Some(matched) = configured_service_match(presented, SERVICE)
            .map_err(FixtureError::Comparison)?
        else {
            return Ok(None);
        };
        // Same legacy configured owner selection, only in the fictional
        // in-memory database. Missing owner is not a fallback or default.
        let (owner_id, username, role) = self.configured_owner()?;
        Ok(Some(FixtureVerified::Service {
            _matched: matched,
            owner_id,
            username,
            role,
        }))
    }

    fn stored_bearer(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::StoredBearer);
        let Some(raw) = self.credentials.stored_bearer().map_err(FixtureError::HeaderSelection)? else {
            return Ok(None);
        };
        let db: &'s Connection = &self.db.connection;
        Ok(match_stored_bearer(db, raw, 10.0)
            .map_err(FixtureError::Stored)?
            .map(FixtureVerified::Stored))
    }

    fn web_session(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::WebSession);
        resolve_session_stage(&self.db.connection, self.credentials.cookie_headers(), 10.0)
            .map(|matched| matched.map(FixtureVerified::Web))
            .map_err(|error| match error {
                WebSessionStageError::Refused => FixtureError::WebSessionRefused,
                WebSessionStageError::Unavailable => FixtureError::WebSessionUnavailable,
            })
    }

    fn anonymous_visitor(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::AnonymousVisitor);
        let Some(fallback) = &self.fallback else {
            return Err(FixtureError::UnexpectedLowerStage);
        };
        let request_case = matches!(fallback.visitor_case,
            "disabled host even cached" | "existing request cache" |
            "valid lower bound cookie" | "missing cookie");
        let list = if request_case {"request_cases"} else {"host_cases"};
        let case = fixture_case(include_str!("../tests/fixtures/anonymous_visitor_plan.json"),
                                Some(list), fallback.visitor_case);
        let hosts = AutoAccountHosts::from_explicit_config(case["config"].as_str().unwrap());
        let headers:Vec<&str> = case["headers"].as_array().unwrap().iter()
            .map(|value|value.as_str().unwrap()).collect();
        let plan = plan_visitor_request(&hosts,&headers,
            case["cached"].as_bool().unwrap_or(false),case["decoded"].as_str());
        // Only these independently checked normal legacy-disabled fixture
        // cases are known no-match. Conservative parse refusal is NOT a
        // no-match; the legacy parser may enable visitor on that input.
        if plan.step()==VisitorRequestStep::DisabledByHost
            && ((matches!(fallback.visitor_case,"default empty config"|"exact host not suffix")
                && case["legacy_enabled"]==false)
                || (fallback.visitor_case=="disabled host even cached"
                    && case["step"]=="DisabledByHost")) {
            return Ok(None);
        }
        // Enabled host always requires a real effect, including refresh of
        // existing visitor last_seen. Never assert cached or read-only success.
        Err(FixtureError::VisitorEffectUnresolved)
    }

    fn trusted_proxy(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.called.push(PrincipalOrigin::TrustedProxy);
        let Some(fallback) = &self.fallback else {
            return Err(FixtureError::UnexpectedLowerStage);
        };
        let route = fallback.route.ok_or(FixtureError::ProxyRouteUnresolved)?;
        let case = fixture_case(include_str!("../tests/fixtures/configured_auth_match.json"),
                                None, fallback.proxy_case);
        let Some(matched) = trusted_proxy_match(route,case["marker"].as_str(),
            case["proxy_header"].as_str().unwrap(),case["proxy_token"].as_str().unwrap())
            .map_err(FixtureError::Comparison)? else {
            return Ok(None);
        };
        // Exact same configured-owner row, only after preserved private
        // proxy comparison proof. Never construct a default owner.
        let (owner_id,username,role) = self.configured_owner()?;
        Ok(Some(FixtureVerified::Proxy {
            _matched:matched, owner_id,username,role,service_account:false,read_only:false,
        }))
    }
}

enum Scenario {
    Normal,
    MissingConfiguredOwner,
    MissingStoredTable,
    HiddenStored,
    MissingWebTable,
    DerivedWeb,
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
             revoked_at REAL, kind TEXT NOT NULL, token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT,oauth_client_id TEXT,oauth_connection_id TEXT,hidden_chats TEXT);
             CREATE TABLE oauth_connections(id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER,hidden_chats TEXT);
         INSERT INTO users VALUES('fictional-service-owner','fixture-service','owner'),
                                 ('fictional-stored-user','fixture-stored','user'),
                                 ('fictional-session-user','fixture-session','owner');
         CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL,source_token_id TEXT);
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
        "INSERT INTO oauth_sessions VALUES(?1,'fictional-session-user',11.0,NULL)",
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
        Scenario::HiddenStored => {
            db.execute("UPDATE api_tokens SET hidden_chats=?1 WHERE id='fixture-stored'",
                       [r#"["fictional-hidden"]"#]).unwrap();
        }
        Scenario::DerivedWeb => { db.execute("UPDATE oauth_sessions SET source_token_id='fixture-source'", []).unwrap(); }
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
        credentials: fixture_credentials(&authorization, &[&cookie]),
        called: vec![], fallback: None,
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
        credentials: fixture_credentials(&authorization, &[&cookie]),
        called: vec![], fallback: None,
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
            credentials:fixture_credentials(authorization,&[]),
            called: vec![], fallback: None,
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
        credentials: fixture_credentials(&authorization, &[&cookie]),
        called: vec![], fallback: None,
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
            db: &db, credentials:fixture_credentials(authorization,&[&cookie]), called: vec![], fallback: None,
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
            db: &db, credentials: fixture_credentials("", &[&cookie]), called:vec![], fallback:None,
        };
        assert!(matches!(resolve(&mut f,true),Err(FixtureError::UnexpectedLowerStage)));
        assert_eq!(f.called, [prefix[0],prefix[1],prefix[2],PrincipalOrigin::AnonymousVisitor]);
    }
    let db = database(Scenario::MissingWebTable);
    let mut f = Fixture {
        db:&db, credentials: fixture_credentials("", &[&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::WebSessionUnavailable)));
    assert_eq!(f.called,prefix);
    let db = database(Scenario::Normal);
    let mut refused = Fixture {
        db:&db, credentials:fixture_credentials("",&[&cookie,&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut refused,true),Err(FixtureError::WebSessionRefused)));
    assert_eq!(refused.called,prefix);
}

#[test]
fn upper_stage_errors_never_fall_into_valid_web_and_upper_matches_skip_unavailable_web() {
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let db = database(Scenario::MissingStoredTable);
    let mut f = Fixture {
        db:&db, credentials: fixture_credentials("Bearer fictional-absent", &[&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::Stored(_))));
    assert_eq!(f.called,[PrincipalOrigin::ConfiguredService,PrincipalOrigin::StoredBearer]);
    let db = database(Scenario::HiddenStored);
    assert!(matches!(observe_fixture_session(&db.connection, &[&cookie], 10.0), CookieStage::Projected { .. }));
    let authorization = format!("Bearer {STORED}");
    let mut hidden = Fixture {
        db:&db, credentials: fixture_credentials(&authorization, &[&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut hidden,true),Err(FixtureError::Stored(StoredTokenError::UnsupportedMetadata))));
    assert_eq!(hidden.called,[PrincipalOrigin::ConfiguredService,PrincipalOrigin::StoredBearer]);
    let db = database(Scenario::Normal);
    let mut f = Fixture {
        db:&db, credentials: fixture_credentials("Bearer fictional-é", &[&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::Comparison(_))));
    assert_eq!(f.called,[PrincipalOrigin::ConfiguredService]);
    let db = database(Scenario::MissingWebTable);
    for (token,expected) in [(SERVICE,PrincipalOrigin::ConfiguredService),(STORED,PrincipalOrigin::StoredBearer)] {
        let authorization = format!("Bearer {token}");
        let mut f = Fixture {
            db:&db, credentials: fixture_credentials(&authorization, &[&cookie]), called:vec![], fallback:None,
        };
        assert_eq!(resolve(&mut f,true).unwrap().unwrap().origin(),expected);
        assert!(!f.called.contains(&PrincipalOrigin::WebSession));
    }
}

fn fallback(visit:&'static str, proxy:&'static str, route:Option<ProxyRouteEligibility>) -> Option<FallbackFixture> {
    Some(FallbackFixture {visitor_case:visit,proxy_case:proxy,route})
}

#[test]
fn legacy_disabled_visitor_allows_only_separately_eligible_proxy_fixture() {
    let db=database(Scenario::Normal);
    for visit in ["default empty config","exact host not suffix","disabled host even cached"] {
        let mut f=Fixture {db:&db, credentials: fixture_credentials("", &[]),called:vec![],
            fallback:fallback(visit,"proxy exact",Some(ProxyRouteEligibility::Allowed))};
        let result=resolve_fallback(&mut f).unwrap().unwrap();
        assert_eq!(result.origin(),PrincipalOrigin::TrustedProxy);
        assert!(matches!(result.principal(),FixtureVerified::Proxy {
            owner_id,username,role,service_account:false,read_only:false,..}
            if owner_id=="fictional-service-owner" && username=="fixture-service" && role=="owner"));
        assert_eq!(f.called,[PrincipalOrigin::ConfiguredService,PrincipalOrigin::StoredBearer,
                             PrincipalOrigin::WebSession,PrincipalOrigin::AnonymousVisitor,
                             PrincipalOrigin::TrustedProxy]);
    }
    for route in [None,Some(ProxyRouteEligibility::Denied)] {
        let mut f=Fixture {db:&db,credentials: fixture_credentials("", &[]),called:vec![],
            fallback:fallback("default empty config","proxy exact",route)};
        let result=resolve_fallback(&mut f);
        if route.is_none() {
            assert!(matches!(result,Err(FixtureError::ProxyRouteUnresolved)));
        } else {
            assert!(matches!(result,Ok(None)));
        }
        assert!(!f.called.contains(&PrincipalOrigin::TrustedProxy));
    }
}

#[test]
fn enabled_or_ambiguous_visitor_never_falls_through_to_proxy() {
    let db=database(Scenario::Normal);
    for visit in ["normalized explicit host","duplicate Host refused","malformed port refused",
                  "existing request cache","valid lower bound cookie","missing cookie"] {
        let mut f=Fixture {db:&db,credentials: fixture_credentials("", &[]),called:vec![],
            fallback:fallback(visit,"proxy exact",Some(ProxyRouteEligibility::Allowed))};
        assert!(matches!(resolve_fallback(&mut f),Err(FixtureError::VisitorEffectUnresolved)));
        assert_eq!(f.called.last(),Some(&PrincipalOrigin::AnonymousVisitor));
        assert!(!f.called.contains(&PrincipalOrigin::TrustedProxy));
    }
    // Real earlier matched stages remain lazy even if lower effects are
    // unresolved or the separately supplied route proof is missing.
    let cookie=format!("userio_web_session={}",fictional_cookie());
    for (authorization,expected) in [(format!("Bearer {SERVICE}"),PrincipalOrigin::ConfiguredService),
        (format!("Bearer {STORED}"),PrincipalOrigin::StoredBearer),("".to_owned(),PrincipalOrigin::WebSession)] {
        let mut f=Fixture {db:&db,credentials: fixture_credentials(&authorization, &[&cookie]),called:vec![],
            fallback:fallback("existing request cache","proxy exact",None)};
        assert_eq!(resolve_fallback(&mut f).unwrap().unwrap().origin(),expected);
        assert!(!f.called.contains(&PrincipalOrigin::AnonymousVisitor));
    }
}

#[test]
fn only_actual_proxy_match_can_read_owner_and_proxy_errors_are_not_absence() {
    let db=database(Scenario::MissingConfiguredOwner);
    for test in ["proxy marker missing","proxy no trim","proxy configuration missing"] {
        let mut f=Fixture {db:&db,credentials: fixture_credentials("", &[]),called:vec![],
            fallback:fallback("default empty config",test,Some(ProxyRouteEligibility::Allowed))};
        assert!(matches!(resolve_fallback(&mut f),Ok(None)));
    }
    let mut matched=Fixture {db:&db,credentials: fixture_credentials("", &[]),called:vec![],
        fallback:fallback("default empty config","proxy exact",Some(ProxyRouteEligibility::Allowed))};
    assert!(matches!(resolve_fallback(&mut matched),Err(FixtureError::MissingConfiguredOwner(_))));
    let mut malformed=Fixture {db:&db,credentials: fixture_credentials("", &[]),called:vec![],
        fallback:fallback("default empty config","non ASCII proxy comparison unavailable",Some(ProxyRouteEligibility::Allowed))};
    assert!(matches!(resolve_fallback(&mut malformed),Err(FixtureError::Comparison(_))));
    assert_eq!(malformed.called.last(),Some(&PrincipalOrigin::TrustedProxy));
}

mod request_credential_selection {
    use crate::request_credential_selection::{HeaderSelectionError, RequestCredentialSelection};
    #[test]
    fn raw_header_selection_drives_existing_lazy_stages_without_route_inference() {
        use super::{database, fixture_case, fallback, fictional_cookie, resolve_fallback,
                    Fixture, FixtureError, FixtureVerified, PrincipalOrigin,
                    ProxyRouteEligibility, Scenario, Scope, SERVICE, STORED};
        let db=database(Scenario::Normal);
        let cookie=format!("userio_web_session={}",fictional_cookie());
        for (token,expected) in [(SERVICE,PrincipalOrigin::ConfiguredService),
                                (STORED,PrincipalOrigin::StoredBearer)] {
            let header=format!("Bearer {token}");
            // Existing cookie parser sees neither malformed nor repeated fields
            // after an actual earlier verified match.
            let credentials=RequestCredentialSelection::from_headers(&[
                ("AUTHorization",&header),("COOKIE",&cookie),("Cookie","invalid"),
            ]);
            let mut f=Fixture {db:&db,credentials,called:vec![],fallback:None};
            let result=super::resolve(&mut f,true).unwrap().unwrap();
            assert_eq!(result.origin(),expected);
            if let FixtureVerified::Stored(receipt)=result.principal() {
                assert!(matches!(receipt.metadata().scope(),Scope::PersonalReadOnly));
            }
            assert!(!f.called.contains(&PrincipalOrigin::WebSession));
        }

        let credentials=RequestCredentialSelection::from_headers(&[
            ("Authorization","bearer fictional-stage-stored"),("cOoKiE",&cookie),
        ]);
        let mut f=Fixture {db:&db,credentials,called:vec![],fallback:None};
        assert_eq!(super::resolve(&mut f,true).unwrap().unwrap().origin(),PrincipalOrigin::WebSession);

        let header=format!("Bearer {SERVICE}");
        let credentials=RequestCredentialSelection::from_headers(&[
            ("Authorization",&header),("AUTHORIZATION","Bearer fictional-absent"),("Cookie",&cookie),
        ]);
        let mut f=Fixture {db:&db,credentials,called:vec![],fallback:None};
        assert!(matches!(super::resolve(&mut f,true),Err(FixtureError::HeaderSelection(
            HeaderSelectionError::AmbiguousAuthorization))));
        assert_eq!(f.called,[PrincipalOrigin::ConfiguredService]);

        // Repeated cookie fields remain refused by the existing maintained
        // parser when the web stage is actually reached.
        let credentials=RequestCredentialSelection::from_headers(&[("COOKIE",&cookie),("cookie",&cookie)]);
        let mut f=Fixture {db:&db,credentials,called:vec![],fallback:None};
        assert!(matches!(super::resolve(&mut f,true),Err(FixtureError::WebSessionRefused)));
        assert_eq!(f.called.last(),Some(&PrincipalOrigin::WebSession));

        // Even the already-known synthetic comparison fixture cannot supply an
        // internal route fact through raw headers. The raw selector ignores them.
        let p=fixture_case(include_str!("../tests/fixtures/configured_auth_match.json"),None,"proxy exact");
        let credentials=RequestCredentialSelection::from_headers(&[
            ("X-UserIO-Authenticated",p["marker"].as_str().unwrap()),
            ("X-UserIO-Proxy-Token",p["proxy_header"].as_str().unwrap()),
            ("Host","fixture.invalid"),
        ]);
        let mut f=Fixture {db:&db,credentials,called:vec![],
            fallback:fallback("default empty config","proxy exact",None)};
        assert!(matches!(resolve_fallback(&mut f),Err(FixtureError::ProxyRouteUnresolved)));
        assert!(!f.called.contains(&PrincipalOrigin::TrustedProxy));
        // A separately fixed route denial also remains denial, not header proof.
        f.fallback=fallback("default empty config","proxy exact",Some(ProxyRouteEligibility::Denied));
        f.called.clear();
        assert!(matches!(resolve_fallback(&mut f),Ok(None)));
        assert!(!f.called.contains(&PrincipalOrigin::TrustedProxy));
    }
}

#[test]
fn actual_private_http_dispatch_preserves_existing_facts_and_denials() {
    use crate::{
        auth_startup_config::fictional_auth_startup,
        http_credential_dispatch::{HttpCredentialError, ObservedHttpCredential},
        ReadStore,
    };
    let store = ReadStore { connection: database(Scenario::Normal).connection };
    let policy = fictional_auth_startup(SERVICE, "visitor.invalid").unwrap();
    let service = format!("Bearer {SERVICE}");
    let stored = format!("Bearer {STORED}");
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let denied = Some(ProxyRouteEligibility::Denied);
    let resolve = |headers: &[(&str, &str)], route| {
        store.observe_http_credentials(&policy, headers, 10.0, route)
    };

    let matched = resolve(&[("authorization",&service),("cookie","userio_web_session=invalid")], denied).unwrap().unwrap();
    assert_eq!(matched.origin(), PrincipalOrigin::ConfiguredService);
    let ObservedHttpCredential::Configured(receipt) = matched.principal() else { panic!("wrong observed origin") };
    let identity = receipt.current_identity(&store).unwrap();
    assert_eq!(identity.user_id(), "fictional-service-owner");
    assert_eq!(identity.username(), "fixture-service");
    assert_eq!(identity.role(), "owner");

    // The existing fixture contains a stored bearer that also matches the
    // configured credential, plus a valid cookie. Missing owner state must
    // stop this exact stage rather than exposing either lower observation.
    let missing_owner = ReadStore { connection: database(Scenario::MissingConfiguredOwner).connection };
    assert!(matches!(missing_owner.observe_http_credentials(&policy, &[("authorization",&service),("cookie",&cookie)], 10.0, denied), Err(HttpCredentialError::ConfiguredOwner(crate::configured_owner_principal::ConfiguredOwnerError::MissingConfiguredOwner))));
    let nonmatching_configured = missing_owner.observe_http_credentials(&policy, &[("authorization",&stored),("cookie",&cookie)], 10.0, denied).unwrap().unwrap();
    assert_eq!(nonmatching_configured.origin(), PrincipalOrigin::StoredBearer);

    let matched = resolve(&[("authorization",&stored),("cookie","userio_web_session=invalid")], denied).unwrap().unwrap();
    assert_eq!(matched.origin(), PrincipalOrigin::StoredBearer);
    let ObservedHttpCredential::Stored(receipt) = matched.principal() else { panic!("wrong observed origin") };
    assert_eq!(receipt.metadata().owner_id(), "fictional-stored-user");
    assert!(matches!(receipt.metadata().scope(), Scope::PersonalReadOnly));

    let matched = resolve(&[("authorization","Bearer fictional-foreign"),("cookie",&cookie)], denied).unwrap().unwrap();
    assert_eq!(matched.origin(), PrincipalOrigin::WebSession);
    assert!(matches!(matched.principal(), ObservedHttpCredential::Web(CookieStage::Projected { .. })));

    assert!(matches!(resolve(&[("authorization",&stored),("Authorization",&service),("cookie",&cookie)], denied), Err(HttpCredentialError::Header(_))));
    assert!(matches!(resolve(&[("cookie","userio_web_session=invalid")], denied), Err(HttpCredentialError::Web(WebSessionStageError::Refused))));
    assert!(matches!(resolve(&[("authorization","Bearer fictional-foreign")], denied), Ok(None)));
    assert!(matches!(resolve(&[], None), Err(HttpCredentialError::ProxyUnavailable)));
    assert!(matches!(resolve(&[("host","visitor.invalid")], denied), Err(HttpCredentialError::VisitorUnavailable)));

    for scenario in [Scenario::ExpiredWeb, Scenario::OrphanWeb] {
        let other = ReadStore { connection: database(scenario).connection };
        assert!(matches!(other.observe_http_credentials(&policy,&[("cookie",&cookie)],10.0,denied), Ok(None)));
    }
    let missing = ReadStore { connection: database(Scenario::MissingStoredTable).connection };
    assert!(matches!(missing.observe_http_credentials(&policy,&[("authorization","Bearer fictional-foreign"),("cookie",&cookie)],10.0,denied), Err(HttpCredentialError::Stored(_))));
}

#[test]
fn actual_private_proxy_stage_requires_legacy_route_and_exact_headers() {
    use crate::{
        auth_startup_config::fictional_auth_startup_with_proxy,
        http_credential_dispatch::{HttpCredentialError, ObservedHttpCredential},
        ReadStore,
    };
    let store = ReadStore { connection: database(Scenario::Normal).connection };
    let policy = fictional_auth_startup_with_proxy(SERVICE, "", Some("fictional-proxy")).unwrap();
    let allowed = Some(ProxyRouteEligibility::Allowed);
    let denied = Some(ProxyRouteEligibility::Denied);
    let exact = [("X-UserIO-Authenticated", "1"), ("X-UserIO-Proxy-Token", "fictional-proxy")];
    let matched = store.observe_http_credentials(&policy, &exact, 10.0, allowed).unwrap().unwrap();
    assert_eq!(matched.origin(), PrincipalOrigin::TrustedProxy);
    assert!(matches!(matched.principal(), ObservedHttpCredential::Proxy(_)));
    assert!(matches!(store.observe_http_credentials(&policy, &exact, 10.0, denied), Ok(None)));
    assert!(matches!(store.observe_http_credentials(&policy, &exact, 10.0, None), Err(HttpCredentialError::ProxyUnavailable)));

    let wrong = [("X-UserIO-Authenticated", "1"), ("X-UserIO-Proxy-Token", "fictional-foreign")];
    assert!(matches!(store.observe_http_credentials(&policy, &wrong, 10.0, allowed), Ok(None)));
    let no_marker = [("X-UserIO-Proxy-Token", "fictional-proxy")];
    assert!(matches!(store.observe_http_credentials(&policy, &no_marker, 10.0, allowed), Ok(None)));
    let ambiguous = [exact[0], exact[1], ("x-userio-proxy-token", "fictional-foreign")];
    assert!(matches!(store.observe_http_credentials(&policy, &ambiguous, 10.0, allowed), Err(HttpCredentialError::ProxyHeaderRefused)));
    let ambiguous_marker = [exact[0], exact[1], ("x-userio-authenticated", "0")];
    assert!(matches!(store.observe_http_credentials(&policy, &ambiguous_marker, 10.0, allowed), Err(HttpCredentialError::ProxyHeaderRefused)));
    let disabled = fictional_auth_startup_with_proxy(SERVICE, "", None).unwrap();
    assert!(matches!(store.observe_http_credentials(&disabled, &ambiguous, 10.0, allowed), Ok(None)));
    let visitor = fictional_auth_startup_with_proxy(SERVICE, "visitor.invalid", Some("fictional-proxy")).unwrap();
    assert!(matches!(store.observe_http_credentials(&visitor, &[exact[0], exact[1], ("host", "visitor.invalid")], 10.0, allowed), Err(HttpCredentialError::VisitorUnavailable)));
}

#[test]
fn actual_derived_cookie_refusal_does_not_fall_through() {
    let db = database(Scenario::DerivedWeb);
    let cookie = format!("userio_web_session={}", fictional_cookie());
    let mut f = Fixture {
        db:&db, credentials: fixture_credentials("Bearer fictional-absent", &[&cookie]), called:vec![], fallback:None,
    };
    assert!(matches!(resolve(&mut f,true),Err(FixtureError::WebSessionUnavailable)));
    assert_eq!(f.called,[PrincipalOrigin::ConfiguredService,PrincipalOrigin::StoredBearer,PrincipalOrigin::WebSession]);
}

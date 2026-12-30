//! Private cfg(test) selection on already HTTP-parsed header name/value pairs.
//! No wire listener, credential verification, identity, route eligibility,
//! proxy/visitor extraction, default grant, or public constructor. Preserve
//! the original header value; no logging or Debug of credential material.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HeaderSelectionError {
    AmbiguousAuthorization,
}

pub(super) struct RequestCredentialSelection<'a> {
    authorization: Option<&'a str>,
    repeated_authorization: bool,
    cookies: Vec<&'a str>,
}

impl<'a> RequestCredentialSelection<'a> {
    pub(super) fn from_headers(headers: &[(&str, &'a str)]) -> Self {
        let mut selection = Self {authorization:None,repeated_authorization:false,cookies:vec![]};
        for &(name,value) in headers {
            if name.eq_ignore_ascii_case("Authorization") {
                if selection.authorization.is_some() {
                    selection.repeated_authorization=true;
                } else {
                    selection.authorization=Some(value);
                }
            } else if name.eq_ignore_ascii_case("Cookie") {
                selection.cookies.push(value);
            }
            // No host, route, or proxy inference from any other header.
        }
        selection
    }

    // Legacy configured comparison receives the exact header or empty
    // string, not a pre-trimmed bearer value. Repeated Authorization is
    // deliberately refused instead of choosing one ambiguous occurrence.
    pub(super) fn configured_authorization(&self) -> Result<&'a str,HeaderSelectionError> {
        if self.repeated_authorization {
            return Err(HeaderSelectionError::AmbiguousAuthorization);
        }
        Ok(self.authorization.unwrap_or(""))
    }

    // Invoke only on actual configured decline, through the existing lazy
    // stage resolver. Preserve exact case/prefix and Python str.strip.
    pub(super) fn stored_bearer(&self) -> Result<Option<&'a str>,HeaderSelectionError> {
        let raw=self.configured_authorization()?;
        Ok(raw.strip_prefix("Bearer ").map(|value|value.trim_matches(|c:char|
            c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))))
    }

    // Retain every cookie field in original order. Only the existing
    // maintained cookie parser can decide missing/refused/digest, lazily.
    pub(super) fn cookie_headers(&self) -> &[&'a str] {
        &self.cookies
    }
}

#[test]
fn exact_stage_specific_normalization_and_missing_header() {
    for (header,expected) in [
        ("Bearer  fictional-only  ",Some("fictional-only")),
        ("Bearer \u{1c}\u{85}fictional-only\u{1f}",Some("fictional-only")),
        ("Bearer ",Some("")),
        ("Bearer\tfictional-only",None),
        ("bearer fictional-only",None),
        (" Bearer fictional-only",None),
        ("",None),
    ] {
        let observed=RequestCredentialSelection::from_headers(&[("aUtHoRiZaTiOn",header)]);
        assert!(observed.configured_authorization().unwrap()==header);
        assert!(observed.stored_bearer().unwrap()==expected);
    }
    let missing=RequestCredentialSelection::from_headers(&[]);
    assert!(missing.configured_authorization().unwrap().is_empty());
    assert!(missing.stored_bearer().unwrap().is_none());
    assert!(missing.cookie_headers().is_empty());
}

#[test]
fn ambiguous_authorization_refuses_and_cookie_fields_remain_lazy() {
    let repeated=RequestCredentialSelection::from_headers(&[
        ("AUTHORIZATION","Bearer fictional-one"),("authorization","Bearer fictional-two"),
        ("COOKIE","theme=day"),("Cookie","theme=night"),
        ("X-UserIO-Authenticated","fictional"),("Host","fixture.invalid"),
    ]);
    assert!(matches!(repeated.configured_authorization(),Err(HeaderSelectionError::AmbiguousAuthorization)));
    assert!(matches!(repeated.stored_bearer(),Err(HeaderSelectionError::AmbiguousAuthorization)));
    assert!(repeated.cookie_headers()==["theme=day","theme=night"]);

    let unrelated=RequestCredentialSelection::from_headers(&[
        ("X-UserIO-Proxy-Token","fictional"),("X-UserIO-Authenticated","fictional"),
        ("Host","fixture.invalid"),
    ]);
    assert!(unrelated.configured_authorization().unwrap().is_empty());
    assert!(unrelated.cookie_headers().is_empty());
}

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

//! Private selection on already HTTP-parsed header name/value pairs.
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
        Ok(crate::bearer_header_text::stored_bearer_text(raw))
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

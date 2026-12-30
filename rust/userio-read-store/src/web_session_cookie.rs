//! Synthetic-only candidate for the existing web-session cookie selection.
//! Use the maintained cookie parser, never percent-decode, and deliberately
//! refuse ambiguous/nonstandard headers rather than broaden authentication.
//! No digest, store access, session verification, principal or grant.
//! Cargo lock is resolved; native tests are still pending.

use cookie::Cookie;
use std::collections::HashSet;

const NAME: &str = "userio_web_session";
const MAX_HEADER: usize = 8192;
const SESSION_LENGTH: usize = 43;

// No Debug/Display: this contains unverified credential material.
struct ParsedWebSessionCookie(String);

enum CookieSelection {
    Missing,
    Refused,
    Parsed(ParsedWebSessionCookie),
}

fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('$')
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
        })
        // SimpleCookie treats these as attributes, not ordinary cookies.
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "comment" | "domain" | "expires" | "httponly" | "max-age"
                | "path" | "samesite" | "secure" | "version"
        )
}

fn valid_cookie_value(raw: &str, trimmed: &str) -> bool {
    // The crate removes *one* balanced quote pair, not escapes.
    // Accept only the intersection of ordinary cookie-octets and legacy
    // unquoted legal value characters. Escapes/embedded quotes/whitespace
    // are refused even in unrelated cookies to avoid divergent parsing.
    if raw.starts_with('"') != raw.ends_with('"') {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'()*+-./:<=>?@[]^_`{|}~".contains(&b))
}

fn select_web_session_cookie(headers: &[&str]) -> CookieSelection {
    let header = match headers {
        [] => return CookieSelection::Missing,
        [header] => *header,
        _ => return CookieSelection::Refused,
    };
    if header.len() > MAX_HEADER
        || !header
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b) || b == b'\t')
    {
        return CookieSelection::Refused;
    }
    if header.trim().is_empty() {
        return CookieSelection::Missing;
    }

    // The maintained splitter skips empty segments. Do not silently accept
    // a header with omitted segments. This is coverage validation only;
    // all actual name/value parsing and unquoting stay with the crate.
    let expected_pairs = header.bytes().filter(|b| *b == b';').count() + 1;
    let mut pairs = 0;
    let mut seen = HashSet::new();
    let mut selected = None;
    for result in Cookie::split_parse(header) {
        let Ok(cookie) = result else {
            return CookieSelection::Refused;
        };
        pairs += 1;
        let name = cookie.name();
        let value = cookie.value_trimmed();
        if !valid_cookie_name(name)
            || !seen.insert(name.to_owned())
            || !valid_cookie_value(cookie.value(), value)
        {
            return CookieSelection::Refused;
        }
        if name == NAME {
            // Existing create_oauth_session generates 32 random bytes as
            // an unpadded URL-safe string. No alternate representation.
            if value.len() != SESSION_LENGTH
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return CookieSelection::Refused;
            }
            selected = Some(ParsedWebSessionCookie(value.to_owned()));
        }
    }
    if pairs != expected_pairs {
        return CookieSelection::Refused;
    }
    match selected {
        Some(cookie) => CookieSelection::Parsed(cookie),
        None => CookieSelection::Missing,
    }
}

// This whole module is cfg(test). Expose only the digest selection to the
// disposable lookup fixture: no raw cookie string crosses a module seam.
pub(super) enum CookieDigestSelection {
    Missing,
    Refused,
    Parsed([u8; 32]),
}

pub(super) fn select_web_session_digest(headers: &[&str]) -> CookieDigestSelection {
    match select_web_session_cookie(headers) {
        CookieSelection::Missing => CookieDigestSelection::Missing,
        CookieSelection::Refused => CookieDigestSelection::Refused,
        CookieSelection::Parsed(cookie) => {
            CookieDigestSelection::Parsed(crate::private_token_digest::credential_digest(&cookie.0))
        }
    }
}

#[test]
fn legacy_valid_input_and_conservative_refusals() {
    use serde_json::Value;
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/web_session_cookie_contract.json"
    ))
    .unwrap();
    let token = "fictional_".to_owned() + &"x".repeat(33);
    let other = "fictional_".to_owned() + &"y".repeat(33);
    for case in fixture.as_array().unwrap() {
        let headers: Vec<_> = case["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|header| {
                header
                    .as_str()
                    .unwrap()
                    .replace("$TOKEN", &token)
                    .replace("$OTHER", &other)
            })
            .collect();
        let borrowed: Vec<&str> = headers.iter().map(String::as_str).collect();
        let actual = match select_web_session_cookie(&borrowed) {
            CookieSelection::Missing => "missing",
            CookieSelection::Refused => "refused",
            CookieSelection::Parsed(parsed) => {
                assert!(parsed.0 == token, "unexpected fictional credential");
                "parsed"
            }
        };
        assert_eq!(
            actual,
            case["candidate"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}

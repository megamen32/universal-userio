//! Pure, private OAuth discovery and error-response serialization.
//! No route, listener, header-derived origin, credential, grant, cookie or
//! callback effect. The actual trusted runtime must supply its selected
//! public base URL and existing error facts; this is not endpoint admission.

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResponseUnavailable {
    InvalidPublicBase,
    Serialization,
}

/// Explicit already-selected public origin, not a Host/Forwarded parser.
/// The narrow character guard only prevents unsafe header text; it does not
/// certify configuration or authority. Keep exact case and port unchanged.
pub(crate) struct PublicOAuthBase<'a>(&'a str);

impl<'a> PublicOAuthBase<'a> {
    pub(crate) fn from_selected(value: &'a str) -> Result<Self, ResponseUnavailable> {
        let authority = value
            .strip_prefix("https://")
            .or_else(|| value.strip_prefix("http://"))
            .ok_or(ResponseUnavailable::InvalidPublicBase)?;
        if authority.is_empty()
            || !authority.bytes().any(|b| b.is_ascii_alphanumeric())
            || !authority
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        {
            return Err(ResponseUnavailable::InvalidPublicBase);
        }
        Ok(Self(value))
    }
}

/// Status/body/application headers only. Date, Server, connection and
/// cookie effects belong to a real transport and are not invented here.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct OAuthPublicResponse {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

/// Python json.dumps(..., ensure_ascii=False) uses its default separators.
/// Keep serde_json's encoding and escape implementation; only change
/// separators. Typed struct field order preserves legacy dictionary order.
struct PythonSeparators;

impl Formatter for PythonSeparators {
    fn begin_array_value<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }
    fn begin_object_key<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }
    fn begin_object_value<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        writer.write_all(b": ")
    }
}

fn reply<T: Serialize>(
    status: u16,
    payload: &T,
    challenge: Option<String>,
) -> Result<OAuthPublicResponse, ResponseUnavailable> {
    let mut body = Vec::new();
    let mut serializer = Serializer::with_formatter(&mut body, PythonSeparators);
    payload
        .serialize(&mut serializer)
        .map_err(|_| ResponseUnavailable::Serialization)?;
    let mut headers = vec![
        (
            "Content-Type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        ),
        ("Content-Length".to_owned(), body.len().to_string()),
    ];
    if let Some(challenge) = challenge {
        headers.push(("WWW-Authenticate".to_owned(), challenge));
    }
    Ok(OAuthPublicResponse {
        status,
        headers,
        body,
    })
}

#[derive(Serialize)]
struct ProtectedResource<'a> {
    resource: String,
    authorization_servers: [&'a str; 1],
}

#[derive(Serialize)]
struct AuthorizationServer<'a> {
    issuer: &'a str,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    grant_types_supported: [&'static str; 2],
    response_types_supported: [&'static str; 1],
    code_challenge_methods_supported: [&'static str; 1],
}

pub(crate) fn protected_resource_metadata(
    base: &PublicOAuthBase<'_>,
) -> Result<OAuthPublicResponse, ResponseUnavailable> {
    reply(
        200,
        &ProtectedResource {
            resource: format!("{}/mcp", base.0),
            authorization_servers: [base.0],
        },
        None,
    )
}

pub(crate) fn authorization_server_metadata(
    base: &PublicOAuthBase<'_>,
) -> Result<OAuthPublicResponse, ResponseUnavailable> {
    reply(
        200,
        &AuthorizationServer {
            issuer: base.0,
            authorization_endpoint: format!("{}/authorize", base.0),
            token_endpoint: format!("{}/token", base.0),
            registration_endpoint: format!("{}/register", base.0),
            grant_types_supported: ["authorization_code", "refresh_token"],
            response_types_supported: ["code"],
            code_challenge_methods_supported: ["S256"],
        },
        None,
    )
}

#[derive(Serialize)]
struct OAuthErrorBody<'a> {
    error: &'a str,
    error_description: &'a str,
}

pub(crate) fn oauth_error(
    status: u16,
    error: &str,
    description: &str,
) -> Result<OAuthPublicResponse, ResponseUnavailable> {
    // Match the exact legacy challenge rule; no callback or redirect.
    reply(
        status,
        &OAuthErrorBody {
            error,
            error_description: description,
        },
        (status == 401).then(|| "Basic realm=\"token\"".to_owned()),
    )
}

#[derive(Serialize)]
struct Unauthorized {
    error: &'static str,
}

pub(crate) fn mcp_unauthorized(
    base: &PublicOAuthBase<'_>,
) -> Result<OAuthPublicResponse, ResponseUnavailable> {
    reply(
        401,
        &Unauthorized {
            error: "unauthorized",
        },
        Some(format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            base.0
        )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_legacy_application_status_header_order_and_body_bytes() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/oauth_public_response.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let field = |key| case[key].as_str().unwrap();
            let response = match field("kind") {
                "resource" => protected_resource_metadata(
                    &PublicOAuthBase::from_selected(field("base")).unwrap(),
                ),
                "server" => authorization_server_metadata(
                    &PublicOAuthBase::from_selected(field("base")).unwrap(),
                ),
                "mcp" => mcp_unauthorized(&PublicOAuthBase::from_selected(field("base")).unwrap()),
                "error" => oauth_error(
                    case["status"].as_u64().unwrap() as u16,
                    field("error"),
                    field("description"),
                ),
                _ => panic!("unknown fictional fixture"),
            }
            .unwrap();
            assert_eq!(response.status as u64, case["status"].as_u64().unwrap());
            assert_eq!(
                serde_json::to_value(response.headers).unwrap(),
                case["headers"]
            );
            assert_eq!(response.body.as_slice(), field("body").as_bytes());
        }
    }

    #[test]
    fn missing_or_non_header_safe_public_origin_is_not_substituted() {
        for base in [
            "",
            "http://",
            "ftp://example.invalid",
            "https://example.invalid/path",
            "https://example.invalid query",
            "https://example.invalid\"",
            "https://example.invalid\n",
            "https://user@example.invalid",
        ] {
            assert!(matches!(
                PublicOAuthBase::from_selected(base),
                Err(ResponseUnavailable::InvalidPublicBase)
            ));
        }
        assert!(PublicOAuthBase::from_selected("https://[::1]:9443").is_ok());
    }
}

//! Pure matching stages for configured service bearer and internally eligible
//! trusted-proxy authentication. Inputs are exact already-extracted header
//! values and trusted configuration; no credential loading, owner selection,
//! principal construction or route activation occurs here.
use subtle::ConstantTimeEq;

/// Python hmac.compare_digest(str,str) refuses non-ASCII. A comparison that
/// cannot be performed is not a no-match and must not enable a lower stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfiguredAuthMatchError {
    NonAsciiComparison,
}

/// A configured service bearer match, not a principal or permission.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ConfiguredServiceMatch(());

/// A distinct trusted-proxy match, never a service-account match.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct TrustedProxyMatch(());

/// Supplied only from the existing internal route eligibility decision.
/// A marker/header or request parameter cannot grant route eligibility.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProxyRouteEligibility {
    Allowed,
    Denied,
}

pub(super) fn compare_ascii(presented: &str, expected: &str) -> Result<bool, ConfiguredAuthMatchError> {
    if !presented.is_ascii() || !expected.is_ascii() {
        return Err(ConfiguredAuthMatchError::NonAsciiComparison);
    }
    Ok(bool::from(presented.as_bytes().ct_eq(expected.as_bytes())))
}

/// Exactly Python's configured service-token branch before any personal bearer
/// or cookie handling. No strip, case folding, or alternate header syntax.
pub(crate) fn configured_service_match(
    authorization: &str,
    configured_token: &str,
) -> Result<Option<ConfiguredServiceMatch>, ConfiguredAuthMatchError> {
    if configured_token.is_empty() {
        return Ok(None);
    }
    let expected = format!("Bearer {configured_token}");
    Ok(compare_ascii(authorization, &expected)?.then_some(ConfiguredServiceMatch(())))
}

/// Exactly Python's final trusted-proxy branch, after higher stages decline.
/// Empty configuration, ineligible route or non-exact marker short-circuit
/// before comparing. Match does not supply an owner or set any privilege flag.
pub(crate) fn trusted_proxy_match(
    route: ProxyRouteEligibility,
    authenticated_marker: Option<&str>,
    presented_proxy_token: &str,
    configured_proxy_token: &str,
) -> Result<Option<TrustedProxyMatch>, ConfiguredAuthMatchError> {
    if route != ProxyRouteEligibility::Allowed
        || configured_proxy_token.is_empty()
        || authenticated_marker != Some("1")
    {
        return Ok(None);
    }
    Ok(
        compare_ascii(presented_proxy_token, configured_proxy_token)?
            .then_some(TrustedProxyMatch(())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_fictional_python_match_stages() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/configured_auth_match.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let field = |key: &str| case[key].as_str().unwrap();
            let service = configured_service_match(field("authorization"), field("service_token"));
            let observed = match service {
                Ok(Some(_)) => "service",
                Err(ConfiguredAuthMatchError::NonAsciiComparison) => "comparison_unavailable",
                Ok(None) => match trusted_proxy_match(
                    if case["route_allowed"] == true {
                        ProxyRouteEligibility::Allowed
                    } else {
                        ProxyRouteEligibility::Denied
                    },
                    case["marker"].as_str(),
                    field("proxy_header"),
                    field("proxy_token"),
                ) {
                    Ok(Some(_)) => "proxy",
                    Ok(None) => "none",
                    Err(ConfiguredAuthMatchError::NonAsciiComparison) => "comparison_unavailable",
                },
            };
            assert_eq!(observed, field("expected"), "{}", field("name"));
        }
    }
}

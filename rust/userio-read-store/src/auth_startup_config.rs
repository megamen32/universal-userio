//! Private selection of the existing HTTP authentication startup configuration.
//! No logging, public credential accessor, principal construction, admission or listener.
//! The process-source entry point is not called by the bootstrap runtime.

use crate::{
    anonymous_visitor_plan::AutoAccountHosts,
    configured_auth_match::{
        configured_service_match, trusted_proxy_match, ConfiguredAuthMatchError,
        ConfiguredServiceMatch, ProxyRouteEligibility, TrustedProxyMatch,
    },
};
use std::ffi::OsString;

const SERVICE: &str = "USERIO_API_TOKEN";
const PROXY: &str = "USERIO_TRUSTED_PROXY_TOKEN";
const VISITORS: &str = "USERIO_AUTO_ACCOUNT_HOSTS";
const INBOUND: &str = "USERIO_INBOUND_CONNECTORS";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AuthStartupError {
    Unavailable,
    RequiredService,
    InvalidText,
    InvalidInboundConfiguration,
}

/// The immutable selected values are never exposed as credentials. This
/// configuration is not proof of deployment custody or a verified owner.
pub(crate) struct SelectedAuthStartup {
    service: String,
    proxy: String,
    visitors: AutoAccountHosts,
    inbound: InboundStartupSelection,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum InboundStartupSelection {
    KnownEmpty,
    Unproved,
}

/// This observation establishes only that the exact selected startup had
/// no inbound registration entries. It says nothing about credentials,
/// authenticated identity, capability, other gates or request admission.
/// There is no public constructor, serialization, or raw config access.
pub(crate) struct EmptyInboundRegistrationWitness<'s> {
    startup: &'s SelectedAuthStartup,
}

impl EmptyInboundRegistrationWitness<'_> {
    /// A witness from another startup selection cannot be substituted even
    /// if both selections happen to contain no registrations.
    pub(crate) fn proves_no_inbound_match_for(&self, startup: &SelectedAuthStartup) -> bool {
        std::ptr::eq(self.startup, startup)
            && startup.inbound == InboundStartupSelection::KnownEmpty
    }
}

impl SelectedAuthStartup {
    pub(crate) fn match_service(
        &self,
        authorization: &str,
    ) -> Result<Option<ConfiguredServiceMatch>, ConfiguredAuthMatchError> {
        configured_service_match(authorization, &self.service)
    }

    pub(crate) fn proxy_configured(&self) -> bool {
        !self.proxy.is_empty()
    }

    pub(crate) fn match_proxy(
        &self,
        route: ProxyRouteEligibility,
        marker: Option<&str>,
        presented: &str,
    ) -> Result<Option<TrustedProxyMatch>, ConfiguredAuthMatchError> {
        trusted_proxy_match(route, marker, presented, &self.proxy)
    }

    pub(crate) fn visitor_hosts(&self) -> &AutoAccountHosts {
        &self.visitors
    }

    pub(crate) fn empty_inbound_registration_witness(
        &self,
    ) -> Option<EmptyInboundRegistrationWitness<'_>> {
        (self.inbound == InboundStartupSelection::KnownEmpty)
            .then(|| EmptyInboundRegistrationWitness { startup: self })
    }
}

/// Actual source adapter for future startup composition, deliberately uncalled.
/// Read only the four established names, never enumerate the environment.
pub(crate) fn select_current_process_auth_startup() -> Result<SelectedAuthStartup, AuthStartupError>
{
    select_auth_startup(|name| Ok(std::env::var_os(name)))
}

fn text(value: Option<OsString>) -> Result<Option<String>, AuthStartupError> {
    value
        .map(|value| {
            value
                .into_string()
                .map_err(|_| AuthStartupError::InvalidText)
        })
        .transpose()
}

fn select_inbound(raw: Option<String>) -> Result<InboundStartupSelection, AuthStartupError> {
    // http_api startup uses os.environ.get(..., '[]'). A successfully
    // selected absence is distinct from an unavailable selector or bad text.
    let raw = raw.as_deref().unwrap_or("[]");
    // Only the empty JSON array is sufficient. Nonempty configuration
    // requires the real legacy registration verifier and its credential
    // collision observations; do not retain entries or resolve any file.
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|_| AuthStartupError::InvalidInboundConfiguration)?;
    if entries.is_empty() {
        Ok(InboundStartupSelection::KnownEmpty)
    } else {
        Ok(InboundStartupSelection::Unproved)
    }
}

fn select_auth_startup(
    mut select: impl FnMut(&str) -> Result<Option<OsString>, AuthStartupError>,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    // runtime.main requires and strips the service token before creating
    // the HTTP handler. Missing/blank is failure, never an absent stage.
    let service = text(select(SERVICE)?)?.unwrap_or_default();
    let service = service
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{001c}'..='\u{001f}'))
        .to_owned();
    if service.is_empty() {
        return Err(AuthStartupError::RequiredService);
    }
    // The existing optional proxy value is not stripped. Only a genuinely
    // completed selection with no value has the legacy empty default.
    let proxy = text(select(PROXY)?)?.unwrap_or_default();
    let visitor_config = text(select(VISITORS)?)?.unwrap_or_default();
    let visitors = AutoAccountHosts::from_explicit_config(&visitor_config);
    let inbound = select_inbound(text(select(INBOUND)?)?)?;
    Ok(SelectedAuthStartup {
        service,
        proxy,
        visitors,
        inbound,
    })
}

#[cfg(test)]
pub(crate) fn fictional_auth_startup(
    service: &str,
    visitors: &str,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    fictional_auth_startup_with_proxy(service, visitors, None)
}

#[cfg(test)]
pub(crate) fn fictional_auth_startup_with_proxy(
    service: &str,
    visitors: &str,
    proxy: Option<&str>,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    select_auth_startup(|name| {
        Ok(match name {
            SERVICE => Some(OsString::from(service)),
            VISITORS => Some(OsString::from(visitors)),
            PROXY => proxy.map(OsString::from),
            INBOUND => None,
            _ => unreachable!(),
        })
    })
}

#[cfg(test)]
pub(crate) fn fictional_auth_startup_with_inbound(
    service: &str,
    inbound: Option<&str>,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    select_auth_startup(|name| {
        Ok(match name {
            SERVICE => Some(OsString::from(service)),
            VISITORS | PROXY => None,
            INBOUND => inbound.map(OsString::from),
            _ => unreachable!(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_required_service_and_optional_policy_selection() {
        let mut selected = Vec::new();
        let config = select_auth_startup(|name| {
            selected.push(name.to_owned());
            Ok(match name {
                SERVICE => Some(OsString::from("  fictional-service  ")),
                PROXY => Some(OsString::from(" fictional-proxy ")),
                VISITORS => Some(OsString::from(" Fictional.Invalid., SECOND.invalid ")),
                INBOUND => Some(OsString::from("[]")),
                _ => panic!("unexpected field"),
            })
        })
        .unwrap();
        assert_eq!(selected, [SERVICE, PROXY, VISITORS, INBOUND]);
        let inbound = config.empty_inbound_registration_witness().unwrap();
        assert!(inbound.proves_no_inbound_match_for(&config));
        assert!(config
            .match_service("Bearer fictional-service")
            .unwrap()
            .is_some());
        assert!(config
            .match_service("Bearer foreign-service")
            .unwrap()
            .is_none());
        assert!(config
            .match_proxy(
                ProxyRouteEligibility::Allowed,
                Some("1"),
                " fictional-proxy "
            )
            .unwrap()
            .is_some());
        assert!(config
            .match_proxy(ProxyRouteEligibility::Allowed, Some("1"), "fictional-proxy")
            .unwrap()
            .is_none());
        assert!(config
            .match_proxy(
                ProxyRouteEligibility::Denied,
                Some("1"),
                " fictional-proxy "
            )
            .unwrap()
            .is_none());
        assert!(config.visitor_hosts().allows(&["fictional.invalid"]));
        assert!(config.visitor_hosts().allows(&["SECOND.invalid."]));
        assert!(!config.visitor_hosts().allows(&["foreign.invalid"]));
    }

    #[test]
    fn no_value_is_distinct_from_unknown_or_invalid_selection() {
        for missing in [None, Some(OsString::from(" \u{001c} "))] {
            let mut selected = Vec::new();
            let result = select_auth_startup(|name| {
                selected.push(name.to_owned());
                Ok(missing.clone())
            });
            assert!(matches!(result, Err(AuthStartupError::RequiredService)));
            assert_eq!(selected, [SERVICE]);
        }
        let config = select_auth_startup(|name| {
            Ok((name == SERVICE).then(|| OsString::from("fictional-service")))
        })
        .unwrap();
        assert!(config
            .match_proxy(ProxyRouteEligibility::Allowed, Some("1"), "fictional")
            .unwrap()
            .is_none());
        assert!(!config.visitor_hosts().allows(&["fictional.invalid"]));
        assert!(config.empty_inbound_registration_witness().is_some());
        for unavailable in [SERVICE, PROXY, VISITORS, INBOUND] {
            let result = select_auth_startup(|name| {
                if name == unavailable {
                    Err(AuthStartupError::Unavailable)
                } else {
                    Ok((name == SERVICE).then(|| OsString::from("fictional-service")))
                }
            });
            assert!(matches!(result, Err(AuthStartupError::Unavailable)));
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            for invalid in [SERVICE, PROXY, VISITORS, INBOUND] {
                let result = select_auth_startup(|name| {
                    Ok(if name == invalid {
                        Some(OsString::from_vec(vec![0xff]))
                    } else {
                        (name == SERVICE).then(|| OsString::from("fictional-service"))
                    })
                });
                assert!(matches!(result, Err(AuthStartupError::InvalidText)));
            }
        }
    }

    fn with_selected_inbound(raw: Option<&str>) -> Result<SelectedAuthStartup, AuthStartupError> {
        select_auth_startup(|name| {
            Ok(match name {
                SERVICE => Some(OsString::from("fictional-service")),
                PROXY | VISITORS => None,
                INBOUND => raw.map(OsString::from),
                _ => panic!("unexpected field"),
            })
        })
    }

    #[test]
    fn exact_selected_empty_array_or_legacy_absence_is_only_negative_witness() {
        for raw in [None, Some("[]"), Some(" \n[\t ]\r ")] {
            let config = with_selected_inbound(raw).unwrap();
            let witness = config.empty_inbound_registration_witness().unwrap();
            assert!(witness.proves_no_inbound_match_for(&config));
            let separately_selected = with_selected_inbound(raw).unwrap();
            assert!(!witness.proves_no_inbound_match_for(&separately_selected));
        }
    }

    #[test]
    fn nonempty_or_malformed_inbound_configuration_cannot_prove_no_match() {
        for raw in [
            "[null]",
            "[{}]",
            r#"[{"user_id":"fictional-user","account_ref":"fictional-account","token_file":"fictional-reference"}]"#,
        ] {
            let config = with_selected_inbound(Some(raw)).unwrap();
            assert!(config.empty_inbound_registration_witness().is_none());
        }
        for raw in ["", " ", "null", "{}", "0", "[", "[] trailing"] {
            assert!(matches!(
                with_selected_inbound(Some(raw)),
                Err(AuthStartupError::InvalidInboundConfiguration)
            ));
        }
    }
}

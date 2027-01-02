//! Private composition of actual credential observations in legacy lazy order.
//! No admitted owner, permission, session mint, public route or listener.
//! Unsupported visitor effects and unknown proxy policy remain unavailable.

use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_auth_match::{ConfiguredAuthMatchError, ProxyRouteEligibility, TrustedProxyMatch},
    configured_owner_principal::{ConfiguredOwnerError, VerifiedConfiguredOwner},
    principal_resolution::{resolve, ResolvedPrincipal, StageResult, VerifiedPrincipalStages},
    private_stored_token::{match_stored_bearer, StoredTokenError, VerifiedStoredToken},
    request_credential_selection::{HeaderSelectionError, RequestCredentialSelection},
    web_session_projection::{ObservedWebSession, WebSessionStageError},
    ReadStore,
};

/// Keep the original verified observations. A configured match includes its
/// checked same-store identity; later resource policy remains mandatory.
pub(crate) enum ObservedHttpCredential<'s> {
    Configured(VerifiedConfiguredOwner<'s>),
    Stored(VerifiedStoredToken<'s>),
    Web(ObservedWebSession),
    Proxy(TrustedProxyMatch),
}

#[derive(Debug)]
pub(crate) enum HttpCredentialError {
    Header(HeaderSelectionError),
    Configured(ConfiguredAuthMatchError),
    ConfiguredOwner(ConfiguredOwnerError),
    Stored(StoredTokenError),
    Web(WebSessionStageError),
    VisitorUnavailable,
    ProxyUnavailable,
    ProxyHeaderRefused,
    Proxy(ConfiguredAuthMatchError),
}

struct CredentialStages<'s, 'h> {
    store: &'s ReadStore,
    policy: &'s SelectedAuthStartup,
    credentials: RequestCredentialSelection<'h>,
    hosts: Vec<&'h str>,
    proxy_route: Option<ProxyRouteEligibility>,
    proxy_markers: Vec<&'h str>,
    proxy_tokens: Vec<&'h str>,
    now: f64,
}

impl<'s> VerifiedPrincipalStages for CredentialStages<'s, '_> {
    type Principal = ObservedHttpCredential<'s>;
    type Error = HttpCredentialError;

    fn configured_service(&mut self) -> StageResult<Self::Principal, Self::Error> {
        let presented = self
            .credentials
            .configured_authorization()
            .map_err(HttpCredentialError::Header)?;
        let Some(matched) = self
            .policy
            .match_service(presented)
            .map_err(HttpCredentialError::Configured)?
        else {
            return Ok(None);
        };
        // Missing or malformed configured owner state is a stage error, not
        // a reason to continue into another credential verifier.
        self.store
            .observe_configured_owner(matched)
            .map(|identity| Some(ObservedHttpCredential::Configured(identity)))
            .map_err(HttpCredentialError::ConfiguredOwner)
    }

    fn stored_bearer(&mut self) -> StageResult<Self::Principal, Self::Error> {
        let Some(presented) = self
            .credentials
            .stored_bearer()
            .map_err(HttpCredentialError::Header)?
        else {
            return Ok(None);
        };
        match_stored_bearer(&self.store.connection, presented, self.now)
            .map(|matched| matched.map(ObservedHttpCredential::Stored))
            .map_err(HttpCredentialError::Stored)
    }

    fn web_session(&mut self) -> StageResult<Self::Principal, Self::Error> {
        self.store
            .resolve_web_session_stage(self.credentials.cookie_headers(), self.now)
            .map(|matched| matched.map(ObservedHttpCredential::Web))
            .map_err(HttpCredentialError::Web)
    }

    fn anonymous_visitor(&mut self) -> StageResult<Self::Principal, Self::Error> {
        if self.policy.visitor_hosts().allows(&self.hosts) {
            // The real visitor lookup/creation effect is not installed here.
            return Err(HttpCredentialError::VisitorUnavailable);
        }
        Ok(None)
    }

    fn trusted_proxy(&mut self) -> StageResult<Self::Principal, Self::Error> {
        let Some(route) = self.proxy_route else {
            return Err(HttpCredentialError::ProxyUnavailable);
        };
        if route != ProxyRouteEligibility::Allowed || !self.policy.proxy_configured() {
            return Ok(None);
        }
        // Ambiguity is a refusal, not an inferred trusted route or credential.
        if self.proxy_markers.len() > 1 {
            return Err(HttpCredentialError::ProxyHeaderRefused);
        }
        let marker = self.proxy_markers.first().copied();
        if marker != Some("1") {
            return Ok(None);
        }
        if self.proxy_tokens.len() > 1 {
            return Err(HttpCredentialError::ProxyHeaderRefused);
        }
        self.policy
            .match_proxy(
                route,
                marker,
                self.proxy_tokens.first().copied().unwrap_or(""),
            )
            .map(|matched| matched.map(ObservedHttpCredential::Proxy))
            .map_err(HttpCredentialError::Proxy)
    }
}

impl ReadStore {
    /// Resolve only the installed credential observations on this exact store.
    /// Proxy eligibility comes from the existing trusted caller policy, not
    /// request headers. Unknown eligibility must not silently skip that stage.
    pub(crate) fn observe_http_credentials<'s>(
        &'s self,
        policy: &'s SelectedAuthStartup,
        headers: &[(&str, &str)],
        now: f64,
        proxy_route: Option<ProxyRouteEligibility>,
    ) -> Result<Option<ResolvedPrincipal<ObservedHttpCredential<'s>>>, HttpCredentialError> {
        let mut stages = CredentialStages {
            store: self,
            policy,
            credentials: RequestCredentialSelection::from_headers(headers),
            hosts: headers
                .iter()
                .filter_map(|(name, value)| name.eq_ignore_ascii_case("host").then_some(*value))
                .collect(),
            proxy_route,
            proxy_markers: headers
                .iter()
                .filter_map(|(name, value)| {
                    name.eq_ignore_ascii_case("x-userio-authenticated")
                        .then_some(*value)
                })
                .collect(),
            proxy_tokens: headers
                .iter()
                .filter_map(|(name, value)| {
                    name.eq_ignore_ascii_case("x-userio-proxy-token")
                        .then_some(*value)
                })
                .collect(),
            now,
        };
        resolve(
            &mut stages,
            proxy_route != Some(ProxyRouteEligibility::Denied),
        )
    }
}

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
    inbound_config_digest: [u8; 32],
    messenger_registry_empty: bool,
    #[cfg(feature = "whatsapp-native-draft-send")]
    whatsapp: Option<WhatsappStartup>,
    #[cfg(feature = "sms-native-draft-send")]
    sms: Option<SmsStartup>,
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

#[cfg(feature = "whatsapp-native-draft-send")]
struct WhatsappStartup {
    base: String,
    owner: String,
    account: String,
}

/// Exact immutable selected local registry/bridge. No raw bearer/config
/// accessor or caller-supplied endpoint; only original scoped effects.
#[cfg(feature = "whatsapp-native-draft-send")]
pub(crate) struct SelectedWhatsappBridge<'a> {
    selected: &'a WhatsappStartup,
    token: &'a str,
}
#[cfg(feature = "whatsapp-native-draft-send")]
impl SelectedWhatsappBridge<'_> {
    pub(crate) fn accepts(&self, owner: &str, account: &str) -> bool {
        self.selected.owner == owner && self.selected.account == account
    }
    pub(crate) fn send_once(&self, scope: [&str; 4], text: &str) -> Result<String, ()> {
        if !self.accepts(scope[1], scope[2]) {
            return Err(());
        }
        userio_provider_http::whatsapp_text_send::send_original_text(
            &self.selected.base,
            self.token,
            std::time::Duration::from_secs(30),
            scope,
            text,
        )
        .map_err(|_| ())
    }
    pub(crate) fn read_original(&self, scope: [&str; 4]) -> Result<Option<serde_json::Value>, ()> {
        if !self.accepts(scope[1], scope[2]) {
            return Err(());
        }
        userio_provider_http::whatsapp_original_status::read_original_status(
            &self.selected.base,
            self.token,
            std::time::Duration::from_secs(30),
            scope,
        )
        .map_err(|_| ())
    }
}

#[cfg(feature = "whatsapp-native-draft-send")]
fn select_whatsapp_startup(registry: &str, bridge: &str, demo: &str) -> Option<WhatsappStartup> {
    // Narrow actual existing registry branch only, never infer a fallback
    // account. Other/multiple registrations (or demo routing) retain legacy.
    if !demo.trim().is_empty() {
        return None;
    }
    let entries: Vec<serde_json::Value> = serde_json::from_str(registry).ok()?;
    if entries.len() != 1 {
        return None;
    }
    let entry = entries.first()?.as_object()?;
    if entry.len() != 3 || entry.get("adapter")?.as_str()? != "whatsapp-reply" {
        return None;
    }
    let owner = entry.get("user_id")?.as_str()?.to_owned();
    let account = entry.get("account_ref")?.as_str()?.to_owned();
    if owner.is_empty() || account.is_empty() {
        return None;
    }
    let base = bridge.trim().trim_end_matches('/').to_owned();
    let url = url::Url::parse(&base).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return None;
    }
    Some(WhatsappStartup {
        base,
        owner,
        account,
    })
}

#[cfg(feature = "sms-native-draft-send")]
struct SmsStartup {
    base: String,
    token: String,
    owner: String,
    account: String,
}
#[cfg(feature = "sms-native-draft-send")]
pub(crate) struct SelectedSmsGateway<'a> {
    selected: &'a SmsStartup,
}
#[cfg(feature = "sms-native-draft-send")]
impl SelectedSmsGateway<'_> {
    pub(crate) fn accepts(&self, owner: &str, account: &str) -> bool {
        self.selected.owner == owner && self.selected.account == account
    }
    pub(crate) fn send_once(
        &self,
        owner: &str,
        account: &str,
        peer: &str,
        body: &str,
        key: &str,
        device: &str,
    ) -> Result<serde_json::Value, ()> {
        if !self.accepts(owner, account) {
            return Err(());
        }
        userio_provider_http::sms_text_send::send_sms_text(
            &self.selected.base,
            &self.selected.token,
            peer,
            body,
            key,
            device,
        )
        .map_err(|_| ())
    }
    pub(crate) fn read_original(
        &self,
        owner: &str,
        account: &str,
        recipient_hash: &str,
        body_hash: &str,
        key: &str,
        device: &str,
    ) -> Result<Option<serde_json::Value>, ()> {
        if !self.accepts(owner, account) {
            return Err(());
        }
        userio_provider_http::sms_original_status::read_original_status(
            &self.selected.base,
            &self.selected.token,
            recipient_hash,
            body_hash,
            key,
            device,
        )
        .map_err(|_| ())
    }
}
#[cfg(feature = "sms-native-draft-send")]
fn select_sms_startup(
    registry: &str,
    base: &str,
    token: &str,
    gateway_owner: &str,
    demo: &str,
) -> Option<SmsStartup> {
    // Exact local existing sms-reply registration only. No fallback or
    // inferred default device; explicit same owner of selected gateway.
    if !demo.trim().is_empty() {
        return None;
    }
    let entries: Vec<serde_json::Value> = serde_json::from_str(registry).ok()?;
    if entries.len() != 1 {
        return None;
    }
    let entry = entries.first()?.as_object()?;
    if entry.len() != 3 || entry.get("adapter")?.as_str()? != "sms-reply" {
        return None;
    }
    let owner = entry.get("user_id")?.as_str()?.to_owned();
    let account = entry.get("account_ref")?.as_str()?.to_owned();
    if owner.is_empty() || owner != gateway_owner.trim() || !account.starts_with("sms:") {
        return None;
    }
    let base = base.trim().trim_end_matches('/').to_owned();
    let url = url::Url::parse(&base).ok()?;
    let token = token.trim().to_owned();
    if token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return None;
    }
    Some(SmsStartup {
        base,
        token,
        owner,
        account,
    })
}

impl SelectedAuthStartup {
    /// The distinct actual legacy USERIO_CONNECTORS_V1 registry was selected
    /// successfully and contained no entries. This never grants a connector.
    pub(crate) fn proves_empty_messenger_registry(&self)->bool { self.messenger_registry_empty }

    #[cfg(feature = "sms-native-draft-send")]
    pub(crate) fn selected_sms_gateway(&self) -> Option<SelectedSmsGateway<'_>> {
        Some(SelectedSmsGateway {
            selected: self.sms.as_ref()?,
        })
    }

    #[cfg(feature = "whatsapp-native-draft-send")]
    pub(crate) fn selected_whatsapp_bridge(&self) -> Option<SelectedWhatsappBridge<'_>> {
        Some(SelectedWhatsappBridge {
            selected: self.whatsapp.as_ref()?,
            token: &self.service,
        })
    }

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

    /// Exact startup-selected inbound config identity. No raw config or
    /// token getter and no authority/absence claim for nonempty entries.
    pub(crate) fn matches_selected_inbound_config(&self, raw: Option<&str>) -> bool {
        self.inbound_config_digest
            == crate::private_token_digest::credential_digest(raw.unwrap_or("[]"))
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
    let mut selected = select_auth_startup(|name| Ok(std::env::var_os(name)))?;
    selected.messenger_registry_empty=match std::env::var_os("USERIO_CONNECTORS_V1") {
        None=>empty_messenger_registry(None),
        Some(value)=>value.to_str().is_some_and(|raw|empty_messenger_registry(Some(raw))),
    };

    #[cfg(feature = "whatsapp-native-draft-send")]
    {
        if std::env::var("USERIO_API_TOKEN").ok().as_deref() == Some(selected.service.as_str())
            && !selected.service.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        {
            let registry = std::env::var("USERIO_CONNECTORS_V1").unwrap_or_default();
            let bridge = std::env::var("USERIO_WHATSAPP_BRIDGE_URL").unwrap_or_default();
            let demo = std::env::var_os("USERIO_AIRLOCK_DEMO_USER_ID")
                .map(|v| v.into_string().ok())
                .unwrap_or_else(|| Some(String::new()));
            if let Some(demo) = demo {
                selected.whatsapp = select_whatsapp_startup(&registry, &bridge, &demo);
            }
        }
    }
    #[cfg(feature = "sms-native-draft-send")]
    {
        let demo = std::env::var_os("USERIO_AIRLOCK_DEMO_USER_ID")
            .map(|v| v.into_string().ok())
            .unwrap_or_else(|| Some(String::new()));
        if let (Ok(registry), Ok(base), Ok(token), Ok(owner), Some(demo)) = (
            std::env::var("USERIO_CONNECTORS_V1"),
            std::env::var("USERIO_SMS_GATEWAY_URL"),
            std::env::var("USERIO_SMS_GATEWAY_TOKEN"),
            std::env::var("USERIO_SMS_USER_ID"),
            demo,
        ) {
            selected.sms = select_sms_startup(&registry, &base, &token, &owner, &demo);
        }
    }
    Ok(selected)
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

fn empty_messenger_registry(raw:Option<&str>)->bool {
    // Match the exact distinct legacy environment default. Malformed,
    // nonempty or unavailable text cannot prove absence.
    serde_json::from_str::<Vec<serde_json::Value>>(raw.unwrap_or("[]")).is_ok_and(|entries|entries.is_empty())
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
    let inbound_raw = text(select(INBOUND)?)?;
    let inbound_config_digest =
        crate::private_token_digest::credential_digest(inbound_raw.as_deref().unwrap_or("[]"));
    let inbound = select_inbound(inbound_raw)?;
    Ok(SelectedAuthStartup {
        service,
        proxy,
        visitors,
        inbound,
        inbound_config_digest,
        messenger_registry_empty:false,
        #[cfg(feature = "whatsapp-native-draft-send")]
        whatsapp: None,
        #[cfg(feature = "sms-native-draft-send")]
        sms: None,
    })
}

#[cfg(all(test, feature = "whatsapp-native-draft-send"))]
pub(crate) fn fictional_whatsapp_auth_startup(
    service: &str,
    base: &str,
    owner: &str,
    account: &str,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    let mut selected = fictional_auth_startup(service, "")?;
    let registry =
        serde_json::json!([{"user_id":owner,"account_ref":account,"adapter":"whatsapp-reply"}])
            .to_string();
    selected.whatsapp = select_whatsapp_startup(&registry, base, "");
    Ok(selected)
}

#[cfg(all(test, feature = "sms-native-draft-send"))]
pub(crate) fn fictional_sms_auth_startup(
    service: &str,
    base: &str,
    token: &str,
    owner: &str,
    account: &str,
) -> Result<SelectedAuthStartup, AuthStartupError> {
    let mut selected = fictional_auth_startup(service, "")?;
    let registry =
        serde_json::json!([{"user_id":owner,"account_ref":account,"adapter":"sms-reply"}])
            .to_string();
    selected.sms = select_sms_startup(&registry, base, token, owner, "");
    Ok(selected)
}

#[cfg(test)]
pub(crate) fn fictional_auth_startup_with_messenger_registry(
    service:&str,registry:Option<&str>,
)->Result<SelectedAuthStartup,AuthStartupError>{
    let mut policy=fictional_auth_startup(service,"")?;
    policy.messenger_registry_empty=empty_messenger_registry(registry);
    Ok(policy)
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
    fn exact_selected_nonempty_inbound_identity_is_not_an_empty_witness() {
        let raw = r#"[{"user_id":"fictional-owner","account_ref":"telegram:fixture","token_file":"/fixture/inbound"}]"#;
        let config = with_selected_inbound(Some(raw)).unwrap();
        assert!(config.matches_selected_inbound_config(Some(raw)));
        assert!(!config.matches_selected_inbound_config(Some("[]")));
        assert!(!config.matches_selected_inbound_config(None));
        assert!(config.empty_inbound_registration_witness().is_none());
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

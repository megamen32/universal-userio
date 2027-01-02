//! Exact staged REST self metadata using the original lazy credential
//! resolution and stored restriction observer. No request owner, proxy
//! grant, provider operation or arbitrary read capability.
use super::NativeReadReply;
use crate::{
    auth_startup_config::SelectedAuthStartup, configured_auth_match::ProxyRouteEligibility,
    http_credential_dispatch::ObservedHttpCredential, principal_resolution::PrincipalOrigin,
    private_stored_token::self_display::SelfDisplay, web_session_projection::ObservedWebSession,
    ReadStore,
};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn unavailable() -> NativeReadReply {
    NativeReadReply {
        status: 503,
        body: json!({"error":"read service unavailable"}),
    }
}
fn observed(
    store: &ReadStore,
    policy: &SelectedAuthStartup,
    headers: &[(&str, &str)],
) -> Result<NativeReadReply, NativeReadReply> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| unavailable())?
        .as_secs_f64();
    let inbound = policy
        .empty_inbound_registration_witness()
        .ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy) {
        return Err(unavailable());
    }
    if headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("origin") && !value.is_empty())
    {
        return Err(NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        });
    }
    let resolve = || {
        store
            .observe_http_credentials(policy, headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)
    };
    let outer = resolve()?;
    let inner = resolve()?;
    match (
        outer.origin(),
        outer.principal(),
        inner.origin(),
        inner.principal(),
    ) {
        (
            PrincipalOrigin::ConfiguredService,
            ObservedHttpCredential::Configured(outer),
            PrincipalOrigin::ConfiguredService,
            ObservedHttpCredential::Configured(inner),
        ) => {
            let outer = outer.current_identity(store).map_err(|_| unavailable())?;
            let inner = inner.current_identity(store).map_err(|_| unavailable())?;
            if outer != inner || inner.role() != "owner" {
                return Err(unavailable());
            }
            Ok(NativeReadReply {
                status: 200,
                body: json!({"user_id":inner.user_id(),"username":inner.username(),"can_manage":false}),
            })
        }
        (
            PrincipalOrigin::StoredBearer,
            ObservedHttpCredential::Stored(outer),
            PrincipalOrigin::StoredBearer,
            ObservedHttpCredential::Stored(inner),
        ) => {
            if outer.metadata() != inner.metadata()
                || !outer.still_matches(now).map_err(|_| unavailable())?
            {
                return Err(unavailable());
            }
            let display = inner
                .observe_self_display(&store.connection, now)
                .map_err(|_| unavailable())?;
            if !outer.still_matches(now).map_err(|_| unavailable())?
                || !inner.still_matches(now).map_err(|_| unavailable())?
            {
                return Err(unavailable());
            }
            match display {
                SelfDisplay::Metadata(body) => Ok(NativeReadReply { status: 200, body }),
                SelfDisplay::Refused(error) => Ok(NativeReadReply {
                    status: 403,
                    body: json!({"error":error}),
                }),
                SelfDisplay::Unavailable => Err(unavailable()),
            }
        }
        (
            PrincipalOrigin::WebSession,
            ObservedHttpCredential::Web(outer),
            PrincipalOrigin::WebSession,
            ObservedHttpCredential::Web(inner),
        ) => {
            if outer != inner {
                return Err(unavailable());
            }
            let ObservedWebSession::Projected {
                user_id,
                username,
                service_account,
                read_only,
                ..
            } = inner
            else {
                return Err(unavailable());
            };
            let read =
                crate::owner_read_router::connected_read_preference(&store.connection, user_id)
                    .map_err(|_| unavailable())?;
            let fresh = resolve()?;
            if !matches!(fresh.principal(),ObservedHttpCredential::Web(value) if value==inner) {
                return Err(unavailable());
            }
            Ok(NativeReadReply {
                status: 200,
                body: json!({"user_id":user_id,"username":username,
                "can_manage":!service_account && !read_only && read}),
            })
        }
        _ => Err(unavailable()),
    }
}
pub(super) fn serve_self_principal(
    store: &ReadStore,
    policy: &SelectedAuthStartup,
    headers: &[(&str, &str)],
) -> NativeReadReply {
    observed(store, policy, headers).unwrap_or_else(|reply| reply)
}

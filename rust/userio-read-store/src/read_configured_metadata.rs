//! Private positive proof for just the existing configured-service ordinary
//! reading-preference GET. No public receiver, other target, or fallback
//! principal. The request proof is minted by actual verification, not by
//! caller identity, inferred scope, or lack of a refusal.
use super::{NativeReadReply, NativeReadRuntimeHandle, VerifiedRawReadFact};
use crate::{
    auth_startup_config::{EmptyInboundRegistrationWitness, SelectedAuthStartup},
    configured_auth_match::ProxyRouteEligibility,
    configured_owner_principal::VerifiedConfiguredOwner,
    http_credential_dispatch::ObservedHttpCredential,
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_read_target::parse_read_target,
    verified_read_admission::{VerifiedCapabilityMask, VerifiedOwnerTarget, VerifiedReadDecision},
    AdmittedOwner, ReadStore,
};
use serde_json::json;

const READING_TARGET: &str = "/v1/preferences/reading";

#[derive(Eq, PartialEq)]
struct ObservedMetadataCapabilities {
    read: bool,
    subscribe: bool,
    send: bool,
    download: bool,
}

/// Private, single-use exact request proof. It can only be constructed here
/// from the two existing configured verification stages, a witnessed inbound
/// configuration, and observed capability values. No caller-supplied owner or
/// permission mask, and no public constructor or transport activation.
pub(super) struct BoundConfiguredReading<'s, 'r> {
    runtime: &'s NativeReadRuntimeHandle,
    policy: &'s SelectedAuthStartup,
    inbound: EmptyInboundRegistrationWitness<'s>,
    outer: ResolvedPrincipal<ObservedHttpCredential<'s>>,
    inner: ResolvedPrincipal<ObservedHttpCredential<'s>>,
    capabilities: ObservedMetadataCapabilities,
    raw_target: &'r str,
}

fn unavailable() -> NativeReadReply {
    NativeReadReply {
        status: 503,
        body: json!({"error":"read service unavailable"}),
    }
}

fn forbidden() -> NativeReadReply {
    NativeReadReply {
        status: 403,
        body: json!({"error":"forbidden"}),
    }
}

fn configured_receipt<'a, 's>(
    observed: &'a ResolvedPrincipal<ObservedHttpCredential<'s>>,
) -> Result<&'a VerifiedConfiguredOwner<'s>, NativeReadReply> {
    if observed.origin() != PrincipalOrigin::ConfiguredService {
        return Err(unavailable());
    }
    match observed.principal() {
        ObservedHttpCredential::Configured(verified) => Ok(verified),
        // Other legacy principals remain outside this exact private proof,
        // never converted from a credential observation into an owner.
        _ => Err(unavailable()),
    }
}

fn current_capabilities<'store>(
    store: &'store ReadStore,
    verified: &VerifiedConfiguredOwner<'store>,
) -> Result<ObservedMetadataCapabilities, NativeReadReply> {
    let observation = store
        .observe_configured_capabilities(verified)
        .map_err(|_| unavailable())?;
    let values = observation.current_values().map_err(|_| unavailable())?;
    Ok(ObservedMetadataCapabilities {
        read: values.read(),
        subscribe: values.subscribe(),
        send: values.send(),
        download: values.download(),
    })
}

impl NativeReadRuntimeHandle {
    pub(super) fn verify_private_configured_reading<'s, 'r>(
        &'s self,
        policy: &'s SelectedAuthStartup,
        method: &str,
        raw_target: &'r str,
        headers: &[(&str, &str)],
        now: f64,
    ) -> Result<BoundConfiguredReading<'s, 'r>, NativeReadReply> {
        // This is a conservative exact ordinary origin-form subset: no
        // alternative route, query, path alias, or capability inferred from
        // externally selected data.
        if method != "GET" || raw_target != READING_TARGET {
            return Err(forbidden());
        }
        let target = parse_read_target(raw_target).map_err(|_| forbidden())?;
        if target.path != READING_TARGET || !target.decoded_query.is_empty() {
            return Err(forbidden());
        }
        if !now.is_finite() {
            return Err(unavailable());
        }

        // Legacy GET first checks inbound credentials. An authoritative empty
        // registration list is the only supported positive observation here.
        // Unknown/nonempty registrations cannot silently become an empty list.
        let inbound = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }

        let store = self.service.store();
        // Preserve the actual legacy ordinary GET's outer and authenticated
        // principal stages. Only an independently validated configured service
        // match at each stage is supported. A stored, visitor, web, or proxy
        // result never supplies identity for this path.
        let outer = store
            .observe_http_credentials(policy, headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let inner = {
            let outer_receipt = configured_receipt(&outer)?;
            outer_receipt
                .current_identity(store)
                .map_err(|_| unavailable())?;
            store
                .observe_http_credentials(
                    policy,
                    headers,
                    now,
                    Some(ProxyRouteEligibility::Allowed),
                )
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?
        };
        let capabilities = {
            let outer_receipt = configured_receipt(&outer)?;
            let inner_receipt = configured_receipt(&inner)?;
            // The configured service verifier supplies actual same-store
            // configured-owner identity, not restriction/owner claims from a
            // request. No restricted legacy principal can reach this branch.
            if outer_receipt
                .current_identity(store)
                .map_err(|_| unavailable())?
                != inner_receipt
                    .current_identity(store)
                    .map_err(|_| unavailable())?
            {
                return Err(unavailable());
            }
            current_capabilities(store, inner_receipt)?
        };
        Ok(BoundConfiguredReading {
            runtime: self,
            policy,
            inbound,
            outer,
            inner,
            capabilities,
            raw_target,
        })
    }

    pub(super) fn serve_private_configured_reading(
        &self,
        bound: BoundConfiguredReading<'_, '_>,
    ) -> NativeReadReply {
        match self.finish_private_configured_reading(bound) {
            Ok(reply) | Err(reply) => reply,
        }
    }

    fn finish_private_configured_reading(
        &self,
        bound: BoundConfiguredReading<'_, '_>,
    ) -> Result<NativeReadReply, NativeReadReply> {
        if !std::ptr::eq(self, bound.runtime) || bound.raw_target != READING_TARGET {
            return Err(forbidden());
        }
        if !bound.inbound.proves_no_inbound_match_for(bound.policy) {
            return Err(unavailable());
        }
        let store = self.service.store();
        let outer = configured_receipt(&bound.outer)?;
        let inner = configured_receipt(&bound.inner)?;
        let capabilities = current_capabilities(store, inner)?;
        if capabilities != bound.capabilities {
            return Err(unavailable());
        }
        let outer_facts = outer.current_identity(store).map_err(|_| unavailable())?;
        let inner_facts = inner.current_identity(store).map_err(|_| unavailable())?;
        if outer_facts != inner_facts || inner_facts.role() != "owner" {
            return Err(unavailable());
        }

        // Positive same-store configured verification, observed capability
        // facts, and exact target are all required before creating the
        // existing crate-private admitted owner. This one metadata route
        // deliberately preserves the legacy read-disabled response; other
        // routes cannot reuse this target or substitute another owner/mask.
        let owner = AdmittedOwner::from_admission(inner_facts.user_id()).ok_or_else(unavailable)?;
        let fact = VerifiedRawReadFact::from_existing_authority(
            "GET",
            bound.raw_target,
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: VerifiedCapabilityMask {
                    read: capabilities.read,
                    send: capabilities.send,
                    download: capabilities.download,
                },
                target: VerifiedOwnerTarget::ReadingPreference { query: &[] },
            },
        );
        Ok(self.serve_verified(Some(self.bind_verified_request(fact))))
    }
}

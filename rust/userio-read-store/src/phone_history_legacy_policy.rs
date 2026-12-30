//! Pure legacy policy compatibility for the exact existing phone-history GET.
//! No token parsing, credential handling, listener, SQL, owner construction or
//! authority grant. The existing verified-principal adapter is still required.
//! Do not classify arbitrary request paths or caller-provided identity here.
use crate::phone_history_admission::{
    decide_phone_history, AdmissionDenial, PhoneHistoryAdmission, PrincipalClass,
    TrustedPhoneHistoryFacts,
};

/// Route identity must come from the trusted, verified HTTP dispatcher after
/// its existing path/method parsing. This module covers just one route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VerifiedReadRoute {
    PhoneHistoryGet,
    OtherOrUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LegacyPhoneHistoryPolicy {
    /// Only the already-admitted owner session boundary handles this case.
    OwnerSessionPolicyCompatible,
    /// Existing Python policy permits an owner-wide personal read-only
    /// principal on this GET. This is NOT admission: the actual trusted legacy
    /// classification, expiry, scope and capability adapter must still exist.
    ReadOnlyPolicyCompatibleAdapterRequired,
    /// Other verified legacy principal types require their real adapter; do
    /// not substitute owner access or assume equivalent scope.
    RequiresLegacyPrincipalAdapter,
    /// No classification of other routes is made by this module.
    RouteNotVerified,
    Denied(AdmissionDenial),
}

/// Mirrors the narrow public policy distinction without making a new grant.
/// Python's read_only_http_allowed permits GET /v1/conversations/{id}/phone-history;
/// messenger-account and meeting-recording scopes are barred by the earlier
/// actual HTTP guard. Account-scoped credentials cannot use the owner-wide read
/// path, even if a particular account grant exists. No account or source is
/// inferred from a route; the existing same-owner phone store lookup retains
/// exact source/account isolation and cross-owner absence.
pub(crate) fn legacy_phone_history_policy(
    route: VerifiedReadRoute,
    facts: TrustedPhoneHistoryFacts<'_>,
) -> LegacyPhoneHistoryPolicy {
    use LegacyPhoneHistoryPolicy as Policy;
    if route != VerifiedReadRoute::PhoneHistoryGet {
        return Policy::RouteNotVerified;
    }
    match decide_phone_history(facts) {
        PhoneHistoryAdmission::Denied(reason) => Policy::Denied(reason),
        PhoneHistoryAdmission::AdmitVerifiedOwner => Policy::OwnerSessionPolicyCompatible,
        PhoneHistoryAdmission::RequiresLegacyPrincipalAdapter => {
            if facts.principal == PrincipalClass::PersonalReadOnly {
                Policy::ReadOnlyPolicyCompatibleAdapterRequired
            } else {
                Policy::RequiresLegacyPrincipalAdapter
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_history_admission::{AccountScopeFact, CapabilityFact};

    fn verified_read_only() -> TrustedPhoneHistoryFacts<'static> {
        TrustedPhoneHistoryFacts {
            principal: PrincipalClass::PersonalReadOnly,
            verified_owner_id: Some("fixture-owner"),
            bound_admitted_owner_id: Some("fixture-owner"),
            account_scope: AccountScopeFact::VerifiedOwnerWide,
            read_capability: CapabilityFact::Enabled,
        }
    }

    #[test]
    fn exact_phone_history_get_retains_legacy_read_only_policy_without_admission() {
        let facts = verified_read_only();
        assert_eq!(
            legacy_phone_history_policy(VerifiedReadRoute::PhoneHistoryGet, facts),
            LegacyPhoneHistoryPolicy::ReadOnlyPolicyCompatibleAdapterRequired
        );
        // Existing owner-only path must still refuse this principal as requiring
        // the actual legacy adapter, even though its policy is compatible.
        assert_eq!(decide_phone_history(facts), PhoneHistoryAdmission::RequiresLegacyPrincipalAdapter);
        assert_eq!(
            legacy_phone_history_policy(VerifiedReadRoute::OtherOrUnverified, facts),
            LegacyPhoneHistoryPolicy::RouteNotVerified
        );
    }

    #[test]
    fn restricted_or_missing_facts_never_become_legacy_eligible() {
        use AdmissionDenial as Deny;
        use LegacyPhoneHistoryPolicy as Policy;
        let base = verified_read_only();
        let cases = [
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::MeetingRecorder, ..base }, Policy::Denied(Deny::MeetingRecordingScopeOnly)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::MessengerAccountScoped, account_scope: AccountScopeFact::AccountScoped, ..base }, Policy::Denied(Deny::MessengerScopeOnly)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::InboundConnector, ..base }, Policy::Denied(Deny::InboundScopeDenied)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::Unauthenticated, ..base }, Policy::Denied(Deny::Unauthorized)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::Unverified, ..base }, Policy::Denied(Deny::UnverifiedPrincipal)),
            (TrustedPhoneHistoryFacts { verified_owner_id: None, ..base }, Policy::Denied(Deny::OwnerBindingMismatch)),
            (TrustedPhoneHistoryFacts { bound_admitted_owner_id: Some("foreign"), ..base }, Policy::Denied(Deny::OwnerBindingMismatch)),
            (TrustedPhoneHistoryFacts { account_scope: AccountScopeFact::AccountScoped, ..base }, Policy::Denied(Deny::OwnerScopeUnverified)),
            (TrustedPhoneHistoryFacts { account_scope: AccountScopeFact::Unverified, ..base }, Policy::Denied(Deny::OwnerScopeUnverified)),
            (TrustedPhoneHistoryFacts { read_capability: CapabilityFact::Disabled, ..base }, Policy::Denied(Deny::ReadCapabilityDisabled)),
            (TrustedPhoneHistoryFacts { read_capability: CapabilityFact::Unverified, ..base }, Policy::Denied(Deny::ReadCapabilityUnverified)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::OtherVerifiedPrincipal, ..base }, Policy::RequiresLegacyPrincipalAdapter),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::OwnerSession, ..base }, Policy::OwnerSessionPolicyCompatible),
        ];
        for (facts, expected) in cases {
            assert_eq!(legacy_phone_history_policy(VerifiedReadRoute::PhoneHistoryGet, facts), expected);
        }
    }
}

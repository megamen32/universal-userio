//! Unactivated decision contract for one owner-only internal phone-history read.
//! Facts must come from the existing trusted principal/capability adapter, never
//! from HTTP fields, JSON, tokens themselves or caller assertions. This module
//! cannot construct AdmittedOwner, authenticate, grant access or open SQLite.
//! The Python public GET also accepts some personal/proxy/service credentials;
//! those require their actual legacy adapter and are deliberately NOT admitted
//! through this narrower owner-session boundary.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrincipalClass {
    Unauthenticated,
    InboundConnector,
    MeetingRecorder,
    MessengerAccountScoped,
    OwnerSession,
    PersonalReadOnly,
    OtherVerifiedPrincipal,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountScopeFact {
    VerifiedOwnerWide,
    AccountScoped,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapabilityFact {
    Enabled,
    Disabled,
    Unverified,
}

/// This type is internal, not deserializable and not a credential. The future
/// trusted runtime adapter remains responsible for establishing all of its facts
/// under the existing verified auth/capability implementations.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TrustedPhoneHistoryFacts<'a> {
    pub(crate) principal: PrincipalClass,
    pub(crate) verified_owner_id: Option<&'a str>,
    pub(crate) bound_admitted_owner_id: Option<&'a str>,
    pub(crate) account_scope: AccountScopeFact,
    pub(crate) read_capability: CapabilityFact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdmissionDenial {
    Unauthorized,
    InboundScopeDenied,
    MeetingRecordingScopeOnly,
    MessengerScopeOnly,
    ReadCapabilityDisabled,
    // These are internal refusals, not claimed legacy HTTP error strings.
    UnverifiedPrincipal,
    OwnerBindingMismatch,
    OwnerScopeUnverified,
    ReadCapabilityUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhoneHistoryAdmission {
    AdmitVerifiedOwner,
    Denied(AdmissionDenial),
    /// The existing public route may admit these through its own verified
    /// principal and read-only policies. Owner-only service is not that adapter.
    RequiresLegacyPrincipalAdapter,
}

/// Exact known route restrictions are retained. The owner-only positive case
/// requires verified admission facts and the same already-admitted owner.
/// A different conversation owner still produces a scoped absence in the store,
/// not a lookup outside that owner to determine whether it exists.
pub(crate) fn decide_phone_history(
    facts: TrustedPhoneHistoryFacts<'_>,
) -> PhoneHistoryAdmission {
    use AdmissionDenial as Deny;
    use PhoneHistoryAdmission as Decision;
    match facts.principal {
        PrincipalClass::Unauthenticated => return Decision::Denied(Deny::Unauthorized),
        PrincipalClass::InboundConnector => return Decision::Denied(Deny::InboundScopeDenied),
        PrincipalClass::MeetingRecorder => return Decision::Denied(Deny::MeetingRecordingScopeOnly),
        PrincipalClass::MessengerAccountScoped => return Decision::Denied(Deny::MessengerScopeOnly),
        PrincipalClass::Unverified => return Decision::Denied(Deny::UnverifiedPrincipal),
        PrincipalClass::OwnerSession | PrincipalClass::PersonalReadOnly
        | PrincipalClass::OtherVerifiedPrincipal => {}
    }
    let same_owner = matches!((facts.verified_owner_id, facts.bound_admitted_owner_id),
        (Some(verified), Some(bound)) if !verified.is_empty() && verified == bound);
    if !same_owner {
        return Decision::Denied(Deny::OwnerBindingMismatch);
    }
    if facts.account_scope != AccountScopeFact::VerifiedOwnerWide {
        return Decision::Denied(Deny::OwnerScopeUnverified);
    }
    match facts.read_capability {
        CapabilityFact::Disabled => return Decision::Denied(Deny::ReadCapabilityDisabled),
        CapabilityFact::Unverified => return Decision::Denied(Deny::ReadCapabilityUnverified),
        CapabilityFact::Enabled => {}
    }
    if facts.principal != PrincipalClass::OwnerSession {
        return Decision::RequiresLegacyPrincipalAdapter;
    }
    Decision::AdmitVerifiedOwner
}

/// Pure callback guard for internal composition tests, not a production
/// implementation of the actual authentication/admission interface. Refusal
/// (including an unimplemented legacy adapter) never invokes the callback.
pub(crate) fn with_verified_owner<T>(
    facts: TrustedPhoneHistoryFacts<'_>,
    read: impl FnOnce() -> T,
) -> Result<T, PhoneHistoryAdmission> {
    match decide_phone_history(facts) {
        PhoneHistoryAdmission::AdmitVerifiedOwner => Ok(read()),
        decision => Err(decision),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn owner() -> TrustedPhoneHistoryFacts<'static> {
        TrustedPhoneHistoryFacts {
            principal: PrincipalClass::OwnerSession,
            verified_owner_id: Some("fixture-owner-a"),
            bound_admitted_owner_id: Some("fixture-owner-a"),
            account_scope: AccountScopeFact::VerifiedOwnerWide,
            read_capability: CapabilityFact::Enabled,
        }
    }

    #[test]
    fn exact_verified_owner_can_reach_only_the_admitted_boundary() {
        let calls = Cell::new(0);
        let result = with_verified_owner(owner(), || { calls.set(calls.get() + 1); 7 });
        assert_eq!(result, Ok(7));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn legacy_restricted_classes_and_missing_facts_never_invoke_read() {
        use AdmissionDenial as Deny;
        use PhoneHistoryAdmission as Decision;
        let cases = [
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::Unauthenticated, ..owner() }, Decision::Denied(Deny::Unauthorized)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::InboundConnector, ..owner() }, Decision::Denied(Deny::InboundScopeDenied)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::MeetingRecorder, ..owner() }, Decision::Denied(Deny::MeetingRecordingScopeOnly)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::MessengerAccountScoped, account_scope: AccountScopeFact::AccountScoped, ..owner() }, Decision::Denied(Deny::MessengerScopeOnly)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::Unverified, ..owner() }, Decision::Denied(Deny::UnverifiedPrincipal)),
            (TrustedPhoneHistoryFacts { bound_admitted_owner_id: Some("fixture-owner-b"), ..owner() }, Decision::Denied(Deny::OwnerBindingMismatch)),
            (TrustedPhoneHistoryFacts { verified_owner_id: None, ..owner() }, Decision::Denied(Deny::OwnerBindingMismatch)),
            (TrustedPhoneHistoryFacts { account_scope: AccountScopeFact::Unverified, ..owner() }, Decision::Denied(Deny::OwnerScopeUnverified)),
            (TrustedPhoneHistoryFacts { account_scope: AccountScopeFact::AccountScoped, ..owner() }, Decision::Denied(Deny::OwnerScopeUnverified)),
            (TrustedPhoneHistoryFacts { read_capability: CapabilityFact::Disabled, ..owner() }, Decision::Denied(Deny::ReadCapabilityDisabled)),
            (TrustedPhoneHistoryFacts { read_capability: CapabilityFact::Unverified, ..owner() }, Decision::Denied(Deny::ReadCapabilityUnverified)),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::PersonalReadOnly, ..owner() }, Decision::RequiresLegacyPrincipalAdapter),
            (TrustedPhoneHistoryFacts { principal: PrincipalClass::OtherVerifiedPrincipal, ..owner() }, Decision::RequiresLegacyPrincipalAdapter),
        ];
        for (facts, expected) in cases {
            assert_eq!(decide_phone_history(facts), expected);
            let result: Result<(), PhoneHistoryAdmission> = with_verified_owner(facts, || panic!("denied read must not execute"));
            assert_eq!(result, Err(expected));
        }
    }
}

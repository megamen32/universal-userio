//! Private pure legacy ordinary GET refusal application envelope.
//! Inputs are independently observed outcomes from existing ordered gates,
//! never a header, credential, supplied principal, or permission assertion.
//! Non-refusal is NOT admission. Special routes that return between early
//! and late gates (MCP, browser, questions, etc.) are not represented here.
//! The HTTP transport itself still owns Server/Date and socket serialization.

use super::{OwnerGetReply, VerifiedOuterRefusal, VerifiedReadDecision};

#[derive(Clone, Copy)]
enum GateObservation {
    NoRefusal,
    Refused,
    Unavailable,
}

#[derive(Clone, Copy)]
enum CookieObservation {
    KnownAbsent,
    PendingOrUnavailable,
}

/// Private report for one exact ordinary owner GET path at its existing
/// boundary. No production constructor; later adapters must supply actual
/// independent facts rather than infer them from request fields.
pub(crate) struct OrdinaryGetObservations<'r> {
    raw_target: &'r str,
    ordinary_get: bool,
    inbound: GateObservation,
    meeting_scope: GateObservation,
    messenger_scope: GateObservation,
    principal: GateObservation,
    read_only: GateObservation,
    auto_cookie: CookieObservation,
}

impl<'r> OrdinaryGetObservations<'r> {
    #[cfg(test)]
    pub(crate) fn fictional_complete(raw_target: &'r str) -> Self {
        Self {
            raw_target,
            ordinary_get: true,
            inbound: GateObservation::NoRefusal,
            meeting_scope: GateObservation::NoRefusal,
            messenger_scope: GateObservation::NoRefusal,
            principal: GateObservation::NoRefusal,
            read_only: GateObservation::NoRefusal,
            auto_cookie: CookieObservation::KnownAbsent,
        }
    }

    #[cfg(test)]
    pub(crate) fn fictional_principal_refusal(raw_target: &'r str) -> Self {
        let mut result = Self::fictional_complete(raw_target);
        result.principal = GateObservation::Refused;
        result
    }

    pub(crate) fn complete_without_refusal(&self, raw_target: &str) -> bool {
        self.raw_target == raw_target
            && matches!(self.auto_cookie, CookieObservation::KnownAbsent)
            && matches!(project(self), Projection::NoRefusalObserved)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RefusalEnvelope {
    status: u16,
    content_type: &'static str,
    content_length: usize,
    body: String,
    cache_control: Option<&'static str>,
}

impl RefusalEnvelope {
    pub(crate) fn into_application_parts(
        self,
    ) -> (u16, &'static str, usize, String, Option<&'static str>) {
        (
            self.status,
            self.content_type,
            self.content_length,
            self.body,
            self.cache_control,
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Projection {
    Refused(RefusalEnvelope),
    Unavailable,
    NoRefusalObserved,
}

fn project(report: &OrdinaryGetObservations<'_>) -> Projection {
    project_expected(report, None)
}

fn project_expected(
    report: &OrdinaryGetObservations<'_>,
    expected: Option<VerifiedOuterRefusal>,
) -> Projection {
    if !report.ordinary_get {
        return Projection::Unavailable;
    }
    // Existing ordinary do_GET order: ingress restriction, meeting
    // restriction, messenger restriction, final principal, read-only path.
    // Unknown earlier evidence never falls through to a later reason.
    for (observed, reason) in [
        (report.inbound, VerifiedOuterRefusal::InboundScope),
        (
            report.meeting_scope,
            VerifiedOuterRefusal::MeetingRecorderScope,
        ),
        (report.messenger_scope, VerifiedOuterRefusal::MessengerScope),
        (report.principal, VerifiedOuterRefusal::Unauthorized),
        (report.read_only, VerifiedOuterRefusal::ReadOnlyToken),
    ] {
        match observed {
            GateObservation::NoRefusal => {}
            GateObservation::Unavailable => return Projection::Unavailable,
            GateObservation::Refused => {
                if expected.is_some_and(|expected| expected != reason) {
                    return Projection::Unavailable;
                }
                // Legacy _reply may append an already prepared auto-account
                // cookie. This projection never constructs, reads, removes
                // or exposes such a cookie; its exact no-cookie envelope is
                // available only when that effect is independently absent.
                if !matches!(report.auto_cookie, CookieObservation::KnownAbsent) {
                    return Projection::Unavailable;
                }
                let OwnerGetReply::Handled { status, body } = reason.reply() else {
                    return Projection::Unavailable;
                };
                let Some(error) = body.get("error").and_then(|v| v.as_str()) else {
                    return Projection::Unavailable;
                };
                let Ok(encoded_error) = serde_json::to_string(error) else {
                    return Projection::Unavailable;
                };
                // Fixed ASCII legacy errors, Python json.dumps separator
                // spacing retained for exact Content-Length.
                let body = format!("{{\"error\": {encoded_error}}}");
                return Projection::Refused(RefusalEnvelope {
                    status,
                    content_type: "application/json; charset=utf-8",
                    content_length: body.len(),
                    body,
                    // The five legacy calls supply no optional headers.
                    cache_control: None,
                });
            }
        }
    }
    if expected.is_some() {
        Projection::Unavailable
    } else {
        Projection::NoRefusalObserved
    }
}

/// A refusal envelope is supplemental transport metadata for an existing,
/// already verified negative decision, never an alternate admission result.
pub(crate) fn project_verified(
    raw_target: &str,
    decision: &VerifiedReadDecision<'_, '_>,
    report: &OrdinaryGetObservations<'_>,
) -> Projection {
    if report.raw_target != raw_target {
        return Projection::Unavailable;
    }
    match decision {
        VerifiedReadDecision::Refused(reason) => project_expected(report, Some(*reason)),
        // No envelope for unsupported, unavailable or non-refused decisions.
        _ => Projection::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GateObservation::*;

    fn report() -> OrdinaryGetObservations<'static> {
        OrdinaryGetObservations {
            raw_target: "/v1/accounts",
            ordinary_get: true,
            inbound: NoRefusal,
            meeting_scope: NoRefusal,
            messenger_scope: NoRefusal,
            principal: NoRefusal,
            read_only: NoRefusal,
            auto_cookie: CookieObservation::KnownAbsent,
        }
    }

    fn envelope(status: u16, error: &str) -> Projection {
        let body = format!("{{\"error\": \"{error}\"}}");
        Projection::Refused(RefusalEnvelope {
            status,
            content_type: "application/json; charset=utf-8",
            content_length: body.len(),
            body,
            cache_control: None,
        })
    }

    #[test]
    fn exact_order_even_if_later_refusals_also_observed() {
        let mut observed = report();
        observed.inbound = Refused;
        observed.meeting_scope = Refused;
        observed.messenger_scope = Refused;
        observed.principal = Refused;
        observed.read_only = Refused;
        assert_eq!(project(&observed), envelope(403, "inbound_scope_denied"));
        observed.inbound = NoRefusal;
        assert_eq!(
            project(&observed),
            envelope(403, "meeting_recording_scope_only")
        );
        observed.meeting_scope = NoRefusal;
        assert_eq!(project(&observed), envelope(403, "messenger_scope_only"));
        observed.messenger_scope = NoRefusal;
        assert_eq!(project(&observed), envelope(401, "unauthorized"));
        observed.principal = NoRefusal;
        assert_eq!(project(&observed), envelope(403, "read_only_token"));
        observed.read_only = NoRefusal;
        assert_eq!(project(&observed), Projection::NoRefusalObserved);
    }

    #[test]
    fn incomplete_or_wrong_route_and_pending_cookie_never_emit_envelope() {
        let mut observed = report();
        observed.inbound = Unavailable;
        observed.read_only = Refused;
        assert_eq!(project(&observed), Projection::Unavailable);
        observed.inbound = Refused;
        observed.auto_cookie = CookieObservation::PendingOrUnavailable;
        assert_eq!(project(&observed), Projection::Unavailable);
        observed.auto_cookie = CookieObservation::KnownAbsent;
        observed.ordinary_get = false;
        assert_eq!(project(&observed), Projection::Unavailable);
    }
    #[test]
    fn complete_positive_observation_requires_same_target_and_no_cookie_effect() {
        let mut observed = report();
        assert!(observed.complete_without_refusal("/v1/accounts"));
        assert!(!observed.complete_without_refusal("/v1/accounts?x=1"));
        observed.auto_cookie = CookieObservation::PendingOrUnavailable;
        assert!(!observed.complete_without_refusal("/v1/accounts"));
        observed.auto_cookie = CookieObservation::KnownAbsent;
        observed.inbound = Unavailable;
        assert!(!observed.complete_without_refusal("/v1/accounts"));
        observed.inbound = NoRefusal;
        observed.principal = Refused;
        assert!(!observed.complete_without_refusal("/v1/accounts"));
        observed.principal = NoRefusal;
        observed.ordinary_get = false;
        assert!(!observed.complete_without_refusal("/v1/accounts"));
    }

    #[test]
    fn verified_raw_boundary_requires_same_target_reason_and_complete_observation() {
        use crate::verified_raw_read::VerifiedRawReadFact;
        let mut observed = report();
        observed.principal = Refused;
        fn project_bound(
            method: &'static str,
            bound: &'static str,
            received: &'static str,
            decision: VerifiedReadDecision<'static, 'static>,
            report: &OrdinaryGetObservations<'_>,
        ) -> Projection {
            VerifiedRawReadFact::from_existing_authority(method, bound, decision)
                .project_outer_refusal_envelope("GET", received, report)
        }
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                &observed
            ),
            envelope(401, "unauthorized")
        );
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::ReadOnlyToken),
                &observed
            ),
            Projection::Unavailable
        );
        assert_eq!(
            project_bound(
                "POST",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                &observed
            ),
            Projection::Unavailable
        );
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts?x=1",
                "/v1/accounts?x=1",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                &observed
            ),
            Projection::Unavailable
        );
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts?x=1",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                &observed
            ),
            Projection::Unavailable
        );
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::UnsupportedLegacy,
                &observed
            ),
            Projection::Unavailable
        );
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::Unavailable,
                &observed
            ),
            Projection::Unavailable
        );
        observed.principal = NoRefusal;
        assert_eq!(
            project_bound(
                "GET",
                "/v1/accounts",
                "/v1/accounts",
                VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
                &observed
            ),
            Projection::Unavailable
        );
    }
}

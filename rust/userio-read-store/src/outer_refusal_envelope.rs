//! Private pure legacy ordinary GET refusal application envelope.
//! Inputs are independently observed outcomes from existing ordered gates,
//! never a header, credential, supplied principal, or permission assertion.
//! Non-refusal is NOT admission. Special routes that return between early
//! and late gates (MCP, browser, questions, etc.) are not represented here.
//! The HTTP transport itself still owns Server/Date and socket serialization.

use super::{OwnerGetReply, VerifiedOuterRefusal};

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
struct OrdinaryGetObservations {
    ordinary_get: bool,
    inbound: GateObservation,
    meeting_scope: GateObservation,
    messenger_scope: GateObservation,
    principal: GateObservation,
    read_only: GateObservation,
    auto_cookie: CookieObservation,
}

#[derive(Debug, PartialEq, Eq)]
struct RefusalEnvelope {
    status: u16,
    content_type: &'static str,
    content_length: usize,
    body: String,
    cache_control: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
enum Projection {
    Refused(RefusalEnvelope),
    Unavailable,
    NoRefusalObserved,
}

fn project(report: &OrdinaryGetObservations) -> Projection {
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
    Projection::NoRefusalObserved
}

#[cfg(test)]
mod tests {
    use super::*;
    use GateObservation::*;

    fn report() -> OrdinaryGetObservations {
        OrdinaryGetObservations {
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
}

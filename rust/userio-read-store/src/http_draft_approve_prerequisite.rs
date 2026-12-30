//! Test-only legacy HTTP draft approval preflight. Existing HTTP approval
//! has no body/snapshot/confirm arguments; it is NOT the MCP snapshot
//! route. No actual approval, send, claim, receipt, auth or public route.
use crate::AdmittedOwner;
use serde_json::{json, Value};

enum ExistingAdmission<'a> {
    DirectOwner(&'a AdmittedOwner<'a>),
    // Existing outer gates, observed before handling; no credential lookup.
    InboundDenied,
    MeetingDenied,
    MessengerDenied,
    ReadOnlyDenied,
    Unauthorized,
    // Legacy may accept proxy/service origins. No trusted native binding
    // for this operation is asserted here.
    UnsupportedOrigin,
}
struct VerifiedHttpApprove<'a> {
    method: &'a str,
    raw_target: &'a str,
    // Existing urlparse().path result from exact raw target, not caller JSON.
    parsed_path: &'a str,
    admission: ExistingAdmission<'a>,
    send_policy: Option<bool>,
}
struct ObservedDraft<'a> {
    request: &'a VerifiedHttpApprove<'a>,
    owner: &'a str,
    id: &'a str,
    status: &'a str,
}
#[derive(Debug, PartialEq)]
enum Decision {
    Rejected(u16, Value),
    OwnedDraftReadRequired { raw_id: String },
    ExistingClaimReadPrerequisite,
    Unavailable,
    WrongRoute,
}
fn error(status: u16, message: &str) -> Decision {
    Decision::Rejected(status, json!({"error":message}))
}
fn delivery(message: &str, code: &str) -> Decision {
    Decision::Rejected(
        409,
        json!({"error":message,"code":code,"retry_allowed":false}),
    )
}
fn decide(request: &VerifiedHttpApprove<'_>, draft: Option<&ObservedDraft<'_>>) -> Decision {
    if request.method != "POST"
        || request.raw_target.is_empty()
        || !request.parsed_path.starts_with("/v1/drafts/")
        || !request.parsed_path.ends_with("/approve")
    {
        return Decision::WrongRoute;
    }
    let owner = match &request.admission {
        ExistingAdmission::DirectOwner(owner) => *owner,
        ExistingAdmission::InboundDenied => return error(403, "inbound_scope_denied"),
        ExistingAdmission::MeetingDenied => return error(403, "meeting_recording_scope_only"),
        ExistingAdmission::MessengerDenied => return error(403, "messenger_scope_only"),
        ExistingAdmission::ReadOnlyDenied => return error(403, "read_only_token"),
        ExistingAdmission::Unauthorized => return error(401, "unauthorized"),
        ExistingAdmission::UnsupportedOrigin => return Decision::Unavailable,
    };
    // Sequential removeprefix/removesuffix matches Python, even where
    // the suffix overlaps the prefix. No URL unquote or body read.
    let remainder = request.parsed_path.strip_prefix("/v1/drafts/").unwrap();
    let raw_id = remainder
        .strip_suffix("/approve")
        .unwrap_or(remainder)
        .trim_matches('/');
    match request.send_policy {
        Some(true) => {}
        Some(false) => {
            return delivery(
                "outbound delivery is disabled by user policy",
                "delivery_unavailable",
            )
        }
        None => return Decision::Unavailable,
    }
    let Some(row) = draft else {
        return Decision::OwnedDraftReadRequired {
            raw_id: raw_id.to_owned(),
        };
    };
    if !std::ptr::eq(row.request, request) || row.owner != owner.user_id() || row.id != raw_id {
        return Decision::Unavailable;
    }
    if matches!(row.status, "sending" | "delivery_unknown") {
        return delivery(
            "Результат отправки неизвестен. Повтор заблокирован.",
            "delivery_outcome_unknown",
        );
    }
    // Approved, proposed, rejected/expired and other statuses all enter
    // existing claim's expiry/current-row read in legacy. Do not invent
    // an HTTP 202 success or claim that a snapshot was reviewed.
    Decision::ExistingClaimReadPrerequisite
}

#[test]
fn raw_target_exact_owner_policy_order_and_no_approval() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let mut request = VerifiedHttpApprove {
        method: "POST",
        raw_target: "/v1/drafts//a%2Fb/approve?q=1",
        parsed_path: "/v1/drafts//a%2Fb/approve",
        admission: ExistingAdmission::ReadOnlyDenied,
        send_policy: Some(false),
    };
    assert_eq!(decide(&request, None), error(403, "read_only_token"));
    request.admission = ExistingAdmission::DirectOwner(&owner);
    assert_eq!(
        decide(&request, None),
        delivery(
            "outbound delivery is disabled by user policy",
            "delivery_unavailable"
        )
    );
    request.send_policy = Some(true);
    assert_eq!(
        decide(&request, None),
        Decision::OwnedDraftReadRequired {
            raw_id: "a%2Fb".into()
        }
    );
    let mut row = ObservedDraft {
        request: &request,
        owner: "foreign",
        id: "a%2Fb",
        status: "approved",
    };
    assert_eq!(decide(&request, Some(&row)), Decision::Unavailable);
    row.owner = "fictional-owner";
    assert_eq!(
        decide(&request, Some(&row)),
        Decision::ExistingClaimReadPrerequisite
    );
    row.status = "delivery_unknown";
    assert_eq!(
        decide(&request, Some(&row)),
        delivery(
            "Результат отправки неизвестен. Повтор заблокирован.",
            "delivery_outcome_unknown"
        )
    );
}
#[test]
fn overlap_empty_and_unsupported_origins_do_not_grant() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let mut request = VerifiedHttpApprove {
        method: "POST",
        raw_target: "/v1/drafts/approve",
        parsed_path: "/v1/drafts/approve",
        admission: ExistingAdmission::DirectOwner(&owner),
        send_policy: Some(true),
    };
    assert_eq!(
        decide(&request, None),
        Decision::OwnedDraftReadRequired {
            raw_id: "approve".into()
        }
    );
    request.raw_target = "/v1/drafts//approve";
    request.parsed_path = "/v1/drafts//approve";
    assert_eq!(
        decide(&request, None),
        Decision::OwnedDraftReadRequired { raw_id: "".into() }
    );
    request.admission = ExistingAdmission::UnsupportedOrigin;
    assert_eq!(decide(&request, None), Decision::Unavailable);
}

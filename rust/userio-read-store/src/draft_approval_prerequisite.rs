//! Test-only explicit MCP approval preflight. It neither approves nor claims,
//! writes, sends, constructs an authority, retries or returns delivery success.
use crate::AdmittedOwner;
use serde_json::{json, Value};

struct VerifiedApproval<'a> {
    owner: &'a AdmittedOwner<'a>,
    tool: &'a str,
    arguments: &'a Value,
    scope_admitted: bool,
    capability_enabled: bool,
    policy_enabled: bool,
}
struct OwnedDraft<'a> {
    request: &'a VerifiedApproval<'a>,
    owner: &'a str,
    id: &'a str,
    status: &'a str,
    // Observed current mode is never a substitute for explicit confirmation.
    response_mode: &'a str,
    service_policy_enabled: Option<bool>,
}
struct ClaimObservation<'a> {
    owned: &'a OwnedDraft<'a>,
    owner: &'a str,
    id: &'a str,
    status: &'a str,
    expiry_completed: bool,
    body: &'a str,
    chat: &'a str,
    attachments: &'a [String],
    schedule_absent: bool,
    coordination: Option<bool>,
    generation: u64,
}
#[derive(Debug, PartialEq)]
enum Decision {
    Rejected(Value),
    ServiceRefused {
        error: &'static str,
        code: Option<&'static str>,
        retry_allowed: bool,
    },
    OwnedDraftRequired,
    ClaimSnapshotRequired,
    ClaimRefusalRequiresFreshStatus {
        error: &'static str,
    },
    ClaimCommitRequired {
        expected_generation: u64,
    },
    ApprovedReplayRequiresCommittedRead,
    Unavailable,
}
fn rejection(error: &str) -> Decision {
    Decision::Rejected(json!({"ok":false,"error":error}))
}
fn service_refusal(error: &'static str) -> Decision {
    Decision::ServiceRefused {
        error,
        code: None,
        retry_allowed: false,
    }
}
fn unknown() -> Decision {
    Decision::ServiceRefused {
        error: "Результат отправки неизвестен. Повтор заблокирован.",
        code: Some("delivery_outcome_unknown"),
        retry_allowed: false,
    }
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
}
fn decision(
    request: &VerifiedApproval<'_>,
    owned: Option<&OwnedDraft<'_>>,
    claim: Option<&ClaimObservation<'_>>,
) -> Decision {
    if request.tool != "userio.messages.send" || !request.scope_admitted {
        return Decision::Unavailable;
    }
    if !request.capability_enabled {
        return rejection("send_capability_disabled");
    }
    if !request.policy_enabled {
        return rejection("outbound_delivery_disabled");
    }
    let Some(arguments) = request.arguments.as_object() else {
        return Decision::Unavailable;
    };
    if arguments.contains_key("schedule_date") || arguments.contains_key("media") {
        return rejection("use_messages_prepare_and_schedule");
    }
    if arguments.get("confirm") != Some(&Value::Bool(true)) {
        return rejection("exact_confirmation_required");
    }
    let Some(id) = arguments
        .get("draft_id")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| !s.is_empty())
    else {
        return service_refusal("draft_id is required");
    };
    let Some(owned) = owned else {
        return Decision::OwnedDraftRequired;
    };
    // Ownership before any snapshot diagnostics. No disclosure of other
    // owners' draft existence, status or fields.
    if !std::ptr::eq(request, owned.request)
        || owned.owner != request.owner.user_id()
        || owned.id != id
    {
        return Decision::Unavailable;
    }
    let snapshot = match (
        arguments.get("expected_text"),
        arguments.get("expected_chat_id"),
        arguments.get("expected_attachments"),
    ) {
        (Some(Value::String(body)), Some(Value::String(chat)), Some(Value::Array(attachments)))
            if attachments.iter().all(Value::is_string) =>
        {
            (body, chat, attachments)
        }
        _ => {
            return Decision::Rejected(
                json!({"ok":false,"error":"complete_draft_snapshot_required",
           "detail":"expected_text, expected_chat_id and expected_attachments are all required"}),
            )
        }
    };
    // Existing explicit route is independent of observed auto/manual mode.
    // Unknown observation is unavailable, rather than a default approval.
    if owned.response_mode.is_empty() {
        return Decision::Unavailable;
    }
    match owned.service_policy_enabled {
        Some(true) => {}
        Some(false) => {
            return Decision::ServiceRefused {
                error: "outbound delivery is disabled by user policy",
                code: Some("delivery_unavailable"),
                retry_allowed: false,
            }
        }
        None => return Decision::Unavailable,
    }

    if matches!(owned.status, "sending" | "delivery_unknown") {
        return unknown();
    }
    let Some(claim) = claim else {
        return Decision::ClaimSnapshotRequired;
    };
    if !std::ptr::eq(owned, claim.owned)
        || claim.owner != owned.owner
        || claim.id != owned.id
        || !claim.expiry_completed
    {
        return Decision::Unavailable;
    }
    // A changed claim state is never retried. The service rechecks uncertain
    // state after a failed claim; refuse other unknown/superseded outcomes.
    if matches!(claim.status, "sending" | "delivery_unknown") {
        return unknown();
    }
    if snapshot.0 != claim.body
        || snapshot.1 != claim.chat
        || snapshot
            .2
            .iter()
            .map(Value::as_str)
            .ne(claim.attachments.iter().map(|s| Some(s.as_str())))
    {
        return Decision::ClaimRefusalRequiresFreshStatus {
            error: "draft_snapshot_conflict",
        };
    }
    if claim.status == "approved" {
        return if claim.schedule_absent {
            Decision::ApprovedReplayRequiresCommittedRead
        } else {
            Decision::ClaimRefusalRequiresFreshStatus {
                error: "schedule_conflict",
            }
        };
    }
    if claim.status != "proposed" {
        return Decision::ClaimRefusalRequiresFreshStatus {
            error: "draft is not approvable",
        };
    }
    match claim.coordination {
        Some(true) => service_refusal("question_requires_original_fenced_messenger_action"),
        Some(false) => Decision::ClaimCommitRequired {
            expected_generation: claim.generation,
        },
        None => Decision::Unavailable,
    }
}

#[test]
fn explicit_confirmation_owner_snapshot_state_and_no_success() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let mut args = json!({"draft_id":"draft","confirm":true,"expected_text":"reviewed","expected_chat_id":"chat","expected_attachments":[]});
    let request = VerifiedApproval {
        owner: &owner,
        tool: "userio.messages.send",
        arguments: &args,
        scope_admitted: true,
        capability_enabled: true,
        policy_enabled: true,
    };
    assert_eq!(decision(&request, None, None), Decision::OwnedDraftRequired);
    let owned = OwnedDraft {
        request: &request,
        owner: "fictional-owner",
        id: "draft",
        status: "proposed",
        response_mode: "auto_send",
        service_policy_enabled: Some(true),
    };
    assert_eq!(
        decision(&request, Some(&owned), None),
        Decision::ClaimSnapshotRequired
    );
    let mut claim = ClaimObservation {
        owned: &owned,
        owner: "fictional-owner",
        id: "draft",
        status: "proposed",
        expiry_completed: false,
        body: "reviewed",
        chat: "chat",
        attachments: &[],
        schedule_absent: true,
        coordination: Some(false),
        generation: 3,
    };
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        Decision::Unavailable
    );
    claim.expiry_completed = true;
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        Decision::ClaimCommitRequired {
            expected_generation: 3
        }
    );
    claim.coordination = Some(true);
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        service_refusal("question_requires_original_fenced_messenger_action")
    );
    claim.status = "approved";
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        Decision::ApprovedReplayRequiresCommittedRead
    );
    claim.schedule_absent = false;
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        Decision::ClaimRefusalRequiresFreshStatus {
            error: "schedule_conflict"
        }
    );
    claim.status = "delivery_unknown";
    assert_eq!(decision(&request, Some(&owned), Some(&claim)), unknown());
    claim.status = "proposed";
    claim.body = "changed";
    assert_eq!(
        decision(&request, Some(&owned), Some(&claim)),
        Decision::ClaimRefusalRequiresFreshStatus {
            error: "draft_snapshot_conflict"
        }
    );
    args["confirm"] = json!(false);
    let request = VerifiedApproval {
        owner: &owner,
        tool: "userio.messages.send",
        arguments: &args,
        scope_admitted: true,
        capability_enabled: true,
        policy_enabled: true,
    };
    assert_eq!(
        decision(&request, None, None),
        rejection("exact_confirmation_required")
    );
}

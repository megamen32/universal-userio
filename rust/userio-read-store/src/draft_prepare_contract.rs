//! Test-only contract for existing-conversation text draft preparation.
//! No route activation, credential or account lookup, send, notification, or
//! persistence. A successful response requires a same-plan observed commit.
use crate::AdmittedOwner;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct VerifiedPrepare<'a> {
    owner: &'a AdmittedOwner<'a>,
    method: &'a str,
    path: &'a str,
    send_enabled: bool,
    unrestricted: bool,
    body: &'a Value,
}
struct ConversationObservation<'a> {
    request: &'a VerifiedPrepare<'a>,
    raw_id: &'a str,
    canonical_id: &'a str,
    account: &'a str,
    channel: &'a str,
    enabled: bool,
    reply_capable: bool,
}
struct Plan<'a> {
    request: &'a VerifiedPrepare<'a>,
    id: String,
    conversation: &'a str,
    account: &'a str,
    channel: &'a str,
    body: String,
}
#[derive(Debug, PartialEq)]
enum Refusal {
    WrongRoute,
    Forbidden,
    Invalid(&'static str),
    Unavailable,
}

fn prepare<'a>(
    request: &'a VerifiedPrepare<'a>,
    observation: Option<&'a ConversationObservation<'a>>,
) -> Result<Plan<'a>, Refusal> {
    if request.method != "POST" || request.path != "/v1/messages/prepare" {
        return Err(Refusal::WrongRoute);
    }
    if !request.unrestricted || !request.send_enabled {
        return Err(Refusal::Forbidden);
    }
    let body = request.body.as_object().ok_or(Refusal::Unavailable)?;
    if body.keys().any(|key| {
        !matches!(
            key.as_str(),
            "conversation_id" | "account_ref" | "identifier" | "text" | "reply_to" | "request_id"
        )
    }) {
        return Err(Refusal::Invalid("unknown_prepare_field"));
    }
    // Supported subset only: exact string or absent fields. Unsupported
    // coercion, identifier resolution and nonempty reply anchoring require
    // separate legacy parity/effect; never silently drop them.
    let string = |key| match body.get(key) {
        None => Ok(""),
        Some(Value::String(s)) => Ok(s.as_str()),
        _ => Err(Refusal::Unavailable),
    };
    let text = string("text")?
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{001c}'..='\u{001f}'));
    if text.is_empty() {
        return Err(Refusal::Invalid("contact_message_required"));
    }
    let request_id = string("request_id")?;
    if !(16..=80).contains(&request_id.len())
        || !request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Refusal::Invalid("request_id_required"));
    }
    let raw = string("conversation_id")?;
    let identifier = string("identifier")?;
    let account = string("account_ref")?;
    if raw.is_empty() == identifier.is_empty() || (!identifier.is_empty() && account.is_empty()) {
        return Err(Refusal::Invalid(
            "provide_conversation_id_or_account_and_identifier",
        ));
    }
    if !identifier.is_empty() || body.get("reply_to").is_some_and(|v| !v.is_null()) {
        return Err(Refusal::Unavailable);
    }
    let o = observation.ok_or(Refusal::Unavailable)?;
    if !std::ptr::eq(o.request, request) || o.raw_id != raw || o.canonical_id.is_empty() {
        return Err(Refusal::Unavailable);
    }
    if o.account.trim().is_empty() {
        return Err(Refusal::Invalid("contact_account_required"));
    }
    if !o.enabled {
        return Err(Refusal::Invalid("contact_account_disabled"));
    }
    if !o.reply_capable {
        return Err(Refusal::Invalid("contact_account_not_reply_capable"));
    }
    if !account.is_empty() && account != o.account {
        return Err(Refusal::Invalid("contact_account_conflict"));
    }
    let hash = Sha256::digest(format!("{}:{}", request.owner.user_id(), request_id).as_bytes());
    Ok(Plan {
        request,
        id: format!("draft_web_{hash:x}"),
        conversation: o.canonical_id,
        account: o.account,
        channel: o.channel,
        body: text.to_owned(),
    })
}

// A fake receipt, not a writing API. All fields are private to the test
// module. A same-plan observed committed row is mandatory, including retry.
struct ObservedDraft<'a> {
    plan: &'a Plan<'a>,
    owner: &'a str,
    id: &'a str,
    conversation: &'a str,
    body: &'a str,
    status: &'a str,
    committed: bool,
    empty_attachments_entities_receipt: bool,
}
fn response(plan: &Plan<'_>, row: &ObservedDraft<'_>) -> Result<(u16, Value), Refusal> {
    if !std::ptr::eq(plan, row.plan)
        || row.owner != plan.request.owner.user_id()
        || row.id != plan.id
        || row.conversation != plan.conversation
        || !row.committed
        || !row.empty_attachments_entities_receipt
        || row.status != "proposed"
    {
        return Err(Refusal::Unavailable);
    }
    if row.body != plan.body {
        return Err(Refusal::Invalid(
            "Этот запрос уже относится к другому сообщению",
        ));
    }
    Ok((
        202,
        json!({
            "ok":true, "conversation_id": plan.conversation, "channel":plan.channel,
            "peer":null,"draft_id":plan.id,"body":plan.body,"status":"proposed",
            "expected_attachments":[],"reply_to":null,"entities":[],"approval_required":true,
            "sent":false,"delivery_status":"unknown","delivery_confirmed":false,"delivery_unconfirmed":false,
            "message_id":null,"idempotency_key":null,"sent_copy":{}
        }),
    ))
}

#[test]
fn same_plan_receipt_only_and_legacy_envelope() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let body = json!({"conversation_id":"alias", "text":"  fictional text \n", "request_id":"fictional-request"});
    let request = VerifiedPrepare {
        owner: &owner,
        method: "POST",
        path: "/v1/messages/prepare",
        send_enabled: true,
        unrestricted: true,
        body: &body,
    };
    let obs = ConversationObservation {
        request: &request,
        raw_id: "alias",
        canonical_id: "fixture-chat",
        account: "fixture-account",
        channel: "fixture",
        enabled: true,
        reply_capable: true,
    };
    let plan = prepare(&request, Some(&obs)).unwrap();
    let expected = include_str!("../tests/fixtures/draft_prepare_reference.json");
    let expected: Value = serde_json::from_str(expected).unwrap();
    let mut row = ObservedDraft {
        plan: &plan,
        owner: owner.user_id(),
        id: &plan.id,
        conversation: plan.conversation,
        body: &plan.body,
        status: "proposed",
        committed: false,
        empty_attachments_entities_receipt: true,
    };
    assert_eq!(response(&plan, &row), Err(Refusal::Unavailable));
    row.committed = true;
    assert_eq!(response(&plan, &row), Ok((202, expected)));
    row.owner = "foreign";
    assert_eq!(response(&plan, &row), Err(Refusal::Unavailable));
    row.owner = owner.user_id();
    row.body = "changed";
    assert!(matches!(response(&plan, &row), Err(Refusal::Invalid(_))));
}

#[test]
fn gate_and_validation_precede_observation() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let body = json!({"unknown":true});
    let mut request = VerifiedPrepare {
        owner: &owner,
        method: "POST",
        path: "/v1/messages/prepare",
        send_enabled: false,
        unrestricted: true,
        body: &body,
    };
    assert!(matches!(prepare(&request, None), Err(Refusal::Forbidden)));
    request.send_enabled = true;
    assert!(matches!(
        prepare(&request, None),
        Err(Refusal::Invalid("unknown_prepare_field"))
    ));
    request.path = "/v1/drafts";
    assert!(matches!(prepare(&request, None), Err(Refusal::WrongRoute)));
}

#[path = "draft_prepare_storage_fixture.rs"]
mod storage_fixture;

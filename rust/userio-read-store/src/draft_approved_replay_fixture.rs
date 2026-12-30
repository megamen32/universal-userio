//! Test-only historical approved replay metadata. Uses the existing pure
//! receipt presenter after a same-snapshot, exact committed read. Never
//! claims, approves, creates a receipt, sends or grants permission.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[derive(Clone, Copy)]
enum ApprovalPath {
    ExplicitMcp,
    LegacyHttp,
}
struct VerifiedReplay<'a> {
    owner: &'a AdmittedOwner<'a>,
    path: ApprovalPath,
    draft: &'a str,
    body: &'a str,
    conversation: &'a str,
    source: &'a str,
    route: &'a str,
    account: &'a str,
    peer: &'a str,
    admitted: bool,
    send_policy_enabled: bool,
    existing_approval_fact: bool,
    exact_empty_attachments_observed: bool,
}
struct ApprovedObservation<'a> {
    request: &'a VerifiedReplay<'a>,
    owner: &'a str,
    draft: &'a str,
    receipt: &'a str,
    generation: i64,
    approved_at: f64,
    committed_read: bool,
}
#[derive(Debug, PartialEq)]
enum ReplayMetadata {
    Mcp(Value),
    Http(u16, Value),
}
#[derive(Debug, PartialEq)]
enum Unavailable {
    MissingOrChanged,
    Storage,
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T, Unavailable> {
    r.map_err(|_| Unavailable::Storage)
}

struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../tests/fixtures/draft_approved_replay.sql"))?;
        Ok(Self { db })
    }
    fn read(
        &self,
        request: &VerifiedReplay<'_>,
        observed: &ApprovedObservation<'_>,
    ) -> Result<ReplayMetadata, Unavailable> {
        if !request.admitted
            || !request.send_policy_enabled
            || !request.existing_approval_fact
            || !request.exact_empty_attachments_observed
            || !std::ptr::eq(request, observed.request)
            || request.owner.user_id() != observed.owner
            || request.draft != observed.draft
            || !observed.committed_read
            || !observed.approved_at.is_finite()
            || observed.generation < 1
            || observed
                .receipt
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
                .is_empty()
        {
            return Err(Unavailable::MissingOrChanged);
        }
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |row| row.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::MissingOrChanged);
        }
        let tx = db(self.db.unchecked_transaction())?;
        // Never reads media bytes or provider credentials. Empty attachment
        // subset rechecked against all legacy draft attachment sources.
        let row:Option<(String,String,f64,i64)>=db(tx.query_row(
            "SELECT d.outbox_receipt,d.media_ids,d.approved_at,d.delivery_attempt_generation
             FROM drafts d JOIN conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
             WHERE d.user_id=? AND d.id=? AND d.conversation_id=? AND d.body=?
               AND d.status='approved' AND d.delivery_state='delivered' AND d.approved_at IS NOT NULL
               AND d.sending_at IS NULL AND d.schedule_date IS NULL
               AND c.source=? AND c.route_id=? AND c.account_ref=? AND c.peer_id=?
               AND NOT EXISTS(SELECT 1 FROM vk_web_files f WHERE f.user_id=d.user_id AND f.draft_id=d.id)
               AND NOT EXISTS(SELECT 1 FROM max_web_files f WHERE f.user_id=d.user_id AND f.draft_id=d.id)",
            params![request.owner.user_id(),request.draft,request.conversation,request.body,request.source,request.route,request.account,request.peer],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional())?;
        let Some((receipt, media, at, generation)) = row else {
            return Err(Unavailable::MissingOrChanged);
        };
        if receipt != observed.receipt
            || at != observed.approved_at
            || generation != observed.generation
            || serde_json::from_str::<Value>(&media).ok() != Some(json!([]))
            || receipt
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
                != receipt
            || receipt.starts_with("scheduled:")
        {
            return Err(Unavailable::MissingOrChanged);
        }
        // Only known narrow provider receipt shapes in this historical fixture.
        // Gmail's embedded account/draft must agree; opaque legacy Telegram
        // receipt never manufactures a provider ID.
        if receipt.starts_with("himalaya:") {
            let fields: Vec<_> = receipt.split(':').collect();
            if !request.source.starts_with("gmail:")
                || fields.get(1) != Some(&request.account)
                || fields.get(2) != Some(&request.draft)
                || fields.get(3).is_none_or(|v| v.is_empty())
            {
                return Err(Unavailable::MissingOrChanged);
            }
        } else if request.source != "telegram" {
            return Err(Unavailable::MissingOrChanged);
        }
        let result = match request.path {
            ApprovalPath::LegacyHttp => {
                ReplayMetadata::Http(202, json!({"id":request.draft,"status":"approved"}))
            }
            ApprovalPath::ExplicitMcp => {
                let core = execute_pure(
                    &json!({"version":1,"request_id":"fictional-replay","operation":"delivery.present_receipt","input":{"receipt":receipt}}),
                );
                if core["ok"] != true {
                    return Err(Unavailable::MissingOrChanged);
                }
                let fields = core["result"]
                    .as_object()
                    .ok_or(Unavailable::MissingOrChanged)?;
                let note = if fields.get("delivery_status").and_then(Value::as_str)
                    == Some("smtp_accepted")
                {
                    let copy = &fields["sent_copy"];
                    let mut note="The mail transport accepted the message; UserIO has no provider delivery confirmation, so this is not a confirmed delivery.".to_owned();
                    if copy["saved"] == "true" {
                        note.push_str(" A copy was saved to the Sent mailbox.");
                    } else {
                        let reason = copy["reason"]
                            .as_str()
                            .filter(|v| !v.is_empty())
                            .unwrap_or("unknown");
                        note.push_str(&format!(" No Sent copy was saved: {reason}."));
                    }
                    note
                } else {
                    "Sent through the Telegram account.".to_string()
                };
                let mut envelope = json!({"ok":true,"draft":{"id":request.draft,"conversation_id":request.conversation,
                    "body":request.body,"status":"approved","sent":true,"receipt":receipt},"receipt":receipt,
                    "retry_allowed":false,"channel":request.source,"delivery_note":note,"replay":true});
                envelope
                    .as_object_mut()
                    .ok_or(Unavailable::MissingOrChanged)?
                    .extend(fields.clone());
                ReplayMetadata::Mcp(envelope)
            }
        };
        db(tx.commit())?;
        Ok(result)
    }
}

#[test]
fn exact_committed_receipt_only_and_distinct_existing_metadata() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let mut request = VerifiedReplay {
        owner: &owner,
        path: ApprovalPath::ExplicitMcp,
        draft: "fixture-draft",
        body: "reviewed",
        conversation: "fixture-chat",
        source: "telegram",
        route: "fixture-route",
        account: "fixture-account",
        peer: "fixture-peer",
        admitted: true,
        send_policy_enabled: true,
        existing_approval_fact: true,
        exact_empty_attachments_observed: true,
    };
    let mut observed = ApprovedObservation {
        request: &request,
        owner: "fictional-owner",
        draft: "fixture-draft",
        receipt: "fixture-receipt",
        generation: 3,
        approved_at: 123.0,
        committed_read: false,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        fixture.read(&request, &observed),
        Err(Unavailable::MissingOrChanged)
    );
    observed.committed_read = true;
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/draft_approved_replay.json")).unwrap();
    assert_eq!(
        fixture.read(&request, &observed),
        Ok(ReplayMetadata::Mcp(expected["telegram"].clone()))
    );
    observed.receipt = "different";
    assert_eq!(
        fixture.read(&request, &observed),
        Err(Unavailable::MissingOrChanged)
    );
    drop(observed);
    request.path = ApprovalPath::LegacyHttp;
    let observed = ApprovedObservation {
        request: &request,
        owner: "fictional-owner",
        draft: "fixture-draft",
        receipt: "fixture-receipt",
        generation: 3,
        approved_at: 123.0,
        committed_read: true,
    };
    assert_eq!(
        fixture.read(&request, &observed),
        Ok(ReplayMetadata::Http(202, expected["http"].clone()))
    );
    assert!(fixture
        .db
        .execute("UPDATE drafts SET status='proposed'", [])
        .is_err());
}

#[test]
fn existing_mail_transport_acceptance_is_not_delivery_confirmation() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let request = VerifiedReplay {
        owner: &owner,
        path: ApprovalPath::ExplicitMcp,
        draft: "fixture-gmail-draft",
        body: "reviewed",
        conversation: "fixture-gmail-chat",
        source: "gmail:fixture-account",
        route: "fixture-route",
        account: "fixture-account",
        peer: "fixture-peer",
        admitted: true,
        send_policy_enabled: true,
        existing_approval_fact: true,
        exact_empty_attachments_observed: true,
    };
    let observed = ApprovedObservation {
        request: &request,
        owner: "fictional-owner",
        draft: "fixture-gmail-draft",
        receipt: "himalaya:fixture-account:fixture-gmail-draft:fixture-message:saved",
        generation: 3,
        approved_at: 123.0,
        committed_read: true,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/draft_approved_replay.json")).unwrap();
    assert_eq!(
        fixture.read(&request, &observed),
        Ok(ReplayMetadata::Mcp(expected["gmail"].clone()))
    );
    let changed = Fixture::new().unwrap();
    changed.db.execute_batch("UPDATE drafts SET status='delivery_unknown' WHERE id='fixture-gmail-draft'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        changed.read(&request, &observed),
        Err(Unavailable::MissingOrChanged)
    );
}

#[test]
fn accepted_historical_event_cannot_supply_a_current_replay_receipt() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let request = VerifiedReplay {
        owner: &owner,
        path: ApprovalPath::ExplicitMcp,
        draft: "fixture-draft",
        body: "reviewed",
        conversation: "fixture-chat",
        source: "telegram",
        route: "fixture-route",
        account: "fixture-account",
        peer: "fixture-peer",
        admitted: true,
        send_policy_enabled: true,
        existing_approval_fact: true,
        exact_empty_attachments_observed: true,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("CREATE TABLE draft_delivery_reconciliation_events(user_id TEXT,draft_id TEXT,resolution TEXT,evidence_json TEXT); INSERT INTO draft_delivery_reconciliation_events VALUES ('fictional-owner','fixture-draft','accepted','{\"receipt\":\"fixture-receipt\",\"operation_id\":\"fictional-old-operation\",\"generation\":3}'); UPDATE drafts SET status='delivery_unknown',outbox_receipt=NULL,delivery_state='unknown',delivery_attempt_generation=4 WHERE user_id='fictional-owner' AND id='fixture-draft'; PRAGMA query_only=ON;").unwrap();
    let mut observed = ApprovedObservation {
        request: &request,
        owner: "fictional-owner",
        draft: "fixture-draft",
        receipt: "fixture-receipt",
        generation: 3,
        approved_at: 123.0,
        committed_read: true,
    };
    assert_eq!(
        fixture.read(&request, &observed),
        Err(Unavailable::MissingOrChanged)
    );
    observed.generation = 4;
    assert_eq!(
        fixture.read(&request, &observed),
        Err(Unavailable::MissingOrChanged)
    );
}

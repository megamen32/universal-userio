//! Test-only conversation draft history fields, no provider/reconciliation,
//! receipt issuance, expiry effect, claim, retry or public route. The event
//! table has no operation/generation/receipt columns; history is not proof
//! that any event belongs to the current attempt.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

struct VerifiedDetail<'a> {
    owner: &'a AdmittedOwner<'a>,
    raw_conversation: &'a str,
    canonical: &'a str,
    account: &'a str,
    source: &'a str,
    peer: &'a str,
    admitted: bool,
}
struct ObservedDraft<'a> {
    detail: &'a VerifiedDetail<'a>,
    owner: &'a str,
    draft: &'a str,
    status: &'a str,
    generation: i64,
    receipt: &'a str,
    expiry_completed: bool,
}
#[derive(Debug, PartialEq)]
enum Unavailable {
    MissingOrChanged,
    InvalidEvidence,
    Storage,
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T, Unavailable> {
    r.map_err(|_| Unavailable::Storage)
}
fn evidence(raw: &str) -> Result<Value, Unavailable> {
    serde_json::from_str(if raw.is_empty() { "{}" } else { raw })
        .map_err(|_| Unavailable::InvalidEvidence)
}
fn project(
    tx: &Connection,
    detail: &VerifiedDetail<'_>,
    draft: &ObservedDraft<'_>,
) -> Result<Value, Unavailable> {
    if !detail.admitted
        || !draft.expiry_completed
        || !std::ptr::eq(draft.detail, detail)
        || draft.owner != detail.owner.user_id()
        || [
            detail.raw_conversation,
            detail.canonical,
            detail.account,
            detail.source,
            detail.peer,
            draft.draft,
        ]
        .iter()
        .any(|v| v.is_empty())
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let row:Option<(String,String,i64,String,String)>=db(tx.query_row(
        "SELECT d.status,COALESCE(d.outbox_receipt,''),d.delivery_attempt_generation,
                d.delivery_evidence_json,c.id
         FROM drafts d JOIN conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
         WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3
          AND c.id=COALESCE((SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?4),?4)
          AND c.account_ref=?5 AND c.source=?6 AND c.peer_id=?7",
        params![detail.owner.user_id(),draft.draft,detail.canonical,detail.raw_conversation,
            detail.account,detail.source,detail.peer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional())?;
    let Some((status, receipt, generation, current, canonical)) = row else {
        return Err(Unavailable::MissingOrChanged);
    };
    if status != draft.status
        || generation != draft.generation
        || receipt != draft.receipt
        || canonical != detail.canonical
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let current = evidence(&current)?;
    let mut statement = db(tx.prepare(
        "SELECT checked_at,automatic,previous_status,previous_delivery_state,new_status,
                new_delivery_state,resolution,reason,evidence_json
         FROM draft_delivery_reconciliation_events WHERE user_id=? AND draft_id=?
         ORDER BY event_id DESC LIMIT 20",
    ))?;
    let mut rows = db(statement.query(params![detail.owner.user_id(), draft.draft]))?;
    let mut history = Vec::new();
    while let Some(row) = db(rows.next())? {
        let checked_at: f64 = db(row.get(0))?;
        if !checked_at.is_finite() {
            return Err(Unavailable::InvalidEvidence);
        }
        let raw: String = db(row.get(8))?;
        history.push(json!({"checked_at":checked_at,"automatic":db(row.get::<_,i64>(1))?!=0,
            "previous_status":db(row.get::<_,String>(2))?,"previous_delivery_state":db(row.get::<_,String>(3))?,
            "new_status":db(row.get::<_,String>(4))?,"new_delivery_state":db(row.get::<_,String>(5))?,
            "resolution":db(row.get::<_,String>(6))?,"reason":db(row.get::<_,String>(7))?,
            "evidence":evidence(&raw)?}));
    }
    // Same exact legacy field shape; only the already verified base draft
    // may consume it. No sent/retry claims, no inferred attempt association.
    Ok(json!({"delivery_evidence":current,"delivery_history":history}))
}

struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../tests/fixtures/draft_delivery_history.sql"))?;
        Ok(Self { db })
    }
    fn read(
        &self,
        detail: &VerifiedDetail<'_>,
        draft: &ObservedDraft<'_>,
    ) -> Result<Value, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |row| row.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::MissingOrChanged);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = project(&tx, detail, draft)?;
        db(tx.commit())?;
        Ok(result)
    }
}

#[test]
fn latest_history_event_order_same_owner_and_no_attempt_inference() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let mut draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: false,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    draft.expiry_completed = true;
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_delivery_history.json"
    ))
    .unwrap();
    assert_eq!(fixture.read(&detail, &draft), Ok(expected));
    draft.generation = 1;
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    draft.generation = 2;
    draft.receipt = "unrelated";
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    assert!(fixture
        .db
        .execute("UPDATE drafts SET status='approved'", [])
        .is_err());
    let malformed = Fixture::new().unwrap();
    malformed.db.execute_batch("UPDATE draft_delivery_reconciliation_events SET evidence_json='invalid' WHERE user_id='fictional-owner' AND reason='fixture-22'; PRAGMA query_only=ON;").unwrap();
    draft.receipt = "";
    assert_eq!(
        malformed.read(&detail, &draft),
        Err(Unavailable::InvalidEvidence)
    );
}

#[test]
fn historical_accepted_event_is_not_current_operation_or_receipt() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let mut draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: true,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("INSERT INTO draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json) VALUES ('fictional-owner','draft',10,0,'sending','claimed','approved','delivered','accepted','historical fixture','{\"receipt\":\"fictional-old-receipt\",\"operation_id\":\"fictional-old-operation\",\"generation\":1}'); PRAGMA query_only=ON;").unwrap();
    let history = fixture.read(&detail, &draft).unwrap();
    assert_eq!(history["delivery_history"][0]["resolution"], "accepted");
    assert_eq!(
        history["delivery_history"][0]["evidence"]["receipt"],
        "fictional-old-receipt"
    );
    for key in ["receipt", "operation_id", "sent", "retry_allowed"] {
        assert!(history.get(key).is_none());
    }
    draft.receipt = "fictional-old-receipt";
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
}
